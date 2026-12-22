//! Halving a paged operation's page parameters until its result fits the
//! inline limit, with each smaller page pinned to the document it continues.
use super::schema::client_schema;
use serde_json::Value;
use std::collections::BTreeMap;

/// Rounds of page halving before the structural summary takes over: a page
/// parameter of 2^20 or less reaches 1 well within it.
pub(super) const MAX_PAGE_ROUNDS: usize = 24;

/// Whether a success body would not be inlined: over the limit compact, or
/// pretty-printed as the tool result is.
pub(super) fn oversized(bytes: &[u8], limit: usize) -> bool {
    if bytes.len() > limit {
        return true;
    }
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .and_then(|value| serde_json::to_string_pretty(&value).ok())
        .is_some_and(|pretty| pretty.len() > limit)
}

/// The query parameters that say how much one answer holds, which a structural
/// summary names so the caller knows what to lower.
pub(super) fn page_sizes(definition: &Value) -> Vec<&str> {
    let parameters = definition["parameters"].as_array().into_iter().flatten();
    parameters
        .filter(|parameter| parameter["in"] == "query")
        .filter_map(|parameter| parameter["name"].as_str())
        .filter(|name| {
            matches!(*name, "limit" | "length" | "line_count") || name.ends_with("_limit")
        })
        .collect()
}

/// The page parameters an operation declares under the projection's page
/// extension, each halved from its current value (the one given, or the
/// parameter's schema default) down to 1. `None` when the operation declares
/// none or every one is already 1: the result cannot be made smaller by
/// paging, and the structural summary applies.
pub(super) fn shrunk_pages(
    extension: &str,
    definition: &Value,
    params: &BTreeMap<String, String>,
) -> Option<BTreeMap<String, String>> {
    let names = definition[extension]["parameters"].as_array()?;
    let mut shrunk = params.clone();
    let mut changed = false;
    for name in names.iter().filter_map(Value::as_str) {
        let default = definition["parameters"]
            .as_array()
            .and_then(|list| list.iter().find(|parameter| parameter["name"] == name))
            .and_then(|parameter| parameter["schema"]["default"].as_u64())
            .unwrap_or(1);
        let current = params
            .get(name)
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(default);
        if current > 1 {
            shrunk.insert(name.to_owned(), (current / 2).to_string());
            changed = true;
        }
    }
    changed.then_some(shrunk)
}

/// Sets each query parameter an operation pins under the page extension to
/// the same-named mapping's field of the result being discarded, so a smaller
/// page continues that document instead of asking for a new one: a browser
/// snapshot paged again reads the stored walk rather than walking the page
/// once per round. A field is pinned only when its value is valid against
/// that query parameter's declared schema; otherwise the parameter is left as
/// it was, and the smaller page is asked for as a new request.
pub(super) fn pin_pages(
    spec: &Value,
    extension: &str,
    definition: &Value,
    discarded: &[u8],
    params: &mut BTreeMap<String, String>,
) {
    let Some(pins) = definition[extension]["pin"].as_object() else {
        return;
    };
    let Ok(result) = serde_json::from_slice::<Value>(discarded) else {
        return;
    };
    for (parameter, field) in pins {
        let Some(value) = field.as_str().map(|field| &result[field]) else {
            continue;
        };
        let valid = definition["parameters"]
            .as_array()
            .and_then(|list| {
                list.iter().find(|declared| {
                    declared["name"] == parameter.as_str() && declared["in"] == "query"
                })
            })
            .and_then(|declared| client_schema(spec, &declared["schema"]).ok())
            .and_then(|schema| jsonschema::validator_for(&schema).ok())
            .is_some_and(|validator| validator.is_valid(value));
        let text = match value {
            Value::String(text) if valid => text.clone(),
            Value::Number(number) if valid => number.to_string(),
            _ => continue,
        };
        params.insert(parameter.clone(), text);
    }
}
