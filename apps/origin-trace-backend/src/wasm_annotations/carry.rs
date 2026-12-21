//! Carrying names and comments from one build of a module (A) to another (B)
//! over the functions `wasm_diff` matched. A match is a hypothesis, so the
//! copy is an explicit action: it says which matches it trusts, never replaces
//! an entry B already has, and reports everything it left behind.
use super::{Edit, Field, Function, Origin, Outcome, Store, store::malformed};
use crate::{
    error::{Error, Result},
    wasm_diff, wasm_graph,
    wasm_names::Status,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::atomic::AtomicBool,
};
use tokio::sync::OwnedSemaphorePermit;
use wasmparser::{Parser, Payload};

/// The matches carried unless the caller says otherwise. The call graph and
/// structural similarity rank candidates, they do not identify a function, so
/// a name copied over them needs the caller's own decision.
const TRUSTED: [&str; 5] = [
    "identical",
    "normalized",
    "import_name",
    "export_name",
    "name",
];
/// Functions the report lists with what was left behind. Its counts always
/// cover every function.
const MAX_LISTED: usize = 200;

fn methods(value: Option<&Value>) -> Result<Vec<&'static str>> {
    let Some(value) = value else {
        return Ok(TRUSTED.to_vec());
    };
    let wrong = || {
        Error::bad(format!(
            "methods is a nonempty list of distinct match methods: {}",
            wasm_diff::METHODS.join(", ")
        ))
    };
    let mut out = Vec::new();
    for item in value
        .as_array()
        .filter(|list| !list.is_empty())
        .ok_or_else(wrong)?
    {
        let method = wasm_diff::METHODS
            .into_iter()
            .find(|method| item == method)
            .filter(|method| !out.contains(method))
            .ok_or_else(wrong)?;
        out.push(method);
    }
    Ok(out)
}

/// Every instruction's module offset and operator kind.
type Instructions = Vec<(u64, u64)>;

/// The decoded bodies of `wanted`. A body that does not decode is left out, so
/// nothing is placed inside it.
fn instructions(bytes: &[u8], wanted: &[u32]) -> Result<HashMap<u32, Instructions>> {
    let bad = |error| Error::protocol(format!("WASM decoding failed: {error}"));
    let mut found = HashMap::new();
    let mut index = 0u32;
    for payload in Parser::new(0).parse_all(bytes) {
        match payload.map_err(bad)? {
            Payload::ImportSection(reader) => {
                for import in reader {
                    if matches!(import.map_err(bad)?.ty, wasmparser::TypeRef::Func(_)) {
                        index += 1;
                    }
                }
            }
            Payload::CodeSectionEntry(body) => {
                if wanted.binary_search(&index).is_ok()
                    && let Ok(reader) = body.get_operators_reader()
                    && let Ok(list) = reader
                        .into_iter_with_offsets()
                        .map(|row| row.map(|(op, at)| (at as u64, kind(&op))))
                        .collect::<std::result::Result<Vec<_>, _>>()
                {
                    found.insert(index, list);
                }
                index += 1;
            }
            _ => {}
        }
    }
    Ok(found)
}
/// Which operator it is, whatever its immediates. A discriminant carries the
/// body's lifetime, so its hash stands for it.
fn kind(op: &wasmparser::Operator<'_>) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    std::mem::discriminant(op).hash(&mut hasher);
    hasher.finish()
}

/// `POST /api/wasm/annotations/actions` `carry_wasm_annotations`.
/// `reader` is the reader permit the comparison runs under. It is given back
/// before the write, which may wait for other writers.
pub fn carry(
    store: &Store,
    root: &Path,
    request: &Value,
    cancelled: &AtomicBool,
    reader: Option<OwnedSemaphorePermit>,
) -> Result<Value> {
    let id = |field: &str| {
        request[field]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| Error::bad(format!("{field} is an artifact ID, as text")))
    };
    let (a_id, b_id) = (id("artifact_id")?, id("compare_artifact_id")?);
    let methods = methods(request.get("methods"))?;
    let dry_run = match request.get("dry_run") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err(Error::bad("dry_run is true or false")),
    };
    let table = wasm_diff::pairings(root, &a_id, &b_id, cancelled)?;
    let digest = |value: &Value| super::actions::digest(value);
    let (a_sha, b_sha) = (digest(&table.a_sha256)?, digest(&table.b_sha256)?);
    if a_sha == b_sha {
        return Err(Error::bad(
            "Both artifacts hold the same bytes, so they already share every name and comment",
        ));
    }
    let names = store.names();
    // A file that cannot be read is not a module without annotations.
    if names.view(&a_sha).status == Status::Malformed {
        return Err(malformed(&a_sha));
    }
    let empty = BTreeMap::new();
    let source: &BTreeMap<u32, Function> = names
        .module(&a_sha)
        .map_or(&empty, |module| &module.functions);
    let pairs: HashMap<u32, &wasm_diff::Pairing> =
        table.rows.iter().map(|row| (row.a, row)).collect();
    let placed = Placed::new(root, &a_id, &b_id, source, &pairs)?;
    drop(reader);

    let mut report = Report::default();
    let mut edits: Vec<Edit> = Vec::new();
    let mut origin: Vec<u32> = Vec::new();
    for (function, entry) in source {
        let left = entries(entry);
        let row = pairs.get(function);
        let target = match row.and_then(|row| Some((row.b?, row.method?))) {
            Some((b, method)) if methods.contains(&method) => b,
            other => {
                let reason = match (other, row.map(|row| row.status)) {
                    (Some(_), _) => "weak_match",
                    (None, Some("ambiguous")) => "ambiguous",
                    (None, Some("unclassified")) => "not_compared",
                    _ => "no_match",
                };
                report.skip(*function, reason, left);
                continue;
            }
        };
        let mut push = |offset, field, text: &str| {
            edits.push(Edit {
                function: target,
                offset,
                field,
                text: text.to_owned(),
                expected: Some(String::new()),
                origin: Origin::Carried(a_sha.clone()),
            });
            origin.push(*function);
        };
        if let Some(name) = &entry.name {
            push(None, Field::Name, name);
        }
        if let Some(comment) = &entry.comment {
            push(None, Field::Comment, comment);
        }
        for (offset, comment) in &entry.instructions {
            match placed.offset(*function, target, *offset) {
                Ok(at) => push(Some(at), Field::Comment, comment),
                Err(reason) => report.skip(*function, reason, 1),
            }
        }
    }
    let outcomes = if edits.is_empty() {
        Vec::new()
    } else if dry_run {
        store.preview(&b_sha, &edits)?
    } else {
        store.apply(&b_sha, edits.clone())?.outcomes
    };
    let [mut names_copied, mut comments, mut instructions, mut same] = [0usize; 4];
    for ((edit, from), outcome) in edits.iter().zip(&origin).zip(outcomes) {
        match outcome {
            Outcome::Saved { .. } => match (edit.field, edit.offset) {
                (Field::Name, _) => names_copied += 1,
                (Field::Comment, None) => comments += 1,
                (Field::Comment, Some(_)) => instructions += 1,
            },
            Outcome::Unchanged => same += 1,
            Outcome::Conflict { .. } if edit.field == Field::Name => {
                report.skip(*from, "already_named", 1);
            }
            Outcome::Conflict { .. } => report.skip(*from, "already_commented", 1),
            Outcome::Limit(_) => report.skip(*from, "limit", 1),
        }
    }
    let names_document = names.unusable_document();
    let revision = store.names().module(&b_sha).map(|module| module.revision);
    let mut document = json!({
        "schema": "wasm-annotation-carry-v1",
        "artifact_id": a_id,
        "compare_artifact_id": b_id,
        "sha256": a_sha,
        "compare_sha256": b_sha,
        "dry_run": dry_run,
        "methods": methods,
        "comparison": if table.complete { "complete" } else { "partial" },
        "annotated_functions": source.len(),
        "copied": {"names": names_copied, "comments": comments, "instruction_comments": instructions},
        "already_the_same": same,
        "skipped": report.counts,
        "skipped_functions": report.rows.iter().take(MAX_LISTED).map(|(function, reasons)| {
            let row = pairs.get(function);
            json!({"function": function, "compare_function": row.and_then(|row| row.b),
                "method": row.and_then(|row| row.method), "reasons": reasons})
        }).collect::<Vec<_>>(),
        "skipped_functions_omitted": report.rows.len().saturating_sub(MAX_LISTED),
        "revision": revision,
        "notice": "A match is a correspondence hypothesis, so a carried name or comment is one too. Nothing the second module already had was replaced.",
    });
    if let Some(status) = names_document {
        document["names_document"] = json!(status.as_str());
    }
    Ok(document)
}

fn entries(function: &Function) -> usize {
    usize::from(function.name.is_some())
        + usize::from(function.comment.is_some())
        + function.instructions.len()
}

/// What was left behind: entries by reason, and the functions they were on.
#[derive(Default)]
struct Report {
    counts: BTreeMap<&'static str, usize>,
    rows: BTreeMap<u32, BTreeMap<&'static str, usize>>,
}
impl Report {
    fn skip(&mut self, function: u32, reason: &'static str, entries: usize) {
        *self.counts.entry(reason).or_default() += entries;
        *self
            .rows
            .entry(function)
            .or_default()
            .entry(reason)
            .or_default() += entries;
    }
}

/// Where A's commented instructions sit in B. Offsets move between builds, so
/// an instruction is placed by its position in the body, and only when both
/// bodies are the same operators in the same order.
#[derive(Default)]
struct Placed {
    a: HashMap<u32, Instructions>,
    b: HashMap<u32, Instructions>,
}
impl Placed {
    fn new(
        root: &Path,
        a_id: &str,
        b_id: &str,
        source: &BTreeMap<u32, Function>,
        pairs: &HashMap<u32, &wasm_diff::Pairing>,
    ) -> Result<Self> {
        let (mut a, mut b): (Vec<u32>, Vec<u32>) = source
            .iter()
            .filter(|(_, function)| !function.instructions.is_empty())
            .filter_map(|(function, _)| Some((*function, pairs.get(function)?.b?)))
            .unzip();
        if a.is_empty() {
            return Ok(Self::default());
        }
        a.sort_unstable();
        b.sort_unstable();
        Ok(Self {
            a: instructions(&wasm_graph::artifact(root, a_id)?.bytes, &a)?,
            b: instructions(&wasm_graph::artifact(root, b_id)?.bytes, &b)?,
        })
    }
    fn offset(&self, a: u32, b: u32, at: u64) -> std::result::Result<u64, &'static str> {
        let (Some(from), Some(to)) = (self.a.get(&a), self.b.get(&b)) else {
            return Err("instructions_differ");
        };
        let position = from
            .binary_search_by_key(&at, |(offset, _)| *offset)
            .map_err(|_| "not_an_instruction")?;
        let same = from.len() == to.len() && from.iter().zip(to).all(|(x, y)| x.1 == y.1);
        if same {
            Ok(to[position].0)
        } else {
            Err("instructions_differ")
        }
    }
}
