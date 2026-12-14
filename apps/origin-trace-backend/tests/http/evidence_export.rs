//! Guarded evidence export: canonical round trips, stores of any size and
//! selection guards.
use crate::support::evidence_packages::{
    EVIDENCE_PACKAGE_ROUTE, EXPORT_PACKAGE_ROUTE, PACKAGE_WAIT, assert_untrusted_package_result,
    compare_package_http, comparison_body, prepare_export_fixture, validate_package_http,
};
use crate::support::{Server, assert_contract_response, jsonl, snapshot};
use serde_json::{Value, json};
use sha2::Digest;
use std::process::Command;

#[cfg(unix)]
#[tokio::test]
async fn guarded_export_round_trips_canonical_private_cli_bytes_without_secrets_or_effects() {
    use std::os::unix::fs::PermissionsExt;
    let server = Server::start_with_helper_canaries(true).await;
    let mut selection = prepare_export_fixture(&server);
    let before = snapshot(server.root.path());
    let response = server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await;
    let bytes = assert_contract_response(response, "post", EXPORT_PACKAGE_ROUTE, 200).await;
    let package: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        package,
        serde_json::from_slice::<Value>(include_bytes!(
            "../../assets/evidence-packages/exported-v1.json"
        ))
        .unwrap()
    );
    assert_eq!(
        package["package_id"],
        "reb-package-v1:sha256:8d38c640d538fb57565723579edbc25588ae7707552b25db94386af4357b5461"
    );
    assert_eq!(package["records"]["events"].as_array().unwrap().len(), 3);
    assert_eq!(package["records"]["artifacts"].as_array().unwrap().len(), 2);
    assert_eq!(
        package["records"]["events"][0]["operation"],
        "AudioBuffer.getChannelData"
    );
    assert!(package["records"]["events"][2]["thread_id"].is_null());
    assert!(package["records"]["artifacts"][1]["execution_context_id"].is_null());
    assert_eq!(package["coverage"]["events"]["capture_state"], "partial");
    assert_eq!(package["coverage"]["artifacts"]["capture_state"], "unknown");
    assert_eq!(
        package["provenance"]["consistency"],
        "cooperative_stopped_store_v1"
    );
    assert!(package["provenance"]["producer_build"].is_null());
    assert!(
        package["gaps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == "sequence_discontinuity"
                && v["first_missing_sequence"] == "3"
                && v["last_missing_sequence"] == "3")
    );
    assert!(
        package["gaps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == "queue_drop_marker"
                && v["reported_dropped_count"] == "5"
                && v["occurrences"] == 2)
    );
    for resolution in [
        "outside_selection",
        "missing_in_retained_source",
        "insufficient_identity",
        "included",
    ] {
        assert!(
            package["relationships"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["resolution"] == resolution),
            "{resolution}"
        );
    }
    assert!(!String::from_utf8_lossy(&bytes).contains("CANARY"));
    let validation = server
        .action(EVIDENCE_PACKAGE_ROUTE, package.clone())
        .await
        .json::<Value>()
        .await
        .unwrap();
    assert_untrusted_package_result(&validation, "valid");
    assert_eq!(snapshot(server.root.path()), before);
    // Row/selection order and omitted raw secret values are not semantic identity.
    let mut rows: Vec<Value> = std::str::from_utf8(include_bytes!(
        "../../assets/evidence-packages/source-v1/events.jsonl"
    ))
    .unwrap()
    .lines()
    .map(|line| serde_json::from_str(line).unwrap())
    .collect();
    rows.reverse();
    rows[0]["unknown_extension"]["Authorization"] = json!("DIFFERENT_CANARY");
    server.file("events.jsonl", &jsonl(&rows));
    selection["selection"]["events"]
        .as_array_mut()
        .unwrap()
        .reverse();
    selection["selection"]["artifacts"]
        .as_array_mut()
        .unwrap()
        .reverse();
    let reordered = server
        .action(EXPORT_PACKAGE_ROUTE, selection.clone())
        .await
        .bytes()
        .await
        .unwrap();
    assert_eq!(reordered.as_ref(), bytes.as_slice());
    server.file("selection.json", &serde_json::to_vec(&selection).unwrap());
    let output_path = server.root.path().join("selected.reb-evidence.json");
    let call = || {
        Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args([
                "call",
                "export_evidence_package",
                "--base-url",
                &server.url,
                "--body-file",
            ])
            .arg(server.root.path().join("selection.json"))
            .arg("--output")
            .arg(&output_path)
            .output()
            .unwrap()
    };
    let output = call();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty());
    assert_eq!(std::fs::read(&output_path).unwrap(), bytes);
    assert_eq!(
        std::fs::metadata(&output_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    // An existing output is refused before the export is asked for, so the
    // answer does not depend on how the server fares.
    let second = call();
    let refusal = String::from_utf8_lossy(&second.stderr);
    assert_eq!(second.status.code(), Some(2), "{refusal}");
    assert!(
        refusal.contains("already exists. No request was sent"),
        "{refusal}"
    );
    assert_eq!(std::fs::read(&output_path).unwrap(), bytes);
    let result = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "validate_evidence_package",
            "--base-url",
            &server.url,
            "--body-file",
        ])
        .arg(&output_path)
        .output()
        .unwrap();
    assert!(result.status.success());
    assert_untrusted_package_result(&serde_json::from_slice(&result.stdout).unwrap(), "valid");
    assert!(
        !server
            .root
            .path()
            .join("unexpected-helper.sh.invoked")
            .exists()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn guarded_export_reads_stores_of_any_size_and_packages_past_the_old_counts() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    // An export scanned at most 64 MiB and 100,000 rows of events and 16 MiB
    // and 10,000 rows of manifest, and a package held at most 1,024 events and
    // 64 artifacts in 4 MiB. A comparison held two such packages and paged at
    // most 2,181 rows. This store is past every one of those bounds; it is
    // generated here and removed with the server's directory.
    let server = Server::start().await;
    // The hole is no selected event's: every 12th event is selected.
    let (rows, hole, artifacts) = (120_000u64, 100_501u64, 12_000u64);
    let payload = hex::encode("Date.now");
    let mut events = std::io::BufWriter::new(
        std::fs::File::create(server.root.path().join("events.jsonl")).unwrap(),
    );
    for n in (1..=rows).filter(|n| *n != hole) {
        writeln!(events, r#"{{"protocol_version":3,"session_id":"7","process_id":42,"sequence_number":"{n}","monotonic_time_ns":"{}","navigation_id":"100","frame_id":"200","thread_id":5,"tab_id":1,"artifact_id":"0","parent_event_id":"0","request_id":"0","browser_context_id_high":"11","browser_context_id_low":"12","initiator_request_id":0,"initiator_process_id":0,"category":"runtime","type":"api_call","status_code":0,"error_code":0,"resource_type":0,"flags":0,"encoded_data_length":"0","decoded_body_length":"0","payload_size":8,"payload_truncated":false,"payload_encoding":"hex","payload":"{payload}","unknown_extension":{{"padding":"{}"}}}}"#, n * 100, "p".repeat(120)).unwrap();
    }
    events.into_inner().unwrap().sync_all().unwrap();
    let store = std::fs::metadata(server.root.path().join("events.jsonl"))
        .unwrap()
        .len();
    assert!(store > 64 << 20, "{store}");
    let blob = include_bytes!("../../assets/evidence-packages/source-v1/javascript.bin");
    let hash = hex::encode(sha2::Sha256::digest(blob));
    server.file(&format!("artifacts/blobs/{hash}.bin"), blob);
    std::fs::set_permissions(
        server
            .root
            .path()
            .join(format!("artifacts/blobs/{hash}.bin")),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let mut manifest = Vec::new();
    for n in 1..=artifacts {
        writeln!(manifest, r#"{{"protocol_version":1,"session_id":"7","artifact_id":"{n}","navigation_id":"100","frame_id":"200","parent_artifact_id":"0","creator_event_id":"0","kind":"javascript","url":"https://example.test/{n}.js","mime_type":"text/javascript","byte_size":{},"sha256":"{hash}","sensitive":false,"content_path":"blobs/{hash}.bin","execution_context_id":"7","capture_origin":"dynamic_javascript"}}"#, blob.len()).unwrap();
    }
    server.file("artifacts/manifest.jsonl", &manifest);
    for name in ["events.jsonl.reb-lock-v1", "artifacts/evidence.reb-lock-v1"] {
        server.file(name, b"REB_EVIDENCE_GUARD_V1\n");
        std::fs::set_permissions(
            server.root.path().join(name),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }
    // Every 12th event, the last of them past the first 64 MiB, and every
    // 120th artifact, the last of them past the first 10,000 rows.
    let selected_events: Vec<u64> = (1..=rows).filter(|n| n % 12 == 0).collect();
    let selected_artifacts: Vec<u64> = (1..=artifacts).filter(|n| n % 120 == 0).collect();
    let selection = json!({"protocol_version": 1, "selection": {
        "events": selected_events.iter().map(|n| json!({"session_id": "7", "process_id": 42, "sequence_number": n.to_string()})).collect::<Vec<_>>(),
        "artifacts": selected_artifacts.iter().map(|n| json!({"session_id": "7", "artifact_id": n.to_string()})).collect::<Vec<_>>()}});
    assert!(serde_json::to_vec(&selection).unwrap().len() > 256 << 10);
    let response = server
        .client
        .post(format!("{}{EXPORT_PACKAGE_ROUTE}", server.url))
        .json(&selection)
        .timeout(PACKAGE_WAIT)
        .send()
        .await
        .unwrap();
    let bytes = assert_contract_response(response, "post", EXPORT_PACKAGE_ROUTE, 200).await;
    assert!(bytes.len() > 4 << 20, "{}", bytes.len());
    let package: Value = serde_json::from_slice(&bytes).unwrap();
    let records = |section: &str| package["records"][section].as_array().unwrap().len();
    assert_eq!(records("events"), selected_events.len());
    assert_eq!(records("artifacts"), selected_artifacts.len());
    assert_eq!(
        package["coverage"]["events"]["selected_count"],
        selected_events.len()
    );
    assert_eq!(package["coverage"]["events"]["source_scan"], "complete");
    assert_eq!(
        package["records"]["events"][selected_events.len() - 1]["key"]["sequence_number"],
        rows.to_string()
    );
    // The one absent row inside the selected window is named, and no other.
    assert_eq!(
        package["gaps"],
        json!([{"kind": "sequence_discontinuity", "session_id": "7", "process_id": 42,
            "first_missing_sequence": hole.to_string(), "last_missing_sequence": hole.to_string()}])
    );
    assert_eq!(package["coverage"]["events"]["capture_state"], "partial");
    assert_untrusted_package_result(&validate_package_http(&server, &bytes, 200).await, "valid");
    // The CLI writes and validates the same bytes.
    server.file("selection.json", &serde_json::to_vec(&selection).unwrap());
    let output_path = server.root.path().join("large.reb-evidence.json");
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "export_evidence_package",
            "--base-url",
            &server.url,
            "--timeout",
            "600",
        ])
        .arg("--body-file")
        .arg(server.root.path().join("selection.json"))
        .arg("--output")
        .arg(&output_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(std::fs::read(&output_path).unwrap(), bytes);
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "validate_evidence_package",
            "--base-url",
            &server.url,
            "--timeout",
            "600",
        ])
        .arg("--body-file")
        .arg(&output_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_untrusted_package_result(&serde_json::from_slice(&output.stdout).unwrap(), "valid");
    // Two such packages compare, and their last row pages past 2,181.
    let mut changed = package.clone();
    changed["records"]["events"][9000]["monotonic_time_ns"] = json!("1");
    changed["package_id"] =
        json!(origin_trace_backend::evidence_package::package_id(&changed).unwrap());
    let mut body = comparison_body(&package, &changed);
    body["offset"] = json!(9000);
    body["limit"] = json!(100);
    let body = serde_json::to_vec(&body).unwrap();
    assert!(body.len() > (8 << 20) + 4096, "{}", body.len());
    let result = compare_package_http(&server, &body, 200).await;
    let total = selected_events.len() + selected_artifacts.len() + 5;
    assert_eq!(result["page"]["total"], total);
    assert_eq!(result["counts"]["changed_declared_metadata"], 1);
    assert_eq!(result["rows"].as_array().unwrap().len(), 100);
    assert_eq!(result["page"]["next_offset"], 9100);
    server.file("comparison.json", &body);
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args([
            "call",
            "compare_evidence_packages",
            "--base-url",
            &server.url,
            "--timeout",
            "600",
        ])
        .arg("--body-file")
        .arg(server.root.path().join("comparison.json"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cli: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(cli["rows"], result["rows"]);
}

#[cfg(unix)]
#[tokio::test]
async fn guarded_export_selection_guards_privacy_conflicts_and_missing_sources_fail_closed() {
    use std::{
        fs,
        os::{
            fd::AsRawFd,
            unix::fs::{PermissionsExt, symlink},
        },
    };
    let server = Server::start().await;
    let selection = prepare_export_fixture(&server);
    let assert_error = |response: reqwest::Response, status: u16, code: &'static str| async move {
        let bytes = assert_contract_response(response, "post", EXPORT_PACKAGE_ROUTE, status).await;
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["code"], code);
        assert_eq!(value["details"], json!({}));
        assert!(!String::from_utf8_lossy(&bytes).contains("CANARY"));
    };
    let mut missing = selection.clone();
    missing["selection"]["events"][0]["sequence_number"] = json!("5");
    assert_error(
        server.action(EXPORT_PACKAGE_ROUTE, missing).await,
        404,
        "target_unavailable",
    )
    .await;
    let mut duplicate = selection.clone();
    let item = duplicate["selection"]["events"][0].clone();
    duplicate["selection"]["events"]
        .as_array_mut()
        .unwrap()
        .push(item);
    assert_error(
        server.action(EXPORT_PACKAGE_ROUTE, duplicate).await,
        400,
        "invalid_request",
    )
    .await;
    for guard in ["events.jsonl.reb-lock-v1", "artifacts/evidence.reb-lock-v1"] {
        let file = fs::File::open(server.root.path().join(guard)).unwrap();
        assert_eq!(
            unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        assert_error(
            server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
            409,
            "state_conflict",
        )
        .await;
        drop(file);
    }
    let original = fs::read(server.root.path().join("events.jsonl")).unwrap();
    let mut rows: Vec<Value> = std::str::from_utf8(&original)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    rows.push(rows[0].clone());
    server.file("events.jsonl", &jsonl(&rows));
    assert_error(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        409,
        "state_conflict",
    )
    .await;
    rows.last_mut().unwrap()["unknown_extension"]["Authorization"] =
        json!("CANARY_DIFFERENT_SECRET");
    server.file("events.jsonl", &jsonl(&rows));
    assert_error(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        409,
        "state_conflict",
    )
    .await;
    server.file("events.jsonl", &original);
    for path in [
        "events.jsonl",
        "events.jsonl.reb-lock-v1",
        "artifacts/manifest.jsonl",
        "artifacts/evidence.reb-lock-v1",
    ] {
        let full = server.root.path().join(path);
        let saved = fs::read(&full).unwrap();
        let permissions = fs::metadata(&full).unwrap().permissions();
        fs::remove_file(&full).unwrap();
        assert_error(
            server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
            503,
            "dependency_unavailable",
        )
        .await;
        symlink("/dev/null", &full).unwrap();
        assert_error(
            server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
            503,
            "dependency_unavailable",
        )
        .await;
        fs::remove_file(&full).unwrap();
        fs::write(&full, saved).unwrap();
        fs::set_permissions(&full, permissions).unwrap();
    }
    fs::set_permissions(
        server.root.path().join("artifacts"),
        fs::Permissions::from_mode(0o777),
    )
    .unwrap();
    assert_error(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        503,
        "dependency_unavailable",
    )
    .await;
    fs::set_permissions(
        server.root.path().join("artifacts"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    // Event-only selection must not inspect the deliberately malformed artifact store.
    server.file("artifacts/manifest.jsonl", b"CANARY_MALFORMED_SOURCE");
    let mut event_only = selection.clone();
    event_only["selection"]["artifacts"] = json!([]);
    let event_package: Value = server
        .action(EXPORT_PACKAGE_ROUTE, event_only)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        event_package["coverage"]["artifacts"]["source_scan"],
        "not_read"
    );
    assert!(
        event_package["relationships"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["resolution"] == "not_inspected")
    );
    let empty = json!({"protocol_version":1,"selection":{"events":[],"artifacts":[]}});
    let empty_package: Value = server
        .action(EXPORT_PACKAGE_ROUTE, empty)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        empty_package["provenance"]["consistency"],
        "empty_selection"
    );
    for section in ["events", "artifacts"] {
        assert_eq!(
            empty_package["coverage"][section]["source_scan"],
            "not_read"
        );
        assert_eq!(
            empty_package["coverage"][section]["capture_state"],
            "unknown"
        );
    }
}
