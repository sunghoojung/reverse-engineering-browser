//! The next analysis goes on from where the last one stopped, and must answer
//! as one that reads the whole store: whatever the store held when the last
//! one stopped, also in the middle of a line, and also when the store is no
//! longer the one that was read.
use super::*;
use crate::vm_opcode::{native_js::tests as script_dispatch, wasm_dispatch};
use std::{fs, io::Write, path::PathBuf};

struct Fixture {
    root: tempfile::TempDir,
    store: PathBuf,
}

/// A script that dispatches at its switch, and where that is.
const SCRIPT: &str = "function run(code){let pc=0,acc=0;while(pc<code.length){switch(code[pc++]){case 0:acc+=1;break;case 1:acc*=2;break;case 2:return acc;}}}";

fn blob(root: &Path, id: &str, kind: &str, bytes: &[u8]) -> Value {
    let hash = hex::encode(Sha256::digest(bytes));
    fs::write(root.join(format!("blobs/{hash}.bin")), bytes).unwrap();
    let wasm = kind == "wasm";
    json!({"protocol_version":1,"artifact_id":id,"session_id":"1","navigation_id":"1","frame_id":"1",
        "parent_artifact_id":"0","creator_event_id":"0","execution_context_id":"1","kind":kind,
        "capture_origin":if wasm {"webassembly_compile"} else {"dynamic_javascript"},
        "url":"fixture://continuation/source","mime_type":if wasm {"application/wasm"} else {"text/javascript"},
        "byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")})
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("blobs")).unwrap();
        let modules: Value = serde_json::from_str(include_str!(
            "../../../../tools/fixtures/vm-dynamic-debug/wasm-dispatch.json"
        ))
        .unwrap();
        let module = hex::decode(modules["two_br_tables"].as_str().unwrap()).unwrap();
        let manifest = [
            blob(root.path(), "1", "wasm", &module),
            blob(root.path(), "2", "javascript", SCRIPT.as_bytes()),
        ];
        fs::write(
            root.path().join("manifest.jsonl"),
            manifest.map(|artifact| format!("{artifact}\n")).concat(),
        )
        .unwrap();
        let store = root.path().join("events.jsonl");
        Self { root, store }
    }
    fn holds(&self, bytes: &[u8]) {
        fs::write(&self.store, bytes).unwrap();
    }
    fn grows_by(&self, bytes: &[u8]) {
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&self.store)
            .unwrap();
        file.write_all(bytes).unwrap();
    }
    /// The three documents after another analysis with what `kept` holds.
    fn next(&self, kept: &mut Kept) -> [Value; 3] {
        let documents =
            build_documents(kept, self.root.path(), &self.store, &Progress::default()).unwrap();
        [
            documents.analysis.document().unwrap(),
            documents.opcode_workspace.unwrap(),
            documents.host_links.unwrap(),
        ]
    }
    fn fresh(&self) -> [Value; 3] {
        self.next(&mut Kept::default())
    }
}

/// Lines of every kind the analysis tells apart: dispatches of both runtimes,
/// some of a site the module does not have, browser records with and without a
/// VM parent, gaps, a repeated record, two that contradict an earlier one, and
/// lines no record can be read from.
fn lines() -> Vec<Vec<u8>> {
    let anchor = SCRIPT.find("switch").unwrap() as u32;
    let numbered = |mut event: Value, sequence: u64| {
        event["sequence_number"] = json!(sequence.to_string());
        event
    };
    let host = |sequence: u64, parent: u64, category: &str| {
        json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),"process_id":1,
            "thread_id":1,"monotonic_time_ns":sequence.to_string(),"navigation_id":"1","frame_id":"1",
            "artifact_id":"1","request_id":"0","parent_event_id":parent.to_string(),"flags":0,"payload_size":0,
            "payload_encoding":"hex","payload_truncated":false,"category":category,"type":"api_call","payload":""})
    };
    let gap = |sequence: u64, artifact: &str| {
        let mut gap = host(sequence, 0, "vm");
        gap["type"] = json!("gap");
        gap["artifact_id"] = json!(artifact);
        gap["dropped_event_count"] = json!("3");
        gap
    };
    let mut refused = wasm_dispatch::event(1);
    let mut payload = hex::decode(refused["payload"].as_str().unwrap()).unwrap();
    payload[8] += 1;
    refused["payload"] = json!(hex::encode(payload));
    let script = |sequence, selector| {
        script_dispatch::event(sequence, &script_dispatch::record(SCRIPT, anchor, selector))
    };
    let mut contradicts = numbered(wasm_dispatch::event(2), 1);
    contradicts["flags"] = json!(1);
    let mut unnumbered = host(1, 0, "canvas");
    unnumbered["sequence_number"] = json!("0");
    let mut lines = [
        numbered(wasm_dispatch::event(0), 1),
        host(2, 1, "canvas"),
        script(3, 0),
        numbered(refused.clone(), 4),
        gap(4, "1"),
        host(5, 0, "navigator"),
        numbered(wasm_dispatch::event(u32::MAX), 6),
        script(7, 1),
        numbered(wasm_dispatch::event(0), 6 + 2),
        // The same record twice, then one that contradicts the first.
        host(2, 1, "canvas"),
        numbered(wasm_dispatch::event(1), 9),
        contradicts,
        host(10, 9, "canvas"),
        gap(10, "0"),
        unnumbered,
        script(11, 2),
        // A browser record another contradicts, whose parent stays.
        host(5, 9, "canvas"),
        numbered(refused, 12),
        host(13, 12, "web_audio"),
    ]
    .iter()
    .map(|event| event.to_string().into_bytes())
    .collect::<Vec<_>>();
    lines.insert(3, b"{\"category\":\"vm\",".to_vec());
    lines.insert(8, vec![b'x'; 20_000]);
    lines.insert(12, vec![0; 16]);
    lines
}

fn joined(lines: &[Vec<u8>]) -> Vec<u8> {
    lines
        .iter()
        .flat_map(|line| line.iter().chain(b"\n"))
        .copied()
        .collect()
}

#[test]
fn an_analysis_that_goes_on_answers_as_one_that_reads_the_whole_store() {
    let fixture = Fixture::new();
    let lines = lines();
    let whole = joined(&lines);
    fixture.holds(&whole);
    let expected = fixture.fresh();
    // The fixture exercises what it says: each of these is in the answer.
    let [analysis, workspace, links] = &expected;
    let reasons = analysis["input_coverage"]["omissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| (row["reason"].as_str().unwrap(), &row["observed_records"]))
        .collect::<Vec<_>>();
    assert_eq!(
        reasons,
        [
            ("malformed-event", &json!(2)),
            ("event-line-byte-limit", &json!(1)),
            ("conflicting-event-identity", &json!(2)),
            ("invalid-event-contract", &json!(1)),
            ("capture-gap", &json!(2)),
        ]
    );
    let of = |artifact: &str| {
        workspace["workspaces"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["interpreter_artifact_id"] == artifact)
            .unwrap()
    };
    assert_eq!(of("1")["native_wasm_observation_count"], 3);
    assert_eq!(of("2")["native_js_observation_count"], 3);
    assert!(!links["workspaces"][0].is_null());

    // Every place the last analysis can have stopped at: after each line, and
    // before its newline, in its middle and after its first byte.
    let mut stops = vec![0];
    let mut end = 0;
    for line in &lines {
        let start = end;
        end += line.len() + 1;
        stops.extend([start + 1, start + line.len() / 2, end - 1, end]);
    }
    for stop in stops {
        let mut kept = Kept::default();
        fixture.holds(&whole[..stop]);
        fixture.next(&mut kept);
        fixture.grows_by(&whole[stop..]);
        assert_eq!(fixture.next(&mut kept), expected, "stopped at byte {stop}");
    }

    // One analysis after another over the whole life of the store.
    let mut kept = Kept::default();
    fixture.holds(b"");
    for line in &lines {
        fixture.grows_by(line);
        assert_eq!(fixture.next(&mut kept), fixture.fresh());
        fixture.grows_by(b"\n");
        assert_eq!(fixture.next(&mut kept), fixture.fresh());
    }
}

#[test]
fn a_store_that_is_not_the_one_read_is_read_from_its_start() {
    let fixture = Fixture::new();
    let lines = lines();
    let whole = joined(&lines);
    let other = joined(&lines.iter().rev().cloned().collect::<Vec<_>>());
    assert_eq!(whole.len(), other.len());
    let read = || {
        let mut kept = Kept::default();
        fixture.holds(&whole);
        fixture.next(&mut kept);
        kept
    };
    type Change<'a> = (&'a str, &'a dyn Fn());
    let changes: [Change<'_>; 5] = [
        ("cut short", &|| fixture.holds(&whole[..whole.len() / 2])),
        ("cleared", &|| fixture.holds(b"")),
        ("written again", &|| fixture.holds(&other)),
        ("written again and longer", &|| {
            fixture.holds(&[other.as_slice(), &whole].concat());
        }),
        ("replaced", &|| {
            let next = fixture.root.path().join("next.jsonl");
            fs::write(&next, [&whole, other.as_slice()].concat()).unwrap();
            fs::rename(&next, &fixture.store).unwrap();
        }),
    ];
    for (name, change) in changes {
        let mut kept = read();
        change();
        assert_eq!(fixture.next(&mut kept), fixture.fresh(), "{name}");
    }
    let mut kept = read();
    fs::remove_file(&fixture.store).unwrap();
    assert_eq!(fixture.next(&mut kept), fixture.fresh(), "removed");
}

#[test]
fn a_content_kept_from_the_last_analysis_is_read_again_when_its_file_changed() {
    let fixture = Fixture::new();
    fixture.holds(&joined(&lines()));
    let mut kept = Kept::default();
    assert_eq!(fixture.next(&mut kept)[0]["summary"]["failed_count"], 0);
    let hash = hex::encode(Sha256::digest(SCRIPT));
    let path = fixture.root.path().join(format!("blobs/{hash}.bin"));
    fs::write(&path, SCRIPT.replace("acc+=1", "acc+=9")).unwrap();
    let after = fixture.next(&mut kept);
    assert_eq!(after[0]["summary"]["failed_count"], 1);
    assert_eq!(after, fixture.fresh());
    fs::remove_file(&path).unwrap();
    assert_eq!(fixture.next(&mut kept), fixture.fresh());
}
