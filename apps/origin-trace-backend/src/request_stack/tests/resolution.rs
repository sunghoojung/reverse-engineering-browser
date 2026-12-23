//! Frames resolved through identities and retained sources, task chains, and
//! worker and message segments resolved in their own scope.
use super::*;
use crate::request_stack::{decode::segment_digests, resolution::resolve};
use std::time::Duration;

#[test]
fn initiator_frames_resolve_alone_and_keep_settled_outcomes() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("blobs")).unwrap();
    let source = "let a = 1;\nfunction load() {\n  fetch('/x');\n}\n";
    let hash = hex::encode(Sha256::digest(source));
    std::fs::write(root.path().join(format!("blobs/{hash}.bin")), source).unwrap();
    let mut script = artifact("21", "javascript", source.as_bytes());
    script["byte_size"] = json!(source.len());
    script["content_path"] = json!(format!("blobs/{hash}.bin"));
    let at = source.find("fetch").unwrap() as u32;
    let start = source.find("() {").unwrap() as u32;
    let raw = |identity: Option<Vec<u8>>| {
        json!({"session_id": "9", "process_id": 41, "frame": hex::encode(frame(1, 0, 7, at, start)),
            "identity": identity.map(hex::encode)})
    };
    let mut document = json!({"requests": [
        {"initiator_frame": raw(Some(identity_bytes(1, 0x02, 7, (0, 0), 99, source.as_bytes())))},
        {"initiator_frame": Value::Null},
    ]});
    let mut frames = InitiatorFrames::default();
    assert!(
        frames.resolve_with(&mut document, root.path(), Duration::ZERO, |_| vec![
            script.clone()
        ])
    );
    let resolved = &document["requests"][0]["initiator_frame"];
    assert_eq!(
        (&resolved["status"], &resolved["line"], &resolved["column"]),
        (&json!("resolved"), &json!(3), &json!(3))
    );
    assert_eq!(resolved["function_name"], "load");
    assert_eq!(document["requests"][1]["initiator_frame"], Value::Null);
    // The kept outcome answers without the manifest; a missing identity is retried.
    let mut again = json!({"requests": [{"initiator_frame": raw(None)}]});
    frames.resolve_with(&mut again, root.path(), Duration::ZERO, |_| Vec::new());
    assert_eq!(again["requests"][0]["initiator_frame"], *resolved);
    let mut missing = json!({"requests": [{"initiator_frame": raw(None)}]});
    missing["requests"][0]["initiator_frame"]["frame"] = json!(hex::encode(frame(1, 0, 8, 1, 0)));
    frames.resolve_with(&mut missing, root.path(), Duration::ZERO, |_| Vec::new());
    assert_eq!(
        missing["requests"][0]["initiator_frame"]["reason"],
        "script_identity_missing"
    );
    assert_eq!(frames.0.len(), 1);
}

/// A page of rows from more scripts than one answer has the time for: each
/// answer has at least one script more, and the other rows say what they wait
/// for, so that none reads as a request without a stack.
#[test]
fn a_row_whose_script_was_not_read_yet_says_so() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("blobs")).unwrap();
    let (mut rows, mut manifest) = (Vec::new(), Vec::new());
    for script in 1..=100u32 {
        let source = format!("// {script}\nfetch('/x');\n");
        let hash = hex::encode(Sha256::digest(&source));
        std::fs::write(root.path().join(format!("blobs/{hash}.bin")), &source).unwrap();
        let mut artifact = artifact(&script.to_string(), "javascript", source.as_bytes());
        artifact["byte_size"] = json!(source.len());
        artifact["content_path"] = json!(format!("blobs/{hash}.bin"));
        manifest.push(artifact);
        let identity = identity_bytes(1, 0x02, script, (0, 0), 99, source.as_bytes());
        // Two calls of each script, in rows far apart.
        for position in [1, source.find("fetch").unwrap() as u32] {
            rows.push(
                json!({"initiator_frame": {"session_id": "9", "process_id": 41,
                "frame": hex::encode(frame(1, 2, script, position, 0)),
                "identity": hex::encode(&identity)}}),
            );
        }
    }
    rows.sort_by_key(|row| row["initiator_frame"]["frame"].as_str().unwrap()[16..].to_owned());
    let page = json!({ "requests": rows });
    let count = |document: &Value, field: &str, value: &str| {
        let rows = document["requests"].as_array().unwrap();
        let is = |row: &&Value| row["initiator_frame"][field] == value;
        rows.iter().filter(is).count()
    };
    let mut all = page.clone();
    assert!(InitiatorFrames::default().resolve_with(
        &mut all,
        root.path(),
        Duration::from_secs(600),
        |_| { manifest.clone() }
    ));
    assert_eq!(count(&all, "status", "resolved"), 200);
    let mut frames = InitiatorFrames::default();
    for answer in 1..=100 {
        let mut some = page.clone();
        let settled =
            frames.resolve_with(&mut some, root.path(), Duration::ZERO, |_| manifest.clone());
        assert_eq!(settled, answer == 100);
        assert_eq!(count(&some, "status", "resolved"), 2 * answer);
        assert_eq!(count(&some, "reason", "not_resolved_yet"), 200 - 2 * answer);
        if settled {
            assert_eq!(some, all);
        }
    }
}

/// A version 3 identity digests a source past 16 MiB, so a frame beyond
/// 16 MiB resolves from the whole source.
#[test]
fn a_hashed_source_of_any_size_resolves_its_frames() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("blobs")).unwrap();
    let padding = format!("{}\n", "/".repeat(IDENTITY_V2_SOURCE_LIMIT as usize + 1024));
    let source = format!("{padding}function load() {{\n  fetch('/x');\n}}\n");
    let hash = hex::encode(Sha256::digest(&source));
    std::fs::write(root.path().join(format!("blobs/{hash}.bin")), &source).unwrap();
    let mut script = artifact("21", "javascript", source.as_bytes());
    script["byte_size"] = json!(source.len());
    script["content_path"] = json!(format!("blobs/{hash}.bin"));
    let at = source.find("fetch").unwrap() as u32;
    let start = source.find("() {").unwrap() as u32;
    let mut identity = identity_bytes(1, 0x02, 7, (0, 0), 99, source.as_bytes());
    // Version 3, on the document thread.
    identity[0] = 3;
    identity[72] = 1;
    let mut document = json!({"requests": [{"initiator_frame": {"session_id": "9",
        "process_id": 41, "frame": hex::encode(frame(1, 0, 7, at, start)),
        "identity": hex::encode(identity)}}]});
    let mut frames = InitiatorFrames::default();
    assert!(
        frames.resolve_with(&mut document, root.path(), Duration::ZERO, |_| vec![
            script.clone()
        ])
    );
    let resolved = &document["requests"][0]["initiator_frame"];
    assert_eq!(
        (&resolved["status"], &resolved["line"], &resolved["column"]),
        (&json!("resolved"), &json!(3), &json!(3))
    );
    assert_eq!(resolved["function_name"], "load");
}

#[test]
fn frames_resolve_through_identities_and_retained_sources() {
    let inline =
        "<x>\nfunction send(body) {\n  return fetch('/a', body);\n}\nconst run = () => send(1);\n";
    let send_at = inline.find('(').unwrap() as u32;
    let fetch_at = inline.find("fetch").unwrap() as u32;
    let run_at = inline.find("() =>").unwrap() as u32;
    let call_at = inline.rfind("send").unwrap() as u32;
    let evaled = "eval_target()";
    let mut wasm = b"\0asm\x01\0\0\0".to_vec();
    // A name section naming function 3 "$encrypt".
    let names = [vec![1u8], vec![10, 1, 3, 7], b"encrypt".to_vec()].concat();
    let custom = [vec![4u8], b"name".to_vec(), names].concat();
    wasm.push(0);
    wasm.push(custom.len() as u8);
    wasm.extend(custom);
    let frames = [
        frame(1, 0, 7, fetch_at, send_at),
        frame(2, 0, 30, 0x2a1, 3),
        frame(1, 0, 8, 0, 0),
        frame(1, 0, 7, call_at, run_at),
        frame(1, 0, 40, 5, 0),
        frame(3, 0, 7, call_at, run_at),
        vec![4, 0, 1, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0],
    ];
    let stack = stack_artifact(1, &frames[..5], &frames[5..], &[]);
    let digest: [u8; 32] = Sha256::digest(&stack).into();
    let mut bytes = record_bytes(1, 5, 5, 2, digest);
    bytes[64..80].copy_from_slice(&frames[0]);
    bytes[24..28].copy_from_slice(&1u32.to_le_bytes());
    let record = decode_record(&bytes).expect("valid record");
    let mut deeper = stack.clone();
    deeper[12] = 6;
    assert!(
        decode_artifact(&deeper, &record, 4).is_none(),
        "depth must agree"
    );
    let mut identities = HashMap::new();
    for (script, payload) in [
        (
            7,
            identity_bytes(1, 0x02, 7, (10, 4), 99, inline.as_bytes()),
        ),
        (8, identity_bytes(1, 0x03, 8, (0, 0), 99, evaled.as_bytes())),
        (30, identity_bytes(2, 0, 30, (0, 0), 99, &wasm)),
        (40, identity_bytes(1, 0x11, 40, (0, 0), 99, b"not retained")),
    ] {
        let (isolate, id, identity) = decode_identity(&payload).expect("identity");
        assert_eq!((isolate, id), (0, script));
        identities.insert((4, isolate, id), identity);
    }
    let artifacts = vec![
        artifact("1", "stack", &stack),
        artifact("2", "javascript", inline.as_bytes()),
        artifact("3", "javascript", evaled.as_bytes()),
        artifact("4", "wasm", &wasm),
    ];
    let contents: HashMap<String, Vec<u8>> = [
        ("1", stack.clone()),
        ("2", inline.as_bytes().to_vec()),
        ("3", evaled.as_bytes().to_vec()),
        ("4", wasm.clone()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    let read = |a: &Value, _limit: usize| Ok(contents[a["artifact_id"].as_str().unwrap()].clone());
    let event = json!({"session_id": "9", "process_id": 4, "request_id": "3",
        "frame_id": "5", "sequence_number": "12", "parent_event_id": "11"});
    let doc = resolve(&event, &record, &identities, &artifacts, &read);
    assert_eq!(doc["state"], "captured");
    assert_eq!(doc["frames_retained"], true);
    let f = &doc["frames"];
    assert_eq!(f[0]["resolution"]["function_name"], "send");
    assert_eq!(f[0]["resolution"]["artifact_line"], 3);
    assert_eq!(f[0]["resolution"]["artifact_column"], 10);
    assert_eq!(
        f[0]["resolution"]["line"], 13,
        "document line adds the start line"
    );
    assert_eq!(f[1]["kind"], "wasm");
    assert_eq!(f[1]["resolution"]["function_name"], "encrypt");
    assert_eq!(f[1]["module_offset"], 0x2a1);
    assert_eq!(f[2]["eval"], true);
    assert_eq!(f[2]["resolution"]["artifact_id"], "3");
    assert_eq!(f[2]["resolution"]["column"], 1);
    assert_eq!(f[3]["resolution"]["function_name"], "run");
    assert_eq!(f[4]["eval"], true, "a Metadata only eval frame says why");
    assert_eq!(f[4]["resolution"]["reason"], "source_not_retained");
    assert_eq!(f[5]["kind"], "await");
    assert_eq!(f[5]["async"], true);
    assert_eq!(f[6]["kind"], "promise_all");
    assert_eq!(doc["async_callers_not_shown"][0], "timers");

    // Without the frames artifact only the innermost frame is known.
    let doc = resolve(&event, &record, &identities, &artifacts[1..], &read);
    assert_eq!(doc["frames_retained"], false);
    assert_eq!(doc["frames"].as_array().unwrap().len(), 1);
    // Without identities nothing is guessed.
    let doc = resolve(&event, &record, &HashMap::new(), &artifacts, &read);
    assert_eq!(
        doc["frames"][0]["resolution"]["reason"],
        "script_identity_missing"
    );
}

#[test]
fn task_chains_resolve_each_scheduling_stack() {
    let source =
        "function schedule() {\n  setTimeout(send, 5);\n}\nfunction send() { fetch('/b'); }\n";
    let at = |text: &str| source.find(text).unwrap() as u32;
    let schedule = frame(1, 0, 7, at("setTimeout"), at("() {"));
    let timer = stack_artifact(1, std::slice::from_ref(&schedule), &[], &[]);
    let timer_digest: [u8; 32] = Sha256::digest(&timer).into();
    let send = frame(1, 0, 7, at("fetch"), at("() { fetch"));
    let mut stack = stack_artifact(
        2,
        std::slice::from_ref(&send),
        &[],
        &[segment(1, 1, 1, &timer_digest), segment(9, 6, 0, &[0; 32])],
    );
    // The task chain was cut.
    stack[10] = 0x08;
    let digest: [u8; 32] = Sha256::digest(&stack).into();
    let mut bytes = record_bytes(1, 1, 1, 0, digest);
    bytes[0] = 2;
    bytes[5] = 0x08;
    bytes[6..8].copy_from_slice(&2u16.to_le_bytes());
    bytes[22..24].copy_from_slice(&2u16.to_le_bytes());
    bytes[64..80].copy_from_slice(&send);
    let record = decode_record(&bytes).expect("version 2 record");
    let mut v1 = bytes.clone();
    v1[0] = 1;
    assert!(decode_record(&v1).is_none(), "version 1 has no task chain");
    let (_, _, identity) =
        decode_identity(&identity_bytes(1, 0x02, 7, (0, 0), 99, source.as_bytes())).unwrap();
    let identities = HashMap::from([((4, 0, 7), identity)]);
    let artifacts = vec![
        artifact("1", "stack", &stack),
        artifact("2", "stack", &timer),
        artifact("3", "javascript", source.as_bytes()),
    ];
    assert_eq!(segment_digests(&stack), vec![hex::encode(timer_digest)]);
    let contents: HashMap<&str, Vec<u8>> = HashMap::from([
        ("1", stack.clone()),
        ("2", timer.clone()),
        ("3", source.as_bytes().to_vec()),
    ]);
    let read = |a: &Value, _limit: usize| Ok(contents[a["artifact_id"].as_str().unwrap()].clone());
    let event = json!({"session_id": "9", "process_id": 4, "request_id": "3",
        "frame_id": "5", "sequence_number": "12", "parent_event_id": "11"});
    let doc = resolve(&event, &record, &identities, &artifacts, &read);
    let chain = &doc["task_segments"];
    assert_eq!(doc["frames"][0]["resolution"]["function_name"], "send");
    assert_eq!(
        (&chain[0]["kind"], &chain[0]["frames_retained"]),
        (&json!("set_timeout"), &json!(true))
    );
    assert_eq!(
        chain[0]["frames"][0]["resolution"]["function_name"],
        "schedule"
    );
    assert_eq!(chain[0]["frames"][0]["resolution"]["line"], 2);
    assert_eq!(
        (&chain[1]["kind"], &chain[1]["state"]),
        (&json!("microtask"), &json!("not_recorded"))
    );
    assert_eq!(doc["task_chain_cut"], true);
    assert_eq!(
        doc["async_callers_not_shown"],
        json!(["MessagePort and worker messages"])
    );
    // A scheduling stack that was not retained keeps its kind, never frames.
    let doc = resolve(
        &event,
        &record,
        &identities,
        &[artifacts[0].clone(), artifacts[2].clone()],
        &read,
    );
    assert_eq!(doc["task_segments"][0]["frames_retained"], false);
    assert_eq!(doc["task_segments"][0]["frames"], json!([]));

    // A navigation record is the same stack plus its kind and target frame.
    let mut navigation = bytes.clone();
    navigation[80] = 3;
    navigation[88..96].copy_from_slice(&0x5151u64.to_le_bytes());
    let (decoded, kind, target) = decode_navigation(&navigation).expect("navigation");
    assert_eq!((decoded, kind, target), (record, "window_open", 0x5151));
    for (byte, value) in [(80, 0u8), (80, 5), (84, 1), (100, 1), (0, 1), (4, 2)] {
        let mut bad = navigation.clone();
        bad[byte] = value;
        assert!(decode_navigation(&bad).is_none(), "navigation byte {byte}");
    }
    let mut no_target = navigation.clone();
    no_target[88..96].fill(0);
    assert!(decode_navigation(&no_target).is_none());
}

fn segment_bytes(
    kind: u8,
    state: u8,
    registration: u8,
    recorded: u32,
    digest: [u8; 32],
) -> Vec<u8> {
    let mut bytes = vec![kind, state, 0, registration];
    bytes.extend(recorded.to_le_bytes());
    bytes.extend([0; 8]);
    bytes.extend(digest);
    bytes
}

#[test]
fn worker_and_message_segments_resolve_in_their_own_scope() {
    // Script 7 is a different script in each isolate.
    let worker_source = "function work() {\n  fetch('/w');\n}\n";
    let page_source = "function post() {\n  port.postMessage(1);\n}\n";
    let at = |text: &str, needle: &str| text.find(needle).unwrap() as u32;
    let work = frame(
        1,
        0,
        7,
        at(worker_source, "fetch"),
        at(worker_source, "() {"),
    );
    let post = frame(1, 0, 7, at(page_source, "port"), at(page_source, "() {"));
    let then = frame(1, 0, 7, at(worker_source, "work"), 0);
    // The posting stack, walked in the page's renderer (process 5).
    let posted = scoped_artifact(5, 1, 0, std::slice::from_ref(&post), &[], 0);
    let posted_digest: [u8; 32] = Sha256::digest(&posted).into();
    // A .then registration walked in the worker.
    let registered = scoped_artifact(4, 2, 0x77, std::slice::from_ref(&then), &[], 0);
    let registered_digest: [u8; 32] = Sha256::digest(&registered).into();
    let segments = [
        segment_bytes(9, 1, 1, 1, registered_digest),
        segment_bytes(10, 1, 0, 1, posted_digest),
        segment_bytes(8, 7, 0, 0, [0; 32]),
    ];
    let stack = scoped_artifact(4, 2, 0x77, std::slice::from_ref(&work), &segments, 0);
    let digest: [u8; 32] = Sha256::digest(&stack).into();
    let mut bytes = record_bytes(1, 1, 1, 0, digest);
    bytes[0] = 3;
    bytes[5] = 0;
    bytes[6..8].copy_from_slice(&3u16.to_le_bytes());
    bytes[22..24].copy_from_slice(&3u16.to_le_bytes());
    bytes[64..80].copy_from_slice(&work);
    bytes[80] = 2;
    bytes[88..96].copy_from_slice(&0x77u64.to_le_bytes());
    let record = decode_record(&bytes).expect("version 3 record");
    assert_eq!(
        record.scope,
        Scope {
            thread: 2,
            isolate_key: 0x77
        }
    );
    for (byte, value) in [(80, 0u8), (80, 5), (84, 1), (100, 1)] {
        let mut bad = bytes.clone();
        bad[byte] = value;
        assert!(decode_record(&bad).is_none(), "scope byte {byte}");
    }
    let mut document_key = bytes.clone();
    document_key[80] = 1;
    assert!(
        decode_record(&document_key).is_none(),
        "the main thread has no key"
    );
    let mut worker_identity = identity_bytes(1, 0x02, 7, (0, 0), 99, worker_source.as_bytes());
    worker_identity[0] = 2;
    worker_identity[72] = 2;
    worker_identity[80..88].copy_from_slice(&0x77u64.to_le_bytes());
    let (isolate, script, worker) = decode_identity(&worker_identity).unwrap();
    assert_eq!((isolate, script), (0x77, 7));
    let (_, _, page) = decode_identity(&identity_bytes(
        1,
        0x02,
        7,
        (0, 0),
        99,
        page_source.as_bytes(),
    ))
    .unwrap();
    let identities = HashMap::from([((4, 0x77, 7), worker), ((5, 0, 7), page)]);
    let artifacts = vec![
        artifact("1", "stack", &stack),
        artifact("2", "stack", &posted),
        artifact("3", "stack", &registered),
        artifact("4", "javascript", worker_source.as_bytes()),
        artifact("5", "javascript", page_source.as_bytes()),
    ];
    let contents: HashMap<&str, Vec<u8>> = HashMap::from([
        ("1", stack.clone()),
        ("2", posted.clone()),
        ("3", registered.clone()),
        ("4", worker_source.as_bytes().to_vec()),
        ("5", page_source.as_bytes().to_vec()),
    ]);
    let read = |a: &Value, _limit: usize| Ok(contents[a["artifact_id"].as_str().unwrap()].clone());
    let event = json!({"session_id": "9", "process_id": 4, "request_id": "3",
        "frame_id": "119", "sequence_number": "12", "parent_event_id": "11"});
    assert_eq!(
        segment_digests(&stack),
        vec![hex::encode(registered_digest), hex::encode(posted_digest)]
    );
    let doc = resolve(&event, &record, &identities, &artifacts, &read);
    assert_eq!(
        doc["scope"],
        json!({"thread": "dedicated_worker", "isolate_key": "0000000000000077"})
    );
    assert_eq!(doc["frames"][0]["resolution"]["function_name"], "work");
    let chain = &doc["task_segments"];
    assert_eq!(
        (
            &chain[0]["kind"],
            &chain[0]["registration"],
            &chain[0]["state"]
        ),
        (&json!("microtask"), &json!("then"), &json!("captured"))
    );
    assert_eq!(chain[0]["scope"]["elsewhere"], false);
    assert_eq!(chain[0]["frames"][0]["resolution"]["line"], 1);
    assert_eq!(chain[1]["kind"], "message_port");
    assert_eq!(
        (
            &chain[1]["scope"]["thread"],
            &chain[1]["scope"]["process_id"],
            &chain[1]["scope"]["other_process"]
        ),
        (&json!("document"), &json!(5), &json!(true))
    );
    assert_eq!(chain[1]["frames"][0]["resolution"]["function_name"], "post");
    assert_eq!(
        (&chain[2]["kind"], &chain[2]["state"], &chain[2]["digest"]),
        (&json!("event"), &json!("no_script"), &Value::Null)
    );
    assert_eq!(doc["task_chain_cut"], false);
    assert_eq!(doc["async_callers_not_shown"], json!(ASYNC_NOT_SHOWN));
    assert!(
        ASYNC_NOT_SHOWN.iter().any(|line| line.contains("worklet"))
            && ASYNC_NOT_SHOWN
                .iter()
                .any(|line| line.contains("promise callback in a worker"))
            && ASYNC_NOT_SHOWN
                .iter()
                .any(|line| line.contains("built-ins")),
        "version 3 states what it cannot show"
    );
    // An artifact naming another isolate does not belong to this record.
    let foreign = scoped_artifact(4, 2, 0x78, std::slice::from_ref(&work), &segments, 0);
    assert!(decode_artifact(&foreign, &record, 4).is_none());
    assert!(decode_artifact(&stack, &record, 5).is_none());
    // A no-script segment ends the chain: it is last and not cut there.
    let early = scoped_artifact(
        4,
        2,
        0x77,
        std::slice::from_ref(&work),
        &[segments[2].clone(), segments[1].clone()],
        0,
    );
    let mut early_bytes = bytes.clone();
    early_bytes[6..8].copy_from_slice(&2u16.to_le_bytes());
    early_bytes[22..24].copy_from_slice(&2u16.to_le_bytes());
    let early_record = decode_record(&early_bytes).unwrap();
    assert!(decode_artifact(&early, &early_record, 4).is_none());
    // A registration keeps at most 32 frames and names its call.
    assert!(Segment::read(&segment_bytes(9, 1, 0, 1, [1; 32]), 3).is_none());
    assert!(Segment::read(&segment_bytes(9, 1, 1, 33, [1; 32]), 3).is_none());
    assert!(Segment::read(&segment_bytes(9, 1, 1, 1, [1; 32]), 2).is_none());
    assert!(Segment::read(&segment_bytes(13, 1, 0, 1, [1; 32]), 3).is_none());
    assert!(Segment::read(&segment_bytes(10, 1, 0, 1, [1; 32]), 2).is_none());
    // A worker request with no script on its stack keeps its scope.
    let mut loader = vec![3, 0, 128, 0, 2, 0];
    loader.resize(128, 0);
    loader[80] = 3;
    loader[88..96].copy_from_slice(&0x79u64.to_le_bytes());
    assert_eq!(decode_record(&loader).unwrap().scope.thread, 3);
    let mut pool = vec![3, 0, 128, 0, 3, 0];
    pool.resize(128, 0);
    assert_eq!(decode_record(&pool).unwrap().scope, Scope::default());
    pool[80] = 2;
    assert!(
        decode_record(&pool).is_none(),
        "unsupported_thread names no isolate"
    );

    // A worker past the renderer's table limit: its scope, nothing walked.
    let mut limited = loader.clone();
    limited[4] = 6;
    let limited_record = decode_record(&limited).expect("thread-limit record");
    let limited_doc = resolve(&event, &limited_record, &identities, &artifacts, &read);
    assert_eq!(
        (
            &limited_doc["state"],
            &limited_doc["digest"],
            &limited_doc["frames"],
            &limited_doc["scope"]["thread"]
        ),
        (
            &json!("not_walked_thread_limit"),
            &Value::Null,
            &json!([]),
            &json!("shared_worker")
        )
    );
    assert_eq!(summary(&limited_record)["digest"], Value::Null);
    let mut unscoped = limited.clone();
    unscoped[80..96].fill(0);
    assert!(decode_record(&unscoped).is_none(), "it names its worker");
    let mut version_2 = unscoped.clone();
    version_2[0] = 2;
    assert!(decode_record(&version_2).is_none(), "only version 3 has it");

    // A received message whose origin was rejected ends the chain at a
    // segment of the receiving kind, and nothing follows it.
    let rejected = segment_bytes(11, 8, 0, 0, [0; 32]);
    assert!(Segment::read(&rejected, 3).is_some());
    assert!(Segment::read(&rejected, 2).is_none());
    assert!(Segment::read(&segment_bytes(1, 8, 0, 0, [0; 32]), 3).is_none());
    assert!(Segment::read(&segment_bytes(11, 8, 0, 1, [1; 32]), 3).is_none());
    let chain_of = |segments: &[Vec<u8>], flags: u8| {
        let artifact = scoped_artifact(4, 2, 0x77, std::slice::from_ref(&work), segments, flags);
        let mut bytes = bytes.clone();
        let count = segments.len() as u16;
        bytes[5] = flags;
        bytes[6..8].copy_from_slice(&count.to_le_bytes());
        bytes[22..24].copy_from_slice(&count.to_le_bytes());
        bytes[32..64].copy_from_slice(&Sha256::digest(&artifact));
        (artifact, decode_record(&bytes).unwrap())
    };
    let (ended, ended_record) = chain_of(&[segments[1].clone(), rejected.clone()], 0);
    let (_, decoded) = decode_artifact(&ended, &ended_record, 4).expect("ends at the rejection");
    assert_eq!(segment_state(decoded[1].state), "origin_rejected");
    let (after, after_record) = chain_of(&[rejected.clone(), segments[1].clone()], 0);
    assert!(decode_artifact(&after, &after_record, 4).is_none());
    let (cut, cut_record) = chain_of(std::slice::from_ref(&rejected), 0x08);
    assert!(decode_artifact(&cut, &cut_record, 4).is_none());

    // A microtask with nothing remembered says whether promise stacks were on.
    let mut remembered_none = segment_bytes(9, 6, 0, 0, [0; 32]);
    remembered_none[2] = 2;
    assert!(Segment::read(&remembered_none, 3).is_some());
    assert!(Segment::read(&remembered_none, 2).is_none());
    let mut captured_on = segments[0].clone();
    captured_on[2] = 2;
    assert!(Segment::read(&captured_on, 3).is_none());
    let mut port_on = segments[1].clone();
    port_on[2] = 2;
    assert!(Segment::read(&port_on, 3).is_none());
    let (flagged, flagged_record) =
        chain_of(&[remembered_none, segment_bytes(9, 6, 0, 0, [0; 32])], 0);
    let flagged_artifacts = vec![artifact("6", "stack", &flagged)];
    let flagged_read = |_: &Value, _limit: usize| Ok(flagged.clone());
    let flagged_doc = resolve(
        &event,
        &flagged_record,
        &identities,
        &flagged_artifacts,
        &flagged_read,
    );
    assert_eq!(
        (
            &flagged_doc["task_segments"][0]["promise_stacks_on"],
            &flagged_doc["task_segments"][1]["promise_stacks_on"]
        ),
        (&json!(true), &json!(false))
    );
}
