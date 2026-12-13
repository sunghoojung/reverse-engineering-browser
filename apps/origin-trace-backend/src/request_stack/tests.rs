//! Record, identity and position decoding, and the stack, segment, identity
//! and store builders the request stack's other tests and the flow graph's
//! tests share.
use super::identity::find_source;
use super::*;
use sha2::{Digest, Sha256};

mod kept_sites;
mod observation_sites;
mod resolution;
mod stored;

/// One 16-byte frame of a stack artifact or record.
pub(crate) fn frame(kind: u8, flags: u8, script: u32, position: u32, detail: u32) -> Vec<u8> {
    let mut bytes = vec![kind, flags, 0, 0];
    for value in [script, position, detail] {
        bytes.extend(value.to_le_bytes());
    }
    bytes
}

/// A stack artifact: synchronous frames innermost first, then the await
/// chain and the task segments.
pub(crate) fn stack_artifact(
    version: u16,
    sync: &[Vec<u8>],
    asyncs: &[Vec<u8>],
    segments: &[Vec<u8>],
) -> Vec<u8> {
    let recorded = sync.len() as u32;
    let mut a = 0x4b53_4252u32.to_le_bytes().to_vec();
    a.extend(version.to_le_bytes());
    a.extend([32, 0, 16, 0, 0, 0]);
    for value in [recorded, recorded, 0] {
        a.extend(value.to_le_bytes());
    }
    for value in [
        asyncs.len(),
        asyncs.len() + segments.len(),
        segments.len(),
        0,
    ] {
        a.extend((value as u16).to_le_bytes());
    }
    for part in sync.iter().chain(asyncs).chain(segments) {
        a.extend(part);
    }
    a
}

/// One 48-byte task segment of a version 2 stack artifact.
pub(crate) fn segment(kind: u8, state: u8, recorded: u32, digest: &[u8]) -> Vec<u8> {
    let mut bytes = vec![kind, state, 0, 0];
    bytes.extend(recorded.to_le_bytes());
    bytes.extend([0; 8]);
    bytes.extend(digest);
    bytes
}

/// A `script_identity` payload whose digest is that of `text`.
pub(crate) fn identity_bytes(
    kind: u8,
    flags: u8,
    script: u32,
    (line, column): (u32, u32),
    realm: u64,
    text: &[u8],
) -> Vec<u8> {
    let mut p = vec![1, 0, 128, 0, kind, flags, 0, 0];
    for value in [script, line, column, 0] {
        p.extend(value.to_le_bytes());
    }
    p.extend(realm.to_le_bytes());
    p.extend((text.len() as u64).to_le_bytes());
    p.extend(Sha256::digest(text));
    p.resize(128, 0);
    p
}

fn record_bytes(state: u8, total: u32, recorded: u32, asyncs: u16, digest: [u8; 32]) -> Vec<u8> {
    let mut p = vec![1, 0, 128, 0, state, 0x08, 0, 0];
    let omitted = total - recorded;
    if omitted != 0 {
        p[5] |= 0x02;
    }
    for value in [total, recorded, omitted] {
        p.extend(value.to_le_bytes());
    }
    p.extend(asyncs.to_le_bytes());
    p.extend(asyncs.to_le_bytes());
    p.extend(0u32.to_le_bytes());
    p.extend(1u32.to_le_bytes());
    p.extend(digest);
    p.extend(frame(1, 0, 7, 30, 21));
    p.resize(128, 0);
    p
}
fn artifact(id: &str, kind: &str, bytes: &[u8]) -> Value {
    json!({"artifact_id": id, "session_id": "9", "kind": kind,
        "url": format!("https://app.example.test/{id}.js"), "sha256": hex::encode(Sha256::digest(bytes))})
}

/// The event identity index of `store`, which a record read locates
/// through, caught up: a read folds it for at most a second, which a
/// loaded test run must not depend on.
fn event_indexes(store: &Path) -> std::sync::Mutex<crate::event_index::Indexes> {
    let mut indexes = crate::event_index::Indexes::new(
        store,
        &store.with_file_name("origin-trace.jsonl"),
        &store.with_file_name("request-signals.jsonl"),
    );
    indexes
        .catch_up(std::time::Instant::now() + std::time::Duration::from_secs(120))
        .unwrap();
    std::sync::Mutex::new(indexes)
}

fn caught_up(index: &Mutex<RequestIndex>) {
    for _ in 0..4 {
        index
            .blocking_lock()
            .refresh(std::time::Instant::now() + std::time::Duration::from_secs(60))
            .unwrap();
    }
}

fn listener_record(sequence: u64, script: u32, start: u32) -> Value {
    let mut payload = vec![1, 0, 128, 0, 2, 0x08, 0, 0];
    payload.resize(80, 0);
    payload.extend([0, 1, 1, 0]);
    payload.extend(frame(1, 0, script, start, start));
    payload.push(5);
    payload.extend(b"click");
    payload.resize(128, 0);
    store_event(sequence, "runtime", "listener_dispatch", &payload)
}

fn store_event(sequence: u64, category: &str, kind: &str, payload: &[u8]) -> Value {
    json!({"protocol_version":3,"session_id":"9",
        "sequence_number":sequence.to_string(),"monotonic_time_ns":sequence.to_string(),
        "navigation_id":"0","frame_id":"1","artifact_id":"0","parent_event_id":"0",
        "request_id":"0","process_id":42,"thread_id":1,"tab_id":0,
        "category":category,"type":kind,"flags":0,"payload_encoding":"hex",
        "payload":hex::encode(payload),"payload_size":payload.len(),"payload_truncated":false})
}

fn write_store(path: &Path, events: &[Value]) {
    let text: String = events.iter().map(|event| format!("{event}\n")).collect();
    std::fs::write(path, text).unwrap();
}

/// A compiled-script artifact line for `source`, its blob written.
fn source_artifact(artifacts: &Path, id: &str, url: &str, source: &str) -> String {
    let sha = hex::encode(Sha256::digest(source));
    std::fs::create_dir_all(artifacts.join("blobs")).unwrap();
    std::fs::write(artifacts.join(format!("blobs/{sha}.bin")), source).unwrap();
    format!(
        "{}\n",
        json!({"protocol_version":1,"artifact_id":id,"session_id":"9","navigation_id":"0",
        "frame_id":"1","parent_artifact_id":"0","creator_event_id":"1","execution_context_id":"99",
        "capture_origin":"compiled_script","kind":"javascript","url":url,"mime_type":"text/javascript",
        "byte_size":source.len(),"sha256":sha,"sensitive":false,"content_path":format!("blobs/{sha}.bin")})
    )
}

fn append(path: &Path, text: &str) {
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
}

/// A version 3 artifact: the scoped header, the frames, then the segments.
pub(crate) fn scoped_artifact(
    process: u32,
    thread: u8,
    key: u64,
    frames: &[Vec<u8>],
    segments: &[Vec<u8>],
    flags: u8,
) -> Vec<u8> {
    let recorded = frames.len() as u32;
    let mut a = 0x4b53_4252u32.to_le_bytes().to_vec();
    a.extend([3, 0, 48, 0, 16, 0, flags, 0]);
    a.extend([recorded, recorded, 0].iter().flat_map(|v| v.to_le_bytes()));
    let chain = segments.len() as u16;
    a.extend([0u16, chain, chain, 0].iter().flat_map(|v| v.to_le_bytes()));
    a.extend(process.to_le_bytes());
    a.extend([thread, 0, 0, 0]);
    a.extend(key.to_le_bytes());
    for part in frames.iter().chain(segments) {
        a.extend(part);
    }
    a
}

#[test]
fn frame_counts_past_their_limits_are_rejected_without_overflow() {
    assert!(decode_record(&record_bytes(1, u32::MAX, u32::MAX, 1, [1; 32])).is_none());
}

#[test]
fn records_follow_the_shared_rules() {
    let digest = [7u8; 32];
    assert!(decode_record(&record_bytes(1, 150, 150, 0, digest)).is_some());
    let deep = record_bytes(1, 5000, 1024, 0, digest);
    let record = decode_record(&deep).unwrap();
    assert_eq!((record.recorded, record.omitted), (1024, 3976));
    let parser = [vec![1, 0, 128, 0, 2, 8], vec![0; 122]].concat();
    assert!(decode_record(&parser).is_some());
    for (at, value) in [(4, 9u8), (5, 0x18), (100, 1), (32, 0)] {
        let mut bad = record_bytes(1, 150, 150, 0, digest);
        if at == 32 {
            bad[32..64].fill(0);
        } else {
            bad[at] = value;
        }
        assert!(decode_record(&bad).is_none(), "byte {at}");
    }
    let mut bad = record_bytes(1, 160, 150, 0, digest);
    bad[5] &= !0x02;
    assert!(decode_record(&bad).is_none(), "omitted below the bound");
}

#[test]
fn names_come_from_the_source_at_the_function_start() {
    let cases = [
        ("function alpha(a) {}", "(", Some("alpha")),
        ("obj.beta = function (a) {}", "(", Some("obj.beta")),
        ("const gamma = async (a) => a", "(", Some("gamma")),
        ("x = { delta(a) {} }", "(", Some("delta")),
        ("class A { get epsilon() {} }", "(", Some("get epsilon")),
        ("x = { 'zeta': function() {} }", "(", Some("zeta")),
        ("[1].map(function (a) {})", "(a", None),
        ("if (a == function () {}) {}", "() {}", None),
    ];
    for (text, anchor, expected) in cases {
        let at = text.rfind(anchor).unwrap();
        assert_eq!(function_name(text, at).as_deref(), expected, "{text}");
    }
}

#[test]
fn version_3_identity_digests_any_length_and_names_its_backlog() {
    let source = b"function f(){}";
    let version_3 = |flags: u8, length: u64| {
        let mut payload = identity_bytes(1, flags, 7, (0, 0), 99, source);
        payload[0] = 3;
        payload[72] = 1;
        payload[32..40].copy_from_slice(&length.to_le_bytes());
        payload
    };
    let long = IDENTITY_V2_SOURCE_LIMIT + 1;
    let (_, _, queued) = decode_identity(&version_3(0x02, long)).expect("past 16 MiB");
    assert!(queued.retained && queued.sha256.is_some());
    let mut version_1 = version_3(0x02, long);
    version_1[0] = 1;
    version_1[72] = 0;
    assert!(
        decode_identity(&version_1).is_none(),
        "version 1 digests at most 16 MiB"
    );
    let (_, _, backlog) = decode_identity(&version_3(0x20, 14)).expect("backlog");
    assert!(backlog.backlog && !backlog.retained && backlog.sha256.is_some());
    assert_eq!(
        find_source(Some(&backlog), |_, _| None::<()>).unwrap_err(),
        "source_backlog"
    );
    let mut version_2 = version_3(0x20, 14);
    version_2[0] = 2;
    assert!(
        decode_identity(&version_2).is_none(),
        "version 2 names no backlog"
    );
    let mut too_large = version_3(0x04, long);
    too_large[40..72].fill(0);
    assert!(
        decode_identity(&too_large).is_none(),
        "version 3 never sets source_too_large"
    );
    let mut wasm = version_3(0x20, 14);
    wasm[4] = 2;
    assert!(
        decode_identity(&wasm).is_none(),
        "a Wasm identity names no backlog"
    );
}

#[test]
fn positions_count_utf16_columns_and_lf_lines() {
    let text = "a😀b\nc";
    let wanted: BTreeSet<u32> = [0, 3, 4, 5, 6, 9].into_iter().collect();
    let got = positions(text, &wanted);
    assert_eq!(got[&3], (5, 1, 4));
    assert_eq!(got[&5], (7, 2, 1));
    assert_eq!(got[&6], (8, 2, 2));
    assert!(!got.contains_key(&9));
}
