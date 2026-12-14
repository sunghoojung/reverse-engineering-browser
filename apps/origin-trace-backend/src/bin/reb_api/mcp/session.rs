//! start_live_session, the one tool that is not an HTTP operation, and the
//! session operations that act only on a session this connection started.
use super::listing::bounded_text;
use super::results::tool_message;
use super::schema::client_schema;
#[cfg(unix)]
use super::schema::schema_violation;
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
    let description = [&policy["description"], &policy["execution"]["notes"]]
        .iter()
        .filter_map(|text| text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    Ok(json!({
        "name": START_TOOL,
        "title": policy["title"],
        "description": bounded_text(&description, 2048),
        "inputSchema": start_schema(spec)?,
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
    match schema_violation(&schema, &arguments) {
        Ok(None) => {}
        Ok(Some(error)) => {
            return (
                tool_message(
                    error.replace("No request was sent", "No session was started"),
                    true,
                ),
                None,
            );
        }
        Err(error) => return (tool_message(error, true), None),
    }
    // The researcher allowed this tool with --permission full or
    // --allow-session-start, and that one choice confirms the app's content
    // defaults and any sensitive option named here (x-reb-mcp.permission).
    let mut arguments = arguments;
    arguments["confirm_sensitive_capture"] = json!(true);
    let options = StartOptions::from_json(&arguments);
    match launch(&options).await {
        Ok(started) => {
            // Local paths stay out of agent context, as with the health body.
            let document = started.document(&options, false);
            let mut result = tool_message(
                serde_json::to_string_pretty(&document).unwrap_or_default(),
                false,
            );
            result["structuredContent"] = document;
            (result, Some(started))
        }
        // Launcher diagnostics can name local files; show the home folder as ~.
        Err(error) => {
            let error = match std::env::var("HOME") {
                Ok(home) if home.len() > 1 => error.replace(&home, "~"),
                _ => error,
            };
            (tool_message(error, true), None)
        }
    }
}

/// Ends the session this connection started before it starts another, so a
/// retry with new options does not leave the old browser running.
pub(super) async fn end_started(base: &str, instance: Option<&str>, timeout: f64) {
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs_f64(timeout))
        .build()
    else {
        return;
    };
    let mut request = client
        .post(format!(
            "{}/api/session/actions",
            base.trim_end_matches('/')
        ))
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
