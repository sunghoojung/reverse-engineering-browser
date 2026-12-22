//! The writes: one function's name (`analyst_action`
//! `set_wasm_function_name`), and any entries of one module in one call.
use super::{
    Applied, Edit, Field, MAX_ENTRIES, MAX_OFFSET, Outcome, Store, limit_text, normalize_comment,
    over_limit, refuse_captured,
};
use crate::{
    error::{Error, Result},
    wasm_names::{is_hash, key, normalize_name},
};
use serde_json::{Map, Value, json};
use std::collections::HashSet;

/// Current text a bulk result repeats for its conflicts, so many conflicting
/// comments still fit one MCP result.
const MAX_CURRENT_BYTES: usize = 48 * 1024;
/// Entries a bulk result lists. Its counts always cover every entry.
const MAX_LISTED: usize = 200;

fn object<'a>(request: &'a Value, allowed: &[&str], what: &str) -> Result<&'a Map<String, Value>> {
    let object = request
        .as_object()
        .ok_or_else(|| Error::bad(format!("{what} must be an object")))?;
    if let Some(field) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(Error::bad(format!(
            "{what} has an unknown field: {}",
            if field.len() <= 64 { field } else { "(long)" }
        )));
    }
    Ok(object)
}
pub(super) fn digest(value: &Value) -> Result<String> {
    value
        .as_str()
        .filter(|text| is_hash(text))
        .map(str::to_owned)
        .ok_or_else(|| Error::bad("sha256 is the module's 64 lowercase hex character SHA-256"))
}
fn function(value: &Value) -> Result<u32> {
    value
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| {
            Error::bad("function is an index in the full function index space, imports included")
        })
}
fn text(value: &Value, field: Field) -> Result<String> {
    let input = value.as_str().ok_or_else(|| {
        Error::bad(format!(
            "{} is a string; an empty one clears it",
            field.as_str()
        ))
    })?;
    let text = match field {
        Field::Name => normalize_name(input),
        Field::Comment => normalize_comment(input),
    }?;
    refuse_captured(&text)?;
    Ok(text)
}
fn expected(value: Option<&Value>, field: Field) -> Result<Option<String>> {
    match value {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(String::new())),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(Error::bad(format!(
            "expected_{0} is the {0} last read, or null for none",
            field.as_str()
        ))),
    }
}
fn quoted(current: &str) -> String {
    if current.is_empty() {
        "The saved name was cleared elsewhere; nothing was saved. Read it again before renaming"
            .into()
    } else {
        format!(
            "The saved name is now \"{current}\"; nothing was saved. Pass it as expected_name to replace it"
        )
    }
}

/// `set_wasm_function_name`: sets, replaces or clears one name. A saved name
/// that is not `expected_name` refuses the call with 409.
pub fn set_function_name(store: &Store, request: &Value) -> Result<Value> {
    let what = "Wasm function name request";
    let object = object(
        request,
        &["action", "sha256", "function", "name", "expected_name"],
        what,
    )?;
    for field in ["sha256", "function", "name"] {
        if !object.contains_key(field) {
            return Err(Error::bad(format!("{what} needs {field}")));
        }
    }
    let sha = digest(&request["sha256"])?;
    let function = function(&request["function"])?;
    let name = text(&request["name"], Field::Name)?;
    let edit = Edit {
        function,
        offset: None,
        field: Field::Name,
        text: name.clone(),
        expected: expected(object.get("expected_name"), Field::Name)?,
        origin: super::Origin::Write,
    };
    let Applied { revision, outcomes } = store.apply(&sha, vec![edit])?;
    let (previous, changed) = match outcomes.into_iter().next() {
        Some(Outcome::Saved { previous }) => (previous, true),
        Some(Outcome::Unchanged) => (name.clone(), false),
        Some(Outcome::Conflict { current }) => return Err(Error::conflict(quoted(&current))),
        Some(Outcome::Limit(limit)) => return Err(over_limit(limit)),
        None => return Err(Error::new(500, "The name write has no outcome")),
    };
    let value = |text: &str| (!text.is_empty()).then(|| text.to_owned());
    Ok(
        json!({"schema":"wasm-function-name-result-v2","key":key(&sha, function),
        "sha256":sha,"function":function,"name":value(&name),"previous_name":value(&previous),
        "changed":changed,"revision":revision,"file":Store::file_name(&sha)}),
    )
}

fn edits(entries: &[Value]) -> Result<Vec<Edit>> {
    let mut edits = Vec::new();
    let mut seen = HashSet::new();
    for (position, entry) in entries.iter().enumerate() {
        let one = || -> Result<Vec<Edit>> {
            let object = object(
                entry,
                &[
                    "function",
                    "offset",
                    "name",
                    "expected_name",
                    "comment",
                    "expected_comment",
                ],
                "An annotation entry",
            )?;
            let function = function(&entry["function"])?;
            let offset = match object.get("offset") {
                None => None,
                Some(value) => Some(value.as_u64().filter(|at| *at <= MAX_OFFSET).ok_or_else(
                    || {
                        Error::bad(
                            "offset is the instruction's byte offset in the module, as inspect_wasm reports it",
                        )
                    },
                )?),
            };
            let mut out = Vec::new();
            for (field, member, expectation) in [
                (Field::Name, "name", "expected_name"),
                (Field::Comment, "comment", "expected_comment"),
            ] {
                let Some(value) = object.get(member) else {
                    if object.contains_key(expectation) {
                        return Err(Error::bad(format!("{expectation} needs {member}")));
                    }
                    continue;
                };
                if field == Field::Name && offset.is_some() {
                    return Err(Error::bad("An instruction has a comment and no name"));
                }
                out.push(Edit {
                    function,
                    offset,
                    field,
                    text: text(value, field)?,
                    expected: expected(object.get(expectation), field)?,
                    origin: super::Origin::Write,
                });
            }
            if out.is_empty() {
                return Err(Error::bad("An entry needs name or comment"));
            }
            Ok(out)
        };
        for edit in one().map_err(|error| {
            Error::bad(format!(
                "entries[{position}]: {}. Nothing was saved",
                error.message.trim_end_matches(". Nothing was saved")
            ))
        })? {
            if !seen.insert((edit.function, edit.offset, edit.field == Field::Name)) {
                return Err(Error::bad(format!(
                    "entries[{position}] repeats an earlier entry. Nothing was saved"
                )));
            }
            edits.push(edit);
        }
    }
    Ok(edits)
}

/// `set_wasm_annotations`. A malformed request writes nothing. Otherwise each
/// entry has its own result: one that conflicts is left as it is and
/// reported, and the others are saved together in one file replacement.
fn set(store: &Store, request: &Value) -> Result<Value> {
    object(
        request,
        &["action", "sha256", "entries"],
        "An annotation request",
    )?;
    let sha = digest(&request["sha256"])?;
    let entries = request["entries"]
        .as_array()
        .filter(|entries| (1..=MAX_ENTRIES).contains(&entries.len()))
        .ok_or_else(|| Error::bad(format!("entries is a list of 1 to {MAX_ENTRIES} entries")))?;
    let edits = edits(entries)?;
    let Applied { revision, outcomes } = store.apply(&sha, edits.clone())?;
    let [mut saved, mut unchanged, mut conflicts, mut refused] = [0usize; 4];
    let mut listed = Vec::new();
    let mut room = MAX_CURRENT_BYTES;
    for (edit, outcome) in edits.iter().zip(outcomes) {
        let mut row = json!({"function": edit.function, "field": edit.field.as_str()});
        if let Some(offset) = edit.offset {
            row["offset"] = json!(offset);
        }
        match outcome {
            Outcome::Saved { .. } => {
                saved += 1;
                continue;
            }
            Outcome::Unchanged => {
                unchanged += 1;
                continue;
            }
            Outcome::Conflict { current } => {
                conflicts += 1;
                row["status"] = json!("conflict");
                let member = match edit.field {
                    Field::Name => "analyst_name",
                    Field::Comment => "analyst_comment",
                };
                let size = super::json_bytes(&current);
                if size <= room {
                    room -= size;
                    row[member] = json!((!current.is_empty()).then_some(current));
                } else {
                    row["current_omitted"] = json!(true);
                }
            }
            Outcome::Limit(limit) => {
                refused += 1;
                row["status"] = json!("refused");
                row["reason"] = json!(limit_text(limit));
            }
        }
        if listed.len() < MAX_LISTED {
            listed.push(row);
        }
    }
    Ok(json!({"schema":"wasm-annotation-result-v1","sha256":sha,
        "file":Store::file_name(&sha),"revision":revision,
        "saved":saved,"unchanged":unchanged,"conflicts":conflicts,"refused":refused,
        "not_saved_omitted":conflicts + refused - listed.len(),"not_saved":listed}))
}

/// Whether an action compares two modules, which a reader permit bounds.
pub fn compares(request: &Value) -> bool {
    request["action"] == "carry_wasm_annotations"
}

/// `POST /api/wasm/annotations/actions`.
pub fn action(
    store: &Store,
    artifacts: &std::path::Path,
    request: &Value,
    cancelled: &std::sync::atomic::AtomicBool,
    reader: Option<tokio::sync::OwnedSemaphorePermit>,
) -> Result<Value> {
    match request["action"].as_str().unwrap_or("") {
        "set_wasm_annotations" => set(store, request),
        "carry_wasm_annotations" => {
            object(
                request,
                &[
                    "action",
                    "artifact_id",
                    "compare_artifact_id",
                    "methods",
                    "dry_run",
                ],
                "A carry request",
            )?;
            super::carry(store, artifacts, request, cancelled, reader)
        }
        _ => Err(Error::bad("Wasm annotation action is invalid")),
    }
}
