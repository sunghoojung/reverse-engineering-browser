//! Researcher names and comments for Wasm functions, at the size of a real
//! module and for several writers at once
//! (`protocol/wasm-annotations-v1.md`).
//!
//! Each module's annotations are one file named by the module's SHA-256 in a
//! folder beside the Analyst library, so writers of different modules never
//! meet. A write names the entries it changes and what it last read there: it
//! waits its turn, sees every earlier write, and conflicts only on an entry
//! that changed. Publication is the Analyst library's own: an exclusive lease,
//! a private temporary file, synchronization, then a rename.
//!
//! An annotation is interpretation, never evidence. `wasm_names` joins it into
//! the Wasm reads beside the captured identity.
mod actions;
mod carry;
mod listing;
mod store;
#[cfg(test)]
mod tests;
mod text;

use crate::{
    error::{Code, Error, Result},
    wasm_names::valid_name,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub use actions::{action, compares, set_function_name};
pub use carry::carry;
pub use listing::{PAGE_DEFAULT, Query, Source, list, modules};
use store::Applied;
pub use store::{Names, Store, View};
pub(crate) use text::json_bytes;
use text::{normalize_comment, refuse_captured, valid_comment};

pub const KIND: &str = "reb-wasm-annotations";
/// Appended to the Analyst library's file name: the folder that holds one
/// file per module.
pub const FOLDER_SUFFIX: &str = ".wasm-annotations-v1";
/// A comment is a few paragraphs: 4,096 bytes is about sixty lines of
/// seventy characters. Longer notes belong in an Analyst scratchpad.
pub const MAX_COMMENT_BYTES: usize = 4096;
/// One function's instruction comments. With the two bounds together one
/// function's annotations always fit one MCP result (131,072 bytes), even when
/// every byte is one JSON escapes to two.
pub const MAX_INSTRUCTION_COMMENTS: usize = 256;
pub const MAX_INSTRUCTION_COMMENT_BYTES: usize = 40 * 1024;
/// One module's annotations as JSON, which every write serializes whole:
/// about 200,000 named functions, or 5,000 with 3 KiB of comments each.
pub const MAX_MODULE_BYTES: usize = 16 * 1024 * 1024;
/// Modules with annotations. The module list is one answer, and this many
/// rows of it stay under the MCP server's inline limit.
pub const MAX_MODULES: usize = 256;
/// Entries one bulk write changes.
pub const MAX_ENTRIES: usize = 1000;
/// The largest integer JavaScript keeps exactly.
const MAX_OFFSET: u64 = 9_007_199_254_740_991;

/// What one function carries. An entry with nothing in it is not kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Function {
    pub name: Option<String>,
    pub comment: Option<String>,
    /// Comments by module byte offset, as `inspect_wasm` numbers instructions.
    pub instructions: BTreeMap<u64, String>,
}
impl Function {
    fn is_empty(&self) -> bool {
        self.name.is_none() && self.comment.is_none() && self.instructions.is_empty()
    }
    fn has_comment(&self) -> bool {
        self.comment.is_some() || !self.instructions.is_empty()
    }
    fn slot(&self, offset: Option<u64>, field: Field) -> &str {
        match (field, offset) {
            (Field::Name, _) => self.name.as_deref(),
            (Field::Comment, None) => self.comment.as_deref(),
            (Field::Comment, Some(at)) => self.instructions.get(&at).map(String::as_str),
        }
        .unwrap_or("")
    }
    /// At least the bytes this entry adds to the serialized file.
    fn weight(&self) -> usize {
        64 + self.name.as_deref().map_or(0, json_bytes)
            + self.comment.as_deref().map_or(0, json_bytes)
            + self
                .instructions
                .values()
                .map(|text| 40 + json_bytes(text))
                .sum::<usize>()
    }
}

/// One module's annotations as a file held them.
#[derive(Clone, Debug, Default)]
pub struct Module {
    /// Counts the module's writes; zero before the first one.
    pub revision: u64,
    pub functions: BTreeMap<u32, Function>,
    weight: usize,
}
impl Module {
    pub fn name(&self, function: u32) -> Option<&str> {
        self.functions.get(&function)?.name.as_deref()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Name,
    Comment,
}
impl Field {
    fn as_str(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Comment => "comment",
        }
    }
}
/// One change to one entry: a function's name, its comment, or the comment on
/// one of its instructions. An empty text clears the entry.
#[derive(Clone, Debug)]
pub struct Edit {
    pub function: u32,
    pub offset: Option<u64>,
    pub field: Field,
    pub text: String,
    /// What the writer last read there, empty for nothing. Without it the
    /// write is unconditional.
    pub expected: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Saved { previous: String },
    Unchanged,
    Conflict { current: String },
    Limit(&'static str),
}

impl Module {
    /// Applies one edit, or says why it was not. The other entries are never
    /// touched.
    fn apply(&mut self, edit: &Edit) -> Outcome {
        let mut entry = self
            .functions
            .get(&edit.function)
            .cloned()
            .unwrap_or_default();
        let current = entry.slot(edit.offset, edit.field).to_owned();
        if current == edit.text {
            return Outcome::Unchanged;
        }
        if edit
            .expected
            .as_ref()
            .is_some_and(|expected| *expected != current)
        {
            return Outcome::Conflict { current };
        }
        let before = if self.functions.contains_key(&edit.function) {
            entry.weight()
        } else {
            0
        };
        let text = (!edit.text.is_empty()).then(|| edit.text.clone());
        match (edit.field, edit.offset, text) {
            (Field::Name, _, text) => entry.name = text,
            (Field::Comment, None, text) => entry.comment = text,
            (Field::Comment, Some(at), Some(text)) => {
                entry.instructions.insert(at, text);
            }
            (Field::Comment, Some(at), None) => {
                entry.instructions.remove(&at);
            }
        }
        let after = if entry.is_empty() { 0 } else { entry.weight() };
        // `parse` refuses a file past either bound, so every edit is measured:
        // a text of the same or a shorter length can still be longer as JSON.
        if let Some(limit) = instruction_limit(&entry) {
            return Outcome::Limit(limit);
        }
        let weight = self.weight - before + after;
        if weight > MAX_MODULE_BYTES {
            return Outcome::Limit("module_bytes");
        }
        self.weight = weight;
        if entry.is_empty() {
            self.functions.remove(&edit.function);
        } else {
            self.functions.insert(edit.function, entry);
        }
        Outcome::Saved { previous: current }
    }
}

fn instruction_limit(function: &Function) -> Option<&'static str> {
    if function.instructions.len() > MAX_INSTRUCTION_COMMENTS {
        return Some("function_instruction_comments");
    }
    (function
        .instructions
        .values()
        .map(String::len)
        .sum::<usize>()
        > MAX_INSTRUCTION_COMMENT_BYTES)
        .then_some("function_instruction_comment_bytes")
}

// ---------------------------------------------------------------------------
// The stored form. Closed: serde refuses unknown and repeated members, and a
// number written as anything but an integer.

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredModule {
    document_kind: String,
    contract_version: u32,
    module_sha256: String,
    revision: u64,
    updated_at_ms: u64,
    functions: Vec<StoredFunction>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredFunction {
    function: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    comment: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    instructions: Vec<StoredInstruction>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredInstruction {
    offset: u64,
    comment: String,
}

/// The module a file holds, or None when any part of it is not exactly what
/// this version writes. A refused file joins nothing and is never overwritten.
fn parse(bytes: &[u8], sha256: &str) -> Option<Module> {
    let stored: StoredModule = serde_json::from_slice(bytes).ok()?;
    if stored.document_kind != KIND
        || stored.contract_version != 1
        || stored.module_sha256 != sha256
        || stored.revision > MAX_OFFSET
    {
        return None;
    }
    let mut module = Module {
        revision: stored.revision,
        ..Module::default()
    };
    for entry in stored.functions {
        let mut function = Function {
            name: entry.name,
            comment: entry.comment,
            instructions: BTreeMap::new(),
        };
        for instruction in entry.instructions {
            if instruction.offset > MAX_OFFSET
                || !valid_comment(&instruction.comment)
                || function
                    .instructions
                    .insert(instruction.offset, instruction.comment)
                    .is_some()
            {
                return None;
            }
        }
        if function.is_empty()
            || function
                .name
                .as_deref()
                .is_some_and(|name| !valid_name(name))
            || function
                .comment
                .as_deref()
                .is_some_and(|comment| !valid_comment(comment))
            || instruction_limit(&function).is_some()
        {
            return None;
        }
        module.weight += function.weight();
        if module.functions.insert(entry.function, function).is_some() {
            return None;
        }
    }
    (module.weight <= MAX_MODULE_BYTES).then_some(module)
}

fn serialize(module: &Module, sha256: &str) -> Result<Vec<u8>> {
    let stored = StoredModule {
        document_kind: KIND.into(),
        contract_version: 1,
        module_sha256: sha256.into(),
        revision: module.revision,
        updated_at_ms: crate::validation::now_ms(),
        functions: module
            .functions
            .iter()
            .map(|(function, entry)| StoredFunction {
                function: *function,
                name: entry.name.clone(),
                comment: entry.comment.clone(),
                instructions: entry
                    .instructions
                    .iter()
                    .map(|(offset, comment)| StoredInstruction {
                        offset: *offset,
                        comment: comment.clone(),
                    })
                    .collect(),
            })
            .collect(),
    };
    let mut bytes = serde_json::to_vec(&stored)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// What a refused entry's limit is, for the reader of the result.
fn limit_text(limit: &str) -> String {
    match limit {
        "function_instruction_comments" => {
            format!("A function holds at most {MAX_INSTRUCTION_COMMENTS} instruction comments")
        }
        "function_instruction_comment_bytes" => format!(
            "A function's instruction comments hold at most {} KiB together",
            MAX_INSTRUCTION_COMMENT_BYTES / 1024
        ),
        _ => format!(
            "One module's annotations hold at most {} MiB",
            MAX_MODULE_BYTES / 1024 / 1024
        ),
    }
}
fn over_limit(limit: &str) -> Error {
    Error::bad(format!(
        "{}. Clear or shorten one first; nothing was saved",
        limit_text(limit)
    ))
    .with_code(Code::ResourceLimit)
}
