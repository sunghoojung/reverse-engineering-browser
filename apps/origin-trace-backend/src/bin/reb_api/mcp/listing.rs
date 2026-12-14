//! The tools/list projection: each admitted operation's name, title,
//! description, input schema and annotations.
use super::admission::{Admission, content_operations};
use super::schema::input_schema;
use super::session::{session_operations, session_start_tool};
use super::{Operation, projection, read_only_eligible};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) fn binary_response(definition: &Value) -> bool {
    definition["responses"]["200"]["content"]
        .get("application/octet-stream")
        .is_some()
}

pub(super) fn bounded_text(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

fn destructive_operation(definition: &Value) -> bool {
    let execution = &definition["x-reb-execution"];
    if execution["kind"] != "operation" {
        return true;
    }
    let Some(effects) = execution["effects"].as_array() else {
        return true;
    };
    if effects.iter().any(|effect| effect != "analysis") {
        return true;
    }
    execution["state_dependent_effects"]
        .as_array()
        .is_some_and(|items| {
            items.iter().any(|item| {
                item["effects"]
                    .as_array()
                    .is_none_or(|effects| effects.iter().any(|effect| effect != "analysis"))
            })
        })
}

/// Names each body action and its fields, so a client can build a valid
/// multiplexed request without first describing every action. Fields fixed to
/// true are confirmations the researcher must give, never defaults.
fn action_inputs(spec: &Value, definition: &Value) -> Option<String> {
    let body = super::resolve(
        spec,
        &definition["requestBody"]["content"]["application/json"]["schema"],
    )
    .ok()?;
    let mut actions = Vec::new();
    for variant in body.get("oneOf")?.as_array()? {
        let variant = super::resolve(spec, variant).ok()?;
        let name = variant["properties"]["action"]["const"].as_str()?;
        let required = variant["required"]
            .as_array()
            .map(|items| items.iter().filter_map(Value::as_str).collect::<Vec<_>>())
            .unwrap_or_default();
        let fields = variant["properties"]
            .as_object()?
            .iter()
            .filter(|(field, _)| *field != "action")
            .map(|(field, schema)| {
                if schema["const"] == true {
                    format!("{field}=true")
                } else if required.contains(&field.as_str()) {
                    field.clone()
                } else {
                    format!("{field}?")
                }
            })
            .collect::<Vec<_>>();
        actions.push(format!("{name}({})", fields.join(", ")));
    }
    Some(format!(
        "Body action is one of: {}. Fields ending in ? are optional; =true fields are explicit confirmations. Each action has its own effects; see reb-api describe {} --action NAME.",
        actions.join("; "),
        definition["operationId"].as_str().unwrap_or("OPERATION")
    ))
}

fn tool_description(spec: &Value, method: &str, path: &str, definition: &Value) -> String {
    let summary = definition["summary"]
        .as_str()
        .unwrap_or("Origin Trace operation");
    let description = definition["description"]
        .as_str()
        .filter(|text| *text != "Existing local research UI operation.")
        .unwrap_or("");
    let actions = action_inputs(spec, definition).unwrap_or_default();
    let notes = definition["x-reb-execution"]["notes"]
        .as_str()
        .unwrap_or("");
    let binary = if binary_response(definition) {
        "The MCP projection does not return this binary body. "
    } else {
        ""
    };
    let text = [summary, description, &actions, binary, notes]
        .iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .map(|part| {
            if part.ends_with('.') {
                part.to_owned()
            } else {
                format!("{part}.")
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    bounded_text(&format!("{text} ({method} {path})"), 2048)
}

/// An operation reaches beyond loopback when it, or one of its body actions,
/// declares network access, such as opening a page in the capture browser.
fn open_world(spec: &Value, definition: &Value) -> bool {
    let network = |execution: &Value| {
        execution["effects"]
            .as_array()
            .is_some_and(|effects| effects.iter().any(|effect| effect == "network-access"))
    };
    network(&definition["x-reb-execution"])
        || super::resolve(
            spec,
            &definition["requestBody"]["content"]["application/json"]["schema"],
        )
        .ok()
        .and_then(|body| body.get("oneOf")?.as_array().cloned())
        .is_some_and(|variants| {
            variants.iter().any(|variant| {
                super::resolve(spec, variant)
                    .is_ok_and(|variant| network(&variant["x-reb-execution"]))
            })
        })
}

pub(super) fn listed_tools(
    spec: &Value,
    ops: &BTreeMap<String, Operation>,
    admission: Admission,
) -> Result<Vec<Value>, String> {
    let gated = session_operations(spec);
    let content = content_operations(spec);
    let mut listed = tools(spec, ops, admission.allow_effects)?
        .into_iter()
        .filter(|tool| {
            admission.allow_session_start || !gated.iter().any(|name| tool["name"] == name.as_str())
        })
        .filter(|tool| {
            admission.allow_content || !content.iter().any(|name| tool["name"] == name.as_str())
        })
        .collect::<Vec<_>>();
    if admission.allow_effects && admission.allow_session_start {
        listed.push(session_start_tool(spec)?);
    }
    Ok(listed)
}

pub(super) fn tools(
    spec: &Value,
    ops: &BTreeMap<String, Operation>,
    allow_effects: bool,
) -> Result<Vec<Value>, String> {
    let _ = projection(spec)?;
    let mut tools = Vec::new();
    for (id, (method, path, definition)) in ops {
        if !allow_effects && !read_only_eligible(spec, definition) {
            continue;
        }
        let read_only = read_only_eligible(spec, definition);
        let mut tool = json!({
            "name": id,
            "description": tool_description(spec, method, path, definition),
            "inputSchema": input_schema(spec, definition)?,
            "annotations": {
                "readOnlyHint": read_only,
                "destructiveHint": destructive_operation(definition),
                "openWorldHint": open_world(spec, definition)
            }
        });
        if let Some(summary) = definition["summary"]
            .as_str()
            .filter(|text| !text.is_empty())
        {
            tool["title"] = json!(bounded_text(summary, 128));
        }
        if read_only && tool["annotations"]["destructiveHint"] == true {
            return Err(format!(
                "Read-only operation {id} cannot advertise a destructive MCP hint"
            ));
        }
        tools.push(tool);
    }
    Ok(tools)
}
