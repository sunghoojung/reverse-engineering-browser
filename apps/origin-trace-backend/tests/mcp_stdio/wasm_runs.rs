//! Analyst runs of captured Wasm: the sensitive confirmation, running
//! captured code only at Full access, and the channels that stay closed
//! below it.
use crate::support::{Mcp, Server, at_level, refused, tool_names, tool_text};
use serde_json::{Value, json};

/// Writes one non-sensitive retained Wasm artifact and returns its sha256.
fn retained_wasm(server: &Server, bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let hash = hex::encode(Sha256::digest(bytes));
    let artifact = json!({"protocol_version": 1, "artifact_id": "1", "session_id": "1",
        "navigation_id": "1", "frame_id": "1", "parent_artifact_id": "0", "creator_event_id": "0",
        "kind": "wasm", "url": "https://owned.test/run.wasm", "mime_type": "application/wasm",
        "byte_size": bytes.len(), "sha256": hash, "sensitive": false,
        "content_path": format!("blobs/{hash}.bin")});
    let artifacts = server._root.path().join("artifacts");
    std::fs::create_dir_all(artifacts.join("blobs")).unwrap();
    std::fs::write(artifacts.join(format!("blobs/{hash}.bin")), bytes).unwrap();
    std::fs::write(artifacts.join("manifest.jsonl"), format!("{artifact}\n")).unwrap();
    hash
}

/// Over MCP, a run asks for `confirmed_sensitive` only when the stored record
/// of the artifact it names is sensitive, which no request predicate can see.
#[test]
fn analyst_runs_need_the_sensitive_confirmation_only_for_a_sensitive_artifact() {
    use sha2::{Digest, Sha256};
    let server = Server::start();
    let artifacts = server._root.path().join("artifacts");
    std::fs::create_dir_all(artifacts.join("blobs")).unwrap();
    let mut manifest = String::new();
    let mut references = Vec::new();
    // A script is never sensitive and a response body always is.
    for (id, kind, origin, context) in [
        ("1", "javascript", "dynamic_javascript", "1"),
        ("2", "response_body", "network_response", "0"),
    ] {
        let body = format!("var synthetic{id} = {id};");
        let hash = hex::encode(Sha256::digest(&body));
        std::fs::write(artifacts.join(format!("blobs/{hash}.bin")), &body).unwrap();
        manifest.push_str(&format!(
            "{}\n",
            json!({"protocol_version": 1, "artifact_id": id,
            "session_id": "1", "navigation_id": "1", "frame_id": "1", "parent_artifact_id": "0",
            "creator_event_id": "0", "execution_context_id": context,
            "capture_origin": origin, "kind": kind,
            "url": "https://owned.test/run.js", "mime_type": "text/javascript",
            "byte_size": body.len(), "sha256": hash, "sensitive": kind == "response_body",
            "content_path": format!("blobs/{hash}.bin")})
        ));
        references.push(json!({"artifact_id": id, "sha256": hash}));
    }
    std::fs::write(artifacts.join("manifest.jsonl"), manifest).unwrap();
    let mut mcp = at_level(&server, "full");
    let source = "return WB.Node.Evidence.selectedArtifact().content;";
    let saved = mcp.request(
        "tools/call",
        json!({"name": "analyst_action", "arguments": {"body": {
            "action": "replace_local_analyst_workspace", "expected_generation": 0,
            "folders": [{"id": 1, "name": "Analyst Workspace", "parent_id": null}],
            "files": [{"id": 1, "folder_id": 1, "name": "Read", "kind": "analyst-script",
                "language": "javascript", "content": source}]}}}),
    );
    assert_eq!(saved["result"]["isError"], false, "{saved}");
    let generation = saved["result"]["structuredContent"]["generation"].clone();
    let mut run = |id: u64, selected: &Value, confirmed_sensitive: bool| {
        mcp.request(
            "tools/call",
            json!({"name": "analyst_action", "arguments": {"body": {
                "action": "run_local_analyst_script", "protocol_version": 2, "run_id": id,
                "script_id": 1, "library_generation": generation, "source": source,
                "variables": {}, "evidence": {"events": [], "artifacts": [], "trace_edges": [],
                    "signal_profiles": [], "vm_analysis": null, "selected_artifact": selected,
                    "summary": {}},
                "confirmed": true, "confirmed_sensitive": confirmed_sensitive}}}),
        )
    };
    let plain = run(1, &references[0], false);
    assert_eq!(plain["result"]["isError"], false, "{plain}");
    assert_eq!(
        plain["result"]["structuredContent"]["result_text"],
        json!("var synthetic1 = 1;").to_string()
    );
    let refused = run(2, &references[1], false);
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let refusal: Value = serde_json::from_str(tool_text(&refused)).unwrap();
    assert_eq!(refusal["http_status"], 400);
    assert_eq!(refusal["code"], "confirmation_required");
    assert_eq!(
        refusal["details"],
        json!({"confirmation": "confirmed_sensitive"})
    );
    assert!(!refused.to_string().contains("synthetic2"), "{refused}");
    let confirmed = run(3, &references[1], true);
    assert_eq!(confirmed["result"]["isError"], false, "{confirmed}");
    assert_eq!(
        confirmed["result"]["structuredContent"]["result_text"],
        json!("var synthetic2 = 2;").to_string()
    );
}

fn run_wasm(mcp: &mut Mcp, body: Value) -> Value {
    mcp.request(
        "tools/call",
        json!({"name": "run_wasm_function", "arguments": {"body": body}}),
    )
}

fn stored_runs(server: &Server) -> Value {
    let mut full = at_level(server, "full");
    let listed = full.request(
        "tools/call",
        json!({"name": "get_wasm_runs", "arguments": {}}),
    );
    assert_eq!(listed["result"]["isError"], false, "{listed}");
    serde_json::from_str(tool_text(&listed)).unwrap()
}

const SECRET_MODULE: &str =
    r#"(module (memory 1) (data (i32.const 0) "SECRETBYTES") (func (export "run")))"#;

#[test]
fn running_captured_code_is_full_access_only() {
    // A run's outcome, fuel, import calls, timing and repeated expectations
    // each disclose values the code computed, so running captured code is a
    // content read: below Full it is neither listed nor sent.
    let server = Server::start();
    let hash = retained_wasm(&server, &wat::parse_str(SECRET_MODULE).unwrap());
    let body = json!({"artifact_id": "1", "sha256": hash, "export": "run",
        "memory_reads": [{"offset": 0, "length": 11}], "confirm_offline_execution": true});
    for level in ["read-only", "ask", "auto"] {
        let mut mcp = at_level(&server, level);
        let names = tool_names(&mcp.request("tools/list", json!({})));
        for name in ["run_wasm_function", "get_wasm_runs", "get_wasm_run_memory"] {
            assert!(
                !names.iter().any(|listed| listed == name),
                "{level} lists {name}"
            );
        }
        let answer = run_wasm(&mut mcp, body.clone());
        assert!(refused(&answer), "{level}: {answer}");
        for (name, arguments) in [
            ("get_wasm_runs", json!({})),
            (
                "get_wasm_run_memory",
                json!({"run_id": "wr-1-00", "read": 0}),
            ),
        ] {
            let read = mcp.request("tools/call", json!({"name": name, "arguments": arguments}));
            assert!(refused(&read), "{level}: {read}");
        }
    }
    assert_eq!(
        stored_runs(&server)["total"],
        0,
        "nothing reached the backend below Full"
    );
    // At Full the run happens and returns its bytes, which are content there.
    let mut full = at_level(&server, "full");
    let names = tool_names(&full.request("tools/list", json!({})));
    assert!(
        names.iter().any(|name| name == "run_wasm_function")
            && names.iter().any(|name| name == "get_wasm_runs")
    );
    let answer = run_wasm(&mut full, body);
    assert_eq!(answer["result"]["isError"], false, "{answer}");
    let record: Value = serde_json::from_str(tool_text(&answer)).unwrap();
    let read = full.request(
        "tools/call",
        json!({"name": "get_wasm_run_memory",
            "arguments": {"run_id": record["run_id"], "read": 0}}),
    );
    assert_eq!(read["result"]["isError"], false, "{read}");
    let page: Value = serde_json::from_str(tool_text(&read)).unwrap();
    assert_eq!(page["hex"], hex::encode(b"SECRETBYTES"));
    assert_eq!(stored_runs(&server)["total"], 1);
}

#[test]
fn repeated_expectations_cannot_read_bytes_back_below_full_access() {
    // Review proof of concept: one-byte guesses checked by all_match, one run
    // each, recovered SECR in 305 runs at --permission auto. Now every such
    // run is refused before it is sent.
    let server = Server::start();
    let hash = retained_wasm(&server, &wat::parse_str(SECRET_MODULE).unwrap());
    let mut auto = at_level(&server, "auto");
    for guess in [0x52u8, 0x53, 0x54] {
        let answer = run_wasm(
            &mut auto,
            json!({"artifact_id": "1", "sha256": hash, "export": "run",
            "memory_reads": [{"offset": 0, "length": 1}],
            "expect": {"memory": [{"read": 0, "hex": format!("{guess:02x}")}]},
            "confirm_offline_execution": true}),
        );
        assert!(refused(&answer), "{answer}");
        assert!(!answer.to_string().contains("all_match"), "{answer}");
    }
    assert_eq!(stored_runs(&server)["total"], 0);
    // One expectation per read still holds at Full.
    let mut full = at_level(&server, "full");
    let guesses = (0..=255u8)
        .map(|byte| json!({"read": 0, "hex": format!("{byte:02x}")}))
        .collect::<Vec<_>>();
    let answer = run_wasm(
        &mut full,
        json!({"artifact_id": "1", "sha256": hash, "export": "run",
        "memory_reads": [{"offset": 0, "length": 1}], "expect": {"memory": guesses},
        "confirm_offline_execution": true}),
    );
    assert_eq!(answer["result"]["isError"], true, "{answer}");
    let answer = run_wasm(
        &mut full,
        json!({"artifact_id": "1", "sha256": hash, "export": "run",
        "memory_reads": [{"offset": 0, "length": 1}],
        "expect": {"memory": [{"read": 0, "hex": "52"}, {"read": 0, "hex": "53"}]},
        "confirm_offline_execution": true}),
    );
    assert_eq!(answer["result"]["isError"], true, "{answer}");
    assert!(
        tool_text(&answer).contains("one expected memory entry per read"),
        "{answer}"
    );
}

#[test]
fn fuel_and_import_counts_reach_no_client_below_full_access() {
    // Review proof of concept: a loop whose trip count is a loaded byte, with
    // one import call per pass, gave SECRETBYTES back through
    // import_calls_total and fuel_consumed in 11 runs at --permission auto.
    let server = Server::start();
    let bytes = wat::parse_str(
        r#"(module
        (import "env" "tick" (func $tick))
        (memory 1) (data (i32.const 0) "SECRETBYTES")
        (func (export "spin") (param $p i32) (local $n i32)
          (local.set $n (i32.load8_u (local.get $p)))
          (block $d (loop $l
            (br_if $d (i32.eqz (local.get $n)))
            (call $tick)
            (local.set $n (i32.sub (local.get $n) (i32.const 1)))
            (br $l)))))"#,
    )
    .unwrap();
    let hash = retained_wasm(&server, &bytes);
    let spin = |p: usize| {
        json!({"artifact_id": "1", "sha256": hash, "export": "spin",
            "args": [{"type": "i32", "value": p.to_string()}],
            "imports": [{"module": "env", "field": "tick", "results": []}],
            "confirm_offline_execution": true})
    };
    let mut auto = at_level(&server, "auto");
    for p in 0..11 {
        let answer = run_wasm(&mut auto, spin(p));
        assert!(refused(&answer), "{answer}");
        let text = answer.to_string();
        assert!(
            !text.contains("import_calls_total") && !text.contains("fuel_consumed"),
            "{text}"
        );
    }
    assert_eq!(stored_runs(&server)["total"], 0);
    // At Full the counts are the content they always were.
    let mut full = at_level(&server, "full");
    let counts = (0..11)
        .map(|p| {
            let answer = run_wasm(&mut full, spin(p));
            let record: Value = serde_json::from_str(tool_text(&answer)).unwrap();
            record["import_calls_total"].as_u64().unwrap() as u8
        })
        .collect::<Vec<_>>();
    assert_eq!(counts, b"SECRETBYTES");
}

#[test]
fn a_read_only_client_cannot_list_runs_or_rebuild_their_inputs() {
    // Review proof of concept: a read-only client listed a Full run and
    // recovered its expected bytes from provenance.inputs_digest by brute
    // force; run_id also carried 48 bits of that digest.
    let server = Server::start();
    let hash = retained_wasm(&server, &wat::parse_str(SECRET_MODULE).unwrap());
    let mut full = at_level(&server, "full");
    let answer = run_wasm(
        &mut full,
        json!({"artifact_id": "1", "sha256": hash, "export": "run",
        "memory_reads": [{"offset": 0, "length": 2}],
        "expect": {"memory": [{"read": 0, "hex": "5345"}]},
        "confirm_offline_execution": true}),
    );
    assert_eq!(answer["result"]["isError"], false, "{answer}");
    for level in ["read-only", "ask", "auto"] {
        let mut reader = at_level(&server, level);
        let listed = reader.request(
            "tools/call",
            json!({"name": "get_wasm_runs", "arguments": {}}),
        );
        assert!(refused(&listed), "{level}: {listed}");
        let text = listed.to_string();
        assert!(
            !text.contains("inputs_digest") && !text.contains("run_id"),
            "{level}: {text}"
        );
    }
    let run = &stored_runs(&server)["runs"][0];
    let digest = run["provenance"]["inputs_digest"].as_str().unwrap();
    let id = run["run_id"].as_str().unwrap();
    // No 8-hex-digit window of the nonce appears anywhere in the digest: a
    // slice from its middle would leak as much as its prefix.
    let nonce = id.rsplit('-').next().unwrap();
    assert_eq!(nonce.len(), 24, "{id}");
    for start in 0..=nonce.len() - 8 {
        assert!(
            !digest.contains(&nonce[start..start + 8]),
            "run_id {id} carries part of the inputs digest"
        );
    }
}

/// One tool answer, inline: not a structural summary and not an error.
fn inline_record(answer: &Value) -> Value {
    assert_eq!(answer["result"]["isError"], false, "{answer}");
    let value: Value = serde_json::from_str(tool_text(answer)).unwrap();
    assert!(
        value.get("mcp_projection").is_none(),
        "a structural summary came back: {}",
        tool_text(answer).len()
    );
    value
}

#[test]
fn a_full_client_reads_memory_of_any_size_in_pages() {
    // Reads were capped at 32 KiB in total so that a record, hex and all,
    // fit what reb-api mcp inlines; records past that were trimmed.
    use sha2::{Digest, Sha256};
    let server = Server::start();
    let hash = retained_wasm(
        &server,
        &wat::parse_str(r#"(module (memory 16) (func (export "run")))"#).unwrap(),
    );
    let pattern = (0..512 * 1024)
        .map(|i| (i * 31 % 253) as u8)
        .collect::<Vec<_>>();
    let mut full = at_level(&server, "full");
    let answer = run_wasm(
        &mut full,
        json!({"artifact_id": "1", "sha256": hash, "export": "run",
            "memory_writes": [{"offset": 4096, "hex": hex::encode(&pattern)}],
            "memory_reads": [{"offset": 4096, "length": pattern.len()},
                {"offset": 0, "length": 16}],
            "confirm_offline_execution": true}),
    );
    // The record keeps its request whole, and the 1 MiB of write hex it
    // echoes is past the inline limit, so it comes back as a structural
    // summary. The summary still names the run and its outcome, and the
    // reads hold no bytes, so nothing a client needs is in the omitted hex.
    assert_eq!(answer["result"]["isError"], false, "{answer}");
    let summary: Value = serde_json::from_str(tool_text(&answer)).unwrap();
    assert_eq!(summary["mcp_projection"], "structural_summary");
    let record = &summary["document"];
    assert_eq!(record["outcome"]["status"], "returned");
    assert_eq!(record["size_trimmed"], json!([]));
    assert_eq!(record["memory_reads"][0]["status"], "read");
    assert_eq!(record["memory_reads"][0].get("hex"), None);
    let run_id = record["run_id"].as_str().unwrap().to_owned();
    let run_id = run_id.as_str();
    let mut page = |arguments: Value| {
        inline_record(&full.request(
            "tools/call",
            json!({"name": "get_wasm_run_memory", "arguments": arguments}),
        ))
    };
    // A page asked for whole is halved until it inlines, and next_start
    // continues it to the last byte.
    let (mut whole, mut start, mut pages) = (Vec::new(), 0, 0);
    loop {
        let value =
            page(json!({"run_id": run_id, "read": 0, "start": start, "length": pattern.len()}));
        assert!(value["length"].as_u64().unwrap() < pattern.len() as u64);
        whole.extend(hex::decode(value["hex"].as_str().unwrap()).unwrap());
        pages += 1;
        match value["next_start"].as_u64() {
            Some(next) => start = next,
            None => break,
        }
    }
    assert!(pages > 1, "{pages}");
    assert_eq!(whole, pattern);
    assert_eq!(
        hex::encode(Sha256::digest(&whole)),
        page(json!({"run_id": run_id, "read": 0, "length": 1}))["sha256"]
    );
    assert_eq!(
        page(json!({"run_id": run_id, "read": 1}))["hex"],
        "00".repeat(16)
    );
    // A listing halves its limit to one run, which is still the summary.
    let listing = full.request(
        "tools/call",
        json!({"name": "get_wasm_runs", "arguments": {}}),
    );
    let listing: Value = serde_json::from_str(tool_text(&listing)).unwrap();
    assert_eq!(listing["document"]["runs"][0]["run_id"], run_id);
    // Names are whole: 40 function imports named with 128 control bytes, 768
    // bytes each as JSON, were cut to fit.
    let name = "\\01".repeat(128);
    let mut escaped = String::from("(module");
    for index in 0..40 {
        escaped.push_str(&format!("(import \"{name}\" \"f{index}\" (func))"));
    }
    escaped.push_str("(memory 1) (func (export \"run\")))");
    let hash = retained_wasm(&server, &wat::parse_str(&escaped).unwrap());
    let record = inline_record(&run_wasm(
        &mut full,
        json!({"artifact_id": "1", "sha256": hash, "export": "run",
            "confirm_offline_execution": true}),
    ));
    assert_eq!(record["imports"][39]["module"], "\u{1}".repeat(128));
}
