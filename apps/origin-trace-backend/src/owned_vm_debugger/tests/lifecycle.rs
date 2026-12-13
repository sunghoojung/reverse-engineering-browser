//! Control lifecycle tests driven through the harness: pause, step, run ticks,
//! reset, expiry, disposal failures and fail-closed uncertainty.
use super::*;

#[tokio::test]
async fn native_status_contradictions_are_uncertain_not_safe_rejections() {
    let mut h = Harness::new();
    h.create().await;
    for (status, state) in [
        (5, NativeState::Paused),
        (6, NativeState::Halted),
        (9, NativeState::Stopped),
    ] {
        let mut reply = golden_reply(&h.owner.session.as_ref().unwrap().spec, 0);
        reply.status = status;
        reply.view.state = state;
        assert_eq!(
            validate_native(h.owner.session.as_ref().unwrap(), &reply, false)
                .unwrap_err()
                .reason
                .code,
            Code::CommandOutcomeUnknown
        );
    }
    h.owner.dispose().await.unwrap();
}
#[tokio::test]
async fn initial_pause_gets_and_run_ticks_never_catch_up() {
    let mut h = Harness::new();
    h.create().await;
    let before = serde_json::to_value(h.owner.snapshot()).unwrap();
    for _ in 0..20 {
        assert_eq!(serde_json::to_value(h.owner.snapshot()).unwrap(), before);
    }
    h.clock.set(10_000);
    h.owner.tick().await;
    assert_eq!(h.dispatches(), 0);
    assert_eq!(
        h.submit(Action::Run, "run").await.await.unwrap().unwrap()["session"]["executed_count"],
        "0"
    );
    h.clock.set(20_000);
    h.owner.tick().await;
    assert_eq!(h.dispatches(), 1);
    for _ in 0..10 {
        h.owner.tick().await;
    }
    assert_eq!(h.dispatches(), 1);
    h.finish(1).await;
    h.owner.tick().await;
    assert_eq!(h.dispatches(), 1);
    h.clock.set(20_249);
    h.owner.tick().await;
    assert_eq!(h.dispatches(), 1);
    h.clock.set(20_250);
    h.owner.tick().await;
    assert_eq!(h.dispatches(), 2);
    h.owner.exchange = None;
    h.owner.dispose().await.unwrap();
}
#[tokio::test]
async fn pause_before_tick_and_during_step_acknowledges_quiescence() {
    let mut h = Harness::new();
    h.create().await;
    h.submit(Action::Run, "run").await.await.unwrap().unwrap();
    h.submit(Action::Pause, "pause-first")
        .await
        .await
        .unwrap()
        .unwrap();
    h.clock.set(1000);
    h.owner.tick().await;
    assert_eq!(h.dispatches(), 0);
    let mut step = h.submit(Action::Step, "step").await;
    let mut pause = h.submit(Action::Pause, "pause-during").await;
    assert_eq!(h.view().state, State::Pausing);
    assert!(matches!(
        step.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    assert!(matches!(
        pause.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    h.finish(1).await;
    assert_eq!(
        step.await.unwrap().unwrap()["session"]["executed_count"],
        "1"
    );
    let paused = pause.await.unwrap().unwrap();
    assert_eq!(paused["session"]["state"], "paused");
    let snapshot = h.view().current_snapshot.clone();
    h.clock.set(5000);
    h.owner.tick().await;
    assert_eq!(h.dispatches(), 1);
    assert_eq!(h.view().current_snapshot, snapshot);
    h.owner.dispose().await.unwrap();
}
#[tokio::test]
async fn duplicate_execution_guards_and_reserved_mailbox_are_bounded() {
    let mut h = Harness::new();
    h.create().await;
    let request = h.request(Action::Step, "duplicate");
    let (first, first_result) = envelope(request.clone());
    h.owner.handle(first).await;
    let (second, second_result) = envelope(request.clone());
    h.owner.handle(second).await;
    assert!(second_result.await.unwrap().is_err());
    assert_eq!(h.dispatches(), 1);
    h.finish(1).await;
    first_result.await.unwrap().unwrap();
    let (third, third_result) = envelope(request);
    h.owner.handle(third).await;
    assert_eq!(
        third_result.await.unwrap().unwrap_err().reason.code,
        Code::StaleGeneration
    );
    for i in 0..7 {
        let (message, _) = envelope(h.request(Action::Run, &format!("queued-{i}")));
        assert!(h._normal.try_send(message).is_ok());
    }
    let (full, _) = envelope(h.request(Action::Run, "full"));
    assert!(h._normal.try_send(full).is_err());
    let (pause, _) = envelope(h.request(Action::Pause, "reserved"));
    assert!(h._urgent.try_send(pause).is_ok());
    let (full, _) = envelope(h.request(Action::Pause, "full-reserved"));
    assert!(h._urgent.try_send(full).is_err());
    h.owner.dispose().await.unwrap();
}
#[tokio::test]
async fn stopped_inflight_instruction_is_unknown_and_reaped_before_reset() {
    let mut h = Harness::new();
    h.create().await;
    let step = h.submit(Action::Step, "step").await;
    let stopped = h.submit(Action::Stop, "stop").await.await.unwrap().unwrap();
    assert_eq!(stopped["ack"], "outcome_unknown");
    assert_eq!(stopped["code"], "command_outcome_unknown");
    assert_eq!(stopped["session"]["state"], "stopped");
    assert_eq!(stopped["session"]["execution_state_known"], false);
    assert_eq!(
        step.await.unwrap().unwrap_err().reason.code,
        Code::CommandOutcomeUnknown
    );
    assert_eq!(h.ledger.live.load(Ordering::SeqCst), 0);
    let stale = h.request(Action::Pause, "stale");
    let reset = h.submit(Action::Reset, "reset").await;
    assert_eq!(h.ledger.spawned.load(Ordering::SeqCst), 2);
    assert_eq!(h.view().run_generation, Decimal(2));
    let (old, old_result) = envelope(stale);
    h.owner.handle(old).await;
    assert_eq!(
        old_result.await.unwrap().unwrap_err().reason.code,
        Code::StaleGeneration
    );
    h.finish(0).await;
    let result = reset.await.unwrap().unwrap();
    assert_eq!(result["session"]["executed_count"], "0");
    assert!(h.view().records.is_empty());
    h.owner.dispose().await.unwrap();
}
#[tokio::test]
async fn reset_drops_old_exchange_and_old_controls_cannot_touch_replacement() {
    let mut h = Harness::new();
    h.create().await;
    let old = h.request(Action::Stop, "old-stop");
    let step = h.submit(Action::Step, "step").await;
    let reset = h.submit(Action::Reset, "reset").await;
    assert!(step.await.unwrap().is_err());
    assert_eq!(h.ledger.reaped.load(Ordering::SeqCst), 1);
    h.finish(0).await;
    reset.await.unwrap().unwrap();
    let before = h.view().control_revision;
    h.clock.set(59_999);
    let (message, receive) = envelope(old);
    h.owner.handle(message).await;
    assert_eq!(
        receive.await.unwrap().unwrap_err().reason.code,
        Code::StaleGeneration
    );
    assert_eq!(h.view().control_revision, before);
    assert_eq!(h.view().state, State::Paused);
    assert_eq!(h.view().executed_count, Decimal(0));
    h.owner.dispose().await.unwrap();
}
#[tokio::test]
async fn expiration_is_exact_includes_pauses_and_finishes_one_admitted_instruction() {
    let mut h = Harness::new();
    h.create().await;
    h.clock.set(59_999);
    h.owner.check_time().await;
    assert_eq!(h.view().state, State::Paused);
    h.clock.set(60_000);
    h.owner.check_time().await;
    assert_eq!(h.view().state, State::Expired);
    assert_eq!(h.dispatches(), 0);
    assert_eq!(h.ledger.live.load(Ordering::SeqCst), 0);
    let mut h = Harness::new();
    h.create().await;
    h.clock.set(59_999);
    let step = h.submit(Action::Step, "last-step").await;
    h.clock.set(60_000);
    h.owner.check_time().await;
    assert_eq!(h.view().state, State::Stopping);
    h.finish(1).await;
    let result = step.await.unwrap().unwrap();
    assert_eq!(result["session"]["state"], "expired");
    assert_eq!(result["session"]["executed_count"], "1");
    assert_eq!(result["session"]["execution_state_known"], true);
    assert_eq!(h.dispatches(), 1);
    assert_eq!(h.view().recorder.stats.expired, Decimal(0));
}
#[tokio::test]
async fn cancellation_before_admission_is_inert_after_admission_is_not_rollback() {
    let mut h = Harness::new();
    h.create().await;
    let request = h.request(Action::Step, "cancelled");
    let (message, receive) = envelope(request);
    drop(receive);
    h.owner.handle(message).await;
    assert_eq!(h.dispatches(), 0);
    let receive = h.submit(Action::Step, "admitted").await;
    drop(receive);
    h.finish(1).await;
    assert_eq!(h.dispatches(), 1);
    assert_eq!(h.view().executed_count, Decimal(1));
    assert_eq!(h.view().last_command.as_ref().unwrap().ack, Ack::Completed);
    h.owner.dispose().await.unwrap();
}
#[tokio::test]
async fn malformed_reply_retires_without_retry_and_preserves_confirmed_evidence() {
    let mut h = Harness::new();
    h.create().await;
    let step = h.submit(Action::Step, "step").await;
    h.finish(2).await;
    assert_eq!(
        step.await.unwrap().unwrap_err().reason.code,
        Code::CommandOutcomeUnknown
    );
    assert_eq!(h.view().state, State::Failed);
    assert!(!h.view().execution_state_known);
    assert_eq!(h.view().executed_count, Decimal(0));
    assert_eq!(h.dispatches(), 1);
    assert_eq!(h.ledger.live.load(Ordering::SeqCst), 0);
    assert!(
        h.submit(Action::Step, "retry")
            .await
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(h.dispatches(), 1);
}
#[tokio::test]
async fn recorder_loss_keeps_live_state_known_and_does_not_join_history() {
    let mut h = Harness::new();
    h.create().await;
    let first = h.submit(Action::Step, "one").await;
    h.finish(1).await;
    first.await.unwrap().unwrap();
    let second = h.submit(Action::Step, "two").await;
    let mut reply = golden_reply(&h.owner.session.as_ref().unwrap().spec, 2);
    reply.view.retained_count = Decimal(1);
    reply.view.stats.recorded = Decimal(1);
    reply.view.stats.full = Decimal(1);
    reply.view.transition = None;
    reply.view.recorder_result = Some(RecorderResult::Full);
    h.owner.exchange = None;
    h.owner.complete(Ok(reply)).await;
    second.await.unwrap().unwrap();
    assert_eq!(h.view().executed_count, Decimal(2));
    assert_eq!(h.view().records.len(), 1);
    assert!(h.view().execution_state_known);
    assert_eq!(
        h.view().current_snapshot,
        Some(golden_snapshot(Fixture::Register, 2))
    );
    h.owner.dispose().await.unwrap();
}
#[tokio::test]
async fn disposal_failure_blocks_replacement_and_counter_exhaustion_never_dispatches() {
    let mut h = Harness::new();
    h.create().await;
    h.ledger.refuse_reap.store(true, Ordering::SeqCst);
    assert!(h.submit(Action::Stop, "stop").await.await.unwrap().is_err());
    assert!(h.view().disposal_failed);
    assert!(
        h.submit(Action::Reset, "reset")
            .await
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(h.ledger.spawned.load(Ordering::SeqCst), 1);
    h.ledger.refuse_reap.store(false, Ordering::SeqCst);
    let closed = h.submit(Action::Close, "close").await.await.unwrap();
    assert!(closed.unwrap()["session"].is_null());
    assert_eq!(h.ledger.live.load(Ordering::SeqCst), 0);
    let mut h = Harness::new();
    h.create().await;
    h.owner.session.as_mut().unwrap().next_request = u64::MAX;
    assert!(
        h.submit(Action::Step, "overflow")
            .await
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(h.dispatches(), 0);
    assert_eq!(h.view().state, State::Failed);
}
#[tokio::test]
async fn failed_reset_or_close_keeps_its_identity_and_retries_through_the_api() {
    for action in [Action::Reset, Action::Close] {
        let mut h = Harness::new();
        h.create().await;
        h.ledger.refuse_reap.store(true, Ordering::SeqCst);
        for attempt in ["first", "second"] {
            let error = h.submit(action, attempt).await.await.unwrap().unwrap_err();
            assert_ne!(error.reason.code, Code::StaleGeneration, "{action:?}");
            assert!(h.view().disposal_failed);
            assert_eq!(h.view().state, State::Failed);
            assert_eq!(h.view().termination_reason, Some("disposal_failed"));
            assert_eq!(h.view().run_generation, Decimal(1));
        }
        // One helper at a time: an unreaped child still blocks Create.
        let (create, created) = envelope(h.request(Action::Create, "create"));
        h.owner.handle(create).await;
        assert!(created.await.unwrap().is_err());
        assert_eq!(h.ledger.spawned.load(Ordering::SeqCst), 1);
        h.ledger.refuse_reap.store(false, Ordering::SeqCst);
        let retried = h.submit(action, "retry").await;
        assert_eq!(
            h.ledger.live.load(Ordering::SeqCst),
            usize::from(action == Action::Reset)
        );
        if action == Action::Reset {
            assert_eq!(h.view().run_generation, Decimal(2));
            assert!(!h.view().disposal_failed);
            h.finish(0).await;
            assert_eq!(
                retried.await.unwrap().unwrap()["session"]["state"],
                "paused"
            );
            h.owner.dispose().await.unwrap();
        } else {
            assert!(retried.await.unwrap().unwrap()["session"].is_null());
            h.create().await;
            assert_eq!(h.ledger.spawned.load(Ordering::SeqCst), 2);
            h.owner.dispose().await.unwrap();
        }
    }
}
#[tokio::test]
async fn terminal_states_and_reasons_survive_later_stop_and_pause() {
    async fn settle(h: &mut Harness, expected: State, reason: &str) {
        for action in [Action::Stop, Action::Pause, Action::Stop] {
            let view = h.submit(action, "late").await.await.unwrap().unwrap();
            assert_eq!(view["ack"], "completed");
            assert_eq!(view["session"]["state"], json!(expected));
            assert_eq!(view["session"]["termination_reason"], reason);
        }
        assert_eq!(h.ledger.live.load(Ordering::SeqCst), 0);
    }
    let mut h = Harness::new();
    h.create().await;
    for count in 1..=9 {
        let result = h.submit(Action::Step, &format!("step-{count}")).await;
        h.finish(count).await;
        result.await.unwrap().unwrap();
    }
    settle(&mut h, State::Halted, "halt").await;
    // Stop admitted exactly at the deadline observes expiry first.
    let mut h = Harness::new();
    h.create().await;
    h.clock.set(60_000);
    settle(&mut h, State::Expired, "expired").await;
    let mut h = Harness::new();
    h.create().await;
    h.clock.set(100);
    h.owner.check_time().await;
    h.clock.set(99);
    h.owner.check_time().await;
    settle(&mut h, State::Failed, "clock_rollback").await;
    // A failed reap after HALT keeps the run halted; disposal is separate.
    let mut h = Harness::new();
    h.create().await;
    for count in 1..=9 {
        if count == 9 {
            h.ledger.refuse_reap.store(true, Ordering::SeqCst);
        }
        let result = h.submit(Action::Step, &format!("step-{count}")).await;
        h.finish(count).await;
        let _ = result.await.unwrap();
    }
    assert_eq!(h.view().state, State::Halted);
    assert_eq!(h.view().termination_reason, Some("halt"));
    assert!(h.view().disposal_failed);
    h.ledger.refuse_reap.store(false, Ordering::SeqCst);
    let stopped = h
        .submit(Action::Stop, "retry")
        .await
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stopped["session"]["state"], "halted");
    assert_eq!(stopped["session"]["disposal_failed"], false);
    assert_eq!(h.ledger.live.load(Ordering::SeqCst), 0);
}
#[tokio::test]
async fn pause_keeps_reporting_startup_and_expiry_until_they_settle() {
    let mut h = Harness::new();
    let create = h.submit(Action::Create, "create").await;
    let pause = h.submit(Action::Pause, "pause-starting").await;
    assert_eq!(h.view().state, State::Starting);
    h.finish(0).await;
    assert_eq!(create.await.unwrap().unwrap()["session"]["state"], "paused");
    assert_eq!(pause.await.unwrap().unwrap()["session"]["state"], "paused");
    h.clock.set(59_999);
    let step = h.submit(Action::Step, "last-step").await;
    h.clock.set(60_000);
    h.owner.check_time().await;
    assert_eq!(h.view().state, State::Stopping);
    let pause = h.submit(Action::Pause, "pause-expiring").await;
    assert_eq!(h.view().state, State::Stopping);
    h.finish(1).await;
    assert_eq!(step.await.unwrap().unwrap()["session"]["state"], "expired");
    assert_eq!(pause.await.unwrap().unwrap()["session"]["state"], "expired");
    assert_eq!(h.view().termination_reason, Some("expired"));
}

#[tokio::test]
async fn revision_exhaustion_during_blocked_step_preserves_uncertainty() {
    let mut h = Harness::new();
    h.create().await;
    let step = h.submit(Action::Step, "inflight").await;
    h.owner.session.as_mut().unwrap().view.control_revision = Decimal(u64::MAX);
    assert!(
        h.submit(Action::Pause, "overflow-pause")
            .await
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(
        step.await.unwrap().unwrap_err().reason.code,
        Code::CommandOutcomeUnknown
    );
    assert!(!h.view().execution_state_known);
    assert_eq!(h.view().state, State::Failed);
    assert_eq!(h.ledger.live.load(Ordering::SeqCst), 0);
    assert_eq!(h.dispatches(), 1);
    assert_eq!(h.view().control_revision, Decimal(u64::MAX));
}
#[tokio::test]
async fn halt_pause_and_clock_rollback_fail_closed() {
    let mut h = Harness::new();
    h.create().await;
    for count in 1..9 {
        let result = h.submit(Action::Step, &format!("step-{count}")).await;
        h.finish(count).await;
        result.await.unwrap().unwrap();
    }
    let halt = h.submit(Action::Step, "halt").await;
    let pause = h.submit(Action::Pause, "pause-halt").await;
    h.finish(9).await;
    halt.await.unwrap().unwrap();
    assert_eq!(pause.await.unwrap().unwrap()["session"]["state"], "halted");
    assert_eq!(h.view().executed_count, Decimal(9));
    assert_eq!(h.ledger.live.load(Ordering::SeqCst), 0);
    assert!(
        h.submit(Action::Run, "run-halted")
            .await
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(h.dispatches(), 9);
    let mut h = Harness::new();
    h.create().await;
    h.clock.set(100);
    h.owner.check_time().await;
    h.clock.set(99);
    h.owner.check_time().await;
    assert_eq!(h.view().state, State::Failed);
    assert_eq!(h.view().termination_reason, Some("clock_rollback"));
    assert_eq!(h.dispatches(), 0);
}
