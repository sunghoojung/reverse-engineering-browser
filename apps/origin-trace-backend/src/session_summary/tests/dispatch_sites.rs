//! Armed JavaScript dispatch sites that stayed quiet, per execution context.
use super::*;
use crate::js_dispatch_quiet::tests::{
    SESSION, arm, compiled, dispatched, keep_blob, place, unarmed,
};

const SOURCE: &str = "switch (a) {} switch (b) {}";
const NEVER: &str = "switch (never) {}";

fn state() -> CaptureState<'static> {
    CaptureState {
        instance_id: "1:2",
        capture_mode: "stored",
        broker_connected: false,
        capture_stopped: false,
        artifact_receiver_configured: false,
        artifact_receiver_connected: false,
    }
}

fn write(store: &Path, events: &[Value]) {
    let lines = events.iter().map(|event| format!("{event}\n"));
    std::fs::write(store, lines.collect::<String>()).unwrap();
}

fn quiet_check(summary: &Value) -> Option<&Value> {
    summary["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["code"] == "js_dispatch_sites_quiet")
}

#[test]
fn quiet_contexts_are_named_with_their_sites_in_every_kind_of_realm() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    keep_blob(&artifacts, SOURCE.as_bytes());
    // The same bytes stored as several artifacts are one text.
    let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(SOURCE));
    let manifest = (1..=3).map(|id| {
        format!(
            "{}\n",
            json!({"protocol_version":1,"artifact_id":id.to_string(),"session_id":SESSION,
            "navigation_id":"1","frame_id":id.to_string(),"parent_artifact_id":"0",
            "creator_event_id":"0","kind":"javascript","url":"https://synthetic.invalid/vm.js",
            "mime_type":"text/javascript","byte_size":SOURCE.len(),"sha256":hash,
            "sensitive":false,"content_path":format!("blobs/{hash}.bin")})
        )
    });
    std::fs::write(
        artifacts.join("manifest.jsonl"),
        manifest.collect::<String>(),
    )
    .unwrap();
    arm(
        &store,
        &[
            (SOURCE, SOURCE.as_bytes(), 0),
            (SOURCE, SOURCE.as_bytes(), 14),
            (NEVER, NEVER.as_bytes(), 0),
        ],
    );
    let document = place(10, 5, 1);
    let dedicated = place(20, 6, 2);
    let shared = place(30, 7, 3);
    let service = place(40, 8, 4);
    // Two workers of one script.
    let first = place(50, 9, 2);
    let second = place(51, 10, 2);
    let mut refused = compiled(20, SOURCE, place(70, 11, 1));
    // A syntax error made no script, so nothing of it can run.
    let mut payload = hex::decode(refused["payload"].as_str().unwrap()).unwrap();
    payload[6] = 1;
    payload[8..12].fill(0);
    payload[80..88].fill(0);
    refused["payload"] = json!(hex::encode(payload));
    // Another session's record covers nothing here.
    let mut elsewhere = dispatched(21, SOURCE, 0, service);
    elsewhere["session_id"] = json!("8");
    write(
        &store,
        &[
            compiled(1, SOURCE, document),
            compiled(2, SOURCE, dedicated),
            compiled(3, SOURCE, shared),
            compiled(4, SOURCE, service),
            compiled(5, SOURCE, first),
            compiled(6, SOURCE, second),
            // A second compile in one context is still one context.
            compiled(7, SOURCE, service),
            dispatched(8, SOURCE, 0, document),
            unarmed(9, 0, dedicated),
            unarmed(10, 1, dedicated),
            dispatched(11, SOURCE, 0, shared),
            dispatched(12, SOURCE, 14, shared),
            dispatched(13, SOURCE, 0, first),
            dispatched(14, SOURCE, 14, first),
            refused,
            elsewhere,
        ],
    );
    let summary = summarize(&store, &artifacts, &state());
    let sites = &summary["js_dispatch_sites"];
    assert_eq!(
        (&sites["armed"], &sites["without_compiled_script"]),
        (&json!("3"), &json!("1"))
    );
    assert_eq!(
        (&sites["quiet_contexts"], &sites["contexts_omitted"]),
        (&json!("3"), &json!("0"))
    );
    // Nothing of the third site's text is stored, so nothing says it was near.
    assert_eq!(sites["stored_without_compile"], json!([]));
    let listed = sites["contexts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|context| {
            (
                context["execution_context_id"].as_str().unwrap(),
                context["realm"].as_str().unwrap(),
                context["thread_id"].as_u64().unwrap(),
                context["site_slots"].to_string(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        listed,
        [
            ("10", "document", 5, "[1]".to_owned()),
            ("40", "worker_or_worklet", 8, "[0,1]".to_owned()),
            ("51", "worker_or_worklet", 10, "[0,1]".to_owned()),
        ]
    );
    let check = quiet_check(&summary).unwrap();
    assert_eq!(
        (&check["severity"], &check["count"]),
        (&json!("info"), &json!("3"))
    );
}

#[test]
fn a_session_that_armed_nothing_or_heard_every_site_has_no_check() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let worker = place(20, 6, 2);
    write(&store, &[compiled(1, SOURCE, worker)]);
    let summary = summarize(&store, &artifacts, &state());
    assert!(summary.get("js_dispatch_sites").is_none() && quiet_check(&summary).is_none());

    arm(&store, &[(SOURCE, SOURCE.as_bytes(), 0)]);
    let summary = summarize(&store, &artifacts, &state());
    assert_eq!(quiet_check(&summary).unwrap()["count"], "1");
    // A record that arrives later is folded onto the same index.
    write(
        &store,
        &[
            compiled(1, SOURCE, worker),
            dispatched(2, SOURCE, 0, worker),
        ],
    );
    let summary = summarize(&store, &artifacts, &state());
    assert_eq!(summary["js_dispatch_sites"]["quiet_contexts"], "0");
    assert!(quiet_check(&summary).is_none());

    std::fs::write(
        store.with_file_name("native-js-dispatch-sites.json"),
        "not a site file",
    )
    .unwrap();
    let summary = summarize(&store, &artifacts, &state());
    assert!(
        summary["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|check| check["code"] == "js_dispatch_sites_unreadable")
    );
}

/// Stores `text` as the response body of a worker's script.
fn store_worker_response(artifacts: &Path, text: &str) {
    keep_blob(artifacts, text.as_bytes());
    let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(text));
    let body = json!({"protocol_version":1,"artifact_id":"1","session_id":SESSION,
        "navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0",
        "kind":"response_body","url":"https://synthetic.invalid/sw.js",
        "mime_type":"text/javascript","byte_size":text.len(),"sha256":hash,
        "sensitive":true,"content_path":format!("blobs/{hash}.bin")});
    std::fs::write(artifacts.join("manifest.jsonl"), format!("{body}\n")).unwrap();
}

#[test]
fn a_stored_text_with_no_recorded_compile_is_said() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    // The worker compiled before capture was configured in its process: its
    // script's response is stored, and the other text is not.
    let marked = format!("\u{feff}{SOURCE}");
    store_worker_response(&artifacts, &marked);
    arm(
        &store,
        &[
            (NEVER, NEVER.as_bytes(), 0),
            (SOURCE, marked.as_bytes(), 14),
        ],
    );
    let worker = place(40, 8, 4);
    write(&store, &[compiled(1, "another text", worker)]);
    let code = |summary: &Value| {
        summary["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|check| check["code"] == "js_dispatch_sites_compile_not_recorded")
            .map(|check| check["count"].clone())
    };
    let summary = summarize(&store, &artifacts, &state());
    let sites = &summary["js_dispatch_sites"];
    assert_eq!(sites["without_compiled_script"], "2");
    assert_eq!(sites["stored_without_compile"], json!([1]));
    assert_eq!(sites["quiet_contexts"], "0");
    assert_eq!(code(&summary), Some(json!("1")));

    write(
        &store,
        &[
            compiled(1, "another text", worker),
            compiled(2, SOURCE, worker),
        ],
    );
    let summary = summarize(&store, &artifacts, &state());
    assert_eq!(code(&summary), None);
    assert_eq!(summary["js_dispatch_sites"]["quiet_contexts"], "1");
}

#[test]
fn a_gap_from_a_late_configuration_names_a_site_with_no_recorded_compile() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    store_worker_response(&artifacts, SOURCE);
    arm(
        &store,
        &[
            (SOURCE, SOURCE.as_bytes(), 0),
            (SOURCE, SOURCE.as_bytes(), 14),
        ],
    );
    let worker = place(40, 8, 4);
    let stored = |events: &[Value]| {
        write(&store, events);
        summarize(&store, &artifacts, &state())["js_dispatch_sites"]["stored_without_compile"]
            .clone()
    };
    // The worker compiled the text before the configuration reached it, so its
    // compile has no record. The gap of the first site says so; the second
    // site's function had not been compiled yet, and nothing speaks for it.
    let elsewhere = compiled(1, "another text", worker);
    let gap = unarmed(2, 0, worker);
    let events = [elsewhere, gap];
    assert_eq!(stored(&events[..1]), json!([0, 1]));
    assert_eq!(stored(&events), json!([1]));
}
