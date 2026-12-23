//! Browser-internal exclusions.
use super::*;

fn exclusion(sequence: u64, producer: u32, class: u8, count: u64) -> Value {
    let mut payload = vec![1, 0, 16, 0, class, 0, 0, 0];
    payload.extend(count.to_le_bytes());
    let mut event = event(sequence, "network", "capture_exclusion", 0, "");
    event["payload"] = json!(hex::encode(&payload));
    event["payload_size"] = json!(16);
    event["initiator_process_id"] = json!(producer);
    event["frame_id"] = json!("0");
    event["tab_id"] = json!(0);
    event
}

#[test]
fn browser_internal_exclusions_are_named_counts_not_gaps() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let mut lines = [
        exclusion(1, 40, 16, 3),
        exclusion(2, 40, 16, 5),
        exclusion(3, 41, 16, 2),
        exclusion(4, 41, 19, 1),
        exclusion(5, 0, 64, 1),
        exclusion(6, 0, 64, 2),
        exclusion(8, 41, 65, 2),
        exclusion(9, 0, 66, 1),
        exclusion(11, 0, 67, 3),
        exclusion(12, 41, 70, 4),
        exclusion(13, 41, 70, 9),
        exclusion(14, 41, 71, 2),
        exclusion(15, 41, 68, 2),
        exclusion(16, 0, 68, 1),
        exclusion(17, 0, 69, 4),
        exclusion(18, 0, 72, 6),
    ]
    .map(|event| event.to_string())
    .to_vec();
    let mut orphan = event(10, "network", "request_started", 0, "GET example.test");
    orphan["tab_id"] = json!(0);
    orphan["request_id"] = json!("77");
    orphan["browser_context_id_high"] = json!("3");
    orphan["browser_context_id_low"] = json!("4");
    lines.push(orphan.to_string());
    // A shared storage worklet's fetch: unresolved by design, a warning.
    let mut worklet = event(1, "network", "request_initiated", 0, "GET example.test");
    worklet["process_id"] = json!(31);
    worklet["request_id"] = json!("5");
    worklet["frame_id"] = json!("9");
    worklet["loader_kind"] = json!(20);
    worklet["tab_id"] = json!(0);
    lines.push(worklet.to_string());
    let mut dirty = exclusion(7, 42, 16, 9);
    let mut bytes = hex::decode(dirty["payload"].as_str().unwrap()).unwrap();
    bytes[5] = 1;
    dirty["payload"] = json!(hex::encode(bytes));
    lines.push(dirty.to_string());
    std::fs::write(&store, lines.join("\n") + "\n").unwrap();
    let state = CaptureState {
        instance_id: "1:2",
        capture_mode: "live",
        broker_connected: true,
        capture_stopped: false,
        artifact_receiver_configured: false,
        artifact_receiver_connected: false,
    };
    let summary = summarize(&store, &artifacts, &state);
    assert_eq!(
        summary["exclusions"],
        json!([
            {"class": "chrome", "unit": "requests", "count": "7"},
            {"class": "devtools", "unit": "requests", "count": "1"},
            {"class": "webui_renderer", "unit": "renderer_processes", "count": "2"},
            {"class": "extension_worker", "unit": "requests", "count": "2"},
            {"class": "devtools_load", "unit": "requests", "count": "1"},
            {"class": "webui_request", "unit": "requests", "count": "3"},
            {"class": "service_worker_no_page", "unit": "requests", "count": "3"},
            {"class": "browser_prefetch", "unit": "requests", "count": "4"},
            {"class": "memory_cache_reuse", "unit": "reuses", "count": "9"},
            {"class": "non_ordinary_page_reuse", "unit": "reuses", "count": "2"},
            {"class": "cors_preflight", "unit": "requests", "count": "6"},
        ])
    );
    let reuses = summary["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["code"] == "memory_cache_reuse_not_recorded")
        .unwrap();
    assert_eq!(reuses["severity"], "info");
    // Reuses in pages no tab owns are not the budget's overflow.
    assert_eq!(reuses["count"], "9");
    let checks = summary["checks"].as_array().unwrap();
    let preflights = checks
        .iter()
        .find(|check| check["code"] == "cors_preflight_not_recorded")
        .unwrap();
    assert_eq!(
        (
            preflights["severity"].as_str(),
            preflights["count"].as_str()
        ),
        (Some("info"), Some("6"))
    );
    assert_eq!(checks[0]["code"], "network_tab_unresolved");
    assert_eq!(checks[0]["severity"], "error");
    assert_eq!(
        summary["request_tabs"]["unresolved_requests"],
        json!([
            {"process_id": 31, "request_id": "5", "reason": "no_document"},
            {"process_id": 7, "request_id": "77", "reason": "no_loader_kind"}
        ])
    );
    assert!(
        checks[0]["message"]
            .as_str()
            .unwrap()
            .starts_with("1 request has no tab (no_loader_kind 1).")
    );
    assert_eq!(checks[0]["count"], "1");
    let no_document = checks
        .iter()
        .find(|check| check["code"] == "network_tab_no_document")
        .unwrap();
    assert_eq!(
        (
            no_document["severity"].as_str(),
            no_document["count"].as_str()
        ),
        (Some("warning"), Some("1"))
    );
    assert_eq!(
        summary["request_tabs"]["unresolved_reasons"],
        json!({"no_document": "1", "no_loader_kind": "1"})
    );
    let no_tab = checks
        .iter()
        .find(|check| check["code"] == "no_tab_traffic_excluded")
        .unwrap();
    assert_eq!(no_tab["count"], "10");
    assert!(no_tab["message"].as_str().unwrap().contains(
        "(extension workers 2, DevTools loads 1, service workers no page used 3, browser prefetches with no page 4)"
    ));
    assert!(
        no_tab["message"]
            .as_str()
            .unwrap()
            .contains("Extension traffic in Advanced options")
    );
    assert_eq!(summary["events"]["sequence_gaps"], "0");
    let checks = summary["checks"].as_array().unwrap();
    assert!(checks.iter().all(|check| check["code"] != "named_gap"));
    let excluded = checks
        .iter()
        .find(|check| check["code"] == "browser_internal_excluded")
        .unwrap();
    assert_eq!(excluded["severity"], "info");
    assert_eq!(excluded["count"], "11");
    let message = excluded["message"].as_str().unwrap();
    assert!(message.contains(
        "11 browser-internal requests were not recorded (chrome 7, devtools 1, webui_request 3)"
    ));
    assert!(message.contains("2 WebUI renderer processes were not admitted"));
    assert!(message.contains("Browser-internal traffic in Advanced options"));
    assert!(
        !message.contains("REB_"),
        "the notice names the app control"
    );
}

#[test]
fn buffers_left_out_on_purpose_are_not_reported_as_losses() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    let reasons = [
        "allocating_script_url_unavailable",
        "runtime_buffer_checkpoint_limit",
        "runtime_buffer_no_vm_signal",
        "runtime_typed_array_session_limit",
    ];
    let lines = (1u64..)
        .zip(reasons)
        .map(|(sequence, reason)| {
            event(sequence, "vm", "artifact_capture_failed", 5, reason).to_string()
        })
        .collect::<Vec<_>>();
    std::fs::write(&store, lines.join("\n") + "\n").unwrap();
    let state = CaptureState {
        instance_id: "1:2",
        capture_mode: "live",
        broker_connected: true,
        capture_stopped: false,
        artifact_receiver_configured: true,
        artifact_receiver_connected: true,
    };
    let summary = summarize(&store, &artifacts, &state);
    for (reason, severity, text) in [
        (reasons[0], "info", "New Tab page"),
        (reasons[1], "warning", "256 MiB of buffers"),
        (reasons[2], "info", "no sign of a virtual machine"),
        (reasons[3], "warning", "its 64 buffer snapshots"),
    ] {
        let check = summary["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|check| check["reason"] == reason)
            .unwrap_or_else(|| panic!("{reason}: {}", summary["checks"]));
        assert_eq!(check["code"], "artifact_capture_failed");
        assert_eq!(check["severity"], severity, "{check}");
        let message = check["message"].as_str().unwrap();
        assert!(message.contains(text), "{message}");
        let one = if severity == "info" {
            "1 record of buffers left out on purpose ("
        } else {
            "1 artifact capture failed ("
        };
        assert!(message.starts_with(one), "{message}");
        assert_eq!(
            message.contains("not a loss"),
            severity == "info",
            "{message}"
        );
        assert_eq!(
            message.contains("not stored"),
            severity == "warning",
            "{message}"
        );
    }
}
