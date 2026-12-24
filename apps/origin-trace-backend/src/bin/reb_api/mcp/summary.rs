//! An answer too large to inline, cut to its first rows. Every list, object or
//! text that was cut says how much it holds and names the `part` argument that
//! reads the rest, so a cut answer is a first page and never a dead end. Content
//! a connection may not read is withheld before the cut (`content::Boundary`).
use super::content::short_string;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// A list this long also counts its rows' scalars.
const HISTOGRAM_ROWS: usize = 8;
const HISTOGRAM_KEYS: usize = 24;
const HISTOGRAM_CARDINALITY: usize = 12;
const HISTOGRAM_STRING_CHARS: usize = 80;

/// How much of each list, object and text one cut keeps.
struct Cut {
    rows: usize,
    keys: usize,
    text: usize,
    counts: bool,
}

/// From the most to the least kept: the first whose answer fits is used.
const CUTS: [Cut; 7] = [
    Cut {
        rows: 50,
        keys: 64,
        text: 4096,
        counts: true,
    },
    Cut {
        rows: 20,
        keys: 64,
        text: 1024,
        counts: true,
    },
    Cut {
        rows: 8,
        keys: 64,
        text: 400,
        counts: true,
    },
    Cut {
        rows: 3,
        keys: 64,
        text: 200,
        counts: true,
    },
    Cut {
        rows: 1,
        keys: 64,
        text: 100,
        counts: true,
    },
    Cut {
        rows: 1,
        keys: 32,
        text: 60,
        counts: false,
    },
    Cut {
        rows: 0,
        keys: 16,
        text: 40,
        counts: false,
    },
];

/// What a cut answer says about the call it belongs to.
pub(super) struct CutCall<'a> {
    /// The arguments the answer was read with. `None` when the rest of it is
    /// out of reach.
    pub(super) arguments: Option<&'a Map<String, Value>>,
    /// The answer is kept here, as its operation must not be called again only
    /// to read more of it.
    pub(super) kept: Option<KeptAs>,
    /// What narrows the read, from the operation's parameters.
    pub(super) narrow: String,
    /// The page of an answer whose one row is itself too large.
    pub(super) page: Option<Value>,
}

/// What a cut answer that is kept says of that.
pub(super) struct KeptAs {
    /// Starts the name of each part.
    pub(super) name: String,
    /// The older answers that made room for this one.
    pub(super) dropped: Vec<String>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// `value` without what `cut` leaves out. `pointer` is its JSON pointer in the
/// answer, which names its part; `parts` is false when the call takes none.
fn cut_value(value: &Value, pointer: &str, cut: &Cut, parts: bool) -> Value {
    let part = |marker: &mut Value, kept: usize| {
        if parts {
            marker["part"] = json!(format!("{pointer}@{kept}"));
        }
    };
    match value {
        Value::Array(items) => {
            let rows = items
                .iter()
                .take(cut.rows)
                .enumerate()
                .map(|(index, item)| cut_value(item, &format!("{pointer}/{index}"), cut, parts))
                .collect::<Vec<_>>();
            if items.len() <= cut.rows {
                return Value::Array(rows);
            }
            let mut marker = json!({"count": items.len()});
            if cut.counts && items.len() > HISTOGRAM_ROWS && items.iter().all(Value::is_object) {
                let counts = scalar_histograms(items);
                if !counts.is_empty() {
                    marker["scalar_counts"] = Value::Object(counts);
                }
            }
            marker["rows"] = Value::Array(rows);
            part(&mut marker, cut.rows);
            marker
        }
        Value::Object(fields) => {
            let kept = fields
                .iter()
                .take(cut.keys)
                .map(|(name, child)| {
                    let pointer = format!("{pointer}/{}", escaped(name));
                    (name.clone(), cut_value(child, &pointer, cut, parts))
                })
                .collect::<Map<_, _>>();
            if fields.len() <= cut.keys {
                return Value::Object(kept);
            }
            let mut marker = json!({"keys": fields.len(), "entries": kept});
            part(&mut marker, cut.keys);
            marker
        }
        Value::String(text) if text.len() > cut.text => {
            let end = boundary(text, cut.text);
            let mut marker = json!({"bytes": text.len(), "text": &text[..end]});
            part(&mut marker, end);
            marker
        }
        other => other.clone(),
    }
}

/// One JSON pointer step.
fn escaped(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// The last character boundary of `text` at or before byte `at`.
fn boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// How often each short scalar of the rows occurs, by key, so a list of
/// thousands says what is in it before anyone reads a page of it.
fn scalar_histograms(items: &[Value]) -> Map<String, Value> {
    let mut keys = BTreeSet::new();
    for item in items {
        let Some(object) = item.as_object() else {
            continue;
        };
        keys.extend(object.keys().cloned());
    }
    let mut histograms = Map::new();
    for key in &keys {
        if histograms.len() >= HISTOGRAM_KEYS {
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
                Value::String(text) if short_string(text, HISTOGRAM_STRING_CHARS) => text.clone(),
                Value::String(_) => "<long_string>".to_owned(),
                _ => {
                    usable = false;
                    break;
                }
            };
            if !counts.contains_key(&label) && counts.len() >= HISTOGRAM_CARDINALITY {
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
    histograms
}

/// `value` cut until `wrap` of it is within `budget` bytes, or failing that
/// within `limit`. `None` when even the smallest cut is larger.
fn fitted(
    value: &Value,
    pointer: &str,
    parts: bool,
    budget: usize,
    limit: usize,
    wrap: impl Fn(Value) -> Value,
) -> Option<Value> {
    let mut smallest = None;
    for cut in &CUTS {
        let wrapped = wrap(cut_value(value, pointer, cut, parts));
        if compact_len(&wrapped) <= budget {
            return Some(wrapped);
        }
        smallest = Some(wrapped);
    }
    smallest.filter(|wrapped| compact_len(wrapped) <= limit)
}

pub(super) fn compact_len(value: &Value) -> usize {
    serde_json::to_string(value).map_or(usize::MAX, |text| text.len())
}

/// The answer that stands in for one over `limit` bytes: its first rows, how
/// much each cut list, object and text holds, and how to read on. A cut answer
/// aims at a quarter of the limit, as it is there to choose what to read.
pub(super) fn structural_summary(limit: usize, value: &Value, call: &CutCall<'_>) -> Value {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    let digest = sha256_hex(&bytes);
    let start = call
        .kept
        .as_ref()
        .map(|kept| format!("{}:", kept.name))
        .unwrap_or_default();
    let next_step = match (call.arguments, &call.kept) {
        (Some(_), Some(kept)) => format!(
            "The answer is {} bytes and one result holds {limit}. This is its start: each cut list, object or text names its part. The call has effects, so it is not sent again: the whole answer is kept here as {}. To read on, call the tool again with these arguments and that part, which sends nothing; every part names the next one.{}",
            bytes.len(),
            kept.name,
            if kept.dropped.is_empty() {
                String::new()
            } else {
                format!(" It took the place of {}.", kept.dropped.join(", "))
            }
        ),
        (Some(_), None) => format!(
            "The answer is {} bytes and one result holds {limit}. This is its start: each cut list, object or text names its part. To read on, call the tool again with these arguments and that part; every part names the next one.{}",
            bytes.len(),
            call.narrow
        ),
        (None, _) => format!(
            "The answer is {} bytes and one result holds {limit}. This is its start, and it has no parts.{}",
            bytes.len(),
            call.narrow
        ),
    };
    let envelope = |document: Value| {
        let mut envelope = json!({
            "mcp_projection": "structural_summary",
            "bytes": bytes.len(),
            "limit": limit,
            "sha256": digest,
            "next_step": next_step,
        });
        if let Some(arguments) = call.arguments {
            envelope["arguments"] = Value::Object(arguments.clone());
        }
        if let Some(page) = &call.page {
            envelope[super::results::PAGE_KEY] = page.clone();
        }
        // Beside the document, where no cut shortens it.
        if value["incomplete"].is_string() {
            envelope["incomplete"] = value["incomplete"].clone();
        }
        if !document.is_null() {
            envelope["document"] = document;
        }
        envelope
    };
    fitted(
        value,
        &start,
        call.arguments.is_some(),
        limit / 4,
        limit,
        envelope,
    )
    .unwrap_or_else(|| {
        let mut envelope = envelope(Value::Null);
        if call.arguments.is_some() {
            envelope["part"] = json!(format!("{start}@0"));
        }
        envelope
    })
}

/// One part of an answer: `POINTER@OFFSET`, the rows of a list, the entries of
/// an object or the bytes of a text from that offset, as many as one result
/// holds. It says the part's total and names the next part, or null at its
/// end. A row too large for one result is cut like a whole answer. `start` is
/// what the name of each part starts with.
pub(super) fn read_part(
    value: &Value,
    limit: usize,
    start: &str,
    part: &str,
) -> Result<Value, String> {
    let digest = sha256_hex(&serde_json::to_vec(value).unwrap_or_default());
    let (pointer, offset) = part.rsplit_once('@').unwrap_or((part, "0"));
    let offset: usize = offset
        .parse()
        .map_err(|_| "part must be POINTER@OFFSET, as a cut answer names it".to_owned())?;
    let target = value.pointer(pointer).ok_or(
        "This answer has no such part. Use a part that an answer to the same arguments named, or none to read its start",
    )?;
    let named = |at: usize, total: usize| (at < total).then(|| format!("{start}{pointer}@{at}"));
    let mut result = json!({
        "mcp_projection": "part",
        "part": format!("{start}{pointer}@{offset}"),
        "sha256": digest,
        "offset": offset,
    });
    // Room for the fields around the rows, whose names carry the pointer.
    let room = limit.saturating_sub(1024 + 2 * (start.len() + pointer.len()));
    let total = match target {
        Value::Array(items) => items.len(),
        Value::Object(fields) => fields.len(),
        Value::String(text) => text.len(),
        other => {
            result["value"] = other.clone();
            result["next_part"] = Value::Null;
            return Ok(result);
        }
    };
    if offset > total {
        return Err(format!(
            "The part holds {total}, so {offset} is past its end"
        ));
    }
    result["total"] = json!(total);
    let taken = match target {
        Value::Array(items) => {
            let rows = fill(room, items[offset..].iter().enumerate(), |(index, item)| {
                (item, format!("{start}{pointer}/{}", offset + index))
            });
            let taken = rows.len();
            result["rows"] = Value::Array(rows);
            taken
        }
        Value::Object(fields) => {
            let names = fields.keys().skip(offset);
            let values = fill(room, fields.iter().skip(offset), |(name, item)| {
                (item, format!("{start}{pointer}/{}", escaped(name)))
            });
            let taken = values.len();
            result["entries"] = Value::Object(names.cloned().zip(values).collect());
            taken
        }
        Value::String(text) => {
            let start = boundary(text, offset);
            let mut end = boundary(text, start.saturating_add(room));
            // Escapes make the text longer in JSON than its bytes.
            while end > start && compact_len(&json!(&text[start..end])) > room {
                end = boundary(text, start + (end - start) / 2);
            }
            result["offset"] = json!(start);
            result["text"] = json!(&text[start..end]);
            result["next_part"] = json!(named(end, total));
            result["returned"] = json!(end - start);
            return Ok(result);
        }
        _ => 0,
    };
    result["returned"] = json!(taken);
    result["next_part"] = json!(named(offset + taken, total));
    Ok(result)
}

/// As many of `items` as fit in `room` bytes, always at least the first, which
/// is cut when it alone does not fit.
fn fill<'a, T>(
    room: usize,
    items: impl Iterator<Item = T>,
    of: impl Fn(T) -> (&'a Value, String),
) -> Vec<Value> {
    let mut used = 0usize;
    let mut kept = Vec::new();
    for item in items {
        let (item, pointer) = of(item);
        // A name can be as long as its value, so it is counted with it.
        let size = compact_len(item).saturating_add(pointer.len() + 4);
        if used.saturating_add(size) > room {
            if kept.is_empty() {
                kept.push(
                    fitted(item, &pointer, true, room / 4, room, |value| value)
                        .unwrap_or_else(|| json!({"part": format!("{pointer}@0")})),
                );
            }
            break;
        }
        used += size;
        kept.push(item.clone());
    }
    kept
}

/// The text of a result: indented when that fits the limit, else compact.
pub(super) fn result_text(value: &Value, limit: usize) -> String {
    let pretty = serde_json::to_string_pretty(value).unwrap_or_default();
    if pretty.len() <= limit {
        return pretty;
    }
    serde_json::to_string(value).unwrap_or_default()
}
