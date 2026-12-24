//! One Console wire connection and what it knows: the documents the browser
//! listed, the one selected, the values and watch rules it armed, and the
//! exchange that sends a command and reads its reply.
use super::{
    document_start::DOCUMENT_START_UNCONFIRMED,
    live::{LOST_EXCHANGE, LOST_EXITED},
    process::OwnedProcess,
    refusals::{BROWSER_LOST, stale_message},
    running::{Running, RunningSlot, write_stop},
    wire::{
        BUSY_LIMIT, BUSY_PAUSE, LATE_LIMIT, LATE_WAIT, MAGIC, ResponseHeader, STOP_WAIT, VERSION,
        answer_deadline, gave_up, never_began, no_answer, read_head, read_moving, stalled,
        still_waiting, taken_back, too_busy, write_moving,
    },
};
use crate::error::{Cause, Code, Error, Reason, Result};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc, time::Instant};
use tempfile::TempDir;
use tokio::{
    io::AsyncWriteExt,
    process::{ChildStdin, ChildStdout},
    sync::Mutex,
};

pub(super) enum ConsoleDir {
    Disposable(TempDir),
    // Only the short transport directory is owned here. The capture keeps its
    // binding file and evidence directory when this console is retired.
    Live(TempDir),
}

// A request sent whole whose answer had not begun when its deadline passed. A
// page does not answer a command while a dialog is open or while one of its
// scripts keeps running. The answer still comes, whole and in turn, so the pipe
// is not ambiguous: it is read and dropped before the next request.
pub(super) struct Late {
    request: u64,
    operation: u16,
    pub(super) since: Instant,
}

pub(super) struct Session {
    pub(super) id: String,
    // Public nonsecret generation, separate from the private authentication token.
    pub(super) binding_id: String,
    pub(super) bridge: OwnedProcess,
    // None when this bridge is bound to the capture browser. Stop must not kill it.
    pub(super) browser: Option<OwnedProcess>,
    // Shared with `interrupt`, which writes a Stop while an action holds the
    // session for a running command.
    pub(super) input: Arc<Mutex<ChildStdin>>,
    pub(super) output: ChildStdout,
    pub(super) directory: ConsoleDir,
    pub(super) next_request: u64,
    pub(super) poisoned: bool,
    pub(super) late: Option<Late>,
    // Nothing came of the last request, because the browser or the page was too
    // busy for it, and nothing is owed for it either.
    pub(super) busy: bool,
    pub(super) live: bool,
    pub(super) live_target: Option<u64>,
    // The selected document that a listing or the browser reported gone. It
    // stays reported until the next connect_live or Stop, so a caller can tell
    // "my document went stale" from "nothing was ever selected".
    pub(super) stale_target: Option<u64>,
    pub(super) native_targets: BTreeSet<u64>,
    pub(super) accessed_targets: BTreeSet<u64>,
    // The browser advertises document-start support on its target listing. An
    // older browser leaves it clear, so operation 4 is never sent to a browser
    // that would reject it and retire this working session.
    pub(super) document_start: bool,
    // The browser says on its target listing that it answers a Stop itself for
    // a page that does not. One from before 2026-12-23 ends the connection
    // instead, for the rest of the capture, so it gets no Stop of ours.
    pub(super) stop_answered: bool,
    // The browser may hold an armed set. Raised before an arm is sent, because
    // an ambiguous failure can still have armed it, and lowered only by a
    // browser reply that lists no script. A live binding outlives each Console
    // connection, so Stop must not hand it back while this is set.
    pub(super) document_start_armed: bool,
    // The document and rules the renderer last confirmed armed through `watch`.
    pub(super) watch: Option<(u64, Value)>,
    // The document of a `watch` or `unwatch` that began and that nobody knows
    // the outcome of. Rules may be armed on it, so Stop disarms it as well.
    pub(super) watch_unknown: Option<u64>,
    // The scope the browser confirmed it keeps for later documents, and the
    // document it was armed from. It outlives that document's navigation, so
    // Stop clears it through an `unwatch` even when the document is gone
    // (protocol/native-debugger-observation-v1.md).
    pub(super) kept: Option<(u64, Value)>,
    // The last live listing, which a state read reports while a command runs.
    pub(super) listing: Value,
}

impl Session {
    pub(super) async fn stop(mut self) {
        match &self.directory {
            ConsoleDir::Disposable(directory) => {
                let _ = directory.path();
            }
            ConsoleDir::Live(directory) => {
                let _ = directory.path();
            }
        }
        self.bridge.stop().await;
        if let Some(browser) = self.browser.as_mut() {
            browser.stop().await;
        }
    }
    // Why this session can no longer be used, decided without an exchange.
    // An unreadable process status counts as ended.
    pub(super) fn ended(&mut self) -> Option<&'static str> {
        let exited = |process: &mut OwnedProcess| !matches!(process.child.try_wait(), Ok(None));
        if self.poisoned {
            Some(LOST_EXCHANGE)
        } else if exited(&mut self.bridge) || self.browser.as_mut().is_some_and(exited) {
            Some(LOST_EXITED)
        } else {
            None
        }
    }
    // Whether the last request only came too early: the connection is sound, and
    // the request can be made again. Anything else that fails ends it.
    pub(super) fn waits(&self) -> bool {
        self.late.is_some() || self.busy
    }
    pub(super) async fn list_live(&mut self) -> Result<Value> {
        // The authenticated capture browser is the only document authority.
        // URLs, titles and debugger target IDs are never execution identities.
        let mut listing = self.exchange(1, 0, "").await?;
        self.native_targets = listing["targets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|target| target["id"].as_str()?.parse().ok())
            .collect();
        // Navigation disarms the renderer's rules with the document.
        if self
            .watch
            .as_ref()
            .is_some_and(|(armed, _)| !self.native_targets.contains(armed))
        {
            self.watch = None;
        }
        self.watch_unknown = self
            .watch_unknown
            .filter(|target| self.native_targets.contains(target));
        if let Some(target) = self
            .live_target
            .filter(|target| !self.native_targets.contains(target))
        {
            self.live_target = None;
            self.stale_target = Some(target);
        }
        listing["document_source"] = json!("live_capture");
        listing["binding_id"] = json!(self.binding_id);
        self.listing = listing;
        Ok(self.last_listing())
    }
    // The last listing, with the selection as it is now.
    pub(super) fn last_listing(&self) -> Value {
        let mut listing = self.listing.clone();
        listing["session_id"] = json!(self.id);
        listing["selected_target_id"] = self
            .live_target
            .map(|target| json!(target.to_string()))
            .unwrap_or(Value::Null);
        listing["selection"] = self.selection();
        listing
    }
    pub(super) fn selection(&self) -> Value {
        match (self.live_target, self.stale_target) {
            (Some(target), _) => json!({"status":"selected","target_id":target.to_string()}),
            (None, Some(target)) => json!({"status":"stale","target_id":target.to_string(),
                "message":stale_message(target)}),
            (None, None) => json!({"status":"none"}),
        }
    }
    pub(super) async fn release_live_values(&mut self) -> Result<()> {
        // Watch rules outlive a listing's agent rebind, so Stop disarms them.
        // The browser forgets a kept scope on any unwatch, even one whose
        // document is gone, so the document it was armed from serves.
        // Each is forgotten only once the browser confirmed it: a Stop that a
        // page held up is sent again.
        let armed = self.watch.as_ref().map(|(target, _)| *target);
        let kept = self.kept.as_ref().map(|(target, _)| *target);
        if let Some(target) = armed.or(self.watch_unknown).or(kept) {
            let result = self
                .exchange(3, target, r#"{"operation":"unwatch"}"#)
                .await?;
            if result["runtime"]["status"] != "ok" && result["status"] != "stale_target" {
                return Err(Error::conflict(
                    "Watch rules were not confirmed disarmed; restart the capture binding",
                ));
            }
            self.watch = None;
            self.watch_unknown = None;
            self.kept = None;
        }
        // Clear only documents used by this console connection. Stale native
        // IDs fail closed; never find a replacement document for cleanup.
        for target in self.accessed_targets.clone() {
            let result = self.exchange(3, target, r#"{"operation":"clear"}"#).await?;
            if result["runtime"]["status"] != "ok" && result["status"] != "stale_target" {
                return Err(Error::conflict(
                    "Live value cleanup was not confirmed; restart the capture binding",
                ));
            }
        }
        self.accessed_targets.clear();
        Ok(())
    }
    // The browser clears its registry only when it is told to or when this wire
    // connection ends. A live Stop keeps the connection for the next Console
    // connection, so it clears explicitly and requires the browser to confirm
    // that nothing is armed.
    pub(super) async fn clear_document_start(&mut self) -> Result<()> {
        match self.exchange(4, 0, r#"{"operation":"clear"}"#).await {
            Ok(result)
                if result["document_start"]["status"] == "ok" && !self.document_start_armed =>
            {
                Ok(())
            }
            Ok(_) => Err(Error::conflict(DOCUMENT_START_UNCONFIRMED)),
            Err(error) if self.waits() => Err(error),
            Err(error) => {
                Err(Error::conflict(DOCUMENT_START_UNCONFIRMED).with_reason(error.reason))
            }
        }
    }
    pub(super) async fn exchange(
        &mut self,
        operation: u16,
        target: u64,
        source: &str,
    ) -> Result<Value> {
        // A timeout here is only ever the browser saying that it did not begin
        // with the request, so it can be made again.
        let until = Instant::now() + BUSY_LIMIT;
        loop {
            let result = self
                .exchange_running(operation, target, source, None)
                .await?;
            if result["status"] != "timeout" {
                return Ok(result);
            }
            if Instant::now() >= until {
                self.busy = true;
                return Err(too_busy());
            }
            tokio::time::sleep(BUSY_PAUSE).await;
        }
    }
    // Reads and drops the answer still owed for an earlier request. Until it
    // came nothing else is sent, since the browser takes one request at a time.
    // A browser that owes an answer for LATE_LIMIT is not waited for any more.
    async fn settle_late(&mut self) -> Result<()> {
        let Some(late) = self.late.take() else {
            return Ok(());
        };
        self.poisoned = true;
        let Some(head) = read_head(&mut self.output, LATE_WAIT).await? else {
            if late.since.elapsed() >= LATE_LIMIT {
                return Err(gave_up());
            }
            self.late = Some(late);
            self.poisoned = false;
            return Err(still_waiting());
        };
        let parsed = ResponseHeader::parse(&head, late.request, late.operation)?;
        let payload = read_moving(&mut self.output, parsed.bytes).await?;
        let value = parsed.value(&payload, &self.id)?;
        self.learn(late.operation, &parsed, &value);
        self.poisoned = false;
        Ok(())
    }
    // What any answer of the browser says about this connection.
    fn learn(&mut self, operation: u16, header: &ResponseHeader, answer: &Value) {
        if operation == 1 && !header.is_too_busy() {
            self.document_start = header.document_start;
            self.stop_answered = header.stop_answered;
        }
        // Every document-start reply, including a refusal, lists what is armed.
        if operation == 4
            && let Some(scripts) = answer["document_start"]["scripts"].as_array()
        {
            self.document_start_armed = !scripts.is_empty();
        }
    }
    // Commands (operations 2 and 3) wait for their page and run in it until they
    // return or are stopped, so their answer is awaited for as long, and
    // `running` registers them for `interrupt`. Everything else must start to be
    // answered within a short deadline, past which it is `late` and the
    // connection stays. Of that, only a page's command can be held up by its
    // page, and the browser answers its Stop whatever the page does (flag 4 of
    // the listing), so it is taken back and nothing is owed. Either way a record
    // of any size moves for as long as it keeps moving.
    pub(super) async fn exchange_running(
        &mut self,
        operation: u16,
        target: u64,
        source: &str,
        running: Option<(&RunningSlot, Value)>,
    ) -> Result<Value> {
        self.busy = false;
        self.settle_late().await?;
        // If the HTTP future is cancelled mid-exchange, the session stays
        // poisoned. Never retry an expression or reuse an ambiguous pipe.
        self.poisoned = true;
        let id = self.next_request;
        self.next_request = id.checked_add(1).ok_or_else(|| {
            Error::conflict("Native request IDs exhausted").with_code(Code::ResourceLimit)
        })?;
        let mut header = [0u8; 32];
        header[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        header[4..6].copy_from_slice(&VERSION.to_le_bytes());
        header[6..8].copy_from_slice(&operation.to_le_bytes());
        header[8..16].copy_from_slice(&id.to_le_bytes());
        header[16..24].copy_from_slice(&target.to_le_bytes());
        header[24..28].copy_from_slice(&(source.len() as u32).to_le_bytes());
        let answer = running
            .is_none()
            .then(|| answer_deadline(id == 1, source.len()));
        let takes_back = running.is_none() && operation == 3 && self.stop_answered;
        let mut stopped = false;
        let (session_id, shared) = (self.id.clone(), self.input.clone());
        let result = async {
            let mut input = shared.lock().await;
            if let Some((slot, state)) = running {
                *slot.running.lock().unwrap() = Some(Running {
                    session_id,
                    request_id: id,
                    input: shared.clone(),
                    stopping: false,
                    state,
                });
                slot.registered.notify_waiters();
            }
            write_moving(&mut input, &header).await?;
            write_moving(&mut input, source.as_bytes()).await?;
            stalled(input.flush()).await??;
            drop(input);
            let mut response = read_head(&mut self.output, answer).await?;
            if response.is_none() && takes_back {
                write_stop(&mut *shared.lock().await, id).await?;
                stopped = true;
                response = read_head(&mut self.output, STOP_WAIT).await?;
            }
            let Some(response) = response else {
                return Ok(None);
            };
            let parsed = ResponseHeader::parse(&response, id, operation)?;
            let payload = read_moving(&mut self.output, parsed.bytes).await?;
            let mut value = parsed.value(&payload, &self.id)?;
            if parsed.kind == 11 {
                value["request_id"] = json!(id.to_string());
            }
            Ok(Some((parsed, value)))
        }
        .await
        .map_err(|mut e: Error| {
            if e.status == 500 {
                e.message = BROWSER_LOST.to_owned();
            }
            if e.reason.code != Code::CommandOutcomeUnknown {
                let cause = if e.reason.code == Code::ProtocolError {
                    Cause::InvalidReply
                } else {
                    Cause::TransportFailure
                };
                e = e.with_reason(Reason::uncertain(cause));
            }
            e
        })?;
        self.poisoned = false;
        let Some((header, result)) = result else {
            self.late = Some(Late {
                request: id,
                operation,
                since: Instant::now(),
            });
            return Err(no_answer(operation));
        };
        self.learn(operation, &header, &result);
        // A command that answered its Stop with a result of its own had just
        // finished. The other two answers confirm nothing.
        if stopped && matches!(result["status"].as_str(), Some("stopped" | "timeout")) {
            self.busy = true;
            return Err(if never_began(&result) {
                taken_back()
            } else {
                no_answer(operation)
            });
        }
        Ok(result)
    }
}
