//! What the entries of some rows are made from, read for many rows at once:
//! their documents, where their records lie and which artifacts those name.
use super::{BATCH, number, root_of};
use crate::artifact_lookup;
use crate::error::{Error, Result};
use crate::event_query::{Places, RequestBytes};
use crate::request_index::SharedIndex;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

/// The documents of these rows, a few under one lock of the index.
pub(crate) fn row_documents(requests: &SharedIndex, rows: &[i64]) -> Result<Vec<Value>> {
    let mut documents = Vec::with_capacity(rows.len());
    for batch in rows.chunks(BATCH) {
        documents.extend(requests.with(|index| index.export_documents(batch))?);
    }
    Ok(documents)
}

/// Where the records of these rows are. `wanted` ends the walk with an error.
pub(crate) fn places<'a>(
    documents: impl IntoIterator<Item = &'a Value>,
    store: &Path,
    wanted: impl FnMut() -> Result<()>,
) -> Result<Places> {
    let mut requests = Vec::new();
    for row in documents {
        requests.extend(bytes_of(row)?);
    }
    Places::find(store, requests, wanted)
}

/// The root request of a row and the bytes its records are in.
pub(super) fn bytes_of(row: &Value) -> Result<Option<RequestBytes>> {
    let Some((session, _, request)) = root_of(row) else {
        return Ok(None);
    };
    let number = |text: Option<&str>| {
        text.and_then(|text| text.parse::<u64>().ok())
            .ok_or_else(|| Error::new(500, "A request row has no root or no byte range"))
    };
    Ok(Some(RequestBytes {
        session: number(Some(&session))?,
        request: number(Some(&request))?,
        first: number(row["first_offset"].as_str())?,
        end: number(row["end_offset"].as_str())?,
    }))
}

/// Manifest records by artifact ID.
pub(super) type Artifacts = HashMap<String, Value>;

fn artifacts_by_id<'a>(root: &Path, ids: impl Iterator<Item = &'a str>) -> Result<Artifacts> {
    let ids: BTreeSet<&str> = ids.filter(|id| *id != "0").collect();
    if ids.is_empty() {
        return Ok(Artifacts::new());
    }
    let ids: Vec<&str> = ids.into_iter().collect();
    let deadline = std::time::Instant::now() + artifact_lookup::LOOKUP_DEADLINE;
    artifact_lookup::find_many(root, &ids, deadline)
}

/// The manifest records these rows and their records name, looked up at once:
/// a lookup first makes sure that its index is still the manifest's, which
/// costs more than finding the records of one row.
pub(super) fn artifacts_ahead(rows: &[Value], places: &Places, root: &Path) -> Result<Artifacts> {
    let mut named = Vec::new();
    for row in rows {
        if let Some(bytes) = bytes_of(row)? {
            named.extend(places.artifacts(bytes).iter().map(u64::to_string));
        }
    }
    let bodies = rows
        .iter()
        .filter_map(|row| row["response_body"]["artifact_id"].as_str());
    artifacts_by_id(root, named.iter().map(String::as_str).chain(bodies))
}

/// The manifest records that `records` and the row's response body name, and
/// the script or module its final response created, each found `ahead` or, if
/// it has arrived since, in the artifact lookup index.
pub(super) fn artifacts_of(
    root: &Path,
    row: &Value,
    records: &[Value],
    ahead: &Artifacts,
    source_bodies: bool,
) -> Result<Vec<Value>> {
    let ids: BTreeSet<&str> = records
        .iter()
        .chain([&row["response_body"]])
        .filter_map(|record| record["artifact_id"].as_str())
        .collect();
    let (known, others): (Vec<&str>, Vec<&str>) =
        ids.into_iter().partition(|id| ahead.contains_key(*id));
    let mut found: Vec<Value> = artifacts_by_id(root, others.into_iter())?
        .into_values()
        .collect();
    found.extend(known.into_iter().map(|id| ahead[id].clone()));
    let response = &row["response_body"]["response_started"];
    if source_bodies && row["response_body"]["case"] == "source_artifact" && !response.is_null() {
        found.extend(artifact_lookup::response_sources(
            root,
            number(&response["session_id"]),
            number(&response["sequence_number"]),
            std::time::Instant::now() + artifact_lookup::LOOKUP_DEADLINE,
        )?);
    }
    Ok(found)
}
