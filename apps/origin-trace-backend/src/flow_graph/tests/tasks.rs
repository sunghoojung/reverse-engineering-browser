//! Task chains: which first frame a task edge enters, where a chain ends
//! uncut, and promise registrations joined to their reactions.
use super::*;

fn async_record(
    digest: &[u8],
    innermost: &[u8],
    recorded: u32,
    asyncs: u16,
    segments: u16,
) -> Vec<u8> {
    let mut p = request_record(digest, innermost, recorded, segments, 0);
    p[20..22].copy_from_slice(&asyncs.to_le_bytes());
    p[22..24].copy_from_slice(&(asyncs + segments).to_le_bytes());
    p
}

#[test]
fn task_edges_enter_only_a_known_first_frame_and_count_each_stack_once() {
    let mut f = Fixture::new();
    let text = "async function a() {\n  await b();\n}\nfunction b() {\n  fetch('/x');\n}\nfunction x() {\n  setTimeout(a);\n}\nfunction r() {\n  r();\n}\nfunction g() {\n  r();\n}\n";
    let at = |needle: &str| text.find(needle).unwrap() as u32;
    let start = |name: &str| at(&format!("function {name}(")) + 9 + name.len() as u32;
    f.artifact("javascript", "https://top.test/app.js", text.as_bytes());
    f.event(
        "script_identity",
        41,
        0,
        7,
        &identity_bytes(1, 2, 50, (0, 0), 99, text.as_bytes()),
    );
    let b = frame(1, 0, 50, at("fetch"), start("b"));
    let x = frame(1, 0, 50, at("setTimeout"), start("x"));
    let scheduler = stack_artifact(1, std::slice::from_ref(&x), &[], &[]);
    let scheduler = hex::decode(f.artifact("stack", "reb-stack:x", &scheduler)).unwrap();
    // 1. `setTimeout(a)` ran `a`, which awaited `b`: the task enters `a`.
    let awaited = frame(3, 0, 50, at("await b"), start("a"));
    let one = stack_artifact(
        2,
        std::slice::from_ref(&b),
        std::slice::from_ref(&awaited),
        &[segment(1, 1, 1, &scheduler)],
    );
    let one = hex::decode(f.artifact("stack", "reb-stack:1", &one)).unwrap();
    f.event(
        "request_initiator_stack",
        41,
        70,
        7,
        &async_record(&one, &b, 1, 1, 1),
    );
    // 2. The timer was scheduled by a walk that stopped at 256 frames (`r`
    //    recursing), itself posted by `g`: no task edge enters that walk.
    let mut deep = vec![x.clone()];
    deep.extend(std::iter::repeat_n(
        frame(1, 0, 50, at("  r();"), start("r")),
        255,
    ));
    let deep = hex::decode(f.artifact(
        "stack",
        "reb-stack:deep",
        &stack_artifact(1, &deep, &[], &[]),
    ))
    .unwrap();
    let g = frame(1, 0, 50, at("  r();\n}\n"), start("g"));
    let poster = hex::decode(f.artifact(
        "stack",
        "reb-stack:g",
        &stack_artifact(1, std::slice::from_ref(&g), &[], &[]),
    ))
    .unwrap();
    let mut bounded = segment(1, 1, 256, &deep);
    bounded[2] = 1;
    let two = stack_artifact(
        2,
        std::slice::from_ref(&b),
        &[],
        &[bounded, segment(5, 1, 1, &poster)],
    );
    let two = hex::decode(f.artifact("stack", "reb-stack:2", &two)).unwrap();
    f.event(
        "request_initiator_stack",
        41,
        71,
        7,
        &request_record(&two, &b, 1, 2, 0),
    );
    // 3. A microtask hop before the same timer: the shared edge keeps it.
    let microtask = segment(9, 6, 0, &[0; 32]);
    let three = stack_artifact(
        2,
        std::slice::from_ref(&b),
        &[],
        &[microtask, segment(1, 1, 1, &scheduler)],
    );
    let three = hex::decode(f.artifact("stack", "reb-stack:3", &three)).unwrap();
    f.event(
        "request_initiator_stack",
        41,
        72,
        7,
        &request_record(&three, &b, 1, 2, 0),
    );
    // 4. A stack whose artifact is missing names no entry.
    f.event(
        "request_initiator_stack",
        41,
        73,
        7,
        &request_record(&[7; 32], &b, 1, 0, 0),
    );
    let graph = graph(&f);
    let id = |name: &str| node(&graph, name)["id"].clone();
    let edges = graph["edges"].as_array().unwrap();
    let between = |from: &str, to: &str| {
        edges
            .iter()
            .filter(|e| e["from"] == id(from) && e["to"] == id(to))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        between("x", "a").len(),
        1,
        "the timer ran the awaiting function"
    );
    assert_eq!(between("a", "b")[0]["kind"], "await");
    let timer = between("x", "b");
    assert_eq!(timer.len(), 1);
    assert_eq!(
        (timer[0]["count"].as_u64(), timer[0]["via"].clone()),
        (Some(2), json!(["microtask"])),
        "stacks 2 and 3 share the edge; the hop is kept"
    );
    // The chain stops at the cut: the poster past it is neither linked nor
    // drawn on this path (its own async_task_stack record would draw it).
    assert!(
        graph["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|n| n["name"] != "g"),
        "nothing enters a walk that stopped at 256 frames"
    );
    assert_eq!(node(&graph, "r")["chain_cut"], true);
    let recursion = &between("r", "r")[0];
    assert_eq!(
        (recursion["stacks"].as_u64(), recursion["count"].as_u64()),
        (Some(1), Some(1)),
        "one stack walking r -> r 254 times counts once"
    );
    assert_eq!(
        node(&graph, "x")["entries"],
        2,
        "stacks 1 and 3 began in x's task"
    );
    assert_eq!(
        (
            node(&graph, "b")["entries"].as_u64(),
            node(&graph, "a")["entries"].as_u64()
        ),
        (Some(0), Some(0))
    );
    assert_eq!(graph["stacks"]["unresolved"]["stack_artifact_missing"], 1);
}

/// A version 3 request stack of the document main thread, with its
/// artifact, for each chain of task segments.
fn document_request(f: &mut Fixture, request: u64, frames: &[Vec<u8>], segments: &[Vec<u8>]) {
    use crate::request_stack::tests::scoped_artifact;
    let artifact = scoped_artifact(41, 1, 0, frames, segments, 0);
    f.artifact("stack", "reb-stack:r", &artifact);
    let mut record = request_record(
        &Sha256::digest(&artifact),
        &frames[0],
        frames.len() as u32,
        segments.len() as u16,
        0,
    );
    record[0] = 3;
    record[80] = 1;
    f.text_event("request_initiated", 41, request, "GET t.test");
    f.event("request_initiator_stack", 41, request, 7, &record);
}

/// A click the browser dispatched (an event segment in state 7
/// `no_script`) and a message whose origin was rejected (state 8) end
/// their chains with that reason: the handler is a known task entry and
/// is not cut. A frameless microtask hop before the end leaves the
/// frames that registered the reaction unknown, which is a cut.
#[test]
fn tasks_no_script_scheduled_end_the_chain_without_a_cut() {
    let mut f = Fixture::new();
    let text = "function onClick() {\n  send();\n}\nfunction send() {\n  fetch('/x');\n}\nfunction onMessage() {\n  send();\n}\nfunction onReaction() {\n  send();\n}\n";
    let at = |needle: &str| text.find(needle).unwrap() as u32;
    let start = |name: &str| at(&format!("function {name}(")) + 9 + name.len() as u32;
    f.artifact("javascript", "https://t.test/app.js", text.as_bytes());
    f.event(
        "script_identity",
        41,
        0,
        7,
        &identity_bytes(1, 2, 10, (0, 0), 99, text.as_bytes()),
    );
    let send = frame(1, 0, 10, at("fetch"), start("send"));
    let caller = |name: &str| {
        let call = text[start(name) as usize..].find("send();").unwrap() as u32 + start(name);
        frame(1, 0, 10, call, start(name))
    };
    let empty = [0u8; 32];
    document_request(
        &mut f,
        1,
        &[send.clone(), caller("onClick")],
        &[segment(8, 7, 0, &empty)],
    );
    document_request(
        &mut f,
        2,
        &[send.clone(), caller("onMessage")],
        &[segment(10, 8, 0, &empty)],
    );
    document_request(
        &mut f,
        3,
        &[send.clone(), caller("onReaction")],
        &[segment(9, 6, 0, &empty), segment(8, 7, 0, &empty)],
    );
    let g = graph(&f);
    assert_eq!(g["coverage"]["malformed_records"], 0, "{}", g["coverage"]);
    let click = node(&g, "onClick");
    assert_eq!(
        (click["entries"].as_u64(), click.get("chain_cut")),
        (Some(1), None),
        "{click}"
    );
    assert_eq!(
        click["chain_ends"],
        json!([{"reason": "no_script", "task": "event", "count": 1}])
    );
    let message = node(&g, "onMessage");
    assert_eq!(message.get("chain_cut"), None);
    assert_eq!(
        message["chain_ends"],
        json!([{"reason": "origin_rejected", "task": "message_port", "count": 1}])
    );
    let reaction = node(&g, "onReaction");
    assert_eq!(
        (reaction["chain_cut"].as_bool(), reaction.get("chain_ends")),
        (Some(true), None)
    );
}

/// With promise registration stacks on, a request in a `.then` reaction
/// names the stack that called `.then` in its microtask segment (kind 9,
/// state 1). That call is a task edge into the reaction, labelled by the
/// registration, and the chain goes on from the registration's
/// outermost frame. A registration that was not retained is a cut.
#[test]
fn promise_registrations_join_their_reaction() {
    use crate::request_stack::tests::scoped_artifact;
    let mut f = Fixture::new();
    let text = "function onClick() {\n  send();\n}\nfunction send() {\n  fetch('/x');\n}\nfunction arm() {\n  p.then(onClick);\n}\nfunction boot() {\n  arm();\n}\nboot();\nfunction later() {\n  send();\n}\n";
    let at = |needle: &str| text.find(needle).unwrap() as u32;
    let start = |name: &str| at(&format!("function {name}(")) + 9 + name.len() as u32;
    f.artifact("javascript", "https://t.test/app.js", text.as_bytes());
    f.event(
        "script_identity",
        41,
        0,
        7,
        &identity_bytes(1, 2, 10, (0, 0), 99, text.as_bytes()),
    );
    let send = frame(1, 0, 10, at("fetch"), start("send"));
    let click = frame(1, 0, 10, at("send();"), start("onClick"));
    let arm = frame(1, 0, 10, at("p.then"), start("arm"));
    let boot = frame(1, 2, 10, at("boot();\nfunction later"), 0);
    let registered = scoped_artifact(41, 1, 0, &[arm.clone(), boot], &[], 0);
    let digest = hex::decode(f.artifact("stack", "reb-stack:then", &registered)).unwrap();
    let mut record = scheduling_record(9, 2, &digest, &arm);
    (record[0], record[6], record[80]) = (2, 1, 1);
    f.event("async_task_stack", 41, 0, 6, &record);
    let mut then = segment(9, 1, 2, &digest);
    then[3] = 1;
    document_request(&mut f, 1, &[send.clone(), click], &[then]);
    // The same kind of reaction whose registration stack was not retained.
    let later = frame(1, 0, 10, at("send();\n}\n"), start("later"));
    let mut lost = segment(9, 4, 2, &[9; 32]);
    lost[3] = 1;
    document_request(&mut f, 2, &[send, later], &[lost]);
    let g = graph(&f);
    assert_eq!(g["coverage"]["malformed_records"], 0, "{}", g["coverage"]);
    let joined = edge(&g, "arm", "onClick");
    assert_eq!(
        (
            joined["kind"].as_str(),
            joined["task"].as_str(),
            joined["label"].as_str()
        ),
        (Some("task"), Some("microtask"), Some("Promise.then"))
    );
    assert_eq!(joined["sites"][0]["line"], 8, "the .then call");
    assert_eq!(node(&g, "onClick").get("chain_cut"), None);
    assert_eq!(node(&g, "later")["chain_cut"], true);
    assert_eq!(
        g["stacks"]["unresolved"]["segment_not_retained"],
        Value::Null
    );
    // The chain goes on to the top-level script that called boot.
    let top = g["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["top_level"] == true)
        .unwrap();
    assert_eq!(top["entries"], 2, "this request and arm's own record");
}

/// A load the browser started in a later task: no frame was walked, so the
/// request hangs from the script that had asked for it, and the tasks before
/// that script lead into it.
#[test]
fn a_load_started_later_hangs_from_the_script_that_asked() {
    use crate::request_stack::tests::scoped_artifact;
    let mut f = Fixture::new();
    let text = "function load() {\n  new Image().src = '/late';\n}\nfunction plan() {\n  setTimeout(load, 5);\n}\n";
    let at = |needle: &str| text.find(needle).unwrap() as u32;
    f.artifact("javascript", "https://t.test/app.js", text.as_bytes());
    f.event(
        "script_identity",
        41,
        0,
        7,
        &identity_bytes(1, 2, 10, (0, 0), 99, text.as_bytes()),
    );
    let load = frame(1, 0, 10, at("src"), at("load(") + 4);
    let plan = frame(1, 0, 10, at("setTimeout"), at("plan(") + 4);
    let mut stored = |frames: &[Vec<u8>], segments: &[Vec<u8>]| {
        let bytes = scoped_artifact(41, 1, 0, frames, segments, 0);
        f.artifact("stack", "reb-stack:x", &bytes);
        Sha256::digest(&bytes)
    };
    let planned = stored(std::slice::from_ref(&plan), &[]);
    let asked = stored(std::slice::from_ref(&load), &[]);
    let digest = stored(&[], &[segment(8, 1, 1, &asked), segment(1, 1, 1, &planned)]);
    let mut record = request_record(&digest, &load, 0, 2, 0);
    (record[0], record[5], record[28], record[80]) = (4, 0x20, 0, 1);
    f.event("request_initiated", 41, 1, 7, b"GET t.test");
    f.event("request_initiator_stack", 41, 1, 7, &record);
    let g = graph(&f);
    assert_eq!(g["coverage"]["malformed_records"], 0, "{}", g["coverage"]);
    assert_eq!(g["stacks"]["distinct"], 1);
    let id = |name: &str| node(&g, name)["id"].clone();
    let edges = g["edges"].as_array().unwrap();
    let edge = |kind: &str| edges.iter().find(|edge| edge["kind"] == kind).unwrap();
    assert_eq!(edge("request")["from"], id("load"), "{edges:?}");
    let task = edge("task");
    assert_eq!((&task["from"], &task["to"]), (&id("plan"), &id("load")));
    assert!(
        !g["not_shown"]
            .to_string()
            .contains("a load the browser started")
    );
}
