//! Fakes, golden fixtures and codec tests for the owned VM debugger, plus the
//! ignored end-to-end test against the real native helper.
use super::*;
use super::{
    control::Action,
    model::{
        Access, Ack, Decimal, Effect, Evidence, Fixture, GuestValue, Location, MemoryCell, Operand,
        Record, RecorderStats, SessionView, Snapshot, State,
    },
    native::{NativeState, NativeView, RecorderResult, parse_header, require_nullable_fields},
    validate::validate_native,
};
use serde_json::json;
use std::sync::{
    Mutex as StdMutex,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};

#[derive(Default)]
struct ManualClock(AtomicU64);
impl ManualClock {
    fn set(&self, millis: u64) {
        self.0.store(millis, Ordering::SeqCst);
    }
}
impl Clock for ManualClock {
    fn now(&self) -> Duration {
        Duration::from_millis(self.0.load(Ordering::SeqCst))
    }
}
#[derive(Default)]
struct Ledger {
    requests: StdMutex<Vec<WireRequest>>,
    live: AtomicUsize,
    spawned: AtomicUsize,
    reaped: AtomicUsize,
    refuse_reap: AtomicBool,
}
struct FakeFactory(Arc<Ledger>);
struct FakeChild {
    ledger: Arc<Ledger>,
    reaped: bool,
}
impl Factory for FakeFactory {
    fn available(&self) -> bool {
        true
    }
    fn spawn(&self, _: &SpawnSpec) -> Result<(Box<dyn NativeChild>, String)> {
        assert_eq!(
            self.0.live.fetch_add(1, Ordering::SeqCst),
            0,
            "second live helper"
        );
        self.0.spawned.fetch_add(1, Ordering::SeqCst);
        Ok((
            Box::new(FakeChild {
                ledger: self.0.clone(),
                reaped: false,
            }),
            "a".repeat(64),
        ))
    }
}
impl NativeChild for FakeChild {
    fn exchange(&self, request: WireRequest) -> Exchange {
        self.ledger.requests.lock().unwrap().push(request);
        // Explicit reply barrier. Tests release it through complete(); no
        // sleep, scheduler race, or generated native output is the oracle.
        Box::pin(std::future::pending())
    }
    fn dispose(&mut self) -> Disposal<'_> {
        Box::pin(async move {
            if self.ledger.refuse_reap.load(Ordering::SeqCst) {
                return Err(
                    Error::new(503, "Synthetic reap failure").with_code(Code::ApplicationFailed)
                );
            }
            if !self.reaped {
                self.reaped = true;
                self.ledger.reaped.fetch_add(1, Ordering::SeqCst);
                self.ledger.live.fetch_sub(1, Ordering::SeqCst);
            }
            Ok(())
        })
    }
    fn diagnostics(&self) -> Diagnostics {
        Diagnostics::default()
    }
}
struct Harness {
    owner: Owner,
    clock: Arc<ManualClock>,
    ledger: Arc<Ledger>,
    _normal: mpsc::Sender<Envelope>,
    _urgent: mpsc::Sender<Envelope>,
    _shutdown: watch::Sender<bool>,
}
impl Harness {
    fn new() -> Self {
        let clock = Arc::new(ManualClock::default());
        let ledger = Arc::new(Ledger::default());
        let (normal_tx, normal) = mpsc::channel(7);
        let (urgent_tx, urgent) = mpsc::channel(1);
        let (shutdown_tx, shutdown) = watch::channel(false);
        let (published, _) = watch::channel(PublicView {
            schema: SCHEMA,
            available: true,
            unavailable_reason: None,
            backend_instance_id: "test-instance".into(),
            session: None,
            command_id: None,
            ack: None,
        });
        Self {
            owner: Owner {
                factory: Arc::new(FakeFactory(ledger.clone())),
                clock: clock.clone(),
                instance: "test-instance".into(),
                normal,
                urgent,
                shutdown,
                published,
                session: None,
                child: None,
                exchange: None,
                pending: None,
                pause: None,
                next_session: 1,
                next_generation: 1,
            },
            clock,
            ledger,
            _normal: normal_tx,
            _urgent: urgent_tx,
            _shutdown: shutdown_tx,
        }
    }
    fn request(&self, action: Action, command: &str) -> ControlRequest {
        let mut value = json!({"action":action,"command_id":command});
        if action == Action::Create {
            value["fixture"] = json!("register");
        } else {
            let view = &self.owner.session.as_ref().unwrap().view;
            for key in [
                "backend_instance_id",
                "session_id",
                "run_id",
                "run_generation",
            ] {
                value[key] = serde_json::to_value(view).unwrap()[key].clone();
            }
            if matches!(action, Action::Run | Action::Step) {
                value["expected_control_revision"] = json!(view.control_revision);
            }
            if action == Action::Step {
                value["expected_executed_count"] = json!(view.executed_count);
            }
        }
        ControlRequest::parse(&serde_json::to_vec(&value).unwrap()).unwrap()
    }
    async fn submit(&mut self, action: Action, command: &str) -> oneshot::Receiver<Result<Value>> {
        let (message, receive) = envelope(self.request(action, command));
        self.owner.handle(message).await;
        receive
    }
    async fn create(&mut self) {
        let mut receive = self.submit(Action::Create, "create").await;
        assert!(matches!(
            receive.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        self.finish(0).await;
        assert_eq!(
            receive.await.unwrap().unwrap()["session"]["state"],
            "paused"
        );
    }
    async fn finish(&mut self, count: u64) {
        self.owner.exchange = None;
        let spec = &self.owner.session.as_ref().unwrap().spec;
        self.owner.complete(Ok(golden_reply(spec, count))).await;
    }
    fn dispatches(&self) -> usize {
        self.ledger
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.operation == 2)
            .count()
    }
    fn view(&self) -> &SessionView {
        &self.owner.session.as_ref().unwrap().view
    }
}
fn envelope(request: ControlRequest) -> (Envelope, oneshot::Receiver<Result<Value>>) {
    let (reply, receive) = oneshot::channel();
    (Envelope { request, reply }, receive)
}
fn observed(bits: u64) -> GuestValue {
    GuestValue {
        bits: Decimal(bits),
        evidence: Evidence::Observed,
    }
}
// Independent fixed expected states, not a call into either interpreter.
fn golden_snapshot(fixture: Fixture, count: u64) -> Snapshot {
    let mut state = Snapshot::initial(fixture);
    state.pc = Decimal(PCS[count as usize]);
    state.halted = count == 9;
    if fixture == Fixture::Register {
        if count >= 1 {
            state.registers[0] = observed(if count >= 3 { 12 } else { 7 });
        }
        if count >= 2 {
            state.registers[1] = observed(5);
        }
        if count >= 5 {
            state.registers[2] = observed(12);
        }
    } else {
        state.stack = match count {
            0 | 4 => vec![],
            1 => vec![observed(7)],
            2 => vec![observed(7), observed(5)],
            _ => vec![observed(12)],
        };
    }
    if count >= 4 {
        state.memory = vec![MemoryCell {
            guest_address: Decimal(16),
            value: observed(12),
        }];
    }
    state
}
fn golden_record(fixture: Fixture, count: u64) -> Record {
    let slot = if fixture == Fixture::Register {
        Location::Register
    } else {
        Location::Stack
    };
    let operand = |location, index, bits| Operand {
        location,
        index: Decimal(index),
        value: observed(bits),
    };
    let effect = |access, location, index, value| Effect {
        access,
        location,
        index: Decimal(index),
        value,
    };
    let mut operands = vec![];
    let mut effects = vec![];
    match count {
        1 | 2 => {
            let bits = if count == 1 { 7 } else { 5 };
            operands.push(operand(Location::Immediate, 0, bits));
            effects.push(effect(Access::Write, slot, count - 1, observed(bits)));
        }
        3 => {
            operands = vec![operand(slot, 0, 7), operand(slot, 1, 5)];
            effects = vec![
                effect(Access::Read, slot, 0, observed(7)),
                effect(Access::Read, slot, 1, observed(5)),
                effect(Access::Write, slot, 0, observed(12)),
            ];
            if fixture == Fixture::Stack {
                effects.push(effect(Access::Write, slot, 1, GuestValue::unknown()));
            }
        }
        4 => {
            operands.push(operand(slot, 0, 12));
            effects = vec![
                effect(Access::Read, slot, 0, observed(12)),
                effect(Access::Write, Location::Memory, 16, observed(12)),
            ];
            if fixture == Fixture::Stack {
                effects.push(effect(Access::Write, slot, 0, GuestValue::unknown()));
            }
        }
        5 => {
            operands.push(operand(Location::Memory, 16, 12));
            effects = vec![
                effect(Access::Read, Location::Memory, 16, observed(12)),
                effect(
                    Access::Write,
                    slot,
                    if fixture == Fixture::Register { 2 } else { 0 },
                    observed(12),
                ),
            ];
        }
        6 | 8 => {
            let index = if fixture == Fixture::Register { 2 } else { 0 };
            operands = vec![
                operand(slot, index, 12),
                operand(Location::Immediate, 0, 10),
            ];
            effects.push(effect(Access::Read, slot, index, observed(12)));
        }
        7 => operands.push(operand(Location::Immediate, 0, 8)),
        9 => (),
        _ => panic!("invalid golden instruction"),
    }
    Record {
        sequence: Decimal(count),
        tick: Decimal(count),
        opcode: [1, 1, 2, 3, 4, 5, 6, 7, 8][count as usize - 1],
        opcode_evidence: Evidence::Observed,
        partial: false,
        operands,
        effects,
        before: golden_snapshot(fixture, count - 1),
        after: golden_snapshot(fixture, count),
    }
}
fn golden_reply(spec: &SpawnSpec, count: u64) -> NativeReply {
    NativeReply {
        status: 0,
        view: NativeView {
            schema: "reb-owned-vm-helper-v1".into(),
            fixture: spec.fixture,
            program_id: spec.fixture.program().into(),
            fixture_revision: 1,
            session_id: Decimal(spec.session),
            document_id: Decimal(1),
            invocation_id: Decimal(spec.generation),
            run_generation: Decimal(spec.generation),
            state: if count == 9 {
                NativeState::Halted
            } else {
                NativeState::Paused
            },
            executed_count: Decimal(count),
            retained_count: Decimal(count),
            snapshot: golden_snapshot(spec.fixture, count),
            transition: if count == 0 {
                None
            } else {
                Some(golden_record(spec.fixture, count))
            },
            recorder_result: if count == 0 {
                None
            } else {
                Some(RecorderResult::Recorded)
            },
            stats: RecorderStats {
                attempted: Decimal(count),
                recorded: Decimal(count),
                ..RecorderStats::default()
            },
            tick_units: "monotonic-nanoseconds".into(),
        },
    }
}
#[test]
fn decimal_and_control_decoding_are_strict_and_lossless() {
    for valid in ["0", "1", "9007199254740993", "18446744073709551615"] {
        let n: Decimal = serde_json::from_value(json!(valid)).unwrap();
        assert_eq!(serde_json::to_value(n).unwrap(), json!(valid));
    }
    for invalid in [
        json!(0),
        json!(""),
        json!("00"),
        json!("01"),
        json!("+1"),
        json!("-1"),
        json!(" 1"),
        json!("1e3"),
        json!("18446744073709551616"),
    ] {
        assert!(serde_json::from_value::<Decimal>(invalid).is_err());
    }
    assert!(
        ControlRequest::parse(br#"{"action":"create","command_id":"a","fixture":"register"}"#)
            .is_ok()
    );
    for invalid in [
        br#"{"action":"create","command_id":"a","fixture":"register","fixture":"stack"}"#.as_slice(),
        br#"{"action":"create","command_id":"a","fixture":"register","script":"1+1"}"#,
        br#"{"action":"create","command_id":"a","fixture":"register","run_generation":null}"#,
        br#"{"action":"create","command_id":"a","fixture":"register","expected_executed_count":"0"}"#,
        br#"{"action":"step","command_id":"a"}"#,
        br#"{"action":"create","command_id":"a","fixture":"external"}"#,
    ] { assert!(ControlRequest::parse(invalid).is_err()); }
    assert!(ControlRequest::parse(&vec![b' '; BODY_LIMIT + 1]).is_err());
}
#[test]
fn independent_checked_in_goldens_match_the_rust_test_oracle() {
    let goldens: Value = serde_json::from_str(include_str!(
        "../../../../tools/fixtures/owned-vm-golden-transitions-v1.json"
    ))
    .unwrap();
    for fixture in [Fixture::Register, Fixture::Stack] {
        let expected = &goldens[fixture.name()];
        assert_eq!(
            expected["initial"],
            serde_json::to_value(golden_snapshot(fixture, 0)).unwrap()
        );
        for count in 1..=9 {
            let mut record = expected["transitions"][count as usize - 1].clone();
            record["tick"] = json!(count.to_string());
            assert_eq!(
                record,
                serde_json::to_value(golden_record(fixture, count)).unwrap()
            );
        }
    }
}
#[test]
fn selectors_and_response_header_fail_closed() {
    let query = "backend_instance_id=b&session_id=s&run_id=r&run_generation=1";
    assert!(TraceSelector::parse(query).is_ok());
    for invalid in [
        format!("{query}&run_id=r"),
        format!("{query}&extra=x"),
        query.replace("run_id=r", "run_id=%FF"),
        query.replace("run_id=r", "run_id=%"),
        query.replace("run_generation=1", "run_generation=01"),
    ] {
        assert!(TraceSelector::parse(&invalid).is_err());
    }
    let mut header = [0u8; 24];
    header[..4].copy_from_slice(&MAGIC.to_le_bytes());
    header[4..6].copy_from_slice(&1u16.to_le_bytes());
    header[8..16].copy_from_slice(&99u64.to_le_bytes());
    header[16..20].copy_from_slice(&(REPLY_LIMIT as u32).to_le_bytes());
    assert_eq!(parse_header(&header, 99).unwrap(), (0, REPLY_LIMIT));
    assert!(parse_header(&header, 98).is_err());
    for offset in [0, 4, 6, 20] {
        let mut wrong = header;
        wrong[offset] = 255;
        assert!(parse_header(&wrong, 99).is_err());
    }
    header[16..20].copy_from_slice(&((REPLY_LIMIT + 1) as u32).to_le_bytes());
    assert!(parse_header(&header, 99).is_err());
}
#[test]
fn native_codec_rejects_unknown_duplicate_or_impossible_data() {
    assert!(require_nullable_fields(br#"{}"#).is_err());
    assert!(require_nullable_fields(br#"{"transition":null}"#).is_err());
    assert!(require_nullable_fields(br#"{"recorder_result":null}"#).is_err());
    assert!(require_nullable_fields(br#"{"transition":null,"recorder_result":null}"#).is_ok());
    let snapshot = serde_json::to_string(&Snapshot::initial(Fixture::Register)).unwrap();
    assert!(
        serde_json::from_str::<Snapshot>(
            &snapshot.replace("\"pc\":\"0\"", "\"pc\":\"0\",\"pc\":\"1\"")
        )
        .is_err()
    );
    assert!(
        serde_json::from_str::<Snapshot>(&snapshot.replace("\"pc\":", "\"unexpected\":0,\"pc\":"))
            .is_err()
    );
    assert!(serde_json::from_str::<Snapshot>(&snapshot.replace("observed", "confirmed")).is_err());
    let mut s = Snapshot::initial(Fixture::Register);
    s.registers[0].bits = Decimal(u64::MAX);
    assert!(!s.valid(Fixture::Register));
    s.registers[0].evidence = Evidence::Observed;
    assert!(s.valid(Fixture::Register));
    assert_eq!(
        serde_json::to_value(&s).unwrap()["registers"][0]["bits"],
        "18446744073709551615"
    );
    s.memory = vec![
        MemoryCell {
            guest_address: Decimal(16),
            value: observed(1)
        };
        2
    ];
    assert!(!s.valid(Fixture::Register));
    let mut impossible = golden_snapshot(Fixture::Stack, 1);
    impossible.stack.resize(8, observed(7));
    assert!(!impossible.valid_at(Fixture::Stack, 1));
    impossible = golden_snapshot(Fixture::Stack, 1);
    impossible.memory.push(MemoryCell {
        guest_address: Decimal(16),
        value: observed(12),
    });
    assert!(!impossible.valid_at(Fixture::Stack, 1));
    let mut r = golden_record(Fixture::Register, 1);
    r.effects[0].location = Location::Immediate;
    assert!(!r.valid(Fixture::Register));
    r = golden_record(Fixture::Register, 1);
    r.operands.resize(5, r.operands[0].clone());
    assert!(!r.valid(Fixture::Register));
}
#[tokio::test]
async fn public_views_match_openapi_including_starting_and_uncertain_outcomes() {
    let mut h = Harness::new();
    let validate =
        |value: &Value| crate::validation::schema("OwnedVmDebuggerState", value, 500).unwrap();
    validate(&serde_json::to_value(h.owner.snapshot()).unwrap());
    let create = h.submit(Action::Create, "create").await;
    let mut starting = serde_json::to_value(h.owner.snapshot()).unwrap();
    starting["session"]["build_id"] = Value::Null;
    assert!(starting["session"]["initial_snapshot"].is_null());
    assert!(starting["session"]["current_snapshot"].is_null());
    validate(&starting);
    h.finish(0).await;
    validate(&create.await.unwrap().unwrap());
    for action in ["run", "pause", "step", "stop", "reset", "close"] {
        let request = public_request(
            &serde_json::to_value(h.owner.snapshot()).unwrap(),
            action,
            action,
        );
        crate::validation::schema("OwnedVmDebuggerAction", &request, 400).unwrap();
        ControlRequest::parse(&serde_json::to_vec(&request).unwrap()).unwrap();
    }
    let step = h.submit(Action::Step, "step").await;
    let stopped = h.submit(Action::Stop, "stop").await.await.unwrap().unwrap();
    validate(&stopped);
    assert_eq!(stopped["code"], "command_outcome_unknown");
    assert!(step.await.unwrap().is_err());
}
#[tokio::test]
async fn missing_helper_get_is_inert_and_explicit_create_reports_dependency() {
    let root = tempfile::tempdir().unwrap();
    let debugger = OwnedVmDebugger::new(root.path().join("not-built"));
    let first = debugger.state().await.unwrap();
    assert_eq!(first["available"], false);
    assert!(first["session"].is_null());
    for _ in 0..5 {
        assert_eq!(debugger.state().await.unwrap(), first);
    }
    let error = debugger
        .action_bytes(br#"{"action":"create","command_id":"create","fixture":"stack"}"#)
        .await
        .unwrap_err();
    assert_eq!(error.reason.code, Code::DependencyUnavailable);
    assert_eq!(
        debugger.state().await.unwrap()["session"]["state"],
        "failed"
    );
    debugger.stop().await.unwrap();
}
#[tokio::test]
#[ignore = "requires REB_OWNED_VM_TEST_HELPER pointing to the built native helper"]
async fn owned_vm_real_helper_control_and_independent_goldens() {
    let path = PathBuf::from(
        std::env::var_os("REB_OWNED_VM_TEST_HELPER").expect("Set REB_OWNED_VM_TEST_HELPER"),
    );
    let debugger = OwnedVmDebugger::new(path);
    for fixture in [Fixture::Register, Fixture::Stack] {
        let mut view = debugger
            .action_bytes(
                &serde_json::to_vec(
                    &json!({"action":"create","command_id":"create","fixture":fixture}),
                )
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(view["session"]["state"], "paused");
        assert_eq!(view["session"]["executed_count"], "0");
        assert_eq!(
            view["session"]["initial_snapshot"],
            serde_json::to_value(golden_snapshot(fixture, 0)).unwrap()
        );
        for count in 1..=9 {
            let request = public_request(&view, "step", &format!("step-{count}"));
            view = debugger
                .action_bytes(&serde_json::to_vec(&request).unwrap())
                .await
                .unwrap();
            assert_eq!(
                view["session"]["current_snapshot"],
                serde_json::to_value(golden_snapshot(fixture, count)).unwrap()
            );
            let mut observed_record = view["session"]["records"][count as usize - 1].clone();
            observed_record["tick"] = json!(count.to_string());
            assert_eq!(
                observed_record,
                serde_json::to_value(golden_record(fixture, count)).unwrap()
            );
        }
        assert_eq!(view["session"]["state"], "halted");
        let reset = public_request(&view, "reset", "reset");
        view = debugger
            .action_bytes(&serde_json::to_vec(&reset).unwrap())
            .await
            .unwrap();
        assert_eq!(view["session"]["executed_count"], "0");
        let run = public_request(&view, "run", "run");
        view = debugger
            .action_bytes(&serde_json::to_vec(&run).unwrap())
            .await
            .unwrap();
        assert_eq!(view["session"]["executed_count"], "0");
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                view = debugger.state().await.unwrap();
                if view["session"]["executed_count"]
                    .as_str()
                    .unwrap()
                    .parse::<u64>()
                    .unwrap()
                    >= 2
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let pause = public_request(&view, "pause", "pause");
        view = debugger
            .action_bytes(&serde_json::to_vec(&pause).unwrap())
            .await
            .unwrap();
        assert_eq!(view["session"]["state"], "paused");
        let paused = view["session"]["current_snapshot"].clone();
        let count = view["session"]["executed_count"].clone();
        tokio::time::sleep(Duration::from_millis(600)).await;
        let inert = debugger.state().await.unwrap();
        assert_eq!(inert["session"]["current_snapshot"], paused);
        assert_eq!(inert["session"]["executed_count"], count);
        let step = public_request(&view, "step", "after-pause");
        view = debugger
            .action_bytes(&serde_json::to_vec(&step).unwrap())
            .await
            .unwrap();
        let close = public_request(&view, "close", "close");
        assert!(
            debugger
                .action_bytes(&serde_json::to_vec(&close).unwrap())
                .await
                .unwrap()["session"]
                .is_null()
        );
    }
    debugger.stop().await.unwrap();
}
fn public_request(view: &Value, action: &str, command: &str) -> Value {
    let mut value = json!({"action":action,"command_id":command});
    for key in [
        "backend_instance_id",
        "session_id",
        "run_id",
        "run_generation",
    ] {
        value[key] = view["session"][key].clone();
    }
    if matches!(action, "run" | "step") {
        value["expected_control_revision"] = view["session"]["control_revision"].clone();
    }
    if action == "step" {
        value["expected_executed_count"] = view["session"]["executed_count"].clone();
    }
    value
}

mod lifecycle;
mod owner_loop;
