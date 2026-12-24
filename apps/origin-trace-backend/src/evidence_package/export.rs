//! Export of an explicitly selected package from the configured stopped
//! stores: the request, the cooperative store reads and the finished package.
#[cfg(unix)]
use super::{AUDIO_OPERATIONS, signed, unsigned};
use super::{
    Budget, CancellableWriter, EXCLUDED_SECTIONS, Key, REDACTION_PROFILE, SEMANTICS_PROFILE,
    SERIALIZATION_PROFILE, array, canonical, coverage_observations, digest, key, key_value,
    normalized,
    parse::{ParseError, parse},
    records,
    validate::validate,
};
use crate::error::{Error, Result};
use serde_json::{Value, json};
#[cfg(unix)]
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
#[cfg(unix)]
use std::{
    collections::BTreeMap,
    sync::{LazyLock, atomic::AtomicBool},
};

fn export_failure(error: ParseError, budget: &Budget) -> Error {
    use crate::error::Code;
    if budget.cancelled() {
        Error::cancelled("The evidence export")
    } else if error == ParseError::ResourceLimit {
        Error::new(413, "The evidence export exceeds a resource limit")
            .with_code(Code::ResourceLimit)
    } else {
        Error::protocol("The evidence source has an unsupported or malformed record")
    }
}
pub(super) fn export_request(raw: &[u8], budget: &Budget) -> Result<Value> {
    let value = parse(raw, budget).map_err(|error| {
        if budget.check().is_err() {
            export_failure(error, budget)
        } else {
            Error::bad("The export request is invalid")
        }
    })?;
    if value["protocol_version"] != 1
        || value.get("profile").is_some_and(|v| v != REDACTION_PROFILE)
        || value
            .as_object()
            .unwrap()
            .keys()
            .any(|k| !["protocol_version", "profile", "selection"].contains(&k.as_str()))
        || !value["selection"].is_object()
        || value["selection"].as_object().unwrap().len() != 2
    {
        return Err(Error::bad("The export request is invalid"));
    }
    for (section, kind) in [("events", "event"), ("artifacts", "artifact")] {
        let values = value["selection"][section]
            .as_array()
            .ok_or_else(|| Error::bad("The export selection is invalid"))?;
        let mut seen = BTreeSet::new();
        for item in values {
            budget.check().map_err(|e| export_failure(e, budget))?;
            let k = key(kind, item).ok_or_else(|| Error::bad("The export selection is invalid"))?;
            if *item != key_value(k) || !seen.insert(k) {
                return Err(Error::bad("The export selection is invalid or duplicated"));
            }
        }
    }
    Ok(value)
}

pub(super) fn empty_package(selection: Value) -> Value {
    json!({"format":"reb-evidence-package","protocol_version":1,"serialization_profile":SERIALIZATION_PROFILE,
        "redaction_profile":REDACTION_PROFILE,"semantics_profile":SEMANTICS_PROFILE,"package_id":null,"selection":selection,
        "provenance":{"origin":"configured_local_stores","consistency":"empty_selection","producer_build":null,"browser_build":null,"capture_configuration":null,"capture_authorization":"not_attested","origin_scope":"unknown"},
        "coverage":{"selection":"empty","events":null,"artifacts":null,"excluded_sections":EXCLUDED_SECTIONS},
        "records":{"events":[],"artifacts":[]},"relationships":[],"gaps":[]})
}
fn build_coverage(package: &mut Value, budget: &Budget) -> std::result::Result<(), ParseError> {
    let empty = records(package, "events").is_empty() && records(package, "artifacts").is_empty();
    package["coverage"]["selection"] = json!(if empty { "empty" } else { "complete" });
    package["provenance"]["consistency"] = json!(if empty {
        "empty_selection"
    } else {
        "cooperative_stopped_store_v1"
    });
    for (section, kind) in [("events", "event"), ("artifacts", "artifact")] {
        let count = records(package, section).len();
        let (limitations, partial) = coverage_observations(package, section, kind, budget)?;
        package["coverage"][section] = json!({"selection_state":if count == 0 {"not_requested"} else {"complete"},"selected_count":count,
            "source_scan":if count == 0 {"not_read"} else {"complete"},"capture_state":if partial {"partial"} else {"unknown"},"limitations":limitations});
    }
    Ok(())
}
pub(super) fn finish_export(mut package: Value, budget: &Budget) -> Result<Vec<u8>> {
    build_coverage(&mut package, budget).map_err(|e| export_failure(e, budget))?;
    let mut package = normalized(&package, budget).map_err(|e| export_failure(e, budget))?;
    package["package_id"] = json!(
        digest(
            &canonical(&package, budget).map_err(|e| export_failure(e, budget))?,
            budget
        )
        .map_err(|e| export_failure(e, budget))?
    );
    let mut writer = CancellableWriter {
        bytes: Vec::new(),
        budget,
    };
    serde_json::to_writer(&mut writer, &package)
        .map_err(|_| export_failure(ParseError::ResourceLimit, budget))?;
    let result = validate(&writer.bytes, budget)?;
    budget.check().map_err(|e| export_failure(e, budget))?;
    if result["status"] != "valid" {
        if array(&result, "issues")
            .iter()
            .any(|v| v["code"] == "resource_limit")
        {
            return Err(export_failure(ParseError::ResourceLimit, budget));
        }
        return Err(Error::protocol(
            "The retained evidence cannot form a consistent metadata package",
        ));
    }
    Ok(writer.bytes)
}
pub(super) fn export_with_budget(
    raw: &[u8],
    events: &std::path::Path,
    artifacts: &std::path::Path,
    budget: &Budget,
) -> Result<Vec<u8>> {
    let request = export_request(raw, budget)?;
    let package = empty_package(request["selection"].clone());
    if array(&package["selection"], "events").is_empty()
        && array(&package["selection"], "artifacts").is_empty()
    {
        return finish_export(package, budget);
    }
    #[cfg(unix)]
    {
        stored_export(package, events, artifacts, budget)
    }
    #[cfg(not(unix))]
    {
        let _ = (events, artifacts);
        Err(
            Error::new(503, "Safe evidence export is unsupported on this platform")
                .with_code(crate::error::Code::DependencyUnavailable),
        )
    }
}

#[cfg(unix)]
pub(super) fn source_event(value: &Value, budget: &Budget) -> Result<(Key, Value, Vec<u8>, bool)> {
    fn malformed() -> Error {
        Error::protocol("The evidence source has an unsupported or malformed record")
    }
    budget.check().map_err(|e| export_failure(e, budget))?;
    let k = key("event", value).ok_or_else(malformed)?;
    for field in [
        "protocol_version",
        "monotonic_time_ns",
        "navigation_id",
        "frame_id",
        "artifact_id",
        "request_id",
        "category",
        "type",
        "payload_encoding",
        "payload",
        "payload_size",
    ] {
        if value[field].is_null() {
            return Err(malformed());
        }
    }
    if value["payload_encoding"] != "hex" {
        return Err(malformed());
    }
    let payload_size = value["payload_size"]
        .as_u64()
        .filter(|n| *n <= 128)
        .ok_or_else(malformed)?;
    let raw_payload = value["payload"].as_str().ok_or_else(malformed)?;
    if raw_payload.len() != payload_size as usize * 2
        || !raw_payload.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(malformed());
    }
    let payload = hex::decode(raw_payload).map_err(|_| malformed())?;
    let mut projected = json!({"key":key_value(k),"operation":null,"observation":"marker_observed","outcome":"not_recorded","placement":"unknown"});
    for field in [
        "protocol_version",
        "monotonic_time_ns",
        "navigation_id",
        "frame_id",
        "thread_id",
        "tab_id",
        "artifact_id",
        "parent_event_id",
        "request_id",
        "browser_context_id_high",
        "browser_context_id_low",
        "initiator_request_id",
        "initiator_process_id",
        "category",
        "type",
        "status_code",
        "error_code",
        "resource_type",
        "flags",
        "encoded_data_length",
        "decoded_body_length",
        "payload_size",
        "payload_truncated",
    ] {
        if value.get(field).is_some_and(Value::is_null) {
            return Err(malformed());
        }
        projected[field] = value[field].clone();
    }
    if value["protocol_version"] == 2 {
        if value
            .get("tab_id")
            .is_some_and(|v| v.as_u64().is_none_or(|n| n > u32::MAX as u64))
        {
            return Err(malformed());
        }
        projected["tab_id"] = Value::Null;
    }
    let gap = value["type"] == "gap";
    if gap {
        projected["type"] = json!("api_call");
    }
    static SOURCE_EVENT: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
        let schema: Value = serde_json::from_str(include_str!(
            "../../../../protocol/evidence-package-v1.schema.json"
        ))
        .expect("package schema");
        jsonschema::validator_for(
            &json!({"$defs":schema["$defs"],"$ref":"#/$defs/EvidencePackageEventMetadata"}),
        )
        .expect("event metadata schema")
    });
    if !SOURCE_EVENT.is_valid(&projected) {
        return Err(malformed());
    }
    for field in [
        "monotonic_time_ns",
        "navigation_id",
        "frame_id",
        "artifact_id",
        "parent_event_id",
        "request_id",
        "browser_context_id_high",
        "browser_context_id_low",
    ] {
        if !projected[field].is_null() && unsigned(&projected[field], false).is_none() {
            return Err(malformed());
        }
    }
    for field in ["encoded_data_length", "decoded_body_length"] {
        if !projected[field].is_null() && signed(&projected[field]).is_none() {
            return Err(malformed());
        }
    }
    if projected["flags"].as_u64().is_some_and(|f| {
        projected["payload_truncated"]
            .as_bool()
            .is_some_and(|t| t != (f & 1 != 0))
    }) {
        return Err(malformed());
    }
    if !gap
        && projected["category"] == "web_audio"
        && projected["type"] == "api_call"
        && projected["payload_truncated"] == false
        && let Some(operation) = AUDIO_OPERATIONS
            .iter()
            .find(|name| name.as_bytes() == payload)
    {
        projected["operation"] = json!(operation);
    }
    Ok((k, projected, payload, gap))
}
#[cfg(unix)]
fn source_artifact(value: &mut Value) -> Result<(Key, Value)> {
    let k = key("artifact", value)
        .ok_or_else(|| Error::protocol("The artifact source contains a malformed record"))?;
    let legacy =
        value.get("execution_context_id").is_none() && value.get("capture_origin").is_none();
    crate::evidence::validate_artifact(value)
        .map_err(|_| Error::protocol("The artifact source contains a malformed record"))?;
    let mut projected =
        json!({"key":key_value(k),"verification":"sha256_verified_at_export","content":"omitted"});
    for field in [
        "protocol_version",
        "navigation_id",
        "frame_id",
        "parent_artifact_id",
        "creator_event_id",
        "execution_context_id",
        "capture_origin",
        "kind",
        "sha256",
        "sensitive",
    ] {
        projected[field] = value[field].clone();
    }
    projected["byte_size"] = json!(value["byte_size"].as_u64().unwrap().to_string());
    crate::evidence::copy_completion(value, &mut projected);
    if legacy {
        projected["execution_context_id"] = Value::Null;
    }
    Ok((k, projected))
}
/// Every identity an export's source scans saw, with the SHA-256 of its
/// record, in a private temporary SQLite database that SQLite deletes when it
/// closes. A store of any length is checked for duplicate and conflicting
/// identities this way, in the memory of SQLite's page cache rather than one
/// entry per row.
#[cfg(unix)]
struct Seen {
    connection: rusqlite::Connection,
}
#[cfg(unix)]
impl Seen {
    fn new() -> Result<Self> {
        // An empty name is a temporary database on disk, removed on close.
        let connection = rusqlite::Connection::open("").map_err(Self::failed)?;
        connection
            .execute_batch(
                "PRAGMA synchronous=OFF; PRAGMA cache_size=-16384;
                 CREATE TABLE seen (kind INTEGER NOT NULL, a INTEGER NOT NULL, b INTEGER NOT NULL,
                     c INTEGER NOT NULL, digest BLOB NOT NULL, PRIMARY KEY (kind, a, b, c)) WITHOUT ROWID;
                 BEGIN;",
            )
            .map_err(Self::failed)?;
        Ok(Self { connection })
    }
    /// Unsigned identifiers keep their order as SQLite's signed integers.
    fn columns(key: Key) -> [i64; 4] {
        let ordered = |value: u64| (value ^ (1 << 63)) as i64;
        match key {
            Key::Event(s, p, n) => [0, ordered(s), i64::from(p), ordered(n)],
            Key::Artifact(s, a) => [1, ordered(s), ordered(a), 0],
        }
    }
    fn failed(error: rusqlite::Error) -> Error {
        Error::storage(format!(
            "The export's index in the temporary folder failed: {error}. Free disk space, then export again."
        ))
    }
    /// Records `key`, or returns the digest it was first seen with.
    fn insert(&self, key: Key, digest: &[u8; 32]) -> Result<Option<[u8; 32]>> {
        let [kind, a, b, c] = Self::columns(key);
        let inserted = self
            .connection
            .prepare_cached("INSERT OR IGNORE INTO seen VALUES (?1, ?2, ?3, ?4, ?5)")
            .and_then(|mut insert| insert.execute(rusqlite::params![kind, a, b, c, &digest[..]]))
            .map_err(Self::failed)?;
        if inserted == 1 {
            return Ok(None);
        }
        let previous: Vec<u8> = self
            .connection
            .prepare_cached("SELECT digest FROM seen WHERE kind=?1 AND a=?2 AND b=?3 AND c=?4")
            .and_then(|mut select| {
                select.query_row(rusqlite::params![kind, a, b, c], |row| row.get(0))
            })
            .map_err(Self::failed)?;
        Ok(Some(previous.try_into().unwrap_or([0; 32])))
    }
    fn contains(&self, key: Key) -> Result<bool> {
        let [kind, a, b, c] = Self::columns(key);
        self.connection
            .prepare_cached("SELECT 1 FROM seen WHERE kind=?1 AND a=?2 AND b=?3 AND c=?4")
            .and_then(|mut select| select.exists(rusqlite::params![kind, a, b, c]))
            .map_err(Self::failed)
    }
    /// The sequence numbers seen for one process from `low` to `high`, in order.
    fn sequences(
        &self,
        session: u64,
        process: u32,
        (low, high): (u64, u64),
        cancelled: &AtomicBool,
        mut each: impl FnMut(u64) -> Result<()>,
    ) -> Result<()> {
        let [_, a, b, low] = Self::columns(Key::Event(session, process, low));
        let [.., high] = Self::columns(Key::Event(session, process, high));
        let mut select = self
            .connection
            .prepare_cached("SELECT c FROM seen WHERE kind=0 AND a=?1 AND b=?2 AND c BETWEEN ?3 AND ?4 ORDER BY c")
            .map_err(Self::failed)?;
        let mut rows = select
            .query(rusqlite::params![a, b, low, high])
            .map_err(Self::failed)?;
        while let Some(row) = rows.next().map_err(Self::failed)? {
            crate::evidence::frozen::check(cancelled)?;
            let ordered: i64 = row.get(0).map_err(Self::failed)?;
            each((ordered as u64) ^ (1 << 63))?;
        }
        Ok(())
    }
}
#[cfg(unix)]
fn stored_export(
    mut package: Value,
    events: &std::path::Path,
    artifacts: &std::path::Path,
    budget: &Budget,
) -> Result<Vec<u8>> {
    use crate::evidence::frozen::{self, Store};
    let events_selected: BTreeSet<_> = array(&package["selection"], "events")
        .iter()
        .map(|v| key("event", v).unwrap())
        .collect();
    let artifacts_selected: BTreeSet<_> = array(&package["selection"], "artifacts")
        .iter()
        .map(|v| key("artifact", v).unwrap())
        .collect();
    // Fixed lease order, before any source read, and held until final immutable
    // bytes and all descriptor/directory-entry checks have been completed.
    let events_store = if events_selected.is_empty() {
        None
    } else {
        Some(Store::event(events, false)?)
    };
    let artifacts_store = if artifacts_selected.is_empty() {
        None
    } else {
        Some(Store::artifacts(artifacts)?)
    };
    let seen = Seen::new()?;
    let mut windows: BTreeMap<(u64, u32), (u64, u64)> = BTreeMap::new();
    for k in &events_selected {
        if let Key::Event(s, p, n) = *k {
            windows
                .entry((s, p))
                .and_modify(|(lo, hi)| {
                    *lo = (*lo).min(n);
                    *hi = (*hi).max(n);
                })
                .or_insert((n, n));
        }
    }
    let mut markers: BTreeMap<(u64, u32, u64, u64, Option<u64>), u64> = BTreeMap::new();
    let mut event_file = None;
    if let Some((store, basename)) = &events_store {
        let mut file = store.root.file(basename, false)?;
        // Every row, to EOF, at any length: 4,096 bytes is the event record
        // contract, not a scan bound.
        file.lines(u64::MAX, 4096, usize::MAX, &budget.cancelled, |line| {
            let value = parse(line, budget).map_err(|e| export_failure(e, budget))?;
            let (k, projected, payload, gap) = source_event(&value, budget)?;
            if gap {
                if let Key::Event(s, p, n) = k
                    && windows
                        .get(&(s, p))
                        .is_some_and(|(lo, hi)| *lo <= n && n <= *hi)
                {
                    let count = if projected["payload_truncated"] == true
                        || projected["flags"].as_u64().is_some_and(|f| f & 1 != 0)
                    {
                        None
                    } else {
                        std::str::from_utf8(&payload)
                            .ok()
                            .and_then(|v| unsigned(&json!(v), false))
                    };
                    let marker = (
                        s,
                        p,
                        n,
                        unsigned(&projected["monotonic_time_ns"], false).unwrap(),
                        count,
                    );
                    *markers.entry(marker).or_default() += 1;
                }
            } else {
                let digest: [u8; 32] =
                    Sha256::digest(serde_json::to_vec(&value).map_err(|_| frozen::limit())?).into();
                if let Some(previous) = seen.insert(k, &digest)? {
                    return Err(Error::conflict(if previous == digest {
                        "The evidence source contains a duplicate identity"
                    } else {
                        "The evidence source contains a conflicting identity"
                    }));
                }
                if events_selected.contains(&k) {
                    package["records"]["events"]
                        .as_array_mut()
                        .unwrap()
                        .push(projected);
                }
            }
            Ok(())
        })?;
        event_file = Some(file);
    }
    let mut artifact_file = None;
    if let Some(store) = &artifacts_store {
        let mut file = store.root.file("manifest.jsonl", false)?;
        // The manifest's record contract, its 2 MiB URL included, not a scan bound.
        let record = crate::artifact_query::MANIFEST_RECORD_BYTES;
        file.lines(u64::MAX, record, usize::MAX, &budget.cancelled, |line| {
            let mut value = parse(line, budget).map_err(|e| export_failure(e, budget))?;
            let digest: [u8; 32] =
                Sha256::digest(serde_json::to_vec(&value).map_err(|_| frozen::limit())?).into();
            let (k, projected) = source_artifact(&mut value)?;
            if let Some(previous) = seen.insert(k, &digest)? {
                return Err(Error::conflict(if previous == digest {
                    "The evidence source contains a duplicate identity"
                } else {
                    "The evidence source contains a conflicting identity"
                }));
            }
            if artifacts_selected.contains(&k) {
                package["records"]["artifacts"]
                    .as_array_mut()
                    .unwrap()
                    .push(projected);
            }
            Ok(())
        })?;
        artifact_file = Some(file);
    }
    let mut missing = false;
    for k in events_selected.iter().chain(artifacts_selected.iter()) {
        frozen::check(&budget.cancelled)?;
        missing |= !seen.contains(*k)?;
    }
    if missing {
        return Err(
            Error::new(404, "An exact selected evidence identity was not found")
                .with_code(crate::error::Code::TargetUnavailable),
        );
    }
    let mut verified = BTreeMap::new();
    let mut blobs_directory = None;
    if let Some(store) = &artifacts_store {
        let blobs = store.root.child("blobs")?;
        for value in records(&package, "artifacts") {
            frozen::check(&budget.cancelled)?;
            let expected = unsigned(&value["byte_size"], false).unwrap();
            let hash = value["sha256"].as_str().unwrap();
            if let Some((size, _)) = verified.get(hash) {
                if *size != expected {
                    return Err(Error::protocol(
                        "The selected artifact byte count or hash is inconsistent",
                    ));
                }
                continue;
            }
            // Every blob is hashed whole, whatever its size or their sum.
            let mut blob = blobs.file(&format!("{hash}.bin"), false)?;
            blob.hash(expected, hash, &budget.cancelled)?;
            verified.insert(hash.to_owned(), (expected, blob));
        }
        blobs_directory = Some(blobs);
    }
    for ((s, p, n, time, count), occurrences) in markers {
        push_gap(
            &mut package,
            json!({"kind":"queue_drop_marker","session_id":s.to_string(),"process_id":p,"anchor_sequence":n.to_string(),"monotonic_time_ns":time.to_string(),"reported_dropped_count":count.map(|c| c.to_string()),"count_state":if count.is_some(){"reported"}else{"count_unknown"},"occurrences":occurrences}),
        );
    }
    for (&(s, p), &window) in &windows {
        let mut previous: Option<u64> = None;
        seen.sequences(s, p, window, &budget.cancelled, |n| {
            if let Some(pn) = previous
                && n > pn + 1
            {
                push_gap(
                    &mut package,
                    json!({"kind":"sequence_discontinuity","session_id":s.to_string(),"process_id":p,"first_missing_sequence":(pn+1).to_string(),"last_missing_sequence":(n-1).to_string()}),
                );
            }
            previous = Some(n);
            Ok(())
        })?;
    }
    let (mut relationships, mut gaps) = (Vec::new(), Vec::new());
    for (section, kind) in [("events", "event"), ("artifacts", "artifact")] {
        for value in records(&package, section) {
            frozen::check(&budget.cancelled)?;
            let from = key(kind, &value["key"]).unwrap();
            let claims = match from {
                Key::Event(s, p, _) => vec![
                    (
                        "parent_event",
                        "event",
                        unsigned(&value["parent_event_id"], true)
                            .map(|n| Some(Key::Event(s, p, n))),
                    ),
                    (
                        "event_artifact",
                        "artifact",
                        unsigned(&value["artifact_id"], true).map(|n| Some(Key::Artifact(s, n))),
                    ),
                ],
                Key::Artifact(s, _) => vec![
                    (
                        "parent_artifact",
                        "artifact",
                        unsigned(&value["parent_artifact_id"], true)
                            .map(|n| Some(Key::Artifact(s, n))),
                    ),
                    (
                        "artifact_creator",
                        "event",
                        unsigned(&value["creator_event_id"], true).map(|_| None),
                    ),
                ],
            };
            for (relation, to_kind, claim) in claims {
                let Some(to) = claim else { continue };
                let resolution = match to {
                    None => "insufficient_identity",
                    Some(k) if events_selected.contains(&k) || artifacts_selected.contains(&k) => {
                        "included"
                    }
                    Some(_)
                        if (to_kind == "event" && events_store.is_none())
                            || (to_kind == "artifact" && artifacts_store.is_none()) =>
                    {
                        "not_inspected"
                    }
                    Some(k) if seen.contains(k)? => "outside_selection",
                    Some(_) => "missing_in_retained_source",
                };
                let relationship = json!({"from_kind":kind,"from_key":key_value(from),"relation":relation,"to_kind":to_kind,"to_key":to.map(key_value),"resolution":resolution});
                // Each relationship's gap is found from its own record, so
                // the pass stays linear in the selection.
                match resolution {
                    "missing_in_retained_source" => gaps.push(
                        json!({"kind":"missing_reference","from_kind":kind,"from_key":relationship["from_key"],"relation":relation,"to_kind":to_kind,"to_key":relationship["to_key"]}),
                    ),
                    "insufficient_identity" => gaps.push(
                        json!({"kind":"creator_identity_incomplete","artifact_key":relationship["from_key"],"creator_event_id":value["creator_event_id"]}),
                    ),
                    _ => (),
                }
                relationships.push(relationship);
            }
        }
    }
    for gap in gaps {
        push_gap(&mut package, gap);
    }
    package["relationships"] = json!(relationships);
    let bytes = finish_export(package, budget)?;
    if let Some(file) = &event_file {
        file.verify()?;
    }
    if let Some(file) = &artifact_file {
        file.verify()?;
    }
    for (_, file) in verified.values() {
        frozen::check(&budget.cancelled)?;
        file.verify()?;
    }
    if let Some(directory) = &blobs_directory {
        directory.verify()?;
    }
    if let Some((store, _)) = &events_store {
        store.verify()?;
    }
    if let Some(store) = &artifacts_store {
        store.verify()?;
    }
    frozen::check(&budget.cancelled)?;
    Ok(bytes)
}
#[cfg(unix)]
fn push_gap(package: &mut Value, gap: Value) {
    package["gaps"].as_array_mut().unwrap().push(gap);
}
