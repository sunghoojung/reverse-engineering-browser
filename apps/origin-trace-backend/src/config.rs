use clap::Parser;
use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::PathBuf,
};

/// Why a session's JavaScript dispatch sites may stay silent in workers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum JsDispatchWorkers {
    /// This Brave arms documents only.
    BrowserUnsupported,
    /// The launcher could not read this Brave's code.
    Unknown,
}

#[derive(Debug, Parser, Clone)]
#[command(about = "Origin Trace local evidence and native capture backend")]
pub struct Options {
    #[arg(long, default_value = "127.0.0.1")]
    pub host: String,
    #[arg(long, default_value_t = 7319)]
    pub port: u16,
    #[arg(long, default_value = "build/sessions/demo.jsonl")]
    pub store: PathBuf,
    #[arg(long, default_value = "build/sessions/origin-trace.jsonl")]
    pub trace_store: PathBuf,
    #[arg(long, default_value = "build/sessions/request-signals.jsonl")]
    pub signal_store: PathBuf,
    #[arg(long, default_value = "build/sessions/artifacts")]
    pub artifacts: PathBuf,
    #[arg(long, default_value = "build/sessions/api-collection-v1.json")]
    pub api_collection: PathBuf,
    #[arg(long, default_value = "build/sessions/local-analyst-workspace-v1.json")]
    pub local_analyst: PathBuf,
    /// The app's saved native JavaScript invocation sites, which the next
    /// app-started capture arms. A label sidecar is kept beside it.
    #[arg(long, default_value = "build/sessions/js-invocation-sites-v1.json")]
    pub js_invocation_site_store: PathBuf,
    /// The site file this session's launcher was asked to arm. With
    /// `js_invocation_session_generation` this backend rewrites it as the
    /// saved set changes; otherwise it is read once.
    #[arg(long)]
    pub js_invocation_session_sites: Option<PathBuf>,
    /// `armed`, or `browser_unsupported` when the launcher started without
    /// the sites because this Brave does not define invocation capture.
    #[arg(long, requires = "js_invocation_session_sites", value_parser = ["armed", "browser_unsupported"])]
    pub js_invocation_session_state: Option<String>,
    /// This session records settled-value digests of armed calls.
    #[arg(long, requires = "js_invocation_session_sites")]
    pub js_invocation_session_digests: bool,
    /// The generation file Brave polls. Present only when this Brave follows
    /// site revisions; then the capture follows the saved set.
    #[arg(long, requires = "js_invocation_session_sites")]
    pub js_invocation_session_generation: Option<PathBuf>,
    /// Labels for session context: what this session's launcher passed to
    /// Brave. They grant and enable nothing here.
    #[arg(long, requires = "socket")]
    pub session_request_content: bool,
    #[arg(long, requires = "socket")]
    pub session_canvas_images: bool,
    #[arg(long, requires = "socket")]
    pub session_document_start: bool,
    #[arg(long, requires = "socket")]
    pub session_request_stacks: bool,
    /// The launcher started this session as a complete recording, which keeps
    /// request content and so cannot be named without it. Passed only after
    /// the launcher found the browser defines the switch.
    #[arg(
        long,
        requires = "session_request_content",
        group = "session_recording"
    )]
    pub session_complete_recording: bool,
    /// The launcher started this session as a light recording: the outside
    /// inputs and no step. Never beside the one above (they are one group).
    #[arg(
        long,
        requires = "session_request_content",
        group = "session_recording"
    )]
    pub session_light_recording: bool,
    /// This session's recording folder, of either kind. `capture clear` removes it, and
    /// refuses while its recorder runs; see `recording_clear`.
    #[arg(long, requires = "session_recording")]
    pub recording_directory: Option<PathBuf>,
    /// The Wasm sampling the launcher passed to Brave: each stream that
    /// records, the per-function and per-site allowances it named, and how
    /// many functions its filters list. Counts and switches only.
    #[arg(long, requires = "socket")]
    pub session_wasm_dispatch: bool,
    #[arg(long, requires = "socket")]
    pub session_wasm_call_indirect: bool,
    #[arg(long, requires = "socket", value_parser = clap::value_parser!(u32).range(1..=1024))]
    pub session_wasm_samples_per_function: Option<u32>,
    #[arg(long, requires = "socket", value_parser = clap::value_parser!(u32).range(1..=1024))]
    pub session_wasm_samples_per_indirect_site: Option<u32>,
    #[arg(long, requires = "socket", value_parser = clap::value_parser!(u32).range(1..=32))]
    pub session_wasm_function_allow_count: Option<u32>,
    #[arg(long, requires = "socket", value_parser = clap::value_parser!(u32).range(1..=32))]
    pub session_wasm_function_deny_count: Option<u32>,
    #[arg(long, requires = "socket")]
    pub session_wasm_module_allowlist: bool,
    /// JavaScript dispatch sites the launcher left out because this Brave
    /// cannot observe their shape. The session summary reports it.
    #[arg(long, requires = "socket", value_parser = clap::value_parser!(u32).range(1..=256))]
    pub session_js_dispatch_left_out: Option<u32>,
    /// What the launcher found when this Brave is not known to record
    /// JavaScript dispatch in workers. The session summary reports it.
    #[arg(long, requires = "socket", value_enum)]
    pub session_js_dispatch_workers: Option<JsDispatchWorkers>,
    /// Every record: no per-window pacing and no per-function or per-site
    /// allowance, so it names neither.
    #[arg(
        long,
        requires = "socket",
        conflicts_with_all = ["session_wasm_samples_per_function", "session_wasm_samples_per_indirect_site"]
    )]
    pub session_wasm_every_record: bool,
    #[arg(long)]
    pub decoder: Option<PathBuf>,
    #[arg(long)]
    pub native_console: Option<PathBuf>,
    #[arg(long)]
    pub owned_vm_fixture: Option<PathBuf>,
    #[arg(long, env = "REB_BRAVE_BINARY")]
    pub brave_binary: Option<PathBuf>,
    /// Profile directory of this live session's capture browser. With
    /// `--brave-binary`, lets `session_action open_url` reach that browser.
    #[arg(long, requires = "socket")]
    pub brave_profile: Option<PathBuf>,
    /// PID of the live-session launcher that started this backend. It must be
    /// this process's parent; `session_action end` asks it to stop the session.
    #[arg(long, requires = "socket")]
    pub launcher_pid: Option<i32>,
    /// Generation file the capture browser polls. `reset_wasm_sample_budgets`
    /// increments it without closing the browser.
    #[arg(long, requires = "socket")]
    pub wasm_budget_reset_file: Option<PathBuf>,
    #[arg(long, env = "REB_DEOBFUSCATOR_WORKER")]
    pub deobfuscator: Option<PathBuf>,
    #[arg(long)]
    pub analyst_runner: Option<PathBuf>,
    /// The launcher of offline replays (`tools/replay-recording.py`), which cuts the
    /// replay program off from the network and from everything it does not need.
    #[arg(long, env = "REB_REPLAY_LAUNCHER")]
    pub replay_launcher: Option<PathBuf>,
    /// The replay program, `reb-replay`. Without it no replay is started from here.
    #[arg(long, env = "REB_REPLAY_PROGRAM")]
    pub replay_program: Option<PathBuf>,
    /// The browser that recorded, when it is not `--brave-binary`: the replay program
    /// is looked for beside it. It is never started from here.
    #[arg(long)]
    pub replay_browser: Option<PathBuf>,
    /// The `tools/global-shape` dumps of the browser that recorded: of a document's
    /// global, and one for each kind of worker, split by `:` or given again.
    #[arg(long, env = "REB_REPLAY_GLOBAL")]
    pub replay_global: Option<PathBuf>,
    #[arg(long, env = "REB_REPLAY_WORKER_GLOBAL", value_delimiter = ':')]
    pub replay_worker_global: Vec<PathBuf>,
    #[arg(long)]
    pub ui_directory: Option<PathBuf>,
    #[arg(long)]
    pub socket: Option<PathBuf>,
    /// PID of the live session's event broker, which `capture_action stop`
    /// signals. Only a live backend has a broker to stop.
    #[arg(long, requires = "socket")]
    pub broker_pid: Option<i32>,
    #[arg(long)]
    pub artifact_socket: Option<PathBuf>,
    /// Live native capture session for artifact provenance.
    #[arg(long)]
    pub capture_session_id: Option<u64>,
    /// Private directory where a live capture publishes the native-console binding.
    /// When set, the console attaches to that capture browser instead of launching one.
    #[arg(long)]
    pub native_console_live_directory: Option<PathBuf>,
    /// Unix socket of a live Wasm command peer for the instance dispatch
    /// capture is already attached to. Unset, the live Wasm routes report the
    /// command unsupported and send nothing.
    #[arg(long)]
    pub live_wasm_socket: Option<PathBuf>,
    /// Unix socket of the pausing native debugger peer in a browser started
    /// with `--reb-native-debugger`. Unset, the debugger routes report the
    /// pausing debugger unsupported and send nothing.
    #[arg(long)]
    pub native_debugger_socket: Option<PathBuf>,
    /// Serve deterministic developer evidence. A live capture never does.
    #[arg(long, conflicts_with = "socket")]
    pub demo_evidence: bool,
    #[arg(long)]
    pub endpoint_file: Option<PathBuf>,
    /// Stop once this parent process is gone.
    #[arg(long)]
    pub owner_pid: Option<i32>,
    /// Publish this live session's canonical endpoint; idle/demo backends cannot own it.
    #[arg(long, requires = "socket")]
    pub active_endpoint_file: Option<PathBuf>,
}
impl Options {
    pub fn address(&self) -> io::Result<SocketAddr> {
        let host = match self.host.as_str() {
            "127.0.0.1" | "localhost" => IpAddr::V4(Ipv4Addr::LOCALHOST),
            "::1" | "[::1]" => IpAddr::V6(Ipv6Addr::LOCALHOST),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Origin Trace only accepts loopback hosts: 127.0.0.1, localhost, or ::1",
                ));
            }
        };
        Ok(SocketAddr::new(host, self.port))
    }
    pub fn resolve(mut self) -> io::Result<Self> {
        let current = std::env::current_dir()?;
        for path in [
            &mut self.store,
            &mut self.trace_store,
            &mut self.signal_store,
            &mut self.artifacts,
            &mut self.api_collection,
            &mut self.local_analyst,
            &mut self.js_invocation_site_store,
        ] {
            if !path.is_absolute() {
                *path = current.join(&*path);
            }
        }
        for path in [
            &mut self.decoder,
            &mut self.native_console,
            &mut self.owned_vm_fixture,
            &mut self.brave_binary,
            &mut self.brave_profile,
            &mut self.deobfuscator,
            &mut self.analyst_runner,
            &mut self.replay_launcher,
            &mut self.replay_program,
            &mut self.replay_browser,
            &mut self.replay_global,
            &mut self.ui_directory,
            &mut self.socket,
            &mut self.artifact_socket,
            &mut self.native_console_live_directory,
            &mut self.live_wasm_socket,
            &mut self.native_debugger_socket,
            &mut self.endpoint_file,
            &mut self.active_endpoint_file,
            &mut self.js_invocation_session_sites,
            &mut self.js_invocation_session_generation,
            &mut self.wasm_budget_reset_file,
        ]
        .into_iter()
        .flatten()
        .chain(&mut self.replay_worker_global)
        {
            if !path.is_absolute() {
                *path = current.join(&*path);
            }
        }
        Ok(self)
    }
    pub fn ui_root(&self) -> PathBuf {
        if let Some(path) = &self.ui_directory {
            return path.clone();
        }
        if let Ok(executable) = std::env::current_exe()
            && let Some(macos) = executable.parent()
        {
            let resources = macos.join("../Resources/research-ui");
            if resources.join("index.html").is_file() {
                return resources;
            }
        }
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../research-ui")
    }
    pub fn worker(&self, option: &Option<PathBuf>, bundle: &str, development: &str) -> PathBuf {
        if let Some(path) = option {
            return path.clone();
        }
        if let Ok(executable) = std::env::current_exe()
            && let Some(directory) = executable.parent()
        {
            let path = directory.join(bundle);
            if path.is_file() {
                return path;
            }
        }
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(development);
        if !path.is_file() && development.contains("/target/debug/") {
            let release = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(development.replace("/target/debug/", "/target/release/"));
            if release.is_file() {
                return release;
            }
        }
        path
    }
    pub fn capture_mode(&self) -> CaptureMode {
        if self.socket.is_some() {
            CaptureMode::Live
        } else if self.demo_evidence {
            CaptureMode::Demo
        } else {
            CaptureMode::Idle
        }
    }
}

/// What this backend serves, fixed at startup. Parsing rejects the
/// contradictory flag combinations, so each mode has one meaning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureMode {
    /// A live capture session's backend, with its native event broker.
    Live,
    /// Deterministic developer evidence.
    Demo,
    /// Stored evidence only.
    Idle,
}
impl CaptureMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Demo => "demo",
            Self::Idle => "idle",
        }
    }
}
