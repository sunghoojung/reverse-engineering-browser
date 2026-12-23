//! Stack scopes: a stack resolved in its own process, worker isolate or
//! service worker isolate.
use super::*;

/// Two renderers (two tabs of one site) record byte-identical version 1
/// scheduling stacks, whose script 50 is a different script in each.
/// Each request is drawn as scheduled in its own process: one decode of
/// the shared bytes never carries the first stack's process to the next.
#[test]
fn identical_older_segments_resolve_in_each_stack_own_process() {
    let mut f = Fixture::new();
    let first = "function go() {\n  fetch('/a');\n}\nfunction a1() {\n  setTimeout(go);\n}\n";
    let second = "function go() {\n  fetch('/b');\n}\nfunction b1() {\n  setTimeout(go);\n}\n";
    let at = |needle: &str| first.find(needle).unwrap() as u32;
    let start = |name: &str| at(&format!("function {name}(")) + 9 + name.len() as u32;
    for (process, text) in [(41, first), (42, second)] {
        f.artifact("javascript", "https://top.test/app.js", text.as_bytes());
        f.event(
            "script_identity",
            process,
            0,
            7,
            &identity_bytes(1, 2, 50, (0, 0), 99, text.as_bytes()),
        );
    }
    let go = frame(1, 0, 50, at("fetch"), start("go"));
    let timer = frame(1, 0, 50, at("setTimeout"), start("a1"));
    let scheduler = stack_artifact(1, std::slice::from_ref(&timer), &[], &[]);
    let scheduler = hex::decode(f.artifact("stack", "reb-stack:t", &scheduler)).unwrap();
    let stack = stack_artifact(
        2,
        std::slice::from_ref(&go),
        &[],
        &[segment(1, 1, 1, &scheduler)],
    );
    let stack = hex::decode(f.artifact("stack", "reb-stack:go", &stack)).unwrap();
    for process in [41, 42] {
        f.event(
            "request_initiator_stack",
            process,
            70,
            7,
            &request_record(&stack, &go, 1, 1, 0),
        );
    }
    let g = graph(&f);
    let nodes = g["nodes"].as_array().unwrap();
    let contexts = g["contexts"].as_array().unwrap();
    let at_process = |name: &str, process: u64| {
        nodes
            .iter()
            .find(|node| {
                node["name"] == name
                    && contexts[node["context"].as_u64().unwrap() as usize]["process_id"] == process
            })
            .unwrap_or_else(|| panic!("no node {name} in process {process}"))["id"]
            .clone()
    };
    let task = |from: &Value, to: &Value| {
        g["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|edge| edge["from"] == *from && edge["to"] == *to && edge["kind"] == "task")
    };
    let (go41, go42) = (at_process("go", 41), at_process("go", 42));
    let (a1, b1) = (at_process("a1", 41), at_process("b1", 42));
    assert!(task(&a1, &go41) && task(&b1, &go42), "{}", g["edges"]);
    assert!(
        !task(&a1, &go42),
        "no edge between processes that never interacted"
    );
    // Only records from before the stack scope: what they could not hold.
    assert_eq!(
        g["not_shown"][0],
        "worker and worklet stacks (stacks are walked on the document main thread only)"
    );
    assert_eq!(g["not_shown"][1], "MessagePort and worker messages");
    let late = g["not_shown"].as_array().unwrap().last().unwrap();
    assert!(
        late.as_str()
            .unwrap()
            .contains("a load the browser started")
    );
}

#[test]
fn worker_stacks_resolve_in_their_own_isolate() {
    use crate::request_stack::tests::scoped_artifact;
    let mut f = Fixture::new();
    // Script 7 is a different script in the page and in the worker.
    let page = "function post() {\n  port.postMessage(1);\n}\n";
    let worker = "let n = 0;\nfunction inWorker() {\n  fetch('/w');\n}\n";
    let at = |text: &str, needle: &str| text.find(needle).unwrap() as u32;
    let post = frame(1, 0, 7, at(page, "port"), at(page, "() {"));
    let work = frame(1, 0, 7, at(worker, "fetch"), at(worker, "() {"));
    f.artifact("javascript", "https://app.test/page.js", page.as_bytes());
    f.artifact(
        "javascript",
        "https://app.test/worker.js",
        worker.as_bytes(),
    );
    let mut worker_identity = identity_bytes(1, 0x02, 7, (0, 0), 98, worker.as_bytes());
    worker_identity[0] = 2;
    worker_identity[72] = 2;
    worker_identity[80..88].copy_from_slice(&0x77u64.to_le_bytes());
    f.event(
        "script_identity",
        41,
        0,
        7,
        &identity_bytes(1, 0x02, 7, (0, 0), 99, page.as_bytes()),
    );
    f.event("script_identity", 41, 0, 0x77, &worker_identity);
    // The page posted to a port; the worker's request ran in its handler.
    let posted = scoped_artifact(41, 1, 0, std::slice::from_ref(&post), &[], 0);
    f.artifact("stack", "reb-stack:posted", &posted);
    let carried = segment(10, 1, 1, &Sha256::digest(&posted));
    let stack = scoped_artifact(41, 2, 0x77, std::slice::from_ref(&work), &[carried], 0);
    f.artifact("stack", "reb-stack:worker", &stack);
    let mut record = request_record(&Sha256::digest(&stack), &work, 1, 1, 0);
    record[0] = 3;
    record[80] = 2;
    record[88..96].copy_from_slice(&0x77u64.to_le_bytes());
    f.event("request_initiator_stack", 41, 90, 0x77, &record);
    // A worker past the renderer's table limit is counted, never walked.
    let mut limited = vec![3, 0, 128, 0, 6, 0];
    limited.resize(128, 0);
    limited[80] = 2;
    limited[88..96].copy_from_slice(&0x78u64.to_le_bytes());
    f.event("request_initiator_stack", 41, 91, 0x78, &limited);
    let g = graph(&f);
    // Named from the worker's source: the page's script 7 has no such function.
    assert_eq!(node(&g, "inWorker")["line"], 2);
    assert_eq!(node(&g, "post")["line"], 1);
    let contexts = g["contexts"].as_array().unwrap();
    let lane = |name: &str| &contexts[node(&g, name)["context"].as_u64().unwrap() as usize];
    assert_eq!(lane("inWorker")["isolate_key"], "0000000000000077");
    assert_eq!(lane("post")["isolate_key"], Value::Null);
    let task = edge(&g, "post", "inWorker");
    assert_eq!(
        (task["kind"].as_str(), task["task"].as_str()),
        (Some("task"), Some("message_port"))
    );
    assert_eq!(g["stacks"]["not_walked"]["not_walked_thread_limit"], 1);
    // Scoped records walk workers and carry messages across processes.
    let not_shown = g["not_shown"].to_string();
    assert!(
        not_shown.contains("worklet stacks (worklets have no stack tables)")
            && not_shown.contains("joined to this page's only by MessagePort")
            && !not_shown.contains("MessagePort and worker messages"),
        "{not_shown}"
    );
}

/// A service worker's `cookieStore.set` walk (a version 1 artifact, read
/// in the isolate its version 2 `script_cookie` names) resolves to the
/// worker's script, not to a page script with the same ID.
#[test]
fn service_worker_cookie_writes_resolve_in_the_workers_isolate() {
    let mut f = Fixture::new();
    let page = "function onPage() {\n  document.cookie = 'sid=1';\n}\n";
    let worker = "let n = 0;\nfunction inWorker() {\n  cookieStore.set('sid', '1');\n}\n";
    let at = |text: &str, needle: &str| text.find(needle).unwrap() as u32;
    f.artifact("javascript", "https://app.test/page.js", page.as_bytes());
    f.artifact("javascript", "https://app.test/sw.js", worker.as_bytes());
    f.event(
        "script_identity",
        41,
        0,
        7,
        &identity_bytes(1, 0x02, 7, (0, 0), 99, page.as_bytes()),
    );
    let mut worker_identity = identity_bytes(1, 0x02, 7, (0, 0), 98, worker.as_bytes());
    worker_identity[0] = 2;
    worker_identity[72] = 4;
    worker_identity[80..88].copy_from_slice(&0x5157u64.to_le_bytes());
    f.event("script_identity", 41, 0, 0x5157, &worker_identity);
    let write = frame(1, 0, 7, at(worker, "cookieStore"), at(worker, "() {"));
    let walked = stack_artifact(1, std::slice::from_ref(&write), &[], &[]);
    let digest = hex::decode(f.artifact("stack", "reb-stack:cookie", &walked)).unwrap();
    // Version 2: cookieStore.set, frame and stack recorded, thread 4.
    let mut cookie = vec![2, 0, 128, 0, 3, 0x06, 4, 0];
    cookie.extend(1u32.to_le_bytes());
    cookie.extend(3u32.to_le_bytes());
    cookie.extend(1u32.to_le_bytes());
    cookie.extend(0u32.to_le_bytes());
    cookie.extend(&write);
    cookie.extend(&digest);
    cookie.extend(Sha256::digest(b"1"));
    cookie.extend(b"sid");
    cookie.resize(128, 0);
    f.event("script_cookie", 41, 0, 0x5157, &cookie);
    let record = f.events.last_mut().unwrap();
    for key in ["encoded_data_length", "decoded_body_length"] {
        record[key] = json!("0");
    }
    for key in ["status_code", "error_code", "resource_type"] {
        record[key] = json!(0);
    }
    let g = graph(&f);
    assert_eq!(g["coverage"]["malformed_records"], 0, "{}", g["coverage"]);
    let contexts = g["contexts"].as_array().unwrap();
    let lane = &contexts[node(&g, "inWorker")["context"].as_u64().unwrap() as usize];
    assert_eq!(lane["isolate_key"], "0000000000005157");
    assert_eq!(node(&g, "cookieStore.set")["kind"], "cookie_write");
    assert!(
        !g["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["name"] == "onPage"),
        "the page's script 7 is not the worker's"
    );
}
