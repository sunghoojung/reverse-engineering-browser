//! Script cookie reads and writes: `document.cookie` reads joined by name,
//! writes resolved through their walked stack, and service worker writes in
//! the worker's isolate.
use super::*;

/// A `document.cookie` read: version 3 with `name`, else the whole jar.
fn read_payload(
    version: u8,
    name: &[u8],
    read_record: bool,
    count: u32,
    unrecorded: u32,
) -> Vec<u8> {
    let mut out = script_payload(2, name, b"");
    out[0] = version;
    out[6] = if version >= 2 { 1 } else { 0 };
    out[5] = 2 | if read_record { 16 } else { 0 };
    out[8..12].copy_from_slice(&count.to_le_bytes());
    out[16..20].copy_from_slice(&unrecorded.to_le_bytes());
    out[20..24].copy_from_slice(&40u32.to_le_bytes());
    out[72..104].fill(0);
    out
}

#[test]
fn document_cookie_reads_join_provenance_by_name() {
    let root = std::env::temp_dir().join(format!("reb-cookie-reads-{}", std::process::id()));
    let events = vec![
        record(
            "script_cookie",
            5,
            0,
            &read_payload(3, b"_abck", false, 4, 0),
            "0",
        ),
        record(
            "script_cookie",
            6,
            0,
            &read_payload(3, b"pref", false, 1, 0),
            "0",
        ),
        record(
            "script_cookie",
            7,
            0,
            &read_payload(3, b"", true, 2, 3),
            "0",
        ),
        record(
            "script_cookie",
            8,
            0,
            &read_payload(3, b"", true, 1, 0),
            "0",
        ),
        record(
            "script_cookie",
            9,
            0,
            &read_payload(2, b"", false, 5, 0),
            "0",
        ),
    ];
    let origin = provenance(
        &events,
        &Drops::default(),
        &[],
        &root,
        "7",
        "_abck",
        &no_index,
        Credentials::Withheld,
    );
    assert_eq!(origin["malformed_records"], json!([]));
    assert_eq!(origin["script"].as_array().unwrap().len(), 1);
    let read = &origin["script"][0];
    assert_eq!(read["api"], "document.cookie get");
    assert_eq!(read["count"], 4);
    assert_eq!(read["read_record"], false);
    assert_eq!(read["script_frame"]["position"], 1234);
    assert_eq!(read["value_sha256"], Value::Null);
    assert_eq!(
        origin["read_coverage"],
        json!({"complete": false, "whole_jar_reads": 5, "reads_with_unrecorded_names": 2,
            "unrecorded_names": 3, "unnamed_store_reads": 0, "records_dropped": 0})
    );
    // Only reads that named every cookie leave the coverage complete.
    let named = provenance(
        &events[..2],
        &Drops::default(),
        &[],
        &root,
        "7",
        "_abck",
        &no_index,
        Credentials::Withheld,
    );
    assert_eq!(named["read_coverage"]["complete"], true);
    // cookieStore.getAll() and get({url}) name no cookie, so they may have
    // read this one; a dropped record may have named it.
    let mut unnamed = events[..2].to_vec();
    let mut store = script_payload(5, b"", b"");
    store[5] = 2;
    store[8..12].copy_from_slice(&3u32.to_le_bytes());
    store[16..24].fill(0);
    store[72..104].fill(0);
    unnamed.push(record("script_cookie", 10, 0, &store, "0"));
    let coverage = provenance(
        &unnamed,
        &Drops::default(),
        &[],
        &root,
        "7",
        "_abck",
        &no_index,
        Credentials::Withheld,
    );
    assert_eq!(coverage["malformed_records"], json!([]));
    assert_eq!(coverage["read_coverage"]["unnamed_store_reads"], 3);
    assert_eq!(coverage["read_coverage"]["complete"], false);
    assert_eq!(coverage["script"].as_array().unwrap().len(), 1);
    // ...and the empty name still lists it, as its own read.
    let empty = provenance(
        &unnamed,
        &Drops::default(),
        &[],
        &root,
        "7",
        "",
        &no_index,
        Credentials::Withheld,
    );
    assert_eq!(empty["script"].as_array().unwrap().len(), 1);
    // A full queue may have dropped a record that named it, in a gap of any
    // category: a renderer's gap takes the category of the last record it
    // drained, here a canvas one. A gap before the oldest record read is
    // outside the window, and a named gap is a reason, not a loss.
    let gap = |sequence: u64, time: &str, category: &str, payload: &str| {
        let mut gap = record("gap", sequence, 0, b"", "0");
        gap["category"] = json!(category);
        gap["monotonic_time_ns"] = json!(time);
        gap["payload"] = json!(hex::encode(payload));
        gap["payload_size"] = json!(payload.len());
        gap
    };
    let window = &events[..2];
    let lost = provenance(
        window,
        &Drops::of(&[gap(11, "6", "canvas", "2")], "7"),
        &[],
        &root,
        "7",
        "_abck",
        &no_index,
        Credentials::Withheld,
    );
    assert_eq!(lost["read_coverage"]["records_dropped"], 2);
    assert_eq!(lost["read_coverage"]["complete"], false);
    // The whole session is read, so a drop before its first cookie
    // record may have lost one too.
    let older = provenance(
        window,
        &Drops::of(&[gap(11, "4", "canvas", "2")], "7"),
        &[],
        &root,
        "7",
        "_abck",
        &no_index,
        Credentials::Withheld,
    );
    assert_eq!(older["read_coverage"]["records_dropped"], 2);
    assert_eq!(older["read_coverage"]["complete"], false);
    let reason = gap(11, "6", "network", "service_worker_end_lost");
    let kept = provenance(
        window,
        &Drops::of(&[reason], "7"),
        &[],
        &root,
        "7",
        "_abck",
        &no_index,
        Credentials::Withheld,
    );
    assert_eq!(kept["read_coverage"]["complete"], true);
    let mut other = gap(11, "6", "canvas", "2");
    other["session_id"] = json!("8");
    let elsewhere = provenance(
        window,
        &Drops::of(&[other], "7"),
        &[],
        &root,
        "7",
        "_abck",
        &no_index,
        Credentials::Withheld,
    );
    assert_eq!(elsewhere["read_coverage"]["complete"], true);
    // Unrecorded names add up across read records.
    let mut twice = events[..2].to_vec();
    twice.push(record(
        "script_cookie",
        12,
        0,
        &read_payload(3, b"", true, 1, 3),
        "0",
    ));
    twice.push(record(
        "script_cookie",
        13,
        0,
        &read_payload(3, b"", true, 1, 2),
        "0",
    ));
    let summed = provenance(
        &twice,
        &Drops::default(),
        &[],
        &root,
        "7",
        "_abck",
        &no_index,
        Credentials::Withheld,
    );
    assert_eq!(summed["read_coverage"]["reads_with_unrecorded_names"], 2);
    assert_eq!(summed["read_coverage"]["unrecorded_names"], 5);
    // A read record has no name, and a name read is never recorded alone.
    assert!(
        decode_script(&record(
            "script_cookie",
            5,
            0,
            &read_payload(3, b"a", true, 1, 0),
            "0"
        ))
        .is_none()
    );
    let mut full = read_payload(3, b"a", false, 1, 0);
    full[5] |= 8;
    assert!(decode_script(&record("script_cookie", 5, 0, &full, "0")).is_none());
    let mut unrecorded = read_payload(3, b"a", false, 1, 0);
    unrecorded[16] = 1;
    assert!(decode_script(&record("script_cookie", 5, 0, &unrecorded, "0")).is_none());
    let mut legacy_flag = read_payload(2, b"", true, 1, 0);
    legacy_flag[16] = 0;
    assert!(decode_script(&record("script_cookie", 5, 0, &legacy_flag, "0")).is_none());
}

#[test]
fn script_writes_resolve_their_walked_stack() {
    let root = std::env::temp_dir().join(format!("reb-cookie-stacks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("blobs")).unwrap();
    let source = "let a = 1;\nfunction setSid() {\n  document.cookie = 'sid=1';\n}\n";
    let position = source.find("document").unwrap() as u32;
    let start = source.find("() {").unwrap() as u32;
    let mut frame = vec![1u8, 0, 0, 0];
    for value in [77u32, position, start] {
        frame.extend(value.to_le_bytes());
    }
    let mut walked = 0x4b53_4252u32.to_le_bytes().to_vec();
    walked.extend([1, 0, 32, 0, 16, 0, 0, 0]);
    walked.extend(1u32.to_le_bytes());
    walked.extend(1u32.to_le_bytes());
    walked.extend([0; 12]);
    walked.extend(&frame);
    let mut artifacts = Vec::new();
    for (id, kind, bytes) in [
        ("20", "stack", walked.as_slice()),
        ("21", "javascript", source.as_bytes()),
    ] {
        let hash = hex::encode(Sha256::digest(bytes));
        std::fs::write(root.join(format!("blobs/{hash}.bin")), bytes).unwrap();
        artifacts.push(
            json!({"artifact_id":id,"session_id":"7","kind":kind,"url":"https://app.test/a.js",
            "byte_size":bytes.len(),"sha256":hash,"content_path":format!("blobs/{hash}.bin")}),
        );
    }
    let mut write = script_payload(1, b"sid", b"1");
    write[5] = 2 | 4;
    write[24..40].copy_from_slice(&frame);
    write[40..72].copy_from_slice(&Sha256::digest(&walked));
    let mut identity = vec![0u8; 128];
    identity[0] = 1;
    identity[2] = 128;
    identity[4] = 1;
    identity[5] = 2;
    identity[8..12].copy_from_slice(&77u32.to_le_bytes());
    identity[24..32].copy_from_slice(&9u64.to_le_bytes());
    identity[32..40].copy_from_slice(&(source.len() as u64).to_le_bytes());
    identity[40..72].copy_from_slice(&Sha256::digest(source));
    let mut events = vec![
        record("script_cookie", 5, 0, &write, "0"),
        record("script_identity", 6, 5, &identity, "0"),
    ];
    events[1]["request_id"] = json!("0");
    let origin = provenance(
        &events,
        &Drops::default(),
        &artifacts,
        &root,
        "7",
        "sid",
        &no_index,
        Credentials::Withheld,
    );
    let stack = &origin["script"][0]["stack"];
    let digest = hex::encode(Sha256::digest(&walked));
    assert_eq!(
        (stack["frames_retained"].as_bool(), stack["digest"].as_str()),
        (Some(true), Some(digest.as_str()))
    );
    let resolution = &stack["frames"][0]["resolution"];
    assert_eq!(
        (
            &resolution["status"],
            &resolution["line"],
            &resolution["column"],
            &resolution["function_name"]
        ),
        (&json!("resolved"), &json!(3), &json!(3), &json!("setSid"))
    );
    // Without a digest the one-frame position still resolves.
    events[0] = record(
        "script_cookie",
        5,
        0,
        &{
            let mut one = write.clone();
            one[5] = 2;
            one[40..72].fill(0);
            one
        },
        "0",
    );
    let origin = provenance(
        &events,
        &Drops::default(),
        &artifacts,
        &root,
        "7",
        "sid",
        &no_index,
        Credentials::Withheld,
    );
    let stack = &origin["script"][0]["stack"];
    assert_eq!(
        (stack["digest"].clone(), stack["frames_retained"].clone()),
        (Value::Null, json!(false))
    );
    assert_eq!(stack["frames"][0]["resolution"]["line"], 3);
    assert_eq!(origin["stacks_unresolved"], 0);
    // With no identity in the records read, the index answers for it.
    let without = vec![events[0].clone()];
    let resolution_of =
        |origin: &Value| origin["script"][0]["stack"]["frames"][0]["resolution"].clone();
    let from_index = |process: u64| -> IndexedIdentities {
        (
            HashMap::from([{
                let (isolate, script, identity) =
                    request_stack::decode_identity(&identity).unwrap();
                ((process as u32, isolate, script), identity)
            }]),
            false,
        )
    };
    let found = provenance(
        &without,
        &Drops::default(),
        &artifacts,
        &root,
        "7",
        "sid",
        &from_index,
        Credentials::Withheld,
    );
    assert_eq!(resolution_of(&found)["status"], "resolved");
    // An index that cannot answer for every identity leaves it unknown.
    let unknown = provenance(
        &without,
        &Drops::default(),
        &artifacts,
        &root,
        "7",
        "sid",
        &|_| (HashMap::new(), false),
        Credentials::Withheld,
    );
    assert_eq!(
        resolution_of(&unknown)["reason"],
        "script_identity_outside_scan"
    );
    // Only a whole-store answer can say it is missing.
    let missing = provenance(
        &without,
        &Drops::default(),
        &artifacts,
        &root,
        "7",
        "sid",
        &no_index,
        Credentials::Withheld,
    );
    assert_eq!(resolution_of(&missing)["reason"], "script_identity_missing");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn service_worker_cookie_writes_resolve_in_the_workers_isolate() {
    let root = std::env::temp_dir().join(format!("reb-cookie-worker-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("blobs")).unwrap();
    // Script 77 is a different script in each isolate.
    let page = "function onPage() {\n  document.cookie = 'sid=1';\n}\n";
    let worker = "let n = 0;\nfunction inWorker() {\n  cookieStore.set('sid', '1');\n}\n";
    let position = worker.find("cookieStore").unwrap() as u32;
    let mut artifacts = Vec::new();
    for (id, source) in [("31", page), ("32", worker)] {
        let hash = hex::encode(Sha256::digest(source));
        std::fs::write(root.join(format!("blobs/{hash}.bin")), source).unwrap();
        artifacts.push(
            json!({"artifact_id":id,"session_id":"7","kind":"javascript","url":"https://app.test/a.js",
            "byte_size":source.len(),"sha256":hash,"content_path":format!("blobs/{hash}.bin")}),
        );
    }
    let identity = |source: &str, thread: u8, key: u64| {
        let mut bytes = vec![0u8; 128];
        bytes[0] = 2;
        bytes[2] = 128;
        bytes[4] = 1;
        bytes[5] = 2;
        bytes[8..12].copy_from_slice(&77u32.to_le_bytes());
        bytes[24..32].copy_from_slice(&9u64.to_le_bytes());
        bytes[32..40].copy_from_slice(&(source.len() as u64).to_le_bytes());
        bytes[40..72].copy_from_slice(&Sha256::digest(source));
        bytes[72] = thread;
        bytes[80..88].copy_from_slice(&key.to_le_bytes());
        bytes
    };
    let mut write = script_payload(3, b"sid", b"1");
    write[0] = 2;
    write[6] = 4;
    write[20..24].fill(0);
    write[32..36].copy_from_slice(&position.to_le_bytes());
    let start = worker.find("() {").unwrap() as u32;
    write[36..40].copy_from_slice(&start.to_le_bytes());
    let mut events = vec![
        record("script_cookie", 5, 0, &write, "0"),
        record("script_identity", 6, 0, &identity(page, 1, 0), "0"),
        record("script_identity", 7, 0, &identity(worker, 4, 0x5157), "0"),
    ];
    events[0]["frame_id"] = json!(0x5157u64.to_string());
    let origin = provenance(
        &events,
        &Drops::default(),
        &artifacts,
        &root,
        "7",
        "sid",
        &no_index,
        Credentials::Withheld,
    );
    let script = &origin["script"][0];
    assert_eq!(script["thread"], "service_worker");
    let resolution = &script["stack"]["frames"][0]["resolution"];
    assert_eq!(
        (
            &resolution["status"],
            &resolution["function_name"],
            &resolution["line"]
        ),
        (&json!("resolved"), &json!("inWorker"), &json!(3)),
        "{resolution}"
    );
    // A worker's record without its context ID names no isolate.
    events[0]["frame_id"] = json!("0");
    assert!(decode_script(&events[0]).is_none());
    // Version 2 that names no thread records no frame; with a frame it is refused.
    let mut unnamed = script_payload(3, b"sid", b"1");
    unnamed[0] = 2;
    unnamed[20..24].fill(0);
    assert!(decode_script(&record("script_cookie", 5, 0, &unnamed, "0")).is_none());
    unnamed[5] = 0;
    unnamed[24..40].fill(0);
    let bare = decode_script(&record("script_cookie", 5, 0, &unnamed, "0")).unwrap();
    assert!(bare.scope.is_none());
    // Version 1 records, written before the thread byte, are the document's.
    let mut legacy = write.clone();
    legacy[0] = 1;
    assert!(decode_script(&record("script_cookie", 5, 0, &legacy, "0")).is_none());
    legacy[6] = 0;
    assert_eq!(
        decode_script(&record("script_cookie", 5, 0, &legacy, "0"))
            .unwrap()
            .scope,
        Some(request_stack::Scope::DOCUMENT)
    );
    let _ = std::fs::remove_dir_all(&root);
}
