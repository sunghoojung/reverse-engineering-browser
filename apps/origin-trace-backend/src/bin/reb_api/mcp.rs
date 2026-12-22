//! `reb-api mcp`: the stdio MCP server that projects `protocol/openapi.json`
//! operations as tools. The connection loop and JSON-RPC dispatch live here;
//! each child module holds one part of the projection.
// Child modules call several of these as `super::name`.
use super::{
    ExchangeRequest, Operation, bounded_http_error, exchange, ignored_filters, missing_parameter,
    read_only_eligible, reference_target, resolve, wait_allowance,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[path = "mcp/admission.rs"]
mod admission;
#[path = "mcp/call.rs"]
mod call;
#[path = "mcp/content.rs"]
mod content;
#[path = "mcp/guide.rs"]
mod guide;
#[path = "mcp/listing.rs"]
mod listing;
#[path = "mcp/paging.rs"]
mod paging;
#[path = "mcp/results.rs"]
mod results;
#[path = "mcp/schema.rs"]
mod schema;
#[path = "mcp/session.rs"]
mod session;
#[path = "mcp/summary.rs"]
mod summary;
#[path = "mcp/transport.rs"]
mod transport;

pub use admission::Admission;
use admission::{CONTENT_REFUSED, admitted};
use call::call_tool;
use guide::instructions;
use listing::{binary_response, listed_tools};
use results::tool_message;
use schema::{input_schema, schema_violation};
use session::{
    NOT_STARTED_HERE, Over, START_TOOL, Session, UNBOUND, end_started, is_gone, session_operations,
    start_session,
};
use transport::{
    Frame, decode_request, read_frame, request_id, retire, rpc_error, rpc_result, write_message,
};

const PROTOCOLS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];

struct Projection {
    inline_limit: usize,
    summary_string_chars: usize,
    message_limit: usize,
    /// The operation extension that names an operation's page parameters.
    page_extension: String,
}

fn supported_protocols() -> Value {
    Value::Array(PROTOCOLS.iter().copied().map(Value::from).collect())
}

fn projection(spec: &Value) -> Result<Projection, String> {
    let policy = spec
        .get("x-reb-mcp")
        .ok_or("OpenAPI document has no x-reb-mcp projection")?;
    if policy["transport"] != "stdio"
        || policy["tool_name"] != "operationId"
        || policy["default_tools"] != "read_only_eligible"
        || policy["binary_inline"] != false
        || policy["command"] != json!(["reb-api", "mcp"])
        || policy["effects_flag"] != "--allow-effects"
        || policy["oversized_json"] != "structural_summary"
        || policy["batching"] != false
        || policy["protocols"] != supported_protocols()
    {
        return Err("Unsupported x-reb-mcp projection".into());
    }
    let limit = policy["inline_json_limit_bytes"]
        .as_u64()
        .filter(|limit| (1..=1024 * 1024).contains(limit))
        .ok_or("Unsupported MCP inline limit")?;
    let summary_string_chars = policy["summary_string_chars"]
        .as_u64()
        .filter(|limit| (1..=512).contains(limit))
        .ok_or("Unsupported MCP summary string cap")?;
    // One stdio line has to hold a JSON-RPC envelope around the largest
    // documented request body. The cap is the contract, not an unbounded read.
    let message_limit = policy["message_limit_bytes"]
        .as_u64()
        .filter(|limit| (64 * 1024..=64 * 1024 * 1024).contains(limit))
        .ok_or("Unsupported MCP message limit")?;
    let page_extension = policy["page"]["extension"]
        .as_str()
        .filter(|name| name.starts_with("x-") && name.len() <= 64)
        .ok_or("Unsupported MCP page policy")?;
    Ok(Projection {
        inline_limit: limit as usize,
        summary_string_chars: summary_string_chars as usize,
        message_limit: message_limit as usize,
        page_extension: page_extension.to_owned(),
    })
}

#[derive(Clone, Copy)]
struct Connection<'a> {
    base: &'a str,
    admission: Admission,
    timeout: f64,
    expected_instance: Option<&'a str>,
}

async fn dispatch(
    spec: &Value,
    ops: &BTreeMap<String, Operation>,
    connection: Connection<'_>,
    initialized: &mut bool,
    message: &Value,
) -> Value {
    let admission = connection.admission;
    let allow_effects = admission.allow_effects;
    let id = message.get("id").cloned().unwrap_or(Value::Null);
    let method = message["method"].as_str().unwrap_or("");
    let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
    match method {
        "initialize" => {
            if *initialized {
                return rpc_error(id, -32600, "Server is already initialized");
            }
            *initialized = true;
            let requested = params["protocolVersion"].as_str().unwrap_or(PROTOCOLS[2]);
            let protocol = if PROTOCOLS.contains(&requested) {
                requested
            } else {
                PROTOCOLS[2]
            };
            rpc_result(
                &id,
                json!({
                    "protocolVersion": protocol,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {
                        "name": "origin-trace",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "instructions": instructions(admission)
                }),
            )
        }
        "ping" => rpc_result(&id, json!({})),
        _ if !*initialized => rpc_error(id, -32600, "Server not initialized. No request was sent"),
        "tools/list" => {
            if params
                .get("cursor")
                .is_some_and(|cursor| !(cursor.is_null() || cursor == ""))
            {
                return rpc_error(id, -32602, "This projection returns every tool in one page");
            }
            match listed_tools(spec, ops, admission) {
                Ok(tools) => rpc_result(&id, json!({"tools": tools})),
                Err(error) => rpc_error(id, -32603, error),
            }
        }
        "tools/call" => {
            if !params.is_object() {
                return rpc_error(id, -32602, "tools/call params must be an object");
            }
            let name = params["name"].as_str().filter(|name| !name.is_empty());
            let Some(name) = name else {
                return rpc_error(id, -32602, "Missing tool name. No request was sent");
            };
            let Some((_, _, definition)) = ops.get(name) else {
                return rpc_error(
                    id,
                    -32602,
                    "Unknown OpenAPI operationId. No request was sent",
                );
            };
            if !allow_effects && !read_only_eligible(spec, definition) {
                return rpc_error(
                    id,
                    -32602,
                    "Operation is outside the read-only OpenAPI projection. No request was sent",
                );
            }
            if !admitted(spec, admission, name, definition) {
                return rpc_error(id, -32602, CONTENT_REFUSED);
            }
            rpc_result(&id, call_tool(spec, ops, connection, &params).await)
        }
        "" => rpc_error(id, -32600, "Invalid Request"),
        _ => rpc_error(id, -32601, "Method not found"),
    }
}

/// A connection's API root, endpoint file and backend instance.
type Binding = (String, Option<std::path::PathBuf>, Option<String>);

/// Back to the session the connection was opened on, or to none.
fn go_home(home: &Option<Binding>, base: &mut Option<String>, guard: &mut super::McpEndpointGuard) {
    let (root, file, instance) = match home.clone() {
        Some((root, file, instance)) => (Some(root), file, instance),
        None => (None, None, None),
    };
    *base = root;
    guard.endpoint_file = file;
    guard.instance_id = instance;
    guard.retired = false;
}

fn over(session: &Option<Session>, why: Over, home: bool) -> String {
    session.as_ref().map_or_else(
        || UNBOUND.to_owned(),
        |session| format!("{} No request was sent.", session.over(why, home)),
    )
}

pub async fn serve(
    spec: &Value,
    ops: &BTreeMap<String, Operation>,
    mut base: Option<String>,
    admission: Admission,
    timeout: f64,
    mut endpoint_guard: super::McpEndpointGuard,
) -> Result<i32, Box<dyn std::error::Error>> {
    let Admission {
        allow_effects,
        allow_session_start,
        omit_content,
        ..
    } = admission;
    let projection = projection(spec)?;
    let listed = listed_tools(spec, ops, admission)?;
    let gated = session_operations(spec);
    // True while the bound session is one this connection started.
    let mut started_here = false;
    // The session this connection was opened on. Ending a session it started
    // returns it there, so an in-app agent goes back to the researcher's
    // evidence. Every later call is checked against that binding again.
    let home: Option<Binding> = base.clone().map(|base| {
        (
            base,
            endpoint_guard.endpoint_file.clone(),
            endpoint_guard.instance_id.clone(),
        )
    });
    // The session started last, and the answer while there is none.
    let mut session: Option<Session> = None;
    let mut unbound = UNBOUND.to_owned();
    // Each compiled schema costs several megabytes, so this eager check peaked
    // near 360 MB. The in-app agent starts this server on demand and needs that
    // to stay small: every call still compiles and enforces its own schema, and
    // the test suite compiles every listed schema.
    for tool in listed.iter().filter(|_| !omit_content) {
        jsonschema::validator_for(&tool["inputSchema"]).map_err(|error| {
            format!(
                "OpenAPI MCP input schema for {} did not compile: {error}",
                tool["name"].as_str().unwrap_or("unknown")
            )
        })?;
    }
    let stdin = std::io::stdin();
    let mut reader = std::io::BufReader::new(stdin.lock());
    let mut initialized = false;
    loop {
        let frame = read_frame(&mut reader, projection.message_limit)?;
        let bytes = match frame {
            Frame::Eof => return Ok(0),
            Frame::Empty => continue,
            Frame::Rejected(message) => {
                write_message(&rpc_error(Value::Null, -32700, message))?;
                continue;
            }
            Frame::Message(bytes) => bytes,
        };
        let message = match decode_request(&bytes) {
            Ok(message) => message,
            Err(message) => {
                let code = if message.starts_with("JSON-RPC") {
                    -32600
                } else {
                    -32700
                };
                write_message(&rpc_error(Value::Null, code, message))?;
                continue;
            }
        };
        if !message
            .as_object()
            .is_some_and(|object| object.contains_key("id"))
        {
            continue;
        }
        let id = match request_id(&message) {
            Ok(id) => id,
            Err(()) => {
                write_message(&rpc_error(Value::Null, -32600, "Invalid Request"))?;
                continue;
            }
        };
        if message["jsonrpc"].as_str() != Some("2.0") || !message["method"].is_string() {
            write_message(&rpc_error(id, -32600, "Invalid Request"))?;
            continue;
        }
        let tool = (message["method"] == "tools/call")
            .then(|| message["params"]["name"].as_str())
            .flatten();
        if let Some(name) = tool
            && gated.iter().any(|gated| gated == name)
        {
            if !(allow_effects && allow_session_start) {
                write_message(&rpc_error(
                    id,
                    -32602,
                    "Operation is outside this connection's projection. No request was sent",
                ))?;
                continue;
            }
            if initialized && base.is_some() && !started_here {
                write_message(&rpc_result(
                    &id,
                    tool_message(format!("{name} {NOT_STARTED_HERE}"), true),
                ))?;
                continue;
            }
        }
        if allow_effects && allow_session_start && tool == Some(START_TOOL) {
            if !initialized {
                write_message(&rpc_error(
                    id,
                    -32600,
                    "Server not initialized. No request was sent",
                ))?;
                continue;
            }
            if started_here && let Some(previous) = base.take() {
                end_started(&previous, endpoint_guard.instance_id.as_deref(), timeout).await;
                started_here = false;
                endpoint_guard.instance_id = None;
            }
            let (result, started) = start_session(spec, &message["params"]).await;
            #[cfg(unix)]
            if let Some(started) = started {
                session = Some(Session::of(&started));
                // The only rebinding: to the exact instance this call started.
                base = Some(started.endpoint.clone());
                endpoint_guard.rebind(started.endpoint_file, started.instance_id);
                started_here = true;
            }
            #[cfg(not(unix))]
            let _ = started;
            write_message(&rpc_result(&id, result))?;
            continue;
        }
        if matches!(
            message["method"].as_str(),
            Some("initialize" | "tools/list" | "tools/call")
        ) {
            // The session this connection started is its own to lose: a browser
            // closed by hand ends the session and never the connection.
            if started_here
                && let Some(current) = base.as_deref()
                && endpoint_guard.verify_endpoint(current).is_err()
            {
                unbound = over(&session, Over::Stopped, home.is_some());
                go_home(&home, &mut base, &mut endpoint_guard);
                started_here = false;
                if tool.is_some_and(|name| ops.contains_key(name)) {
                    write_message(&rpc_result(&id, tool_message(&*unbound, true)))?;
                    continue;
                }
            }
            let Some(current) = base.as_deref() else {
                if tool.is_some_and(|name| ops.contains_key(name)) {
                    write_message(&rpc_result(&id, tool_message(&*unbound, true)))?;
                    continue;
                }
                let response = dispatch(
                    spec,
                    ops,
                    Connection {
                        base: "",
                        admission,
                        timeout,
                        expected_instance: None,
                    },
                    &mut initialized,
                    &message,
                )
                .await;
                write_message(&response)?;
                continue;
            };
            if let Err(error) = endpoint_guard.verify_endpoint(current) {
                let response = if message["method"] == "tools/call" {
                    rpc_result(&id, tool_message(error, true))
                } else {
                    rpc_error(id, -32000, error)
                };
                return retire(&response);
            }
            // Preserve preflight rejection for unknown, hidden, binary and
            // invalid tools: live checks must not turn those into HTTP calls.
            let live_preflight = initialized
                && endpoint_guard.require_live
                && message["method"] == "tools/call"
                && message["params"]["name"]
                    .as_str()
                    .and_then(|name| ops.get(name))
                    .is_some_and(|(_, _, definition)| {
                        admitted(
                            spec,
                            admission,
                            message["params"]["name"].as_str().unwrap_or(""),
                            definition,
                        ) && !binary_response(definition)
                            && input_schema(spec, definition).is_ok_and(|schema| {
                                let empty = json!({});
                                schema_violation(
                                    &schema,
                                    message["params"].get("arguments").unwrap_or(&empty),
                                )
                                .is_ok_and(|error| error.is_none())
                            })
                    });
            if live_preflight {
                // Instance identity is checked before live admission so a
                // same-port replacement is retired instead of classified as idle.
                let health = match super::probe_mcp_health(current, timeout).await {
                    Ok(health) => health,
                    Err(error) => {
                        write_message(&rpc_result(&id, tool_message(error.to_string(), true)))?;
                        continue;
                    }
                };
                if let Err(error) = endpoint_guard.verify_instance(current, health.instance_id) {
                    return retire(&rpc_result(&id, tool_message(error, true)));
                }
                let tool_name = message["params"]["name"].as_str().unwrap_or("");
                // Ending must stay possible after capture expires or stops,
                // or an unrecorded browser would be left open.
                let ending = tool_name == "session_action"
                    && message["params"]["arguments"]["body"]["action"] == "end";
                if tool_name != "get_session_context"
                    && !ending
                    && let Some(refusal) = health.live_refusal
                {
                    let mut payload = tool_message(refusal.message.clone(), true);
                    payload["structuredContent"] = json!({
                        "code": refusal.code,
                        "error": refusal.message,
                        "details": {
                            "capture_mode": refusal.capture_mode,
                            "broker_connected": refusal.broker_connected
                        }
                    });
                    write_message(&rpc_result(&id, payload))?;
                    continue;
                }
            }
        }
        let mut response = dispatch(
            spec,
            ops,
            Connection {
                base: base.as_deref().unwrap_or(""),
                admission,
                timeout,
                expected_instance: endpoint_guard.instance_id.as_deref(),
            },
            &mut initialized,
            &message,
        )
        .await;
        // The browser can be closed while a call is under way, too.
        if started_here
            && response["result"]["isError"] == true
            && let Some(current) = base.as_deref()
        {
            let closed = response["result"]["content"][0]["text"]
                .as_str()
                .is_some_and(|text| text.contains("The capture browser is not running"));
            let patience = std::time::Duration::from_secs(if closed { 5 } else { 0 });
            if is_gone(&mut endpoint_guard, current, patience).await {
                unbound = over(&session, Over::Stopped, home.is_some());
                if let Some(session) = &session {
                    let error = response["result"]["content"][0]["text"]
                        .as_str()
                        .unwrap_or_default();
                    response["result"] = tool_message(
                        format!("{error} {}", session.over(Over::Stopped, home.is_some())),
                        true,
                    );
                }
                go_home(&home, &mut base, &mut endpoint_guard);
                started_here = false;
            }
        }
        // An ended session's backend is about to stop. Never send it more
        // work: wait for a new start, or retire the connection.
        if tool == Some("session_action")
            && message["params"]["arguments"]["body"]["action"] == "end"
            && response["result"]["isError"] == false
        {
            if allow_session_start {
                unbound = over(&session, Over::Ended, home.is_some());
                go_home(&home, &mut base, &mut endpoint_guard);
            } else {
                endpoint_guard.retired = true;
            }
            started_here = false;
        }
        write_message(&response)?;
    }
}

#[cfg(test)]
#[path = "mcp/tests.rs"]
mod tests;
