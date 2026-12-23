//! The structural summary that stands in for a JSON result larger than the
//! inline limit: shape, counts and a digest. Captured content is withheld from
//! the document before it is summarized (`content::Boundary`), at every level.
use super::content::{short_string, string_omission};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const SUMMARY_DEPTH: usize = 8;
const SUMMARY_ARRAY_THRESHOLD: usize = 8;
const SUMMARY_HISTOGRAM_KEYS: usize = 24;
const SUMMARY_HISTOGRAM_CARDINALITY: usize = 12;
const SUMMARY_HISTOGRAM_STRING_CHARS: usize = 80;

fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    encoded
}

fn json_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn summarize_value(value: &Value, depth: usize, string_chars: usize) -> Value {
    if depth > SUMMARY_DEPTH {
        return json!({"omitted": "depth"});
    }
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => value.clone(),
        Value::String(text) => {
            if short_string(text, string_chars) {
                Value::String(text.clone())
            } else {
                string_omission(text)
            }
        }
        Value::Array(items) => summarize_array(items, depth, string_chars),
        Value::Object(fields) => {
            let mut object = Map::new();
            for (name, child) in fields {
                object.insert(
                    name.clone(),
                    summarize_value(child, depth + 1, string_chars),
                );
            }
            Value::Object(object)
        }
    }
}

fn summarize_array(items: &[Value], depth: usize, string_chars: usize) -> Value {
    if items.is_empty() {
        return json!([]);
    }
    if items.len() <= SUMMARY_ARRAY_THRESHOLD && items.iter().all(Value::is_string) {
        return json!({"count": items.len(), "kinds": {"string": items.len()}});
    }
    if items.len() <= SUMMARY_ARRAY_THRESHOLD {
        return Value::Array(
            items
                .iter()
                .map(|item| summarize_value(item, depth + 1, string_chars))
                .collect(),
        );
    }
    let mut kinds = Map::new();
    for item in items {
        let kind = json_kind(item);
        let count = kinds.get(kind).and_then(Value::as_u64).unwrap_or(0) + 1;
        kinds.insert(kind.to_owned(), json!(count));
    }
    let mut summary = json!({"count": items.len(), "kinds": kinds});
    if items.iter().all(Value::is_object)
        && let Value::Object(histograms) = scalar_histograms(items)
        && !histograms.is_empty()
    {
        summary["scalar_counts"] = Value::Object(histograms);
    }
    summary
}

fn scalar_histograms(items: &[Value]) -> Value {
    let mut keys = BTreeSet::new();
    for item in items {
        let Some(object) = item.as_object() else {
            continue;
        };
        keys.extend(object.keys().cloned());
    }
    let mut histograms = Map::new();
    for key in &keys {
        if histograms.len() >= SUMMARY_HISTOGRAM_KEYS {
            break;
        }
        let mut counts = BTreeMap::<String, u64>::new();
        let mut usable = true;
        let mut overflow = false;
        for item in items {
            let Some(value) = item.get(key) else {
                *counts.entry("<absent>".to_owned()).or_insert(0) += 1;
                continue;
            };
            let label = match value {
                Value::Null => "null".to_owned(),
                Value::Bool(flag) => flag.to_string(),
                Value::Number(number) => number.to_string(),
                Value::String(text) if short_string(text, SUMMARY_HISTOGRAM_STRING_CHARS) => {
                    text.clone()
                }
                Value::String(_) => "<long_string>".to_owned(),
                _ => {
                    usable = false;
                    break;
                }
            };
            if !counts.contains_key(&label) && counts.len() >= SUMMARY_HISTOGRAM_CARDINALITY {
                overflow = true;
                break;
            }
            *counts.entry(label).or_insert(0) += 1;
        }
        if !usable {
            continue;
        }
        if overflow {
            histograms.insert(key.clone(), json!({"omitted": "high_cardinality"}));
            continue;
        }
        let mut object = Map::new();
        for (label, count) in counts {
            object.insert(label, json!(count));
        }
        histograms.insert(key.clone(), Value::Object(object));
    }
    Value::Object(histograms)
}

fn inventory(value: &Value) -> Value {
    let Value::Object(fields) = value else {
        return json!({"kind": json_kind(value)});
    };
    let mut object = Map::new();
    let mut omitted = 0u64;
    for (key, child) in fields {
        if object.len() >= 64 {
            omitted += 1;
            continue;
        }
        object.insert(key.clone(), json!(json_kind(child)));
    }
    if omitted > 0 {
        object.insert("omitted_keys".to_owned(), json!(omitted));
    }
    Value::Object(object)
}

fn compact_len(value: &Value) -> usize {
    serde_json::to_string(value)
        .map(|text| text.len())
        .unwrap_or(usize::MAX)
}

pub(super) fn structural_summary(
    bytes: &[u8],
    limit: usize,
    string_chars: usize,
    lower: &[&str],
    value: &Value,
) -> Value {
    let digest = sha256_hex(bytes);
    for document in [summarize_value(value, 0, string_chars), inventory(value)] {
        let mut envelope = json!({
            "mcp_projection": "structural_summary",
            "bytes": bytes.len(),
            "limit": limit,
            "sha256": digest,
            "document": document,
        });
        if !lower.is_empty() {
            envelope["lower_to_inline"] = json!(lower);
        }
        if compact_len(&envelope) <= limit {
            return envelope;
        }
    }
    json!({
        "mcp_projection": "structural_summary",
        "bytes": bytes.len(),
        "limit": limit,
        "sha256": digest,
    })
}

pub(super) fn summary_text(summary: &Value, limit: usize) -> String {
    let pretty = serde_json::to_string_pretty(summary).unwrap_or_default();
    if pretty.len() <= limit {
        return pretty;
    }
    serde_json::to_string(summary).unwrap_or_default()
}
