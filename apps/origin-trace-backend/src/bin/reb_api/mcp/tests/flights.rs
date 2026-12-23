//! Which of several calls run together, wait for each other or pass.
use super::super::flights::{Cancelled, Flights, Rules};
use super::*;
use serde_json::Value;

/// The queue under the contract's own rules, with a small bound.
fn flights(reads: usize, waiting: usize) -> Flights<u64> {
    let mut spec = specification().unwrap();
    spec["x-reb-mcp"]["calls"]["reads_in_flight"] = json!(reads);
    spec["x-reb-mcp"]["calls"]["waiting_calls"] = json!(waiting);
    Flights::new(Rules::of(&spec, 1000).unwrap())
}

fn send(flights: &mut Flights<u64>, id: &str, tool: &str, action: &str) {
    let message = json!({"method": "tools/call", "params": {
        "name": tool, "arguments": {"body": {"action": action}}
    }});
    let effects = !action.is_empty();
    flights.send(json!(id), message, effects, 10);
}

/// Starts every call that may start, and names them.
fn start(flights: &mut Flights<u64>) -> Vec<String> {
    let mut started = Vec::new();
    while let Some(call) = flights.next() {
        flights.started(&call, call.number);
        started.push(call.id.as_str().unwrap().to_owned());
    }
    started
}

fn land(flights: &mut Flights<u64>, number: u64) -> Option<Value> {
    flights.landed(|handle| *handle == number)
}

#[test]
fn effects_keep_their_order_and_reads_do_not_wait_for_them() {
    let mut flights = flights(8, 8);
    send(
        &mut flights,
        "evaluate",
        "native_console_action",
        "evaluate",
    );
    send(&mut flights, "click", "browser_action", "click");
    send(&mut flights, "health", "get_health", "");
    send(&mut flights, "type", "browser_action", "type");
    assert_eq!(start(&mut flights), ["evaluate", "health"]);
    // What ends or answers the first one passes the ones that wait for it.
    send(&mut flights, "resume", "native_debugger_action", "resume");
    send(&mut flights, "step", "native_debugger_action", "step_over");
    send(
        &mut flights,
        "interrupt",
        "native_console_action",
        "interrupt",
    );
    send(&mut flights, "answer", "browser_action", "answer_dialog");
    assert_eq!(start(&mut flights), ["resume", "interrupt", "answer"]);
    // The debugger's own calls keep their order.
    assert_eq!(land(&mut flights, 4), Some(json!("resume")));
    assert_eq!(start(&mut flights), ["step"]);
    assert_eq!(land(&mut flights, 0), Some(json!("evaluate")));
    // The click was sent first, and still waits for nothing sent after it.
    assert_eq!(start(&mut flights), ["click"]);
    for number in [5, 6, 7] {
        land(&mut flights, number);
    }
    assert_eq!(start(&mut flights), Vec::<String>::new());
    assert_eq!(land(&mut flights, 1), Some(json!("click")));
    assert_eq!(start(&mut flights), ["type"]);
}

#[test]
fn a_call_that_changes_the_session_holds_the_calls_after_it() {
    let mut flights = flights(8, 8);
    send(
        &mut flights,
        "evaluate",
        "native_console_action",
        "evaluate",
    );
    send(&mut flights, "wait", "wait_for_events", "");
    send(&mut flights, "click", "browser_action", "click");
    send(&mut flights, "end", "session_action", "end");
    send(&mut flights, "context", "get_session_context", "");
    assert_eq!(start(&mut flights), ["evaluate", "wait", "end"]);
    land(&mut flights, 3);
    assert_eq!(start(&mut flights), ["context"]);
    // A start ends the session before it, so it waits for the effects sent
    // before it and for the reads that have not started. A read that runs, as
    // "wait" does all along, ends with its session.
    send(&mut flights, "start", "start_live_session", "");
    send(&mut flights, "health", "get_health", "");
    assert_eq!(start(&mut flights), Vec::<String>::new());
    land(&mut flights, 0);
    assert_eq!(start(&mut flights), ["click"]);
    land(&mut flights, 2);
    assert_eq!(start(&mut flights), ["start"]);
    land(&mut flights, 5);
    assert_eq!(start(&mut flights), ["health"]);
}

#[test]
fn the_bound_holds_reads_back_and_refuses_none() {
    let mut flights = flights(2, 3);
    for id in ["a", "b", "c", "d"] {
        send(&mut flights, id, "wait_for_events", "");
    }
    assert_eq!(start(&mut flights), ["a", "b"]);
    assert!(flights.has_room());
    send(&mut flights, "e", "get_health", "");
    assert!(!flights.has_room(), "three calls wait");
    // An effect does not wait for the reads.
    send(&mut flights, "click", "browser_action", "click");
    assert_eq!(start(&mut flights), ["click"]);
    land(&mut flights, 1);
    assert_eq!(start(&mut flights), ["c"]);
    assert!(flights.has_room());
    // Bytes count as well, but one message always fits.
    flights.cancel(&json!("d"));
    flights.cancel(&json!("e"));
    flights.send(json!("big"), json!({"method": "tools/list"}), false, 5000);
    assert!(!flights.has_room());
    flights.cancel(&json!("big"));
    assert!(flights.has_room());
}

#[test]
fn a_cancelled_call_gets_no_answer_and_frees_its_place() {
    let mut flights = flights(8, 8);
    send(
        &mut flights,
        "evaluate",
        "native_console_action",
        "evaluate",
    );
    send(&mut flights, "click", "browser_action", "click");
    send(&mut flights, "type", "browser_action", "type");
    assert_eq!(start(&mut flights), ["evaluate"]);
    assert_eq!(flights.cancel(&json!("click")), Cancelled::Settled);
    // What it does goes on, so the next one waits for its end all the same.
    assert_eq!(flights.cancel(&json!("evaluate")), Cancelled::Finish(0));
    assert_eq!(flights.cancel(&json!("evaluate")), Cancelled::Settled);
    assert_eq!(flights.cancel(&json!("unknown")), Cancelled::Settled);
    assert_eq!(start(&mut flights), Vec::<String>::new());
    assert_eq!(land(&mut flights, 0), None);
    assert_eq!(start(&mut flights), ["type"]);
    land(&mut flights, 2);
    // A read leaves nothing behind.
    send(&mut flights, "wait", "wait_for_events", "");
    assert_eq!(start(&mut flights), ["wait"]);
    assert_eq!(flights.cancel(&json!("wait")), Cancelled::Drop(3));
    assert_eq!(land(&mut flights, 3), None);
    // A start cannot be left half done, so it runs to its end.
    send(&mut flights, "start", "start_live_session", "");
    assert_eq!(start(&mut flights), ["start"]);
    assert_eq!(flights.cancel(&json!("start")), Cancelled::Finish(4));
    assert_eq!(land(&mut flights, 4), None);
    assert!(flights.is_idle());
}

/// Every action the contract lets pass is one its operation has.
#[test]
fn the_contract_names_operations_and_actions_that_exist() {
    fn actions(spec: &Value, schema: &Value, found: &mut Vec<Value>) {
        let schema = crate::resolve(spec, schema).unwrap();
        let action = &schema["properties"]["action"];
        found.extend(action.get("const").cloned());
        found.extend(action["enum"].as_array().into_iter().flatten().cloned());
        for list in ["oneOf", "anyOf", "allOf"] {
            for variant in schema[list].as_array().into_iter().flatten() {
                actions(spec, variant, found);
            }
        }
    }
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let calls = &spec["x-reb-mcp"]["calls"];
    for name in calls["own_order"].as_array().unwrap() {
        assert!(ops.contains_key(name.as_str().unwrap()), "{name}");
    }
    for (name, passing) in calls["at_once"].as_object().unwrap() {
        let body = &ops[name].2["requestBody"]["content"]["application/json"]["schema"];
        let mut known = Vec::new();
        actions(&spec, body, &mut known);
        for action in passing.as_array().unwrap() {
            assert!(known.contains(action), "{name} has no action {action}");
        }
    }
}
