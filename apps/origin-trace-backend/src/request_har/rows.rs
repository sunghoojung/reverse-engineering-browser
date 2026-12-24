//! What the entries of some rows are made from, read for many rows at once:
//! their documents, where their records lie and which artifacts those name.
use super::{BATCH, number, root_of, worker_answer};
use crate::artifact_lookup;
use crate::error::{Error, Result};
use crate::event_query::{Places, RequestBytes};
use crate::request_index::SharedIndex;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

/// What the rows of an export are numbered in: the index as `epoch` names it.
#[derive(Clone, Copy)]
pub(crate) struct Rows<'a> {
    pub requests: &'a SharedIndex,
    pub epoch: &'a str,
}

impl Rows<'_> {
    /// The documents of these rows as they are now, a few under one lock of the
    /// index.
    pub(crate) fn documents(self, rows: &[i64]) -> Result<Vec<Value>> {
        let mut documents = Vec::with_capacity(rows.len());
        for batch in rows.chunks(BATCH) {
            documents.extend(
                self.requests
                    .with(|index| index.export_documents(self.epoch, batch))?,
            );
        }
        Ok(documents)
    }

    /// Looks for the records of all these rows, wherever the store is walked.
    pub(super) fn places(self, rows: &[i64]) -> Result<Places> {
        let mut found = Vec::with_capacity(rows.len());
        for batch in rows.chunks(BATCH) {
            found.extend(
                self.requests
                    .with(|index| index.export_requests(self.epoch, batch))?,
            );
        }
        Ok(Places::of(found))
    }
}

/// The root requests of these rows, the answers service workers gave them, and
/// the bytes the records of each are in.
pub(crate) fn requests_of<'a>(
    documents: impl IntoIterator<Item = &'a Value>,
) -> Result<Vec<RequestBytes>> {
    let mut found = Vec::new();
    for row in documents {
        found.extend(bytes_of(row)?);
        found.extend(worker_answer::bytes_of(row)?);
    }
    Ok(found)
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
    for bytes in requests_of(rows)? {
        named.extend(places.artifacts(bytes).iter().map(u64::to_string));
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
