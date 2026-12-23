use crate::error::{Error, Reason, Result};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, LazyLock, Mutex},
};

pub const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
pub static SPEC: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../protocol/openapi.json"))
        .expect("versioned OpenAPI document")
});
static VALIDATORS: LazyLock<Mutex<BTreeMap<String, Arc<jsonschema::Validator>>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));
pub fn schema(name: &str, value: &Value, status: u16) -> Result<()> {
    let validator = {
        let mut validators = VALIDATORS
            .lock()
            .map_err(|_| Error::new(500, "Contract validator is unavailable"))?;
        if let Some(validator) = validators.get(name) {
            validator.clone()
        } else {
            if SPEC["components"]["schemas"].get(name).is_none() {
                return Err(Error::new(500, format!("Unknown contract: {name}")));
            }
            let document = json!({"$ref":format!("#/components/schemas/{name}"),"components":SPEC["components"]});
            let validator = Arc::new(
                jsonschema::validator_for(&document).map_err(|e| Error::new(500, e.to_string()))?,
            );
            validators.insert(name.into(), validator.clone());
            validator
        }
    };
    validator.validate(value).map_err(|e| {
        if status == 400
            && let Some(guidance) =
                crate::action_guidance::action_guidance(&SPEC["components"]["schemas"][name], value)
        {
            return Error::bad(format!(
                "{name} action body is invalid; see allowed_actions and missing_fields"
            ))
            .with_reason(Reason::action(guidance));
        }
        Error::new(status, format!("{name} contract is invalid: {e}"))
    })
}
pub fn fields(value: &Value, expected: &[&str], label: &str) -> Result<()> {
    let object = value
        .as_object()
        .ok_or_else(|| Error::bad(format!("{label} must be an object")))?;
    let keys: BTreeSet<_> = object.keys().map(String::as_str).collect();
    if keys != expected.iter().copied().collect() {
        return Err(Error::bad(format!("{label} shape is invalid")));
    }
    Ok(())
}
pub fn integer(value: &Value, label: &str, minimum: u64, maximum: u64) -> Result<u64> {
    value
        .as_u64()
        .filter(|n| *n >= minimum && *n <= maximum)
        .ok_or_else(|| Error::bad(format!("{label} is invalid")))
}
pub fn canonical(value: &Value, bits: u32, nonzero: bool, label: &str) -> Result<u64> {
    let text = value
        .as_str()
        .ok_or_else(|| Error::bad(format!("{label} must be a canonical unsigned integer")))?;
    if text.is_empty()
        || (text.len() > 1 && text.starts_with('0'))
        || !text.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(Error::bad(format!(
            "{label} must be a canonical unsigned integer"
        )));
    }
    let n = text
        .parse::<u64>()
        .map_err(|_| Error::bad(format!("{label} exceeds its integer range")))?;
    if (bits == 32 && n > u64::from(u32::MAX)) || (nonzero && n == 0) {
        return Err(Error::bad(format!("{label} is outside its range")));
    }
    Ok(n)
}
pub fn text<'a>(
    value: &'a Value,
    label: &str,
    max: usize,
    empty: bool,
    controls: bool,
) -> Result<&'a str> {
    let text = value
        .as_str()
        .ok_or_else(|| Error::bad(format!("{label} must be text")))?;
    if (!empty && text.is_empty())
        || text.len() > max
        || (!controls && text.chars().any(char::is_control))
    {
        return Err(Error::bad(format!(
            "{label} is empty, oversized, or contains controls"
        )));
    }
    Ok(text)
}
pub fn truncate(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].into()
}
pub fn variable_name(name: &str) -> bool {
    let mut chars = name.bytes();
    chars
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && chars.all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(MAX_SAFE_INTEGER)) as u64
}

/// `schema` without `x-reb-content`. The mark says what `reb-api mcp` may
/// show, so only the OpenAPI copy of a protocol schema carries it: the file
/// under `protocol/` describes the data alone, and a comparison of the two
/// leaves the mark out of the copy.
#[cfg(test)]
pub(crate) fn without_content_marks(schema: &Value) -> Value {
    match schema {
        Value::Object(members) => members
            .iter()
            .filter(|(key, _)| *key != "x-reb-content")
            .map(|(key, item)| (key.clone(), without_content_marks(item)))
            .collect(),
        Value::Array(items) => items.iter().map(without_content_marks).collect(),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::{SPEC, without_content_marks};
    use serde_json::{Value, json};
    use std::{
        collections::{BTreeMap, BTreeSet},
        path::Path,
    };

    fn walk<'a>(value: &'a Value, visit: &mut impl FnMut(&str, &'a Value)) {
        match value {
            Value::Object(map) => {
                for (key, item) in map {
                    visit(key, item);
                    walk(item, visit);
                }
            }
            Value::Array(items) => items.iter().for_each(|item| walk(item, visit)),
            _ => {}
        }
    }
    fn schema_refs(value: &Value) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        walk(value, &mut |key, item| {
            if let (Some(name), "$ref") = (
                item.as_str()
                    .and_then(|r| r.strip_prefix("#/components/schemas/")),
                key,
            ) {
                let name = name.split('/').next().unwrap_or(name);
                names.insert(name.replace("~1", "/").replace("~0", "~"));
            }
        });
        names
    }
    fn rust_sources(dir: &Path, out: &mut String) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rust_sources(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push_str(&std::fs::read_to_string(path).unwrap());
            }
        }
    }

    // A deleted implementation must take its contract with it. Every source
    // citation resolves, and every component schema is reachable from a
    // route or from a `validation::schema("Name", ...)` call in the backend.
    #[test]
    fn contract_sources_exist_and_every_schema_is_reachable() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut missing = Vec::new();
        walk(&SPEC, &mut |key, item| {
            let paths: Vec<&str> = match key {
                "x-source" => match item {
                    Value::String(path) => vec![path],
                    Value::Array(items) => items.iter().filter_map(Value::as_str).collect(),
                    _ => vec![],
                },
                "sources" => item
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|source| source["path"].as_str())
                    .collect(),
                _ => vec![],
            };
            for path in paths {
                let file = path.split('#').next().unwrap_or(path);
                if !root.join(file).exists() {
                    missing.push(path.to_owned());
                }
            }
        });
        assert!(missing.is_empty(), "missing contract sources: {missing:?}");

        let schemas = SPEC["components"]["schemas"].as_object().unwrap();
        let mut code = String::new();
        rust_sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut code,
        );
        let mut reachable: BTreeSet<String> = schemas
            .keys()
            .filter(|name| code.contains(&format!("schema(\"{name}\"")))
            .cloned()
            .collect();
        let mut roots = SPEC.clone();
        roots["components"]
            .as_object_mut()
            .unwrap()
            .remove("schemas");
        reachable.extend(schema_refs(&roots));
        let mut frontier: Vec<String> = reachable.iter().cloned().collect();
        while let Some(name) = frontier.pop() {
            for next in schema_refs(&schemas[&name]) {
                if reachable.insert(next.clone()) {
                    frontier.push(next);
                }
            }
        }
        let unknown: Vec<_> = reachable
            .iter()
            .filter(|n| !schemas.contains_key(*n))
            .collect();
        assert!(
            unknown.is_empty(),
            "unresolved schema references: {unknown:?}"
        );
        let unreachable: Vec<_> = schemas.keys().filter(|n| !reachable.contains(*n)).collect();
        assert!(
            unreachable.is_empty(),
            "unreferenced schemas: {unreachable:?}"
        );
    }

    /// How a protocol schema file sits in the OpenAPI document. `Nested`:
    /// one component keeps the file's `$defs`, and each `$ref` points into
    /// them. `Spread`: the root is one component and every `$defs` entry is a
    /// component of the same name.
    #[derive(Clone, Copy)]
    enum Embedding {
        Nested,
        Spread,
    }

    /// Every protocol schema file the OpenAPI document embeds. A new copy
    /// without a pair here fails below, found by its `x-source`, by its
    /// file's `title`, or by its root's property names and required list.
    const COPIES: &[(&str, &str, Embedding)] = &[
        (
            "EvidencePackage",
            "protocol/evidence-package-v1.schema.json",
            Embedding::Spread,
        ),
        (
            "OriginTrace",
            "protocol/origin-trace-document-v1.schema.json",
            Embedding::Nested,
        ),
        (
            "OwnedOpcodeExperiments",
            "protocol/owned-opcode-experiments-v1.schema.json",
            Embedding::Nested,
        ),
        (
            "SignalProfile",
            "protocol/request-signal-profile-v1.schema.json",
            Embedding::Nested,
        ),
        (
            "VmAnalysis",
            "protocol/vm-analysis-v1.schema.json",
            Embedding::Nested,
        ),
        (
            "VmHostLinks",
            "protocol/vm-host-links-v1.schema.json",
            Embedding::Nested,
        ),
        (
            "VmOpcodeWorkspace",
            "protocol/vm-opcode-workspace-v2.schema.json",
            Embedding::Nested,
        ),
    ];

    /// OpenAPI clients and MCP read a component; producers, packs and
    /// fixtures read its protocol file. A copy that drifts describes one
    /// document two ways (#593), so each copy must be its file: every
    /// keyword, bound, required list and description. Only `$schema` and
    /// `$id`, which name the standalone document, `x-source`, which must
    /// name the file when present, and the copy's content marks
    /// (`without_content_marks`) may differ. Every other difference is
    /// reported by component and JSON pointer.
    #[test]
    fn every_openapi_schema_copy_is_its_standalone_schema() {
        fn point_refs(value: &mut Value, prefix: &str) {
            match value {
                Value::Object(map) => {
                    for (key, item) in map.iter_mut() {
                        if key == "$ref" {
                            let target = item.as_str().unwrap();
                            let name = target.strip_prefix("#/$defs/").unwrap_or_else(|| {
                                panic!("standalone $ref outside its own $defs: {target}")
                            });
                            *item = json!(format!("{prefix}{name}"));
                        } else {
                            point_refs(item, prefix);
                        }
                    }
                }
                Value::Array(items) => items.iter_mut().for_each(|item| point_refs(item, prefix)),
                _ => {}
            }
        }
        fn differences(
            file: &str,
            expected: &Value,
            copy: &Value,
            at: String,
            found: &mut Vec<String>,
        ) {
            match (expected, copy) {
                (Value::Object(left), Value::Object(right)) => {
                    for key in left
                        .keys()
                        .chain(right.keys().filter(|k| !left.contains_key(*k)))
                    {
                        let here = format!("{at}/{}", key.replace('~', "~0").replace('/', "~1"));
                        match (left.get(key), right.get(key)) {
                            (Some(l), Some(r)) => differences(file, l, r, here, found),
                            (Some(_), None) => found.push(format!("{here}: only in {file}")),
                            _ => found.push(format!("{here}: only in the OpenAPI copy")),
                        }
                    }
                }
                (Value::Array(left), Value::Array(right)) if left.len() == right.len() => {
                    for (index, (l, r)) in left.iter().zip(right).enumerate() {
                        differences(file, l, r, format!("{at}/{index}"), found);
                    }
                }
                _ if expected != copy => {
                    found.push(format!("{at}: {file} {expected}, OpenAPI {copy}"))
                }
                _ => {}
            }
        }
        fn shape(schema: &Value) -> Option<(BTreeSet<&str>, BTreeSet<&str>)> {
            let properties = schema.get("properties")?.as_object()?;
            let required = schema.get("required").and_then(Value::as_array);
            (properties.len() > 1).then(|| {
                (
                    properties.keys().map(String::as_str).collect(),
                    required
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect(),
                )
            })
        }

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = BTreeMap::new();
        for entry in std::fs::read_dir(root.join("protocol")).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            if name.ends_with(".schema.json") {
                let text = std::fs::read_to_string(&path).unwrap();
                let file: Value = serde_json::from_str(&text).unwrap();
                files.insert(format!("protocol/{name}"), file);
            }
        }
        let components = without_content_marks(&SPEC["components"]["schemas"]);
        let components = components.as_object().unwrap();
        let mut copies = BTreeSet::new();
        for (name, component) in components {
            for (path, file) in &files {
                let sourced = component["x-source"].as_str() == Some(path.as_str());
                let titled = file["title"].is_string() && component["title"] == file["title"];
                let shaped = shape(file).is_some() && shape(file) == shape(component);
                if sourced || titled || shaped {
                    copies.insert((name.as_str(), path.as_str()));
                }
            }
        }
        let listed: BTreeSet<_> = COPIES
            .iter()
            .map(|(name, path, _)| (*name, *path))
            .collect();
        // A listed pair that discovery no longer finds is reported by the
        // comparison below, with the pointer that drifted.
        let unlisted: Vec<_> = copies.difference(&listed).collect();
        assert!(
            unlisted.is_empty(),
            "embedded protocol schemas with no pair in COPIES: {unlisted:?}"
        );

        let mut found = Vec::new();
        for (name, path, embedding) in COPIES {
            let mut expected = files[*path].clone();
            let object = expected.as_object_mut().unwrap();
            object.remove("$schema");
            object.remove("$id");
            let Some(component) = components.get(*name) else {
                found.push(format!("{name}: no component for {path}"));
                continue;
            };
            let mut copy = component.clone();
            if let Some(source) = copy.as_object_mut().unwrap().remove("x-source")
                && source != json!(path)
            {
                found.push(format!("{name}/x-source: {source}, not {path}"));
            }
            match embedding {
                Embedding::Nested => {
                    point_refs(
                        &mut expected,
                        &format!("#/components/schemas/{name}/$defs/"),
                    );
                }
                Embedding::Spread => {
                    point_refs(&mut expected, "#/components/schemas/");
                    let defs = expected.as_object_mut().unwrap().remove("$defs").unwrap();
                    for (def, schema) in defs.as_object().unwrap() {
                        match components.get(def) {
                            Some(component) => {
                                differences(path, schema, component, def.clone(), &mut found)
                            }
                            None => found.push(format!("{def}: no component for {path}")),
                        }
                    }
                }
            }
            differences(path, &expected, &copy, (*name).to_owned(), &mut found);
        }
        assert!(
            found.is_empty(),
            "OpenAPI schema copies differ from their protocol files:\n{}",
            found.join("\n")
        );
    }
}
