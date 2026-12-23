//! The run store and run identity: random nonces, records kept whole,
//! snapshots stored once and read in pages, eviction, and moving an unreadable
//! store aside.
use super::super::{
    request::Typed,
    store::{NONCE_FALLBACK, NONCE_OS, move_aside, nonce_from, snapshot_path},
};
use super::*;
use sha2::{Digest, Sha256};

#[test]
fn moving_an_unreadable_store_aside_never_replaces_a_file() {
    let directory = tempfile::tempdir().unwrap();
    let store = directory.path().join("wasm-runs-v1.json");
    let taken = directory.path().join("wasm-runs-v1.json.unreadable-7");
    std::fs::write(&taken, b"an earlier unreadable store").unwrap();
    std::fs::write(&store, b"{not json").unwrap();
    let name = move_aside(&store, 7).unwrap();
    assert_eq!(name, "wasm-runs-v1.json.unreadable-7-1");
    assert_eq!(
        std::fs::read(&taken).unwrap(),
        b"an earlier unreadable store"
    );
    assert_eq!(
        std::fs::read(directory.path().join(&name)).unwrap(),
        b"{not json"
    );
    assert!(!store.exists());
}

#[test]
fn a_run_id_is_random_not_derived_from_the_inputs() {
    // run_id carried 48 bits of inputs_digest, which a reader could test
    // guesses at the inputs against.
    let (request, limits) = request(json!({}));
    let first = run_blocking_record(&request, limits);
    let second = run_blocking_record(&request, limits);
    assert_eq!(
        first["provenance"]["inputs_digest"],
        second["provenance"]["inputs_digest"]
    );
    let digest = first["provenance"]["inputs_digest"].as_str().unwrap();
    for record in [&first, &second] {
        let id = record["run_id"].as_str().unwrap();
        let nonce = id.rsplit('-').next().unwrap();
        assert_eq!(nonce.len(), 24, "{id}");
        assert!(
            shares_no_window(nonce, digest),
            "{id} carries part of {digest}"
        );
    }
    assert_ne!(first["run_id"], second["run_id"]);
}

/// Whether no 8-hex-digit window of `nonce` appears anywhere in `digest`.
/// Any slice of the digest, not only its prefix, would let a reader test
/// guesses at the inputs; a random nonce matches one with odds near 1e-7.
fn shares_no_window(nonce: &str, digest: &str) -> bool {
    (0..=nonce.len().saturating_sub(8)).all(|start| !digest.contains(&nonce[start..start + 8]))
}

#[test]
fn nonces_are_distinct_across_back_to_back_calls() {
    // A run_id is wr-<milliseconds>-<nonce>, so runs in the same
    // millisecond differ only by the nonce. The test requires calls that
    // did share a millisecond, and every nonce to be distinct.
    let millis = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    };
    let calls = (0..1000).map(|_| (millis(), nonce().0)).collect::<Vec<_>>();
    let shared = calls.windows(2).any(|pair| pair[0].0 == pair[1].0);
    assert!(shared, "no two calls fell in one millisecond");
    let nonces = calls
        .iter()
        .map(|(_, nonce)| nonce)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(nonces.len(), 1000, "a nonce repeated");
    assert!(
        nonces
            .iter()
            .all(|nonce| nonce.len() == 24 && nonce.bytes().all(|b| b.is_ascii_hexdigit()))
    );
    let digest = "0123456789abcdef".repeat(4);
    assert!(
        !shares_no_window(&digest[10..34], &digest),
        "the window check finds a slice from the middle"
    );
}

#[test]
fn the_fallback_nonce_is_24_digits_and_says_so() {
    // The fallback gave 16 digits where 24 are documented, and nothing
    // recorded that it was used.
    let (first, source) = nonce_from(None);
    assert_eq!(source, NONCE_FALLBACK);
    assert_eq!(first.len(), 24);
    assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_ne!(nonce_from(None).0, first);
    assert_eq!(nonce_from(Some([7; 12])), ("07".repeat(12), NONCE_OS));
    let record = run_blocking_record(&request(json!({})).0, request(json!({})).1);
    assert_eq!(record["provenance"]["run_id_source"], NONCE_OS);
}

/// The record run_blocking builds for one artifact in a fresh store.
fn run_blocking_record(request: &Request, limits: Limits) -> Value {
    let directory = tempfile::tempdir().unwrap();
    let bytes = module(&fixture("arith.wat"));
    let hash = hex::encode(Sha256::digest(&bytes));
    std::fs::create_dir_all(directory.path().join("blobs")).unwrap();
    std::fs::write(directory.path().join(format!("blobs/{hash}.bin")), &bytes).unwrap();
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/a.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    std::fs::write(
        directory.path().join("manifest.jsonl"),
        format!("{artifact}\n"),
    )
    .unwrap();
    let mut request = request.clone();
    request.sha256 = hash;
    request.args = vec![
        Typed {
            ty: "i32".into(),
            value: "1".into(),
        },
        Typed {
            ty: "i32".into(),
            value: "2".into(),
        },
    ];
    run_blocking(directory.path(), &request, limits).unwrap().0
}

/// A fresh artifact store holding `bytes` as artifact 1, and `body` as a
/// request for it (artifact_id, sha256 and the confirmation filled in).
fn store_with(bytes: &[u8], mut body: Value) -> (tempfile::TempDir, Request, Limits) {
    let directory = tempfile::tempdir().unwrap();
    let hash = hex::encode(Sha256::digest(bytes));
    std::fs::create_dir_all(directory.path().join("blobs")).unwrap();
    std::fs::write(directory.path().join(format!("blobs/{hash}.bin")), bytes).unwrap();
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/a.wasm","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    std::fs::write(
        directory.path().join("manifest.jsonl"),
        format!("{artifact}\n"),
    )
    .unwrap();
    body["artifact_id"] = json!("1");
    body["sha256"] = json!(hash);
    body["confirm_offline_execution"] = json!(true);
    let (request, limits) = Request::parse(&serde_json::to_vec(&body).unwrap()[..]).unwrap();
    (directory, request, limits)
}

/// Runs, checks and stores as `Runs::run` does, and returns the store.
pub(super) fn run_stored(bytes: &[u8], body: Value) -> (tempfile::TempDir, Value) {
    let (directory, request, limits) = store_with(bytes, body);
    let (record, snapshot) = run_blocking(directory.path(), &request, limits).unwrap();
    checked(&record).unwrap();
    persist(directory.path(), &record, snapshot.as_deref()).unwrap();
    (directory, record)
}

/// Every byte of one stored read, read back through `memory` in pages.
fn read_back(root: &Path, record: &Value, read: usize, page: u64) -> Vec<u8> {
    let run_id = record["run_id"].as_str().unwrap();
    let (mut bytes, mut start) = (Vec::new(), 0);
    loop {
        let value = memory(root, run_id, read, start, page).unwrap();
        assert!(value["length"].as_u64().unwrap() <= page);
        bytes.extend(hex::decode(value["hex"].as_str().unwrap()).unwrap());
        match value["next_start"].as_u64() {
            Some(next) => start = next,
            None => break,
        }
    }
    assert_eq!(
        hex::encode(Sha256::digest(&bytes)),
        record["memory_reads"][read]["sha256"]
    );
    bytes
}

#[test]
fn reads_of_any_size_are_stored_once_and_read_whole_in_pages() {
    // 16 reads of at most 32 KiB in total were refused past that with 400,
    // so a run could not show a buffer larger than 32 KiB.
    let pattern = (0..300 * 1024)
        .map(|i| (i * 7 % 251) as u8)
        .collect::<Vec<_>>();
    let tail = vec![0x5a; 12 * 1024];
    let reads = json!([
        {"offset": 0, "length": pattern.len()},
        {"offset": 0, "length": pattern.len()},
        {"offset": 100 * 1024, "length": 300 * 1024},
        {"offset": 500 * 1024, "length": tail.len()},
        {"offset": 512 * 1024, "length": 1},
    ]);
    let (directory, record) = run_stored(
        &module("(module (memory 8) (func (export \"run\")))"),
        json!({"export": "run", "memory_reads": reads,
            "memory_writes": [{"offset": 0, "hex": hex::encode(&pattern)},
                {"offset": 500 * 1024, "hex": hex::encode(&tail)}],
            "expect": {"memory": [{"read": 0, "hex": hex::encode(&pattern)}]}}),
    );
    assert_eq!(record["expectation"]["all_match"], true);
    assert_eq!(record["memory_reads"][4]["status"], "out_of_bounds");
    assert!(record["memory_reads"][0].get("hex").is_none());
    // The reads cover 0..400 KiB and 500..512 KiB once each, not the
    // 912 KiB they ask for.
    let snapshot = &record["memory_snapshot"];
    assert_eq!(snapshot["byte_size"], 412 * 1024);
    assert_eq!(snapshot["ranges"].as_array().unwrap().len(), 2);
    let stored = std::fs::metadata(snapshot_path(
        directory.path(),
        record["run_id"].as_str().unwrap(),
    ))
    .unwrap();
    assert_eq!(stored.len(), 412 * 1024);
    assert_eq!(read_back(directory.path(), &record, 0, 65_536), pattern);
    assert_eq!(read_back(directory.path(), &record, 1, 1_000_000), pattern);
    let shifted = read_back(directory.path(), &record, 2, 4096);
    assert_eq!(&shifted[..200 * 1024], &pattern[100 * 1024..]);
    assert!(shifted[200 * 1024..].iter().all(|&byte| byte == 0));
    assert_eq!(read_back(directory.path(), &record, 3, 7), tail);
    let run_id = record["run_id"].as_str().unwrap();
    for (read, start, status) in [(4, 0, 404), (5, 0, 404), (3, 12 * 1024 + 1, 400)] {
        assert_eq!(
            memory(directory.path(), run_id, read, start, 1)
                .unwrap_err()
                .status,
            status
        );
    }
    let end = memory(directory.path(), run_id, 3, 12 * 1024, 1).unwrap();
    assert_eq!(
        (end["length"].clone(), end["next_start"].clone()),
        (json!(0), Value::Null)
    );
    // A snapshot whose size differs from its record is not read.
    std::fs::write(snapshot_path(directory.path(), run_id), b"short").unwrap();
    assert_eq!(
        memory(directory.path(), run_id, 0, 0, 1)
            .unwrap_err()
            .status,
        500
    );
}

#[test]
fn an_evicted_run_takes_its_snapshot_with_it() {
    let bytes = module("(module (memory 1) (func (export \"run\")))");
    let (directory, request, limits) = store_with(
        &bytes,
        json!({"export": "run", "memory_reads": [{"offset": 0, "length": 8}]}),
    );
    let mut ids = Vec::new();
    for _ in 0..=MAX_RUNS {
        let (record, snapshot) = run_blocking(directory.path(), &request, limits).unwrap();
        persist(directory.path(), &record, snapshot.as_deref()).unwrap();
        ids.push(record["run_id"].as_str().unwrap().to_owned());
    }
    assert!(!snapshot_path(directory.path(), &ids[0]).exists());
    assert!(
        ids[1..]
            .iter()
            .all(|id| snapshot_path(directory.path(), id).exists())
    );
    let listed = list(directory.path(), None, 0, 1).unwrap();
    assert_eq!(listed["evicted_runs"], 1);
}

#[test]
fn a_read_stored_inline_before_snapshots_is_still_paged() {
    let directory = tempfile::tempdir().unwrap();
    let document = json!({"schema": STORE_SCHEMA, "evicted_runs": 0, "runs": [{
        "schema": SCHEMA, "run_id": "wr-1-00",
        "memory_reads": [{"offset": 4, "length": 3, "status": "read",
            "sha256": hex::encode(Sha256::digest([1, 2, 3])), "hex": "010203"}]}]});
    crate::durable::write_private(
        &store_path(directory.path()),
        &serde_json::to_vec(&document).unwrap(),
    )
    .unwrap();
    let page = memory(directory.path(), "wr-1-00", 0, 1, 5).unwrap();
    assert_eq!(page["hex"], "0203");
    assert_eq!(page["memory_offset"], 4);
    assert_eq!(page["next_start"], Value::Null);
    assert_eq!(
        memory(directory.path(), "wr-1-01", 0, 0, 1)
            .unwrap_err()
            .status,
        404
    );
}

#[test]
fn a_record_is_kept_whole() {
    // A record was trimmed to fit what reb-api mcp inlines: names cut to
    // 128 bytes, results to 64, the function type to its counts, the
    // request echo to its size and import calls to a prefix.
    let wide = " i64".repeat(1000);
    let name = "\\01".repeat(300);
    let mut source = String::from("(module");
    for index in 0..40 {
        source.push_str(&format!("(import \"{name}\" \"f{index}\" (func))"));
    }
    source.push_str(&format!(
        "(memory 1) (func (export \"run\") (param{wide}) (result{wide}) {}))",
        "(i64.const -9223372036854775808)".repeat(1000)
    ));
    let value = json!({"type": "i64", "value": "-9223372036854775808"});
    let (_directory, record) = run_stored(
        &module(&source),
        json!({"export": "run", "args": vec![value; 1000],
            "memory_writes": [{"offset": 0, "hex": "ab".repeat(65_536)}]}),
    );
    assert_eq!(
        record["outcome"]["status"], "returned",
        "{}",
        record["outcome"]
    );
    assert_eq!(record["size_trimmed"], json!([]));
    assert_eq!(record["results"].as_array().unwrap().len(), 1000);
    assert_eq!(
        record["function"]["type"]["params"]
            .as_array()
            .unwrap()
            .len(),
        1000
    );
    assert_eq!(record["imports"].as_array().unwrap().len(), 40);
    assert_eq!(record["imports"][0]["module"].as_str().unwrap().len(), 300);
    assert_eq!(
        record["request"]["memory_writes"][0]["hex"]
            .as_str()
            .unwrap()
            .len(),
        131_072
    );
    assert_eq!(record["memory_snapshot"], Value::Null);
}

#[test]
fn the_contract_requires_size_trimmed_and_run_id_source() {
    // Neither field was in the WasmRun contract, so a record without them,
    // or with an unknown source, passed the check before storage.
    let record = run_blocking_record(&request(json!({})).0, request(json!({})).1);
    assert!(checked(&record).is_ok());
    let mut missing = record.clone();
    missing.as_object_mut().unwrap().remove("size_trimmed");
    assert!(
        checked(&missing).is_err(),
        "a record without size_trimmed passed"
    );
    let mut unsourced = record.clone();
    unsourced["provenance"]
        .as_object_mut()
        .unwrap()
        .remove("run_id_source");
    assert!(
        checked(&unsourced).is_err(),
        "a record without run_id_source passed"
    );
    let mut unknown = record;
    unknown["provenance"]["run_id_source"] = json!("clock");
    assert!(
        checked(&unknown).is_err(),
        "an unknown run_id_source passed"
    );
}
