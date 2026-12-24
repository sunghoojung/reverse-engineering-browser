//! Shared harness of the mcp_stdio tests: a private backend, a `reb-api mcp`
//! client over stdio, OpenAPI lookups and the tool result helpers the topic
//! modules share. The agent session fixture is in support/agent.rs.
pub(crate) mod agent;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    process::{Child, ChildStdin, Command, Stdio},
    time::{Duration, Instant},
};

pub(crate) struct Server {
    child: Child,
    pub(crate) url: String,
    pub(crate) _root: tempfile::TempDir,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    pub(crate) fn start() -> Self {
        Self::start_on(0)
    }
    pub(crate) fn start_on(port: u16) -> Self {
        Self::start_config(port, None, &[])
    }
    /// A backend that serves the pausing debugger through this peer socket.
    pub(crate) fn start_with_debugger(socket: &std::path::Path) -> Self {
        Self::start_with_args(&[
            "--native-debugger-socket".into(),
            socket.display().to_string(),
        ])
    }
    /// A backend that parses JavaScript with this worker.
    pub(crate) fn start_with_worker(worker: &std::path::Path) -> Self {
        Self::start_with_args(&["--deobfuscator".to_owned(), worker.display().to_string()])
    }
    pub(crate) fn start_with_args(arguments: &[String]) -> Self {
        Self::start_config(0, None, arguments)
    }
    /// Ends the backend as the launcher does and returns how long it took.
    #[cfg(unix)]
    pub(crate) fn terminate(&mut self) -> Duration {
        let started = Instant::now();
        let sent = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status();
        assert!(sent.unwrap().success());
        assert!(self.child.wait().unwrap().success());
        started.elapsed()
    }

    pub(crate) fn start_config(
        port: u16,
        active_endpoint: Option<&std::path::Path>,
        arguments: &[String],
    ) -> Self {
        let root = tempfile::tempdir().unwrap();
        let endpoint = root.path().join("endpoint");
        let mut command = Command::new(env!("CARGO_BIN_EXE_origin-trace-backend"));
        command.args(arguments);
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
            .args(["--js-invocation-site-store"])
            .arg(root.path().join("js-invocation-sites.json"))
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

pub(crate) struct Mcp {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<std::process::ChildStdout>,
    next_id: u64,
    /// Answers that came before the one that was waited for.
    early: Vec<Value>,
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Mcp {
    pub(crate) fn start(url: &str, allow_effects: bool) -> Self {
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

    pub(crate) fn start_with(args: Vec<String>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_reb-api"));
        command
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Self::from_command(&mut command)
    }

    pub(crate) fn from_command(command: &mut Command) -> Self {
        let mut child = command.spawn().unwrap();
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut mcp = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
            early: Vec::new(),
        };
        let response = mcp.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "reb-api-test", "version": "0.6.1"}
            }),
        );
        assert_eq!(response["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(response["result"]["serverInfo"]["name"], "origin-trace");
        assert_eq!(response["result"]["serverInfo"]["version"], "0.6.1");
        mcp.notify(json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }));
        mcp
    }

    pub(crate) fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.begin(method, params);
        self.answer(id)
    }

    /// Sends a request and returns its id without waiting for the answer.
    pub(crate) fn begin(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }));
        id
    }

    /// Calls a tool without waiting for its answer.
    pub(crate) fn begin_tool(&mut self, name: &str, arguments: Value) -> u64 {
        self.begin("tools/call", json!({"name": name, "arguments": arguments}))
    }

    pub(crate) fn cancel(&mut self, id: u64) {
        self.notify(json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": {"requestId": id, "reason": "not needed any more"}
        }));
    }

    /// The answer to `id`. Answers to other calls that come first are kept.
    pub(crate) fn answer(&mut self, id: u64) -> Value {
        match self.early.iter().position(|message| message["id"] == id) {
            Some(index) => self.early.remove(index),
            None => self.read_matching(id),
        }
    }

    /// Whether the answer to `id` has been read while waiting for another.
    pub(crate) fn answered(&self, id: u64) -> bool {
        self.early.iter().any(|message| message["id"] == id)
    }

    /// Ends the client's side and returns every answer that still comes, with
    /// the exit code.
    pub(crate) fn finish(mut self) -> (Vec<Value>, Option<i32>) {
        drop(self.stdin.take());
        let mut answers = std::mem::take(&mut self.early);
        let mut line = String::new();
        while self.stdout.read_line(&mut line).unwrap() > 0 {
            answers.push(serde_json::from_str(line.trim()).unwrap());
            line.clear();
        }
        let code = self.exit_code();
        (answers, code)
    }

    fn notify(&mut self, message: Value) {
        self.send(&message);
    }

    fn send(&mut self, message: &Value) {
        let stdin = self.stdin.as_mut().expect("the client's side is open");
        serde_json::to_writer(&mut *stdin, message).unwrap();
        stdin.write_all(b"\n").unwrap();
        stdin.flush().unwrap();
    }

    fn read_matching(&mut self, id: u64) -> Value {
        // The server itself waits up to 20 seconds for a recording to be stored, and the
        // answers to other calls can come first then.
        let deadline = Instant::now() + Duration::from_secs(60);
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
            self.early.push(message);
        }
    }

    /// The memory the server holds in RAM now, in megabytes.
    pub(crate) fn resident_megabytes(&self) -> u64 {
        let output = Command::new("ps")
            .args(["-o", "rss=", "-p", &self.child.id().to_string()])
            .output()
            .unwrap();
        let kilobytes = String::from_utf8(output.stdout).unwrap();
        kilobytes.trim().parse::<u64>().unwrap() / 1024
    }

    /// Waits for the server to exit on its own, with stdin still open.
    pub(crate) fn exit_code(&mut self) -> Option<i32> {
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

pub(crate) fn specification() -> Value {
    serde_json::from_str(include_str!("../../../../protocol/openapi.json")).unwrap()
}

pub(crate) fn operation<'a>(spec: &'a Value, id: &str) -> (&'a str, &'a str, &'a Value) {
    for (path, item) in spec["paths"].as_object().unwrap() {
        for (method, definition) in item.as_object().unwrap() {
            if definition["operationId"] == id {
                return (method, path, definition);
            }
        }
    }
    panic!("missing operation {id}");
}

pub(crate) fn response_schema(spec: &Value, definition: &Value) -> Value {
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

pub(crate) fn tool_text(message: &Value) -> &str {
    message["result"]["content"][0]["text"].as_str().unwrap()
}

/// One `reb-api mcp` connection at a permission level.
pub(crate) fn at_level(server: &Server, level: &str) -> Mcp {
    Mcp::start_with(vec![
        "mcp".into(),
        "--base-url".into(),
        server.url.clone(),
        "--permission".into(),
        level.into(),
    ])
}

/// A call the projection refused before sending anything: a JSON-RPC error
/// that carries no tool result.
pub(crate) fn refused(answer: &Value) -> bool {
    answer.get("result").is_none()
        && answer["error"]["message"]
            .as_str()
            .is_some_and(|message| message.ends_with("No request was sent"))
}

pub(crate) fn closed_loopback() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    format!("http://127.0.0.1:{port}")
}

/// Publishes `url` at `path` as a running backend does. The file has a live
/// publisher until the returned value drops.
pub(crate) fn publish(
    path: &std::path::Path,
    url: &str,
) -> origin_trace_backend::PublishedEndpoint {
    let address = url.trim_start_matches("http://").parse().unwrap();
    origin_trace_backend::PublishedEndpoint::new(Some(path), address).unwrap()
}

pub(crate) fn repo_path(relative: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative)
}

pub(crate) fn tool_names(response: &Value) -> Vec<String> {
    response["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}
