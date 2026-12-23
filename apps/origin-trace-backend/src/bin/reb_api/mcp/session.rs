//! start_live_session, the one tool that is not an HTTP operation, and the
//! session operations that act only on a session this connection started.
#[cfg(unix)]
use super::arguments::{accepted, refusal};
use super::compact;
use super::results::tool_message;
use super::schema::client_schema;
use serde_json::{Value, json};

pub(super) const START_TOOL: &str = "start_live_session";

/// Operations that drive a session, listed only with `--allow-session-start`
/// and accepted only for a session this connection started.
pub(super) fn session_operations(spec: &Value) -> Vec<String> {
    spec["x-reb-mcp"]["session_start"]["operations"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The start tool's input, the same `LiveSessionStart` options as the CLI.
pub(super) fn start_schema(spec: &Value) -> Result<Value, String> {
    client_schema(spec, &spec["x-reb-mcp"]["session_start"]["input"])
}

/// The one tool that is not an HTTP operation: starting a session has to work
/// before any backend exists. `x-reb-mcp.session_start` declares it.
pub(super) fn session_start_tool(spec: &Value) -> Result<Value, String> {
    let policy = &spec["x-reb-mcp"]["session_start"];
    if policy["tool"] != START_TOOL
        || policy["flag"] != "--allow-session-start"
        || policy["requires"] != "--allow-effects"
        || policy["cli"] != json!(["reb-api", "session", "start"])
    {
        return Err("Unsupported x-reb-mcp session_start".into());
    }
    let description = compact::policy(spec)["texts"][START_TOOL]
        .as_str()
        .ok_or("Unsupported x-reb-mcp list")?;
    Ok(json!({
        "name": START_TOOL,
        "title": policy["title"],
        "description": description,
        "inputSchema": compact::listed(spec, START_TOOL, &start_schema(spec)?),
        "annotations": {"readOnlyHint": false, "destructiveHint": true, "openWorldHint": true}
    }))
}

/// Starts a session for `start_live_session` and returns the tool result with
/// the session it started, so the caller can bind this connection to it.
#[cfg(unix)]
pub(super) async fn start_session(
    spec: &Value,
    params: &Value,
) -> (Value, Option<origin_trace_backend::session_launch::Started>) {
    use origin_trace_backend::session_launch::{StartOptions, launch};
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !arguments.is_object() {
        return (
            tool_message("Tool arguments must be a JSON object", true),
            None,
        );
    }
    let schema = match start_schema(spec) {
        Ok(schema) => schema,
        Err(error) => return (tool_message(error, true), None),
    };
    let mut arguments = accepted(&schema, &arguments);
    match refusal(&schema, &arguments) {
        Ok(None) => {}
        Ok(Some(error)) => {
            let error = format!("{error} No session was started");
            return (tool_message(error, true), None);
        }
        Err(error) => return (tool_message(error, true), None),
    }
    // The researcher allowed this tool with --permission full or
    // --allow-session-start, and that one choice confirms the app's content
    // defaults and any sensitive option named here (x-reb-mcp.permission).
    arguments["confirm_sensitive_capture"] = json!(true);
    let options = StartOptions::from_json(&arguments);
    match launch(&options).await {
        Ok(started) => {
            // Of the local paths an agent gets the evidence folder, which the
            // offline tools read, and the stores its names and comments go to,
            // without the user's name in them.
            let mut document = started.document(&options, false);
            document["session_dir"] = json!(started.session_dir.display().to_string());
            for shared in ["session_dir", "stores"] {
                show_paths(&mut document[shared]);
            }
            let mut result = tool_message(
                serde_json::to_string_pretty(&document).unwrap_or_default(),
                false,
            );
            result["structuredContent"] = document;
            (result, Some(started))
        }
        // Launcher diagnostics can name local files; show the home folder as ~.
        Err(error) => (tool_message(shown(&error), true), None),
    }
}

/// A local path as an agent is shown it: the home folder names the user.
fn shown(text: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if home.len() > 1 => text.replace(&home, "~"),
        _ => text.to_owned(),
    }
}

/// Every text of `value` as an agent is shown it.
#[cfg(unix)]
fn show_paths(value: &mut Value) {
    match value {
        Value::String(text) => *text = shown(text),
        Value::Array(items) => items.iter_mut().for_each(show_paths),
        Value::Object(fields) => fields.values_mut().for_each(show_paths),
        _ => {}
    }
}

/// The session this connection started, for saying what became of it: its
/// backend can no longer answer that once it is over.
pub(super) struct Session {
    id: String,
    folder: String,
    log: std::path::PathBuf,
}

/// Why a session is over.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Over {
    /// This connection ended it with session_action.
    Ended,
    /// Its backend is gone and nothing here asked for that.
    Stopped,
    /// This connection ended it to start another.
    Replaced,
}

impl Session {
    #[cfg(unix)]
    pub(super) fn of(started: &origin_trace_backend::session_launch::Started) -> Self {
        Self {
            id: started.session_id.clone(),
            folder: shown(&started.session_dir.display().to_string()),
            log: started.log_file.clone(),
        }
    }

    /// What ended it, from the launcher's log: it names a failure, and lists
    /// no browser to stop when the browser had closed by itself.
    fn cause(&self) -> String {
        const CLEANUP: &str = "Live session cleanup started: ";
        let bytes = std::fs::read(&self.log).unwrap_or_default();
        let log = String::from_utf8_lossy(&bytes);
        let last = |marker: &str| {
            log.lines()
                .rev()
                .find_map(|line| Some(line.split_once(marker)?.1.to_owned()))
        };
        if let Some(cause) = last("REB_LIVE_SESSION_FAILURE: ") {
            let cause: String = shown(&cause).chars().take(500).collect();
            return format!("it stopped: {}", cause.trim_end_matches('.'));
        }
        match last(CLEANUP) {
            Some(stopped) if stopped.starts_with("browser=none ") => {
                "its capture browser was closed".to_owned()
            }
            _ => "its capture browser was closed, or the session was stopped from outside this connection".to_owned(),
        }
    }

    /// The answer to a call that has no session any more. `home` says the
    /// connection went back to the session it was opened on.
    pub(super) fn over(&self, over: Over, home: bool) -> String {
        let cause = match over {
            Over::Ended => "session_action end stopped it".to_owned(),
            Over::Stopped => self.cause(),
            Over::Replaced => "start_live_session ended it to start another".to_owned(),
        };
        let next = if over == Over::Replaced {
            "The calls after that start are for the new session."
        } else if home {
            "This connection is back on the session it was opened with, so read get_session_context before you go on, or call start_live_session for a new session."
        } else {
            "This connection has no session now: call start_live_session to start a new one."
        };
        format!(
            "The live session this connection started (session_id {}) is over: {cause}. What it recorded is kept in {}. {next}",
            self.id, self.folder
        )
    }
}

/// Whether the backend at `base` is gone within `patience`: the launcher takes
/// a moment to stop it after the browser closed.
pub(super) async fn is_gone(
    guard: &mut super::super::McpEndpointGuard,
    base: &str,
    patience: std::time::Duration,
) -> bool {
    let deadline = std::time::Instant::now() + patience;
    loop {
        if guard.verify_endpoint(base).is_err() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// Ends the session this connection started before it starts another, so a
/// retry with new options does not leave the old browser running.
pub(super) async fn end_started(base: &str, instance: Option<&str>, timeout: f64) {
    let Ok(client) = super::super::exchange::loopback_client() else {
        return;
    };
    let mut request = client
        .post(format!(
            "{}/api/session/actions",
            base.trim_end_matches('/')
        ))
        .timeout(std::time::Duration::from_secs_f64(timeout))
        .json(&json!({"action": "end", "confirm": true}));
    if let Some(instance) = instance {
        request = request.header("x-reb-expected-instance", instance);
    }
    let _ = request.send().await;
}

#[cfg(not(unix))]
pub(super) async fn start_session(_: &Value, _: &Value) -> (Value, Option<()>) {
    (
        tool_message("Live sessions start only on macOS and Linux", true),
        None,
    )
}

/// Follows the tool's name: session_action, browser_action and the other
/// session operations act only on a session this connection started.
pub(super) const NOT_STARTED_HERE: &str = "acts only on a session this connection started with start_live_session. The researcher controls this session. No request was sent.";

pub(super) const UNBOUND: &str = "No live session is bound to this connection. Call start_live_session to start one for an authorized target, or reconnect after the researcher starts one. No request was sent.";
