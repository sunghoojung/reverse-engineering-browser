//! The contract engine driven directly and through its peer: breakpoints,
//! stepping, scopes, selection, quiet mode, and the lease the browser holds.

use super::commands::Outcome;
use super::*;
use crate::native_debugger_pause::{
    BREAKPOINT_LIMIT, NativeDebuggerPause, PROPERTY_PAGE, Peer,
    wire::{
        OP_EVALUATE_ON_FRAME, OP_GET_PROPERTIES, OP_PAUSE, OP_PAUSE_ON_EXCEPTIONS,
        OP_RELEASE_LEASE, OP_REMOVE_BREAKPOINT, OP_RESUME, OP_SELECT_DOCUMENT, OP_SET_BREAKPOINT,
        OP_STEP_INTO, OP_STEP_OUT, OP_STEP_OVER,
    },
};
use std::time::Duration;

fn authorized() -> Engine {
    let mut engine = Engine::new();
    let outcome = engine.command(
        OP_SELECT_DOCUMENT,
        FIXTURE_TARGET,
        0,
        &json!({"action": "select_document", "confirm_pause": true}),
    );
    assert_eq!(outcome.status, Status::Ok);
    engine
}

fn run(engine: &mut Engine, op: u16, lease: u64, body: Value) -> Outcome {
    let target = engine.target();
    engine.command(op, target, lease, &body)
}

/// Runs the page on the way the peer's clock does, so a test sees what a
/// client sees: the reply first, then the next pause.
fn settle(engine: &mut Engine) {
    for _ in 0..64 {
        if !engine.pump() {
            break;
        }
    }
}

fn conditional(engine: &mut Engine, condition: &str) -> u64 {
    let outcome = run(
        engine,
        OP_SET_BREAKPOINT,
        0,
        json!({"action": "set_breakpoint", "script_id": FIXTURE_SCRIPT_ID, "line": 7,
            "column": 4, "condition": condition, "confirm_pause": true}),
    );
    assert_eq!(outcome.status, Status::Ok);
    outcome.breakpoint["breakpoint_id"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .expect("a set breakpoint has an id")
}

/// The names a frame's local scope holds, so a test reads a scope the way
/// the interface does rather than reaching into the engine.
fn locals(engine: &mut Engine, frame: usize) -> Vec<(String, String)> {
    let lease = engine.lease_id().expect("a pause holds a lease");
    let id = engine.pause.as_ref().expect("paused").frames[frame]["scopes"][0]["object_id"]
        .as_str()
        .expect("a local scope has an object id")
        .to_owned();
    let outcome = run(
        engine,
        OP_GET_PROPERTIES,
        lease,
        json!({"action": "get_properties", "object_id": id, "offset": 0}),
    );
    assert_eq!(outcome.status, Status::Ok);
    outcome.properties["items"]
        .as_array()
        .expect("a page of properties")
        .iter()
        .map(|item| {
            (
                item["name"].as_str().unwrap_or_default().to_owned(),
                item["text"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

#[test]
fn an_unarmed_fixture_runs_to_the_end() {
    let mut engine = authorized();
    engine.run();
    assert!(engine.finished() && !engine.is_paused());
    assert_eq!(engine.state_value()["pause"], Value::Null);
    assert_eq!(engine.state_value()["lease"], Value::Null);
}

#[test]
fn a_conditional_breakpoint_pauses_on_its_iteration_only() {
    let mut engine = authorized();
    let id = conditional(&mut engine, "item === 2");
    engine.run();
    assert!(engine.is_paused());
    let state = engine.state_value();
    assert_eq!(state["pause"]["reason"], "breakpoint");
    assert_eq!(state["pause"]["breakpoint_id"], id.to_string());
    assert_eq!(state["pause"]["frames"][0]["function_name"], "collect");
    assert_eq!(state["pause"]["frames"][0]["line"], 7);
    assert_eq!(state["pause"]["frames"][1]["function_name"], "(anonymous)");
    assert_eq!(state["pause"]["frames_recorded"], 2);
    assert_eq!(state["lease"]["state"], "active");
    // A hit is a pause, as in DevTools: the condition was evaluated on
    // every iteration and matched once. total is 1 after the first.
    assert_eq!(state["breakpoints"][0]["hits"], 1);
    let scope = locals(&mut engine, 0);
    assert!(scope.contains(&("item".into(), "2".into())));
    assert!(scope.contains(&("total".into(), "1".into())));
    assert!(
        !scope.iter().any(|(name, _)| name.starts_with('#')),
        "the peer's loop cursor is not page state"
    );
}

#[test]
fn a_condition_that_throws_never_pauses_and_its_row_says_so() {
    let mut engine = authorized();
    conditional(&mut engine, "missing === 2");
    assert_eq!(
        engine.state_value()["breakpoints"][0]["condition_error"],
        Value::Null
    );
    engine.run();
    assert!(engine.finished() && !engine.is_paused());
    assert_eq!(
        engine.state_value()["breakpoints"][0]["condition_error"],
        "ReferenceError: missing is not defined"
    );
}

#[test]
fn a_condition_that_cannot_be_compiled_is_refused_with_the_reason() {
    let mut engine = authorized();
    for source in ["item ===", "=== 2", "item item", "'open"] {
        let outcome = run(
            &mut engine,
            OP_SET_BREAKPOINT,
            0,
            json!({"action": "set_breakpoint", "script_id": FIXTURE_SCRIPT_ID, "line": 7,
                "column": 4, "condition": source, "confirm_pause": true}),
        );
        assert_eq!(outcome.status, Status::InvalidInput, "{source}");
        let reason = outcome.reason.expect("a refusal says why");
        assert!(reason.starts_with("SyntaxError: "), "{source}: {reason}");
    }
    assert_eq!(engine.state_value()["breakpoints"], json!([]));
    conditional(&mut engine, "items[0] + total === item");
}

#[test]
fn a_breakpoint_by_url_stops_in_the_script_of_that_url() {
    let mut engine = authorized();
    let by_url = |url: &str| {
        json!({"action": "set_breakpoint", "url": url, "line": 7, "column": 4,
            "confirm_pause": true})
    };
    let waiting = run(
        &mut engine,
        OP_SET_BREAKPOINT,
        0,
        by_url("https://fixture.test/later.js"),
    );
    assert_eq!(waiting.breakpoint["script_id"], 0);
    assert_eq!(waiting.breakpoint["resolved"], false);
    let bound = run(
        &mut engine,
        OP_SET_BREAKPOINT,
        0,
        by_url(FIXTURE_SCRIPT_URL),
    );
    assert_eq!(bound.breakpoint["script_id"], FIXTURE_SCRIPT_ID);
    assert_eq!(bound.breakpoint["url"], FIXTURE_SCRIPT_URL);
    engine.run();
    assert_eq!(
        engine.state_value()["pause"]["breakpoint_id"],
        bound.breakpoint["breakpoint_id"]
    );
}

#[test]
fn a_logpoint_records_its_message_and_leaves_the_page_running() {
    let mut engine = authorized();
    run(
        &mut engine,
        OP_SET_BREAKPOINT,
        0,
        json!({"action": "set_breakpoint", "script_id": FIXTURE_SCRIPT_ID, "line": 7,
            "column": 4, "log_message": "item {item} total {total}", "confirm_pause": true}),
    );
    engine.run();
    settle(&mut engine);
    assert!(engine.finished() && !engine.is_paused());
    // One literal console.log argument each time, as the browser sends
    // it: this contract interpolates nothing into a logpoint message.
    assert_eq!(engine.logpoints(), ["item {item} total {total}"; 3]);
    assert_eq!(engine.state_value()["breakpoints"][0]["hits"], 0);
}

#[test]
fn stepping_walks_into_out_of_and_over_a_call() {
    let mut engine = authorized();
    conditional(&mut engine, "item === 2");
    engine.run();
    let lease = engine.lease_id().expect("a pause holds a lease");

    let outcome = run(
        &mut engine,
        OP_STEP_INTO,
        lease,
        json!({"action": "step_into"}),
    );
    // The reply says the page resumed and carries no pause: the next one
    // is a later fact, read from the state once the page has run.
    assert!(outcome.resumed && !engine.is_paused());
    settle(&mut engine);
    let state = engine.state_value();
    assert_eq!(state["pause"]["reason"], "step");
    assert_eq!(state["pause"]["frames"][0]["function_name"], "add");
    assert_eq!(state["pause"]["frames"][0]["line"], 2);
    assert_eq!(state["pause"]["frames_recorded"], 3);
    assert_ne!(
        state["lease"]["lease_id"],
        lease.to_string(),
        "a step takes a fresh lease"
    );
    assert_eq!(
        locals(&mut engine, 0),
        [
            ("a".to_owned(), "1".to_owned()),
            ("b".to_owned(), "2".to_owned())
        ]
    );

    let lease = engine.lease_id().expect("the step paused again");
    run(
        &mut engine,
        OP_STEP_OUT,
        lease,
        json!({"action": "step_out"}),
    );
    settle(&mut engine);
    let state = engine.state_value();
    assert_eq!(state["pause"]["frames"][0]["function_name"], "collect");
    assert_eq!(
        state["pause"]["frames"][0]["line"], 6,
        "the call returned to the loop"
    );
    assert_eq!(state["pause"]["frames_recorded"], 2);

    // Stepping over never enters add: the loop header, the call, the next
    // header, then the return, all in the one frame.
    let mut lines = Vec::new();
    for _ in 0..3 {
        let lease = engine.lease_id().expect("the step paused again");
        run(
            &mut engine,
            OP_STEP_OVER,
            lease,
            json!({"action": "step_over"}),
        );
        settle(&mut engine);
        let state = engine.state_value();
        assert_eq!(state["pause"]["frames_recorded"], 2);
        lines.push(
            state["pause"]["frames"][0]["line"]
                .as_u64()
                .unwrap_or_default(),
        );
    }
    assert_eq!(lines, [7, 6, 9]);

    let lease = engine.lease_id().expect("the step paused again");
    let outcome = run(&mut engine, OP_RESUME, lease, json!({"action": "resume"}));
    assert!(outcome.resumed && !engine.is_paused());
    settle(&mut engine);
    assert!(engine.finished());
    assert_eq!(engine.state_value()["lease"]["state"], "released");
}

#[test]
fn a_stale_lease_is_refused_and_never_applied_to_the_next_pause() {
    let mut engine = authorized();
    // An unconditional line breakpoint in the loop pauses three times.
    run(
        &mut engine,
        OP_SET_BREAKPOINT,
        0,
        json!({"action": "set_breakpoint", "script_id": FIXTURE_SCRIPT_ID, "line": 7,
            "column": 4, "confirm_pause": true}),
    );
    engine.run();
    let first = engine.lease_id().expect("a pause holds a lease");
    run(&mut engine, OP_RESUME, first, json!({"action": "resume"}));
    settle(&mut engine);
    assert!(engine.is_paused(), "the next iteration pauses again");
    let outcome = run(&mut engine, OP_RESUME, first, json!({"action": "resume"}));
    assert_eq!(outcome.status, Status::StaleLease);
    assert!(engine.is_paused(), "the second pause was not resumed");
}

#[test]
fn evaluating_on_a_frame_reads_and_writes_the_paused_page() {
    let mut engine = authorized();
    conditional(&mut engine, "item === 2");
    engine.run();
    let lease = engine.lease_id().expect("a pause holds a lease");
    let read = run(
        &mut engine,
        OP_EVALUATE_ON_FRAME,
        lease,
        json!({"action": "evaluate_on_frame", "call_frame_index": 0,
            "expression": "total + item"}),
    );
    assert_eq!(read.status, Status::Ok);
    assert_eq!(read.value["text"], "3");
    assert_eq!(read.value["threw"], false);

    let write = run(
        &mut engine,
        OP_EVALUATE_ON_FRAME,
        lease,
        json!({"action": "evaluate_on_frame", "call_frame_index": 0,
            "expression": "total = 40"}),
    );
    assert_eq!(write.status, Status::Ok);
    assert!(locals(&mut engine, 0).contains(&("total".into(), "40".into())));

    let threw = run(
        &mut engine,
        OP_EVALUATE_ON_FRAME,
        lease,
        json!({"action": "evaluate_on_frame", "call_frame_index": 0,
            "expression": "nope.length"}),
    );
    assert_eq!(threw.status, Status::EvaluationError);
    assert_eq!(threw.value["threw"], true);
    assert!(
        threw.value["text"]
            .as_str()
            .unwrap_or_default()
            .contains("not defined")
    );

    let past = run(
        &mut engine,
        OP_EVALUATE_ON_FRAME,
        lease,
        json!({"action": "evaluate_on_frame", "call_frame_index": 9,
            "expression": "total"}),
    );
    assert_eq!(past.status, Status::Limit);

    // The page really changed: the sum carries the written value on.
    let outcome = run(&mut engine, OP_RESUME, lease, json!({"action": "resume"}));
    assert!(outcome.resumed);
}

#[test]
fn properties_page_and_stop() {
    let mut engine = authorized();
    conditional(&mut engine, "item === 2");
    engine.run();
    let lease = engine.lease_id().expect("a pause holds a lease");
    let global = engine.pause.as_ref().expect("paused").frames[0]["scopes"][1]["object_id"]
        .as_str()
        .expect("a global scope has an object id")
        .to_owned();
    let page = run(
        &mut engine,
        OP_GET_PROPERTIES,
        lease,
        json!({"action": "get_properties", "object_id": global, "offset": 0}),
    );
    let table = page.properties["items"]
        .as_array()
        .expect("a page")
        .iter()
        .find(|item| item["name"] == "table")
        .and_then(|item| item["object_id"].as_str())
        .expect("an array property can be expanded")
        .to_owned();

    let first = run(
        &mut engine,
        OP_GET_PROPERTIES,
        lease,
        json!({"action": "get_properties", "object_id": table, "offset": 0}),
    );
    assert_eq!(first.properties["total"], 201);
    assert_eq!(
        first.properties["items"].as_array().expect("a page").len(),
        PROPERTY_PAGE
    );
    assert_eq!(first.properties["next_offset"], "64");

    let last = run(
        &mut engine,
        OP_GET_PROPERTIES,
        lease,
        json!({"action": "get_properties", "object_id": table, "offset": 192}),
    );
    assert_eq!(last.properties["next_offset"], Value::Null);
    assert_eq!(
        last.properties["items"].as_array().expect("a page").len(),
        9
    );

    let unknown = run(
        &mut engine,
        OP_GET_PROPERTIES,
        lease,
        json!({"action": "get_properties", "object_id": "99999", "offset": 0}),
    );
    assert_eq!(unknown.status, Status::UnknownObject);
}

/// A WebAssembly memory view has more rows than any answer could hold: only
/// the rows of the page are made, and the count is the real one.
#[test]
fn an_object_of_any_size_opens_a_page_at_a_time() {
    let mut engine = authorized();
    conditional(&mut engine, "item === 2");
    engine.run();
    let lease = engine.lease_id().expect("a pause holds a lease");
    let mut read = |object: &Value, offset: i64, limit: usize| {
        let outcome = run(
            &mut engine,
            OP_GET_PROPERTIES,
            lease,
            json!({"action": "get_properties", "object_id": object, "offset": offset,
                "limit": limit}),
        );
        assert_eq!(outcome.status, Status::Ok);
        outcome.properties
    };
    let global = read(&json!("1"), 0, 64);
    let row = |page: &Value, name: &str| {
        let rows = page["items"].as_array().expect("rows");
        rows.iter()
            .find(|row| row["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("no {name} in {page}"))
    };
    let heap = row(&global, "heap")["object_id"].clone();
    let last = read(&heap, FIXTURE_HEAP - 1000, 1024);
    assert_eq!(last["total"], FIXTURE_HEAP + 1);
    assert_eq!(last["items"].as_array().expect("rows").len(), 1001);
    assert_eq!(last["next_offset"], Value::Null);
    assert_eq!(last["items"][999]["text"], (FIXTURE_HEAP - 1).to_string());
    let first = read(&heap, 0, 1024);
    assert_eq!(first["next_offset"], "1024");

    // What is not a value is not `undefined`, what a Map holds is not empty,
    // and a string that is not Unicode says how much of it is not.
    assert_eq!(row(&global, "later")["kind"], "unavailable");
    assert_eq!(row(&global, "torn")["lone_surrogates"], 1);
    let jar = read(&row(&global, "jar")["object_id"], 0, 64);
    assert_eq!(jar["items"][0]["slot"], "internal");
    let entries = read(&jar["items"][0]["object_id"], 0, 64);
    assert_eq!(entries["total"], 2);
    assert_eq!(entries["items"][1]["text"], "\"b => 2\"");
}

#[test]
fn navigation_clears_the_authorization_and_retires_the_generation() {
    let mut engine = authorized();
    conditional(&mut engine, "item === 2");
    engine.run();
    let lease = engine.lease_id().expect("a pause holds a lease");
    let retired = engine.target();
    engine.navigate();
    assert!(!engine.is_paused());
    let state = engine.state_value();
    assert_eq!(state["document"], Value::Null);
    assert_eq!(state["active_indication"], Value::Null);
    assert_eq!(state["last_clear"], "navigated");
    assert_eq!(state["breakpoints"].as_array().expect("a list").len(), 0);
    assert_eq!(state["lease"]["state"], "released");
    assert_ne!(engine.target(), retired);

    // The retired generation is gone, whatever the command.
    for op in [OP_RESUME, OP_SELECT_DOCUMENT] {
        let outcome = engine.command(
            op,
            retired,
            lease,
            &json!({"action": "resume", "confirm_pause": true}),
        );
        assert_eq!(outcome.status, Status::StaleDocument, "op {op}");
    }
    // The current generation exists but nothing selected it.
    let current = engine.target();
    let outcome = engine.command(OP_RESUME, current, lease, &json!({"action": "resume"}));
    assert_eq!(outcome.status, Status::NotAuthorized);
}

#[test]
fn an_expired_lease_resumes_the_page_and_says_so() {
    let mut engine = authorized();
    conditional(&mut engine, "item === 2");
    engine.run();
    let lease = engine.lease_id().expect("a pause holds a lease");
    engine.expire_lease();
    assert!(!engine.is_paused());
    let state = engine.state_value();
    assert_eq!(state["lease"]["state"], "expired");
    assert_eq!(state["lease"]["expires_in_ms"], 0);
    assert_eq!(state["pause"], Value::Null);
    assert_eq!(state["document"]["target_id"], FIXTURE_TARGET.to_string());
    assert_eq!(state["active_indication"], "Debugger active (detectable)");
    let outcome = run(&mut engine, OP_RESUME, lease, json!({"action": "resume"}));
    assert_eq!(outcome.status, Status::NotPaused);
    // The page runs on from where it stopped rather than being abandoned.
    settle(&mut engine);
    assert!(engine.finished());
}

/// The deadline belongs to the browser: a pause no client ever asks about
/// is still resumed, and the lease says the browser did it.
#[test]
fn a_pause_nobody_observes_is_resumed_by_the_deadline() {
    let peer = Peer::spawn(Engine::new()).expect("the contract peer starts");
    peer.with_engine(|engine| {
        engine.set_lease_limit_ms(40);
    });
    let pause = NativeDebuggerPause::new(Some(peer.socket().to_path_buf()));
    pause
        .action(
            &json!({"action": "select_document", "target_id": FIXTURE_TARGET.to_string(),
            "confirm_pause": true}),
        )
        .expect("the peer answered");
    pause
        .action(
            &json!({"action": "set_breakpoint", "target_id": FIXTURE_TARGET.to_string(),
            "script_id": FIXTURE_SCRIPT_ID, "line": 7, "column": 4,
            "condition": "item === 2", "confirm_pause": true}),
        )
        .expect("the peer answered");
    // The page runs and stops with nobody holding the pause.
    peer.with_engine(|engine| engine.run());
    assert!(peer.with_engine(|engine| engine.is_paused()));
    let deadline = Instant::now() + Duration::from_secs(5);
    while peer.with_engine(|engine| engine.is_paused()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        !peer.with_engine(|engine| engine.is_paused()),
        "the browser's own clock resumed the page"
    );
    let state = pause.state();
    assert_eq!(state["lease"]["state"], "expired");
    assert_eq!(state["paused"], false);
}

/// Losing the socket is not a way to keep a page paused: the deadline is
/// the browser's and it runs whether or not anything can reach it.
#[test]
fn a_pause_outlives_the_client_only_until_the_deadline() {
    let peer = Peer::spawn(Engine::new()).expect("the contract peer starts");
    peer.with_engine(|engine| {
        engine.set_lease_limit_ms(40);
        engine.command(
            OP_SELECT_DOCUMENT,
            FIXTURE_TARGET,
            0,
            &json!({"action": "select_document", "confirm_pause": true}),
        );
        engine.command(
            OP_SET_BREAKPOINT,
            FIXTURE_TARGET,
            0,
            &json!({"action": "set_breakpoint", "script_id": FIXTURE_SCRIPT_ID, "line": 7,
                "column": 4, "condition": "item === 2", "confirm_pause": true}),
        );
        engine.run();
    });
    assert!(peer.with_engine(|engine| engine.is_paused()));
    let deadline = Instant::now() + Duration::from_secs(5);
    while peer.with_engine(|engine| engine.is_paused()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!peer.with_engine(|engine| engine.is_paused()));
    assert!(peer.with_engine(|engine| engine.state_value()["lease"]["state"] == "expired"));
}

/// A same-process iframe is an ordinary selection: the inspector session
/// belongs to the local root either way.
#[test]
fn a_same_process_iframe_can_be_selected() {
    let mut engine = Engine::new();
    let child = engine.child_target();
    let outcome = engine.command(
        OP_SELECT_DOCUMENT,
        child,
        0,
        &json!({"action": "select_document", "confirm_pause": true}),
    );
    assert_eq!(outcome.status, Status::Ok);
    let state = engine.state_value();
    assert_eq!(state["document"]["target_id"], child.to_string());
    assert_eq!(state["document"]["frame"], "child");
    assert_eq!(state["active_indication"], "Debugger active (detectable)");
    // The top document is a current document that nothing selected.
    let top = engine.target();
    let outcome = engine.command(
        OP_PAUSE,
        top,
        0,
        &json!({"action": "pause",
        "confirm_pause": true}),
    );
    assert_eq!(outcome.status, Status::NotAuthorized);
}

/// Replacing a selection resumes and disarms the one it replaced; the old
/// document is never left paused with nothing able to reach it.
#[test]
fn replacing_a_selection_while_paused_resumes_and_disarms_the_old_one() {
    let mut engine = authorized();
    conditional(&mut engine, "item === 2");
    engine.run();
    assert!(engine.is_paused());
    let child = engine.child_target();
    let outcome = engine.command(
        OP_SELECT_DOCUMENT,
        child,
        0,
        &json!({"action": "select_document", "confirm_pause": true}),
    );
    assert_eq!(outcome.status, Status::Ok);
    // The reply is the new selection's own state, which is what a fresh
    // session in the browser answers. That the replaced document was let
    // go is visible in the state below, not in this reply.
    assert!(!outcome.resumed);
    assert!(
        !engine.is_paused(),
        "the replaced document is not left paused"
    );
    let state = engine.state_value();
    assert_eq!(state["document"]["target_id"], child.to_string());
    assert_eq!(state["breakpoints"], json!([]), "nothing stays armed");
    assert_eq!(state["lease"], Value::Null, "the new selection holds none");
    assert_eq!(
        state["last_clear"],
        Value::Null,
        "the new selection is clean"
    );
    // The client of the replaced document finds its own here.
    assert_eq!(state["replaced_document"], FIXTURE_TARGET.to_string());
    engine.navigate();
    assert_eq!(engine.state_value()["replaced_document"], Value::Null);
}

#[test]
fn exceptions_pause_only_in_the_mode_the_researcher_set() {
    let mut engine = authorized();
    assert!(!engine.throw(false));
    run(
        &mut engine,
        OP_PAUSE_ON_EXCEPTIONS,
        0,
        json!({"action": "pause_on_exceptions", "mode": "uncaught", "confirm_pause": true}),
    );
    assert!(
        !engine.throw(true),
        "a caught throw does not pause in uncaught mode"
    );
    assert!(engine.throw(false));
    let state = engine.state_value();
    assert_eq!(state["pause"]["reason"], "exception");
    assert_eq!(state["pause"]["exception"]["text"], "Error: fixture");
    assert_eq!(state["pause"]["exception"]["uncaught"], true);
    let lease = engine.lease_id().expect("a pause holds a lease");
    run(
        &mut engine,
        OP_RELEASE_LEASE,
        lease,
        json!({"action": "release_lease"}),
    );
    run(
        &mut engine,
        OP_PAUSE_ON_EXCEPTIONS,
        0,
        json!({"action": "pause_on_exceptions", "mode": "all", "confirm_pause": true}),
    );
    assert!(engine.throw(true));
}

#[test]
fn quiet_mode_swallows_the_pages_own_debugger_statement() {
    let mut engine = authorized();
    assert!(engine.state_value()["quiet_mode"] == json!(true));
    assert!(!engine.debugger_statement(), "quiet mode ignores it");
    engine.set_quiet_mode(false);
    assert!(engine.debugger_statement());
    assert_eq!(
        engine.state_value()["pause"]["reason"],
        "debugger_statement"
    );
}

#[test]
fn the_breakpoint_bound_and_the_unconfirmed_and_unauthorized_paths() {
    let mut engine = Engine::new();
    let refused = run(
        &mut engine,
        OP_PAUSE,
        0,
        json!({"action": "pause",
        "confirm_pause": true}),
    );
    assert_eq!(refused.status, Status::NotAuthorized);
    let mut engine = authorized();
    let unconfirmed = run(
        &mut engine,
        OP_SET_BREAKPOINT,
        0,
        json!({"action": "set_breakpoint", "script_id": FIXTURE_SCRIPT_ID, "line": 7,
            "column": 4}),
    );
    assert_eq!(unconfirmed.status, Status::InvalidInput);
    for index in 0..BREAKPOINT_LIMIT {
        let outcome = run(
            &mut engine,
            OP_SET_BREAKPOINT,
            0,
            json!({"action": "set_breakpoint", "script_id": FIXTURE_SCRIPT_ID,
                "line": index + 1, "column": 0, "confirm_pause": true}),
        );
        assert_eq!(outcome.status, Status::Ok);
    }
    let over = run(
        &mut engine,
        OP_SET_BREAKPOINT,
        0,
        json!({"action": "set_breakpoint", "script_id": FIXTURE_SCRIPT_ID, "line": 99,
            "column": 0, "confirm_pause": true}),
    );
    assert_eq!(over.status, Status::Limit);
    let unknown = run(
        &mut engine,
        OP_REMOVE_BREAKPOINT,
        0,
        json!({"action": "remove_breakpoint", "breakpoint_id": "9999"}),
    );
    assert_eq!(unknown.status, Status::UnknownBreakpoint);
}

#[test]
fn the_pause_button_stops_at_the_next_statement() {
    let mut engine = authorized();
    run(
        &mut engine,
        OP_PAUSE,
        0,
        json!({"action": "pause", "confirm_pause": true}),
    );
    assert_eq!(engine.state_value()["pause_pending"], true);
    engine.run();
    assert_eq!(engine.state_value()["pause_pending"], false);
    assert_eq!(engine.state_value()["pause"]["reason"], "pause");
    assert_eq!(engine.state_value()["pause"]["frames"][0]["line"], 11);
}

#[test]
fn a_waiting_pause_is_taken_back_without_a_lease_and_the_breakpoints_stay() {
    let mut engine = authorized();
    conditional(&mut engine, "item === 2");
    let resume =
        |engine: &mut Engine, lease| run(engine, OP_RESUME, lease, json!({"action": "resume"}));
    assert_eq!(resume(&mut engine, 0).status, Status::NotPaused);
    let pause = json!({"action": "pause", "confirm_pause": true});
    run(&mut engine, OP_PAUSE, 0, pause);
    // A lease names one stop, so an old one takes nothing back.
    let old = resume(&mut engine, 7);
    assert_eq!(old.status, Status::NotPaused);
    assert!(old.reason.unwrap().contains("without a lease_id"));
    assert_eq!(engine.state_value()["pause_pending"], true);
    let taken = resume(&mut engine, 0);
    assert_eq!((taken.status, taken.resumed), (Status::Ok, false));
    assert!(taken.reason.unwrap().contains("taken back"));
    assert_eq!(engine.state_value()["pause_pending"], false);
    // The next stop is the breakpoint's, and only its lease ends it.
    engine.run();
    assert_eq!(engine.state_value()["pause"]["reason"], "breakpoint");
    assert_eq!(resume(&mut engine, 0).status, Status::StaleLease);
    assert!(engine.is_paused());
}
