//! The closed names document, validated exactly as
//! `apps/research-ui/evidence_names.js` validates it, how one library
//! generation's document is found among its files, and the Wasm names versions
//! before the annotation store kept in it.
use super::{
    KIND, MAX_CHARACTERS, MAX_DOCUMENT_BYTES, MAX_GROUPS, MAX_NAMES, MAX_SAFE_INTEGER, SUFFIX,
    Status, key,
};
use crate::{
    error::{Error, Result},
    evidence_package,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Names by module SHA-256, then function index.
pub(crate) type Modules = HashMap<String, BTreeMap<u32, String>>;

fn exact<'a>(value: &'a Value, fields: &[&str]) -> Option<&'a Map<String, Value>> {
    let object = value.as_object()?;
    (object.len() == fields.len() && fields.iter().all(|field| object.contains_key(*field)))
        .then_some(object)
}
fn decimal(value: &Value, max: u64) -> bool {
    value.as_str().is_some_and(|text| {
        !text.is_empty()
            && text.len() <= 20
            && text.bytes().all(|b| b.is_ascii_digit())
            && !text.starts_with('0')
            && text.parse::<u64>().is_ok_and(|n| n <= max)
    })
}
pub(crate) fn is_hash(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn hash(value: &Value) -> bool {
    value.as_str().is_some_and(is_hash)
}
fn offset(value: &Value) -> Option<u64> {
    value.as_u64().filter(|n| *n <= MAX_SAFE_INTEGER)
}
pub(crate) fn forbidden(c: char) -> bool {
    matches!(c as u32,
        0x0000..=0x001f | 0x007f..=0x009f | 0x061c | 0x200b..=0x200f | 0x2028..=0x202e
        | 0x2060..=0x2069 | 0xfeff)
}
/// Plain single-line text of 1 to 80 code points without surrounding
/// whitespace, control, invisible or direction-override characters.
pub fn valid_name(text: &str) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text.chars().count() <= MAX_CHARACTERS
        && !text.chars().any(forbidden)
}
/// Trims, and refuses what `valid_name` refuses. An empty result clears.
pub fn normalize_name(input: &str) -> Result<String> {
    let text = input.trim();
    if text.chars().count() > MAX_CHARACTERS {
        return Err(Error::bad(format!(
            "Names allow at most {MAX_CHARACTERS} characters"
        )));
    }
    if text.chars().any(forbidden) {
        return Err(Error::bad(
            "Names are plain single-line text without control, invisible or direction-override characters",
        ));
    }
    Ok(text.to_owned())
}

const REQUEST: [&str; 5] = ["origin", "session", "process", "sequence", "request"];
const ARTIFACT: [&str; 4] = ["session", "artifact", "sha256", "bytes"];
const PROGRAM: [&str; 5] = ["finding", "session", "artifact", "sha256", "bytes"];
const HANDLER: [&str; 3] = ["handler", "start", "end"];
const FIELDS_V1: [&str; 6] = [
    "document_kind",
    "contract_version",
    "scope",
    "requests",
    "artifacts",
    "vm_programs",
];
const FIELDS_V2: [&str; 7] = [
    "document_kind",
    "contract_version",
    "scope",
    "requests",
    "artifacts",
    "vm_programs",
    "wasm_modules",
];

const REQUEST_ENTRY: [&str; 6] = [
    "origin", "session", "process", "sequence", "request", "name",
];
const ARTIFACT_ENTRY: [&str; 5] = ["session", "artifact", "sha256", "bytes", "name"];
const PROGRAM_ENTRY: [&str; 6] = [
    "finding", "session", "artifact", "sha256", "bytes", "handlers",
];
const HANDLER_ENTRY: [&str; 4] = ["handler", "start", "end", "name"];
const FUNCTION_ENTRY: [&str; 2] = ["function", "name"];

/// The Wasm names of a valid document, or None when the document is refused.
pub(super) fn validate(doc: &Value) -> Option<Modules> {
    let version = doc.get("contract_version").and_then(Value::as_u64)?;
    let fields: &[&str] = match version {
        1 => &FIELDS_V1,
        2 => &FIELDS_V2,
        _ => return None,
    };
    let object = exact(doc, fields)?;
    if object["document_kind"] != KIND || object["scope"] != "local-analyst-library" {
        return None;
    }
    let requests = object["requests"].as_array()?;
    let artifacts = object["artifacts"].as_array()?;
    let programs = object["vm_programs"].as_array()?;
    let empty = Vec::new();
    let modules = match object.get("wasm_modules") {
        Some(value) => value.as_array()?,
        None => &empty,
    };
    if programs.len() > MAX_GROUPS || modules.len() > MAX_GROUPS {
        return None;
    }
    let mut keys: HashSet<String> = HashSet::new();
    let mut admit = |key: String, name: &Value| -> bool {
        name.as_str().is_some_and(valid_name) && keys.insert(key) && keys.len() <= MAX_NAMES
    };
    for entry in requests {
        let entry = exact(entry, &REQUEST_ENTRY)?;
        let valid = (entry["origin"] == "live" || entry["origin"] == "demo")
            && decimal(&entry["session"], u64::MAX)
            && decimal(&entry["process"], u64::from(u32::MAX))
            && decimal(&entry["sequence"], u64::MAX)
            && decimal(&entry["request"], u64::MAX);
        let key = format!(
            "request:{}",
            serde_json::to_string(&REQUEST.map(|f| &entry[f])).ok()?
        );
        if !valid || !admit(key, &entry["name"]) {
            return None;
        }
    }
    let artifact_valid = |entry: &Map<String, Value>| {
        decimal(&entry["session"], u64::MAX)
            && decimal(&entry["artifact"], u64::MAX)
            && hash(&entry["sha256"])
            && offset(&entry["bytes"]).is_some()
    };
    for entry in artifacts {
        let entry = exact(entry, &ARTIFACT_ENTRY)?;
        let key = format!(
            "artifact:{}",
            serde_json::to_string(&ARTIFACT.map(|f| &entry[f])).ok()?
        );
        if !artifact_valid(entry) || !admit(key, &entry["name"]) {
            return None;
        }
    }
    let mut groups = HashSet::new();
    for program in programs {
        let program = exact(program, &PROGRAM_ENTRY)?;
        let finding = program["finding"].as_str()?;
        if finding.len() != 24
            || !finding
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || !artifact_valid(program)
        {
            return None;
        }
        let handlers = program["handlers"].as_array()?;
        let group = serde_json::to_string(&PROGRAM.map(|f| &program[f])).ok()?;
        if handlers.is_empty() || !groups.insert(group.clone()) {
            return None;
        }
        for entry in handlers {
            let entry = exact(entry, &HANDLER_ENTRY)?;
            let handler = entry["handler"].as_str()?;
            let (start, end) = (offset(&entry["start"])?, offset(&entry["end"])?);
            if handler.is_empty()
                || handler.len() > 96
                || !handler
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b':')
                || end <= start
            {
                return None;
            }
            let key = format!(
                "handler:{group}:{}",
                serde_json::to_string(&HANDLER.map(|f| &entry[f])).ok()?
            );
            if !admit(key, &entry["name"]) {
                return None;
            }
        }
    }
    let mut out: Modules = HashMap::new();
    for module in modules {
        let module = exact(module, &["sha256", "functions"])?;
        if !hash(&module["sha256"]) {
            return None;
        }
        let sha = module["sha256"].as_str()?.to_owned();
        let functions = module["functions"].as_array()?;
        if functions.is_empty() || out.contains_key(&sha) {
            return None;
        }
        let mut named = BTreeMap::new();
        for entry in functions {
            let entry = exact(entry, &FUNCTION_ENTRY)?;
            let function = u32::try_from(entry["function"].as_u64()?).ok()?;
            if !admit(key(&sha, function), &entry["name"]) {
                return None;
            }
            named.insert(function, entry["name"].as_str()?.to_owned());
        }
        out.insert(sha, named);
    }
    // The compact serialization of the same members has the length the UI
    // measures: names hold no character either encoder escapes differently.
    (serde_json::to_vec(doc).ok()?.len() <= MAX_DOCUMENT_BYTES).then_some(out)
}

fn read_document(file: &Value) -> Option<(Value, Modules)> {
    if file["kind"] != "scratchpad" || file["language"] != "json" {
        return None;
    }
    let content = file["content"].as_str()?;
    // Duplicate members, escaped or not, are refused before a Value exists.
    let doc = evidence_package::parse_bytes(content.as_bytes()).ok()?;
    let names = validate(&doc)?;
    Some((doc, names))
}

/// What `locate` found in one library generation.
struct Located<'a> {
    status: Status,
    file: Option<&'a Value>,
    document: Option<Value>,
    names: Modules,
}

/// A suffix only makes a malformed document discoverable; ordinary JSON files
/// are never adopted by name alone. Several candidates are ambiguous.
fn locate(library: &Value) -> Located<'_> {
    let candidates: Vec<&Value> = library["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|file| {
            file["kind"] == "scratchpad"
                && file["language"] == "json"
                && (file["name"].as_str().is_some_and(|n| n.ends_with(SUFFIX))
                    || read_document(file).is_some())
        })
        .collect();
    match candidates.as_slice() {
        [] => Located {
            status: Status::None,
            file: None,
            document: None,
            names: HashMap::new(),
        },
        [file] => match read_document(file) {
            Some((document, names)) => Located {
                status: Status::Ready,
                file: Some(file),
                document: Some(document),
                names,
            },
            None => Located {
                status: Status::Malformed,
                file: Some(file),
                document: None,
                names: HashMap::new(),
            },
        },
        _ => Located {
            status: Status::Ambiguous,
            file: None,
            document: None,
            names: HashMap::new(),
        },
    }
}

/// The Wasm names one library generation still holds in its names document.
#[derive(Debug)]
pub(crate) struct Legacy {
    pub(super) status: Status,
    modules: Modules,
}
impl Legacy {
    pub(crate) fn unavailable() -> Self {
        Self {
            status: Status::Unavailable,
            modules: HashMap::new(),
        }
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.modules.is_empty()
    }
    pub(crate) fn modules(&self) -> &Modules {
        &self.modules
    }
    pub(crate) fn each(&self) -> impl Iterator<Item = (&str, u32, &str)> {
        self.modules.iter().flat_map(|(sha, functions)| {
            functions
                .iter()
                .map(move |(function, name)| (sha.as_str(), *function, name.as_str()))
        })
    }
    /// Why the document's names are missing, when they are.
    pub(crate) fn unusable(&self) -> Option<Status> {
        (!matches!(self.status, Status::None | Status::Ready)).then_some(self.status)
    }
}
pub(crate) fn legacy_of(library: &Value) -> Legacy {
    let located = locate(library);
    Legacy {
        status: located.status,
        modules: located.names,
    }
}

/// The library replacement that drops every Wasm name from the names document
/// except those `keep` admits, or None when there is nothing to drop. Every other name, file
/// and folder is resent as it is, and the generation it was read at refuses a
/// concurrent change.
pub(crate) fn without_wasm_names(
    library: &Value,
    keep: impl Fn(&str, u32) -> bool,
) -> Option<Value> {
    let located = locate(library);
    let (own, mut document) = (located.file?, located.document?);
    let object = document.as_object_mut()?;
    let mut modules = object.remove("wasm_modules")?.as_array()?.clone();
    let before: usize = located.names.values().map(BTreeMap::len).sum();
    for module in &mut modules {
        let sha = module["sha256"].as_str()?.to_owned();
        module["functions"].as_array_mut()?.retain(|entry| {
            entry["function"]
                .as_u64()
                .and_then(|function| u32::try_from(function).ok())
                .is_some_and(|function| keep(&sha, function))
        });
    }
    modules.retain(|module| {
        module["functions"]
            .as_array()
            .is_some_and(|functions| !functions.is_empty())
    });
    let after: usize = modules
        .iter()
        .filter_map(|module| Some(module["functions"].as_array()?.len()))
        .sum();
    if after == before && before > 0 {
        return None;
    }
    // Without Wasm names the document is version 1 again.
    let empty = modules.is_empty();
    object.insert("contract_version".into(), json!(if empty { 1 } else { 2 }));
    if !empty {
        object.insert("wasm_modules".into(), Value::Array(modules));
    }
    let content = document.to_string();
    let files: Vec<Value> = library["files"]
        .as_array()?
        .iter()
        .map(|file| {
            let content = if file["id"] == own["id"] {
                json!(content)
            } else {
                file["content"].clone()
            };
            json!({"id":file["id"],"folder_id":file["folder_id"],"name":file["name"],
                "kind":file["kind"],"language":file["language"],"content":content})
        })
        .collect();
    Some(json!({"action":"replace_local_analyst_workspace",
        "expected_generation":library["generation"],"folders":library["folders"],"files":files}))
}
