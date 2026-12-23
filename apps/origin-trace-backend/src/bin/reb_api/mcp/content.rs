//! Captured content kept from the model provider below Full access: the
//! refusals, the parameters only the projection sets, and the omission of
//! content fields from results.
use super::fields::Field;
use serde_json::{Value, json};
use std::rc::Rc;

pub(super) const ANALYST_ARTIFACT_REFUSED: &str = "An analyst run that names a selected artifact reads its stored bytes, which are captured content, so it needs --allow-content. Run it without selected_artifact, or open it in Origin Trace.";
pub(super) const FLOAT32_ARTIFACT_REFUSED: &str = "compare_float32 returns the bytes of an artifact it reads as numbers, which are captured content, so an artifact source needs --allow-content (--permission full). Pass bits, or open the artifact in Origin Trace. No request was sent";
pub(super) const SOURCE_FORMAT_BODY_REFUSED: &str = "get_source_format returns JavaScript artifacts only through MCP. A request or response body is not returned to a model; open it in Origin Trace.";

/// Fails closed: only a layout that names a JavaScript artifact may be inlined.
pub(super) fn source_format_body(bytes: &[u8]) -> bool {
    serde_json::from_slice::<Value>(bytes)
        .map_or(true, |document| document["source"]["kind"] != "javascript")
}

/// The refusal of a call that asks what captured content holds: a parameter
/// marked `x-reb-content` in the contract, whose answer tells whether a text
/// is in it even with the content itself withheld.
pub(super) fn content_question(
    definition: &Value,
    given: &std::collections::BTreeMap<String, String>,
) -> Option<String> {
    let name = definition["parameters"]
        .as_array()?
        .iter()
        .filter(|parameter| parameter[super::fields::CONTENT_MARK] == true)
        .filter_map(|parameter| parameter["name"].as_str())
        .find(|name| given.contains_key(*name))?;
    Some(format!(
        "{name} searches captured content, so it needs --allow-content (--permission full). Leave it out, or search in Origin Trace. No request was sent"
    ))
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

/// Names of whole documents of content, withheld with everything in them
/// unless the contract says otherwise.
fn content_document_name(name: &str) -> bool {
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

/// The net under the contract: a string whose name, or the last word of it,
/// reads as content is withheld where the contract does not say what the
/// field is. A test requires every such field to be declared, so this only
/// catches one that was added without a declaration.
pub(super) fn content_string_name(name: &str) -> bool {
    content_document_name(name)
        || matches!(name, "code" | "value")
        || matches!(
            name.rsplit('_').next().unwrap_or(name),
            "text"
                | "body"
                | "source"
                | "script"
                | "payload"
                | "content"
                | "hex"
                | "base64"
                | "preview"
                | "snippet"
                | "excerpt"
                | "literal"
                | "expression"
                | "raw"
        )
}

/// A number is content only under a name that holds a value itself; most
/// names above also name counts and offsets.
pub(super) fn content_number_name(name: &str) -> bool {
    matches!(name, "value" | "raw" | "literal")
}

/// A withheld value with no trace of what it was: the length of a short
/// value, or its digest, is enough to recover it.
fn withheld() -> Value {
    json!({"omitted": "content"})
}

pub(super) fn string_omission(text: &str) -> Value {
    json!({
        "omitted": "string",
        "chars": text.chars().count(),
        "bytes": text.len()
    })
}

fn content_omission(value: &Value) -> Value {
    match value {
        Value::String(text) => json!({
            "omitted": "content",
            "chars": text.chars().count(),
            "bytes": text.len()
        }),
        Value::Array(items) => json!({"omitted": "content", "count": items.len()}),
        Value::Object(fields) => json!({"omitted": "content", "keys": fields.len()}),
        _ => withheld(),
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

/// A `data:` or `javascript:` URL is the script or document itself, not where
/// one came from.
fn inline_document(text: &str) -> bool {
    ["data:", "javascript:"].iter().any(|scheme| {
        text.len() > scheme.len()
            && text
                .get(..scheme.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    })
}

/// What one operation's answer may show without content admission. Every row
/// and identifier stays, so an agent can still cite evidence, but captured
/// content never reaches its provider. What a field is comes from the
/// contract (`x-reb-content`, or a listed set of values), then from the
/// operation's own policies in `x-reb-mcp`, and only then from its name.
pub(super) struct Boundary<'a> {
    answer: Rc<Field<'a>>,
    string_chars: usize,
    /// Keys the operation's `paused_values` and `run_values` policies name.
    dropped: Vec<String>,
    /// The member that holds a researcher's own text (`researcher_text_key`).
    kept: Option<&'a str>,
}

impl<'a> Boundary<'a> {
    pub(super) fn new(
        spec: &'a Value,
        name: &str,
        definition: &'a Value,
        status: u16,
        string_chars: usize,
    ) -> Self {
        let mut dropped = policy_keys(spec, "paused_values", name);
        dropped.extend(policy_keys(spec, "run_values", name));
        Self {
            answer: Field::answer(spec, definition, status),
            string_chars,
            dropped,
            kept: researcher_text_key(spec, name),
        }
    }

    pub(super) fn withhold(&self, value: &Value) -> Value {
        self.place(value, None, &self.answer, false)
    }

    /// `plain` is true below a place the contract declares as no content; a
    /// place inside it that is declared as content is still withheld.
    fn place(&self, value: &Value, name: Option<&str>, field: &Field, plain: bool) -> Value {
        if value.is_null() {
            return Value::Null;
        }
        let declared = field.content();
        if declared == Some(true)
            || name.is_some_and(|name| self.dropped.iter().any(|key| key == name))
        {
            return withheld();
        }
        let plain = plain || declared == Some(false) || (name.is_some() && name == self.kept);
        if !plain && !field.lists(value) {
            if name.is_some_and(content_document_name) {
                return content_omission(value);
            }
            match value {
                Value::String(text)
                    if name.is_some_and(content_string_name)
                        || inline_document(text)
                        || !short_string(text, self.string_chars) =>
                {
                    return string_omission(text);
                }
                Value::Number(_) if name.is_some_and(content_number_name) => return withheld(),
                Value::Array(_) if name == Some("bytes") => return content_omission(value),
                _ => {}
            }
        }
        match value {
            Value::Array(items) => {
                let item = field.item();
                Value::Array(
                    items
                        .iter()
                        .map(|value| self.place(value, name, &item, plain))
                        .collect(),
                )
            }
            Value::Object(members) => Value::Object(
                members
                    .iter()
                    .map(|(key, value)| {
                        let member = field.member(key);
                        // The key of a declared map is data, such as an
                        // artifact kind, so it says nothing about the entry.
                        let name = (!member.map_entry).then_some(key.as_str());
                        (key.clone(), self.place(value, name, &member.field, plain))
                    })
                    .collect(),
            ),
            other => other.clone(),
        }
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
