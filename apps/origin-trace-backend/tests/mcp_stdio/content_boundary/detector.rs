//! Finds a planted secret in an answer in every form a field could give it:
//! as text, hex, base64, one number per byte or per word, or spread over the
//! rows of a table.
use base64::Engine;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The secret every kind of content in the planted store holds. It is long
/// enough that a part of it cannot turn up by chance.
pub(super) const SECRET: &str = "Zq7XvK9wRbT3mYpL5nHs";

/// A run this long is a find; a shorter one could be a coincidence.
const RUN: usize = 6;

pub(super) struct Detector {
    text: BTreeSet<String>,
    lowercase: BTreeSet<String>,
    numbers: BTreeSet<String>,
    floats: Vec<f64>,
}

impl Detector {
    pub(super) fn new() -> Self {
        let secret = SECRET.as_bytes();
        let mut text = BTreeSet::new();
        for run in secret.windows(RUN) {
            text.insert(String::from_utf8(run.to_vec()).unwrap());
        }
        for start in 0..3 {
            let tail = &secret[start..];
            let encoded = base64::engine::general_purpose::STANDARD_NO_PAD
                .encode(&tail[..tail.len() / 3 * 3]);
            for run in encoded.as_bytes().windows(8) {
                text.insert(String::from_utf8(run.to_vec()).unwrap());
            }
        }
        let mut lowercase = BTreeSet::new();
        for run in secret.windows(RUN) {
            lowercase.insert(hex::encode(run));
            let mut reversed = run.to_vec();
            reversed.reverse();
            lowercase.insert(hex::encode(reversed));
        }
        // Little-endian words printed one after another as hex.
        for start in 0..4 {
            let words = secret[start..]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|word| format!("{:08x}", u32::from_le_bytes(*word)))
                .collect::<String>();
            for run in words.as_bytes().windows(RUN * 2) {
                lowercase.insert(String::from_utf8(run.to_vec()).unwrap());
            }
        }
        let mut numbers = BTreeSet::new();
        let mut floats = Vec::new();
        for word in secret.windows(4) {
            let word: [u8; 4] = word.try_into().unwrap();
            for value in [u32::from_le_bytes(word), u32::from_be_bytes(word)] {
                numbers.insert(value.to_string());
                floats.push(f64::from(f32::from_bits(value)));
            }
        }
        for word in secret.windows(8) {
            let word: [u8; 8] = word.try_into().unwrap();
            for value in [u64::from_le_bytes(word), u64::from_be_bytes(word)] {
                numbers.insert(value.to_string());
                floats.push(f64::from_bits(value));
            }
        }
        Self {
            text,
            lowercase,
            numbers,
            floats,
        }
    }

    /// What of the secret `answer` holds, and how, or nothing.
    pub(super) fn find(&self, answer: &Value) -> Option<String> {
        let structured = &answer["result"]["structuredContent"];
        let parsed;
        let document = if structured.is_null() {
            let text = answer["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("");
            parsed = serde_json::from_str(text).unwrap_or(Value::Null);
            &parsed
        } else {
            structured
        };
        self.in_text(&answer.to_string())
            .or_else(|| self.in_tables(document, ""))
    }

    fn in_text(&self, text: &str) -> Option<String> {
        if let Some(run) = self.text.iter().find(|run| text.contains(run.as_str())) {
            return Some(format!("{run} in the text"));
        }
        let lower = text.to_ascii_lowercase();
        if let Some(run) = self
            .lowercase
            .iter()
            .find(|run| lower.contains(run.as_str()))
        {
            return Some(format!("{run} as hex"));
        }
        for token in text.split(|c: char| !(c.is_ascii_alphanumeric() || ".+-".contains(c))) {
            let number = token.trim_matches(|c: char| !c.is_ascii_digit());
            if number.len() >= 9 && self.numbers.contains(number) {
                return Some(format!("{number} as a number"));
            }
            if token.len() >= 6
                && token.contains(['.', 'e'])
                && let Ok(value) = token.parse::<f64>()
                && self
                    .floats
                    .iter()
                    .any(|float| (float - value).abs() <= float.abs() * 1e-7)
            {
                return Some(format!("{token} as a float"));
            }
        }
        None
    }

    /// Reads every array down each of its columns: rows that hold one byte or
    /// one word each spell the secret as surely as a string does.
    fn in_tables(&self, value: &Value, path: &str) -> Option<String> {
        match value {
            Value::Object(members) => members
                .iter()
                .find_map(|(name, member)| self.in_tables(member, &format!("{path}.{name}"))),
            Value::Array(items) => {
                let mut columns = BTreeMap::<String, Vec<&Value>>::new();
                for item in items {
                    column_values(item, String::new(), &mut columns);
                }
                for (column, values) in columns {
                    let place = format!("{path}[]{column}");
                    if let Some(found) = self.in_column(&values) {
                        return Some(format!("{found} down {place}"));
                    }
                }
                items
                    .iter()
                    .find_map(|item| self.in_tables(item, &format!("{path}[]")))
            }
            _ => None,
        }
    }

    fn in_column(&self, values: &[&Value]) -> Option<String> {
        let bytes = values
            .iter()
            .map(|value| {
                value
                    .as_u64()
                    .or_else(|| value.as_str()?.parse().ok())
                    .and_then(|byte| u8::try_from(byte).ok())
                    .unwrap_or(0)
            })
            .collect::<Vec<_>>();
        if bytes.windows(RUN).any(|run| {
            SECRET
                .as_bytes()
                .windows(RUN)
                .any(|secret| secret == run || secret.iter().rev().eq(run))
        }) {
            return Some("one byte a row".to_owned());
        }
        let joined = values
            .iter()
            .filter_map(|value| value.as_str())
            .collect::<String>();
        self.in_text(&joined)
    }
}

/// The scalars of one row by the path they stand at.
fn column_values<'a>(
    value: &'a Value,
    path: String,
    columns: &mut BTreeMap<String, Vec<&'a Value>>,
) {
    match value {
        Value::Object(members) => {
            for (name, member) in members {
                column_values(member, format!("{path}.{name}"), columns);
            }
        }
        // A table of arrays: each position is a column.
        Value::Array(items) if items.len() <= 32 => {
            for (index, item) in items.iter().enumerate() {
                if !item.is_object() {
                    column_values(item, format!("{path}[{index}]"), columns);
                }
            }
        }
        Value::Number(_) | Value::String(_) => columns.entry(path).or_default().push(value),
        _ => {}
    }
}

/// The detector finds the secret in each form it is meant to, so a walk that
/// finds nothing means something.
#[test]
fn the_detector_knows_every_form() {
    use serde_json::json;
    let detector = Detector::new();
    let bytes = SECRET.as_bytes();
    let words = bytes
        .chunks(4)
        .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
        .collect::<Vec<_>>();
    let encoded = base64::engine::general_purpose::STANDARD.encode(format!("k={SECRET}"));
    for document in [
        json!({"name": format!("a {SECRET} b")}),
        json!({"hex": hex::encode(bytes)}),
        json!({"data": encoded}),
        json!({"text": format!("i32.const {}", words[1])}),
        json!({"text": format!("i64.const {}", i64::from_le_bytes(bytes[..8].try_into().unwrap()))}),
        json!({"rows": bytes.iter().map(|byte| json!({"value": byte})).collect::<Vec<_>>()}),
        json!({"rows": bytes.iter().map(|byte| json!([0, byte])).collect::<Vec<_>>()}),
        json!({"bytes": bytes}),
        json!({"rows": SECRET.chars().map(|c| json!({"value": c.to_string()})).collect::<Vec<_>>()}),
        json!({"rows": words.iter().map(|word| json!({"input": {"bits": format!("{word:08x}")}})).collect::<Vec<_>>()}),
        json!({"rows": words.iter().map(|word| json!({"value": f32::from_bits(*word)})).collect::<Vec<_>>()}),
    ] {
        let answer = json!({"result": {"structuredContent": document}});
        assert!(detector.find(&answer).is_some(), "missed in {document}");
    }
    let clean = json!({"result": {"structuredContent": {"rows": [{"id": "1", "byte_size": 20}]}}});
    assert_eq!(detector.find(&clean), None);
}
