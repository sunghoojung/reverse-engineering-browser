//! Which stores a session of the packaged app uses
//! (protocol/http-api.md#which-stores-a-session-uses), through the real
//! launcher and backend in an app bundle of their own and under a HOME of
//! their own, with stand-ins for the other helpers.
use crate::real_launcher::{older_brave, stand_ins};
use crate::support::{Mcp, repo_path, tool_text};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// `Origin Trace.app` with this build's reb-api and backend. The binaries are
/// linked, as macOS checks each new copy of one for many seconds.
#[cfg(unix)]
fn bundle(root: &Path) -> PathBuf {
    let contents = root.join("Origin Trace.app/Contents");
    let (macos, resources) = (contents.join("MacOS"), contents.join("Resources"));
    std::fs::create_dir_all(&macos).unwrap();
    std::fs::create_dir_all(resources.join("live-session")).unwrap();
    let scripts = repo_path("scripts");
    let launcher = "run-live-session.sh";
    std::fs::copy(scripts.join(launcher), resources.join(launcher)).unwrap();
    for part in std::fs::read_dir(scripts.join("live-session")).unwrap() {
        let part = part.unwrap();
        let copy = resources.join("live-session").join(part.file_name());
        std::fs::copy(part.path(), copy).unwrap();
    }
    stand_ins(root);
    for (helper, program) in [
        ("OriginTraceEventBroker", root.join("socket-helper")),
        ("OriginTraceArtifactReceiver", root.join("socket-helper")),
        ("OriginTraceDecoder", root.join("unused-helper")),
        (
            "OriginTraceBackend",
            env!("CARGO_BIN_EXE_origin-trace-backend").into(),
        ),
        (
            "OriginTraceVMAnalyzer",
            env!("CARGO_BIN_EXE_origin-trace-vm").into(),
        ),
        ("OriginTraceAPI", env!("CARGO_BIN_EXE_reb-api").into()),
    ] {
        let copy = macos.join(helper);
        std::fs::hard_link(&program, &copy)
            .or_else(|_| std::fs::copy(&program, &copy).map(|_| ()))
            .unwrap();
    }
    macos.join("OriginTraceAPI")
}

/// Every file and folder under `folder`, by its path in it.
fn tree(folder: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut open = vec![folder.to_path_buf()];
    while let Some(next) = open.pop() {
        for entry in std::fs::read_dir(next).unwrap() {
            let path = entry.unwrap().path();
            found.push(path.strip_prefix(folder).unwrap().display().to_string());
            if path.is_dir() && !path.is_symlink() {
                open.push(path);
            }
        }
    }
    found.sort();
    found
}

/// Starts a session, saves an API collection and a Wasm function name in it,
/// ends it and returns the start answer.
#[cfg(unix)]
fn write_in_a_session(command: &mut Command) -> Value {
    let mut mcp = Mcp::from_command(
        command
            .args(["mcp", "--permission", "full", "--timeout", "15"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    );
    let mut call = |name: &str, arguments: Value| {
        let answer = mcp.request("tools/call", json!({"name": name, "arguments": arguments}));
        assert_eq!(answer["result"]["isError"], false, "{}", tool_text(&answer));
        answer["result"]["structuredContent"].clone()
    };
    let started = call("start_live_session", json!({"timeout_seconds": 60}));
    let folder = |id: u32, name: &str, parent: Value| json!({"id": id, "name": name, "parent_id": parent, "variables": []});
    let folders = [
        folder(1, "API Collection", Value::Null),
        folder(2, "Mine", json!(1)),
    ];
    let generation = call("get_api_collection", json!({}))["generation"].clone();
    call(
        "replace_api_collection",
        json!({"body": {"action": "replace_api_collection", "folders": folders,
            "requests": [], "expected_generation": generation}}),
    );
    let digest = "a".repeat(64);
    call(
        "wasm_annotation_action",
        json!({"body": {"action": "set_wasm_annotations", "sha256": digest,
            "entries": [{"function": 3, "name": "decode"}]}}),
    );
    call(
        "session_action",
        json!({"body": {"action": "end", "confirm": true}}),
    );
    started
}

#[cfg(unix)]
struct Bundle {
    root: tempfile::TempDir,
    api: PathBuf,
    brave: PathBuf,
}

#[cfg(unix)]
impl Bundle {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("home")).unwrap();
        let (api, brave) = (bundle(root.path()), older_brave(root.path()));
        Self { root, api, brave }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// The packaged reb-api under the HOME of this bundle, with none of the
    /// settings of the shell that runs the test.
    fn reb_api(&self) -> Command {
        let mut command = Command::new(&self.api);
        for (name, _) in std::env::vars_os() {
            if name.to_str().is_some_and(|name| name.starts_with("REB_")) {
                command.env_remove(name);
            }
        }
        command
            .env("HOME", self.path("home"))
            .env("REB_BRAVE_BINARY", &self.brave)
            .env("REB_OPEN_COMMAND", "true");
        command
    }
}

#[cfg(unix)]
#[test]
fn a_session_with_a_root_of_its_own_writes_nowhere_else() {
    let bundle = Bundle::new();
    let own = bundle.path("own root/sessions");
    let started = write_in_a_session(bundle.reb_api().env("REB_LIVE_SESSION_ROOT", &own));
    assert_eq!(
        tree(&bundle.path("home")),
        Vec::<String>::new(),
        "nothing of it is under HOME, where the researcher's stores are"
    );
    assert_eq!(tree(&bundle.path("own root")).first().unwrap(), "sessions");
    let beside = std::fs::read_dir(bundle.path("own root")).unwrap().count();
    assert_eq!(beside, 1, "nor beside the root");
    let stored = |name: &str| own.join(name).display().to_string();
    assert_eq!(
        started["stores"],
        json!({
            "names_and_comments": stored("local-analyst-workspace-v1.json"),
            "api_collection": stored("api-collection-v1.json"),
            "invocation_sites": stored("agent-sessions/js-invocation-sites-v1.json"),
        })
    );
    assert!(own.join("api-collection-v1.json").is_file());
    let names = own.join("local-analyst-workspace-v1.json.wasm-annotations-v1");
    assert!(names.is_dir(), "{:?}", tree(&own));
}

#[cfg(unix)]
#[test]
fn a_named_store_wins_and_the_apps_root_keeps_the_apps_stores() {
    let bundle = Bundle::new();
    // Without a root of its own a session belongs to the app's root, whose
    // stores are the app's.
    let started = write_in_a_session(&mut bundle.reb_api());
    let app = bundle.path("home/Library/Application Support/Origin Trace");
    assert!(app.join("api-collection-v1.json").is_file());
    assert_eq!(
        started["stores"]["names_and_comments"],
        "~/Library/Application Support/Origin Trace/local-analyst-workspace-v1.json"
    );
    let before = tree(&bundle.path("home"));
    let in_app = |path: &String| path.contains("api-collection") || path.contains("analyst");
    // A store the caller names is the one used, whatever the root.
    let named = bundle.path("mine.json");
    let started = write_in_a_session(
        bundle
            .reb_api()
            .env("REB_LOCAL_ANALYST_STORE", &named)
            .env("REB_API_COLLECTION_STORE", bundle.path("collection.json")),
    );
    assert_eq!(
        started["stores"]["names_and_comments"],
        named.display().to_string()
    );
    assert!(bundle.path("collection.json").is_file());
    assert!(bundle.path("mine.json.wasm-annotations-v1").is_dir());
    let after = tree(&bundle.path("home"));
    assert_eq!(
        before
            .iter()
            .filter(|path| in_app(path))
            .collect::<Vec<_>>(),
        after.iter().filter(|path| in_app(path)).collect::<Vec<_>>(),
        "the app's stores are untouched"
    );
}
