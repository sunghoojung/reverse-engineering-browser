//! Long URLs that name no server: which are left short on purpose, which a
//! script asked for, and which are a canvas image the session keeps.
use super::*;
use sha2::{Digest, Sha256};

/// A `request_target` record of request `request`: the URL without its scheme,
/// of which it keeps `length` and the start.
fn target(sequence: u64, request: u64, scheme: u8, retention: u8, url: &[u8]) -> Value {
    let mut payload = vec![0u8; 128];
    payload[..3].copy_from_slice(&[2, 0, 128]);
    payload[4..8].copy_from_slice(&(url.len() as u32).to_le_bytes());
    (payload[8], payload[9]) = (scheme, retention);
    payload[12..].copy_from_slice(&url[..116]);
    record(sequence, "request_target", request, &payload)
}

/// The stack record of a request no running script started: what asked for it.
fn asked_by(sequence: u64, request: u64, starter: u8) -> Value {
    let mut payload = vec![0u8; 128];
    payload[..5].copy_from_slice(&[4, 0, 128, 0, 2]);
    payload[80] = 1;
    payload[96] = starter;
    record(sequence, "request_initiator_stack", request, &payload)
}

fn record(sequence: u64, kind: &str, request: u64, payload: &[u8]) -> Value {
    let mut event = event(sequence, "network", kind, 5, "");
    event["request_id"] = json!(request.to_string());
    event["payload"] = json!(hex::encode(payload));
    event["payload_size"] = json!(payload.len());
    event
}

/// What a canvas gave a script: the artifact and its manifest line.
fn canvas_image(artifacts: &Path, id: u64, url: &[u8]) -> String {
    let content = [b"data:", url].concat();
    let digest = hex::encode(Sha256::digest(&content));
    std::fs::create_dir_all(artifacts.join("blobs")).unwrap();
    std::fs::write(artifacts.join(format!("blobs/{digest}.bin")), &content).unwrap();
    json!({"protocol_version":1,"artifact_id":id.to_string(),"session_id":"9",
        "navigation_id":"0","frame_id":"0","parent_artifact_id":"0","tab_id":4,
        "creator_event_id":"0","execution_context_id":"0","kind":"canvas_data_url",
        "capture_origin":"canvas_to_data_url","sensitive":true,"byte_size":content.len(),
        "sha256":digest,"content_path":format!("blobs/{digest}.bin"),
        "url":"canvas://readback","mime_type":"text/plain"})
    .to_string()
}

#[test]
fn a_long_url_with_no_server_is_told_by_who_asked_and_by_the_canvas_images() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let url = |fill: u8, length: usize| {
        let mut url = b"image/png;base64,".to_vec();
        url.resize(length, fill);
        url
    };
    let read_out = url(b'A', 400);
    // As long as a stored canvas image, and another one.
    let other = url(b'B', 400);
    let manifest = [
        canvas_image(&artifacts, 1, &read_out),
        canvas_image(&artifacts, 2, &url(b'B', 404)),
    ];
    std::fs::write(artifacts.join("manifest.jsonl"), manifest.join("\n") + "\n").unwrap();
    let write = |events: &[Value]| {
        let lines: Vec<String> = events.iter().map(Value::to_string).collect();
        std::fs::write(&store, lines.join("\n") + "\n").unwrap();
        let summary = summarize(&store, &artifacts, &IDLE);
        let find = |list: &Value, code: &str| {
            list.as_array()
                .unwrap()
                .iter()
                .find(|item| item["code"] == code)
                .cloned()
        };
        let past_the_limit = find(&summary["checks"], "request_content_not_retained")
            .unwrap_or_else(|| panic!("{summary:#}"));
        assert_eq!(
            (&past_the_limit["count"], &past_the_limit["reason"]),
            (&json!("1"), &json!("not_retained_url"))
        );
        ["long_data_urls", "script_data_urls"].map(|code| {
            let check = find(&summary["checks"], code)?;
            let lists = ["losses", "unproven", "exclusions"];
            let certainty = lists.into_iter().find(|list| {
                let codes = summary["completeness"][*list].as_array().unwrap();
                codes.contains(&json!(code))
            })?;
            Some((
                format!("{} {certainty}", check["severity"].as_str()?),
                check["count"].as_str()?.parse::<u64>().ok()?,
                check["message"].as_str()?.to_owned(),
            ))
        })
    };

    // Inline images say nothing of who asked, and the parser is no script.
    let mut events = vec![
        target(1, 21, 0, 5, &other),
        target(2, 22, 0, 5, &other),
        target(3, 23, 0, 5, &other),
        asked_by(4, 23, 1),
        // An https URL past the URL limit, and one that was kept.
        target(5, 24, 2, 5, &other),
        target(6, 25, 2, 1, &other),
    ];
    let [Some((kind, count, message)), None] = write(&events) else {
        panic!("only page images");
    };
    assert_eq!((kind.as_str(), count), ("info exclusions", 3));
    assert!(
        message.starts_with("3 long URLs with no server")
            && message.contains("only where a stored document")
            && !message.contains("canvas"),
        "{message}"
    );

    // A script asked for two more, one in an earlier task. One of the images
    // is what a canvas gave a script, whoever asked for it.
    events.extend([
        target(7, 26, 0, 5, &other),
        asked_by(8, 26, 4),
        asked_by(9, 27, 4),
        target(10, 27, 0, 5, &url(b'C', 5000)),
        target(11, 28, 0, 5, &read_out),
        asked_by(12, 28, 4),
        target(13, 29, 0, 5, &read_out),
    ]);
    let [Some((_, left_out, page)), Some((kind, count, script))] = write(&events) else {
        panic!("both");
    };
    assert_eq!(left_out, 5);
    assert!(
        page.contains(" 2 are images a script read off a canvas, which this session keeps whole"),
        "{page}"
    );
    assert_eq!((kind.as_str(), count), ("warning unproven", 2));
    assert!(
        script.contains("only if the text of a stored script"),
        "{script}"
    );
}
