//! `get_wasm_annotations`: one module's names and comments in pages, with a
//! filter an orchestrator can split work by, and the list of annotated modules.
use super::{Field, Function, Names};
use crate::{
    error::{Error, Result},
    wasm_graph::Functions,
    wasm_names::{Status, is_hash},
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

pub const PAGE_DEFAULT: usize = 200;
pub const PAGE_MAX: usize = 1000;
/// A page's rows stop here, indented as the MCP server measures them. One
/// function's row is always smaller, so every page makes progress.
const PAGE_BYTES: usize = 116 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    Annotated,
    Named,
    Unnamed,
    Commented,
}
impl Filter {
    fn parse(text: &str) -> Result<Self> {
        Ok(match text {
            "annotated" => Self::Annotated,
            "named" => Self::Named,
            "unnamed" => Self::Unnamed,
            "commented" => Self::Commented,
            _ => {
                return Err(Error::bad(
                    "filter is annotated, named, unnamed or commented",
                ));
            }
        })
    }
    fn as_str(self) -> &'static str {
        match self {
            Self::Annotated => "annotated",
            Self::Named => "named",
            Self::Unnamed => "unnamed",
            Self::Commented => "commented",
        }
    }
    fn admits(self, function: &Function) -> bool {
        match self {
            Self::Annotated => true,
            Self::Named => function.name.is_some(),
            Self::Unnamed => function.name.is_none(),
            Self::Commented => function.has_comment(),
        }
    }
}

/// A validated page request for one module.
pub struct Query {
    filter: Filter,
    after: Option<u32>,
    limit: usize,
    comments: bool,
}
impl Query {
    pub fn new(
        filter: Option<&str>,
        after: Option<u32>,
        limit: usize,
        comments: bool,
    ) -> Result<Self> {
        if limit == 0 || limit > PAGE_MAX {
            return Err(Error::bad(format!("limit is 1 to {PAGE_MAX}")));
        }
        Ok(Self {
            filter: filter.map_or(Ok(Filter::Annotated), Filter::parse)?,
            after,
            limit,
            comments,
        })
    }
}

/// Which module to read: a captured one, whose functions are then known, or
/// just its digest.
pub enum Source<'a> {
    Module(&'a Functions, &'a str),
    Digest(&'a str),
}

pub fn list(names: &Names, source: &Source<'_>, query: &Query) -> Result<Value> {
    let (sha, artifact, functions) = match source {
        Source::Module(functions, id) => (
            functions
                .sha256()
                .ok_or_else(|| Error::protocol("The artifact has no SHA-256"))?,
            Some(*id),
            Some(*functions),
        ),
        Source::Digest(sha) if is_hash(sha) => (*sha, None, None),
        Source::Digest(_) => {
            return Err(Error::bad(
                "sha256 is the module's 64 lowercase hex character SHA-256",
            ));
        }
    };
    let view = names.view(sha);
    let module_names: HashMap<u32, &str> =
        functions.map(Functions::module_names).unwrap_or_default();
    let nothing = Function::default();
    let after = |index: u32| query.after.is_none_or(|after| index > after);
    let annotated = view.module.iter().flat_map(|module| &module.functions);
    let candidates: Vec<(u32, &Function)> = if query.filter == Filter::Unnamed {
        let functions = functions.ok_or_else(|| {
            Error::bad("filter=unnamed lists a module's functions, so it needs artifact_id")
        })?;
        let first = functions.imported;
        (0..functions.defined())
            .filter_map(|position| u32::try_from(position).ok()?.checked_add(first))
            .map(|index| {
                let entry = view
                    .module
                    .and_then(|module| module.functions.get(&index))
                    .unwrap_or(&nothing);
                (index, entry)
            })
            .filter(|(_, entry)| entry.name.is_none())
            .collect()
    } else {
        annotated
            .map(|(index, entry)| (*index, entry))
            .filter(|(_, entry)| query.filter.admits(entry))
            .collect()
    };
    let total = candidates.len();
    let mut rows = Vec::new();
    let mut room = PAGE_BYTES;
    let mut last = None;
    let mut more = false;
    for (index, entry) in candidates.into_iter().filter(|(index, _)| after(*index)) {
        let mut row = row(index, entry, functions, &module_names, query.comments);
        let mut size = pretty_row_bytes(&row);
        // Only the marks of hundreds of long instruction comments can make one
        // row too large. The text stays and the row says what it left out.
        if size > PAGE_BYTES {
            drop_instruction_marks(&mut row);
            size = pretty_row_bytes(&row);
        }
        if rows.len() == query.limit || (size > room && !rows.is_empty()) {
            more = true;
            break;
        }
        room = room.saturating_sub(size);
        last = Some(index);
        rows.push(row);
    }
    let mut document = json!({
        "schema": "wasm-annotations-v1",
        "sha256": sha,
        "artifact_id": artifact,
        "status": view.status.as_str(),
        "revision": view.module.map(|module| module.revision),
        "filter": query.filter.as_str(),
        "counts": counts(view.module.map(|module| &module.functions)),
        "defined_functions": functions.map(Functions::defined),
        "imported_functions": functions.map(|functions| functions.imported),
        "total": total,
        "rows": rows,
        "next_after": last.filter(|_| more),
        "notice": "Researcher annotations, not evidence. module_name is what the module itself supplies.",
    });
    if let Some(status) = names.unusable_document() {
        document["names_document"] = json!(status.as_str());
    }
    Ok(document)
}

fn row(
    index: u32,
    entry: &Function,
    functions: Option<&Functions>,
    module_names: &HashMap<u32, &str>,
    comments: bool,
) -> Value {
    let mut row = Map::new();
    row.insert("function".into(), json!(index));
    if let Some(functions) = functions {
        // Null for an import, or an index this module does not have.
        let range = functions.range(index);
        row.insert("byte_offset".into(), json!(range.map(|range| range.0)));
        row.insert("byte_end".into(), json!(range.map(|range| range.1)));
        row.insert("module_name".into(), json!(module_names.get(&index)));
    }
    if let Some(name) = &entry.name {
        row.insert("analyst_name".into(), json!(name));
        mark(&mut row, "name_", entry, (Field::Name, None));
    }
    if comments {
        if let Some(comment) = &entry.comment {
            row.insert("analyst_comment".into(), json!(comment));
            mark(&mut row, "comment_", entry, (Field::Comment, None));
        }
        if !entry.instructions.is_empty() {
            let rows: Vec<Value> = entry
                .instructions
                .iter()
                .map(|(offset, comment)| {
                    let mut one = Map::new();
                    one.insert("offset".into(), json!(offset));
                    one.insert("analyst_comment".into(), json!(comment));
                    mark(&mut one, "", entry, (Field::Comment, Some(*offset)));
                    Value::Object(one)
                })
                .collect();
            row.insert("instructions".into(), Value::Array(rows));
        }
    }
    Value::Object(row)
}

/// When the entry was last written, and the module a carry copied it from.
/// Both are absent for an entry saved before the store kept them.
fn mark(row: &mut Map<String, Value>, prefix: &str, entry: &Function, slot: super::Slot) {
    let Some(mark) = entry.marks.get(&slot) else {
        return;
    };
    row.insert(format!("{prefix}updated_at_ms"), json!(mark.at_ms));
    if let Some(sha) = &mark.carried_from {
        row.insert(format!("{prefix}carried_from"), json!(sha));
    }
}

fn drop_instruction_marks(row: &mut Value) {
    for one in row["instructions"].as_array_mut().into_iter().flatten() {
        if let Some(one) = one.as_object_mut() {
            one.remove("updated_at_ms");
            one.remove("carried_from");
        }
    }
    row["instruction_marks_omitted"] = json!(true);
}

/// Bytes a row adds to the indented document.
fn pretty_row_bytes(value: &Value) -> usize {
    let text = serde_json::to_string_pretty(value).unwrap_or_default();
    text.len() + 4 * (text.matches('\n').count() + 1) + 2
}

fn counts(functions: Option<&std::collections::BTreeMap<u32, Function>>) -> Value {
    let entries = || functions.into_iter().flatten().map(|(_, entry)| entry);
    json!({
        "named": entries().filter(|entry| entry.name.is_some()).count(),
        "commented": entries().filter(|entry| entry.has_comment()).count(),
        "instruction_comments": entries().map(|entry| entry.instructions.len()).sum::<usize>(),
    })
}

/// Every module with annotations, and a tag that changes with any of them.
/// `tag` per module changes whenever that module's annotations may have.
pub fn modules(names: &Names) -> (Value, String) {
    let mut rows: Vec<(&str, &str, Option<&super::Module>)> = names
        .each()
        .filter(|(_, _, module)| module.is_none_or(|module| !module.functions.is_empty()))
        .collect();
    rows.sort_unstable_by_key(|(sha, _, _)| *sha);
    let mut digest = Sha256::new();
    for (sha, tag, _) in &rows {
        digest.update(sha);
        digest.update(tag);
    }
    if let Some(status) = names.unusable_document() {
        digest.update(status.as_str());
    }
    let etag = format!(
        "\"wasm-annotations-{}\"",
        hex::encode(&digest.finalize()[..8])
    );
    let total = rows.len();
    let listed: Vec<Value> = rows
        .iter()
        .map(|(sha, tag, module)| {
            let status = if module.is_some() {
                Status::Ready
            } else {
                Status::Malformed
            };
            json!({"sha256": sha, "tag": tag, "status": status.as_str(),
                "revision": module.map(|module| module.revision),
                "counts": counts(module.map(|module| &module.functions))})
        })
        .collect();
    let mut document = json!({
        "schema": "wasm-annotation-modules-v1",
        "total": total,
        "modules": listed,
        "notice": "Modules with researcher names or comments. Read one with sha256 or artifact_id.",
    });
    if let Some(status) = names.unusable_document() {
        document["names_document"] = json!(status.as_str());
    }
    (document, etag)
}
