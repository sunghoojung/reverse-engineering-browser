//! Owner select-loop ordering tests: replies, timeouts, due ticks and urgent
//! controls competing for admission.
use super::*;

// These tests run the actual select loop with all competing events already
// queued. Reply/admission probes inspect the competing response channel at
// the linearization point, so executor wake order cannot hide a regression.
type QueuedResult = Arc<StdMutex<Option<oneshot::Receiver<Result<Value>>>>>;
struct AdmissionOrderChild {
    child: Box<dyn NativeChild>,
    normal_result: QueuedResult,
    admitted: StdMutex<Option<oneshot::Sender<()>>>,
}
impl NativeChild for AdmissionOrderChild {
    fn exchange(&self, request: WireRequest) -> Exchange {
        if request.operation == 2 {
            assert!(
                matches!(
                    self.normal_result
                        .lock()
                        .unwrap()
                        .as_mut()
                        .unwrap()
                        .try_recv(),
                    Err(oneshot::error::TryRecvError::Empty)
                ),
                "normal queue won before an already-due tick"
            );
            self.admitted
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .send(())
                .unwrap();
        }
        self.child.exchange(request)
    }
    fn dispose(&mut self) -> Disposal<'_> {
        self.child.dispose()
    }
    fn diagnostics(&self) -> Diagnostics {
        self.child.diagnostics()
    }
}
#[tokio::test]
async fn owner_loop_settles_ready_reply_and_timeout_before_rejected_urgent_queue() {
    for timed_out in [false, true] {
        let mut h = Harness::new();
        h.create().await;
        let step = h.submit(Action::Step, "step").await;
        let mut stale = h.request(Action::Pause, "stale-urgent");
        stale.backend_instance_id = Some("previous-backend".into());
        let (message, receive) = envelope(stale);
        let urgent_result: QueuedResult = Arc::new(StdMutex::new(Some(receive)));
        assert!(h._urgent.try_send(message).is_ok());
        let observation = urgent_result.clone();
        let reply = golden_reply(&h.owner.session.as_ref().unwrap().spec, 1);
        h.owner.exchange = Some(Box::pin(async move {
            assert!(
                matches!(
                    observation.lock().unwrap().as_mut().unwrap().try_recv(),
                    Err(oneshot::error::TryRecvError::Empty)
                ),
                "urgent rejection starved a ready exchange"
            );
            if timed_out {
                Err(uncertain(Cause::Timeout))
            } else {
                Ok(reply)
            }
        }));
        let task = tokio::spawn(h.owner.run());
        // Timeout is only a deadlock guard. The test oracle is the channel
        // state checked inside the ready exchange before any await/yield.
        let settled = tokio::time::timeout(Duration::from_secs(5), step)
            .await
            .unwrap()
            .unwrap();
        if timed_out {
            assert_eq!(
                settled.unwrap_err().reason.code,
                Code::CommandOutcomeUnknown
            );
        } else {
            assert_eq!(settled.unwrap()["session"]["executed_count"], "1");
        }
        let receive = urgent_result.lock().unwrap().take().unwrap();
        assert_eq!(
            receive.await.unwrap().unwrap_err().reason.code,
            Code::StaleGeneration
        );
        h._shutdown.send(true).unwrap();
        task.await.unwrap().unwrap();
        assert_eq!(h.ledger.live.load(Ordering::SeqCst), 0);
        assert_eq!(
            h.ledger
                .requests
                .lock()
                .unwrap()
                .iter()
                .filter(|r| r.operation == 2)
                .count(),
            1
        );
    }
}
#[tokio::test]
async fn owner_loop_admits_due_tick_before_saturated_normal_queue() {
    let mut h = Harness::new();
    h.create().await;
    h.submit(Action::Run, "run").await.await.unwrap().unwrap();
    h.clock.set(250);
    let (first, receive) = envelope(h.request(Action::Run, "queued-first"));
    let normal_result: QueuedResult = Arc::new(StdMutex::new(Some(receive)));
    assert!(h._normal.try_send(first).is_ok());
    let mut rest = Vec::new();
    for i in 0..6 {
        let (message, receive) = envelope(h.request(Action::Run, &format!("queued-{i}")));
        assert!(h._normal.try_send(message).is_ok());
        rest.push(receive);
    }
    let (admitted, admission) = oneshot::channel();
    let child = h.owner.child.take().unwrap();
    h.owner.child = Some(Box::new(AdmissionOrderChild {
        child,
        normal_result: normal_result.clone(),
        admitted: StdMutex::new(Some(admitted)),
    }));
    let task = tokio::spawn(h.owner.run());
    tokio::time::timeout(Duration::from_secs(5), admission)
        .await
        .unwrap()
        .unwrap();
    let receive = normal_result.lock().unwrap().take().unwrap();
    assert!(receive.await.unwrap().is_err());
    for receive in rest {
        assert!(receive.await.unwrap().is_err());
    }
    h._shutdown.send(true).unwrap();
    task.await.unwrap().unwrap();
    assert_eq!(h.ledger.live.load(Ordering::SeqCst), 0);
    assert_eq!(
        h.ledger
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.operation == 2)
            .count(),
        1
    );
}
#[tokio::test]
async fn owner_loop_admits_pause_before_an_already_due_tick() {
    let mut h = Harness::new();
    h.create().await;
    h.submit(Action::Run, "run").await.await.unwrap().unwrap();
    h.clock.set(250);
    let (pause, receive) = envelope(h.request(Action::Pause, "pause-before-tick"));
    assert!(h._urgent.try_send(pause).is_ok());
    let task = tokio::spawn(h.owner.run());
    let paused = tokio::time::timeout(Duration::from_secs(5), receive)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(paused["session"]["state"], "paused");
    assert_eq!(paused["session"]["executed_count"], "0");
    assert_eq!(
        h.ledger
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.operation == 2)
            .count(),
        0
    );
    h._shutdown.send(true).unwrap();
    task.await.unwrap().unwrap();
    assert_eq!(h.ledger.live.load(Ordering::SeqCst), 0);
}
