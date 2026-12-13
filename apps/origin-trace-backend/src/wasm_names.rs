//! Researcher names for Wasm functions, joined into the agent-facing Wasm reads.
//!
//! A name is interpretation, never evidence. It lives in the one evidence-names
//! scratchpad of the Local Analyst library (`docs/product/evidence-names-v1.md`)
//! and is keyed by the module's SHA-256 and the function index in the full
//! index space, imports included, so it follows identical module bytes across
//! sessions. Reads add it beside the captured identity as `analyst_name`; no
//! captured field is replaced. The document is validated exactly as the UI
//! validates it (`apps/research-ui/evidence_names.js`): a document the UI would
//! refuse joins no name here either.
//!
//! The library file is at most 1 MiB and the names document at most 32 KiB, so
//! a parse is bounded. A stat-keyed cache keeps the common path to one
//! `stat` per read, and a library without Wasm names leaves every document
//! untouched apart from its small `analyst_names` status member.
mod document;
#[cfg(test)]
mod tests;

use crate::{
    error::{Code, Error, Result},
    workspace::Store,
};
pub use document::normalize_name;
use document::{Modules, hash, locate, names_of, validate};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
};
use unicode_casefold::UnicodeCaseFold;

pub const KIND: &str = "reb-evidence-names";
pub const SUFFIX: &str = ".reb-names.json";
pub const FILE_NAME: &str = "Evidence names.reb-names.json";
pub const MAX_NAMES: usize = 500;
pub const MAX_CHARACTERS: usize = 80;
pub const MAX_DOCUMENT_BYTES: usize = 32_768;
/// VM program groups and Wasm module groups are bounded separately.
pub const MAX_GROUPS: usize = 64;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const NOTICE: &str = "Researcher names from the local Analyst library, keyed by module SHA-256 and function index. A name is interpretation, not evidence; captured names stay in their own fields.";

/// The canonical key lanes share: `wasm-function:<sha256>:<index>`.
pub fn key(sha256: &str, function: u32) -> String {
    format!("wasm-function:{sha256}:{function}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// No names document exists yet.
    None,
    Ready,
    Malformed,
    Ambiguous,
    /// The library itself could not be read.
    Unavailable,
}
impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Ready => "ready",
            Self::Malformed => "malformed",
            Self::Ambiguous => "ambiguous",
            Self::Unavailable => "unavailable",
        }
    }
}

/// The Wasm names one library generation holds.
#[derive(Debug)]
pub struct Names {
    pub status: Status,
    pub generation: Option<u64>,
    pub file: Option<String>,
    modules: Modules,
}
impl Names {
    fn unavailable() -> Self {
        Self {
            status: Status::Unavailable,
            generation: None,
            file: None,
            modules: HashMap::new(),
        }
    }
    /// The researcher name of one function, if the document is usable.
    pub fn function(&self, sha256: &str, function: u32) -> Option<&str> {
        self.modules
            .get(sha256)
            .and_then(|module| module.get(&function))
            .map(String::as_str)
    }
    pub fn module(&self, sha256: &str) -> Option<&BTreeMap<u32, String>> {
        self.modules.get(sha256)
    }
    /// Whether any read would change: the unnamed path skips every join.
    pub fn is_empty(&self) -> bool {
        self.modules.is_empty()
    }
    fn status_member(&self) -> Map<String, Value> {
        let mut member = Map::new();
        member.insert("status".into(), json!(self.status.as_str()));
        member.insert("file".into(), json!(self.file));
        member.insert("library_generation".into(), json!(self.generation));
        member.insert("notice".into(), json!(NOTICE));
        member
    }
    /// The `analyst_names` member of a document that spans several modules.
    pub fn summary(&self, joined: usize) -> Value {
        let mut member = self.status_member();
        member.insert("joined".into(), json!(joined));
        Value::Object(member)
    }
    /// The `analyst_names` member of a one-module document: every name of the
    /// module whose index lies inside its `functions` index space, as
    /// `[index, name]` pairs in index order.
    pub fn module_member(&self, sha256: &str, functions: u64) -> Value {
        let mut member = self.status_member();
        member.insert("module_sha256".into(), json!(sha256));
        let pairs: Vec<Value> = self
            .module(sha256)
            .into_iter()
            .flatten()
            .filter(|(index, _)| u64::from(**index) < functions)
            .map(|(index, name)| json!([index, name]))
            .collect();
        member.insert("functions".into(), Value::Array(pairs));
        Value::Object(member)
    }
}

// ---------------------------------------------------------------------------
// The cache.

/// Device, inode, length and modification time. Every library write renames
/// a new file into place, so a new generation always has a new inode.
pub(crate) type Fingerprint = Option<(u64, u64, u64, i64, i64)>;

#[derive(Default)]
pub struct Cache(Mutex<Option<(Fingerprint, Arc<Names>)>>);
impl Cache {
    /// The current names, rereading the library only when its file changed.
    /// An unreadable library joins nothing and says so.
    pub fn get(&self, store: &Store) -> Arc<Names> {
        let fingerprint = fingerprint(&store.path);
        if let Some((cached, names)) = self.0.lock().unwrap().as_ref()
            && *cached == fingerprint
        {
            return names.clone();
        }
        let names = Arc::new(match store.load() {
            Ok(library) => names_of(&library),
            Err(_) => Names::unavailable(),
        });
        *self.0.lock().unwrap() = Some((fingerprint, names.clone()));
        names
    }
}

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
                    .and_then(|index| module.get(&index))
                    .cloned()
            };
            let own = header.then(|| lookup("function_index")).flatten();
            let target = lookup("target_function_index");
            if let Some(name) = own {
                row["analyst_name"] = json!(name);
            }
            if let Some(name) = target {
                row["target_analyst_name"] = json!(name);
            }
        }
    }
    // A windowed read can drop rows but not the module's names.
    document["analyst_names"] = names.module_member(&sha, total);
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
                .and_then(|index| module.get(&index))
                .cloned()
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

/// The names a ready library holds for `modules`, its `wasm_modules` member,
/// for tests of the documents they join.
#[cfg(test)]
pub(crate) fn test_names(modules: Value) -> Names {
    let document = json!({"document_kind": KIND, "contract_version": 2,
        "scope": "local-analyst-library", "requests": [], "artifacts": [], "vm_programs": [],
        "wasm_modules": modules});
    names_of(
        &json!({"generation": 3, "files": [{"id": 1, "folder_id": 1, "name": FILE_NAME,
        "kind": "scratchpad", "language": "json", "content": document.to_string()}]}),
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

// ---------------------------------------------------------------------------
// The narrow write: one function's name, read-modify-written by the backend.

fn projection(file: &Value) -> Value {
    json!({"id":file["id"],"folder_id":file["folder_id"],"name":file["name"],
        "kind":file["kind"],"language":file["language"],"content":file["content"]})
}

/// Sets, replaces or clears one function's name and returns what changed.
/// Other names, other files and the folders are preserved; a stale library
/// generation is refused with 409 by `Store::replace`, never retried.
pub fn set_function_name(store: &Store, request: &Value) -> Result<Value> {
    set_function_name_with(store, request, || {})
}

/// `between` runs after the library is read and before it is replaced, where
/// another writer can land. The replacement carries the generation that was
/// read, so such a write is refused with 409 instead of being overwritten.
fn set_function_name_with(store: &Store, request: &Value, between: impl FnOnce()) -> Result<Value> {
    let object = request
        .as_object()
        .ok_or_else(|| Error::bad("Wasm function name request must be an object"))?;
    let allowed = ["action", "sha256", "function", "name", "expected_name"];
    if let Some(field) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(Error::bad(format!(
            "Wasm function name request has an unknown field: {}",
            if field.len() <= 64 { field } else { "(long)" }
        )));
    }
    for field in ["sha256", "function", "name"] {
        if !object.contains_key(field) {
            return Err(Error::bad(format!(
                "Wasm function name request needs {field}"
            )));
        }
    }
    if !hash(&request["sha256"]) {
        return Err(Error::bad(
            "sha256 is the module's 64 lowercase hex character SHA-256",
        ));
    }
    let sha = request["sha256"].as_str().unwrap().to_owned();
    let function = request["function"]
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| {
            Error::bad("function is an index in the full function index space, imports included")
        })?;
    let name = normalize_name(
        request["name"]
            .as_str()
            .ok_or_else(|| Error::bad("name is a string; an empty name clears it"))?,
    )?;
    let expected = match object.get("expected_name") {
        None => None,
        Some(Value::Null) => Some(String::new()),
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => {
            return Err(Error::bad(
                "expected_name is the current name, or null for an unnamed function",
            ));
        }
    };
    let library = store.load()?;
    let located = locate(&library);
    match located.status {
        Status::Ambiguous => {
            return Err(Error::conflict(format!(
                "Several names documents ({SUFFIX}) exist in Analyst. Keep exactly one; nothing was saved"
            )));
        }
        Status::Malformed => {
            return Err(Error::conflict(format!(
                "{} is malformed or uses an unsupported version. It stays unchanged; nothing was saved",
                located
                    .file
                    .and_then(|file| file["name"].as_str())
                    .unwrap_or(FILE_NAME)
            )));
        }
        _ => {}
    }
    let current = located
        .names
        .get(&sha)
        .and_then(|module| module.get(&function))
        .cloned()
        .unwrap_or_default();
    let generation = library["generation"].as_u64().unwrap_or(0);
    let result = |name: &str, changed: bool, generation: u64, file: &str| {
        json!({"schema":"wasm-function-name-result-v1","key":key(&sha, function),
            "sha256":sha,"function":function,"name":(!name.is_empty()).then_some(name),
            "previous_name":(!current.is_empty()).then_some(current.as_str()),
            "changed":changed,"library_generation":generation,"file":file})
    };
    if let Some(expected) = &expected
        && *expected != current
    {
        return Err(Error::conflict(if current.is_empty() {
            "The saved name was cleared elsewhere; nothing was saved. Read it again before renaming"
                .to_owned()
        } else {
            format!(
                "The saved name is now \"{current}\"; nothing was saved. Pass it as expected_name to replace it"
            )
        }));
    }
    let file_name = located
        .file
        .and_then(|file| file["name"].as_str())
        .unwrap_or(FILE_NAME)
        .to_owned();
    if current == name {
        return Ok(result(&name, false, generation, &file_name));
    }
    let mut document = located.document.unwrap_or_else(|| {
        json!({"document_kind":KIND,"contract_version":1,"scope":"local-analyst-library",
            "requests":[],"artifacts":[],"vm_programs":[]})
    });
    let mut modules: Vec<Value> = document
        .as_object_mut()
        .and_then(|object| object.remove("wasm_modules"))
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default();
    let at = modules.iter().position(|module| module["sha256"] == sha);
    match (at, name.is_empty()) {
        (Some(at), _) => {
            let functions = modules[at]["functions"].as_array_mut().unwrap();
            let entry = functions.iter().position(|e| e["function"] == function);
            match (entry, name.is_empty()) {
                (Some(entry), true) => {
                    functions.remove(entry);
                }
                (Some(entry), false) => functions[entry]["name"] = json!(name),
                (None, false) => functions.push(json!({"function":function,"name":name})),
                (None, true) => {}
            }
            if functions.is_empty() {
                modules.remove(at);
            }
        }
        (None, false) => {
            modules.push(json!({"sha256":sha,"functions":[{"function":function,"name":name}]}))
        }
        (None, true) => {}
    }
    // A library without Wasm names stays a version 1 document, which builds
    // that predate Wasm names keep reading.
    let object = document.as_object_mut().unwrap();
    if modules.is_empty() {
        object.insert("contract_version".into(), json!(1));
    } else {
        object.insert("contract_version".into(), json!(2));
        object.insert("wasm_modules".into(), Value::Array(modules));
    }
    if validate(&document).is_none() {
        return Err(Error::bad(format!(
            "The names document holds at most {MAX_NAMES} names, {MAX_GROUPS} Wasm modules and {} KiB, the Analyst file limit. Clear or shorten a name first; nothing was saved",
            MAX_DOCUMENT_BYTES / 1024
        ))
        .with_code(Code::ResourceLimit));
    }
    let content = serde_json::to_string(&document)?;
    let mut files: Vec<Value> = library["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|file| located.file.is_none_or(|own| own["id"] != file["id"]))
        .map(projection)
        .collect();
    match located.file {
        Some(own) => {
            let mut own = projection(own);
            own["content"] = json!(content);
            files.push(own);
        }
        None => {
            let folded: String = FILE_NAME.case_fold().collect();
            if library["folders"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|folder| {
                    folder["parent_id"] == 1
                        && folder["name"]
                            .as_str()
                            .is_some_and(|n| n.case_fold().collect::<String>() == folded)
                })
            {
                return Err(Error::conflict(format!(
                    "An Analyst folder is named {FILE_NAME}. Rename it before saving names"
                )));
            }
            let id = files
                .iter()
                .filter_map(|file| file["id"].as_u64())
                .max()
                .unwrap_or(0)
                + 1;
            files.push(
                json!({"id":id,"folder_id":1,"name":FILE_NAME,"kind":"scratchpad",
                "language":"json","content":content}),
            );
        }
    }
    between();
    let replacement = json!({"action":"replace_local_analyst_workspace",
        "expected_generation":generation,"folders":library["folders"],"files":files});
    let saved = store.replace(&replacement)?;
    Ok(result(
        &name,
        true,
        saved["generation"].as_u64().unwrap_or(generation + 1),
        &file_name,
    ))
}
