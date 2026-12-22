//! Inert validation of a supplied package: the schema, scoped identities,
//! references, gaps and coverage, and the semantic digest.
use super::{
    AUDIO_OPERATIONS, Budget, EXCLUDED_SECTIONS, Key, REDACTION_PROFILE, SEMANTICS_PROFILE,
    SERIALIZATION_PROFILE, array, canonical, coverage_observations, digest, key,
    parse::{ParseError, parse},
    records, signed, unsigned,
};
use crate::error::{Error, Result};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, LazyLock, atomic::AtomicBool},
};

static SCHEMA: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../protocol/evidence-package-v1.schema.json"
    ))
    .expect("package schema JSON");
    jsonschema::validator_for(&schema).expect("local package schema")
});
pub(super) fn initialized_validation_budget(cancelled: Arc<AtomicBool>) -> Budget {
    // Compile the fixed trusted schema before reading any supplied package.
    LazyLock::force(&SCHEMA);
    Budget::cancellable(cancelled)
}
struct Report {
    value: Value,
}
impl Report {
    fn new() -> Self {
        Self {
            value: json!({"protocol_version":1,"status":"invalid","package_id":null,
            "checks":{"structure":"not_run","semantic_digest":"not_run","references":"not_run","metadata_profile":"not_run"},
            "origin":"untrusted_input","authenticity":"not_established","artifact_bytes":"not_present_not_reverified",
            "issues":[],"issues_truncated":false}),
        }
    }
    fn issue(&mut self, code: &'static str, section: &'static str, index: Option<usize>) {
        let issues = self.value["issues"].as_array_mut().unwrap();
        if issues.len() < 64 {
            issues.push(json!({"code":code,"section":section,"index":index}));
        } else {
            self.value["issues_truncated"] = json!(true);
        }
    }
    fn check(&mut self, name: &str, passed: bool) {
        self.value["checks"][name] = json!(if passed { "passed" } else { "failed" });
    }
    fn count(&self) -> usize {
        self.value["issues"].as_array().unwrap().len()
    }
}
fn location(path: &str) -> (&'static str, Option<usize>) {
    let mut parts = path.split('/').skip(1);
    let first = parts.next().unwrap_or("");
    let section = match first {
        "selection" => "selection",
        "coverage" => "coverage",
        "relationships" => "relationships",
        "gaps" => "gaps",
        "records" => match parts.next() {
            Some("events") => "events",
            Some("artifacts") => "artifacts",
            _ => "package",
        },
        _ => "package",
    };
    (
        section,
        parts
            .next()
            .and_then(|p| p.parse::<usize>().ok())
            .filter(|i| *i < 4096),
    )
}
fn forbidden(error: &jsonschema::ValidationError<'_>) -> bool {
    use jsonschema::error::ValidationErrorKind as K;
    match &error.kind {
        K::AdditionalProperties { .. } | K::UnevaluatedProperties { .. } => true,
        K::AnyOf { context } | K::OneOfNotValid { context } | K::OneOfMultipleValid { context } => {
            context
                .iter()
                .filter(|errors| {
                    !errors.iter().any(|error| {
                        matches!(error.kind, K::Constant { .. })
                            && matches!(
                                error.instance_path.as_str().rsplit('/').next(),
                                Some("kind" | "relation" | "from_kind" | "to_kind")
                            )
                    })
                })
                .flatten()
                .any(forbidden)
        }
        _ => false,
    }
}

fn identities<'a>(
    package: &'a Value,
    report: &mut Report,
    budget: &Budget,
) -> std::result::Result<BTreeMap<Key, &'a Value>, ParseError> {
    let mut all = BTreeMap::new();
    for (section, kind) in [("events", "event"), ("artifacts", "artifact")] {
        let mut selected = BTreeSet::new();
        for (i, value) in array(&package["selection"], section).iter().enumerate() {
            budget.check()?;
            match key(kind, value) {
                None => report.issue("invalid_identifier", "selection", Some(i)),
                Some(k) if !selected.insert(k) => {
                    report.issue("duplicate_identity", "selection", Some(i))
                }
                _ => (),
            }
        }
        let mut present = BTreeSet::new();
        for (i, value) in records(package, section).iter().enumerate() {
            budget.check()?;
            let Some(k) = key(kind, &value["key"]) else {
                report.issue("invalid_identifier", section, Some(i));
                continue;
            };
            present.insert(k);
            if let Some(old) = all.insert(k, value) {
                report.issue(
                    if old == value {
                        "duplicate_identity"
                    } else {
                        "conflicting_identity"
                    },
                    section,
                    Some(i),
                );
            }
            let unsigned_fields: &[&str] = if kind == "event" {
                &[
                    "monotonic_time_ns",
                    "navigation_id",
                    "frame_id",
                    "artifact_id",
                    "parent_event_id",
                    "request_id",
                    "browser_context_id_high",
                    "browser_context_id_low",
                ]
            } else {
                &[
                    "navigation_id",
                    "frame_id",
                    "parent_artifact_id",
                    "creator_event_id",
                    "execution_context_id",
                    "byte_size",
                ]
            };
            for field in unsigned_fields {
                if !value[field].is_null() && unsigned(&value[field], false).is_none() {
                    report.issue("invalid_identifier", section, Some(i));
                }
            }
            for field in ["encoded_data_length", "decoded_body_length"] {
                if kind == "event" && !value[field].is_null() && signed(&value[field]).is_none() {
                    report.issue("invalid_identifier", section, Some(i));
                }
            }
            if kind == "event" {
                let operation = value["operation"].as_str();
                if operation.is_some_and(|op| !AUDIO_OPERATIONS.contains(&op))
                    || (operation.is_some()
                        && (value["category"] != "web_audio"
                            || value["type"] != "api_call"
                            || value["payload_truncated"] != false))
                    || (operation
                        .is_some_and(|op| value["payload_size"].as_u64() != Some(op.len() as u64)))
                    || (value["flags"].as_u64().is_some_and(|flags| {
                        value["payload_truncated"]
                            .as_bool()
                            .is_some_and(|truncated| truncated != (flags & 1 != 0))
                    }))
                {
                    report.issue("invalid_shape", section, Some(i));
                    report.check("metadata_profile", false);
                }
            } else {
                let kind = value["kind"].as_str().unwrap_or("");
                let origin = value["capture_origin"].as_str().unwrap_or("");
                let context = unsigned(&value["execution_context_id"], false);
                let network_request = matches!(
                    kind,
                    "request_body"
                        | "request_target"
                        | "request_headers"
                        | "response_headers"
                        | "cookie_list"
                );
                if value["sensitive"].as_bool()
                    != Some(network_request || matches!(kind, "response_body" | "canvas_data_url"))
                    || (network_request != (origin == "network_request"))
                    || (value["execution_context_id"].is_null() && origin != "unknown")
                    || (matches!(
                        origin,
                        "dynamic_javascript"
                            | "stack_script"
                            | "compiled_script"
                            | "shields_injected"
                    ) && (kind != "javascript" || context.is_none_or(|id| id == 0)))
                    || ((kind == "stack") != (origin == "request_stack"))
                    || (origin == "request_stack" && context.is_none_or(|id| id == 0))
                    || (origin.starts_with("webassembly_")
                        && (kind != "wasm" || context.is_none_or(|id| id == 0)))
                    || (origin == "canvas_to_data_url"
                        && (kind != "canvas_data_url" || context != Some(0)))
                {
                    report.issue("invalid_shape", section, Some(i));
                    report.check("metadata_profile", false);
                }
            }
        }
        if selected != present {
            report.issue("selection_mismatch", "selection", None);
        }
    }
    Ok(all)
}

fn references(
    package: &Value,
    all: &BTreeMap<Key, &Value>,
    report: &mut Report,
    budget: &Budget,
) -> std::result::Result<(), ParseError> {
    let mut expected = BTreeMap::new();
    for (k, value) in all {
        match *k {
            Key::Event(session, process, _) => {
                if let Some(id) = unsigned(&value["parent_event_id"], true) {
                    expected.insert((*k, "parent_event"), Some(Key::Event(session, process, id)));
                }
                if let Some(id) = unsigned(&value["artifact_id"], true) {
                    expected.insert((*k, "event_artifact"), Some(Key::Artifact(session, id)));
                }
            }
            Key::Artifact(session, _) => {
                if let Some(id) = unsigned(&value["parent_artifact_id"], true) {
                    expected.insert((*k, "parent_artifact"), Some(Key::Artifact(session, id)));
                }
                if unsigned(&value["creator_event_id"], true).is_some() {
                    expected.insert((*k, "artifact_creator"), None);
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut parents = BTreeMap::new();
    // Retained-source presence belongs to the scoped target, not to an edge.
    // Unknown/not-inspected references make no presence claim.
    let mut existence: BTreeMap<Key, bool> = all.keys().map(|k| (*k, true)).collect();
    let mut expected_gaps = BTreeSet::new();
    for (i, relation) in array(package, "relationships").iter().enumerate() {
        budget.check()?;
        let from_kind = relation["from_kind"].as_str().unwrap();
        let to_kind = relation["to_kind"].as_str().unwrap();
        let Some(from) = key(from_kind, &relation["from_key"]) else {
            report.issue("invalid_identifier", "relationships", Some(i));
            continue;
        };
        let to = if relation["to_key"].is_null() {
            None
        } else {
            key(to_kind, &relation["to_key"])
        };
        if !relation["to_key"].is_null() && to.is_none() {
            report.issue("invalid_identifier", "relationships", Some(i));
            continue;
        }
        let name = relation["relation"].as_str().unwrap();
        if !seen.insert((from, name)) {
            report.issue("duplicate_identity", "relationships", Some(i));
        }
        if expected.get(&(from, name)) != Some(&to) {
            report.issue("invalid_reference_state", "relationships", Some(i));
            continue;
        }
        let resolution = relation["resolution"].as_str().unwrap();
        let requested = !records(
            package,
            if to_kind == "event" {
                "events"
            } else {
                "artifacts"
            },
        )
        .is_empty();
        let included = to.is_some_and(|k| all.contains_key(&k));
        let valid = match resolution {
            "included" => included,
            "outside_selection" | "missing_in_retained_source" => {
                requested && !included && to.is_some()
            }
            "not_inspected" => !requested && to.is_some(),
            "insufficient_identity" => name == "artifact_creator" && to.is_none(),
            _ => false,
        };
        if !valid {
            report.issue(
                if resolution == "included" {
                    "missing_reference"
                } else {
                    "invalid_reference_state"
                },
                "relationships",
                Some(i),
            );
        }
        if valid
            && matches!(
                resolution,
                "included" | "outside_selection" | "missing_in_retained_source"
            )
            && let Some(to) = to
        {
            let present = resolution != "missing_in_retained_source";
            if existence
                .insert(to, present)
                .is_some_and(|old| old != present)
            {
                report.issue("invalid_reference_state", "relationships", Some(i));
            }
        }
        if name == "artifact_creator" && resolution != "insufficient_identity" {
            report.issue("invalid_reference_state", "relationships", Some(i));
        }
        if resolution == "included"
            && matches!(name, "parent_event" | "parent_artifact")
            && let Some(to) = to
        {
            parents.insert(from, to);
        }
        if resolution == "missing_in_retained_source" {
            let mut gap = relation.clone();
            gap.as_object_mut().unwrap().remove("resolution");
            gap["kind"] = json!("missing_reference");
            expected_gaps.insert(serde_json::to_vec(&gap).unwrap());
        }
        if resolution == "insufficient_identity"
            && let Some(artifact) = all.get(&from)
        {
            expected_gaps.insert(serde_json::to_vec(&json!({"kind":"creator_identity_incomplete","artifact_key":relation["from_key"],"creator_event_id":artifact["creator_event_id"]})).unwrap());
        }
    }
    for entry in expected.keys() {
        if !seen.contains(entry) {
            report.issue("missing_reference", "relationships", None);
        }
    }
    // Parent relations have at most one outgoing edge. Global completed nodes
    // prevent quadratic walks; the current path detects cycles iteratively.
    let mut completed = BTreeSet::new();
    for start in parents.keys() {
        budget.check()?;
        let mut current = *start;
        let mut path = BTreeSet::new();
        while !completed.contains(&current) {
            budget.check()?;
            if !path.insert(current) {
                report.issue("forbidden_cycle", "relationships", None);
                break;
            }
            let Some(next) = parents.get(&current) else {
                break;
            };
            current = *next;
        }
        completed.extend(path);
    }
    let mut actual_gaps = BTreeSet::new();
    let mut unique = BTreeSet::new();
    let mut windows = BTreeMap::<(u64, u32), (u64, u64)>::new();
    for k in all.keys() {
        if let Key::Event(session, process, sequence) = *k {
            let window = windows
                .entry((session, process))
                .or_insert((sequence, sequence));
            window.0 = window.0.min(sequence);
            window.1 = window.1.max(sequence);
        }
    }
    let mut holes = BTreeMap::<(u64, u32), Vec<(u64, u64)>>::new();
    for (i, gap) in array(package, "gaps").iter().enumerate() {
        budget.check()?;
        let kind = gap["kind"].as_str().unwrap();
        let mut identity = gap.clone();
        if kind == "queue_drop_marker" {
            identity.as_object_mut().unwrap().remove("occurrences");
        }
        if !unique.insert(serde_json::to_vec(&identity).unwrap()) {
            report.issue("duplicate_identity", "gaps", Some(i));
        }
        match kind {
            "missing_reference" | "creator_identity_incomplete" => {
                actual_gaps.insert(serde_json::to_vec(gap).unwrap());
            }
            "queue_drop_marker" | "sequence_discontinuity" => {
                let stream = unsigned(&gap["session_id"], true).zip(
                    gap["process_id"]
                        .as_u64()
                        .and_then(|p| u32::try_from(p).ok()),
                );
                let window = stream.and_then(|s| windows.get(&s));
                if kind == "queue_drop_marker" {
                    let anchor = unsigned(&gap["anchor_sequence"], true);
                    let count = unsigned(&gap["reported_dropped_count"], false);
                    if window
                        .zip(anchor)
                        .is_none_or(|((min, max), n)| n < *min || n > *max)
                        || unsigned(&gap["monotonic_time_ns"], false).is_none()
                        || ((gap["count_state"] == "reported") != count.is_some())
                        || (gap["count_state"] == "count_unknown"
                            && !gap["reported_dropped_count"].is_null())
                    {
                        report.issue("invalid_coverage", "gaps", Some(i));
                    }
                } else {
                    let range = unsigned(&gap["first_missing_sequence"], true)
                        .zip(unsigned(&gap["last_missing_sequence"], true));
                    if window.zip(range).is_none_or(|((min, max), (first, last))| {
                        first > last || first <= *min || last >= *max
                    }) {
                        report.issue("invalid_coverage", "gaps", Some(i));
                    } else if let (Some(stream), Some((first, last))) = (stream, range) {
                        // A discontinuity is between adjacent retained events.
                        // The strict selected-window bounds make this arithmetic safe.
                        for sequence in [first - 1, last + 1] {
                            if existence.insert(Key::Event(stream.0, stream.1, sequence), true)
                                == Some(false)
                            {
                                report.issue("invalid_coverage", "gaps", Some(i));
                            }
                        }
                        holes.entry(stream).or_default().push((first, last));
                    }
                }
            }
            _ => unreachable!("closed schema"),
        }
    }
    let present: BTreeSet<_> = existence
        .iter()
        .filter_map(|(k, present)| present.then_some(*k))
        .collect();
    for (stream, ranges) in &mut holes {
        budget.check()?;
        ranges.sort_unstable();
        if ranges.windows(2).any(|w| w[0].1 >= w[1].0) {
            report.issue("invalid_coverage", "gaps", None);
        }
        for (first, last) in ranges {
            budget.check()?;
            if present
                .range(
                    Key::Event(stream.0, stream.1, *first)..=Key::Event(stream.0, stream.1, *last),
                )
                .next()
                .is_some()
            {
                report.issue("invalid_coverage", "gaps", None);
            }
        }
    }
    if actual_gaps != expected_gaps {
        report.issue("missing_reference", "gaps", None);
    }
    Ok(())
}

fn coverage(
    package: &Value,
    report: &mut Report,
    budget: &Budget,
) -> std::result::Result<(), ParseError> {
    let empty = records(package, "events").is_empty() && records(package, "artifacts").is_empty();
    if package["coverage"]["selection"] != if empty { "empty" } else { "complete" }
        || package["provenance"]["consistency"]
            != if empty {
                "empty_selection"
            } else {
                "cooperative_stopped_store_v1"
            }
    {
        report.issue("invalid_coverage", "coverage", None);
    }
    let excluded: BTreeSet<_> = array(&package["coverage"], "excluded_sections")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    if excluded != EXCLUDED_SECTIONS.into_iter().collect() {
        report.issue("invalid_coverage", "coverage", None);
    }
    for (section, kind) in [("events", "event"), ("artifacts", "artifact")] {
        budget.check()?;
        let values = records(package, section);
        let requested = !values.is_empty();
        let (limitations, partial) = coverage_observations(package, section, kind, budget)?;
        let c = &package["coverage"][section];
        let supplied: BTreeSet<_> = array(c, "limitations")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        if c["selected_count"].as_u64() != Some(values.len() as u64)
            || c["selection_state"]
                != if requested {
                    "complete"
                } else {
                    "not_requested"
                }
            || c["source_scan"] != if requested { "complete" } else { "not_read" }
            || c["capture_state"] != if partial { "partial" } else { "unknown" }
            || supplied != limitations
        {
            report.issue("invalid_coverage", "coverage", None);
        }
    }
    Ok(())
}

pub(super) fn validate(raw: &[u8], budget: &Budget) -> Result<Value> {
    let report = validate_report(raw, budget)?;
    if budget.cancelled() {
        return Err(Error::cancelled("The package validation"));
    }
    Ok(report)
}
fn validate_report(raw: &[u8], budget: &Budget) -> Result<Value> {
    let mut report = Report::new();
    let package = match parse(raw, budget) {
        Ok(package) => package,
        Err(ParseError::Malformed) => return Err(Error::bad("The package body is malformed JSON")),
        Err(ParseError::NonObject) => return Err(Error::bad("The package body must be an object")),
        Err(error) => {
            report.issue(
                match error {
                    ParseError::DuplicateKey => "duplicate_json_key",
                    ParseError::ResourceLimit => "resource_limit",
                    _ => "invalid_shape",
                },
                "package",
                None,
            );
            report.check("structure", false);
            return Ok(report.value);
        }
    };
    if package.get("protocol_version").is_some_and(|v| v != 1) {
        report.value["status"] = json!("unsupported");
        report.issue("unsupported_version", "package", None);
        return Ok(report.value);
    }
    for (field, expected) in [
        ("serialization_profile", SERIALIZATION_PROFILE),
        ("redaction_profile", REDACTION_PROFILE),
        ("semantics_profile", SEMANTICS_PROFILE),
    ] {
        if package.get(field).is_some_and(|v| v != expected) {
            report.value["status"] = json!("unsupported");
            report.issue("unsupported_profile", "package", None);
            return Ok(report.value);
        }
    }
    let run = |report: &mut Report| -> std::result::Result<(), ParseError> {
        budget.check()?;
        for error in SCHEMA.iter_errors(&package) {
            budget.check()?;
            let (section, index) = location(error.instance_path.as_str());
            let code = if forbidden(&error) {
                "forbidden_metadata_field"
            } else {
                use jsonschema::error::ValidationErrorKind as K;
                match error.kind {
                    K::MaxItems { .. } | K::MaxLength { .. } | K::MaxProperties { .. } => {
                        "resource_limit"
                    }
                    K::UniqueItems => "duplicate_identity",
                    K::Pattern { .. } if error.schema_path.as_str().contains("64String") => {
                        "invalid_identifier"
                    }
                    _ => "invalid_shape",
                }
            };
            report.issue(code, section, index);
            if report.value["issues_truncated"] == true {
                break;
            }
        }
        report.check("structure", report.count() == 0);
        report.check("metadata_profile", report.count() == 0);
        if report.count() != 0 {
            return Ok(());
        }
        let all = identities(&package, report, budget)?;
        if report.count() != 0 {
            report.check("references", false);
            return Ok(());
        }
        references(&package, &all, report, budget)?;
        coverage(&package, report, budget)?;
        report.check("references", report.count() == 0);
        let computed = digest(&canonical(&package, budget)?, budget)?;
        let matches = package["package_id"] == computed;
        report.check("semantic_digest", matches);
        if matches {
            report.value["package_id"] = json!(computed);
        } else {
            report.issue("digest_mismatch", "package", None);
        }
        if report.count() == 0 {
            report.value["status"] = json!("valid");
        }
        Ok(())
    };
    if run(&mut report).is_err() {
        report.issue("resource_limit", "package", None);
        report.value["status"] = json!("invalid");
        report.value["package_id"] = Value::Null;
    }
    Ok(report.value)
}
