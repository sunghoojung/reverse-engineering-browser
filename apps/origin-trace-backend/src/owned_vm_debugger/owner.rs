//! The owner actor: the one task that holds the selected run and its helper,
//! admits queued controls, ticks running sessions and publishes the view.
use super::{
    Clock, Envelope, Exchange, Factory, LIFETIME, NativeChild, RUN_INTERVAL, SCHEMA, bounded_value,
    busy,
    control::{Action, ControlRequest},
    dependency,
    model::{
        Ack, Decimal, Diagnostics, LastCommand, PublicView, RecorderStats, RecorderView,
        SessionView, State,
    },
    native::{NativeReply, NativeState, SpawnSpec, WireRequest},
    uncertain,
    validate::validate_native,
};
use crate::error::{Cause, Code, Error, Reason, Result};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use tokio::sync::{mpsc, watch};

/// A run keeps its identity until Reset or Close has disposed its helper, so a
/// failed disposal can be retried with the same scope. Stopping between events
/// always means the lifetime ended while one instruction was in flight.
pub(super) struct Runtime {
    pub(super) view: SessionView,
    pub(super) spec: SpawnSpec,
    created: Duration,
    last_clock: Duration,
    next_tick: Option<Duration>,
    pub(super) next_request: u64,
}
impl Runtime {
    /// The only place a run changes state. Terminal states are final.
    /// Starting and Stopping keep naming the boundary a queued Pause waits for.
    fn transition(&mut self, next: State) -> bool {
        let current = self.view.state;
        let allowed = !current.terminal()
            && (next.terminal()
                || match current {
                    State::Starting => matches!(next, State::Paused | State::Stopping),
                    State::Stopping => false,
                    _ => true,
                });
        if allowed {
            self.view.state = next;
        }
        allowed
    }
    /// The first terminal state names why the run ended.
    fn terminate(&mut self, state: State, reason: &'static str) {
        debug_assert!(state.terminal());
        if self.transition(state) {
            self.view.termination_reason = Some(reason);
        }
    }
    fn initializing(&self) -> bool {
        self.view.initial_snapshot.is_none()
    }
    fn expiring(&self) -> bool {
        self.view.state == State::Stopping
    }
}
pub(super) struct Owner {
    pub(super) factory: Arc<dyn Factory>,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) instance: String,
    pub(super) normal: mpsc::Receiver<Envelope>,
    pub(super) urgent: mpsc::Receiver<Envelope>,
    pub(super) shutdown: watch::Receiver<bool>,
    pub(super) published: watch::Sender<PublicView>,
    pub(super) session: Option<Runtime>,
    pub(super) child: Option<Box<dyn NativeChild>>,
    pub(super) exchange: Option<Exchange>,
    pub(super) pending: Option<Envelope>,
    pub(super) pause: Option<Envelope>,
    pub(super) next_session: u64,
    pub(super) next_generation: u64,
}

impl Owner {
    pub(super) fn snapshot(&self) -> PublicView {
        let available = self.factory.available();
        PublicView {
            schema: SCHEMA,
            available,
            unavailable_reason: if available {
                None
            } else {
                Some("owned_vm_helper_unavailable")
            },
            backend_instance_id: self.instance.clone(),
            session: self.session.as_ref().map(|s| s.view.clone()),
            command_id: None,
            ack: None,
        }
    }
    fn publish(&mut self) {
        if let (Some(child), Some(session)) = (&self.child, &mut self.session) {
            session.view.diagnostics = child.diagnostics();
        }
        self.published.send_replace(self.snapshot());
    }
    fn answer(&self, message: Envelope, ack: Ack) {
        let mut view = self.snapshot();
        view.command_id = Some(message.request.command_id);
        view.ack = Some(ack);
        let result = bounded_value(&view).map(|mut value| {
            if ack == Ack::OutcomeUnknown {
                Reason::uncertain(Cause::Disconnected).annotate(&mut value);
            }
            value
        });
        let _ = message.reply.send(result);
    }
    fn reject(message: Envelope, error: Error) {
        let _ = message.reply.send(Err(error));
    }
    fn stamp(&mut self, request: &ControlRequest, ack: Ack) {
        if let Some(session) = &mut self.session {
            session.view.last_command = Some(LastCommand {
                command_id: request.command_id.clone(),
                action: request.action,
                ack,
            });
        }
    }
    fn advance_control(&mut self) -> Result<()> {
        let revision = &mut self.session.as_mut().unwrap().view.control_revision.0;
        *revision = revision.checked_add(1).ok_or_else(|| {
            Error::conflict("Owned VM control revisions exhausted").with_code(Code::ResourceLimit)
        })?;
        Ok(())
    }
    fn scope_matches(&self, request: &ControlRequest) -> bool {
        self.session.as_ref().is_some_and(|s| {
            request.backend_instance_id.as_ref() == Some(&s.view.backend_instance_id)
                && request.session_id.as_ref() == Some(&s.view.session_id)
                && request.run_id.as_ref() == Some(&s.view.run_id)
                && request.run_generation == Some(s.view.run_generation)
        })
    }
    pub(super) async fn run(mut self) -> Result<()> {
        enum Event {
            Shutdown,
            Urgent(Envelope),
            Normal(Envelope),
            Reply(Box<Result<NativeReply>>),
            Timer,
            NormalClosed,
            UrgentClosed,
        }
        let mut normal_open = true;
        let mut urgent_open = true;
        loop {
            // This is the independent lease timer, not a consequence of a
            // stale command. A flood of rejected controls cannot renew a lease.
            self.check_time().await;
            let delay = self.next_delay();
            let event = tokio::select! {
                biased;
                _ = self.shutdown.changed() => Event::Shutdown,
                // Poll the existing exchange (including its timeout) even under
                // a flood of urgent rejections. Settling this one instruction
                // cannot dispatch another; urgent controls still precede ticks.
                result = async { self.exchange.as_mut().unwrap().await }, if self.exchange.is_some() => Event::Reply(Box::new(result)),
                message = self.urgent.recv(), if urgent_open => match message { Some(m) => Event::Urgent(m), None => Event::UrgentClosed },
                _ = async {
                    // Already-due deadlines are ready without registering a new
                    // zero-duration timer behind an always-ready command queue.
                    if !delay.is_zero() { tokio::time::sleep(delay).await; }
                }, if self.session.as_ref().is_some_and(|s| !s.view.state.terminal()) => Event::Timer,
                message = self.normal.recv(), if normal_open => match message { Some(m) => Event::Normal(m), None => Event::NormalClosed },
            };
            match event {
                Event::Shutdown => {
                    self.exchange = None;
                    self.reject_waiters(uncertain(Cause::Disconnected));
                    return self.dispose().await;
                }
                Event::Urgent(message) | Event::Normal(message) => self.handle(message).await,
                Event::Reply(result) => {
                    self.exchange = None;
                    self.complete(*result).await;
                }
                Event::Timer => self.tick().await,
                Event::NormalClosed => normal_open = false,
                Event::UrgentClosed => urgent_open = false,
            }
        }
    }
    fn next_delay(&self) -> Duration {
        let Some(session) = &self.session else {
            return LIFETIME;
        };
        let now = self.clock.now();
        let deadline = session.created.saturating_add(LIFETIME);
        let next = if session.expiring() {
            None
        } else {
            Some(deadline)
        };
        let next = match (next, session.next_tick) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        next.map_or(LIFETIME, |at| at.saturating_sub(now))
    }
    pub(super) async fn handle(&mut self, message: Envelope) {
        if message.reply.is_closed() {
            return;
        }
        if message.request.action == Action::Create {
            if self.session.is_some() || self.child.is_some() {
                Self::reject(
                    message,
                    Error::conflict(
                        "An owned VM session already exists; reset or close it explicitly",
                    ),
                );
                return;
            }
            if self.next_session == u64::MAX {
                Self::reject(
                    message,
                    Error::conflict("Owned VM session IDs exhausted")
                        .with_code(Code::ResourceLimit),
                );
                return;
            }
            let id = self.next_session;
            self.next_session += 1;
            self.start(message, id).await;
            return;
        }
        // Identity is checked before time, counters, or any replacement state.
        if !self.scope_matches(&message.request) {
            Self::reject(
                message,
                Error::conflict("Owned VM run identity is stale").with_code(Code::StaleGeneration),
            );
            return;
        }
        self.check_time().await;
        let state = self.session.as_ref().unwrap().view.state;
        let action = message.request.action;
        if matches!(action, Action::Run | Action::Step) {
            let view = &self.session.as_ref().unwrap().view;
            if self.exchange.is_some() || state != State::Paused {
                Self::reject(message, busy());
                return;
            }
            if message.request.expected_control_revision != Some(view.control_revision)
                || (action == Action::Step
                    && message.request.expected_executed_count != Some(view.executed_count))
            {
                Self::reject(
                    message,
                    Error::conflict("Owned VM control precondition changed")
                        .with_code(Code::StaleGeneration),
                );
                return;
            }
        }
        if action == Action::Pause && self.pause.is_some() {
            Self::reject(message, busy());
            return;
        }
        if let Err(error) = self.advance_control() {
            let unknown = self.exchange.is_some() && !self.session.as_ref().unwrap().initializing();
            self.retire(State::Failed, "resource_limit", unknown).await;
            self.reject_waiters(if unknown {
                uncertain(Cause::Disconnected)
            } else {
                error.clone()
            });
            self.publish();
            Self::reject(message, error);
            return;
        }
        self.stamp(&message.request, Ack::Pending);
        match action {
            Action::Run => {
                let now = self.clock.now();
                let session = self.session.as_mut().unwrap();
                session.transition(State::Running);
                session.next_tick = Some(now.saturating_add(RUN_INTERVAL));
                self.stamp(&message.request, Ack::Completed);
                self.publish();
                self.answer(message, Ack::Completed);
            }
            Action::Step => {
                self.session.as_mut().unwrap().transition(State::Stepping);
                self.pending = Some(message);
                if let Err(error) = self.dispatch() {
                    self.retire(State::Failed, "resource_limit", false).await;
                    if let Some(message) = self.pending.take() {
                        Self::reject(message, error);
                    }
                }
                self.publish();
            }
            Action::Pause => {
                let session = self.session.as_mut().unwrap();
                session.next_tick = None;
                if self.exchange.is_some() {
                    session.transition(State::Pausing);
                    self.pause = Some(message);
                } else {
                    session.transition(State::Paused);
                    self.stamp(&message.request, Ack::Completed);
                    self.publish();
                    self.answer(message, Ack::Completed);
                    return;
                }
                self.publish();
            }
            Action::Stop | Action::Close | Action::Reset => {
                let uncertain_step =
                    self.exchange.is_some() && !self.session.as_ref().unwrap().initializing();
                let session_id = self.session.as_ref().unwrap().spec.session;
                let fixture = self.session.as_ref().unwrap().spec.fixture;
                let session = self.session.as_mut().unwrap();
                session.transition(State::Stopping);
                session.next_tick = None;
                if uncertain_step {
                    session.view.execution_state_known = false;
                }
                self.exchange = None;
                self.reject_waiters(if uncertain_step {
                    uncertain(Cause::Disconnected)
                } else {
                    busy()
                });
                self.publish();
                // A failed disposal keeps this run's identity, so the same
                // Reset or Close can retry it; Create waits for the reap.
                if let Err(error) = self.dispose().await {
                    self.stamp(&message.request, Ack::Rejected);
                    self.publish();
                    Self::reject(message, error);
                    return;
                }
                if action == Action::Reset {
                    let mut message = message;
                    message.request.fixture = Some(fixture);
                    self.start(message, session_id).await;
                } else if action == Action::Close {
                    self.session = None;
                    self.publish();
                    self.answer(
                        message,
                        if uncertain_step {
                            Ack::OutcomeUnknown
                        } else {
                            Ack::Completed
                        },
                    );
                } else {
                    self.session
                        .as_mut()
                        .unwrap()
                        .terminate(State::Stopped, "stopped");
                    let ack = if uncertain_step {
                        Ack::OutcomeUnknown
                    } else {
                        Ack::Completed
                    };
                    self.stamp(&message.request, ack);
                    self.publish();
                    self.answer(message, ack);
                }
            }
            Action::Create => unreachable!(),
        }
    }
    async fn start(&mut self, message: Envelope, session_id: u64) {
        if self.child.is_some() {
            Self::reject(
                message,
                Error::conflict("Previous VM helper has not been reaped"),
            );
            return;
        }
        let generation = self.next_generation;
        let Some(next_generation) = generation.checked_add(1) else {
            if let Some(session) = &mut self.session {
                session.terminate(State::Failed, "resource_limit");
            }
            self.publish();
            Self::reject(
                message,
                Error::conflict("Owned VM generations exhausted").with_code(Code::ResourceLimit),
            );
            return;
        };
        self.next_generation = next_generation;
        let fixture = message.request.fixture.unwrap();
        let spec = SpawnSpec {
            fixture,
            session: session_id,
            generation,
        };
        let now = self.clock.now();
        let program_sha256 = hex::encode(Sha256::digest(include_bytes!(
            "../../../../protocol/owned-vm-programs-v1.json"
        )));
        let view = SessionView {
            backend_instance_id: self.instance.clone(),
            session_id: format!("session-{session_id}"),
            run_id: format!("run-{generation}"),
            run_generation: Decimal(generation),
            provider: "live-owned-native-fixture",
            target_kind: "owned_fixture",
            fixture,
            program_id: fixture.program(),
            fixture_revision: 1,
            program_sha256,
            program_manifest_scope: "declared-two-program-manifest-sha256",
            build_id: None,
            build_id_scope: "configured-helper-file-sha256",
            pc_units: "instruction-index",
            value_semantics: "unsigned-64-bit-bits",
            tick_units: "monotonic-nanoseconds",
            state: State::Starting,
            control_revision: Decimal(1),
            snapshot_revision: Decimal(0),
            executed_count: Decimal(0),
            retained_count: Decimal(0),
            execution_state_known: false,
            termination_reason: None,
            initial_snapshot: None,
            current_snapshot: None,
            records: vec![],
            recorder: RecorderView {
                session_id: Decimal(session_id),
                document_id: Decimal(1),
                invocation_id: Decimal(generation),
                generation: Decimal(1),
                stats: RecorderStats::default(),
            },
            last_command: Some(LastCommand {
                command_id: message.request.command_id.clone(),
                action: message.request.action,
                ack: Ack::Pending,
            }),
            diagnostics: Diagnostics::default(),
            disposal_failed: false,
        };
        self.session = Some(Runtime {
            view,
            spec: spec.clone(),
            created: now,
            last_clock: now,
            next_tick: None,
            next_request: 1,
        });
        self.publish();
        match self.factory.spawn(&spec) {
            Ok((child, build)) => {
                self.session.as_mut().unwrap().view.build_id = Some(build);
                self.exchange = Some(child.exchange(WireRequest {
                    id: 0,
                    generation,
                    count: 0,
                    operation: 0,
                }));
                self.child = Some(child);
                self.pending = Some(message);
                self.publish();
            }
            Err(error) => {
                self.session
                    .as_mut()
                    .unwrap()
                    .terminate(State::Failed, "dependency_unavailable");
                self.stamp(&message.request, Ack::Rejected);
                self.publish();
                Self::reject(message, error);
            }
        }
    }
    fn dispatch(&mut self) -> Result<()> {
        if self.exchange.is_some() {
            return Err(busy());
        }
        let session = self.session.as_mut().unwrap();
        if session.view.executed_count.0 >= 16 {
            return Err(Error::conflict("Owned VM dispatch budget exhausted")
                .with_code(Code::ResourceLimit));
        }
        let id = session.next_request;
        session.next_request = id.checked_add(1).ok_or_else(|| {
            Error::conflict("Owned VM request IDs exhausted").with_code(Code::ResourceLimit)
        })?;
        session.next_tick = None;
        let child = self.child.as_ref().ok_or_else(dependency)?;
        self.exchange = Some(child.exchange(WireRequest {
            id,
            generation: session.spec.generation,
            count: session.view.executed_count.0,
            operation: 2,
        }));
        Ok(())
    }
    pub(super) async fn tick(&mut self) {
        self.check_time().await;
        let now = self.clock.now();
        let eligible = self.session.as_ref().is_some_and(|s| {
            s.view.state == State::Running && s.next_tick.is_some_and(|at| at <= now)
        });
        if eligible && self.exchange.is_none() {
            if let Err(error) = self.dispatch() {
                self.retire(State::Failed, "resource_limit", false).await;
                self.reject_waiters(error);
            }
            self.publish();
        }
    }
    pub(super) async fn check_time(&mut self) {
        let now = self.clock.now();
        let Some(session) = &mut self.session else {
            return;
        };
        if session.view.state.terminal() || session.expiring() {
            return;
        }
        if now < session.last_clock {
            let unknown = self.exchange.is_some();
            self.retire(State::Failed, "clock_rollback", unknown).await;
            self.reject_waiters(if unknown {
                uncertain(Cause::Timeout)
            } else {
                Error::conflict("Owned VM clock moved backwards")
            });
            self.publish();
            return;
        }
        session.last_clock = now;
        if now >= session.created.saturating_add(LIFETIME) {
            session.next_tick = None;
            if self.exchange.is_some() {
                session.transition(State::Stopping);
                self.publish();
            } else {
                self.retire(State::Expired, "expired", false).await;
                self.publish();
            }
        }
    }
    fn reject_waiters(&mut self, error: Error) {
        if let Some(message) = self.pending.take() {
            Self::reject(message, error.clone());
        }
        if let Some(message) = self.pause.take() {
            Self::reject(message, error);
        }
    }
    pub(super) async fn dispose(&mut self) -> Result<()> {
        if let Some(child) = &mut self.child {
            if let Some(session) = &mut self.session {
                session.view.diagnostics = child.diagnostics();
            }
            if let Err(error) = child.dispose().await {
                // Disposal is separate from how the run ended: a halted or
                // expired run stays so, and only an unsettled run fails here.
                if let Some(session) = &mut self.session {
                    session.view.disposal_failed = true;
                    session.terminate(State::Failed, "disposal_failed");
                }
                return Err(error);
            }
            if let Some(session) = &mut self.session {
                session.view.diagnostics = child.diagnostics();
            }
        }
        self.child = None;
        if let Some(session) = &mut self.session {
            session.view.disposal_failed = false;
        }
        Ok(())
    }
    async fn retire(&mut self, state: State, reason: &'static str, unknown: bool) {
        self.exchange = None;
        if let Some(session) = &mut self.session {
            session.next_tick = None;
            session.terminate(state, reason);
            // Retired revisions never wrap or become usable again.
            if let Some(revision) = session.view.control_revision.0.checked_add(1) {
                session.view.control_revision = Decimal(revision);
            }
            if unknown {
                session.view.execution_state_known = false;
            }
            if let Some(command) = &mut session.view.last_command {
                command.ack = if unknown {
                    Ack::OutcomeUnknown
                } else {
                    Ack::Rejected
                };
            }
        }
        // dispose() records a failure in the view and keeps ownership.
        let _ = self.dispose().await;
    }
    pub(super) async fn complete(&mut self, result: Result<NativeReply>) {
        let initializing = self.session.as_ref().is_some_and(Runtime::initializing);
        let reply = result.and_then(|reply| {
            validate_native(self.session.as_ref().unwrap(), &reply, initializing)?;
            Ok(reply)
        });
        let reply = match reply {
            Ok(reply) => reply,
            Err(mut error) => {
                if initializing {
                    error = Error::new(503, "Owned VM helper initialization failed")
                        .with_code(Code::DependencyUnavailable);
                }
                let expired = self.session.as_ref().is_some_and(Runtime::expiring);
                self.retire(
                    if expired {
                        State::Expired
                    } else {
                        State::Failed
                    },
                    if expired { "expired" } else { "helper_failure" },
                    !initializing,
                )
                .await;
                self.reject_waiters(error);
                self.publish();
                return;
            }
        };
        if reply.status != 0 {
            let expired = reply.status == 5;
            self.retire(
                if expired {
                    State::Expired
                } else {
                    State::Failed
                },
                if expired {
                    "expired"
                } else {
                    "native_rejection"
                },
                false,
            )
            .await;
            let error = Error::new(
                if expired { 410 } else { 409 },
                "Owned VM helper refused this instruction before dispatch",
            )
            .with_code(if expired {
                Code::Timeout
            } else {
                Code::StateConflict
            });
            self.reject_waiters(error);
            self.publish();
            return;
        }
        let now = self.clock.now();
        let session = self.session.as_mut().unwrap();
        let Some(revision) = session.view.snapshot_revision.0.checked_add(1) else {
            self.retire(State::Failed, "resource_limit", !initializing)
                .await;
            self.reject_waiters(
                Error::conflict("Owned VM snapshot revisions exhausted")
                    .with_code(Code::ResourceLimit),
            );
            self.publish();
            return;
        };
        session.view.snapshot_revision = Decimal(revision);
        if initializing {
            session.view.initial_snapshot = Some(reply.view.snapshot.clone());
        }
        session.view.current_snapshot = Some(reply.view.snapshot);
        session.view.executed_count = reply.view.executed_count;
        session.view.retained_count = reply.view.retained_count;
        session.view.recorder.stats = reply.view.stats;
        if let Some(record) = reply.view.transition {
            session.view.records.push(record);
        }
        session.view.execution_state_known = true;
        let halted = reply.view.state == NativeState::Halted;
        let expired = session.expiring() || now >= session.created.saturating_add(LIFETIME);
        let paused = initializing || session.view.state != State::Running || self.pause.is_some();
        if expired {
            session.terminate(State::Expired, "expired");
        } else if halted {
            session.terminate(State::Halted, "halt");
        } else {
            session.transition(if paused {
                State::Paused
            } else {
                State::Running
            });
        }
        if expired || halted {
            session.next_tick = None;
        } else if !paused {
            session.next_tick = Some(now.saturating_add(RUN_INTERVAL));
        }
        if (paused || halted || expired) && self.advance_control().is_err() {
            self.retire(State::Failed, "resource_limit", false).await;
            self.reject_waiters(
                Error::conflict("Owned VM control revisions exhausted")
                    .with_code(Code::ResourceLimit),
            );
            self.publish();
            return;
        }
        if (expired || halted)
            && let Err(error) = self.dispose().await
        {
            self.reject_waiters(error);
            self.publish();
            return;
        }
        // Deliver each stable acknowledgment with the same confirmed state. A
        // Pause which raced HALT sees halted, never a fictitious paused cursor.
        let pending = self.pending.take();
        let pause = self.pause.take();
        if let Some(message) = &pending {
            self.stamp(&message.request, Ack::Completed);
        }
        if let Some(message) = &pause {
            self.stamp(&message.request, Ack::Completed);
        }
        self.publish();
        if let Some(message) = pending {
            self.answer(message, Ack::Completed);
        }
        if let Some(message) = pause {
            self.answer(message, Ack::Completed);
        }
    }
}
