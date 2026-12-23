//! The memory of the VM analysis follows what a session ran, not how long it
//! ran: ten times the records of the same sites cost no more memory.
#![cfg(unix)]
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
    process::Command,
};

/// A module with one dispatch site, and a store of `records` dispatches at it
/// with a canvas call between each two.
fn session(root: &Path, records: u64) {
    let fixtures: Value = serde_json::from_str(include_str!(
        "../../../tools/fixtures/vm-dynamic-debug/wasm-dispatch.json"
    ))
    .unwrap();
    let bytes = hex::decode(fixtures["br_table"].as_str().unwrap()).unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    fs::create_dir(root.join("blobs")).unwrap();
    fs::write(root.join(format!("blobs/{hash}.bin")), &bytes).unwrap();
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1",
        "parent_artifact_id":"0","creator_event_id":"0","execution_context_id":"1","capture_origin":"webassembly_compile",
        "kind":"wasm","mime_type":"application/wasm","url":"fixture://owned/growth.wasm","byte_size":bytes.len(),
        "sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    fs::write(root.join("manifest.jsonl"), format!("{artifact}\n")).unwrap();
    let mut store = BufWriter::new(fs::File::create(root.join("events.jsonl")).unwrap());
    for index in 0..records {
        let mut payload = [0u8; 128];
        payload[..4].copy_from_slice(&[1, 0, 128, 0]);
        payload[8..12].copy_from_slice(&47u32.to_le_bytes());
        payload[12..16].copy_from_slice(&((index % 3) as u32).to_le_bytes());
        payload[16..20].copy_from_slice(&2u32.to_le_bytes());
        let mut event = json!({"protocol_version":3,"session_id":"1","sequence_number":(2 * index + 1).to_string(),
            "process_id":1,"thread_id":1,"monotonic_time_ns":(index + 1).to_string(),"navigation_id":"1","frame_id":"1",
            "artifact_id":"1","parent_event_id":"0","request_id":"0","flags":0,"payload_size":128,
            "payload_encoding":"hex","payload_truncated":false,"category":"vm",
            "type":"wasm_dispatch_observation","payload":hex::encode(payload)});
        writeln!(store, "{event}").unwrap();
        event["sequence_number"] = json!((2 * index + 2).to_string());
        event["category"] = json!("canvas");
        event["type"] = json!("api_call");
        writeln!(store, "{event}").unwrap();
    }
    store.flush().unwrap();
}

/// How many dispatches the analysis of a session accepted, and the most
/// memory its process held, in bytes.
fn analyzed(records: u64) -> (u64, u64) {
    let root = tempfile::tempdir().unwrap();
    session(root.path(), records);
    let child = Command::new(env!("CARGO_BIN_EXE_origin-trace-vm"))
        .arg("--artifacts")
        .arg(root.path())
        .arg("--events")
        .arg(root.path().join("events.jsonl"))
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut status = 0;
    // SAFETY: `usage` is a plain C struct the call fills in, and nothing else
    // waits for this child.
    let peak = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        assert_eq!(
            libc::wait4(child.id() as i32, &mut status, 0, &mut usage),
            child.id() as i32
        );
        usage.ru_maxrss as u64
    };
    assert_eq!(status, 0);
    let workspace: Value = serde_json::from_slice(
        &fs::read(root.path().join("analysis/vm-opcode-workspace-v2.json")).unwrap(),
    )
    .unwrap();
    let accepted = workspace["workspaces"][0]["native_wasm_observation_count"].as_u64();
    let unit = if cfg!(target_os = "macos") { 1 } else { 1024 };
    (accepted.unwrap(), peak * unit)
}

#[test]
fn ten_times_the_records_of_the_same_sites_cost_no_more_memory() {
    // Both keep the most rows a workspace lists.
    let (few, many) = (analyzed(5_000), analyzed(50_000));
    assert_eq!((few.0, many.0), (5_000, 50_000));
    let grown = many.1.saturating_sub(few.1);
    assert!(
        grown < 16 << 20,
        "{} bytes, then {} for ten times the records",
        few.1,
        many.1
    );
}
