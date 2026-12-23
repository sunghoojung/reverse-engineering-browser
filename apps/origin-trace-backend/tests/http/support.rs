//! Shared harness of the http tests: a private backend started per test
//! with every store in its own temporary directory, OpenAPI contract
//! assertions, event store records and directory snapshots. Topic-specific
//! fixtures shared by several topic modules are in the child modules.
pub(crate) mod broker;
pub(crate) mod evidence_packages;
pub(crate) mod source_facts;
pub(crate) mod vm;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub(crate) struct Server {
    pub(crate) child: Child,
    pub(crate) root: tempfile::TempDir,
    pub(crate) url: String,
    pub(crate) client: reqwest::Client,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    pub(crate) async fn start() -> Self {
        Self::start_with_args(&[]).await
    }
    pub(crate) async fn start_with_args(args: &[String]) -> Self {
        Self::start_with_options(args, false).await
    }
    pub(crate) async fn start_with_helper_canaries(helper_canaries: bool) -> Self {
        Self::start_with_options(&[], helper_canaries).await
    }
    /// A backend whose session folder is `root`, for a test that must name a
    /// path inside it before the backend starts.
    pub(crate) async fn start_in(root: tempfile::TempDir, args: &[String]) -> Self {
        let stores = root.path().to_owned();
        Self::launch(root, &stores, args, false).await
    }
    /// A backend on the evidence in `stores`, with its own files in `root` and
    /// its temporary ones in `root/tmp`.
    pub(crate) async fn start_on(root: tempfile::TempDir, stores: &Path, args: &[String]) -> Self {
        Self::launch(root, stores, args, false).await
    }
    async fn start_with_options(args: &[String], helper_canaries: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let stores = root.path().to_owned();
        Self::launch(root, &stores, args, helper_canaries).await
    }
    async fn launch(
        root: tempfile::TempDir,
        stores: &Path,
        args: &[String],
        helper_canaries: bool,
    ) -> Self {
        let endpoint = root.path().join("endpoint");
        let mut child = Command::new(env!("CARGO_BIN_EXE_origin-trace-backend"));
        child
            .args(["--port", "0", "--endpoint-file"])
            .arg(&endpoint)
            .args(["--store"])
            .arg(stores.join("events.jsonl"))
            .args(["--trace-store"])
            .arg(stores.join("trace.jsonl"))
            .args(["--signal-store"])
            .arg(stores.join("signals.jsonl"))
            .args(["--artifacts"])
            .arg(stores.join("artifacts"))
            .args(["--api-collection"])
            .arg(root.path().join("collection.json"))
            .args(["--local-analyst"])
            .arg(root.path().join("analyst.json"))
            .stdout(Stdio::null())
            .stderr(Stdio::inherit());
        if stores != root.path() {
            let temporary = root.path().join("tmp");
            // A test may have put a folder that other backends use there.
            if !temporary.exists() {
                std::fs::create_dir(&temporary).unwrap();
            }
            child.env("TMPDIR", temporary);
        }
        if helper_canaries {
            #[cfg(unix)]
            {
                let helper = root.path().join("unexpected-helper.sh");
                program(&helper, "printf invoked > \"$0.invoked\"\nexit 98\n");
                for option in [
                    "--decoder",
                    "--native-console",
                    "--owned-vm-fixture",
                    "--brave-binary",
                    "--heap-snapshot",
                    "--deobfuscator",
                    "--analyst-runner",
                ] {
                    child.arg(option).arg(&helper);
                }
            }
        }
        let mut child = child.args(args).spawn().unwrap();
        // The first launches of a freshly linked binary wait on macOS code
        // signing assessment, which takes longer than ten seconds on a loaded
        // machine. A started backend writes its endpoint in under a second.
        let deadline = Instant::now() + Duration::from_secs(60);
        let url = loop {
            if let Ok(url) = std::fs::read_to_string(&endpoint) {
                break url.trim().to_owned();
            }
            assert!(
                child.try_wait().unwrap().is_none(),
                "Backend exited during startup"
            );
            assert!(
                Instant::now() < deadline,
                "Backend endpoint startup timeout"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        Self {
            child,
            root,
            url,
            // Far above what any read of a test's fixtures takes, so it
            // only ends a hung backend. A read whose work grows with a large
            // fixture sets its own timeout.
            client: reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap(),
        }
    }
    pub(crate) async fn get(&self, path: &str) -> reqwest::Response {
        self.client
            .get(format!("{}{path}", self.url))
            .send()
            .await
            .unwrap()
    }
    /// Waits until the request index has read the whole event store, or cannot,
    /// with the server's own `wait_ms`. A large store takes longer on a busy
    /// machine, so there is no limit on the whole wait: it fails when the index
    /// has not moved for `STALL`, which only a hang or a lost record would do.
    pub(crate) async fn wait_for_index(&self) {
        let mut indexed = String::new();
        let mut moved = Instant::now();
        loop {
            // The server ends its wait after 10 s and reports how far it got;
            // the client allows the answer itself the stall bound.
            let response = self
                .client
                .get(format!("{}/api/requests?limit=1&wait_ms=10000", self.url))
                .timeout(STALL)
                .send()
                .await
                .unwrap();
            // A store that cannot be read, as one without read permission,
            // never will be: the caller's own reads say what that means.
            if response.status() != 200 {
                return;
            }
            let answer: Value = response.json().await.unwrap();
            let index = &answer["index"];
            if index["complete"] == true && index["wait"]["timed_out"] == false {
                return;
            }
            let end = index["indexed_end"].as_str().unwrap();
            if end != indexed {
                indexed = end.to_owned();
                moved = Instant::now();
            }
            assert!(
                moved.elapsed() < STALL,
                "the request index stopped moving: {index}"
            );
        }
    }
    /// Reads `path` until `ready` accepts the answer. A read brings the
    /// backend's indexes up to the store for a bounded time and then answers
    /// from what is indexed, saying so, while the background indexer reads the
    /// rest. A test of the final answer waits for it here instead of racing
    /// that bound on a loaded machine. The request index, whose work grows
    /// with the store, is waited for first; the 60 s after it covers only the
    /// other indexes of a small fixture, which the backend advances each
    /// second.
    pub(crate) async fn wait_until(&self, path: &str, ready: impl Fn(&Value) -> bool) {
        self.wait_for_index().await;
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let answer: Value = self.get(path).await.json().await.unwrap();
            if ready(&answer) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{path} never got ready: {answer}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    /// Waits until the session summary counts the whole of both stores.
    pub(crate) async fn wait_for_summary(&self) {
        self.wait_until("/api/session/summary", |summary| {
            summary["events"]["scope"] == "store" && summary["response_bodies"]["complete"] == true
        })
        .await;
    }
    pub(crate) async fn action(&self, path: &str, body: Value) -> reqwest::Response {
        self.client
            .post(format!("{}{path}", self.url))
            .json(&body)
            .send()
            .await
            .unwrap()
    }
    pub(crate) fn file(&self, path: &str, bytes: &[u8]) {
        let p = self.root.path().join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }
}

/// Puts a program at `path` that runs `script`: a link to `program.sh`, which
/// says why it is not a new file, beside the script it reads. Call it again to
/// run another script: writing to `path` would write to the shared file.
#[cfg(unix)]
pub(crate) fn program(path: &Path, script: &str) {
    let launcher = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/http/support/program.sh");
    let mut beside = path.as_os_str().to_owned();
    beside.push(".sh");
    std::fs::write(beside, script).unwrap();
    if !path.is_symlink() {
        std::os::unix::fs::symlink(launcher, path).unwrap();
    }
}

/// How long a step may show no progress before a test calls it hung: longer
/// than a loaded runner has ever held one.
pub(crate) const STALL: Duration = Duration::from_secs(120);

/// The process ID a fake worker writes to `started` when it runs. A worker
/// shows nothing before that, and a loaded machine can be slow to start one,
/// so this fails when its request ended without it, or after `STALL`.
#[cfg(unix)]
pub(crate) async fn worker_started<T>(
    started: &std::path::Path,
    request: &tokio::task::JoinHandle<T>,
) -> String {
    let waiting = Instant::now();
    loop {
        if let Ok(pid) = std::fs::read_to_string(started)
            && !pid.is_empty()
        {
            return pid.trim().to_owned();
        }
        assert!(
            !request.is_finished(),
            "The request ended and its worker never started"
        );
        assert!(waiting.elapsed() < STALL, "The worker did not start");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
#[cfg(unix)]
pub(crate) fn process_runs(pid: &str) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}
/// Waits until the worker of an abandoned request is gone. The worker must
/// sleep for longer than `STALL`, so that it cannot end by itself in time.
#[cfg(unix)]
pub(crate) async fn worker_stopped(pid: &str) {
    let waiting = Instant::now();
    while process_runs(pid) {
        assert!(
            waiting.elapsed() < STALL,
            "The abandoned worker kept running"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

pub(crate) fn specification() -> Value {
    serde_json::from_str(include_str!("../../../../protocol/openapi.json")).unwrap()
}

pub(crate) fn assert_schema(spec: &Value, schema: &Value, value: &Value, label: &str) {
    let document = json!({
        "$schema":"https://json-schema.org/draft/2020-12/schema",
        "$ref":"#/checked",
        "checked":schema,
        "components":spec["components"]
    });
    let validator = jsonschema::validator_for(&document).unwrap();
    if let Err(error) = validator.validate(value) {
        panic!("{label}: {error}");
    }
}

pub(crate) async fn assert_contract_response(
    response: reqwest::Response,
    method: &str,
    route: &str,
    expected_status: u16,
) -> Vec<u8> {
    let status = response.status().as_u16();
    if status != expected_status {
        // The answer's reason says which deadline or check refused it.
        let text = response.text().await.unwrap_or_default();
        panic!("{method} {route}: expected {expected_status}, got {status}: {text}");
    }
    let spec = specification();
    let operation = &spec["paths"][route][method];
    assert!(
        operation["operationId"].is_string(),
        "Unknown operation: {method} {route}"
    );
    let contract = &operation["responses"][expected_status.to_string()];
    assert!(
        contract.is_object(),
        "Undocumented status: {method} {route} {expected_status}"
    );
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    for (name, header) in contract["headers"].as_object().into_iter().flatten() {
        // A header the contract marks optional is checked only when sent.
        if header["required"] == false && response.headers().get(name).is_none() {
            continue;
        }
        let value = response.headers().get(name).unwrap_or_else(|| {
            panic!("Missing declared header: {method} {route} {expected_status} {name}")
        });
        assert_schema(
            &spec,
            &header["schema"],
            &json!(value.to_str().unwrap()),
            name,
        );
    }
    let content_type = response.headers().get("content-type").map(|value| {
        value
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .trim()
            .to_owned()
    });
    let bytes = response.bytes().await.unwrap().to_vec();
    if expected_status == 304 {
        assert!(bytes.is_empty());
        assert!(contract.get("content").is_none());
    } else {
        let content_type = content_type.expect("Response Content-Type");
        let schema = &contract["content"][&content_type]["schema"];
        assert!(
            !schema.is_null(),
            "Undocumented content type: {method} {route} {content_type}"
        );
        if content_type == "application/json" {
            let value: Value = serde_json::from_slice(&bytes).unwrap();
            assert_schema(
                &spec,
                schema,
                &value,
                &format!("{method} {route} {expected_status}"),
            );
        } else {
            assert_eq!(content_type, "application/octet-stream");
            assert_eq!(schema["type"], "string");
            assert_eq!(schema["format"], "binary");
        }
    }
    bytes
}

pub(crate) fn metadata_event(sequence: u64) -> Value {
    json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),"monotonic_time_ns":(sequence*1000).to_string(),"navigation_id":"1","frame_id":"1","artifact_id":"0","request_id":sequence.to_string(),"process_id":100,"thread_id":101,"tab_id":1,"category":"network","type":"request_started","payload_encoding":"hex","payload":hex::encode("GET fixture.local"),"payload_size":17,"parent_event_id":"0","browser_context_id_high":"1","browser_context_id_low":"2","initiator_request_id":0,"initiator_process_id":0,"status_code":0,"error_code":0,"resource_type":13,"flags":0,"payload_truncated":false,"encoded_data_length":"0","decoded_body_length":"0"})
}

pub(crate) fn jsonl(records: &[Value]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for record in records {
        serde_json::to_writer(&mut bytes, record).unwrap();
        bytes.push(b'\n');
    }
    bytes
}

pub(crate) fn window_event(sequence: u64, category: &str, kind: &str, payload: &str) -> Value {
    let mut event = metadata_event(sequence);
    event["category"] = json!(category);
    event["type"] = json!(kind);
    event["payload"] = json!(hex::encode(payload.as_bytes()));
    event["payload_size"] = json!(payload.len());
    event
}

pub(crate) fn snapshot(root: &Path) -> std::collections::BTreeMap<std::path::PathBuf, String> {
    fn visit(
        root: &Path,
        path: &Path,
        result: &mut std::collections::BTreeMap<std::path::PathBuf, String>,
    ) {
        for entry in std::fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            // The backend keeps derived indexes beside the stores on its own
            // timers, so a run can see them appear with no request causing them.
            let name = entry.file_name().to_string_lossy().into_owned();
            if [
                ".requests-v2",
                ".events-v1",
                ".edges-v1",
                ".profiles-v1",
                ".lookup-v1",
            ]
            .iter()
            .any(|suffix| name.contains(suffix))
            {
                continue;
            }
            let path = entry.path();
            let key = path.strip_prefix(root).unwrap().to_path_buf();
            if entry.file_type().unwrap().is_dir() {
                result.insert(key, "directory".to_owned());
                visit(root, &path, result);
            } else {
                result.insert(
                    key,
                    hex::encode(Sha256::digest(std::fs::read(path).unwrap())),
                );
            }
        }
    }
    let mut result = std::collections::BTreeMap::new();
    visit(root, root, &mut result);
    result
}
