//! Captured content kept from the model provider below Full access: the
//! refusals, the parameters only the projection sets, and the omission of
//! content fields from results.
use serde_json::{Value, json};

pub(super) const ANALYST_ARTIFACT_REFUSED: &str = "An analyst run that names a selected artifact reads its stored bytes, which are captured content, so it needs --allow-content. Run it without selected_artifact, or open it in Origin Trace.";
pub(super) const SOURCE_FORMAT_BODY_REFUSED: &str = "get_source_format returns JavaScript artifacts only through MCP. A request or response body is not returned to a model; open it in Origin Trace.";

/// Fails closed: only a layout that names a JavaScript artifact may be inlined.
pub(super) fn source_format_body(bytes: &[u8]) -> bool {
    serde_json::from_slice::<Value>(bytes)
        .map_or(true, |document| document["source"]["kind"] != "javascript")
}

/// The parameters `x-reb-mcp.credential_values` and `x-reb-mcp.page_text`
/// name for operation `name`. They are left out of the tool's input schema,
/// so a call that passes one is refused, and the projection sets each itself
/// only with `--allow-content`.
pub(super) fn hidden_parameters<'a>(spec: &'a Value, name: &str) -> Vec<&'a str> {
    ["credential_values", "page_text"]
        .iter()
        .filter_map(|key| {
            let policy = &spec["x-reb-mcp"][*key];
            let listed = policy["operations"]
                .as_array()
                .is_some_and(|operations| operations.iter().any(|listed| listed == name));
            (policy["flag"] == "--allow-content" && listed)
                .then(|| policy["parameter"].as_str())
                .flatten()
        })
        .collect()
}

pub(super) fn omitted_content_key(name: &str) -> bool {
    matches!(
        name,
        "original_source"
            | "transformed_source"
            | "deobfuscated_source"
            | "source_text"
            | "representation"
            | "bytecode"
            | "bytecode_preview"
            | "module_bytes"
            | "base64"
            | "disassembly"
    )
}

pub(super) fn omitted_string_key(name: &str) -> bool {
    omitted_content_key(name)
        || matches!(
            name,
            "text"
                | "body"
                | "source"
                | "code"
                | "script"
                | "payload"
                | "content"
                | "hex"
                | "preview"
                | "literal"
                | "expression"
                | "raw"
                | "value"
        )
}

pub(super) fn string_omission(text: &str) -> Value {
    json!({
        "omitted": "string",
        "chars": text.chars().count(),
        "bytes": text.len()
    })
}

pub(super) fn content_omission(value: &Value) -> Value {
    match value {
        Value::String(text) => json!({
            "omitted": "content",
            "chars": text.chars().count(),
            "bytes": text.len()
        }),
        Value::Array(items) => json!({"omitted": "content", "count": items.len()}),
        Value::Object(fields) => json!({"omitted": "content", "keys": fields.len()}),
        other => other.clone(),
    }
}

pub(super) fn short_string(text: &str, limit: usize) -> bool {
    let mut count = 0usize;
    for character in text.chars() {
        if character.is_control() {
            return false;
        }
        count += 1;
        if count > limit {
            return false;
        }
    }
    true
}

/// The omissions of a structural summary, applied to a document of any size.
/// Every row and identifier stays, so an in-app agent can still cite evidence,
/// but source, bytecode, bodies and long strings never reach its provider. A
/// small response is otherwise inlined whole.
/// `page_keys` are the extra keys one operation declares as page content in
/// `x-reb-mcp.paused_values`. A property name read out of a paused page can
/// carry a secret as well as its value, so it is omitted with the values.
/// `kept_key` is the member that holds a researcher's own text in this
/// operation (`researcher_text_key`); it is kept whole.
/// With `fields` false only those keys are omitted: that is the case of a
/// caller that may read stored content but is not allowed values out of a
/// paused page.
pub(super) fn omit_content_fields(
    value: &Value,
    key: Option<&str>,
    string_chars: usize,
    page_keys: &[String],
    kept_key: Option<&str>,
    fields: bool,
) -> Value {
    if key.is_some() && key == kept_key {
        return value.clone();
    }
    if fields && key.is_some_and(omitted_content_key) {
        return content_omission(value);
    }
    let page_key = key.is_some_and(|name| page_keys.iter().any(|listed| listed == name));
    match value {
        Value::String(text)
            if page_key
                || (fields
                    && (key.is_some_and(omitted_string_key)
                        || !short_string(text, string_chars))) =>
        {
            string_omission(text)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| {
                    omit_content_fields(item, key, string_chars, page_keys, kept_key, fields)
                })
                .collect(),
        ),
        Value::Object(fields_of) => Value::Object(
            fields_of
                .iter()
                .map(|(name, child)| {
                    (
                        name.clone(),
                        omit_content_fields(
                            child,
                            Some(name),
                            string_chars,
                            page_keys,
                            kept_key,
                            fields,
                        ),
                    )
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The member `x-reb-mcp.researcher_text` declares for operation `name`: text
/// a researcher or agent wrote, returned at every level however long it is.
/// It is named per operation, so a captured document cannot use the member to
/// pass its own text.
pub(super) fn researcher_text_key<'a>(spec: &'a Value, name: &str) -> Option<&'a str> {
    let policy = &spec["x-reb-mcp"]["researcher_text"];
    policy["operations"]
        .as_array()?
        .iter()
        .any(|listed| listed == name)
        .then(|| policy["key"].as_str())
        .flatten()
}

/// The page-content keys `name` declares, empty for every other operation.
pub(super) fn paused_value_keys(spec: &Value, name: &str) -> Vec<String> {
    policy_keys(spec, "paused_values", name)
}

/// The keys an `x-reb-mcp` policy gated on `--allow-content` declares for
/// operation `name`, empty for every other operation.
pub(super) fn policy_keys(spec: &Value, policy: &str, name: &str) -> Vec<String> {
    let policy = &spec["x-reb-mcp"][policy];
    if policy["flag"] != "--allow-content"
        || !policy["operations"]
            .as_array()
            .is_some_and(|operations| operations.iter().any(|listed| listed == name))
    {
        return Vec::new();
    }
    policy["keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|key| key.as_str().map(str::to_owned))
        .collect()
}

/// Replaces every value under one of `keys` with a bare content marker. Unlike
/// a string omission it keeps no length: the length of a short return value,
/// or the digest of a few memory bytes, is enough to recover it.
pub(super) fn drop_keys(value: &Value, keys: &[String]) -> Value {
    match value {
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| drop_keys(item, keys)).collect())
        }
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(name, child)| {
                    let kept = if keys.iter().any(|key| key == name) {
                        json!({"omitted": "content"})
                    } else {
                        drop_keys(child, keys)
                    };
                    (name.clone(), kept)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}
