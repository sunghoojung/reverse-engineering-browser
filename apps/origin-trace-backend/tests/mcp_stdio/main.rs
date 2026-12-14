use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::{Child, ChildStdin, Command, Stdio},
    time::{Duration, Instant},
};

struct Server {
    child: Child,
    url: String,
    _root: tempfile::TempDir,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Server {
    fn start() -> Self {
        Self::start_on(0)
    }
    fn start_on(port: u16) -> Self {
        Self::start_config(port, None, None)
    }
    /// A backend that serves the pausing debugger through this peer socket.
    fn start_with_debugger(socket: &std::path::Path) -> Self {
        Self::start_config(0, None, Some(socket))
    }
    fn start_config(
        port: u16,
        active_endpoint: Option<&std::path::Path>,
        debugger_socket: Option<&std::path::Path>,
    ) -> Self {
        let root = tempfile::tempdir().unwrap();
        let endpoint = root.path().join("endpoint");
        let mut command = Command::new(env!("CARGO_BIN_EXE_origin-trace-backend"));
        if let Some(socket) = debugger_socket {
            command.arg("--native-debugger-socket").arg(socket);
        }
        if let Some(active_endpoint) = active_endpoint {
            command
                .arg("--active-endpoint-file")
                .arg(active_endpoint)
                .arg("--socket")
                .arg(root.path().join("owned-disconnected-broker.sock"));
        }
        let mut child = command
            .args(["--port", &port.to_string(), "--endpoint-file"])
            .arg(&endpoint)
            .args(["--store"])
            .arg(root.path().join("events.jsonl"))
            .args(["--trace-store"])
            .arg(root.path().join("trace.jsonl"))
            .args(["--signal-store"])
            .arg(root.path().join("signals.jsonl"))
            .args(["--artifacts"])
            .arg(root.path().join("artifacts"))
            .args(["--api-collection"])
            .arg(root.path().join("collection.json"))
            .args(["--local-analyst"])
            .arg(root.path().join("analyst.json"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        let url = loop {
            if let Ok(url) = std::fs::read_to_string(&endpoint) {
                let url = url.trim().to_owned();
                // Session and canonical files are separate atomic publications.
                // Wait for both requested readiness signals, not just the first.
                if !url.is_empty()
                    && active_endpoint.is_none_or(|path| {
                        std::fs::read_to_string(path).is_ok_and(|active| active.trim() == url)
                    })
                {
                    break url;
                }
            }
            assert!(
                child.try_wait().unwrap().is_none(),
                "backend exited during startup"
            );
            assert!(Instant::now() < deadline, "backend endpoint timeout");
            std::thread::sleep(Duration::from_millis(20));
        };
        Self {
            child,
            url,
            _root: root,
        }
    }
}

struct Mcp {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    next_id: u64,
}
impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Mcp {
    fn start(url: &str, allow_effects: bool) -> Self {
        let mut args = vec![
            "mcp".to_owned(),
            "--base-url".to_owned(),
            url.to_owned(),
            "--timeout".to_owned(),
            "15".to_owned(),
        ];
        if allow_effects {
            args.push("--allow-effects".to_owned());
        }
        Self::start_with(args)
    }

    fn start_with(args: Vec<String>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_reb-api"));
        command
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Self::from_command(&mut command)
    }

    fn from_command(command: &mut Command) -> Self {
        let mut child = command.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut mcp = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        };
        let response = mcp.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "reb-api-test", "version": "0.6.0"}
            }),
        );
        assert_eq!(response["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(response["result"]["serverInfo"]["name"], "origin-trace");
        assert_eq!(response["result"]["serverInfo"]["version"], "0.6.0");
        mcp.notify(json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }));
        mcp
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }));
        self.read_matching(id)
    }

    fn notify(&mut self, message: Value) {
        self.send(&message);
    }

    fn send(&mut self, message: &Value) {
        serde_json::to_writer(&mut self.stdin, message).unwrap();
        self.stdin.write_all(b"\n").unwrap();
        self.stdin.flush().unwrap();
    }

    fn read_matching(&mut self, id: u64) -> Value {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for MCP response {id}"
            );
            let mut line = String::new();
            let count = self.stdout.read_line(&mut line).unwrap();
            assert!(count > 0, "MCP server closed stdout");
            let message: Value = serde_json::from_str(line.trim()).unwrap();
            if message["id"] == id {
                return message;
            }
        }
    }

    /// Waits for the server to exit on its own, with stdin still open.
    fn exit_code(&mut self) -> Option<i32> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }
            assert!(Instant::now() < deadline, "retired MCP server kept running");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn specification() -> Value {
    serde_json::from_str(include_str!("../../../../protocol/openapi.json")).unwrap()
}

fn operation<'a>(spec: &'a Value, id: &str) -> (&'a str, &'a str, &'a Value) {
    for (path, item) in spec["paths"].as_object().unwrap() {
        for (method, definition) in item.as_object().unwrap() {
            if definition["operationId"] == id {
                return (method, path, definition);
            }
        }
    }
    panic!("missing operation {id}");
}

fn required_parameters(definition: &Value) -> Vec<String> {
    definition["parameters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|parameter| parameter["required"] == true)
        .map(|parameter| parameter["name"].as_str().unwrap().to_owned())
        .collect()
}

fn is_binary(definition: &Value) -> bool {
    definition["responses"]["200"]["content"]
        .get("application/octet-stream")
        .is_some()
}

fn response_schema(spec: &Value, definition: &Value) -> Value {
    let schema = &definition["responses"]["200"]["content"]["application/json"]["schema"];
    let mut document = if let Some(reference) = schema["$ref"].as_str() {
        let pointer = reference.strip_prefix('#').unwrap();
        spec.pointer(pointer).unwrap().clone()
    } else {
        schema.clone()
    };
    if let Some(object) = document.as_object_mut() {
        object.insert("components".to_owned(), spec["components"].clone());
    }
    document
}

fn tool_text(message: &Value) -> &str {
    message["result"]["content"][0]["text"].as_str().unwrap()
}

/// A retained artifact of `kind` in the backend's store, with `body` as its
/// bytes. Every value is synthetic.
fn retained_artifact(server: &Server, id: &str, kind: &str, body: &[u8]) -> Value {
    use sha2::{Digest, Sha256};
    let hash = hex::encode(Sha256::digest(body));
    let (origin, context) = match kind {
        "response_body" => ("network_response", "0"),
        "canvas_data_url" => ("canvas_to_data_url", "0"),
        "bytecode_buffer" => ("runtime_typed_array", "1"),
        _ => ("network_request", "0"),
    };
    let sensitive = kind != "bytecode_buffer";
    let artifact = json!({
        "protocol_version": 1, "artifact_id": id, "session_id": "1", "navigation_id": "1",
        "frame_id": "1", "parent_artifact_id": "0", "creator_event_id": "1",
        "execution_context_id": context, "capture_origin": origin, "kind": kind,
        "url": "https://owned.test/fixture", "mime_type": "application/octet-stream",
        "byte_size": body.len(), "sha256": hash, "sensitive": sensitive,
        "content_path": format!("blobs/{hash}.bin"),
    });
    let artifacts = server._root.path().join("artifacts");
    std::fs::create_dir_all(artifacts.join("blobs")).unwrap();
    std::fs::write(artifacts.join(format!("blobs/{hash}.bin")), body).unwrap();
    let mut manifest = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(artifacts.join("manifest.jsonl"))
        .unwrap();
    writeln!(manifest, "{artifact}").unwrap();
    artifact
}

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

/// One `reb-api mcp` connection at a permission level.
fn at_level(server: &Server, level: &str) -> Mcp {
    Mcp::start_with(vec![
        "mcp".into(),
        "--base-url".into(),
        server.url.clone(),
        "--permission".into(),
        level.into(),
    ])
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

/// A call the projection refused before sending anything: a JSON-RPC error
/// that carries no tool result.
fn refused(answer: &Value) -> bool {
    answer.get("result").is_none()
        && answer["error"]["message"]
            .as_str()
            .is_some_and(|message| message.ends_with("No request was sent"))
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

fn float32_artifact_request(artifact: &Value) -> Value {
    let frames = artifact["byte_size"].as_u64().unwrap() / 4;
    json!({"body": {"protocol_version": 1, "reference": null,
        "input": {"representation": "float32-be", "channels": 1, "frames": frames,
            "source": {"kind": "artifact", "session_id": "1", "artifact_id": artifact["artifact_id"],
                "sha256": artifact["sha256"], "byte_length": artifact["byte_size"]}},
        "tolerances": {"absolute": 0, "relative": 0, "ulps": 0},
        "detail": {"start": 0, "limit": 256}}})
}

#[test]
fn compare_float32_returns_no_bytes_of_a_sensitive_artifact_through_mcp() {
    let server = Server::start();
    let mut mcp = Mcp::start(&server.url, false);
    let secret = b"SYNTHETIC-SECRET-BYTES-0123456!!";
    assert_eq!(secret.len() % 4, 0);
    let words: Vec<String> = secret.chunks(4).map(hex::encode).collect();
    let readable = retained_artifact(&server, "1", "bytecode_buffer", secret);
    let answer = mcp.request(
        "tools/call",
        json!({"name": "compare_float32", "arguments": float32_artifact_request(&readable)}),
    );
    assert_eq!(answer["result"]["isError"], false, "{answer}");
    assert!(
        tool_text(&answer).contains(&words[0]),
        "the non-sensitive control must return its words: {answer}"
    );
    for (index, kind) in [
        "response_body",
        "request_body",
        "request_target",
        "request_headers",
        "response_headers",
        "cookie_list",
        "canvas_data_url",
    ]
    .into_iter()
    .enumerate()
    {
        // Each artifact has its own bytes, so every refusal is checked by content.
        let mut body = secret.to_vec();
        body[0] = b'A' + index as u8;
        let artifact = retained_artifact(&server, &(index + 2).to_string(), kind, &body);
        let answer = mcp.request(
            "tools/call",
            json!({"name": "compare_float32", "arguments": float32_artifact_request(&artifact)}),
        );
        assert_eq!(answer["result"]["isError"], true, "{kind}: {answer}");
        let text = tool_text(&answer);
        assert!(text.contains("sensitive artifacts"), "{kind}: {text}");
        for word in body.chunks(4).map(hex::encode) {
            assert!(!text.contains(&word), "{kind} returned {word}: {text}");
        }
        assert!(!text.contains("SYNTHETIC"), "{kind}: {text}");
    }
}

#[tokio::test]
async fn openapi_mcp_matches_the_live_loopback_api() {
    let spec = specification();
    assert_eq!(spec["x-reb-mcp"]["transport"], "stdio");
    assert_eq!(spec["x-reb-mcp"]["default_tools"], "read_only_eligible");
    assert_eq!(spec["x-reb-mcp"]["binary_inline"], false);
    assert_eq!(spec["x-reb-mcp"]["oversized_json"], "structural_summary");
    assert_eq!(spec["x-reb-mcp"]["summary_string_chars"], 160);
    assert_eq!(spec["x-reb-mcp"]["batching"], false);
    assert_eq!(spec["x-reb-mcp"]["message_limit_bytes"], 33_554_432);
    assert_eq!(
        spec["x-reb-mcp"]["protocols"],
        json!(["2024-11-05", "2025-03-26", "2025-06-18"])
    );
    let server = Server::start();
    let discovery: Value = serde_json::from_slice(
        &Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args(["list", "--json"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let eligible = discovery["operations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|operation| operation["read_only_eligible"] == true)
        .map(|operation| operation["operation_id"].as_str().unwrap().to_owned())
        // Content reads are read-only but list only with --allow-content.
        .filter(|id| {
            !spec["x-reb-mcp"]["content_reads"]["operations"]
                .as_array()
                .unwrap()
                .contains(&json!(id))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        spec["x-reb-mcp"]["content_reads"]["operations"],
        json!([
            "get_artifact_text",
            "search_artifact_text",
            "search_wasm_inspection",
            "run_wasm_function",
            "get_wasm_runs",
            "get_wasm_run_memory",
            "export_requests_har",
            "get_browser_screenshot"
        ])
    );
    let mut mcp = Mcp::start(&server.url, false);
    let listed = mcp.request("tools/list", json!({}));
    let names = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(names, eligible);
    assert!(!names.iter().any(|name| name == "debugger_action"));
    assert!(!names.iter().any(|name| name == "native_console_action"));
    // The saved invocation sites are readable. Resolving runs the analysis
    // worker and changing the set changes the app's next capture, so both
    // stay hidden until --allow-effects.
    assert!(names.iter().any(|name| name == "get_js_invocation_sites"));
    assert!(!names
        .iter()
        .any(|name| name == "resolve_js_invocation_site" || name == "js_invocation_site_action"));

    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap();
    let mut checked = 0u32;
    for name in &names {
        let (method, path, definition) = operation(&spec, name);
        let required = required_parameters(definition);
        if is_binary(definition) {
            let mut arguments = serde_json::Map::new();
            for name in &required {
                arguments.insert(name.clone(), json!("1"));
            }
            let response = mcp.request("tools/call", json!({"name": name, "arguments": arguments}));
            assert_eq!(response["result"]["isError"], true, "{name}");
            assert!(
                tool_text(&response).contains("does not inline binary responses"),
                "{name}: {}",
                tool_text(&response)
            );
            checked += 1;
            continue;
        }
        if !required.is_empty() || definition.get("requestBody").is_some() {
            let response = mcp.request("tools/call", json!({"name": name, "arguments": {}}));
            assert_eq!(response["result"]["isError"], true, "{name}");
            let text = tool_text(&response);
            assert!(
                text.contains("Missing parameter") || text.contains("requires a JSON object body"),
                "{name}: {text}"
            );
            checked += 1;
            continue;
        }
        assert_eq!(method, "get", "{name}");
        assert!(!path.contains('{'), "{name} has an unsubstituted path");
        // A waiting read takes its shortest wait here; only its own elapsed
        // time can differ between the two calls.
        let (arguments, query) = if name == "wait_for_events" {
            (json!({"timeout_ms": 1}), "?timeout_ms=1")
        } else {
            (json!({}), "")
        };
        let response = mcp.request("tools/call", json!({"name": name, "arguments": arguments}));
        assert_eq!(
            response["result"]["isError"],
            false,
            "{name}: {}",
            tool_text(&response)
        );
        let mut body: Value = serde_json::from_str(tool_text(&response)).unwrap();
        let mut direct: Value = client
            .get(format!(
                "{}{}{query}",
                server.url.trim_end_matches('/'),
                path
            ))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        if name == "get_session_context" {
            assert!(direct["allow_effects"].is_null());
            direct["allow_effects"] = json!(false);
            direct["effects_admission"] = json!("read_only_projection");
            assert!(
                direct.get("mcp_admission").is_none(),
                "only MCP adds its admission"
            );
            direct["mcp_admission"] = json!({
                "permission": null, "effects": false, "session_start": false,
                "content_reads": false, "content_omitted": false
            });
        }
        if name == "wait_for_events" {
            assert_eq!(body["wait"]["timed_out"], true);
            body["wait"]["waited_ms"] = direct["wait"]["waited_ms"].clone();
        }
        assert_eq!(body, direct, "{name} MCP body differs from HTTP");
        if body.is_object() && name != "wait_for_events" {
            assert_eq!(response["result"]["structuredContent"], body, "{name}");
        }
        let schema = response_schema(&spec, definition);
        let validator = jsonschema::validator_for(&schema)
            .unwrap_or_else(|error| panic!("{name} schema did not compile: {error}"));
        assert!(
            validator.is_valid(&body),
            "{name} does not match its OpenAPI response schema: {body}"
        );
        checked += 1;
    }
    assert!(checked >= 10, "checked only {checked} tools");

    let before = client
        .get(format!("{}/api/debugger", server.url.trim_end_matches('/')))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let rejected = mcp.request(
        "tools/call",
        json!({"name": "debugger_action", "arguments": {"body": {"action": "pause"}}}),
    );
    assert!(rejected.get("result").is_none(), "{rejected}");
    assert_eq!(rejected["error"]["code"], -32602);
    assert!(
        rejected["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Unknown OpenAPI operationId")
    );
    let after = client
        .get(format!("{}/api/debugger", server.url.trim_end_matches('/')))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(before, after, "rejected MCP action changed debugger state");

    let unknown = mcp.request("tools/call", json!({"name": "not_an_operation"}));
    assert!(unknown.get("result").is_none(), "{unknown}");
    assert_eq!(unknown["error"]["code"], -32602);
    assert!(
        unknown["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Unknown OpenAPI operationId")
    );

    let events = client
        .get(format!("{}/api/events", server.url.trim_end_matches('/')))
        .send()
        .await
        .unwrap();
    assert!(events.status().is_success());
    let etag = events
        .headers()
        .get("etag")
        .expect("events etag")
        .to_str()
        .unwrap()
        .to_owned();
    events.bytes().await.unwrap();
    let conditional = mcp.request(
        "tools/call",
        json!({"name": "get_events", "arguments": {"If-None-Match": etag}}),
    );
    assert_eq!(
        conditional["result"]["isError"],
        false,
        "{}",
        tool_text(&conditional)
    );
    assert_eq!(
        conditional["result"]["structuredContent"]["http_status"],
        304
    );
    assert_eq!(conditional["result"]["structuredContent"]["etag"], etag);
    let conditional_body: Value = serde_json::from_str(tool_text(&conditional)).unwrap();
    assert_eq!(conditional_body, conditional["result"]["structuredContent"]);

    let mut effects = Mcp::start(&server.url, true);
    let expanded = effects.request("tools/list", json!({}));
    let expanded_names = expanded["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(!expanded_names.contains(&"debugger_action"));
    assert!(!expanded_names.contains(&"get_debugger"));
    assert!(!expanded_names.contains(&"get_debugger_source"));
    assert!(expanded_names.contains(&"get_vm_analysis"));
    let health = effects.request("tools/call", json!({"name": "get_health"}));
    assert_eq!(health["result"]["isError"], false);
    assert_eq!(health["result"]["structuredContent"]["status"], "ok");
}

#[test]
fn mcp_stdio_rejects_batches_and_requests_before_initialize() {
    let server = Server::start();
    let mut child = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["mcp", "--base-url", &server.url, "--timeout", "5"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let send = |stdin: &mut ChildStdin, message: &Value| {
        serde_json::to_writer(&mut *stdin, message).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
    };
    let read = |stdout: &mut BufReader<std::process::ChildStdout>| {
        let mut line = String::new();
        let count = stdout.read_line(&mut line).unwrap();
        assert!(count > 0, "MCP server closed stdout");
        serde_json::from_str::<Value>(line.trim()).unwrap()
    };
    send(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
    );
    let early = read(&mut stdout);
    assert_eq!(early["error"]["code"], -32600, "{early}");
    assert!(
        early["error"]["message"]
            .as_str()
            .unwrap()
            .contains("No request was sent")
    );
    send(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "id": "ping-1", "method": "ping"}),
    );
    let ping = read(&mut stdout);
    assert_eq!(ping["id"], "ping-1");
    assert!(ping.get("result").is_some(), "{ping}");
    send(
        &mut stdin,
        &json!([{"jsonrpc": "2.0", "id": 2, "method": "tools/list"}]),
    );
    let batch = read(&mut stdout);
    assert_eq!(batch["id"], Value::Null);
    assert_eq!(batch["error"]["code"], -32600, "{batch}");
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "initialize",
            "params": {"protocolVersion": "2025-06-18"}
        }),
    );
    let initialized = read(&mut stdout);
    assert_eq!(initialized["result"]["protocolVersion"], "2025-06-18");
    send(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    );
    send(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list"}),
    );
    let listed = read(&mut stdout);
    assert!(listed["result"]["tools"].as_array().unwrap().len() >= 10);
    send(
        &mut stdin,
        &json!({"jsonrpc": "2.0", "id": 5, "method": "initialize"}),
    );
    let duplicate = read(&mut stdout);
    assert_eq!(duplicate["error"]["code"], -32600, "{duplicate}");
    drop(stdin);
    let _ = child.wait();
}

#[test]
fn mcp_rejects_a_non_loopback_root_before_stdio() {
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["mcp", "--base-url", "https://example.test:443"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty(), "stdio started before rejection");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("loopback"), "{stderr}");
    assert!(!stderr.contains("example.test"), "{stderr}");
}

fn mcp_output(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn assert_mcp_stopped(output: &std::process::Output, stderr_needle: &str) {
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        output.stdout.is_empty(),
        "stdout was not empty: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(stderr_needle), "{stderr}");
    assert!(
        stderr.contains("No tools were advertised")
            || stderr.contains("No other session")
            || stderr.contains("No tool request was sent"),
        "{stderr}"
    );
}

fn serve_http(status: &str, body: &[u8]) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let body = body.to_vec();
    let status = status.to_string();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut buf = [0_u8; 4096];
        let _ = stream.read(&mut buf);
        let header = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(&body);
    });
    format!("http://{address}")
}

fn closed_loopback() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    format!("http://127.0.0.1:{port}")
}

#[test]
fn mcp_help_names_explicit_endpoint_sources_and_effects_flag() {
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["mcp", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    for text in [
        "--session-dir",
        "--endpoint-file",
        "--base-url",
        "--allow-effects",
        "not authorization",
        "newer session",
    ] {
        assert!(stdout.contains(text), "{text}\n{stdout}");
    }
    // The --allow-content help names every content read the spec lists, and
    // the HTTP guide's ask row says which effectful operations it leaves out.
    // Both still named only the two text reads after the Wasm runs joined.
    let spec = specification();
    let flat = stdout.split_whitespace().collect::<Vec<_>>().join(" ");
    for operation in spec["x-reb-mcp"]["content_reads"]["operations"]
        .as_array()
        .unwrap()
    {
        let name = operation.as_str().unwrap();
        assert!(
            flat.contains(name),
            "--allow-content help omits {name}\n{stdout}"
        );
    }
    let guide = std::fs::read_to_string(repo_path("protocol/http-api.md")).unwrap();
    let ask = guide
        .lines()
        .find(|line| line.starts_with("| `ask` |"))
        .expect("the permission table has an ask row");
    assert!(ask.contains("run_wasm_function"), "{ask}");
}

#[test]
fn mcp_refuses_a_dead_or_unhealthy_endpoint_before_stdio() {
    let dead = mcp_output(&["mcp", "--base-url", &closed_loopback(), "--timeout", "2"]);
    assert_mcp_stopped(&dead, "/api/health");
    assert!(
        !String::from_utf8_lossy(&dead.stderr).contains("SECRET_EVIDENCE_PATH"),
        "{}",
        String::from_utf8_lossy(&dead.stderr)
    );

    let secret = br#"{"status":"degraded","store":"SECRET_EVIDENCE_PATH"}"#;
    let degraded = serve_http("200 OK", secret);
    let output = mcp_output(&["mcp", "--base-url", &degraded, "--timeout", "2"]);
    assert_mcp_stopped(&output, "did not report status ok");
    assert!(
        !output
            .stderr
            .windows(secret.len())
            .any(|window| window == secret)
    );

    let denied = serve_http("500 Internal Server Error", secret);
    let output = mcp_output(&["mcp", "--base-url", &denied, "--timeout", "2"]);
    assert_mcp_stopped(&output, "HTTP 500");
    assert!(
        !output
            .stderr
            .windows(secret.len())
            .any(|window| window == secret)
    );

    let mut oversized = br#"{"status":"ok","store":"SECRET_EVIDENCE_PATH","pad":""#.to_vec();
    oversized.extend(std::iter::repeat_n(b'x', 70_000));
    oversized.extend(br#""}"#);
    let huge = serve_http("200 OK", &oversized);
    let output = mcp_output(&["mcp", "--base-url", &huge, "--timeout", "2"]);
    assert_mcp_stopped(&output, "64 KiB");
    assert!(
        !String::from_utf8_lossy(&output.stderr).contains("SECRET_EVIDENCE_PATH"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let healthy = serve_http(
        "200 OK",
        br#"{"status":"ok","store":"SECRET_EVIDENCE_PATH"}"#,
    );
    let output = mcp_output(&["mcp", "--base-url", &healthy, "--timeout", "2"]);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "health body reached stdout");
    assert!(
        !String::from_utf8_lossy(&output.stderr).contains("SECRET_EVIDENCE_PATH"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn mcp_session_dir_uses_the_selected_directory_only() {
    let server = Server::start();
    let root = tempfile::tempdir().unwrap();
    let selected = root.path().join("42");
    let newer = root.path().join("100");
    std::fs::create_dir(&selected).unwrap();
    std::fs::create_dir(&newer).unwrap();
    let _selected = publish(&selected.join("research-ui.endpoint"), &server.url);
    let _newer = publish(&newer.join("research-ui.endpoint"), &closed_loopback());
    let mut mcp = Mcp::start_with(
        [
            "mcp".to_owned(),
            "--session-dir".to_owned(),
            selected.to_string_lossy().into_owned(),
            "--timeout".to_owned(),
            "15".to_owned(),
        ]
        .to_vec(),
    );
    let listed = mcp.request("tools/list", json!({}));
    let names = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(names.contains(&"get_health"));
    assert!(!names.contains(&"debugger_action"));
    let health = mcp.request("tools/call", json!({"name": "get_health", "arguments": {}}));
    assert_eq!(health["result"]["isError"], false, "{health}");
    assert_eq!(health["result"]["structuredContent"]["status"], "ok");

    let missing = root.path().join("7");
    std::fs::create_dir(&missing).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["mcp", "--session-dir"])
        .arg(&missing)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_mcp_stopped(&output, "research-ui.endpoint");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no newer session"), "{stderr}");

    let handshake = root.path().join("handshake");
    std::fs::write(&handshake, format!("{}/?native=1\n", server.url)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["mcp", "--endpoint-file"])
        .arg(&handshake)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("loopback"), "{stderr}");
    assert!(!stderr.contains("native=1"), "{stderr}");
}

#[test]
fn reb_api_mcp_wrapper_selects_one_session_and_can_pass_effects() {
    let check = repo_path("tools/check-reb-api-mcp.sh");
    let output = Command::new(&check).output().expect("wrapper check");
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let server = Server::start();
    let root = tempfile::tempdir().unwrap();
    let endpoint = root.path().join("research-ui.endpoint");
    let _published = publish(&endpoint, &server.url);
    let mut command = Command::new(repo_path("scripts/reb-api-mcp.sh"));
    command
        .args(["--endpoint-file"])
        .arg(&endpoint)
        .args(["--timeout", "15"])
        .env("REB_API", env!("CARGO_BIN_EXE_reb-api"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut mcp = Mcp::from_command(&mut command);
    let listed = mcp.request("tools/list", json!({}));
    let names = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(names.contains(&"get_health"), "{names:?}");
    assert!(!names.contains(&"debugger_action"), "{names:?}");
    drop(mcp);

    let dead = root.path().join("dead.endpoint");
    let _dead = publish(&dead, &closed_loopback());
    let run = |endpoint: &std::path::Path| {
        Command::new(repo_path("scripts/reb-api-mcp.sh"))
            .args(["--endpoint-file"])
            .arg(endpoint)
            .args(["--timeout", "2"])
            .env("REB_API", env!("CARGO_BIN_EXE_reb-api"))
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let output = run(&dead);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("No tool request was sent"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // A killed backend's file still names a port that may now be another
    // backend's. Without its publisher it is refused before any request.
    let stale = root.path().join("stale.endpoint");
    std::fs::write(&stale, format!("{}\n", server.url)).unwrap();
    let output = run(&stale);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("is stale"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Publishes `url` at `path` as a running backend does. The file has a live
/// publisher until the returned value drops.
fn publish(path: &std::path::Path, url: &str) -> origin_trace_backend::PublishedEndpoint {
    let address = url.trim_start_matches("http://").parse().unwrap();
    origin_trace_backend::PublishedEndpoint::new(Some(path), address).unwrap()
}

fn repo_path(relative: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative)
}

struct LiveApi {
    url: String,
    addr: std::net::SocketAddr,
    health: std::sync::Arc<std::sync::Mutex<Value>>,
    paths: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl LiveApi {
    fn start() -> Self {
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        };
        // Blocking accept. A nonblocking listener made accepted sockets inherit
        // O_NONBLOCK on macOS, and a read timeout then surfaced as WouldBlock.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(false).unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}");
        let health = Arc::new(Mutex::new(json!({
            "status": "ok", "instance_id": "1:100", "capture_mode": "live", "broker_connected": true
        })));
        let paths = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (worker_health, worker_paths, worker_stop) =
            (health.clone(), paths.clone(), stop.clone());
        let worker = std::thread::spawn(move || {
            while !worker_stop.load(Ordering::SeqCst) {
                let (mut stream, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                if worker_stop.load(Ordering::SeqCst) {
                    break;
                }
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                if serve_live_request(&mut stream, &worker_health, &worker_paths).is_err() {
                    continue;
                }
            }
        });
        Self {
            url,
            addr,
            health,
            paths,
            stop,
            worker: Some(worker),
        }
    }
}
fn serve_live_request(
    stream: &mut std::net::TcpStream,
    health: &std::sync::Mutex<Value>,
    paths: &std::sync::Mutex<Vec<String>>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(());
    }
    let Some(path) = line
        .split_whitespace()
        .nth(1)
        .map(|path| path.split('?').next().unwrap_or(path).to_owned())
    else {
        return Ok(());
    };
    loop {
        line.clear();
        let read = reader.read_line(&mut line)?;
        if read == 0 || line == "\r\n" || line == "\n" {
            break;
        }
    }
    paths.lock().unwrap().push(path.clone());
    let body = if path == "/api/health" {
        health.lock().unwrap().clone()
    } else if path == "/api/session/context" {
        fixture_session_context(&health.lock().unwrap())
    } else {
        json!({"events": []})
    };
    let bytes = serde_json::to_vec(&body).unwrap();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    )?;
    stream.write_all(&bytes)
}
fn fixture_session_context(health: &Value) -> Value {
    let capture = health["capture_mode"].as_str().unwrap_or("unknown");
    let broker = health["broker_connected"].as_bool() == Some(true);
    let admission = if capture == "live" && broker {
        "ready"
    } else if capture == "live" {
        "native_capture_unavailable"
    } else if capture == "idle" {
        "idle"
    } else {
        "not_live_capture"
    };
    json!({
        "protocol_version": 1,
        "instance_id": health["instance_id"],
        "endpoint": "http://127.0.0.1:9",
        "capture_mode": capture,
        "debugger_state": "unavailable",
        "broker_connected": broker,
        "live_admission": admission,
        "generation": 0,
        "debugger_protocol_version": 1,
        "target_document_epoch": 0,
        "capture_epoch": 0,
        "target": null,
        "wasm_scripts": [],
        "wasm_scripts_omitted": 0,
        "wasm_artifacts": {"items": [], "window_truncated": false, "items_omitted": 0,
            "scope": "store", "scan_end": "0", "store_end": "0"},
        "debugger_etag": "\"debugger-0\"",
        "allow_effects": null,
        "effects_admission": "caller_specific_unknown",
        "limits": {
            "items_per_inventory": 16,
            "url_policy": "origin_or_wasm_label",
            "title_policy": "omitted",
            "artifact_linkage": "not_inferred"
        },
        "consistency": "independent_debugger_snapshot_and_manifest_tail"
    })
}
impl Drop for LiveApi {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        // Unblock a blocking accept without inheriting nonblocking mode.
        let _ = std::net::TcpStream::connect_timeout(&self.addr, Duration::from_secs(2));
        let result = self.worker.take().unwrap().join();
        // Keep a worker failure visible, but never abort while reporting the
        // original test assertion through an additional destructor panic.
        if !std::thread::panicking() {
            result.expect("live API fixture worker panicked");
        }
    }
}

#[test]
fn canonical_wrapper_reconnects_without_retargeting_pending_tools() {
    let first = LiveApi::start();
    let second = LiveApi::start();
    let home = tempfile::tempdir().unwrap();
    let canonical = home.path().join(".config/origin-trace/reb-api.endpoint");
    let mut _published = publish(&canonical, &first.url);
    let start = || {
        let mut command = Command::new(repo_path("scripts/reb-api-mcp.sh"));
        command
            .args(["--allow-effects", "--timeout", "2"])
            .env("HOME", home.path())
            .env("REB_API", env!("CARGO_BIN_EXE_reb-api"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Mcp::from_command(&mut command)
    };
    let mut mcp = start();
    assert_eq!(first.paths.lock().unwrap().as_slice(), ["/api/health"]);
    let override_attempt = mcp.request(
        "tools/call",
        json!({"name": "get_health", "arguments": {"x-reb-expected-instance": "0:0"}}),
    );
    assert_eq!(override_attempt["result"]["isError"], true);
    assert_eq!(
        first.paths.lock().unwrap().as_slice(),
        ["/api/health"],
        "tool arguments overrode the transport precondition"
    );
    _published = publish(&canonical, &second.url);
    let changed = mcp.request(
        "tools/call",
        json!({"name": "capture_action", "arguments": {"body": {"action": "stop"}}}),
    );
    assert_eq!(changed["result"]["isError"], true, "{changed}");
    assert!(tool_text(&changed).contains("Reconnect"), "{changed}");
    assert!(second.paths.lock().unwrap().is_empty());
    // A retired connection exits after its refusal, so the client sees the
    // disconnect instead of a live server that refuses every call.
    assert_eq!(mcp.exit_code(), Some(3), "retired connection kept serving");
    drop(mcp);
    assert_eq!(
        first.paths.lock().unwrap().len(),
        1,
        "old backend received an action"
    );
    // A non-tool request is refused as a JSON-RPC error before the exit.
    for method in ["tools/list", "initialize"] {
        _published = publish(&canonical, &first.url);
        let mut listing = start();
        _published = publish(&canonical, &second.url);
        let rejected = listing.request(method, json!({}));
        assert_eq!(rejected["error"]["code"], -32000, "{rejected}");
        assert!(rejected.get("result").is_none(), "{rejected}");
        assert_eq!(listing.exit_code(), Some(3), "{method}");
    }
    assert!(second.paths.lock().unwrap().is_empty());
    assert!(
        first
            .paths
            .lock()
            .unwrap()
            .iter()
            .all(|path| path == "/api/health"),
        "old backend received an action"
    );
    _published = publish(&canonical, &second.url);
    let mut reconnected = start();
    let healthy = reconnected.request("tools/call", json!({"name": "get_health"}));
    assert_eq!(healthy["result"]["isError"], false, "{healthy}");
    assert_eq!(
        second.paths.lock().unwrap().len(),
        3,
        "reconnect, preflight and call use new endpoint"
    );
    *second.health.lock().unwrap() = json!({"status": "ok", "instance_id": "1:100", "capture_mode": "idle", "broker_connected": true, "store": "PRIVATE_PATH"});
    let idle = reconnected.request("tools/call", json!({"name": "get_events"}));
    assert_eq!(idle["result"]["isError"], true, "{idle}");
    assert_eq!(idle["result"]["structuredContent"]["code"], "idle_backend");
    for expected in [
        &second.url,
        "code=idle_backend",
        "capture_mode=idle",
        "broker_connected=true",
    ] {
        assert!(tool_text(&idle).contains(expected), "{idle}");
    }
    assert!(!tool_text(&idle).contains("PRIVATE_PATH"));
    assert!(
        second
            .paths
            .lock()
            .unwrap()
            .iter()
            .all(|path| path == "/api/health")
    );
    let context = reconnected.request("tools/call", json!({"name": "get_session_context"}));
    assert_eq!(context["result"]["isError"], false, "{context}");
    assert_eq!(
        context["result"]["structuredContent"]["live_admission"],
        "idle"
    );
    assert_eq!(
        context["result"]["structuredContent"]["capture_mode"],
        "idle"
    );
    assert_eq!(
        context["result"]["structuredContent"]["endpoint"],
        second.url
    );
    assert!(
        context["result"]["structuredContent"]["wasm_scripts"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        context["result"]["structuredContent"]["wasm_artifacts"]["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        second
            .paths
            .lock()
            .unwrap()
            .iter()
            .filter(|path| path.as_str() == "/api/session/context")
            .count(),
        1
    );
    *second.health.lock().unwrap() = json!({"status": "ok", "instance_id": "1:100", "capture_mode": "live", "broker_connected": false});
    let unattached = reconnected.request("tools/call", json!({"name": "get_events"}));
    assert_eq!(
        unattached["result"]["structuredContent"]["code"], "native_capture_unavailable",
        "{unattached}"
    );
    assert!(tool_text(&unattached).contains("broker_connected=false"));
    let before_replacement = second.paths.lock().unwrap().len();
    *second.health.lock().unwrap() = json!({"status": "ok", "capture_mode": "live", "broker_connected": true, "instance_id": "2:200"});
    let replacement = reconnected.request("tools/call", json!({"name": "get_events"}));
    assert_eq!(replacement["result"]["isError"], true, "{replacement}");
    assert!(tool_text(&replacement).contains("backend instance changed"));
    assert_eq!(
        second.paths.lock().unwrap().len(),
        before_replacement + 1,
        "instance mismatch retired the connection before dispatch"
    );
    assert_eq!(
        second.paths.lock().unwrap().last().map(String::as_str),
        Some("/api/health")
    );
    assert_eq!(
        reconnected.exit_code(),
        Some(3),
        "replaced instance kept serving"
    );
    assert_eq!(second.paths.lock().unwrap().len(), before_replacement + 1);
    let mut invalidated = start();
    drop(_published);
    std::fs::write(&canonical, "https://example.test/secret").unwrap();
    let invalid = invalidated.request("tools/call", json!({"name": "get_health"}));
    assert_eq!(invalid["result"]["isError"], true);
    assert!(!tool_text(&invalid).contains("example.test"));
    assert_eq!(invalidated.exit_code(), Some(3));
}

#[test]
fn live_requirement_rejects_idle_unknown_and_disconnected_health_without_leaks() {
    // Live means a live-mode backend with its native event broker connected.
    for (capture, broker, accepted) in [
        ("live", json!(true), true),
        ("idle", json!(true), false),
        ("demo", json!(true), false),
        ("live", json!(false), false),
        ("live", json!("PRIVATE_STATE"), false),
        ("live", Value::Null, false),
        ("PRIVATE_MODE", json!(true), false),
    ] {
        let health = serde_json::to_vec(&json!({"status": "ok", "instance_id": "1:100", "capture_mode": capture, "broker_connected": broker, "debugger_state": "running", "store": "PRIVATE_PATH"})).unwrap();
        let url = serve_http("200 OK", &health);
        let output = mcp_output(&[
            "mcp",
            "--base-url",
            &url,
            "--require-live",
            "--timeout",
            "2",
        ]);
        assert_eq!(
            output.status.success(),
            accepted,
            "{capture} {broker}: {output:?}"
        );
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stderr.contains("PRIVATE_"), "{stderr}");
        if !accepted {
            assert!(stderr.contains(&url), "{stderr}");
            assert!(stderr.contains("capture_mode="), "{stderr}");
            assert!(stderr.contains("broker_connected="), "{stderr}");
            let code = if capture == "idle" {
                "code=idle_backend"
            } else if capture == "live" {
                "code=native_capture_unavailable"
            } else {
                "code=state_conflict"
            };
            assert!(stderr.contains(code), "{stderr}");
        }
    }
}

#[test]
fn idle_backend_cannot_publish_the_active_live_endpoint() {
    let root = tempfile::tempdir().unwrap();
    let endpoint = root.path().join("active.endpoint");
    let output = Command::new(env!("CARGO_BIN_EXE_origin-trace-backend"))
        .arg("--active-endpoint-file")
        .arg(&endpoint)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(!endpoint.exists());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--socket"));
}

#[test]
fn backend_replacement_after_health_cannot_receive_an_old_instances_action() {
    // Exercise the actual backend, not a model of the precondition: its port is
    // reused after MCP health succeeds and before the client dispatches a tool.
    let first = Server::start();
    let url = first.url.clone();
    let port = url::Url::parse(&url).unwrap().port().unwrap();
    let mut mcp = Mcp::start(&url, true);
    drop(first);
    let second = Server::start_on(port);
    assert_eq!(second.url, url);
    let rejected = mcp.request(
        "tools/call",
        json!({
            "name": "capture_action", "arguments": {"body": {"action": "stop"}}
        }),
    );
    assert_eq!(rejected["result"]["isError"], true, "{rejected}");
    let error: Value = serde_json::from_str(tool_text(&rejected)).unwrap();
    assert_eq!(error["http_status"], 409, "{error}");
    assert_eq!(error["code"], "state_conflict", "{error}");
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("No operation was dispatched")
    );
    let mut reconnected = Mcp::start(&url, true);
    let health = reconnected.request("tools/call", json!({"name": "get_health"}));
    assert_eq!(health["result"]["isError"], false, "{health}");
}

#[tokio::test]
async fn instance_precondition_rejects_duplicate_headers_before_body_dispatch() {
    let server = Server::start();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let health: Value = client
        .get(format!("{}/api/health", server.url))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = health["instance_id"].as_str().unwrap();
    for headers in [vec![id, id], vec![id, "0:0"], vec!["not-an-instance"]] {
        let mut request = client.post(format!("{}/api/capture/actions", server.url));
        for value in headers {
            request = request.header("x-reb-expected-instance", value);
        }
        let response = request.body("not json").send().await.unwrap();
        assert_eq!(response.status().as_u16(), 409);
        let error: Value = response.json().await.unwrap();
        assert_eq!(error["code"], "state_conflict");
    }
}

#[test]
fn live_backend_publishes_the_canonical_alias_without_idle_takeover() {
    let root = tempfile::tempdir().unwrap();
    let canonical = root.path().join("canonical.endpoint");
    let live = Server::start_config(0, Some(&canonical), None);
    assert_eq!(
        std::fs::read_to_string(&canonical).unwrap().trim(),
        live.url
    );
    let _idle = Server::start();
    assert_eq!(
        std::fs::read_to_string(&canonical).unwrap().trim(),
        live.url
    );
}

#[test]
fn session_context_reports_actual_mcp_admission_and_action_guidance() {
    let server = Server::start();
    for allow_effects in [false, true] {
        let mut mcp = Mcp::start(&server.url, allow_effects);
        let response = mcp.request("tools/call", json!({"name":"get_session_context"}));
        let context = &response["result"]["structuredContent"];
        assert_eq!(response["result"]["isError"], false);
        assert_eq!(context["allow_effects"], allow_effects);
        assert_eq!(context["endpoint"], server.url);
        assert_eq!(context["capture_mode"], "idle");
        assert_eq!(context["live_admission"], "idle");
        assert!(context["wasm_scripts"].as_array().unwrap().is_empty());
        assert!(
            context["wasm_artifacts"]["items"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let health = mcp.request("tools/call", json!({"name":"get_health"}));
        assert_eq!(
            context["instance_id"],
            health["result"]["structuredContent"]["instance_id"]
        );
        let spec = specification();
        let (_, _, definition) = operation(&spec, "get_session_context");
        assert!(
            jsonschema::validator_for(&response_schema(&spec, definition))
                .unwrap()
                .is_valid(context)
        );
        assert!(tool_text(&response).len() < 8192);
        if !allow_effects {
            continue;
        }
        {
            let (name, valid) = ("capture_action", "stop");
            let response = mcp.request("tools/call", json!({"name":name,"arguments":{"body":{}}}));
            assert_eq!(response["result"]["isError"], true);
            let error = &response["result"]["structuredContent"];
            assert_eq!(error["code"], "invalid_request");
            assert!(
                error["details"]["allowed_actions"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(valid))
            );
            assert_eq!(error["details"]["missing_fields"], json!(["action"]));
            let response = mcp.request(
                "tools/call",
                json!({"name":name,"arguments":{"body":{"action":valid}}}),
            );
            assert_eq!(response["result"]["isError"], true);
            let error: Value = serde_json::from_str(tool_text(&response)).unwrap();
            assert_eq!(error["code"], "idle_backend");
        }
    }
}

origin_trace_backend::javascript_worker_test_entry!();

fn tool_names(response: &Value) -> Vec<String> {
    response["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

/// A stand-in for run-live-session.sh: it runs the real backend in live mode
/// with the same ready line, TERM cleanup and capture labels, records the
/// switches it was given, and copies the invocation site file it was asked to
/// arm. A stand-in browser records how it was invoked and, like a connected
/// capture browser, adds a native record to the session's store.
#[cfg(unix)]
struct AgentFixture {
    root: tempfile::TempDir,
    home: std::path::PathBuf,
    sessions: std::path::PathBuf,
    socket: std::path::PathBuf,
    record: std::path::PathBuf,
    _broker: std::os::unix::net::UnixListener,
}

#[cfg(unix)]
impl AgentFixture {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let sessions = root.path().join("sessions");
        std::fs::create_dir_all(&home).unwrap();
        let socket = root.path().join("broker.sock");
        let broker = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let record = root.path().join("brave-args");
        let brave = root.path().join("brave.sh");
        let event = r#"{"protocol_version":3,"session_id":"1","sequence_number":"1","monotonic_time_ns":"1","navigation_id":"1","frame_id":"1","artifact_id":"0","request_id":"1","process_id":7,"category":"network","type":"request_started","payload_encoding":"hex","payload":"","payload_size":0}"#;
        std::fs::write(
            &brave,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{record}'\nfor arg; do case $arg in --user-data-dir=*) profile=${{arg#--user-data-dir=}};; esac; done\nprintf '%s\\n' '{event}' >> \"$(dirname \"$profile\")/events.jsonl\"\n",
                record = record.display()
            ),
        )
        .unwrap();
        let launcher = root.path().join("launcher.sh");
        std::fs::write(
            &launcher,
            format!(
                r#"#!/bin/bash
set -euo pipefail
mkdir -p "$REB_LIVE_SESSION_ROOT"
dir="$REB_LIVE_SESSION_ROOT/$((4242 + $(ls "$REB_LIVE_SESSION_ROOT" | wc -l)))"
mkdir -p "$dir/profile" "$dir/artifacts"
printf '%s\n' "$REB_NATIVE_WASM_DISPATCH $REB_CAPTURE_CATEGORY_MASK $REB_USE_SYSTEM_KEYCHAIN $REB_CONSOLE_DOCUMENT_START $REB_CAPTURE_REQUEST_CONTENT ${{REB_NATIVE_JS_INVOCATION_SITES-unset}} ${{REB_NATIVE_JS_INVOCATION_DIGESTS-unset}}" > "$dir/options"
printf '%s\n' "${{REB_NATIVE_JS_INVOCATION_IF_SUPPORTED-unset}} ${{REB_JS_INVOCATION_SITE_STORE-unset}}" > "$dir/site-store"
printf '%s\n' "${{REB_NATIVE_JS_INVOCATION_LIVE-unset}}" > "$dir/live"
printf '%s\n' "${{REB_NATIVE_REQUEST_STACKS-unset}} ${{REB_NATIVE_REQUEST_STACKS_IF_SUPPORTED-unset}} ${{REB_NATIVE_PROMISE_STACKS-unset}}" > "$dir/stacks"
printf '%s\n' "${{REB_RESEARCH_PROFILE_ROOT-unset}} ${{REB_FRESH_PROFILE-unset}} ${{REB_CAPTURE_DURATION_SECONDS-unset}} ${{REB_NATIVE_QUIET_MODE-unset}} ${{REB_CAPTURE_CANVAS_IMAGES-unset}} ${{REB_CAPTURE_BROWSER_INTERNAL-unset}} ${{REB_CAPTURE_EXTENSION_TRAFFIC-unset}} ${{REB_NATIVE_DEBUGGER-unset}}" > "$dir/session"
labels=()
if [[ -n "${{REB_NATIVE_JS_INVOCATION_SITES-}}" ]]; then
  cp "$REB_NATIVE_JS_INVOCATION_SITES" "$dir/sites"
  labels+=(--js-invocation-session-sites "$REB_NATIVE_JS_INVOCATION_SITES" --js-invocation-session-state armed)
  [[ "$REB_NATIVE_JS_INVOCATION_DIGESTS" == 1 ]] && labels+=(--js-invocation-session-digests)
  # The real launcher's following session, for a Brave that follows revisions.
  if [[ "${{REB_NATIVE_JS_INVOCATION_LIVE-0}}" == 1 ]]; then
    printf '0\n' > "$dir/generation"
    labels+=(--js-invocation-session-generation "$dir/generation")
  fi
fi
# The real launcher's labels.
[[ "$REB_CAPTURE_REQUEST_CONTENT" == 1 ]] && labels+=(--session-request-content)
[[ "$REB_CONSOLE_DOCUMENT_START" == 1 ]] && labels+=(--session-document-start)
[[ "${{REB_NATIVE_REQUEST_STACKS-0}}" == 1 ]] && labels+=(--session-request-stacks)
ln -s "test-host-$$" "$dir/profile/SingletonLock"
# The stand-in broker holds its event store guard for its life, as the real
# broker does; the backend reads that lock as the broker running.
guard="$dir/events.jsonl.reb-lock-v1"
printf 'REB_EVIDENCE_GUARD_V1\n' > "$guard"
chmod 600 "$guard"
python3 -I -c 'import fcntl, os, sys, time
fd = os.open(sys.argv[1], os.O_RDONLY)
fcntl.flock(fd, fcntl.LOCK_EX)
open(sys.argv[2], "w").close()
time.sleep(3600)' "$guard" "$dir/broker.ready" &
broker=$!
echo "$broker" > "$dir/broker.pid"
for _ in $(seq 1 400); do [[ -e "$dir/broker.ready" ]] && break; sleep 0.05; done
"{backend}" --port 0 --endpoint-file "$dir/research-ui.endpoint" \
  --active-endpoint-file "$REB_ACTIVE_ENDPOINT_FILE" \
  --store "$dir/events.jsonl" --trace-store "$dir/trace.jsonl" \
  --signal-store "$dir/signals.jsonl" --artifacts "$dir/artifacts" \
  --api-collection "$dir/c.json" --local-analyst "$dir/a.json" \
  --js-invocation-site-store "$REB_JS_INVOCATION_SITE_STORE" \
  --socket "$TEST_BROKER_SOCKET" --brave-binary "$REB_BRAVE_BINARY" \
  --brave-profile "$dir/profile" --launcher-pid "$$" ${{labels[@]+"${{labels[@]}}"}} >/dev/null 2>&1 &
backend=$!
trap 'kill "$broker" 2>/dev/null || true; wait "$broker" 2>/dev/null || true; kill "$backend" 2>/dev/null; wait "$backend" 2>/dev/null; echo ended > "$dir/ended"; exit 0' TERM
for _ in $(seq 1 400); do [[ -s "$dir/research-ui.endpoint" ]] && break; sleep 0.05; done
echo "Origin Trace live session $(basename "$dir")"
# A test that fails before it ends this session removes the root without
# stopping it. The backend waits on this launcher, so stop it here instead of
# leaving both running.
while kill -0 "$backend" 2>/dev/null && [[ -d "$dir" ]]; do sleep 0.2; done
if [[ ! -d "$dir" ]]; then
  kill "$broker" "$backend" 2>/dev/null || true
  exit 0
fi
wait "$backend"
"#,
                backend = env!("CARGO_BIN_EXE_origin-trace-backend")
            ),
        )
        .unwrap();
        for script in [&brave, &launcher] {
            std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self {
            home,
            sessions,
            socket,
            record,
            _broker: broker,
            root,
        }
    }

    /// `reb-api mcp` that may start sessions, run from a shell whose
    /// environment carries every capture switch the packaged app sets. None
    /// of them may reach an agent session.
    fn mcp(&self) -> Mcp {
        self.mcp_with(&["--allow-effects", "--allow-session-start"])
    }

    fn mcp_with(&self, admission: &[&str]) -> Mcp {
        let mut command = Command::new(env!("CARGO_BIN_EXE_reb-api"));
        command
            .arg("mcp")
            .args(admission)
            .args(["--require-live", "--timeout", "15"])
            .env("HOME", &self.home)
            .env(
                "REB_LIVE_SESSION_SCRIPT",
                self.root.path().join("launcher.sh"),
            )
            .env("REB_LIVE_SESSION_ROOT", &self.sessions)
            .env("REB_BRAVE_BINARY", self.root.path().join("brave.sh"))
            .env("REB_CONSOLE_DOCUMENT_START", "1")
            .env("REB_CAPTURE_REQUEST_CONTENT", "1")
            .env(
                "REB_NATIVE_JS_INVOCATION_SITES",
                self.root.path().join("sites.json"),
            )
            .env("REB_NATIVE_JS_INVOCATION_DIGESTS", "1")
            .env("REB_NATIVE_JS_INVOCATION_IF_SUPPORTED", "1")
            .env("REB_NATIVE_REQUEST_STACKS", "1")
            .env("REB_NATIVE_REQUEST_STACKS_IF_SUPPORTED", "1")
            .env("REB_NATIVE_PROMISE_STACKS", "1")
            .env("REB_CAPTURE_DURATION_SECONDS", "60")
            .env(
                "REB_RESEARCH_PROFILE_ROOT",
                self.root.path().join("app-profiles"),
            )
            .env("REB_FRESH_PROFILE", "1")
            // Only a session that names the pausing debugger turns it on.
            .env("REB_NATIVE_DEBUGGER", "1")
            .env("REB_CAPTURE_BROWSER_INTERNAL", "1")
            .env("REB_CAPTURE_EXTENSION_TRAFFIC", "1")
            .env(
                "REB_JS_INVOCATION_SITE_STORE",
                self.root.path().join("app-sites.json"),
            )
            .env("TEST_BROKER_SOCKET", &self.socket)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        Mcp::from_command(&mut command)
    }

    fn session(&self, id: &str) -> std::path::PathBuf {
        self.sessions.join(id)
    }

    fn agent_sessions(&self) -> std::path::PathBuf {
        self.home.join(".config/origin-trace/agent-sessions")
    }

    fn wait_ended(&self, id: &str) {
        let path = self.session(id).join("ended");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !path.exists() {
            assert!(
                Instant::now() < deadline,
                "the launcher was not asked to stop"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Browser use end to end on a session this connection started: the
/// browser tools are listed at full, page text is never a model parameter,
/// an action reports where its evidence starts and get_events reads what
/// was stored after it, and what needs Accessibility or Screen Recording is
/// refused by name rather than half done.
#[cfg(unix)]
#[test]
fn an_agent_drives_its_browser_and_reads_what_each_action_caused() {
    let fixture = AgentFixture::new();
    let mut mcp = fixture.mcp_with(&["--permission", "full"]);
    let listed = mcp.request("tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    let tool = |name: &str| {
        tools
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap_or_else(|| panic!("{name} is listed at full"))
    };
    for name in [
        "get_browser_tabs",
        "get_browser_snapshot",
        "get_browser_screenshot",
        "browser_action",
    ] {
        assert_eq!(tool(name)["annotations"]["readOnlyHint"], false, "{name}");
    }
    let snapshot = &tool("get_browser_snapshot")["inputSchema"]["properties"];
    assert!(snapshot.get("page_text").is_none() && snapshot.get("limit").is_some());
    let started = mcp.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {"timeout_seconds": 30}}),
    );
    assert_eq!(
        started["result"]["isError"],
        false,
        "{}",
        tool_text(&started)
    );
    let opened = mcp.request(
        "tools/call",
        json!({"name": "browser_action", "arguments": {"body": {
            "action": "new_tab", "url": "https://example.test/next"
        }}}),
    );
    assert_eq!(opened["result"]["isError"], false, "{}", tool_text(&opened));
    let opened = &opened["result"]["structuredContent"];
    assert_eq!(opened["capture_observed"], true);
    let after = opened["events_after"].as_str().unwrap();
    let caused = mcp.request(
        "tools/call",
        json!({"name": "get_events", "arguments": {"after": after}}),
    );
    assert_eq!(caused["result"]["isError"], false, "{}", tool_text(&caused));
    assert_eq!(
        caused["result"]["structuredContent"]["events"]
            .as_array()
            .unwrap()
            .len(),
        1,
        "the new tab's one stored record"
    );
    let waited = mcp.request(
        "tools/call",
        json!({"name": "browser_action", "arguments": {"body": {
            "action": "wait", "quiet_ms": 100, "timeout_ms": 3000
        }}}),
    );
    assert_eq!(waited["result"]["isError"], false, "{}", tool_text(&waited));
    assert_eq!(waited["result"]["structuredContent"]["settled"], true);
    // No snapshot was taken, so a ref is stale before any Accessibility
    // check: the model is told to snapshot again, not to restart.
    let stale = mcp.request(
        "tools/call",
        json!({"name": "browser_action", "arguments": {"body": {"action": "click", "ref": "e1"}}}),
    );
    assert_eq!(stale["result"]["isError"], true);
    let expected = if cfg!(target_os = "macos") {
        "state_conflict"
    } else {
        "dependency_unavailable"
    };
    let text = tool_text(&stale);
    assert!(text.contains(expected), "{text}");
    assert!(!text.contains("target_unavailable"), "{text}");
    // A test process has neither Accessibility nor Screen Recording, so
    // these are refused with a reason a model can act on.
    for call in [
        json!({"name": "get_browser_tabs"}),
        json!({"name": "get_browser_snapshot"}),
        json!({"name": "get_browser_screenshot", "arguments": {"refs": "1"}}),
        json!({"name": "browser_action", "arguments": {"body": {
            "action": "navigate", "url": "https://example.test/other"
        }}}),
    ] {
        let refused = mcp.request("tools/call", call.clone());
        assert_eq!(refused["result"]["isError"], true, "{call}");
        let text = tool_text(&refused);
        assert!(
            text.contains("dependency_unavailable") || text.contains("target_unavailable"),
            "{call}: {text}"
        );
    }
    let arguments = std::fs::read_to_string(&fixture.record).unwrap();
    assert!(
        !arguments.contains("https://example.test/other"),
        "a refused navigate opens nothing"
    );
    let end = mcp.request(
        "tools/call",
        json!({"name": "session_action", "arguments": {"body": {"action": "end", "confirm": true}}}),
    );
    assert_eq!(end["result"]["isError"], false, "{}", tool_text(&end));
    fixture.wait_ended("4242");
}

/// The agent path end to end: an unbound connection starts a session with
/// named options, is moved to that exact backend, opens a URL in its capture
/// browser, ends it, and is unbound again.
#[cfg(unix)]
#[test]
fn an_agent_starts_drives_and_ends_its_own_live_session() {
    let fixture = AgentFixture::new();
    let mut mcp = fixture.mcp();
    let listed = mcp.request("tools/list", json!({}));
    let names = tool_names(&listed);
    assert!(names.iter().any(|name| name == "start_live_session"));
    assert!(names.iter().any(|name| name == "session_action"));
    let start = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "start_live_session")
        .unwrap();
    assert_eq!(start["annotations"]["openWorldHint"], true);
    assert_eq!(start["inputSchema"]["additionalProperties"], false);
    // Sensitive capture is offered, and on by default as in the app.
    for option in ["canvas_images", "request_content", "js_invocation_digests"] {
        assert!(start["inputSchema"]["properties"].get(option).is_some());
    }
    for option in [
        "browser_internal",
        "extension_traffic",
        "fresh_profile",
        "promise_stacks",
    ] {
        assert_eq!(start["inputSchema"]["properties"][option]["default"], false);
    }

    let unbound = mcp.request("tools/call", json!({"name": "get_events"}));
    assert_eq!(unbound["result"]["isError"], true);
    assert!(tool_text(&unbound).contains("No live session is bound"));

    let refused = mcp.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {
            "guest_adapter": "/tmp/recipe.json", "wasm_dispatch": false
        }}),
    );
    assert_eq!(refused["result"]["isError"], true);
    assert!(tool_text(&refused).contains("requires wasm_dispatch"));
    let sessions = &fixture.sessions;
    assert!(!sessions.exists() || std::fs::read_dir(sessions).unwrap().next().is_none());

    // Only a url: every capture switch takes the app's default.
    let started = mcp.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {
            "url": "https://example.test/page", "timeout_seconds": 30
        }}),
    );
    assert_eq!(
        started["result"]["isError"],
        false,
        "{}",
        tool_text(&started)
    );
    let session = &started["result"]["structuredContent"];
    assert_eq!(session["session_id"], "4242");
    assert_eq!(session["url_opened"], true);
    assert_eq!(session["capture_observed"], true);
    assert_eq!(session["canonical_endpoint"], false);
    for (option, value) in [
        ("wasm_dispatch", json!(true)),
        ("wasm_call_indirect", json!(true)),
        ("quiet", json!(true)),
        ("request_content", json!(true)),
        ("canvas_images", json!(true)),
        ("request_stacks", json!(true)),
        ("document_start", json!(true)),
        ("js_invocation_digests", json!(false)),
        ("browser_internal", json!(false)),
        ("extension_traffic", json!(false)),
        ("fresh_profile", json!(false)),
        ("promise_stacks", json!(false)),
        ("native_debugger", json!(false)),
        ("confirm_sensitive_capture", json!(true)),
    ] {
        assert_eq!(session["options"][option], value, "{option}");
    }
    assert!(
        session["options"].get("duration_seconds").is_none(),
        "the session runs until it is ended"
    );
    assert!(session.get("session_dir").is_none());
    assert!(!tool_text(&started).contains(fixture.root.path().to_str().unwrap()));
    let profile = fixture.session("4242").join("profile");
    let arguments = std::fs::read_to_string(&fixture.record).unwrap();
    assert!(arguments.contains(&format!("--user-data-dir={}", profile.display())));
    assert!(
        arguments
            .lines()
            .any(|line| line == "https://example.test/page")
    );
    // The app's defaults, and nothing inherited: not the shell's invocation
    // sites, digests, duration, profile or browser-internal capture.
    // The default request stacks are dropped by a Brave without the flag,
    // and the shell's Promise stacks switch is replaced by the option's off.
    assert_eq!(
        std::fs::read_to_string(fixture.session("4242").join("options")).unwrap(),
        "1 4095 0 1 1 unset 0\n"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4242").join("stacks")).unwrap(),
        "1 1 0\n"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4242").join("session")).unwrap(),
        format!(
            "{} 0 unset 1 1 0 0 0\n",
            fixture.agent_sessions().join("research-profiles").display()
        ),
        "the agent sessions' own profile, no time limit, and no pausing debugger from the shell"
    );
    // Nor may it read or change the app's saved invocation sites.
    let store = std::fs::read_to_string(fixture.session("4242").join("site-store")).unwrap();
    assert_eq!(
        store,
        format!(
            "unset {}\n",
            fixture
                .agent_sessions()
                .join("js-invocation-sites-v1.json")
                .display()
        )
    );

    let context = mcp.request("tools/call", json!({"name": "get_session_context"}));
    assert_eq!(context["result"]["isError"], false);
    let context: Value = serde_json::from_str(tool_text(&context)).unwrap();
    assert_eq!(context["instance_id"], session["instance_id"]);
    assert_eq!(context["live_admission"], "ready");
    assert_eq!(context["capture_options"]["request_content"], true);
    assert_eq!(context["capture_options"]["request_stacks"], true);
    assert_eq!(context["capture_options"]["document_start"], "permitted");
    assert_eq!(
        context["capture_options"]["js_invocation"],
        json!({"state":"not_armed","live":false,"count":0,"digests":false})
    );
    let summary = mcp.request("tools/call", json!({"name": "get_session_summary"}));
    assert_eq!(summary["result"]["isError"], false);

    let bad = mcp.request(
        "tools/call",
        json!({"name": "session_action", "arguments": {"body": {"action": "open_url", "url": "ftp://example.test/"}}}),
    );
    assert_eq!(bad["result"]["isError"], true);
    // Starting again replaces the session this connection started.
    let again = mcp.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {"timeout_seconds": 30}}),
    );
    assert_eq!(again["result"]["isError"], false, "{}", tool_text(&again));
    assert_eq!(again["result"]["structuredContent"]["session_id"], "4243");
    assert_eq!(
        again["result"]["structuredContent"]["capture_observed"],
        Value::Null
    );
    fixture.wait_ended("4242");
    // When the broker stops on its own it removes its socket and exits. Under
    // --require-live other tools are then refused, but ending must still work.
    std::fs::remove_file(&fixture.socket).unwrap();
    let broker = std::fs::read_to_string(fixture.session("4243").join("broker.pid")).unwrap();
    assert!(
        Command::new("kill")
            .arg(broker.trim())
            .status()
            .unwrap()
            .success()
    );
    {
        use std::os::fd::AsRawFd;
        let guard =
            std::fs::File::open(fixture.session("4243").join("events.jsonl.reb-lock-v1")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while unsafe { libc::flock(guard.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } != 0 {
            assert!(Instant::now() < deadline, "stand-in broker kept its lock");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let expired = mcp.request("tools/call", json!({"name": "get_events"}));
    assert_eq!(expired["result"]["isError"], true);
    let ended = mcp.request(
        "tools/call",
        json!({"name": "session_action", "arguments": {"body": {"action": "end", "confirm": true}}}),
    );
    assert_eq!(ended["result"]["isError"], false, "{}", tool_text(&ended));
    fixture.wait_ended("4243");
    let after = mcp.request("tools/call", json!({"name": "get_events"}));
    assert_eq!(after["result"]["isError"], true);
    assert!(tool_text(&after).contains("No live session is bound"));
}

/// Request content, document-start permission, invocation sites and value
/// digests reach an agent session exactly as its start names them, false
/// included, and each is shown in the result, the launch log and the session
/// context. The caller's environment sets all of them and still changes
/// nothing.
#[cfg(unix)]
#[test]
fn agent_session_options_are_named_never_inherited() {
    let fixture = AgentFixture::new();
    let mut mcp = fixture.mcp();
    let site = |offset: u32| {
        format!(
            r#"{{"anchor_offset":{offset},"artifact_id":"12","artifact_sha256":"{a}","byte_offset":{offset},"shape":"function-entry","source_length":456,"source_sha256":"{b}"}}"#,
            a = "a".repeat(64),
            b = "b".repeat(64)
        )
    };
    let site_file = |offsets: &[u32]| {
        format!(
            r#"{{"sites":[{}],"version":1}}"#,
            offsets
                .iter()
                .map(|o| site(*o))
                .collect::<Vec<_>>()
                .join(",")
        )
    };
    let agent_file = fixture.root.path().join("agent-sites.json");
    std::fs::write(&agent_file, site_file(&[120])).unwrap();
    let call = |mcp: &mut Mcp, arguments: Value| {
        mcp.request(
            "tools/call",
            json!({"name": "start_live_session", "arguments": arguments}),
        )
    };
    // Refusals send nothing and start nothing.
    for (arguments, needle) in [
        (
            json!({"js_invocation_digests": true}),
            "requires js_invocation_sites or js_invocation_saved_sites",
        ),
        (
            json!({"js_invocation_saved_sites": true, "js_invocation_sites": agent_file}),
            "not both",
        ),
        (json!({"js_invocation_sites": "sites.json"}), "absolute"),
        (
            json!({"request_content": true, "confirm_sensitive_capture": true, "category_mask": 1024}),
            "Network and Artifact",
        ),
        // The removed content budgets and media choice are unknown options.
        (
            json!({"request_content": true, "confirm_sensitive_capture": true,
                "request_content_budget_mib": 64}),
            "Unknown argument: request_content_budget_mib",
        ),
        (
            json!({"request_content": true, "confirm_sensitive_capture": true,
                "response_media": true}),
            "Unknown argument: response_media",
        ),
        (json!({"duration_seconds": 59}), "duration_seconds"),
        (
            json!({"request_stacks": true, "category_mask": 256}),
            "request_stacks needs Network and Artifact",
        ),
    ] {
        let refused = call(&mut mcp, arguments.clone());
        assert_eq!(refused["result"]["isError"], true, "{arguments}");
        assert!(
            tool_text(&refused).contains(needle),
            "{arguments}: {}",
            tool_text(&refused)
        );
    }
    let garbage = fixture.root.path().join("garbage.json");
    std::fs::write(&garbage, "{}").unwrap();
    let refused = call(&mut mcp, json!({"js_invocation_sites": garbage}));
    assert!(tool_text(&refused).contains("not a native-js-invocation-sites-v1 file"));
    assert!(
        !fixture.sessions.exists()
            || std::fs::read_dir(&fixture.sessions)
                .unwrap()
                .next()
                .is_none()
    );

    let launch_logs = || {
        let mut logs = std::fs::read_dir(fixture.agent_sessions())
            .unwrap()
            .filter_map(|entry| {
                let path = entry.unwrap().path().join("launch.log");
                path.is_file().then_some(path)
            })
            .collect::<Vec<_>>();
        logs.sort_by_key(|path| std::fs::metadata(path).unwrap().modified().unwrap());
        logs
    };

    // Document-start permission, request content and a site file the agent
    // wrote, armed from a private copy. Named false turns a default off.
    let started = call(
        &mut mcp,
        json!({"document_start": true, "request_content": true,
            "request_stacks": true, "promise_stacks": true,
            "js_invocation_sites": agent_file, "js_invocation_digests": false,
            "canvas_images": false, "wasm_dispatch": false, "duration_seconds": 7200,
            "fresh_profile": true, "browser_internal": true, "native_debugger": true,
            "timeout_seconds": 30}),
    );
    assert_eq!(
        started["result"]["isError"],
        false,
        "{}",
        tool_text(&started)
    );
    let result = &started["result"]["structuredContent"];
    assert_eq!(result["session_id"], "4242");
    assert_eq!(result["js_invocation_sites_armed"], 1);
    for (option, value) in [
        ("document_start", json!(true)),
        ("request_content", json!(true)),
        ("request_stacks", json!(true)),
        ("promise_stacks", json!(true)),
        ("js_invocation_saved_sites", json!(false)),
        ("js_invocation_digests", json!(false)),
        ("canvas_images", json!(false)),
        ("duration_seconds", json!(7200)),
        ("fresh_profile", json!(true)),
        ("browser_internal", json!(true)),
        ("extension_traffic", json!(false)),
        ("native_debugger", json!(true)),
    ] {
        assert_eq!(result["options"][option], value, "{option}");
    }
    assert_eq!(
        std::fs::read_to_string(fixture.session("4242").join("session")).unwrap(),
        format!(
            "{} 1 7200 1 0 1 0 1\n",
            fixture.agent_sessions().join("research-profiles").display()
        )
    );
    let options = std::fs::read_to_string(fixture.session("4242").join("options")).unwrap();
    let fields = options.split_whitespace().collect::<Vec<_>>();
    assert_eq!(fields[..5], ["0", "4095", "0", "1", "1"]);
    assert_eq!(fields[6], "0");
    let copy = std::path::Path::new(fields[5]);
    assert_ne!(copy, agent_file.as_path());
    assert!(
        copy.starts_with(fixture.agent_sessions()),
        "{}",
        copy.display()
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4242").join("sites")).unwrap(),
        site_file(&[120])
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4242").join("stacks")).unwrap(),
        "1 0 1\n",
        "named stacks are strict"
    );
    let log = std::fs::read_to_string(launch_logs().last().unwrap()).unwrap();
    let first = log.lines().next().unwrap();
    let named: Value =
        serde_json::from_str(first.strip_prefix("Agent session options: ").unwrap()).unwrap();
    assert_eq!(named["document_start"], true);
    assert_eq!(named["request_content"], true);
    assert_eq!(named["js_invocation_site_count"], 1);
    let context = mcp.request("tools/call", json!({"name": "get_session_context"}));
    let context: Value = serde_json::from_str(tool_text(&context)).unwrap();
    assert_eq!(
        context["capture_options"],
        json!({"source":"launcher","request_content":true,
            "canvas_images":false,"request_stacks":true,"document_start":"permitted",
            "js_invocation":{"state":"armed","live":false,"count":1,"digests":false},
            "wasm_sampling":null,"native_debugger":false})
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4242").join("live")).unwrap(),
        "unset\n",
        "a named file is armed as it is"
    );

    // The agent sessions' own saved set, written as js_invocation_site_action
    // writes it, arms with digests. The app's set is never read.
    std::fs::write(
        fixture.agent_sessions().join("js-invocation-sites-v1.json"),
        site_file(&[120, 200]),
    )
    .unwrap();
    std::fs::write(
        fixture.root.path().join("app-sites.json"),
        site_file(&[300]),
    )
    .unwrap();
    let saved = call(
        &mut mcp,
        json!({"js_invocation_saved_sites": true, "js_invocation_digests": true,
            "request_content": false, "document_start": false, "request_stacks": false,
            "wasm_dispatch": false, "timeout_seconds": 30}),
    );
    assert_eq!(saved["result"]["isError"], false, "{}", tool_text(&saved));
    assert_eq!(saved["result"]["structuredContent"]["session_id"], "4243");
    assert_eq!(
        saved["result"]["structuredContent"]["js_invocation_sites_armed"],
        2
    );
    fixture.wait_ended("4242");
    let options = std::fs::read_to_string(fixture.session("4243").join("options")).unwrap();
    let fields = options.split_whitespace().collect::<Vec<_>>();
    assert_eq!(fields[..5], ["0", "4095", "0", "0", "0"]);
    assert_eq!(fields[6], "1");
    assert_eq!(
        std::fs::read_to_string(fixture.session("4243").join("sites")).unwrap(),
        site_file(&[120, 200])
    );
    let context = mcp.request("tools/call", json!({"name": "get_session_context"}));
    let context: Value = serde_json::from_str(tool_text(&context)).unwrap();
    assert_eq!(
        context["capture_options"]["js_invocation"],
        json!({"state":"armed","live":true,"count":2,"digests":true})
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4243").join("live")).unwrap(),
        "1\n"
    );
    // The session follows the agent's set: a removed site disarms its slot
    // in the session's copy, and the browser rereads it at the generation.
    let removed = mcp.request(
        "tools/call",
        json!({"name": "js_invocation_site_action", "arguments": {"body":
            {"action": "remove", "source_sha256": "b".repeat(64), "anchor_offset": 200}}}),
    );
    assert_eq!(
        removed["result"]["isError"],
        false,
        "{}",
        tool_text(&removed)
    );
    let slot = |offset: u32, armed: bool| {
        let entry = site(offset);
        let at = entry.find(r#""artifact_id""#).unwrap();
        format!(r#"{}"armed":{armed},{}"#, &entry[..at], &entry[at..])
    };
    assert_eq!(
        std::fs::read_to_string(fields[5]).unwrap(),
        format!(
            r#"{{"sites":[{},{}],"version":2}}"#,
            slot(120, true),
            slot(200, false)
        )
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4243").join("generation")).unwrap(),
        "1\n"
    );
    let context = mcp.request("tools/call", json!({"name": "get_session_context"}));
    let context: Value = serde_json::from_str(tool_text(&context)).unwrap();
    assert_eq!(
        context["capture_options"]["js_invocation"],
        json!({"state":"armed","live":true,"count":1,"digests":true})
    );
    assert_eq!(
        context["capture_options"]["document_start"],
        "not_permitted"
    );
    assert_eq!(context["capture_options"]["request_content"], false);
    assert_eq!(context["capture_options"]["request_stacks"], false);
    let cleared = mcp.request(
        "tools/call",
        json!({"name": "js_invocation_site_action", "arguments": {"body":
            {"action": "clear", "confirm": true}}}),
    );
    assert_eq!(
        cleared["result"]["isError"],
        false,
        "{}",
        tool_text(&cleared)
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4243").join("generation")).unwrap(),
        "2\n"
    );

    // An empty saved set starts a following session that arms nothing, so
    // the agent can save its first function while the page runs. Its digests
    // take the default for armed sites in a session with request content.
    let empty = call(
        &mut mcp,
        json!({"js_invocation_saved_sites": true, "timeout_seconds": 30}),
    );
    assert_eq!(empty["result"]["isError"], false, "{}", tool_text(&empty));
    assert_eq!(empty["result"]["structuredContent"]["session_id"], "4244");
    assert_eq!(
        empty["result"]["structuredContent"]["js_invocation_sites_armed"],
        0
    );
    fixture.wait_ended("4243");
    assert_eq!(
        std::fs::read_to_string(fixture.session("4244").join("sites")).unwrap(),
        r#"{"sites":[],"version":2}"#
    );
    let context = mcp.request("tools/call", json!({"name": "get_session_context"}));
    let context: Value = serde_json::from_str(tool_text(&context)).unwrap();
    assert_eq!(
        context["capture_options"]["js_invocation"],
        json!({"state":"armed","live":true,"count":0,"digests":true})
    );

    let ended = mcp.request(
        "tools/call",
        json!({"name": "session_action", "arguments": {"body": {"action": "end", "confirm": true}}}),
    );
    assert_eq!(ended["result"]["isError"], false, "{}", tool_text(&ended));
    fixture.wait_ended("4244");
}

/// The CLI keeps the start tool's gate: request content needs the
/// sensitive-capture confirmation, and the removed budget is no option.
#[cfg(unix)]
#[test]
fn session_start_cli_gates_request_content() {
    for (arguments, needle) in [
        (&["--request-content"][..], "--confirm-sensitive-capture"),
        (
            &[
                "--request-content",
                "--confirm-sensitive-capture",
                "--request-content-budget-mib",
                "64",
            ][..],
            "--request-content-budget-mib",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args(["session", "start"])
            .args(arguments)
            .env("REB_LIVE_SESSION_SCRIPT", "/nonexistent/launcher.sh")
            .env_remove("REB_LIVE_SESSION_ROOT")
            .output()
            .unwrap();
        assert!(!output.status.success(), "{arguments:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(needle), "{arguments:?}: {stderr}");
    }
}

/// The CLI's switches are the start tool's: unset takes the app's default,
/// a bare flag or =true names it, =false turns a default off. A named
/// sensitive switch needs the CLI's one confirmation.
#[cfg(unix)]
#[test]
fn session_start_cli_switches_name_or_leave_their_defaults() {
    for (arguments, needle) in [
        (&["--canvas-images"][..], "--confirm-sensitive-capture"),
        (
            &["--request-content=true"][..],
            "--confirm-sensitive-capture",
        ),
        (
            &["--js-invocation-digests"][..],
            "--confirm-sensitive-capture",
        ),
        // The budgets and the media switch are gone, so no switch still
        // requires request content.
        (
            &[
                "--request-content=false",
                "--response-body-budget-mib",
                "64",
            ][..],
            "unexpected argument '--response-body-budget-mib'",
        ),
        (
            &["--request-content=false", "--response-media"][..],
            "unexpected argument '--response-media'",
        ),
        (
            &["--request-stacks", "--category-mask", "256"][..],
            "request_stacks needs Network and Artifact",
        ),
        (
            &["--wasm-dispatch=false", "--guest-adapter", "/tmp/a.json"][..],
            "requires wasm_dispatch",
        ),
        (&["--duration-seconds", "59"][..], "until it is ended"),
        (&["--quiet=maybe"][..], "invalid value"),
        // Left unset, the defaults pass these checks; the missing launcher is
        // the first refusal.
        (
            &["--confirm-sensitive-capture", "--fresh-profile"][..],
            "before capture was ready",
        ),
        (
            &["--request-content=false", "--quiet=false"][..],
            "before capture was ready",
        ),
    ] {
        let home = tempfile::tempdir().unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args(["session", "start"])
            .args(arguments)
            .env("HOME", home.path())
            .env("REB_LIVE_SESSION_SCRIPT", "/nonexistent/launcher.sh")
            .env("REB_LIVE_SESSION_ROOT", home.path().join("sessions"))
            .output()
            .unwrap();
        assert!(!output.status.success(), "{arguments:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(needle), "{arguments:?}: {stderr}");
    }
}

#[test]
fn session_tools_need_their_flag_and_a_session_started_here() {
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["mcp", "--allow-session-start"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--allow-effects"));
    let server = Server::start();
    let mut mcp = Mcp::start(&server.url, true);
    let names = tool_names(&mcp.request("tools/list", json!({})));
    assert!(!names.iter().any(|name| name == "session_action"));
    assert!(!names.iter().any(|name| name == "start_live_session"));
    let hidden = mcp.request("tools/call", json!({"name": "start_live_session"}));
    assert_eq!(hidden["error"]["code"], -32602);
    let end = json!({"name": "session_action", "arguments": {"body": {"action": "end", "confirm": true}}});
    let gated = mcp.request("tools/call", end.clone());
    assert_eq!(gated["error"]["code"], -32602);
    // With session start allowed, a connection bound to a session it did not
    // start still cannot drive or end that session.
    let mut starter = Mcp::start_with(vec![
        "mcp".into(),
        "--base-url".into(),
        server.url.clone(),
        "--allow-effects".into(),
        "--allow-session-start".into(),
    ]);
    let refused = starter.request("tools/call", end);
    assert_eq!(refused["result"]["isError"], true);
    assert!(tool_text(&refused).contains("acts only on a session this connection started"));
    // The browser tools follow the same gate, and the screenshot is a
    // content read on top of it.
    let names = tool_names(&starter.request("tools/list", json!({})));
    for name in ["get_browser_tabs", "get_browser_snapshot", "browser_action"] {
        assert!(names.iter().any(|listed| listed == name), "{name}");
    }
    assert!(
        !names
            .iter()
            .any(|listed| listed == "get_browser_screenshot")
    );
    for call in [
        json!({"name": "browser_action", "arguments": {"body": {"action": "back"}}}),
        json!({"name": "get_browser_tabs"}),
    ] {
        let refused = starter.request("tools/call", call);
        assert_eq!(refused["result"]["isError"], true);
        let text = tool_text(&refused);
        assert!(
            text.contains("acts only on a session this connection started"),
            "{text}"
        );
    }
    for call in [
        json!({"name": "browser_action", "arguments": {"body": {"action": "back"}}}),
        json!({"name": "get_browser_snapshot"}),
    ] {
        assert_eq!(mcp.request("tools/call", call)["error"]["code"], -32602);
    }
}

/// `--permission` is one ordered setting over the individual flags. Each level
/// lists exactly what x-reb-mcp.permission names, reports itself in the
/// session context, and only full returns captured content.
#[test]
fn permission_levels_list_their_tools_and_gate_content() {
    let server = Server::start();
    retained_artifact(&server, "5", "request_body", b"token=SECRET_BODY_VALUE");
    for (level, effects, content, session) in [
        ("read-only", false, false, false),
        ("ask", true, false, false),
        ("auto", true, false, false),
        ("full", true, true, true),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_reb-api"));
        command
            .args([
                "mcp",
                "--base-url",
                &server.url,
                "--permission",
                level,
                "--timeout",
                "15",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut mcp = Mcp::from_command(&mut command);
        let names = tool_names(&mcp.request("tools/list", json!({})));
        let has = |name: &str| names.iter().any(|listed| listed == name);
        assert_eq!(has("capture_action"), effects, "{level}");
        assert_eq!(has("get_artifact_text"), content, "{level}");
        assert_eq!(has("search_artifact_text"), content, "{level}");
        assert_eq!(has("start_live_session"), session, "{level}");
        assert_eq!(has("session_action"), session, "{level}");
        for browser in ["get_browser_tabs", "get_browser_snapshot", "browser_action"] {
            assert_eq!(has(browser), session, "{level} {browser}");
        }
        assert_eq!(has("get_browser_screenshot"), content && session, "{level}");
        assert!(has("get_artifacts") && has("inspect_wasm"), "{level}");
        let context = mcp.request("tools/call", json!({"name":"get_session_context"}));
        let admission = &context["result"]["structuredContent"]["mcp_admission"];
        assert_eq!(admission["permission"], level);
        assert_eq!(admission["effects"], effects);
        assert_eq!(admission["content_reads"], content);
        assert_eq!(admission["content_omitted"], !content);
        assert!(admission.get("sensitive_capture").is_none(), "{level}");
        let read = mcp.request(
            "tools/call",
            json!({"name":"get_artifact_text","arguments":{"artifact_id":"5"}}),
        );
        let search = mcp.request(
            "tools/call",
            json!({"name":"search_artifact_text","arguments":{"q":"secret_body"}}),
        );
        if content {
            assert!(tool_text(&read).contains("SECRET_BODY_VALUE"), "{read}");
            assert_eq!(
                search["result"]["structuredContent"]["matches"][0]["artifact_id"],
                "5"
            );
        } else {
            for refused in [&read, &search] {
                assert_eq!(refused["error"]["code"], -32602, "{level}: {refused}");
                assert!(!refused.to_string().contains("SECRET_BODY_VALUE"));
            }
        }
    }
    // The individual flags keep working, and content reads have their own flag.
    let mut legacy = Mcp::start(&server.url, true);
    let names = tool_names(&legacy.request("tools/list", json!({})));
    assert!(names.iter().any(|name| name == "capture_action"));
    assert!(!names.iter().any(|name| name == "get_artifact_text"));
    let context = legacy.request("tools/call", json!({"name":"get_session_context"}));
    assert!(context["result"]["structuredContent"]["mcp_admission"]["permission"].is_null());
    let mut content = Mcp::start_with(vec![
        "mcp".into(),
        "--base-url".into(),
        server.url.clone(),
        "--allow-content".into(),
    ]);
    let names = tool_names(&content.request("tools/list", json!({})));
    assert!(names.iter().any(|name| name == "get_artifact_text"));
    assert!(!names.iter().any(|name| name == "capture_action"));
    for (args, needle) in [
        (
            vec!["--permission", "ask", "--allow-effects"],
            "cannot be used with",
        ),
        (
            vec!["--permission", "full", "--omit-content"],
            "cannot be used with",
        ),
        (
            vec!["--allow-content", "--omit-content"],
            "cannot be used with",
        ),
        (vec!["--permission", "everything"], "possible values"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args(["mcp", "--base-url", &server.url])
            .args(&args)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{args:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(needle), "{args:?}: {stderr}");
    }
    let unbound = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["mcp", "--permission", "ask"])
        .output()
        .unwrap();
    assert!(!unbound.status.success());
    assert!(String::from_utf8_lossy(&unbound.stderr).contains("only --permission full"));
}

/// `--permission full` is the one consent: its sessions take the app's content
/// defaults and accept sensitive options without a second flag or a per-start
/// confirmation. The retired `--allow-sensitive-capture` is accepted and
/// ignored, so an older configuration still starts.
#[cfg(unix)]
#[test]
fn full_permission_starts_sessions_with_the_app_content_defaults() {
    let fixture = AgentFixture::new();
    let end = json!({"name": "session_action", "arguments": {"body": {"action": "end", "confirm": true}}});
    let mut mcp = fixture.mcp_with(&["--permission", "full"]);
    let started = mcp.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {"request_content": true, "canvas_images": true}}),
    );
    assert_eq!(started["result"]["isError"], false, "{started}");
    let options = &started["result"]["structuredContent"]["options"];
    assert_eq!(options["request_content"], true);
    assert_eq!(options["canvas_images"], true);
    assert_eq!(options["confirm_sensitive_capture"], true);
    assert_eq!(
        mcp.request("tools/call", end.clone())["result"]["isError"],
        false
    );
    let instructions = {
        let mut command = Command::new(env!("CARGO_BIN_EXE_reb-api"));
        command
            .args(["mcp", "--permission", "full", "--allow-sensitive-capture"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{}}}}"#
        )
        .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let _ = child.kill();
        let _ = child.wait();
        serde_json::from_str::<Value>(&line).unwrap()["result"]["instructions"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert!(instructions.contains("Permission for this connection: full."));
    assert!(instructions.contains("request content included"));
    assert!(!instructions.contains("refused for this connection"));
    assert!(instructions.contains("get_artifact_text"));
    // A metadata-only session is still one option away.
    let mut older = fixture.mcp_with(&["--permission", "full", "--allow-sensitive-capture"]);
    let metadata = older.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {"request_content": false}}),
    );
    assert_eq!(metadata["result"]["isError"], false, "{metadata}");
    let options = &metadata["result"]["structuredContent"]["options"];
    assert_eq!(options["request_content"], false);
    assert_eq!(options["js_invocation_digests"], false);
    assert_eq!(older.request("tools/call", end)["result"]["isError"], false);
}

/// A connection opened on a session that starts and ends its own session goes
/// back to the one it was opened on, and still cannot end that one.
#[cfg(unix)]
#[test]
fn ending_its_own_session_returns_a_connection_to_where_it_started() {
    let fixture = AgentFixture::new();
    let mut researcher = fixture.mcp();
    let first = researcher.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {}}),
    );
    let home = first["result"]["structuredContent"]["endpoint"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut agent = fixture.mcp_with(&["--base-url", &home, "--permission", "full"]);
    let started = agent.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {}}),
    );
    let own = started["result"]["structuredContent"]["endpoint"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(own, home);
    let end = json!({"name": "session_action", "arguments": {"body": {"action": "end", "confirm": true}}});
    assert_eq!(
        agent.request("tools/call", end.clone())["result"]["isError"],
        false
    );
    let context = agent.request("tools/call", json!({"name": "get_session_context"}));
    assert_eq!(
        context["result"]["structuredContent"]["endpoint"],
        home.trim_end_matches('/')
    );
    let refused = agent.request("tools/call", end.clone());
    assert!(tool_text(&refused).contains("acts only on a session this connection started"));
    assert_eq!(
        researcher.request("tools/call", end)["result"]["isError"],
        false
    );
}

/// The rendered fixture's debugger evidence (`debuggerObservations` in
/// tools/origin-trace-rendered-ui/evidence-fixture/debugger-observations.mjs):
/// one renderer, frame 200, and a retained compiled script whose handlers the
/// records name.
const DEBUGGER_SOURCE: &str = "// Debugger fixture: the handlers observation records name.\n\
document.querySelector('#go').addEventListener('click', function onTap(event) {\n  \
event.preventDefault();\n  setTimeout(function later() { fetch('/api/x'); }, 100);\n});\n";

/// Writes protocol/native-debugger-observation-v1.md records into a test
/// backend's store, one line per call, as the broker appends them.
struct ObservationStore {
    path: std::path::PathBuf,
    sequence: u64,
}
impl ObservationStore {
    const PROCESS: u64 = 4747;
    fn append(&mut self, category: &str, kind: &str, fields: Value, payload: &[u8]) -> String {
        self.sequence += 1;
        let mut event = json!({"protocol_version": 3, "session_id": "1",
            "sequence_number": self.sequence.to_string(), "monotonic_time_ns": (1000 * self.sequence).to_string(),
            "navigation_id": "0", "frame_id": "200", "artifact_id": "0", "parent_event_id": "0",
            "request_id": "0", "process_id": Self::PROCESS, "thread_id": Self::PROCESS, "tab_id": 0,
            "category": category, "type": kind, "flags": 0, "status_code": 0, "error_code": 0,
            "encoded_data_length": "0", "decoded_body_length": "0", "resource_type": 0,
            "initiator_process_id": 0, "initiator_request_id": 0, "payload_encoding": "hex",
            "payload": hex::encode(payload), "payload_size": payload.len(), "payload_truncated": false});
        for (key, value) in fields.as_object().unwrap() {
            event[key] = value.clone();
        }
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&self.path)
            .unwrap();
        writeln!(file, "{event}").unwrap();
        self.sequence.to_string()
    }
}

/// A native artifact of the debugger fixture: a compiled script or a stack.
fn native_artifact(server: &Server, id: &str, kind: &str, url: &str, creator: &str, body: &[u8]) {
    use sha2::{Digest, Sha256};
    let hash = hex::encode(Sha256::digest(body));
    let origin = if kind == "stack" {
        "request_stack"
    } else {
        "compiled_script"
    };
    let artifact = json!({
        "protocol_version": 1, "artifact_id": id, "session_id": "1", "navigation_id": "0",
        "frame_id": "200", "parent_artifact_id": "0", "creator_event_id": creator,
        "execution_context_id": "99", "capture_origin": origin, "kind": kind, "url": url,
        "mime_type": if kind == "stack" { "application/octet-stream" } else { "text/javascript" },
        "byte_size": body.len(), "sha256": hash,
        "sensitive": false, "content_path": format!("blobs/{hash}.bin"),
    });
    let artifacts = server._root.path().join("artifacts");
    std::fs::create_dir_all(artifacts.join("blobs")).unwrap();
    std::fs::write(artifacts.join(format!("blobs/{hash}.bin")), body).unwrap();
    let mut manifest = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(artifacts.join("manifest.jsonl"))
        .unwrap();
    writeln!(manifest, "{artifact}").unwrap();
}

/// One MCP tool call's structured result, which must not be an error.
fn tool_call(mcp: &mut Mcp, name: &str, arguments: Value) -> Value {
    let response = mcp.request("tools/call", json!({"name": name, "arguments": arguments}));
    assert_eq!(response["result"]["isError"], false, "{name}: {response}");
    response["result"]["structuredContent"].clone()
}

/// Takes a cursor, lets the page act, then waits on a cursor filtered to
/// `kind` at each permission level. Returns the decoded record after checking
/// that omitting content withheld the payload hex and no decoded field.
fn wait_for_observation(
    levels: &mut [Mcp],
    schema: &jsonschema::Validator,
    store: &mut ObservationStore,
    kind: &str,
    act: impl FnOnce(&mut ObservationStore),
) -> Value {
    let cursor = tool_call(&mut levels[0], "wait_for_events", json!({"timeout_ms": 1}));
    assert_eq!(cursor["wait"]["timed_out"], true);
    let after = cursor["query"]["next_after"].as_str().unwrap().to_owned();
    act(store);
    let mut seen: Vec<Value> = levels
        .iter_mut()
        .map(|mcp| {
            let page = tool_call(
                mcp,
                "wait_for_events",
                json!({"type": kind, "after": after, "timeout_ms": 10000, "limit": 5}),
            );
            assert!(schema.is_valid(&page), "{kind}: {page}");
            assert_eq!(page["wait"]["timed_out"], false, "{kind}");
            assert_eq!(page["events"].as_array().unwrap().len(), 1, "{page}");
            page["events"][0].clone()
        })
        .collect();
    assert!(seen[0]["payload"]["omitted"].is_string(), "{}", seen[0]);
    assert!(seen[1]["payload"].is_string());
    assert_eq!(
        seen[0]["debugger_observation"], seen[1]["debugger_observation"],
        "{kind}"
    );
    for source_text in ["preventDefault", "querySelector", "setTimeout"] {
        assert!(
            !seen[0].to_string().contains(source_text),
            "{kind} carries source text"
        );
    }
    seen.remove(0)["debugger_observation"].take()
}

/// A kind 1 frame: a JavaScript position inside the function starting at `start`.
fn js_frame(position: usize, start: usize) -> Vec<u8> {
    let mut bytes = vec![1, 0, 0, 0];
    for value in [7u32, position as u32, start as u32] {
        bytes.extend(value.to_le_bytes());
    }
    bytes
}

/// A version 1 stack summary (bytes 0 to 79), walked when `frames` is given,
/// followed by an observation tail.
fn stack_summary(frames: Option<(&[u8], [u8; 32])>, tail: &[u8]) -> Vec<u8> {
    let mut payload = match frames {
        None => vec![1, 0, 128, 0, 2, 0x08, 0, 0],
        Some((innermost, digest)) => {
            let mut p = vec![1, 0, 128, 0, 1, 0x08, 0, 0];
            for value in [1u32, 1, 0] {
                p.extend(value.to_le_bytes());
            }
            p.extend([0; 4]);
            p.extend(0u32.to_le_bytes());
            p.extend(1u32.to_le_bytes());
            p.extend(digest);
            p.extend(innermost);
            p
        }
    };
    payload.resize(80, 0);
    payload.extend(tail);
    payload.resize(128, 0);
    payload
}

/// Phase 1 acceptance (#434) through the agent surface, on the rendered
/// fixture's records: an agent waits on a filtered cursor for the next fetch
/// to a watched path and reads its stack, for the next click handler and
/// reads the listener's file, line and column, and for the next CSP
/// violation. The decoded fields carry nothing the content levels withhold.
#[test]
fn an_agent_waits_on_observation_records_and_reads_their_positions() {
    use sha2::{Digest, Sha256};
    let server = Server::start();
    let mut store = ObservationStore {
        path: server._root.path().join("events.jsonl"),
        sequence: 0,
    };
    let mut identity = vec![1, 0, 128, 0, 1, 0x02, 0, 0];
    for value in [7u32, 0, 0, 0] {
        identity.extend(value.to_le_bytes());
    }
    identity.extend(99u64.to_le_bytes());
    identity.extend((DEBUGGER_SOURCE.len() as u64).to_le_bytes());
    identity.extend(Sha256::digest(DEBUGGER_SOURCE));
    identity.resize(128, 0);
    let named = store.append("network", "script_identity", json!({}), &identity);
    let url = "https://app.debugger.test/handlers.js";
    native_artifact(
        &server,
        "360",
        "javascript",
        url,
        &named,
        DEBUGGER_SOURCE.as_bytes(),
    );
    // The fetch runs inside `later`, which a timer called: one frame.
    let fetch_at = DEBUGGER_SOURCE.find("fetch('/api/x')").unwrap();
    let later = DEBUGGER_SOURCE.find("() { fetch").unwrap();
    let tap = DEBUGGER_SOURCE.find("(event) {").unwrap();
    // One-based line and column of a byte offset in the ASCII source.
    let place = |offset: usize| {
        let before = &DEBUGGER_SOURCE[..offset];
        let line = before.matches('\n').count() + 1;
        (
            json!(line),
            json!(offset - before.rfind('\n').map_or(0, |at| at + 1) + 1),
        )
    };
    let innermost = js_frame(fetch_at, later);
    let mut frames = 0x4b53_4252u32.to_le_bytes().to_vec();
    frames.extend(1u16.to_le_bytes());
    frames.extend([32, 0, 16, 0, 0, 0]);
    for value in [1u32, 1, 0] {
        frames.extend(value.to_le_bytes());
    }
    frames.extend([0; 8]);
    frames.extend(&innermost);
    let digest: [u8; 32] = Sha256::digest(&frames).into();
    native_artifact(
        &server,
        "361",
        "stack",
        "https://app.debugger.test/",
        &named,
        &frames,
    );

    let mut levels: Vec<Mcp> = ["read-only", "full"]
        .into_iter()
        .map(|level| {
            let mut command = Command::new(env!("CARGO_BIN_EXE_reb-api"));
            command
                .args(["mcp", "--base-url", &server.url, "--permission", level])
                .args(["--timeout", "15"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            Mcp::from_command(&mut command)
        })
        .collect();
    let spec = specification();
    let events_schema = |name: &str| {
        let definition = spec["paths"]
            .as_object()
            .unwrap()
            .values()
            .flat_map(|item| item.as_object().unwrap().values())
            .find(|operation| operation["operationId"] == name)
            .unwrap();
        jsonschema::validator_for(&response_schema(&spec, definition)).unwrap()
    };
    let (get_events, waited) = (
        events_schema("get_events"),
        events_schema("wait_for_events"),
    );

    // 1. The next fetch to the watched path, and its stack.
    let watched = wait_for_observation(
        &mut levels,
        &waited,
        &mut store,
        "request_watch_match",
        |store| {
            let started = store.append(
                "network",
                "request_initiated",
                json!({"request_id": "5100", "loader_kind": 16}),
                b"GET watch.debugger.test",
            );
            store.append(
                "network",
                "request_initiator_stack",
                json!({"request_id": "5100", "parent_event_id": started}),
                &stack_summary(Some((&innermost, digest)), &[]),
            );
            store.append(
                "network",
                "request_watch_match",
                json!({"request_id": "5100", "parent_event_id": started}),
                &stack_summary(Some((&innermost, digest)), &[0, 1]),
            );
        },
    );
    assert_eq!(watched["status"], "decoded");
    assert_eq!(
        watched["detail"],
        json!({"rule": 0, "method_matched": true})
    );
    assert_eq!(watched["request_id"], "5100");
    assert_eq!(watched["stack"]["state"], "captured");
    assert_eq!(
        watched["site"],
        Value::Null,
        "a request has no frame of its own"
    );
    // stack_read is the read's arguments exactly, passed as they are.
    assert_eq!(watched["stack_read_operation"], "get_request_stack");
    let read = tool_call(
        &mut levels[0],
        "get_request_stack",
        watched["stack_read"].clone(),
    );
    assert_eq!(read["status"], "recorded", "{read}");
    assert_eq!(read["observation"]["type"], "request_watch_match");
    let frame = &read["frames"][0]["resolution"];
    assert_eq!(frame["status"], "resolved", "{read}");
    assert_eq!(
        (&frame["url"], &frame["function_name"]),
        (&json!(url), &json!("later"))
    );
    assert_eq!(
        (frame["line"].clone(), frame["column"].clone()),
        place(fetch_at)
    );

    // 2. The next click handler, and its listener's file, line and column.
    let clicked = wait_for_observation(
        &mut levels,
        &waited,
        &mut store,
        "listener_dispatch",
        |store| {
            let mut tail = vec![0, 1, 1, 0];
            tail.extend(js_frame(tap, tap));
            tail.push(5);
            tail.extend(b"click");
            store.append(
                "runtime",
                "listener_dispatch",
                json!({}),
                &stack_summary(None, &tail),
            );
        },
    );
    assert_eq!(clicked["detail"]["event_type"], "click");
    assert_eq!(clicked["stack"]["state"], "no_script");
    let site = &clicked["site"]["resolution"];
    assert_eq!(site["status"], "resolved", "{clicked}");
    assert_eq!(
        (&site["url"], &site["artifact_id"]),
        (&json!(url), &json!("360"))
    );
    assert_eq!((site["line"].clone(), site["column"].clone()), place(tap));
    assert_eq!(site["function_name"], "onTap");

    // 3. The next CSP violation: its directive and blocked host, never a path.
    let blocked =
        wait_for_observation(&mut levels, &waited, &mut store, "csp_violation", |store| {
            let mut tail = vec![19, 1, 16];
            tail.extend(b"cdn.blocked.test");
            store.append(
                "runtime",
                "csp_violation",
                json!({}),
                &stack_summary(None, &tail),
            );
        });
    assert_eq!(
        blocked["detail"],
        json!({"directive": "script-src", "directive_value": 19, "disposition": "enforce",
            "blocked_host": "cdn.blocked.test"})
    );

    // The same records in a filtered get_events page. The unfiltered polling
    // window, which the UI reads, carries no decode at all.
    let page = tool_call(
        &mut levels[0],
        "get_events",
        json!({"type": "listener_dispatch,csp_violation", "limit": 10}),
    );
    assert!(get_events.is_valid(&page), "{page}");
    // Records in store order: the listener, then the violation.
    assert_eq!(
        page["events"][0]["debugger_observation"]["site"], clicked["site"],
        "{page}"
    );
    let window = tool_call(&mut levels[1], "get_events", json!({}));
    assert!(get_events.is_valid(&window), "{window}");
    for list in ["events", "network_events"] {
        let decoded = window[list]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event.get("debugger_observation").is_some())
            .count();
        assert_eq!(decoded, 0, "the polling window's {list} carry no decode");
    }
    assert!(
        window["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["type"] == "listener_dispatch"),
        "the window still holds the record"
    );
}

/// A filtered read's tag covers what a site depends on besides the store: a
/// source artifact that lands after its record, or a manifest replaced by one
/// of the same length, changes the answer, so a client holding the old tag is
/// answered again, not with 304. The tag is the state's before the read, so
/// a read that resolved something is answered in full once more.
#[tokio::test]
async fn a_landed_source_changes_the_tag_of_a_page_with_sites() {
    use sha2::{Digest, Sha256};
    let server = Server::start();
    let mut store = ObservationStore {
        path: server._root.path().join("events.jsonl"),
        sequence: 0,
    };
    let mut identity = vec![1, 0, 128, 0, 1, 0x02, 0, 0];
    for value in [7u32, 0, 0, 0] {
        identity.extend(value.to_le_bytes());
    }
    identity.extend(99u64.to_le_bytes());
    identity.extend((DEBUGGER_SOURCE.len() as u64).to_le_bytes());
    identity.extend(Sha256::digest(DEBUGGER_SOURCE));
    identity.resize(128, 0);
    let named = store.append("network", "script_identity", json!({}), &identity);
    let tap = DEBUGGER_SOURCE.find("(event) {").unwrap();
    let mut tail = vec![0, 1, 1, 0];
    tail.extend(js_frame(tap, tap));
    tail.push(5);
    tail.extend(b"click");
    store.append(
        "runtime",
        "listener_dispatch",
        json!({}),
        &stack_summary(None, &tail),
    );
    let client = reqwest::Client::new();
    let url = format!(
        "{}/api/events?type=listener_dispatch",
        server.url.trim_end_matches('/')
    );
    let read = |tag: Option<String>| {
        let mut request = client.get(&url);
        if let Some(tag) = tag {
            request = request.header("If-None-Match", tag);
        }
        request.send()
    };
    let first = read(None).await.unwrap();
    let tag = first.headers()["etag"].to_str().unwrap().to_owned();
    let body: Value = first.json().await.unwrap();
    let reason =
        |body: &Value| body["events"][0]["debugger_observation"]["site"]["resolution"].clone();
    assert_eq!(
        reason(&body),
        json!({"status": "unresolved", "reason": "source_artifact_missing"})
    );
    let second = read(Some(tag)).await.unwrap();
    assert_eq!(second.status(), 200, "the first read kept a pending site");
    let tag = second.headers()["etag"].to_str().unwrap().to_owned();
    assert_eq!(read(Some(tag.clone())).await.unwrap().status(), 304);
    // The compiled script's artifact lands; the store does not change.
    native_artifact(
        &server,
        "360",
        "javascript",
        "https://app.debugger.test/handlers.js",
        &named,
        DEBUGGER_SOURCE.as_bytes(),
    );
    let again = read(Some(tag)).await.unwrap();
    assert_eq!(again.status(), 200, "a landed source is a new answer");
    let body: Value = again.json().await.unwrap();
    assert_eq!(reason(&body)["status"], "resolved", "{body}");
    let settled = read(None).await.unwrap();
    let tag = settled.headers()["etag"].to_str().unwrap().to_owned();
    assert_eq!(read(Some(tag.clone())).await.unwrap().status(), 304);
    // The manifest replaced by one of the same length naming the same bytes
    // under another artifact and URL.
    let manifest = server._root.path().join("artifacts/manifest.jsonl");
    let length = std::fs::metadata(&manifest).unwrap().len();
    std::fs::rename(&manifest, manifest.with_extension("old")).unwrap();
    native_artifact(
        &server,
        "361",
        "javascript",
        "https://app.debugger.test/handler2.js",
        &named,
        DEBUGGER_SOURCE.as_bytes(),
    );
    assert_eq!(std::fs::metadata(&manifest).unwrap().len(), length);
    let replaced = read(Some(tag)).await.unwrap();
    assert_eq!(
        replaced.status(),
        200,
        "a replaced manifest is a new answer"
    );
    let body: Value = replaced.json().await.unwrap();
    assert_eq!(
        (&reason(&body)["artifact_id"], &reason(&body)["url"]),
        (
            &json!("361"),
            &json!("https://app.debugger.test/handler2.js")
        ),
        "{body}"
    );
}

/// The recourse for `source_limit` is to read the same cursor again. Sent
/// with the page's tag, that read must not be answered 304: the tag covers
/// what was resolved since, so the next scripts are read.
#[tokio::test]
async fn reading_a_deferred_page_again_with_its_tag_resolves_the_next_scripts() {
    use sha2::{Digest, Sha256};
    let server = Server::start();
    let mut store = ObservationStore {
        path: server._root.path().join("events.jsonl"),
        sequence: 0,
    };
    // Five scripts, one listener each: one page reads at most four sources.
    let mut records = Vec::new();
    for script in 0..5u32 {
        let source = format!(
            "document.body.onclick = function tap{script}(event) {{ return {script}; }};\n"
        );
        let mut identity = vec![1, 0, 128, 0, 1, 0x02, 0, 0];
        for value in [7 + script, 0, 0, 0] {
            identity.extend(value.to_le_bytes());
        }
        identity.extend(99u64.to_le_bytes());
        identity.extend((source.len() as u64).to_le_bytes());
        identity.extend(Sha256::digest(&source));
        identity.resize(128, 0);
        let named = store.append("network", "script_identity", json!({}), &identity);
        native_artifact(
            &server,
            &(370 + script).to_string(),
            "javascript",
            &format!("https://app.debugger.test/tap{script}.js"),
            &named,
            source.as_bytes(),
        );
        let start = source.find("(event)").unwrap();
        let mut frame = vec![1, 0, 0, 0];
        for value in [7 + script, start as u32, start as u32] {
            frame.extend(value.to_le_bytes());
        }
        records.push(frame);
    }
    for frame in &records {
        let mut tail = vec![0, 1, 1, 0];
        tail.extend(frame);
        tail.push(5);
        tail.extend(b"click");
        store.append(
            "runtime",
            "listener_dispatch",
            json!({}),
            &stack_summary(None, &tail),
        );
    }
    let client = reqwest::Client::new();
    let url = format!(
        "{}/api/events?type=listener_dispatch&limit=10",
        server.url.trim_end_matches('/')
    );
    let statuses = |body: &Value| {
        body["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| {
                event["debugger_observation"]["site"]["resolution"]["reason"]
                    .as_str()
                    .unwrap_or("resolved")
                    .to_owned()
            })
            .collect::<Vec<_>>()
    };
    let first = client.get(&url).send().await.unwrap();
    let tag = first.headers()["etag"].to_str().unwrap().to_owned();
    let body: Value = first.json().await.unwrap();
    let deferred = statuses(&body)
        .iter()
        .filter(|reason| *reason == "source_limit")
        .count();
    assert_eq!(deferred, 1, "{body}");
    let again = client
        .get(&url)
        .header("If-None-Match", &tag)
        .send()
        .await
        .unwrap();
    assert_eq!(again.status(), 200, "the recourse is answered, not 304");
    let body: Value = again.json().await.unwrap();
    assert!(
        statuses(&body).iter().all(|reason| reason == "resolved"),
        "{body}"
    );
}

/// The pausing debugger through the projection. Every pausing action controls
/// the browser, so the action tool is hidden without `--allow-effects`, and
/// the read sends one command to the peer, so it is classified like
/// `get_live_wasm` rather than as a pure local read.
/// See protocol/native-debugger-pause-v1.md.
#[test]
fn the_native_debugger_tools_are_effectful_and_refuse_without_a_peer() {
    let server = Server::start();
    let mut read_only = Mcp::start(&server.url, false);
    let names = tool_names(&read_only.request("tools/list", json!({})));
    for hidden in ["native_debugger_action", "get_native_debugger"] {
        assert!(
            !names.iter().any(|name| name == hidden),
            "{hidden} is listed without --allow-effects"
        );
    }

    let mut effects = Mcp::start(&server.url, true);
    let listed = effects.request("tools/list", json!({}));
    let names = tool_names(&listed);
    assert!(names.iter().any(|name| name == "native_debugger_action"));
    assert!(names.iter().any(|name| name == "get_native_debugger"));

    let tool = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "native_debugger_action")
        .expect("the action tool is listed");
    let schema = serde_json::to_string(&tool["inputSchema"]).unwrap();
    for action in [
        "select_document",
        "release_document",
        "set_breakpoint",
        "remove_breakpoint",
        "pause_on_exceptions",
        "pause",
        "resume",
        "step_over",
        "step_into",
        "step_out",
        "release_lease",
        "evaluate_on_frame",
        "get_properties",
    ] {
        assert!(schema.contains(action), "the projection omits {action}");
    }
    // The DOMDebugger kinds are deliberately absent: an in-process
    // V8InspectorSession cannot dispatch that domain, so the contract has no
    // action a client could call and get a working breakpoint from.
    for absent in [
        "set_xhr_breakpoint",
        "set_event_listener_breakpoint",
        "set_dom_breakpoint",
        "set_csp_breakpoint",
    ] {
        assert!(
            !schema.contains(absent),
            "the projection still offers {absent}"
        );
    }

    let state = effects.request("tools/call", json!({"name": "get_native_debugger"}));
    let structured = &state["result"]["structuredContent"];
    assert_eq!(structured["availability"], "unsupported");
    assert_eq!(structured["reason"], "browser_debugger_unsupported");
    assert_eq!(structured["policy"], "approved");
    assert_eq!(structured["paused"], false);
    assert_eq!(structured["pause"], Value::Null);

    // Without a peer the command is refused and nothing is sent.
    let refused = effects.request(
        "tools/call",
        json!({"name": "native_debugger_action", "arguments": {"body": {
            "action": "select_document", "target_id": "22", "confirm_pause": true}}}),
    );
    assert!(
        tool_text(&refused).contains("no page paused, stepped or resumed"),
        "{refused}"
    );

    // An unconfirmed selection never reaches the socket layer at all, and the
    // refusal names every action this contract defines.
    let unconfirmed = effects.request(
        "tools/call",
        json!({"name": "native_debugger_action", "arguments": {"body": {
            "action": "select_document", "target_id": "22"}}}),
    );
    let refusal = &unconfirmed["result"]["structuredContent"];
    assert_eq!(unconfirmed["result"]["isError"], true, "{unconfirmed}");
    assert_eq!(
        refusal["details"]["missing_fields"],
        json!(["confirm_pause"])
    );
    assert!(
        refusal["error"]
            .as_str()
            .unwrap_or_default()
            .contains("No request was sent")
    );
    let allowed: Vec<&str> = refusal["details"]["allowed_actions"]
        .as_array()
        .expect("the refusal lists the actions")
        .iter()
        .map(|action| action.as_str().unwrap())
        .collect();
    assert_eq!(
        allowed,
        [
            "evaluate_on_frame",
            "get_properties",
            "pause",
            "pause_on_exceptions",
            "release_document",
            "release_lease",
            "remove_breakpoint",
            "resume",
            "select_document",
            "set_breakpoint",
            "step_into",
            "step_out",
            "step_over",
        ],
        "the refusal names every action the contract defines"
    );
}

/// True when any string anywhere in `value` is exactly `needle`.
fn contains_string(value: &Value, needle: &str) -> bool {
    match value {
        Value::String(text) => text == needle,
        Value::Array(items) => items.iter().any(|item| contains_string(item, needle)),
        Value::Object(fields) => fields.values().any(|field| contains_string(field, needle)),
        _ => false,
    }
}

/// Values read out of a paused page are captured content, and so are the
/// page-derived names they are keyed by: a property name carries a secret as
/// well as its value. Below --allow-content both are omitted, and at full
/// access both come back. See x-reb-mcp.paused_values.
#[test]
fn paused_page_values_and_their_names_need_allow_content() {
    use origin_trace_backend::native_debugger_pause::{
        Engine, FIXTURE_SCRIPT_ID, FIXTURE_TARGET, Peer,
    };
    let peer = Peer::spawn(Engine::new()).unwrap();
    let server = Server::start_with_debugger(peer.socket());
    let target = FIXTURE_TARGET.to_string();

    // Arm and pause through the peer, the way a researcher would.
    peer.with_engine(|engine| {
        assert_eq!(
            engine.command_by_action(
                FIXTURE_TARGET,
                0,
                &json!({"action": "select_document", "confirm_pause": true}),
            ),
            "ok"
        );
        assert_eq!(
            engine.command_by_action(
                FIXTURE_TARGET,
                0,
                &json!({"action": "set_breakpoint", "script_id": FIXTURE_SCRIPT_ID, "line": 7,
                    "column": 4, "condition": "item === 2", "confirm_pause": true}),
            ),
            "ok"
        );
        engine.run();
    });
    assert!(peer.with_engine(|engine| engine.is_paused()));

    // The third case is the raw-flag path: --allow-effects on its own sets
    // neither --omit-content nor --allow-content, and must still withhold
    // what --permission full is required for.
    for (level, flags, content) in [
        ("auto", vec!["--permission", "auto"], false),
        ("full", vec!["--permission", "full"], true),
        ("effects-only", vec!["--allow-effects"], false),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_reb-api"));
        command
            .args(["mcp", "--base-url", &server.url, "--timeout", "15"])
            .args(&flags)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut mcp = Mcp::from_command(&mut command);
        let state = mcp.request("tools/call", json!({"name": "get_native_debugger"}));
        let structured = &state["result"]["structuredContent"];
        assert_eq!(structured["paused"], true, "{level}");
        assert_eq!(
            structured["active_indication"], "Debugger active (detectable)",
            "{level}"
        );
        let frame = &structured["pause"]["frames"][0];
        let scope = frame["scopes"][0]["object_id"].as_str().unwrap().to_owned();
        let lease = structured["lease"]["lease_id"].as_str().unwrap().to_owned();
        if content {
            assert_eq!(frame["function_name"], "collect", "{level}");
        } else {
            assert_eq!(frame["function_name"]["omitted"], "string", "{level}");
            assert!(!state.to_string().contains("collect"), "{state}");
        }
        // Identifiers and positions are returned at every level.
        assert_eq!(frame["script_id"], FIXTURE_SCRIPT_ID, "{level}");
        assert_eq!(frame["line"], 7, "{level}");

        let read = mcp.request(
            "tools/call",
            json!({"name": "native_debugger_action", "arguments": {"body": {
                "action": "get_properties", "target_id": target, "lease_id": lease,
                "object_id": scope, "offset": 0}}}),
        );
        let items = &read["result"]["structuredContent"]["properties"]["items"];
        if content {
            let names: Vec<&str> = items
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["name"].as_str().unwrap())
                .collect();
            assert_eq!(names, ["item", "items", "total"], "{level}");
            assert_eq!(items[0]["text"], "2", "{level}");
        } else {
            assert_eq!(items[0]["name"]["omitted"], "string", "{level}");
            assert_eq!(items[0]["text"]["omitted"], "string", "{level}");
            // No string anywhere in the result is a name or value from the
            // page, however it is nested.
            for page in ["item", "items", "total", "collect"] {
                assert!(
                    !contains_string(&read, page),
                    "{level}: {page} reached the model: {read}"
                );
            }
        }
        assert_eq!(
            items.as_array().unwrap().len(),
            3,
            "{level}: the count is not a secret"
        );
    }
}

/// Credential header values reach the model only at Full access: below it the
/// projection never asks for them, and no tool schema lets a model ask.
#[test]
fn credential_values_reach_the_model_only_at_full_access() {
    use sha2::{Digest, Sha256};
    let server = Server::start();
    let block = b"Accept: */*\r\nAuthorization: Bearer SYNTHETIC-CREDENTIAL\r\n";
    let hash = hex::encode(Sha256::digest(block));
    let artifacts = server._root.path().join("artifacts");
    std::fs::create_dir_all(artifacts.join("blobs")).unwrap();
    std::fs::write(artifacts.join(format!("blobs/{hash}.bin")), block).unwrap();
    let artifact = json!({"protocol_version": 1, "artifact_id": "6", "session_id": "1",
        "navigation_id": "0", "frame_id": "9", "parent_artifact_id": "0", "creator_event_id": "2",
        "execution_context_id": "0", "capture_origin": "network_request", "kind": "request_headers",
        "url": "https://owned.test/", "mime_type": "text/plain", "byte_size": block.len(),
        "sha256": hash, "sensitive": true, "content_path": format!("blobs/{hash}.bin")});
    std::fs::write(artifacts.join("manifest.jsonl"), format!("{artifact}\n")).unwrap();
    // A captured network block (native-network-v3.md): 2 lines, hop 0.
    let mut payload = [0u8; 128];
    (payload[0], payload[2], payload[4], payload[5]) = (1, 128, 2, 1);
    payload[8..12].copy_from_slice(&2u32.to_le_bytes());
    payload[12..16].copy_from_slice(&(block.len() as u32).to_le_bytes());
    payload[48..80].copy_from_slice(&Sha256::digest(block));
    let event = |sequence: u64, kind: &str, parent: u64, artifact: &str, payload: &[u8]| {
        json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "monotonic_time_ns":(1000 * sequence).to_string(),"navigation_id":"0","frame_id":"9",
            "artifact_id":artifact,"parent_event_id":parent.to_string(),"request_id":"17",
            "process_id":7,"thread_id":1,"tab_id":1,"category":"network","type":kind,"flags":0,
            "status_code":0,"error_code":0,"encoded_data_length":"0","decoded_body_length":"0",
            "resource_type":0,"initiator_process_id":0,"initiator_request_id":0,
            "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),
            "payload_truncated":false})
    };
    std::fs::write(
        server._root.path().join("events.jsonl"),
        format!(
            "{}\n{}\n",
            event(1, "request_started", 0, "0", b""),
            event(2, "request_headers", 1, "6", &payload)
        ),
    )
    .unwrap();
    let reads = [
        "get_request_headers",
        "get_request_cookies",
        "get_cookie_provenance",
        "get_artifact_text",
        "search_artifact_text",
    ];
    for (level, returned) in [("read-only", false), ("auto", false), ("full", true)] {
        let mut mcp = at_level(&server, level);
        let tools = mcp.request("tools/list", json!({}));
        for tool in tools["result"]["tools"].as_array().unwrap() {
            if reads.iter().any(|name| tool["name"] == *name) {
                assert!(
                    tool["inputSchema"]["properties"]["credential_values"].is_null(),
                    "{level}: {tool}"
                );
            }
        }
        let arguments = json!({"session_id": "1", "request_id": "17"});
        let headers = mcp.request(
            "tools/call",
            json!({"name": "get_request_headers", "arguments": arguments}),
        );
        let document = &headers["result"]["structuredContent"];
        assert_eq!(
            document["credential_values"],
            if returned { "returned" } else { "withheld" },
            "{level}: {headers}"
        );
        let shown = &document["hops"][0]["request"][0]["headers"];
        assert_eq!(
            headers.to_string().contains("SYNTHETIC-CREDENTIAL"),
            returned,
            "{level}: {headers}"
        );
        if returned {
            assert_eq!(shown[0], json!({"name": "Accept", "value": "*/*"}));
            assert_eq!(
                shown[1],
                json!({"name": "Authorization", "value": "Bearer SYNTHETIC-CREDENTIAL", "credential": true})
            );
        } else {
            // Below Full every other value is omitted as content too.
            assert_eq!(shown[1]["value_withheld"], true, "{level}");
        }
        // A model that asks for the values is refused before any request.
        let mut asked = arguments.clone();
        asked["credential_values"] = json!("1");
        let refused = mcp.request(
            "tools/call",
            json!({"name": "get_request_headers", "arguments": asked}),
        );
        assert_eq!(refused["result"]["isError"], true, "{level}: {refused}");
        assert!(!refused.to_string().contains("SYNTHETIC-CREDENTIAL"));
        // At Full the block itself is read in pages and searched.
        if returned {
            let text = mcp.request(
                "tools/call",
                json!({"name": "get_artifact_text", "arguments": {"artifact_id": "6"}}),
            );
            assert!(
                tool_text(&text).contains("Bearer SYNTHETIC-CREDENTIAL"),
                "{text}"
            );
            let search = mcp.request(
                "tools/call",
                json!({"name": "search_artifact_text", "arguments": {"q": "SYNTHETIC-CREDENTIAL"}}),
            );
            assert_eq!(
                search["result"]["structuredContent"]["matches"][0]["artifact_id"], "6",
                "{search}"
            );
        }
    }
}
