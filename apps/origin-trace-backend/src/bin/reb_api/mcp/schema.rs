//! Tool input schemas inlined from the OpenAPI document, and the check of call
//! arguments against them that runs before any request.
use super::content::hidden_parameters;
use super::listing::binary_response;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// The argument that reads one part of an answer too large to inline. The
/// projection answers it, so no request carries it.
pub(super) const PART: &str = "part";

/// Whether reading more of an answer may call the operation again: every GET,
/// and a POST that only analyzes what it is given.
pub(super) fn reads_parts(spec: &Value, definition: &Value) -> bool {
    !binary_response(definition)
        && (definition.get("requestBody").is_none() || super::read_only_eligible(spec, definition))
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
    let mut stack = BTreeSet::new();
    inline_schema(spec, schema, &mut stack)
}

/// MCP clients validate `inputSchema` on its own. OpenAPI `$ref` pointers and
/// `x-*` keywords are not part of that document, so component refs are inlined
/// and extension keywords are dropped. A cycle fails closed at startup.
fn inline_schema(
    spec: &Value,
    schema: &Value,
    stack: &mut BTreeSet<String>,
) -> Result<Value, String> {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        if schema.as_object().is_some_and(|object| object.len() != 1) {
            return Err(format!(
                "OpenAPI schema reference has sibling keywords: {reference}"
            ));
        }
        if !stack.insert(reference.to_owned()) {
            return Err(format!("Cyclic OpenAPI schema reference: {reference}"));
        }
        let target = super::reference_target(spec, reference)?;
        let inlined = inline_schema(spec, target, stack)?;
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
                object.insert(key.clone(), inline_schema(spec, value, stack)?);
            }
            Ok(Value::Object(object))
        }
        Value::Array(items) => items
            .iter()
            .map(|item| inline_schema(spec, item, stack))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        other => Ok(other.clone()),
    }
}

pub(super) fn input_schema(spec: &Value, definition: &Value) -> Result<Value, String> {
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
            // The parameter's own meaning comes first; a shared component
            // description such as Uint64String's format note follows it.
            if let (Some(description), Some(object)) = (
                parameter["description"]
                    .as_str()
                    .filter(|text| !text.is_empty()),
                schema.as_object_mut(),
            ) {
                let combined = match object.get("description").and_then(Value::as_str) {
                    Some(shared) if !shared.is_empty() => format!("{description} {shared}"),
                    _ => description.to_owned(),
                };
                object.insert("description".to_owned(), json!(combined));
            }
            if let Some(default) = definition["x-reb-mcp-defaults"].get(name)
                && let Some(object) = schema.as_object_mut()
            {
                object.insert("default".to_owned(), default.clone());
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
                client_schema(spec, schema)?
            },
        );
        required.push(json!("body"));
    }
    if reads_parts(spec, definition) {
        let part = json!({"type": "string", "maxLength": 4096,
            "description": "A part a cut answer named, to read on from it."});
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

pub(super) fn schema_violation(
    schema: &Value,
    arguments: &Value,
) -> Result<Option<String>, String> {
    let validator = jsonschema::validator_for(schema).map_err(|error| error.to_string())?;
    if validator.is_valid(arguments) {
        return Ok(None);
    }
    let mut paths = Vec::new();
    let mut unexpected = Vec::new();
    for error in validator.iter_errors(arguments) {
        if paths.len() == 8 {
            break;
        }
        // Argument names are the caller's own schema mistakes, never captured
        // values, so a misspelled filter can be named. Values are not echoed.
        if let jsonschema::error::ValidationErrorKind::AdditionalProperties { unexpected: names } =
            &error.kind
        {
            unexpected.extend(
                names
                    .iter()
                    .filter(|name| {
                        name.len() <= 64
                            && name
                                .bytes()
                                .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
                    })
                    .take(8)
                    .cloned(),
            );
        }
        let path = error.instance_path.to_string();
        paths.push(if path.is_empty() {
            "/".to_owned()
        } else {
            path
        });
    }
    let location = if paths.is_empty() {
        "/".to_owned()
    } else {
        paths.join(", ")
    };
    let unknown = if unexpected.is_empty() {
        String::new()
    } else {
        format!(" Unknown argument: {}.", unexpected.join(", "))
    };
    Ok(Some(format!(
        "Tool arguments do not match the OpenAPI input schema at {location}.{unknown} No request was sent"
    )))
}
