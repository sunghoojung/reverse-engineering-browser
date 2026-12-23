//! The embedded OpenAPI document read as a catalog: operations by ID,
//! references and the components a description needs, and the read-only
//! classification that `call --read-only` and the MCP projection share.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn specification() -> Result<Value, serde_json::Error> {
    serde_json::from_str(include_str!("../../../../../protocol/openapi.json"))
}
pub(super) type Operation = (String, String, Value);
pub(super) fn operations(spec: &Value) -> Result<BTreeMap<String, Operation>, String> {
    let mut result = BTreeMap::new();
    let paths = spec["paths"]
        .as_object()
        .ok_or("OpenAPI paths must be an object")?;
    for (path, item) in paths {
        for (method, definition) in item
            .as_object()
            .ok_or("OpenAPI path item must be an object")?
        {
            if ["get", "post", "put", "patch", "delete"].contains(&method.as_str()) {
                let id = definition["operationId"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| format!("Missing operation ID: {method} {path}"))?;
                if result
                    .insert(
                        id.to_owned(),
                        (method.to_uppercase(), path.clone(), definition.clone()),
                    )
                    .is_some()
                {
                    return Err(format!("Duplicate operation ID: {id}"));
                }
            }
        }
    }
    Ok(result)
}
pub(super) fn reference_target<'a>(spec: &'a Value, reference: &str) -> Result<&'a Value, String> {
    let pointer = reference
        .strip_prefix('#')
        .filter(|pointer| pointer.starts_with("/components/"))
        .ok_or_else(|| format!("Unsupported OpenAPI reference: {reference}"))?;
    spec.pointer(pointer)
        .ok_or_else(|| format!("Unresolved OpenAPI reference: {reference}"))
}
pub(super) fn resolve<'a>(spec: &'a Value, mut value: &'a Value) -> Result<&'a Value, String> {
    let mut visited = BTreeSet::new();
    while let Some(reference) = value.get("$ref") {
        let reference = reference.as_str().ok_or("OpenAPI $ref must be a string")?;
        if !visited.insert(reference) {
            return Err(format!("Cyclic OpenAPI reference alias: {reference}"));
        }
        value = reference_target(spec, reference)?;
    }
    Ok(value)
}
pub(super) fn references(value: &Value) -> Result<BTreeSet<String>, String> {
    let mut result = BTreeSet::new();
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
            Value::Object(fields) => {
                for (key, value) in fields {
                    if matches!(key.as_str(), "$ref" | "x-result-schema") {
                        result.insert(
                            value
                                .as_str()
                                .ok_or_else(|| format!("OpenAPI {key} must be a string"))?
                                .to_owned(),
                        );
                    } else {
                        pending.push(value);
                    }
                }
            }
            Value::Array(values) => pending.extend(values),
            _ => {}
        }
    }
    Ok(result)
}
pub(super) fn include_components(spec: &Value, detail: &mut Value) -> Result<(), String> {
    let mut pending = references(detail)?;
    let mut included = BTreeSet::new();
    let mut components = json!({});
    while let Some(reference) = pending.pop_first() {
        reference_target(spec, &reference)?;
        let parts = reference.split('/').collect::<Vec<_>>();
        if parts.len() < 4 || parts[2].is_empty() || parts[3].is_empty() {
            return Err(format!("Invalid OpenAPI component reference: {reference}"));
        }
        let root = parts[..4].join("/");
        if included.insert(root.clone()) {
            // Copy each owning component once. Internal $defs and recursive refs
            // retain their original pointers without exponential inline expansion.
            let component = reference_target(spec, &root)?;
            pending.extend(references(component)?);
            let section = parts[2].replace("~1", "/").replace("~0", "~");
            let name = parts[3].replace("~1", "/").replace("~0", "~");
            components[section][name] = component.clone();
        }
    }
    detail["components"] = components;
    Ok(())
}
/// The description as text, with what a caller needs to make the call before the
/// response and error schemas, which run to tens of thousands of characters.
pub(super) fn describe_text(detail: &Value) -> Result<String, serde_json::Error> {
    const FIRST: [&str; 7] = [
        "operationId",
        "method",
        "path",
        "parameters",
        "requestBody",
        "summary",
        "description",
    ];
    const LAST: [&str; 2] = ["responses", "components"];
    let Some(fields) = detail.as_object() else {
        return serde_json::to_string_pretty(detail);
    };
    let first = FIRST
        .iter()
        .filter(|key| fields.contains_key(**key))
        .copied();
    let middle = fields
        .keys()
        .map(String::as_str)
        .filter(|key| !FIRST.contains(key) && !LAST.contains(key));
    let last = LAST
        .iter()
        .filter(|key| fields.contains_key(**key))
        .copied();
    let entries = first
        .chain(middle)
        .chain(last)
        .map(|key| {
            let value = serde_json::to_string_pretty(&fields[key])?;
            Ok(format!(
                "  {}: {}",
                Value::from(key),
                value.replace('\n', "\n  ")
            ))
        })
        .collect::<Result<Vec<_>, serde_json::Error>>()?;
    Ok(format!("{{\n{}\n}}", entries.join(",\n")))
}

/// Names the missing parameter and every parameter the operation takes, so a
/// caller who used an answer's field name can correct it at once.
pub(super) fn missing_parameter(definition: &Value, missing: &str) -> String {
    let taken = definition["parameters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|parameter| {
            let name = parameter["name"].as_str()?;
            Some(if parameter["required"] == true {
                format!("{name} (required)")
            } else {
                name.to_owned()
            })
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("Missing parameter: \"{missing}\". The parameters are: {taken}")
}

pub(super) fn describe(
    spec: &Value,
    operation: &Operation,
    action: Option<&str>,
) -> Result<Value, String> {
    let (method, path, definition) = operation;
    let policy = spec
        .get("x-reb-execution-policy")
        .filter(|policy| {
            policy["version"] == 1
                && policy["advisory"] == true
                && policy["automatic_retry"] == "never"
                && policy["idempotence"] == "unproven"
        })
        .ok_or("Missing or unsupported execution policy")?;
    let mut detail = definition.clone();
    detail["x-reb-execution-policy"] = policy.clone();
    detail["method"] = json!(method);
    detail["path"] = json!(path);
    for key in ["summary", "description", "requestBody", "responses"] {
        detail[key] = definition[key].clone();
    }
    detail["parameters"] = definition.get("parameters").cloned().unwrap_or(json!([]));
    let schema = resolve(
        spec,
        &definition["requestBody"]["content"]["application/json"]["schema"],
    )?;
    let mut actions = Vec::new();
    let mut variants = BTreeMap::new();
    if let Some(one_of) = schema.get("oneOf") {
        for variant in one_of.as_array().ok_or("OpenAPI oneOf must be an array")? {
            if let Some(name) = resolve(spec, variant)?["properties"]["action"]["const"].as_str() {
                actions.push(name);
                if variants.insert(name, variant).is_some() {
                    return Err(format!("Duplicate action discriminator: {name}"));
                }
            }
        }
    }
    if !actions.is_empty() {
        detail["actions"] = json!(actions);
    }
    if let Some(action) = action {
        let variant = variants.get(action).ok_or_else(|| {
            format!(
                "Unknown action: {action} for operation {}",
                definition["operationId"]
            )
        })?;
        // Keep the operation's common guards, locality and body limits intact.
        // Missing action metadata must not inherit an apparently safe default.
        let execution = resolve(spec, variant)?
            .get("x-reb-execution")
            .filter(|value| value["kind"] == "action")
            .ok_or_else(|| {
                format!("Missing or unsupported execution metadata for action: {action}")
            })?;
        detail["x-reb-selected-action-execution"] = execution.clone();
        let mut selected = schema.clone();
        selected["oneOf"] = json!([variant]);
        detail["requestBody"]["content"]["application/json"]["schema"] = selected;
        detail["action"] = json!(action);
        let response = resolve(
            spec,
            &definition["responses"]["200"]["content"]["application/json"]["schema"],
        )?;
        if let Some(results) = response.get("x-action-results") {
            let result = results
                .get(action)
                .ok_or_else(|| format!("Missing response schema for action: {action}"))?;
            let mut selected = response.clone();
            selected["oneOf"] = json!([result]);
            selected["x-action-results"] = json!({action: result});
            detail["responses"]["200"]["content"]["application/json"]["schema"] = selected;
        }
    }
    include_components(spec, &mut detail)?;
    Ok(detail)
}

/// Compiles a schema of the embedded contract for one check.
///
/// The schema is reached through a reference, because `validator_for` first
/// checks what it is given against the meta-schema. It does that with a
/// validator it keeps until the process ends, which gains a copy of the whole
/// meta-schema for each new nesting of keywords it meets: over 500 MB for the
/// tools of this API. Behind a reference a schema is compiled without that
/// check, and one that cannot be compiled still fails here. The listing tests
/// check every schema this program compiles against the meta-schema.
pub(super) fn schema_validator(schema: &Value) -> Result<jsonschema::Validator, String> {
    jsonschema::validator_for(&json!({
        "$ref": "#/components/schema",
        "components": {"schema": schema},
    }))
    .map_err(|error| error.to_string())
}

// The embedded, reviewed catalog is the only authority for this opt-in guard.
// Do not classify by HTTP verb: some GETs control browsers or write caches,
// while package comparison POSTs only analyze supplied data. Unknown metadata
// fails closed. Output files and incidental server activity are not sandboxed.
pub(super) fn read_only_eligible(spec: &Value, definition: &Value) -> bool {
    let policy = &spec["x-reb-execution-policy"];
    if policy["version"] != 1
        || policy["advisory"] != true
        || policy["automatic_retry"] != "never"
        || policy["idempotence"] != "unproven"
    {
        return false;
    }
    let execution = &definition["x-reb-execution"];
    let Some(schema) = spec.pointer("/components/schemas/RebExecutionMetadata") else {
        return false;
    };
    schema_validator(schema).is_ok_and(|validator| validator.is_valid(execution))
        && execution["kind"] == "operation"
        && execution["effects"]
            .as_array()
            .is_some_and(|effects| effects.iter().all(|effect| effect == "analysis"))
        && ["state_dependent_effects", "uncertainties", "confirmations"]
            .iter()
            .all(|field| execution[field].as_array().is_some_and(Vec::is_empty))
        && execution["state_dependent_confirmations"]
            .as_array()
            .is_none_or(Vec::is_empty)
}

pub(super) fn discovery(spec: &Value, ops: &BTreeMap<String, Operation>) -> Value {
    json!({
        "format": "reb-api-discovery-v1",
        "execution_policy": spec["x-reb-execution-policy"],
        "operations": ops.iter().map(|(id, (method, path, definition))| json!({
            "operation_id": id,
            "method": method,
            "path": path,
            "summary": definition["summary"],
            "execution": definition["x-reb-execution"],
            "read_only_eligible": read_only_eligible(spec, definition),
        })).collect::<Vec<_>>()
    })
}
