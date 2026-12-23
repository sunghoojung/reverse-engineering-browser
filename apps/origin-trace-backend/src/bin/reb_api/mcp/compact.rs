//! What `tools/list` shows of an input schema. Every client reads the whole
//! list before its first call, so each fact is in it once: what the workflow
//! guide says for every tool, what a type already says and what a refusal
//! names are left out. A call is checked against the full schema
//! (`schema::input_schema`), so a listed one is never stricter.
use super::arguments::{UNLISTED, digits, names_of};
use super::schema::PART;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// The largest value of a 32-bit field: a bound of the type, not of the call.
const U32_MAX: u64 = u32::MAX as u64;

/// `x-reb-mcp.list`: the shorter texts of long tools and parameters, and the
/// request documents that are named instead of spelled out.
pub(super) fn policy(spec: &Value) -> &Value {
    &spec["x-reb-mcp"]["list"]
}

/// The listed form of the checked schema of tool `name`.
pub(super) fn listed(spec: &Value, name: &str, checked: &Value) -> Value {
    let mut said = BTreeSet::new();
    let mut listed = compact("", checked, &mut said);
    listed["additionalProperties"] = checked["additionalProperties"].clone();
    // The tool's own description says what the call does.
    if let Some(root) = listed.as_object_mut() {
        root.remove("description");
    }
    let texts = &policy(spec)["fields"][name];
    if let Some(properties) = listed["properties"].as_object_mut() {
        properties.remove(UNLISTED);
        for (field, schema) in properties {
            if let Some(text) = texts[field].as_str() {
                schema["description"] = json!(text);
            }
            // The guide says what it is for.
            if field == PART {
                *schema = json!({"type": "string"});
            }
        }
    }
    listed
}

/// `schema` without what a caller does not need. `said` holds the texts the
/// tool has given, each with the name of its field.
fn compact(field: &str, schema: &Value, said: &mut BTreeSet<(String, String)>) -> Value {
    let Some(keywords) = schema.as_object() else {
        return schema.clone();
    };
    let mut kept = Map::new();
    let list = schema["pattern"].as_str().and_then(names_of);
    for (keyword, value) in keywords {
        let keep = match keyword.as_str() {
            "title" | "minLength" | "maxLength" | "additionalProperties" => false,
            // Its description names them.
            "pattern" => {
                !digits(schema)
                    && !list.as_ref().is_some_and(|names| {
                        let text = schema["description"].as_str().unwrap_or("");
                        names.iter().all(|name| text.contains(name))
                    })
            }
            "minimum" => *value != 0,
            "maximum" => value.as_u64().is_none_or(|maximum| maximum < U32_MAX),
            "required" => value.as_array().is_some_and(|names| !names.is_empty()),
            _ => true,
        };
        if !keep {
            continue;
        }
        let value = match (keyword.as_str(), value) {
            ("description", Value::String(text)) => {
                let text = text.as_str();
                if !said.insert((field.to_owned(), text.to_owned())) {
                    continue;
                }
                json!(text)
            }
            ("properties", Value::Object(fields)) => fields
                .iter()
                .map(|(name, schema)| (name.clone(), compact(name, schema, said)))
                .collect::<Map<_, _>>()
                .into(),
            ("oneOf" | "anyOf" | "allOf" | "prefixItems", Value::Array(forms)) => forms
                .iter()
                .map(|form| compact(field, form, said))
                .collect(),
            // Not "not": a rule left out there would refuse more.
            ("items", value) => compact(field, value, said),
            (_, value) => value.clone(),
        };
        kept.insert(keyword.clone(), value);
    }
    Value::Object(kept)
}
