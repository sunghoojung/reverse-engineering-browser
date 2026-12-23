//! The command line. Clap prints these doc comments as each subcommand's and
//! argument's help.
use clap::{
    Parser, Subcommand,
    builder::{OsStringValueParser, TypedValueParser},
};
use origin_trace_backend::home_path::home_path;
use std::path::PathBuf;

/// A path that may start with `~/`, as the tools show the paths of a session.
fn path() -> impl TypedValueParser<Value = PathBuf> {
    OsStringValueParser::new().map(home_path)
}

#[derive(Parser)]
#[command(about = "Call the versioned Origin Trace loopback API by operation ID")]
pub(super) struct Options {
    #[command(subcommand)]
    pub(super) command: Action,
}
#[derive(Subcommand)]
pub(super) enum Action {
    List {
        /// Print versioned JSON discovery, including observational-call eligibility.
        #[arg(long)]
        json: bool,
    },
    /// Print the complete embedded OpenAPI document without contacting a server.
    Spec,
    Describe {
        operation_id: String,
        /// Restrict a multiplexed operation to one documented action.
        #[arg(long)]
        action: Option<String>,
    },
    Call {
        operation_id: String,
        #[arg(
            long,
            required_unless_present = "endpoint_file",
            conflicts_with = "endpoint_file"
        )]
        base_url: Option<String>,
        #[arg(long, value_parser = path())]
        endpoint_file: Option<PathBuf>,
        #[arg(long = "param")]
        params: Vec<String>,
        #[arg(long, value_parser = path())]
        body_file: Option<PathBuf>,
        #[arg(long, value_parser = path())]
        output: Option<PathBuf>,
        #[arg(long)]
        show_headers: bool,
        /// Print a bounded JSON envelope to stderr for non-2xx HTTP responses.
        #[arg(long, conflicts_with = "show_headers")]
        json_errors: bool,
        /// Reject non-observational API operations before reading inputs or dispatch.
        /// This is an opt-in local guard, not authorization or capture redaction.
        #[arg(long)]
        read_only: bool,
        #[arg(long, default_value_t = 30.0)]
        timeout: f64,
    },
    /// Serve the embedded OpenAPI document as a local stdio MCP server.
    /// Tools are operation IDs. There is no second HTTP API.
    ///
    /// Pass exactly one endpoint: `--base-url`, `--endpoint-file`, or
    /// `--session-dir`. `--session-dir` reads `research-ui.endpoint` from that
    /// directory and does not consider a newer session. `/api/health` must
    /// report status ok before any tool is advertised. The health document is
    /// not printed.
    Mcp {
        #[arg(
            long,
            required_unless_present_any = ["endpoint_file", "session_dir", "allow_session_start", "permission"],
            conflicts_with_all = ["endpoint_file", "session_dir"]
        )]
        base_url: Option<String>,
        #[arg(long, value_parser = path(), conflicts_with_all = ["base_url", "session_dir"])]
        endpoint_file: Option<PathBuf>,
        /// Directory of one selected live session. Reads `research-ui.endpoint`
        /// there and does not search for a newer session.
        #[arg(
            long,
            value_parser = path(),
            value_name = "DIR",
            conflicts_with_all = ["base_url", "endpoint_file"]
        )]
        session_dir: Option<PathBuf>,
        /// Also list operations that are not read-only. This is not authorization,
        /// capture redaction, or permission to send results to a model provider.
        #[arg(long)]
        allow_effects: bool,
        /// Also list start_live_session, and start without a reachable live
        /// endpoint. A started session becomes this connection's endpoint.
        /// Requires --allow-effects. Not authorization.
        #[arg(long, requires = "allow_effects")]
        allow_session_start: bool,
        /// Withhold captured content from every response: rows and identifiers
        /// stay; source, bytecode, bodies, header and cookie values and page
        /// text do not. This is what every connection without --allow-content
        /// does; the flag states it.
        #[arg(long)]
        omit_content: bool,
        /// Also list the content reads (get_artifact_text, search_artifact_text,
        /// search_wasm_inspection, get_websocket_message, export_requests_har,
        /// and the offline Wasm runs run_wasm_function, get_wasm_runs and
        /// get_wasm_run_memory, the first of which also needs --allow-effects,
        /// and get_browser_screenshot, which also needs --allow-session-start,
        /// get_recording_function_source, get_recording_values, and the states
        /// of the guest VMs of a replay: get_vm_states, get_vm_machine,
        /// get_vm_program, get_vm_steps, get_vm_state, get_vm_value,
        /// trace_vm_value, get_vm_pictures and vm_state_action, which runs the
        /// recorded code again offline and also needs --allow-effects) and lay
        /// out request and response bodies with get_source_format.
        /// get_browser_snapshot then
        /// also returns page text. Their results are captured content that goes
        /// to the model provider. Not authorization.
        #[arg(long, conflicts_with = "omit_content")]
        allow_content: bool,
        /// One ordered level in place of the individual flags: read-only, ask,
        /// auto or full. read-only, ask and auto omit captured content; ask and
        /// auto list effects (the client decides whether it asks); full adds
        /// session start, with the app's content defaults, and the content
        /// reads. See x-reb-mcp.permission.
        #[arg(
            long,
            value_parser = ["read-only", "ask", "auto", "full"],
            conflicts_with_all = ["allow_effects", "allow_session_start", "omit_content", "allow_content"]
        )]
        permission: Option<String>,
        /// Accepted and ignored, so an older configuration still starts:
        /// --permission full now includes sensitive capture options.
        #[arg(long, hide = true)]
        allow_sensitive_capture: bool,
        /// Require live capture and a running or paused debugger at startup
        /// and before every tool call. Does not authorize capture or effects.
        #[arg(long)]
        require_live: bool,
        #[arg(long, default_value_t = 30.0)]
        timeout: f64,
    },
    /// Start or inspect agent-driven live capture sessions.
    Session {
        #[command(subcommand)]
        command: SessionCommand,
    },
}
#[derive(Subcommand)]
pub(super) enum SessionCommand {
    /// Start a visibly labeled live capture session with named options, the
    /// same launcher as `make live`, detached from this command. Prints JSON
    /// with the session directory and endpoint once capture is ready. Start
    /// only for an authorized target. A switch left unset takes the Origin
    /// Trace app's default; =false turns a default off. The session runs
    /// until it is ended.
    Start {
        /// Open this HTTP or HTTPS page once capture is ready.
        #[arg(long)]
        url: Option<String>,
        /// Sample Wasm br_table dispatch (at most 1024 full observations per
        /// renderer each second). Default: on when --category-mask holds 512 and 1024.
        #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = "true")]
        wasm_dispatch: Option<bool>,
        /// Sample Wasm call_indirect targets. Default: as --wasm-dispatch.
        #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = "true")]
        wasm_call_indirect: Option<bool>,
        /// Keep at most this many samples of each function on each Wasm stream per second (1..1024; default 64).
        #[arg(long)]
        wasm_samples_per_function: Option<u32>,
        /// Keep at most this many call_indirect samples of each call site per second (1..1024).
        #[arg(long)]
        wasm_samples_per_indirect_site: Option<u32>,
        /// Function indexes to admit. Empty admits every function that is not denied.
        #[arg(long, value_delimiter = ',')]
        wasm_function_allow: Vec<u32>,
        /// Function indexes to exclude. Deny wins over allow.
        #[arg(long, value_delimiter = ',')]
        wasm_function_deny: Vec<u32>,
        /// SHA-256 module digests to admit. Other modules do not consume either budget.
        #[arg(long, value_delimiter = ',')]
        wasm_module_allowlist: Vec<String>,
        /// Keep every Wasm record the filters admit: no per-second window, browser
        /// ceiling or per-function or per-site allowance.
        #[arg(long)]
        wasm_every_record: bool,
        /// Absolute path of a native Wasm guest adapter recipe. Needs --wasm-dispatch.
        #[arg(long, value_parser = path(), value_name = "FILE")]
        guest_adapter: Option<PathBuf>,
        /// Absolute path of a JavaScript dispatch-site file.
        #[arg(long, value_parser = path(), value_name = "FILE")]
        js_dispatch_sites: Option<PathBuf>,
        /// Ignore page debugger statements. Default: on.
        #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = "true")]
        quiet: Option<bool>,
        /// Native capture category mask, 1..4095 (default 4095).
        #[arg(long)]
        category_mask: Option<u32>,
        /// Stop capture after this many seconds, at least 60. Unset, the
        /// session runs until it is ended.
        #[arg(long)]
        duration_seconds: Option<u32>,
        /// Route the capture browser's traffic to loopback only.
        #[arg(long)]
        localhost_only: bool,
        /// Store Canvas images, which can contain sensitive page content.
        /// Default: on with --confirm-sensitive-capture.
        #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = "true",
            requires_if("true", "confirm_sensitive_capture"))]
        canvas_images: Option<bool>,
        /// Retain request paths, queries and bodies, request and response
        /// headers including Cookie, Set-Cookie and Authorization, each request's
        /// cookies, and every response body, media and fonts included, whole
        /// (sensitive). Default: on with --confirm-sensitive-capture.
        #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = "true",
            requires_if("true", "confirm_sensitive_capture"))]
        request_content: Option<bool>,
        /// Record the JavaScript and Wasm stack that started each renderer
        /// request. Default: on when --category-mask holds 256 and 1024, and
        /// dropped by a Brave without the flag; naming it is strict.
        #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = "true")]
        request_stacks: Option<bool>,
        /// Also record the stack that registered each Promise reaction a
        /// request is later made in. Needs request stacks. Default: off.
        #[arg(long)]
        promise_stacks: bool,
        /// Permit document-start Console scripts in this capture browser.
        /// Arming one is still a separate confirmed Console action. Default: on.
        #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = "true")]
        document_start: Option<bool>,
        /// Turn on the pausing debugger experiment for this session. It arms
        /// nothing: a pause still needs a confirmed select_document, and a
        /// paused page can detect it. Never for passive observation. Default: off.
        #[arg(long)]
        native_debugger: bool,
        /// Complete recording, an experiment: keep request content, request
        /// stacks and every step of every thread, Wasm branches included, and
        /// let the page wait for room instead of losing a record. It takes no
        /// Wasm samples unless a switch above asks for them. The page runs
        /// much slower, a script can notice that, and a busy page can fill the
        /// disk. Only for a target you own or are authorized to test, never
        /// for passive observation. Needs --confirm-sensitive-capture and a
        /// Brave that has the recorder. Default: off.
        #[arg(long, requires = "confirm_sensitive_capture")]
        complete_recording: bool,
        /// Light recording, an experiment: store what comes in from outside
        /// the pages' code and not the steps it takes, so the page runs far
        /// closer to its normal speed. A replay adds the steps later; until
        /// then the reads of steps refuse it. Keeps request content and takes
        /// no Wasm samples. Only for a target you own or are authorized to
        /// test, never for passive observation. Needs
        /// --confirm-sensitive-capture and a Brave whose V8 has it.
        /// Default: off.
        #[arg(
            long,
            requires = "confirm_sensitive_capture",
            conflicts_with = "complete_recording"
        )]
        light_recording: bool,
        /// Record browser-internal pages (chrome:, devtools: and WebUI), which
        /// are otherwise excluded and counted.
        #[arg(long)]
        browser_internal: bool,
        /// Record extension worker traffic, otherwise excluded and counted.
        #[arg(long)]
        extension_traffic: bool,
        /// Start signed out, in a new, empty profile for this session only,
        /// instead of the agent sessions' research profile.
        #[arg(long)]
        fresh_profile: bool,
        /// Turn on Shields' filter lists from the prepared folder of this name
        /// under ~/.config/origin-trace/shields-lists. Blocked scripts do not
        /// run, and Brave runs scripts of its own in pages. Default: off.
        #[arg(long, value_name = "NAME")]
        shields_lists: Option<String>,
        /// Absolute path of a JavaScript invocation site file to arm.
        #[arg(
            long,
            value_parser = path(),
            value_name = "FILE",
            conflicts_with = "js_invocation_saved_sites"
        )]
        js_invocation_sites: Option<PathBuf>,
        /// Arm the agent sessions' own saved invocation sites, never the app's,
        /// and follow that set while the session runs.
        #[arg(long)]
        js_invocation_saved_sites: bool,
        /// Hash settled values of armed calls (sensitive). Needs sites.
        /// Default: on with sites, request content and
        /// --confirm-sensitive-capture.
        #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = "true",
            requires_if("true", "confirm_sensitive_capture"))]
        js_invocation_digests: Option<bool>,
        /// Confirm the researcher authorized sensitive capture for this
        /// target: Canvas images, request content and invocation value
        /// digests, which then default on as in the app.
        #[arg(long)]
        confirm_sensitive_capture: bool,
        /// Also publish the canonical endpoint used by default MCP configs.
        #[arg(long)]
        publish_canonical_endpoint: bool,
        /// Absolute path of the Brave executable.
        #[arg(long, value_parser = path(), value_name = "FILE")]
        brave_binary: Option<PathBuf>,
        /// Directory for session directories (default: REB_LIVE_SESSION_ROOT,
        /// then the build's own root).
        #[arg(long, value_parser = path(), value_name = "DIR")]
        sessions_root: Option<PathBuf>,
        /// Seconds to wait for capture to be ready, 10..600 (default 180).
        #[arg(long)]
        timeout_seconds: Option<u64>,
    },
}

pub(super) fn check_timeout(timeout: f64) -> Result<(), Box<dyn std::error::Error>> {
    if !timeout.is_finite() || timeout <= 0.0 || timeout > 3600.0 {
        return Err("Timeout must be finite and between 0 and 3600 seconds".into());
    }
    Ok(())
}
