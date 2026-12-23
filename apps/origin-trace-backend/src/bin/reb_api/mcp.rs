//! `reb-api mcp`: the stdio MCP server that projects `protocol/openapi.json`
//! operations as tools. JSON-RPC dispatch lives here, the connection loop in
//! `serve`; each child module holds one part of the projection.
// Child modules call several of these as `super::name`.
use super::{
    CompletedExchange, ExchangeRequest, MEMORY_RESPONSE_BYTES, Operation, bounded_http_error,
    exchange, ignored_filters, read_only_eligible, reference_target, resolve, schema_validator,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[path = "mcp/admission.rs"]
mod admission;
#[path = "mcp/arguments.rs"]
mod arguments;
#[path = "mcp/call.rs"]
mod call;
#[path = "mcp/compact.rs"]
mod compact;
#[path = "mcp/content.rs"]
mod content;
#[path = "mcp/ended.rs"]
mod ended;
#[path = "mcp/fields.rs"]
mod fields;
#[path = "mcp/flights.rs"]
mod flights;
#[path = "mcp/guide.rs"]
mod guide;
#[path = "mcp/kept.rs"]
mod kept;
#[path = "mcp/link.rs"]
mod link;
#[path = "mcp/listing.rs"]
mod listing;
#[path = "mcp/paging.rs"]
mod paging;
#[path = "mcp/polled.rs"]
mod polled;
#[path = "mcp/results.rs"]
mod results;
#[path = "mcp/schema.rs"]
mod schema;
#[path = "mcp/serve.rs"]
mod serve;
#[path = "mcp/session.rs"]
mod session;
#[path = "mcp/summary.rs"]
mod summary;
#[path = "mcp/transport.rs"]
mod transport;

pub use admission::Admission;
use admission::refusal;
use call::{call_tool, unknown_tool};
use guide::instructions;
use listing::listed_tools;
pub use serve::serve;
use transport::{rpc_error, rpc_result};

const PROTOCOLS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];

/// The API document and its operations, which every call of a connection reads.
pub struct Catalog {
    pub spec: Value,
    pub ops: BTreeMap<String, Operation>,
}

struct Projection {
    inline_limit: usize,
    summary_string_chars: usize,
    message_limit: usize,
    /// The operation extension that names an operation's page parameters.
    page_extension: String,
    kept: kept::Room,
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
    let room = |name: &str| {
        policy["kept_answers"][name]
            .as_u64()
            .and_then(|room| usize::try_from(room).ok())
            .filter(|room| *room > 0)
            .ok_or("Unsupported MCP kept answers")
    };
    Ok(Projection {
        kept: kept::Room {
            answers: room("answers")?,
            bytes: room("bytes")?,
        },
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
    kept: &'a kept::Kept,
}

impl Connection<'_> {
    /// The instance the connection is bound to, or its address.
    fn backend(&self) -> &str {
        self.expected_instance.unwrap_or(self.base)
    }
}

/// The answer to one request, whichever session it is for.
async fn dispatch(
    spec: &Value,
    ops: &BTreeMap<String, Operation>,
    connection: Connection<'_>,
    initialized: &mut bool,
    message: &Value,
) -> Value {
    let admission = connection.admission;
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
                return rpc_error(id, -32602, unknown_tool(ops, name));
            };
            if let Some(refusal) = refusal(spec, admission, name, definition) {
                return rpc_error(id, -32602, refusal);
            }
            rpc_result(&id, call_tool(spec, ops, connection, &params).await)
        }
        "" => rpc_error(id, -32600, "Invalid Request"),
        _ => rpc_error(id, -32601, "Method not found"),
    }
}

#[cfg(test)]
#[path = "mcp/tests.rs"]
mod tests;
