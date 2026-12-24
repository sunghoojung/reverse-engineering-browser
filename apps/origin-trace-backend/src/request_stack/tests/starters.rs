//! Version 4 records: what asked for a request that no script started, and the
//! script that asked for one the browser started in a later task.
use super::*;
use crate::request_stack::{decode::decode_artifact, resolution::resolve};

/// A version 4 record of a document's main thread in `state`.
fn version_4(state: u8, starter: u8) -> Vec<u8> {
    let mut bytes = vec![4, 0, 128, 0, state];
    bytes.resize(128, 0);
    bytes[80] = 1;
    bytes[96] = starter;
    bytes
}

/// A version 4 record with no walk of its own and one task segment.
fn asked_earlier(digest: [u8; 32], innermost: &[u8]) -> Vec<u8> {
    let mut bytes = version_4(1, 0);
    bytes[5] = 0x20;
    bytes[6] = 1;
    bytes[22] = 1;
    bytes[32..64].copy_from_slice(&digest);
    bytes[64..80].copy_from_slice(innermost);
    bytes
}

fn stack_event(sequence: &str) -> Value {
    json!({"type": "request_initiator_stack", "session_id": "9", "process_id": 4,
        "request_id": "3", "frame_id": "5", "sequence_number": sequence, "parent_event_id": "11"})
}

fn no_blobs(_: &Value, _: usize) -> Result<Vec<u8>> {
    unreachable!("nothing was walked")
}

#[test]
fn a_request_no_script_started_names_what_asked_for_it() {
    let names = [
        "not_known",
        "parser",
        "style",
        "module_import",
        "script_not_held",
    ];
    for (starter, name) in names.into_iter().enumerate() {
        let record = decode_record(&version_4(2, starter as u8)).expect("version 4 no_script");
        let doc = resolve(&stack_event("12"), &record, &HashMap::new(), &[], &no_blobs);
        assert_eq!(
            (&doc["state"], &doc["starter"], &doc["asked_earlier"]),
            (&json!("no_script"), &json!(name), &json!(false))
        );
    }
    assert!(decode_record(&version_4(2, 5)).is_none(), "no such starter");
    // Only a request that no script started has one, and only from version 4 on.
    assert!(decode_record(&version_4(3, 1)).is_none());
    let mut version_3 = version_4(2, 1);
    version_3[0] = 3;
    assert!(decode_record(&version_3).is_none());
    version_3[96] = 0;
    let record = decode_record(&version_3).unwrap();
    let doc = resolve(&stack_event("12"), &record, &HashMap::new(), &[], &no_blobs);
    assert_eq!(
        doc["starter"],
        Value::Null,
        "an earlier browser did not say"
    );
    let missing = doc["async_callers_not_shown"].as_array().unwrap();
    assert!(
        missing
            .iter()
            .any(|line| line.as_str().unwrap().contains("an EventSource")),
        "{missing:?}"
    );
}

#[test]
fn a_load_started_in_a_later_task_names_the_script_that_asked() {
    let source = "function load() {\n  new Image().src = '/late';\n}\n";
    let at = |text: &str| source.find(text).unwrap() as u32;
    let load = frame(1, 0, 7, at("src"), at("() {"));
    let asked = scoped_artifact(4, 1, 0, std::slice::from_ref(&load), &[], 0);
    let asked_digest: [u8; 32] = Sha256::digest(&asked).into();
    let segments = [segment(8, 1, 1, &asked_digest)];
    let stack = scoped_artifact(4, 1, 0, &[], &segments, 0);
    let bytes = asked_earlier(Sha256::digest(&stack).into(), &load);
    let record = decode_record(&bytes).expect("asked earlier");
    // What would make it a walk, or leave it without the script that asked.
    let bad = [
        (0, 3u8),
        (4, 2),
        (4, 5),
        (5, 0x22),
        (5, 0x24),
        (6, 0),
        (8, 1),
        (12, 1),
        (20, 1),
        (22, 2),
        (24, 1),
        (96, 1),
    ];
    for (at, value) in bad {
        let mut bad = bytes.clone();
        bad[at] = value;
        assert!(decode_record(&bad).is_none(), "byte {at} = {value}");
    }
    let (_, _, identity) =
        decode_identity(&identity_bytes(1, 0x02, 7, (0, 0), 99, source.as_bytes())).unwrap();
    let identities = HashMap::from([((4, 0, 7), identity)]);
    let artifacts = vec![
        artifact("1", "stack", &stack),
        artifact("2", "stack", &asked),
        artifact("3", "javascript", source.as_bytes()),
    ];
    let contents = HashMap::from([
        ("1", stack.clone()),
        ("2", asked.clone()),
        ("3", source.as_bytes().to_vec()),
    ]);
    let read = |a: &Value, _: usize| Ok(contents[a["artifact_id"].as_str().unwrap()].clone());
    let doc = resolve(&stack_event("12"), &record, &identities, &artifacts, &read);
    assert_eq!(
        (&doc["asked_earlier"], &doc["starter"], &doc["frames"]),
        (&json!(true), &Value::Null, &json!([]))
    );
    assert_eq!(doc["frames_retained"], true);
    let first = &doc["task_segments"][0];
    assert_eq!(first["kind"], "event");
    assert_eq!(first["frames"][0]["resolution"]["function_name"], "load");
    assert_eq!(first["frames"][0]["resolution"]["line"], 2);
    // An artifact of no frames belongs only to a record that says so.
    let empty = scoped_artifact(4, 1, 0, &[], &[], 0);
    assert!(decode_artifact(&empty, &record, 4).is_none());
    let mut walked = scoped_artifact(4, 1, 0, std::slice::from_ref(&load), &segments, 0);
    assert!(decode_artifact(&walked, &record, 4).is_none());
    walked.truncate(48);
    assert!(decode_artifact(&walked, &record, 4).is_none());
}
