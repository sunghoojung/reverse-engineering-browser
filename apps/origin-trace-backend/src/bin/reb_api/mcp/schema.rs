//! Tool input schemas inlined from the OpenAPI document.
use super::compact;
use super::content::hidden_parameters;
use super::listing::binary_response;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// The argument that reads one part of an answer too large to inline. No
/// request carries it: a read is sent again and its answer read from there,
/// and the answer of a call with effects is kept (`kept`).
pub(super) const PART: &str = "part";

/// Whether reading more of an answer may call the operation again: every GET,
/// and a POST that only analyzes what it is given.
pub(super) fn reads_again(spec: &Value, definition: &Value) -> bool {
    definition.get("requestBody").is_none() || super::read_only_eligible(spec, definition)
}

/// The arguments `x-reb-mcp-defaults` has the projection send when a call
/// leaves them out.
pub(super) fn defaults(definition: &Value) -> impl Iterator<Item = (String, String)> {
    definition["x-reb-mcp-defaults"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| {
            let text = value.as_str().map(str::to_owned);
            (name.clone(), text.unwrap_or_else(|| value.to_string()))
        })
}

pub(super) fn client_schema(spec: &Value, schema: &Value) -> Result<Value, String> {
    inline_schema(spec, schema, &Value::Null, &mut BTreeSet::new())
}

/// MCP clients validate `inputSchema` on its own. OpenAPI `$ref` pointers and
/// `x-*` keywords are not part of that document, so component refs are inlined
/// and extension keywords are dropped. A cycle fails closed at startup. A
/// reference that `documents` names is listed as an object with that text.
fn inline_schema(
    spec: &Value,
    schema: &Value,
    documents: &Value,
    stack: &mut BTreeSet<String>,
) -> Result<Value, String> {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        if schema.as_object().is_some_and(|object| object.len() != 1) {
            return Err(format!(
                "OpenAPI schema reference has sibling keywords: {reference}"
            ));
        }
        if let Some(text) = documents[reference].as_str() {
            return Ok(json!({"type": "object", "description": text}));
        }
        if !stack.insert(reference.to_owned()) {
            return Err(format!("Cyclic OpenAPI schema reference: {reference}"));
        }
        let target = super::reference_target(spec, reference)?;
        let inlined = inline_schema(spec, target, documents, stack)?;
        stack.remove(reference);
        return Ok(inlined);
    }
    match schema {
        Value::Object(fields) => {
            let mut object = Map::new();
            for (key, value) in fields {
                if key.starts_with("x-") {
                    continue;
                }
                object.insert(key.clone(), inline_schema(spec, value, documents, stack)?);
            }
            Ok(Value::Object(object))
        }
        Value::Array(items) => items
            .iter()
            .map(|item| inline_schema(spec, item, documents, stack))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        other => Ok(other.clone()),
    }
}

/// Whether the HTTP API takes this parameter as `1` or `0`.
pub(super) fn is_switch(schema: &Value) -> bool {
    schema["enum"] == json!(["0", "1"])
}

/// A `1` or `0` of the HTTP API as the tools list it: the boolean that every
/// other switch is. `call` sends it as the API takes it.
fn switch(mut schema: Value) -> Value {
    let Some(object) = schema.as_object_mut() else {
        return schema;
    };
    object.remove("enum");
    object.insert("type".to_owned(), json!("boolean"));
    if let Some(default) = object.get_mut("default") {
        *default = json!(*default == "1");
    }
    if let Some(Value::String(text)) = object.get_mut("description") {
        for (digit, word) in [("1 ", "true "), ("0 ", "false ")] {
            if let Some(rest) = text.strip_prefix(digit) {
                *text = format!("{word}{rest}");
            }
        }
    }
    schema
}

/// The input schema a call is checked against.
pub(super) fn input_schema(spec: &Value, definition: &Value) -> Result<Value, String> {
    assemble(spec, definition, &Value::Null)
}

/// The input schema `tools/list` shows: a shorter one that is never stricter.
pub(super) fn listed_schema(spec: &Value, definition: &Value) -> Result<Value, String> {
    let schema = assemble(spec, definition, &compact::policy(spec)["documents"])?;
    let name = definition["operationId"].as_str().unwrap_or("");
    Ok(compact::listed(spec, name, &schema))
}

fn assemble(spec: &Value, definition: &Value, documents: &Value) -> Result<Value, String> {
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    let hidden = hidden_parameters(spec, definition["operationId"].as_str().unwrap_or(""));
    if let Some(parameters) = definition.get("parameters").and_then(Value::as_array) {
        for parameter in parameters {
            let name = parameter["name"]
                .as_str()
                .filter(|name| !name.is_empty())
                .ok_or("OpenAPI parameter name must be a non-empty string")?;
            // The admission sets it, so a model cannot.
            if hidden.contains(&name) {
                continue;
            }
            if name == "body" && definition.get("requestBody").is_some() {
                return Err(format!(
                    "OpenAPI operation {} uses both a body parameter and a request body",
                    definition["operationId"].as_str().unwrap_or("unknown")
                ));
            }
            let mut schema = if parameter
                .get("schema")
                .is_some_and(|schema| !schema.is_null())
            {
                client_schema(spec, &parameter["schema"])?
            } else {
                json!({"type": "string"})
            };
            // The parameter's own meaning, not the format note of a shared
            // component such as Uint64String: a refusal names the format.
            if let (Some(description), Some(object)) =
                (parameter["description"].as_str(), schema.as_object_mut())
            {
                object.insert("description".to_owned(), json!(description));
            }
            if let Some(default) = definition["x-reb-mcp-defaults"].get(name)
                && let Some(object) = schema.as_object_mut()
            {
                object.insert("default".to_owned(), default.clone());
            }
            if is_switch(&schema) {
                schema = switch(schema);
            }
            if parameter["required"] == true {
                required.push(json!(name));
            }
            properties.insert(name.to_owned(), schema);
        }
    }
    if definition.get("requestBody").is_some() {
        let schema = &definition["requestBody"]["content"]["application/json"]["schema"];
        properties.insert(
            "body".to_owned(),
            if schema.is_null() {
                json!({"type": "object"})
            } else {
                inline_schema(spec, schema, documents, &mut BTreeSet::new())?
            },
        );
        required.push(json!("body"));
    }
    if !binary_response(definition) {
        let part = json!({"type": "string", "maxLength": 4096});
        if properties.insert(PART.to_owned(), part).is_some() {
            return Err(format!(
                "OpenAPI operation {} already has a part parameter",
                definition["operationId"].as_str().unwrap_or("unknown")
            ));
        }
    }
    Ok(json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    }))
}
