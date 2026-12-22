//! Researcher names and comments joined into the agent-facing Wasm reads.
//!
//! A name is interpretation, never evidence. It is keyed by the module's
//! SHA-256 and the function index in the full index space, imports included,
//! so it follows identical module bytes across sessions, and it lives in the
//! annotation store (`wasm_annotations`). Reads add it beside the captured
//! identity as `analyst_name`, and comments as `analyst_comment`; no captured
//! field is replaced.
//!
//! Versions before that store kept Wasm names in the evidence-names scratchpad
//! of the Local Analyst library. `document` still reads them there, validated
//! exactly as the UI validates that document (`evidence_names.js`), so the
//! store can show and then move them.
mod document;
#[cfg(test)]
mod tests;

use crate::wasm_annotations::{Module, Names, View, json_bytes};
pub(crate) use document::{Legacy, forbidden, is_hash, legacy_of, without_wasm_names};
pub use document::{normalize_name, valid_name};
use serde_json::{Map, Value, json};

pub const KIND: &str = "reb-evidence-names";
pub const SUFFIX: &str = ".reb-names.json";
#[cfg(test)]
pub const FILE_NAME: &str = "Evidence names.reb-names.json";
pub const MAX_NAMES: usize = 500;
pub const MAX_CHARACTERS: usize = 80;
pub const MAX_DOCUMENT_BYTES: usize = 32_768;
/// VM program groups and Wasm module groups are bounded separately.
pub const MAX_GROUPS: usize = 64;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
/// Names one read lists. `get_wasm_annotations` pages the others.
pub const PAGE_NAMES: usize = 500;
/// The JSON those names may take indented as the MCP server measures it, so a
/// read that carries them keeps room for its own content.
const PAGE_BYTES: usize = 40 * 1024;
/// Comment text one function read carries, as JSON. A function's comments past
/// it are counted and paged by `get_wasm_annotations`.
const COMMENT_BYTES: usize = 24 * 1024;
const NOTICE: &str = "Researcher names from the local annotation store, keyed by module SHA-256 and function index. A name is interpretation, not evidence; captured names stay in their own fields. get_wasm_annotations pages every name and comment.";

/// The canonical key lanes share: `wasm-function:<sha256>:<index>`.
pub fn key(sha256: &str, function: u32) -> String {
    format!("wasm-function:{sha256}:{function}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Nothing is saved.
    None,
    Ready,
    Malformed,
    /// Several evidence-names documents exist.
    Ambiguous,
    /// The library itself could not be read.
    Unavailable,
}
impl Status {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Ready => "ready",
            Self::Malformed => "malformed",
            Self::Ambiguous => "ambiguous",
            Self::Unavailable => "unavailable",
        }
    }
}

impl Names {
    /// The `analyst_names` member of a document that spans several modules.
    pub fn summary(&self, joined: usize) -> Value {
        let status = if self.is_empty() {
            Status::None
        } else {
            Status::Ready
        };
        let mut member = Map::new();
        member.insert("status".into(), json!(status.as_str()));
        member.insert("notice".into(), json!(NOTICE));
        member.insert("joined".into(), json!(joined));
        let unreadable = self.unreadable();
        if unreadable > 0 {
            member.insert("unreadable_modules".into(), json!(unreadable));
        }
        self.names_document(&mut member);
        Value::Object(member)
    }
    /// The `analyst_names` member of a one-module document: the names whose
    /// index lies inside its `functions` index space as `[index, name]` pairs
    /// in index order, as many as one page holds. When they do not all fit,
    /// `refers_to` picks the functions this document mentions; without any,
    /// `next_after` continues in `get_wasm_annotations`.
    pub fn module_member(&self, sha256: &str, functions: u64, refers_to: &[u32]) -> Value {
        let View { status, module } = self.view(sha256);
        let mut member = Map::new();
        member.insert("status".into(), json!(status.as_str()));
        member.insert("notice".into(), json!(NOTICE));
        member.insert("module_sha256".into(), json!(sha256));
        member.insert(
            "revision".into(),
            module.map_or(Value::Null, |module| json!(module.revision)),
        );
        let named: Vec<(u32, &str)> = module
            .iter()
            .flat_map(|module| &module.functions)
            .filter(|(index, _)| u64::from(**index) < functions)
            .filter_map(|(index, function)| Some((*index, function.name.as_deref()?)))
            .collect();
        let total = named.len();
        let mut page = first_page(&named);
        let mut next = (page.len() < total).then(|| page.last().map(|(index, _)| *index));
        if next.is_some() && !refers_to.is_empty() {
            let mut wanted = refers_to.to_vec();
            wanted.sort_unstable();
            let referred: Vec<(u32, &str)> = named
                .iter()
                .filter(|(index, _)| wanted.binary_search(index).is_ok())
                .copied()
                .collect();
            page = first_page(&referred).to_vec();
            next = Some(None);
        }
        member.insert("functions".into(), json!(page));
        member.insert("total".into(), json!(total));
        member.insert("next_after".into(), json!(next.flatten()));
        self.names_document(&mut member);
        Value::Object(member)
    }
    /// Says when the evidence-names document, where older versions kept Wasm
    /// names, cannot be read: names may be missing here because of it.
    fn names_document(&self, member: &mut Map<String, Value>) {
        if let Some(status) = self.unusable_document() {
            member.insert("names_document".into(), json!(status.as_str()));
        }
    }
    /// The `analyst_comments` member of a one-function document: its own
    /// comment and those on its instructions, in offset order.
    pub fn function_comments(&self, sha256: &str, function: u32) -> Option<Value> {
        let entry = self.module(sha256)?.functions.get(&function)?;
        let mut member = Map::new();
        if let Some(comment) = &entry.comment {
            member.insert("analyst_comment".into(), json!(comment));
        }
        let mut room = COMMENT_BYTES;
        let shown: Vec<Value> = entry
            .instructions
            .iter()
            .take_while(|(_, comment)| {
                // Indented, a row adds its two member names and four lines.
                let size = json_bytes(comment) + 96;
                let fits = size <= room;
                room = room.saturating_sub(size);
                fits
            })
            .map(|(offset, comment)| json!({"offset": offset, "analyst_comment": comment}))
            .collect();
        if member.is_empty() && entry.instructions.is_empty() {
            return None;
        }
        let omitted = entry.instructions.len() - shown.len();
        member.insert("instructions".into(), Value::Array(shown));
        member.insert("omitted_instructions".into(), json!(omitted));
        Some(Value::Object(member))
    }
}
/// The leading names that fit one page.
fn first_page<'n>(named: &[(u32, &'n str)]) -> Vec<(u32, &'n str)> {
    let mut room = PAGE_BYTES;
    named
        .iter()
        .take(PAGE_NAMES)
        .take_while(|(_, name)| {
            // Indented, a pair is four lines around the index and the name.
            let size = json_bytes(name) + 48;
            let fits = size <= room;
            room = room.saturating_sub(size);
            fits
        })
        .copied()
        .collect()
}

/// Device, inode, length and modification time. Every library write renames
/// a new file into place, so a new generation always has a new inode.
pub(crate) type Fingerprint = Option<(u64, u64, u64, i64, i64)>;

#[cfg(unix)]
pub(crate) fn fingerprint(path: &std::path::Path) -> Fingerprint {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path).ok().map(|meta| {
        (
            meta.dev(),
            meta.ino(),
            meta.len(),
            meta.mtime(),
            meta.mtime_nsec(),
        )
    })
}
#[cfg(not(unix))]
pub(crate) fn fingerprint(_: &std::path::Path) -> Fingerprint {
    None
}

// ---------------------------------------------------------------------------
// Joins. Each adds `analyst_name` beside a captured function identity and one
// `analyst_names` status member; nothing captured is changed or removed.

/// `inspect_wasm`: function headers, imports, declarations and the start row
/// by their `function_index`; call and `ref.func` rows by
/// `target_function_index`.
pub fn annotate_inspection(document: &mut Value, names: &Names) {
    let Some(sha) = document["sha256"].as_str().map(str::to_owned) else {
        return;
    };
    let total = document["imported_functions"].as_u64().unwrap_or(0)
        + document["defined_functions"].as_u64().unwrap_or(0);
    if let Some(module) = names.module(&sha)
        && let Some(rows) = document["rows"].as_array_mut()
    {
        for row in rows {
            let header = matches!(
                row["kind"].as_str(),
                Some("function" | "import" | "declaration" | "start")
            );
            let lookup = |field: &str| {
                row[field]
                    .as_u64()
                    .and_then(|index| u32::try_from(index).ok())
                    .and_then(|index| module.name(index))
                    .map(str::to_owned)
            };
            let own = header.then(|| lookup("function_index")).flatten();
            let target = lookup("target_function_index");
            if let Some(comment) = row_comment(module, row, header) {
                row["analyst_comment"] = json!(comment);
            }
            if let Some(name) = own {
                row["analyst_name"] = json!(name);
            }
            if let Some(name) = target {
                row["target_analyst_name"] = json!(name);
            }
        }
    }
    // A windowed read can drop rows but not the module's names.
    document["analyst_names"] = names.module_member(&sha, total, &[]);
}

/// The comment on a row: a function's on its header, an instruction's on the
/// row that starts at its offset.
fn row_comment(module: &Module, row: &Value, header: bool) -> Option<String> {
    let function = row["function_index"]
        .as_u64()
        .and_then(|index| u32::try_from(index).ok())?;
    let entry = module.functions.get(&function)?;
    if header && row["kind"] != "start" {
        entry.comment.clone()
    } else if row["kind"] == "instruction" {
        entry
            .instructions
            .get(&row["byte_offset"].as_u64()?)
            .cloned()
    } else {
        None
    }
}

/// Appends members to a document built as text, before its closing brace.
pub fn append_members(mut document: String, members: &[(&str, Value)]) -> String {
    if members.is_empty() || !document.ends_with('}') {
        return document;
    }
    document.pop();
    for (key, value) in members {
        document.push(',');
        document.push_str(&serde_json::to_string(key).expect("JSON key"));
        document.push(':');
        document.push_str(&serde_json::to_string(value).expect("JSON value"));
    }
    document.push('}');
    document
}

/// `get_xrefs`: the selection and every row that names a Wasm function of the
/// selected module.
pub fn annotate_xrefs(document: &mut Value, names: &Names) {
    let selection = &document["selection"];
    let Some(sha) = selection["wasm_sha256"].as_str().map(str::to_owned) else {
        return;
    };
    let mut joined = 0usize;
    if let Some(module) = names.module(&sha) {
        let name_of = |value: &Value| {
            value
                .as_u64()
                .and_then(|index| u32::try_from(index).ok())
                .and_then(|index| module.name(index))
                .map(str::to_owned)
        };
        if let Some(name) = name_of(&document["selection"]["function_index"]) {
            document["selection"]["analyst_name"] = json!(name);
            joined += 1;
        }
        if let Some(pages) = document["pages"].as_object_mut() {
            for page in pages.values_mut() {
                for row in page["rows"].as_array_mut().into_iter().flatten() {
                    if let Some(name) = name_of(&row["function_index"]) {
                        row["analyst_name"] = json!(name);
                        joined += 1;
                    }
                }
            }
        }
    }
    document["analyst_names"] = names.summary(joined);
}

/// The names of `modules`, as the evidence-names document's `wasm_modules`
/// spells them, for tests of the documents they join.
#[cfg(test)]
pub(crate) fn test_names(modules: Value) -> Names {
    use crate::wasm_annotations::Function;
    Names::of(
        modules
            .as_array()
            .unwrap()
            .iter()
            .map(|module| {
                let mut out = Module::default();
                for entry in module["functions"].as_array().unwrap() {
                    out.functions.insert(
                        entry["function"].as_u64().unwrap() as u32,
                        Function {
                            name: Some(entry["name"].as_str().unwrap().into()),
                            ..Function::default()
                        },
                    );
                }
                (module["sha256"].as_str().unwrap().into(), out)
            })
            .collect(),
    )
}

/// `get_request_stack`: Wasm frames by `module_sha256` and `function_index`,
/// in the stack and in every task segment.
pub fn annotate_request_stack(document: &mut Value, names: &Names) {
    let mut joined = 0usize;
    if !names.is_empty() {
        let mut mark = |frames: Option<&mut Vec<Value>>| {
            for frame in frames.into_iter().flatten() {
                let name = frame["module_sha256"].as_str().and_then(|sha| {
                    frame["function_index"]
                        .as_u64()
                        .and_then(|index| u32::try_from(index).ok())
                        .and_then(|index| names.function(sha, index))
                });
                if let Some(name) = name.map(str::to_owned) {
                    frame["analyst_name"] = json!(name);
                    joined += 1;
                }
            }
        };
        mark(document["frames"].as_array_mut());
        for segment in document["task_segments"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            mark(segment["frames"].as_array_mut());
        }
    }
    document["analyst_names"] = names.summary(joined);
}
