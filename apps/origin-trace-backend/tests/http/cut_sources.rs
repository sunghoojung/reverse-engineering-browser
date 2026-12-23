//! A script or module whose answer did not end with its last byte: every answer
//! that names it or reads from it says so, and its bytes stay whole.
use crate::request_har::{Store, archive, entries, reasons};
use crate::support::evidence_packages::{
    EXPORT_PACKAGE_ROUTE, assert_untrusted_package_result, guard_stores, validate_package_http,
};
use crate::support::vm::{assert_vm_document, vm_artifact};
use crate::support::{Server, assert_contract_response, jsonl};
use serde_json::{Value, json};

async fn read(server: &Server, query: &str) -> Value {
    let route = query.split('?').next().unwrap();
    let path = match route.strip_prefix("/api/artifacts/") {
        Some(rest) if rest.ends_with("/text") => "/api/artifacts/{artifact_id}/text",
        _ => route,
    };
    let bytes = assert_contract_response(server.get(query).await, "get", path, 200).await;
    serde_json::from_slice(&bytes).unwrap()
}

const HALF: &[u8] = b"const half = [1, 2,\n";

/// `blink::mojom::ResourceType` of a script element and of `fetch` or XHR.
const SCRIPT: i64 = 3;
const FETCH: i64 = 13;

/// Request `id` for a script or module, which `asked` for, how it ended, and
/// its stored bytes.
fn answered(
    store: &mut Store,
    (id, asked): (u64, i64),
    mime: &str,
    bytes: &[u8],
    error: i64,
) -> String {
    let resource = json!({"resource_type": asked});
    let start = store.event(id, "request_started", 0, b"GET example.test", resource);
    let set = json!({"status_code": 200});
    let response = store.event(id, "response_started", start, mime.as_bytes(), set);
    let kind = if mime == "application/wasm" {
        "wasm"
    } else {
        "javascript"
    };
    let artifact = store.artifact(kind, "network_response", response, bytes);
    let (kind, set) = if error == 0 {
        let size = bytes.len().to_string();
        (
            "request_completed",
            json!({"encoded_data_length": size, "decoded_body_length": size}),
        )
    } else {
        ("request_failed", json!({"error_code": error}))
    };
    store.event(id, kind, response, b"", set);
    artifact
}

#[tokio::test]
async fn half_a_script_says_so_wherever_it_is_read() {
    let server = Server::start().await;
    let mut store = Store::default();
    // Cut inside its code the module does not decode; cut before the names that
    // end it, it does.
    let module = wat::parse_str("(module (func $f (result i32) i32.const 1))").unwrap();
    let names = module.windows(4).position(|at| at == b"name").unwrap() - 3;
    let mut made = Vec::new();
    for (request, mime, bytes, error, completion) in [
        ((11, SCRIPT), "text/javascript", HALF, -354, Some("aborted")),
        ((12, SCRIPT), "text/javascript", HALF, -3, Some("cancelled")),
        ((13, SCRIPT), "text/javascript", HALF, 0, Some("unobserved")),
        (
            (14, SCRIPT),
            "text/javascript",
            b"const whole = 1;\n",
            0,
            None,
        ),
        // Stored by a browser that marked none: only its request says it.
        ((15, SCRIPT), "text/javascript", HALF, -355, None),
        (
            (16, FETCH),
            "application/wasm",
            &module[..names],
            -355,
            Some("aborted"),
        ),
        (
            (17, FETCH),
            "application/wasm",
            &module[..names - 2],
            -355,
            Some("aborted"),
        ),
        // A loader that reads its script with fetch and evaluates it.
        ((18, FETCH), "text/javascript", HALF, -354, Some("aborted")),
        (
            (19, FETCH),
            "text/javascript",
            b"const read = 1;\n",
            0,
            None,
        ),
    ] {
        let id = answered(&mut store, request, mime, bytes, error);
        if let Some(completion) = completion {
            store.manifest.last_mut().unwrap()["completion"] = json!(completion);
        }
        made.push((id, request.0, bytes, completion));
    }
    store.write(&server);

    let listed = read(&server, "/api/artifacts").await;
    let summary = read(&server, "/api/session/summary").await;
    for (id, _, bytes, completion) in &made {
        let expected = completion.map_or(Value::Null, Value::from);
        let named = |list: &Value| {
            list.as_array()
                .unwrap()
                .iter()
                .find(|item| item["artifact_id"] == *id)
                .unwrap()
                .clone()
        };
        assert_eq!(named(&listed["artifacts"])["completion"], expected);
        assert_eq!(
            named(&summary["artifacts"]["items"])["completion"],
            expected
        );
        let text = read(&server, &format!("/api/artifacts/{id}/text?encoding=hex")).await;
        assert_eq!(text["artifact"]["completion"], expected);
        assert_eq!(text["text"], hex::encode(bytes), "the bytes are kept");
    }
    let found = read(&server, "/api/artifacts/search?q=const").await;
    for file in found["files"].as_array().unwrap() {
        let made = made.iter().find(|made| file["artifact_id"] == made.0);
        assert_eq!(file["completion"], json!(made.unwrap().3));
    }

    // An evidence package takes the hash and the size of half a script, so it
    // says that it is one. The field only fits what the network can cut.
    let chosen: Vec<Value> = made
        .iter()
        .map(|(id, ..)| json!({"session_id": "1", "artifact_id": id}))
        .collect();
    let selection = json!({"protocol_version": 1, "profile": "reb-metadata-only-v1",
        "selection": {"events": [], "artifacts": chosen}});
    guard_stores(&server);
    let answer = server.action(EXPORT_PACKAGE_ROUTE, selection).await;
    let bytes = assert_contract_response(answer, "post", EXPORT_PACKAGE_ROUTE, 200).await;
    let mut package: Value = serde_json::from_slice(&bytes).unwrap();
    for (id, _, bytes, completion) in &made {
        let records = package["records"]["artifacts"].as_array().unwrap();
        let record = records
            .iter()
            .find(|item| item["key"]["artifact_id"] == *id);
        let record = record.unwrap();
        assert_eq!(record["byte_size"], bytes.len().to_string());
        assert_eq!(
            record.get("completion"),
            completion.map(Value::from).as_ref()
        );
    }
    let judged = validate_package_http(&server, &bytes, 200).await;
    assert_untrusted_package_result(&judged, "valid");
    package["records"]["artifacts"][0]["capture_origin"] = json!("compiled_script");
    package["records"]["artifacts"][0]["execution_context_id"] = json!("5");
    let id = origin_trace_backend::evidence_package::package_id(&package).unwrap();
    package["package_id"] = json!(id);
    let changed = serde_json::to_vec(&package).unwrap();
    let judged = validate_package_http(&server, &changed, 200).await;
    assert_untrusted_package_result(&judged, "invalid");
    assert_eq!(judged["checks"]["metadata_profile"], "failed");

    // The module is read as far as it goes, and says why it stops.
    let route = format!("/api/wasm?artifact_id={}", made[5].0);
    let inspected = read(&server, &route).await;
    assert_eq!(inspected["status"], "partial");
    let omissions = inspected["omissions"].as_array().unwrap();
    assert!(
        omissions
            .iter()
            .any(|text| text.as_str().unwrap().starts_with("Cut short: the answer"))
    );
    let route = format!("/api/wasm?artifact_id={}", made[6].0);
    let refused = assert_contract_response(server.get(&route).await, "get", "/api/wasm", 422).await;
    let refused = String::from_utf8_lossy(&refused);
    assert!(refused.contains("WASM decoding failed") && refused.contains("Cut short: the answer"));

    let rows = read(&server, "/api/requests").await;
    for row in rows["requests"].as_array().unwrap() {
        assert_eq!(row["response_body"]["case"], "source_artifact");
    }
    let log = archive(&server, "").await;
    for (_, request, bytes, completion) in &made {
        let entry = entries(&log, *request)[0];
        let expected = completion.or((*request == 15).then_some("aborted"));
        assert_eq!(
            reasons(entry, "response_body"),
            Vec::from_iter(expected),
            "{request}"
        );
        if !(16..18).contains(request) {
            let content = &entry["response"]["content"];
            assert_eq!(content["text"], String::from_utf8_lossy(bytes).as_ref());
        }
    }
}

#[test]
fn an_analysis_of_half_a_script_is_partial() {
    let machine = "function run(code) { let pc=0, stack=[]; while (pc<code.length) { switch(code[pc++]) { case 1: stack.push(1); break; default: return; } } }";
    for source in [machine, "const half = [1, 2,\n"] {
        let root = tempfile::tempdir().unwrap();
        let mut whole = vm_artifact(root.path(), source.as_bytes(), "3");
        whole["execution_context_id"] = json!("0");
        whole["capture_origin"] = json!("network_response");
        let mut cut = whole.clone();
        cut["artifact_id"] = json!("2");
        cut["completion"] = json!("aborted");
        let manifest = root.path().join("manifest.jsonl");
        std::fs::write(&manifest, jsonl(&[whole, cut])).unwrap();
        let events = root.path().join("events.jsonl");
        std::fs::write(&events, b"").unwrap();
        let document = origin_trace_backend::vm::store(root.path(), &events).unwrap();
        assert_vm_document(&document);
        let said = |coverage: &Value| {
            let omissions = coverage["omissions"].as_array().unwrap();
            let named = omissions
                .iter()
                .any(|omission| omission["reason"] == "artifact-cut-short");
            assert!(!named || coverage["complete"] == false);
            named
        };
        // The bytes are the same, and only the cut artifact says so.
        let results = document["results"].as_array().unwrap();
        assert_eq!(results.len(), 2);
        for result in results {
            assert_eq!(said(&result["coverage"]), result["artifact_id"] == "2");
        }
        assert_eq!(results[1]["status"], "partial");
        let path = root.path().join("analysis/vm-opcode-workspace-v2.json");
        let workspaces: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        for workspace in workspaces["workspaces"].as_array().unwrap() {
            let cut = workspace["interpreter_artifact_id"] == "2";
            assert_eq!(said(&workspace["coverage"]), cut);
        }
    }
}

#[tokio::test]
async fn a_mark_only_a_script_of_the_network_can_carry() {
    for (field, value) in [
        ("completion", json!("whole")),
        ("completion", json!(null)),
        ("kind", json!("source_map")),
        ("capture_origin", json!("dynamic_javascript")),
    ] {
        let server = Server::start().await;
        let mut store = Store::default();
        answered(&mut store, (11, SCRIPT), "text/javascript", HALF, -354);
        let record = store.manifest.last_mut().unwrap();
        record["completion"] = json!("aborted");
        record[field] = value;
        store.write(&server);
        let id = store.manifest[0]["artifact_id"].as_str().unwrap();
        let answer = server.get(&format!("/api/artifacts/{id}/text")).await;
        assert_eq!(
            answer.status(),
            404,
            "a malformed record names nothing: {field}"
        );
        assert_eq!(read(&server, "/api/artifacts").await["count"], 0);
    }
}
