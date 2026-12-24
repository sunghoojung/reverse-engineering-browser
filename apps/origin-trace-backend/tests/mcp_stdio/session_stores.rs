//! Which stores a session of the packaged app uses
//! (protocol/http-api.md#which-stores-a-session-uses), through the real
//! launcher and backend in an app bundle of their own and under a HOME of
//! their own, with stand-ins for the other helpers.
use crate::real_launcher::{executable, older_brave, stand_ins};
use crate::support::{Mcp, repo_path, tool_text};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// The launcher with its parts, copied into `folder`.
fn launcher_in(folder: &Path) -> PathBuf {
    std::fs::create_dir_all(folder.join("live-session")).unwrap();
    let scripts = repo_path("scripts");
    let launcher = folder.join("run-live-session.sh");
    std::fs::copy(scripts.join("run-live-session.sh"), &launcher).unwrap();
    for part in std::fs::read_dir(scripts.join("live-session")).unwrap() {
        let part = part.unwrap();
        let copy = folder.join("live-session").join(part.file_name());
        std::fs::copy(part.path(), copy).unwrap();
    }
    launcher
}

/// `Origin Trace.app` with this build's reb-api and backend. The binaries are
/// linked, as macOS checks each new copy of one for many seconds.
#[cfg(unix)]
fn bundle(root: &Path) -> PathBuf {
    let contents = root.join("Origin Trace.app/Contents");
    let macos = contents.join("MacOS");
    std::fs::create_dir_all(&macos).unwrap();
    launcher_in(&contents.join("Resources"));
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
/// ends it, reads both again and returns the start answer.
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
    // The backend over the ended session has the stores that the session had.
    let folders = call("get_api_collection", json!({}))["folders"].clone();
    assert_eq!(folders[1]["name"], "Mine", "{folders}");
    let names = call("get_wasm_annotations", json!({"sha256": digest}));
    assert!(names.to_string().contains("decode"), "{names}");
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
        self.run(&self.api)
    }

    fn run(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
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
            "browser_profile": stored("agent-sessions/research-profiles/default"),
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

/// A checkout beside the bundle, whose launcher opens a window that only
/// writes down the settings it was given.
#[cfg(unix)]
struct Checkout {
    bundle: Bundle,
    /// The folder of the bundle, without a link in its path.
    here: PathBuf,
    launcher: PathBuf,
    seen: PathBuf,
}

#[cfg(unix)]
impl Checkout {
    fn new() -> Self {
        let bundle = Bundle::new();
        let here = bundle.root.path().canonicalize().unwrap();
        let launcher = launcher_in(&here.join("checkout/scripts"));
        let (window, seen) = (bundle.path("window"), bundle.path("window.seen"));
        let whole = seen.with_extension("part");
        executable(
            &window,
            &format!(
                "#!/bin/sh\nenv > '{0}'\nmv '{0}' '{1}'\n",
                whole.display(),
                seen.display()
            ),
        );
        Self {
            bundle,
            here,
            launcher,
            seen,
        }
    }

    /// The session root and the stores the window gets from a launcher that is
    /// started in the folder of the bundle with `settings`.
    fn window(&self, settings: &[(&str, &str)]) -> [String; 4] {
        let macos = self.bundle.path("Origin Trace.app/Contents/MacOS");
        let mut launcher = self
            .bundle
            .run(Path::new("/bin/bash"))
            .arg(&self.launcher)
            .current_dir(&self.here)
            .env("HOME", self.here.join("home"))
            .env("REB_OPEN_COMMAND", self.bundle.path("window"))
            .env("REB_ORIGIN_TRACE_APP", self.bundle.path("Origin Trace.app"))
            .env("REB_BROKER_BINARY", macos.join("OriginTraceEventBroker"))
            .env(
                "REB_ARTIFACT_RECEIVER_BINARY",
                macos.join("OriginTraceArtifactReceiver"),
            )
            .env("REB_DECODER_BINARY", macos.join("OriginTraceDecoder"))
            .env("REB_ORIGIN_TRACE_BACKEND", macos.join("OriginTraceBackend"))
            .env("REB_VM_ANALYZER", macos.join("OriginTraceVMAnalyzer"))
            .envs(settings.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        while !self.seen.exists() {
            assert!(launcher.try_wait().unwrap().is_none(), "{settings:?}");
            assert!(Instant::now() < deadline, "no window for {settings:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
        let given = std::fs::read_to_string(&self.seen).unwrap();
        std::fs::remove_file(&self.seen).unwrap();
        let stopped = Command::new("/bin/kill")
            .args(["-TERM", &launcher.id().to_string()])
            .status();
        assert!(stopped.unwrap().success());
        launcher.wait().unwrap();
        [
            "REB_LIVE_SESSION_ROOT",
            "REB_LOCAL_ANALYST_STORE",
            "REB_API_COLLECTION_STORE",
            "REB_JS_INVOCATION_SITE_STORE",
        ]
        .map(|name| {
            let setting = format!("{name}=");
            let line = given.lines().find_map(|line| line.strip_prefix(&setting));
            line.unwrap_or("not given").to_owned()
        })
    }
}

/// A root, and the three stores in `folder`, as the window is given them.
fn stores_in(folder: &Path, root: &Path) -> [String; 4] {
    [
        root.to_path_buf(),
        folder.join("local-analyst-workspace-v1.json"),
        folder.join("api-collection-v1.json"),
        folder.join("js-invocation-sites-v1.json"),
    ]
    .map(|path| path.display().to_string())
}

/// The window works out nothing itself: it has another working directory than
/// the launcher and does not know the checkout.
#[cfg(unix)]
#[test]
fn the_window_of_a_session_gets_the_stores_of_the_session() {
    let checkout = Checkout::new();
    let sessions = checkout.here.join("checkout/build/sessions");
    let own = stores_in(&sessions, &sessions.join("live"));
    // make live, and an agent start, which names the same root.
    assert_eq!(checkout.window(&[]), own);
    let named = "checkout/build/sessions/live/";
    assert_eq!(checkout.window(&[("REB_LIVE_SESSION_ROOT", named)]), own);
    // A root of its own, in the home folder, and a store named beside it.
    let mine = checkout.here.join("home/mine");
    let mut other = stores_in(&mine, &mine);
    let root = ("REB_LIVE_SESSION_ROOT", "~/mine");
    assert_eq!(checkout.window(&[root]), other);
    other[1] = "/owned/names.json".into();
    let store = ("REB_LOCAL_ANALYST_STORE", "/owned/names.json");
    assert_eq!(checkout.window(&[root, store]), other);
}

/// What the launcher is given by `reb-api session start` for a root and the two
/// stores a setting can name.
#[cfg(unix)]
fn handed_to_the_launcher(arguments: &[&str], settings: &[(&str, &str)]) -> [String; 3] {
    let folder = tempfile::tempdir().unwrap();
    let here = folder.path().canonicalize().unwrap();
    let launcher = here.join("launcher.sh");
    let names = [
        "REB_LIVE_SESSION_ROOT",
        "REB_LOCAL_ANALYST_STORE",
        "REB_API_COLLECTION_STORE",
    ];
    let given = names.map(|name| format!("${{{name}-unset}}")).join("|");
    executable(
        &launcher,
        &format!("printf 'REB_LIVE_SESSION_FAILURE: given %s\\n' \"{given}\"\nexit 1\n"),
    );
    let mut command = Command::new(env!("CARGO_BIN_EXE_reb-api"));
    for name in names {
        command.env_remove(name);
    }
    let output = command
        .args(["session", "start", "--request-content=false"])
        .args(arguments)
        .current_dir(&here)
        .env("HOME", here.join("home"))
        .env("REB_LIVE_SESSION_SCRIPT", &launcher)
        .envs(settings.iter().copied())
        .output()
        .unwrap();
    let said = String::from_utf8(output.stderr).unwrap();
    let given = said
        .lines()
        .find_map(|line| line.split_once("given "))
        .unwrap_or_else(|| panic!("{said}"))
        .1;
    let given = given.replace(&here.display().to_string(), ".");
    let given = given.split('|').map(str::to_owned).collect::<Vec<_>>();
    given.try_into().unwrap()
}

/// What the command line names beats what the environment brought along; two
/// settings of the environment were named the same way, so both hold.
#[cfg(unix)]
#[test]
fn a_root_on_the_command_line_beats_an_inherited_store() {
    let stores = [
        ("REB_LOCAL_ANALYST_STORE", "/theirs/names.json"),
        ("REB_API_COLLECTION_STORE", "/theirs/collection.json"),
    ];
    let mine = handed_to_the_launcher(&["--sessions-root", "~/mine"], &stores);
    assert_eq!(mine, ["./home/mine", "unset", "unset"]);
    let root = ("REB_LIVE_SESSION_ROOT", "~/theirs");
    let theirs = handed_to_the_launcher(&[], &[root, stores[0], stores[1]]);
    assert_eq!(theirs, ["./home/theirs", stores[0].1, stores[1].1]);
}
