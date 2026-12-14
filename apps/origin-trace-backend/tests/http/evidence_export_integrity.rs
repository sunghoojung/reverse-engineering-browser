//! Guarded export integrity: full blobs, safe paths, shared hashes, raw
//! duplicates, bad source rows, cycles and invalid CLI outputs.
use crate::support::evidence_packages::{EXPORT_PACKAGE_ROUTE, prepare_export_fixture};
use crate::support::{Server, assert_contract_response, jsonl};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::process::Command;

#[cfg(unix)]
#[tokio::test]
async fn guarded_export_verifies_full_blobs_safe_paths_shared_hashes_and_zero_bytes() {
    use std::{fs, os::unix::fs::symlink};
    let server = Server::start().await;
    let mut selection = prepare_export_fixture(&server);
    selection["selection"]["events"] = json!([]);
    let manifest_path = server.root.path().join("artifacts/manifest.jsonl");
    let initial = fs::read(&manifest_path).unwrap();
    let mut manifest: Vec<Value> = std::str::from_utf8(&initial)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let blob_path = server
        .root
        .path()
        .join("artifacts")
        .join(manifest[0]["content_path"].as_str().unwrap());
    let original = fs::read(&blob_path).unwrap();
    let error = |response: reqwest::Response, status: u16| async move {
        let bytes = assert_contract_response(response, "post", EXPORT_PACKAGE_ROUTE, status).await;
        assert!(!String::from_utf8_lossy(&bytes).contains("CANARY"));
    };
    for index in [original.len() / 2, original.len() - 1] {
        let mut bytes = original.clone();
        bytes[index] ^= 1;
        fs::write(&blob_path, bytes).unwrap();
        error(
            server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
            422,
        )
        .await;
    }
    fs::write(&blob_path, &original).unwrap();
    manifest[0]["byte_size"] = json!(original.len() + 1);
    server.file("artifacts/manifest.jsonl", &jsonl(&manifest));
    error(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        422,
    )
    .await;
    // A blob past the 16 MiB that used to be refused is hashed whole and
    // named at its size.
    {
        use std::os::unix::fs::PermissionsExt;
        let large = vec![b'x'; 16 * 1024 * 1024 + 1];
        let hash = hex::encode(Sha256::digest(&large));
        let mut record = manifest.clone();
        record[0]["byte_size"] = json!(large.len());
        record[0]["sha256"] = json!(hash);
        record[0]["content_path"] = json!(format!("blobs/{hash}.bin"));
        let path = server
            .root
            .path()
            .join(format!("artifacts/blobs/{hash}.bin"));
        fs::write(&path, &large).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        server.file("artifacts/manifest.jsonl", &jsonl(&record));
        let response = server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await;
        let bytes = assert_contract_response(response, "post", EXPORT_PACKAGE_ROUTE, 200).await;
        let package: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            package["records"]["artifacts"][0]["byte_size"],
            (16 * 1024 * 1024 + 1).to_string()
        );
        fs::remove_file(&path).unwrap();
    }
    manifest[0]["byte_size"] = json!(original.len());
    for path in [
        "../CANARY_ESCAPE",
        "/CANARY_ABSOLUTE",
        "blobs/../CANARY_PARENT",
        "blobs/not-the-hash.bin",
    ] {
        manifest[0]["content_path"] = json!(path);
        server.file("artifacts/manifest.jsonl", &jsonl(&manifest));
        error(
            server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
            422,
        )
        .await;
    }
    server.file("artifacts/manifest.jsonl", &initial);
    fs::remove_file(&blob_path).unwrap();
    error(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        503,
    )
    .await;
    symlink("/dev/null", &blob_path).unwrap();
    error(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        503,
    )
    .await;
    fs::remove_file(&blob_path).unwrap();
    fs::write(&blob_path, &original).unwrap();
    fs::hard_link(&blob_path, server.root.path().join("hard-link.bin")).unwrap();
    error(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        503,
    )
    .await;
    fs::remove_file(server.root.path().join("hard-link.bin")).unwrap();
    let blobs = server.root.path().join("artifacts/blobs");
    let moved = server.root.path().join("saved-blobs");
    fs::rename(&blobs, &moved).unwrap();
    symlink(&moved, &blobs).unwrap();
    error(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        503,
    )
    .await;
    fs::remove_file(&blobs).unwrap();
    fs::rename(&moved, &blobs).unwrap();
    // Same original hash under distinct scoped artifact keys is legal; both
    // claims must still agree on original byte size. No bare-ID join is used.
    manifest = std::str::from_utf8(&initial)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    manifest[1]["sha256"] = manifest[0]["sha256"].clone();
    manifest[1]["content_path"] = manifest[0]["content_path"].clone();
    manifest[1]["byte_size"] = manifest[0]["byte_size"].clone();
    server.file("artifacts/manifest.jsonl", &jsonl(&manifest));
    assert_eq!(
        server
            .action(EXPORT_PACKAGE_ROUTE, selection.clone())
            .await
            .status(),
        200
    );
    let empty_hash = hex::encode(Sha256::digest([]));
    manifest[0]["sha256"] = json!(empty_hash);
    manifest[0]["content_path"] = json!(format!("blobs/{empty_hash}.bin"));
    manifest[0]["byte_size"] = json!(0);
    server.file(&format!("artifacts/blobs/{empty_hash}.bin"), b"");
    server.file("artifacts/manifest.jsonl", &jsonl(&manifest));
    let package: Value = server
        .action(EXPORT_PACKAGE_ROUTE, selection)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(package["records"]["artifacts"][0]["byte_size"], "0");
    assert_eq!(package["records"]["artifacts"][0]["sha256"], empty_hash);
    assert!(
        package["relationships"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["resolution"] == "insufficient_identity")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn guarded_export_rejects_raw_duplicates_bad_source_rows_cycles_and_cli_invalid_outputs() {
    use std::io::{Read, Write};
    let server = Server::start().await;
    let selection = prepare_export_fixture(&server);
    for body in [
        br#"{"protocol_version":1,"protocol_version":1,"selection":{"events":[],"artifacts":[]}}"#
            .as_slice(),
        br#"{"protocol_version":1,"selection":{"events":[],"events":[],"artifacts":[]}}"#
            .as_slice(),
    ] {
        let response = server
            .client
            .post(format!("{}{}", server.url, EXPORT_PACKAGE_ROUTE))
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_contract_response(response, "post", EXPORT_PACKAGE_ROUTE, 400).await;
        server.file("bad-selection.json", body);
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args([
                "call",
                "export_evidence_package",
                "--base-url",
                "http://127.0.0.1:1",
                "--body-file",
            ])
            .arg(server.root.path().join("bad-selection.json"))
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&output.stderr).contains("duplicate JSON key"));
    }
    let original = std::fs::read(server.root.path().join("events.jsonl")).unwrap();
    let original_rows: Vec<Value> = std::str::from_utf8(&original)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for (field, value) in [
        ("process_id", json!(0)),
        ("tab_id", Value::Null),
        ("category", json!("CANARY_UNKNOWN_CATEGORY")),
        ("monotonic_time_ns", json!("18446744073709551616")),
        ("payload", json!("CANARY_NOT_HEX")),
        ("flags", json!(8)),
        ("status_code", json!(2147483648u64)),
    ] {
        let mut rows = original_rows.clone();
        rows[1][field] = value;
        server.file("events.jsonl", &jsonl(&rows));
        let bytes = assert_contract_response(
            server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
            "post",
            EXPORT_PACKAGE_ROUTE,
            422,
        )
        .await;
        assert!(!String::from_utf8_lossy(&bytes).contains("CANARY"));
    }
    let mut rows = original_rows;
    rows[0]["parent_event_id"] = json!("4");
    rows[2]["parent_event_id"] = json!("1");
    server.file("events.jsonl", &jsonl(&rows));
    assert_contract_response(
        server.action(EXPORT_PACKAGE_ROUTE, selection.clone()).await,
        "post",
        EXPORT_PACKAGE_ROUTE,
        422,
    )
    .await;
    server.file("events.jsonl", b"{\"CANARY_KEY\":1,\"CANARY_KEY\":2}\n");
    let bytes = assert_contract_response(
        server.action(EXPORT_PACKAGE_ROUTE, selection).await,
        "post",
        EXPORT_PACKAGE_ROUTE,
        422,
    )
    .await;
    assert!(!String::from_utf8_lossy(&bytes).contains("CANARY"));
    // A successful HTTP status from an untrusted endpoint is insufficient for
    // CLI persistence. Invalid and incomplete responses leave no final entry.
    for (body, extra) in [
        (b"{\"CANARY_INVALID_EXPORT\":true}".to_vec(), 0),
        (
            include_bytes!("../../assets/evidence-packages/exported-v1.json").to_vec(),
            100,
        ),
    ] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let sender = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0; 4096];
            let _ = stream.read(&mut buffer);
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()+extra).unwrap();
            stream.write_all(&body).unwrap();
        });
        let output_path = server.root.path().join("never-created.json");
        server.file(
            "empty-selection.json",
            br#"{"protocol_version":1,"selection":{"events":[],"artifacts":[]}}"#,
        );
        let result = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args([
                "call",
                "export_evidence_package",
                "--base-url",
                &url,
                "--body-file",
            ])
            .arg(server.root.path().join("empty-selection.json"))
            .arg("--output")
            .arg(&output_path)
            .output()
            .unwrap();
        sender.join().unwrap();
        assert_eq!(result.status.code(), Some(2));
        assert!(!output_path.exists());
        assert!(!String::from_utf8_lossy(&result.stderr).contains("CANARY"));
    }
}
