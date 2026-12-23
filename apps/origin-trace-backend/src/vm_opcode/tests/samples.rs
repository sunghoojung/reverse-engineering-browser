//! Retained dispatch samples, dispatch-budget gaps and runtime snapshots:
//! exact payloads, scoped invocations and what never counts as guest evidence.
use super::*;

fn budget_gap(sequence: u64, dropped: u64) -> Value {
    json!({
        "protocol_version":2,
        "session_id":"1",
        "sequence_number":sequence.to_string(),
        "process_id":1,
        "navigation_id":"1",
        "frame_id":"1",
        "artifact_id":"1",
        "request_id":"0",
        "category":"vm",
        "type":"gap",
        "payload_encoding":"hex",
        "payload":hex::encode(dropped.to_string()),
    })
}

#[test]
fn dispatch_budget_gap_keeps_a_capped_trace_incomplete() {
    let source = fixture("stack-vm.js");
    let (_, _, with_samples) = analyze(&source, &[event(80), budget_gap(9, 16)]);
    let workspace = &with_samples["workspaces"][0];
    assert_eq!(workspace["sample_count"], 1);
    let omissions = workspace["coverage"]["omissions"].as_array().unwrap();
    let budget = omissions
        .iter()
        .find(|omission| omission["reason"] == "dispatch-sample-budget")
        .expect("budget omission");
    assert!(budget["detail"].as_str().unwrap().contains("omitted 16"));
    assert!(budget["detail"].as_str().unwrap().len() <= 240);
    assert!(
        omissions
            .iter()
            .all(|omission| omission["reason"] != "sampler-unavailable")
    );
    assert_eq!(workspace["coverage"]["complete"], false);
    assert_schema(&with_samples);

    let (_, _, dropped_only) = analyze(&source, &[budget_gap(4, 16)]);
    let empty = &dropped_only["workspaces"][0];
    assert_eq!(empty["sample_count"], 0);
    assert!(
        empty["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|omission| omission["reason"] == "dispatch-sample-budget")
    );
    assert!(
        empty["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|omission| omission["reason"] != "sampler-unavailable")
    );
    assert_eq!(empty["coverage"]["complete"], false);
    assert_schema(&dropped_only);

    let mut other_artifact = budget_gap(4, 3);
    other_artifact["artifact_id"] = json!("9");
    let (_, _, unrelated) = analyze(&source, &[event(80), other_artifact]);
    assert!(
        unrelated["workspaces"][0]["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|omission| omission["reason"] != "dispatch-sample-budget")
    );
}

#[test]
fn xor_fixture_links_verified_post_decode_snapshot() {
    let fixture_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/fixtures/vm-dynamic-debug/xor-decoded");
    let root = tempfile::tempdir().expect("artifact store");
    fs::create_dir_all(root.path().join("blobs")).expect("blob directory");
    fs::copy(
        fixture_root.join("manifest.jsonl"),
        root.path().join("manifest.jsonl"),
    )
    .expect("fixture manifest");
    for hash in [
        "aba178af847d52cbe0819d83a74bfdac897feeb1c28389c7768f332e2190834e",
        "7faf3df3cefb51668c15e6ce97d40465fbf4b8673eb555debc22140faae9cd7a",
    ] {
        fs::copy(
            fixture_root.join(format!("blobs/{hash}.bin")),
            root.path().join(format!("blobs/{hash}.bin")),
        )
        .expect("fixture blob");
    }
    let events = root.path().join("events.jsonl");
    fs::write(&events, b"").expect("event store");
    crate::vm::store(root.path(), &events).expect("VM documents");
    let workspace: Value = serde_json::from_slice(
        &fs::read(root.path().join("analysis/vm-opcode-workspace-v2.json"))
            .expect("opcode workspace"),
    )
    .expect("workspace JSON");
    assert_eq!(workspace["summary"]["workspace_count"], 1);
    assert_eq!(workspace["workspaces"][0]["bytecode_artifact_id"], "2");
    assert_eq!(
        workspace["workspaces"][0]["snapshots"][0]["preview_hex"],
        hex::encode(b"P1P2QS\n")
    );
    assert!(
        !workspace["workspaces"][0]["snapshots"][0]["preview_hex"]
            .as_str()
            .unwrap()
            .contains("5c783061")
    );
    assert_schema(&workspace);
}

#[test]
fn snapshot_parent_and_scope_are_exact_and_metadata_is_validated() {
    let fixture_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/fixtures/vm-dynamic-debug/xor-decoded");
    let records = fs::read_to_string(fixture_root.join("manifest.jsonl")).unwrap();
    let artifacts: Vec<Value> = records
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let interpreter = &artifacts[0];
    let snapshot = &artifacts[1];
    validate_snapshot_artifact(snapshot).unwrap();
    assert_eq!(
        snapshots(&fixture_root, interpreter, std::slice::from_ref(snapshot))
            .0
            .len(),
        1
    );
    for field in [
        "parent_artifact_id",
        "session_id",
        "navigation_id",
        "frame_id",
    ] {
        let mut mismatch = snapshot.clone();
        mismatch[field] = json!("0");
        assert!(
            snapshots(&fixture_root, interpreter, &[mismatch])
                .0
                .is_empty(),
            "{field}"
        );
    }
    // A sensitive child of the interpreter, or one with no flag, yields no preview.
    let mut sensitive = snapshot.clone();
    sensitive["sensitive"] = json!(true);
    let mut unflagged = snapshot.clone();
    unflagged.as_object_mut().unwrap().remove("sensitive");
    for child in [sensitive, unflagged] {
        assert!(snapshots(&fixture_root, interpreter, &[child]).0.is_empty());
    }
    for (field, value) in [
        ("execution_context_id", "0"),
        ("kind", "javascript"),
        ("capture_origin", "dynamic_javascript"),
    ] {
        let mut invalid = snapshot.clone();
        invalid[field] = json!(value);
        assert!(validate_snapshot_artifact(&invalid).is_err(), "{field}");
    }
}

#[test]
fn canvas_burst_and_snapshot_do_not_create_guest_dispatch_evidence() {
    let mut events = (0..256)
        .map(|index| {
            let mut host = event(80);
            host["sequence_number"] = json!((index + 2).to_string());
            host["category"] = json!("canvas");
            host["type"] = json!("api_call");
            host["payload"] = json!(hex::encode(b"canvas.getImageData"));
            host
        })
        .collect::<Vec<_>>();
    // An invocation marker alone is not a dispatch sample either.
    events.insert(0, invocation());
    let (root, _, document) =
        analyze_with_snapshot(&fixture("stack-vm.js"), &events, Some(&[1, 2, 3]));
    let workspace = &document["workspaces"][0];
    assert_eq!(workspace["sample_count"], 0);
    assert_eq!(workspace["samples"], json!([]));
    assert_eq!(workspace["snapshots"].as_array().unwrap().len(), 1);
    assert!(
        workspace["handlers"]
            .as_array()
            .unwrap()
            .iter()
            .all(|handler| { handler["state"] != "observed" && handler["sample_count"] == 0 })
    );
    let omission = workspace["coverage"]["omissions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|omission| omission["reason"] == "sampler-unavailable")
        .unwrap();
    let detail = omission["detail"].as_str().unwrap();
    assert!(detail.starts_with("No dispatch samples of this script were kept, so its handlers come from the code alone."), "{detail}");
    // This script has a site file, so the reader is led to it. Nobody with the
    // released browser is told to build one.
    assert!(workspace["js_dispatch_arming"]["file"].is_string());
    assert!(
        detail.contains("Native probe sites") && detail.contains("REB_NATIVE_JS_DISPATCH_SITES")
    );
    assert!(!detail.to_ascii_lowercase().contains("rebuil"), "{detail}");
    assert!(!detail.contains("no guest dispatch emitter"));
    assert!(detail.len() <= 240);
    assert_schema(&document);
    assert_ui_accepts(root.path());
}

fn change_payload(event: &mut Value, change: impl FnOnce(&mut Vec<u8>)) {
    let mut bytes = hex::decode(event["payload"].as_str().unwrap()).unwrap();
    change(&mut bytes);
    event["payload"] = json!(hex::encode(bytes));
}

fn invocation() -> Value {
    let mut marker = event(0);
    marker["type"] = json!("vm_finding");
    marker["sequence_number"] = json!("1");
    let mut bytes = vec![0u8; 128];
    bytes[0..8].copy_from_slice(&[1, 0, 128, 0, 3, 0, 1, 4]);
    let label = b"owned-stack-v1";
    bytes[8..10].copy_from_slice(&(label.len() as u16).to_le_bytes());
    for offset in [24, 32, 40] {
        bytes[offset..offset + 8].copy_from_slice(&1u64.to_le_bytes());
    }
    bytes[48..56].copy_from_slice(&2u64.to_le_bytes());
    bytes[72..72 + label.len()].copy_from_slice(label);
    marker["payload"] = json!(hex::encode(bytes));
    marker
}

#[test]
fn dispatch_retains_exact_payload_and_scoped_invocation_units() {
    let mut value = event(80);
    value["sequence_number"] = json!("2");
    value["parent_event_id"] = json!("1");
    change_payload(&mut value, |bytes| {
        bytes[4..8].copy_from_slice(&10u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&3u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&8u32.to_le_bytes());
        bytes[48..56].copy_from_slice(&2u64.to_le_bytes());
        bytes[57] = 2;
    });
    let (_, _, document) = analyze(&fixture("stack-vm.js"), &[invocation(), value.clone()]);
    let workspace = &document["workspaces"][0];
    let sample = &workspace["samples"][0];
    assert_eq!(sample["instruction_pointer"], 10);
    assert_eq!(sample["handler_index"], 3);
    assert_eq!(sample["sample_index"], 8);
    assert_eq!(sample["operand_count"], 2);
    assert_eq!(sample["bytecode_artifact_id"], "2");
    assert_eq!(sample["instruction_pointer_units"], "instruction-index");
    assert_eq!(sample["invocation_id"], "1");
    assert_eq!(sample["invocation_event"]["sequence_number"], "1");
    assert_eq!(sample["event"]["sequence_number"], "2");
    assert_eq!(workspace["sample_count"], 1);
    assert_eq!(
        workspace["source_artifact_sha256"],
        hex::encode(Sha256::digest(fixture("stack-vm.js")))
    );
    assert_schema(&document);

    for wrong in [
        "session_id",
        "process_id",
        "navigation_id",
        "frame_id",
        "artifact_id",
    ] {
        let mut marker = invocation();
        marker[wrong] = if wrong == "process_id" {
            json!(9)
        } else {
            json!("9")
        };
        let (_, _, rejected) = analyze(&fixture("stack-vm.js"), &[marker, value.clone()]);
        assert_eq!(
            rejected["workspaces"][0]["samples"][0]["instruction_pointer_units"], "unknown",
            "{wrong}"
        );
        assert!(rejected["workspaces"][0]["samples"][0]["invocation_id"].is_null());
    }
    let mut marker = invocation();
    change_payload(&mut marker, |bytes| bytes[112] = 1);
    let (_, _, rejected) = analyze(&fixture("stack-vm.js"), &[marker, value]);
    assert_eq!(
        rejected["workspaces"][0]["samples"][0]["instruction_pointer_units"],
        "unknown"
    );
}

#[test]
fn dispatch_rejects_wrong_interpreter_scope_short_reserved_and_truncated() {
    let source = fixture("stack-vm.js");
    let mut cases = Vec::new();
    for offset in [20, 24, 32, 40, 56, 58, 64, 72, 112, 127] {
        let mut value = event(80);
        change_payload(&mut value, |bytes| {
            if [24, 32, 40].contains(&offset) {
                bytes[offset..offset + 8].copy_from_slice(&0u64.to_le_bytes());
            } else {
                bytes[offset] = 1;
            }
        });
        cases.push(value);
    }
    let mut wrong_interpreter = event(80);
    change_payload(&mut wrong_interpreter, |bytes| {
        bytes[40..48].copy_from_slice(&2u64.to_le_bytes())
    });
    cases.push(wrong_interpreter);
    let mut short = event(80);
    change_payload(&mut short, |bytes| {
        bytes.pop();
    });
    cases.push(short);
    for key in ["session_id", "navigation_id", "frame_id", "artifact_id"] {
        let mut value = event(80);
        value[key] = json!("2");
        cases.push(value);
    }
    let mut truncated = event(80);
    truncated["payload_truncated"] = json!(true);
    cases.push(truncated);
    for value in cases {
        let (_, _, document) = analyze(&source, &[value]);
        let workspace = &document["workspaces"][0];
        assert_eq!(workspace["sample_count"], 0);
        assert!(workspace["samples"].as_array().unwrap().is_empty());
        assert!(
            workspace["handlers"]
                .as_array()
                .unwrap()
                .iter()
                .all(|handler| handler["state"] == "inferred")
        );
        assert!(
            workspace["coverage"]["omissions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["reason"] == "sampler-unavailable")
        );
        assert_schema(&document);
    }
}

#[test]
fn dispatch_unknown_opcode_and_retention_limit_preserve_total_counts() {
    let mut events = Vec::new();
    for index in 0..MAX_SAMPLES + 2 {
        let mut value = event(if index == 0 { 99 } else { 80 });
        value["sequence_number"] = json!((index + 1).to_string());
        events.push(value);
    }
    let (_, _, document) = analyze(&fixture("stack-vm.js"), &events);
    let workspace = &document["workspaces"][0];
    assert_eq!(workspace["samples"].as_array().unwrap().len(), MAX_SAMPLES);
    assert_eq!(workspace["sample_count"], MAX_SAMPLES + 2);
    assert_eq!(document["summary"]["sample_count"], MAX_SAMPLES + 2);
    assert_eq!(workspace["samples"][0]["opcode"], 99);
    let push = workspace["handlers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["opcode"] == 80)
        .unwrap();
    assert_eq!(push["sample_count"], MAX_SAMPLES + 1);
    assert!(
        workspace["unknowns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row.as_str().unwrap().contains("99"))
    );
    assert!(
        workspace["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["reason"] == "sample-limit")
    );
    assert_schema(&document);
}

#[test]
fn workspace_v1_is_not_guessed_into_v2() {
    let (_, _, mut document) = analyze(&fixture("stack-vm.js"), &[]);
    document["contract_version"] = json!(1);
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../../protocol/vm-opcode-workspace-v2.schema.json"
    ))
    .unwrap();
    assert!(
        !jsonschema::validator_for(&schema)
            .unwrap()
            .is_valid(&document)
    );
}
