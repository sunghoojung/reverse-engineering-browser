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
fn start_schema(spec: &Value) -> Result<Value, String> {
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
            // Of the local paths an agent gets only the evidence folder, which
            // the offline tools read, without the user's name in it.
            let mut document = started.document(&options, false);
            document["session_dir"] = json!(shown(&started.session_dir.display().to_string()));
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

/// The session this connection started, for saying what became of it: its
/// backend can no longer answer that once it is over.
pub(super) struct Session {
    #[cfg(unix)]
    started: origin_trace_backend::session_launch::Started,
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
}

/// Where the connection is when the session it started is over.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum After {
    /// On what that session stored. `home` says it came from another session, to
    /// which it can go back.
    Reading { home: bool },
    /// Back on the session it was opened on.
    Home,
    /// On none.
    Nowhere,
}

/// What a connection that reads an ended session reads it with.
pub(super) enum Reading {
    /// Nothing asked for it yet.
    Closed,
    #[cfg(unix)]
    Open(
        #[expect(dead_code, reason = "dropped, it ends the backend")]
        origin_trace_backend::session_launch::Stored,
    ),
}

/// Why an ended session cannot be read.
#[cfg(unix)]
pub(super) enum Refused {
    /// It is still being stored and checked: the same call works later.
    Ending(String),
    Failed(String),
}

impl Session {
    #[cfg(unix)]
    pub(super) fn of(started: origin_trace_backend::session_launch::Started) -> Self {
        Self {
            id: started.session_id.clone(),
            folder: shown(&started.session_dir.display().to_string()),
            log: started.log_file.clone(),
            started,
        }
    }

    /// Where this connection is once the session is over. A recording is read, and
    /// replayed, only then, so a connection stays on one that has a recording; one
    /// that has no other session to go back to stays on any.
    pub(super) fn after(&self, home: bool) -> After {
        #[cfg(unix)]
        if self.started.records || !home {
            return After::Reading { home };
        }
        if home { After::Home } else { After::Nowhere }
    }

    /// The backend over what it stored.
    #[cfg(unix)]
    pub(super) async fn open(
        &self,
    ) -> Result<origin_trace_backend::session_launch::Stored, Refused> {
        // Shorter than the shortest patience of the clients in use.
        if !self
            .started
            .is_over(std::time::Duration::from_secs(20))
            .await
        {
            return Err(Refused::Ending(format!(
                "The live session {} is still ending: what it recorded is being stored and checked, which takes longer for a big recording. Send the same call again. No request was sent.",
                self.id
            )));
        }
        self.started.reopen().await.map_err(|error| {
            Refused::Failed(format!(
                "What the live session {} recorded is kept in {}, and cannot be read over this connection. {} No request was sent.",
                self.id,
                self.folder,
                shown(&error)
            ))
        })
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

    /// That the session is over, and where the connection is now.
    pub(super) fn over(&self, over: Over, after: After) -> String {
        let cause = match over {
            Over::Ended => "session_action end stopped it".to_owned(),
            Over::Stopped => self.cause(),
        };
        let next = match after {
            After::Reading { home: false } => {
                "This connection goes on reading that: the read tools answer from it, and vm_state_action replays a recording. Nothing can be captured there any more. Call start_live_session for a new session."
            }
            After::Reading { home: true } => {
                "This connection goes on reading that, because it holds a recording: the read tools answer from it, and vm_state_action replays it. Nothing can be captured there any more. session_action end with confirm true, once more, goes back to the session the connection was opened with, and start_live_session starts a new one."
            }
            After::Home => {
                "This connection is back on the session it was opened with, so read get_session_context before you go on, or call start_live_session for a new session."
            }
            After::Nowhere => {
                "This connection has no session now: call start_live_session to start a new one."
            }
        };
        format!(
            "The live session this connection started (session_id {}) is over: {cause}. What it recorded is kept in {}. {next}",
            self.id, self.folder
        )
    }

    /// The answer of a tool that drives a session, on one that is over.
    pub(super) fn drives_nothing(&self, tool: &str) -> String {
        format!(
            "{tool} acts on a running session, and session {} is over: this connection only reads what it recorded. Call start_live_session for a new session. No request was sent.",
            self.id
        )
    }

    /// The answer when the connection leaves a session it was only reading.
    pub(super) fn left(&self, home: bool) -> String {
        let next = if home {
            "It is back on the session it was opened with, so read get_session_context before you go on."
        } else {
            "It has no session now: call start_live_session to start a new one."
        };
        format!(
            "This connection no longer reads session {}, which stays in {}. {next}",
            self.id, self.folder
        )
    }
}

/// Adds where the connection is now to the answer of session_action end.
pub(super) fn say_next(result: &mut Value, next: &str) {
    let Some(document) = result["structuredContent"].as_object_mut() else {
        return;
    };
    document.insert("mcp_next".into(), json!(next));
    let text = serde_json::to_string(&result["structuredContent"]).unwrap_or_default();
    result["content"] = json!([{"type": "text", "text": text}]);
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
