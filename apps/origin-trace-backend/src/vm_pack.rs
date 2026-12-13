//! Declarative ranking overlays and conservative, offline workspace comparison.
//! Packs never change generic evidence, capture policy, or execution behavior.
use crate::{
    durable,
    error::{Error, Result},
    vm,
};
use serde::{
    Deserialize,
    de::{self, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::Path,
    sync::LazyLock,
};

struct StrictJson(Value);
impl<'de> Deserialize<'de> for StrictJson {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct JsonVisitor;
        impl<'de> Visitor<'de> for JsonVisitor {
            type Value = Value;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("inert integer JSON")
            }
            fn visit_unit<E: de::Error>(self) -> std::result::Result<Value, E> {
                Ok(Value::Null)
            }
            fn visit_bool<E: de::Error>(self, value: bool) -> std::result::Result<Value, E> {
                Ok(json!(value))
            }
            fn visit_u64<E: de::Error>(self, value: u64) -> std::result::Result<Value, E> {
                Ok(json!(value))
            }
            fn visit_i64<E: de::Error>(self, value: i64) -> std::result::Result<Value, E> {
                Ok(json!(value))
            }
            fn visit_str<E: de::Error>(self, value: &str) -> std::result::Result<Value, E> {
                Ok(json!(value))
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> std::result::Result<Value, A::Error> {
                let mut values = Vec::new();
                while let Some(StrictJson(value)) = sequence.next_element()? {
                    values.push(value);
                }
                Ok(Value::Array(values))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Value, A::Error> {
                let mut values = Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    if values.contains_key(&key) {
                        return Err(de::Error::custom("Duplicate JSON key"));
                    }
                    let StrictJson(value) = map.next_value()?;
                    values.insert(key, value);
                }
                Ok(Value::Object(values))
            }
        }
        deserializer.deserialize_any(JsonVisitor).map(Self)
    }
}

/// Documents of any size and string length parse. serde_json's 128-level
/// recursion limit is the only structural bound: it keeps parsing, schema
/// validation, canonical encoding and drop off the end of the stack, and no
/// versioned VM document nests anywhere near it.
pub fn parse(bytes: &[u8]) -> Result<Value> {
    object(serde_json::from_slice(bytes))
}

/// [`parse`] of a document read as it arrives, so its text is never held
/// whole beside the parsed value.
pub fn parse_reader(reader: impl std::io::Read) -> Result<Value> {
    object(serde_json::from_reader(reader))
}

fn object(parsed: serde_json::Result<StrictJson>) -> Result<Value> {
    let StrictJson(value) = parsed.map_err(|_| {
        Error::bad(
            "Invalid VM JSON: duplicate keys, noninteger numbers, nesting past 128 levels and malformed text are refused",
        )
    })?;
    if !value.is_object() {
        return Err(Error::bad("VM document must be an object"));
    }
    Ok(value)
}

/// HTTP adapter for the exact offline library operations. No files or code run.
pub fn request(request: Value, comparison: bool) -> Result<Value> {
    let expected: &[&str] = if comparison {
        &["pack", "left", "left_artifact", "right", "right_artifact"]
    } else {
        &["pack", "analysis"]
    };
    crate::validation::fields(&request, expected, "VM pack request")?;
    if comparison {
        let left =
            crate::validation::text(&request["left_artifact"], "left artifact", 20, false, false)?;
        let right = crate::validation::text(
            &request["right_artifact"],
            "right artifact",
            20,
            false,
            false,
        )?;
        crate::validation::canonical(&request["left_artifact"], 64, true, "left artifact")?;
        crate::validation::canonical(&request["right_artifact"], 64, true, "right artifact")?;
        compare(
            &request["pack"],
            &request["left"],
            left,
            &request["right"],
            right,
        )
    } else {
        apply(&request["pack"], &request["analysis"])
    }
}

pub fn read(path: &Path) -> Result<Value> {
    let bytes = durable::read_private(path, usize::MAX)?
        .ok_or_else(|| Error::bad("VM document does not exist"))?;
    parse(&bytes)
}

static PACK_SCHEMA: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
    jsonschema::validator_for(
        &serde_json::from_str(include_str!(
            "../../../protocol/vm-analysis-pack-v1.schema.json"
        ))
        .expect("pack schema"),
    )
    .expect("pack validator")
});
static WORKSPACE_SCHEMA: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
    jsonschema::validator_for(
        &serde_json::from_str(include_str!(
            "../../../protocol/vm-opcode-workspace-v2.schema.json"
        ))
        .expect("workspace schema"),
    )
    .expect("workspace validator")
});
static ANALYSIS_SCHEMA: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
    jsonschema::validator_for(
        &serde_json::from_str(include_str!("../../../protocol/vm-analysis-v1.schema.json"))
            .expect("analysis schema"),
    )
    .expect("analysis validator")
});

fn validate_pack(pack: &Value) -> Result<()> {
    // Public Rust callers receive the same integer, duplicate-key and nesting
    // rules as CLI readers. The schema bounds a pack's shape.
    parse(&serde_json::to_vec(pack)?)?;
    if !PACK_SCHEMA.is_valid(pack) {
        return Err(Error::bad("Invalid declarative VM analysis pack"));
    }
    let known = vm::current_rule_definitions()
        .into_iter()
        .filter_map(|rule| {
            rule["rule_id"]
                .as_str()
                .filter(|id| id.starts_with("antibot."))
                .map(str::to_owned)
        })
        .collect::<BTreeSet<_>>();
    let mut seen = BTreeSet::new();
    for rule in pack["rules"].as_array().expect("validated rules") {
        let id = rule["rule_id"].as_str().expect("rule id");
        let label = rule["label"].as_str().expect("label");
        if !known.contains(id)
            || !seen.insert(id)
            || !label
                .chars()
                .all(|c| c.is_alphanumeric() || " ._:/-".contains(c))
        {
            return Err(Error::bad(
                "Pack rules must uniquely name existing relevance evidence with inert labels",
            ));
        }
    }
    let mut sources = BTreeSet::new();
    for binding in pack["families"].as_array().expect("validated families") {
        if !sources.insert(binding["source_artifact_sha256"].as_str().unwrap()) {
            return Err(Error::bad("Pack source family bindings must be unique"));
        }
    }
    Ok(())
}

fn verify_document(document: &Value, schema: &jsonschema::Validator) -> Result<()> {
    parse(&serde_json::to_vec(document)?)?;
    if !schema.is_valid(document) {
        return Err(Error::bad(
            "VM document does not satisfy its versioned contract",
        ));
    }
    let mut unsigned = document.clone();
    unsigned
        .as_object_mut()
        .expect("validated document")
        .remove("document_digest");
    if document["document_digest"] != vm::digest(&unsigned)? {
        return Err(Error::bad("VM document digest mismatch"));
    }
    Ok(())
}

fn finish(mut report: Value) -> Result<Value> {
    report["document_digest"] = json!(vm::digest(&report)?);
    Ok(report)
}

pub fn apply(pack: &Value, analysis: &Value) -> Result<Value> {
    validate_pack(pack)?;
    verify_document(analysis, &ANALYSIS_SCHEMA)?;
    let rules = pack["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|rule| (rule["rule_id"].as_str().unwrap(), rule))
        .collect::<BTreeMap<_, _>>();
    let mut rankings = Vec::new();
    for result in analysis["results"].as_array().expect("analysis results") {
        if result["status"] == "failed" {
            continue;
        }
        let mut score = 0u64;
        let mut labels = Vec::new();
        let mut fallback = BTreeSet::new();
        for observation in result["anti_bot_observations"]
            .as_array()
            .expect("relevance observations")
        {
            let id = observation["rule_id"].as_str().unwrap();
            let weight = if let Some(rule) = rules.get(id) {
                labels.push(json!({"rule_id":id,"label":rule["label"]}));
                rule["weight"].as_u64().unwrap()
            } else {
                fallback.insert(id);
                observation["weight"].as_u64().unwrap()
            };
            score = score.saturating_add(weight);
        }
        rankings.push(json!({"artifact_id":result["artifact_id"],"anti_bot_score":score.min(100),"generic_anti_bot_score":result["anti_bot_score"],"labels":labels,"generic_weight_fallbacks":fallback}));
    }
    finish(
        json!({"contract_version":1,"document_kind":"vm-pack-application","pack_digest":vm::digest(pack)?,"analysis_digest":analysis["document_digest"],"generic_analysis":analysis,"rankings":rankings,"omissions":[],"limitations":["Pack rankings do not change generic VM scores, tiers, unknowns, or capture authorization."]}),
    )
}

fn workspace<'a>(document: &'a Value, artifact: &str) -> Result<&'a Value> {
    verify_document(document, &WORKSPACE_SCHEMA)?;
    validate_workspace_counts(document)?;
    let selected = document["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|workspace| workspace["interpreter_artifact_id"] == artifact)
        .collect::<Vec<_>>();
    if selected.len() != 1 {
        return Err(Error::bad(
            "Select one exact interpreter artifact in each workspace document",
        ));
    }
    let mut opcodes = BTreeSet::new();
    let wasm = selected[0]["runtime"] == "webassembly";
    for handler in selected[0]["handlers"].as_array().unwrap() {
        let site = wasm.then(|| {
            (
                handler["source"]["byte_offset"].as_u64().unwrap(),
                handler["source"]["byte_size"].as_u64().unwrap(),
            )
        });
        if let Some(opcode) = handler["opcode"].as_u64()
            && !opcodes.insert((opcode, site))
        {
            return Err(Error::bad("Duplicate opcode rows cannot be compared"));
        }
    }
    Ok(selected[0])
}

fn family<'a>(pack: &'a Value, source: &Value) -> Result<&'a str> {
    pack["families"]
        .as_array()
        .unwrap()
        .iter()
        .find(|binding| &binding["source_artifact_sha256"] == source)
        .and_then(|binding| binding["program_family"].as_str())
        .ok_or_else(|| Error::bad("Selected source digest has no declared program-family binding"))
}

fn identity(document: &Value, workspace: &Value) -> Value {
    json!({"workspace_digest":document["document_digest"],"source_artifact_sha256":workspace["source_artifact_sha256"],"interpreter_artifact_id":workspace["interpreter_artifact_id"]})
}

fn validate_workspace_counts(document: &Value) -> Result<()> {
    let workspaces = document["workspaces"].as_array().unwrap();
    let mut totals = [workspaces.len() as u64, 0u64, 0, 0, 0];
    for workspace in workspaces {
        let handlers = workspace["handlers"].as_array().unwrap().len() as u64;
        let samples = workspace["sample_count"].as_u64().unwrap();
        let coverage = &workspace["coverage"];
        if coverage["handler_count"] != handlers
            || samples < workspace["samples"].as_array().unwrap().len() as u64
            || coverage["retained_snapshot_bytes"].as_u64().unwrap()
                != coverage["characterized_bytes"].as_u64().unwrap()
                    + coverage["uncharacterized_bytes"].as_u64().unwrap()
        {
            return Err(Error::bad("Inconsistent VM workspace counts"));
        }
        for (total, count) in totals[1..].iter_mut().zip([
            handlers,
            workspace["snapshots"].as_array().unwrap().len() as u64,
            samples,
            workspace["unknowns"].as_array().unwrap().len() as u64,
        ]) {
            *total = total
                .checked_add(count)
                .ok_or_else(|| Error::bad("VM summary count overflow"))?;
        }
    }
    for (key, total) in [
        "workspace_count",
        "handler_count",
        "snapshot_count",
        "sample_count",
        "unknown_count",
    ]
    .iter()
    .zip(totals)
    {
        if document["summary"][key] != total {
            return Err(Error::bad("Inconsistent VM document summary"));
        }
    }
    Ok(())
}

// Schema-valid rows can still contain incompatible coordinate/flow claims.
// Preserve them as unknown rather than letting malformed declarations match.
fn consistent_effect(effect: &Value) -> bool {
    let Some(size) = effect["instruction_size"].as_u64() else {
        return false;
    };
    let mut names = BTreeMap::new();
    let mut occupied = BTreeSet::new();
    for operand in effect["operand_layout"].as_array().unwrap() {
        let Some((start, width)) = operand["byte_offset"]
            .as_u64()
            .zip(operand["byte_size"].as_u64())
        else {
            return false;
        };
        if start + width > size
            || names
                .insert(
                    operand["name"].as_str().unwrap(),
                    operand["kind"].as_str().unwrap(),
                )
                .is_some()
            || (start..start + width).any(|byte| !occupied.insert(byte))
        {
            return false;
        }
    }
    let expected = match effect["operation"].as_str().unwrap() {
        "constant" | "add" | "add_modulo_2_64" | "load" | "store" => "next",
        "branch_zero" | "branch_nonzero" => "branch",
        "jump" => "jump",
        "call" => "call",
        "return" => "return",
        "halt" => "halt",
        _ => return false,
    };
    let flow = &effect["flow"];
    if flow["kind"] != expected {
        return false;
    }
    let target = flow["target_operand"].as_str();
    let offset = flow["target_offset"].as_u64();
    if matches!(expected, "branch" | "jump" | "call") {
        if target.is_some() == offset.is_some()
            || target.is_some_and(|name| names.get(name) != Some(&"target"))
        {
            return false;
        }
    } else if target.is_some() || offset.is_some() {
        return false;
    }
    for cell in effect["reads"]
        .as_array()
        .unwrap()
        .iter()
        .chain(effect["writes"].as_array().unwrap())
    {
        if ["index", "value"].iter().any(|field| {
            cell[field]
                .as_str()
                .is_some_and(|value| value.parse::<u64>().is_err())
        }) {
            return false;
        }
        if let Some(operand) = cell["operand"].as_str()
            && (!cell["index"].is_null() || !names.contains_key(operand))
        {
            return false;
        }
    }
    for field in ["atomic_group", "superoperator"] {
        let span = &effect[field];
        if !span.is_null()
            && span["byte_offset"].as_u64().unwrap() + span["byte_size"].as_u64().unwrap() > 65536
        {
            return false;
        }
    }
    true
}

fn meaning(effect: &Value) -> Value {
    let mut value = effect.clone();
    let fields = value.as_object_mut().unwrap();
    fields.remove("effect_id");
    fields.remove("evidence_class");
    value
}

fn uncertainty(handler: &Value) -> Option<&'static str> {
    let effects = handler["effects"].as_array().expect("handler effects");
    if effects
        .iter()
        .any(|effect| effect["evidence_class"] == "contradicted")
    {
        return Some("contradicted");
    }
    let mut ids = BTreeSet::new();
    if handler["opcode"].is_null()
        || handler["state"] == "unknown"
        || effects.is_empty()
        || effects.iter().any(|effect| {
            effect["evidence_class"] == "unknown"
                || !ids.insert(effect["effect_id"].as_str().unwrap())
                || !consistent_effect(effect)
        })
    {
        return Some("unknown");
    }
    let first = meaning(&effects[0]);
    effects
        .iter()
        .skip(1)
        .any(|effect| meaning(effect) != first)
        .then_some("ambiguous")
}

fn effect_shape(handler: &Value) -> Result<Option<String>> {
    if uncertainty(handler).is_some() {
        return Ok(None);
    }
    // Equivalent declarations with different evidence IDs share one meaning.
    Ok(Some(vm::digest(&meaning(&handler["effects"][0]))?))
}

pub fn compare(
    pack: &Value,
    left: &Value,
    left_artifact: &str,
    right: &Value,
    right_artifact: &str,
) -> Result<Value> {
    validate_pack(pack)?;
    let left_workspace = workspace(left, left_artifact)?;
    let right_workspace = workspace(right, right_artifact)?;
    let family = family(pack, &left_workspace["source_artifact_sha256"])?;
    if family != self::family(pack, &right_workspace["source_artifact_sha256"])? {
        return Err(Error::bad(
            "Selected workspaces have different declared program families",
        ));
    }
    let left_rows = left_workspace["handlers"].as_array().unwrap();
    let right_rows = right_workspace["handlers"].as_array().unwrap();
    // A WASM br_table selector is local to its dispatch site, not a proven
    // guest opcode. The current contract has no guest-binding proof to align it.
    let left_comparable = left_workspace["runtime"] != "webassembly";
    let right_comparable = right_workspace["runtime"] != "webassembly";
    let mut shapes = BTreeMap::<String, (Vec<usize>, Vec<usize>)>::new();
    for (side, (rows, comparable)) in [(left_rows, left_comparable), (right_rows, right_comparable)]
        .iter()
        .enumerate()
    {
        if !comparable {
            continue;
        }
        for (index, handler) in rows.iter().enumerate() {
            if let Some(shape) = effect_shape(handler)? {
                let entry = shapes.entry(shape).or_default();
                if side == 0 {
                    entry.0.push(index);
                } else {
                    entry.1.push(index);
                }
            }
        }
    }
    let mut used_left = BTreeSet::new();
    let mut used_right = BTreeSet::new();
    let mut rows = Vec::new();
    for (shape, (left_indices, right_indices)) in shapes {
        if left_indices.len() == 1 && right_indices.len() == 1 {
            let (a, b) = (left_indices[0], right_indices[0]);
            used_left.insert(a);
            used_right.insert(b);
            rows.push(json!({"status":if left_rows[a]["opcode"]==right_rows[b]["opcode"] {"unchanged"} else {"moved"},"match_basis":"unique-exact-effect-shape","effect_shape_digest":shape,"left":left_rows[a],"right":right_rows[b]}));
        } else if left_indices.len() > 1 || right_indices.len() > 1 {
            // Ambiguity is retained in full. Never choose a best-looking row.
            for (side, indices, source, used) in [
                ("left", left_indices, left_rows, &mut used_left),
                ("right", right_indices, right_rows, &mut used_right),
            ] {
                for index in indices {
                    used.insert(index);
                    let mut row = json!({"status":"ambiguous","match_basis":"non-unique-effect-shape","effect_shape_digest":shape,"left":null,"right":null});
                    row[side] = source[index].clone();
                    rows.push(row);
                }
            }
        }
    }
    for (a, handler) in left_rows.iter().enumerate() {
        if used_left.contains(&a) {
            continue;
        }
        let known = left_comparable && right_comparable && uncertainty(handler).is_none();
        let other = known
            .then(|| {
                right_rows.iter().enumerate().find(|(index, row)| {
                    !used_right.contains(index)
                        && uncertainty(row).is_none()
                        && row["opcode"] == handler["opcode"]
                })
            })
            .flatten();
        if let Some((b, other)) = other {
            used_left.insert(a);
            used_right.insert(b);
            rows.push(json!({"status":"changed","match_basis":"same-opcode-different-effects","effect_shape_digest":null,"left":handler,"right":other}));
        }
    }
    for (side, source, used, comparable) in [
        ("left", left_rows, &used_left, left_comparable),
        ("right", right_rows, &used_right, right_comparable),
    ] {
        for (_, handler) in source
            .iter()
            .enumerate()
            .filter(|(index, _)| !used.contains(index))
        {
            let uncertainty = uncertainty(handler);
            let status = if comparable {
                uncertainty.unwrap_or(if side == "left" {
                    "left-only"
                } else {
                    "right-only"
                })
            } else {
                uncertainty
                    .filter(|state| *state == "contradicted")
                    .unwrap_or("unknown")
            };
            let mut row = json!({"status":status,"match_basis":if comparable {"unmatched"} else {"wasm-guest-binding-unavailable"},"effect_shape_digest":null,"left":null,"right":null});
            row[side] = handler.clone();
            rows.push(row);
        }
    }
    rows.sort_by_key(|row| {
        (
            row["left"]["opcode"]
                .as_u64()
                .or_else(|| row["right"]["opcode"].as_u64()),
            row["status"].as_str().unwrap_or("").to_owned(),
        )
    });
    finish(
        json!({"contract_version":1,"document_kind":"vm-instruction-set-comparison","program_family":family,"pack_digest":vm::digest(pack)?,"family_binding":"pack-declaration-not-authentication","left":identity(left,left_workspace),"right":identity(right,right_workspace),"rows":rows,"residual_unknowns":{"left":left_workspace["unknowns"],"right":right_workspace["unknowns"]},"coverage":{"left":left_workspace["coverage"],"right":right_workspace["coverage"]},"omissions":[],"behavioral_equivalence_proven":false,"limitations":["Exact effect shape is a comparison hypothesis, not proven semantic equivalence.","Source digest and family bindings are declarations; absent original artifact bytes are not reverified."]}),
    )
}

pub fn write_report(path: &Path, report: &Value) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(report)?;
    durable::write_private_noclobber(path, &bytes)
}

#[cfg(test)]
mod tests;
