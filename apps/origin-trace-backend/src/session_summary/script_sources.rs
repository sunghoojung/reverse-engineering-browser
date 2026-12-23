//! Compiled scripts for the summary: what V8 compiled or tried to, where each
//! text came from, and whether the text is in the session
//! (protocol/native-compiled-scripts-v3.md). The counts and the digests the
//! records name are folded as records arrive. The join to the stored sources
//! and response bodies runs when the summary is read, because those arrive
//! from another store at another pace.
use super::{bump, clamp, counts_named};
use crate::{
    artifact_lookup::{self, Content},
    compiled_script::{self, KINDS, ORIGINS, outcome_name},
    count_text::plural,
    error::Result,
    event_window,
    index_db::{self, SqlResult},
    session_completeness::ScriptTexts,
};
use rusqlite::{Connection, Transaction, params};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path, time::Instant};

/// Digests the join checks per summary. Each costs two index probes, so a
/// session of tens of thousands of distinct scripts is checked whole, and the
/// answer says how many it left for a later read.
const JOIN_DIGESTS: usize = 100_000;
/// Bits of `summary_scripts.claims`, by the retention that makes the claim.
const QUEUED: i64 = 1 << 1;
const DUPLICATE: i64 = 1 << 2;
const NETWORK: i64 = 1 << 3;

/// One fold's compiled script records, added to the stored counts in `write`.
#[derive(Default)]
pub(super) struct ScriptSources {
    counts: HashMap<String, i64>,
    /// The digests whose text a record claims exists, by session: the
    /// retentions claimed, and how many records claimed it.
    digests: HashMap<SessionDigest, (i64, i64)>,
}
impl ScriptSources {
    pub(super) fn record(&mut self, event: &Value) {
        if event["type"] != compiled_script::TYPE {
            return;
        }
        let Some(record) = compiled_script::decode(event) else {
            return;
        };
        let mut add = |name: String| *self.counts.entry(name).or_default() += 1;
        add("script:records".to_owned());
        add(format!(
            "script:kind:{}",
            KINDS[usize::from(record.kind) - 1]
        ));
        // Versions 1 and 2 recorded compiles that succeeded, from an origin
        // Blink did not name.
        add(format!(
            "script:outcome:{}",
            outcome_name(record.kind, record.outcome)
        ));
        add(format!(
            "script:origin:{}",
            ORIGINS[usize::from(record.origin)]
        ));
        add(format!(
            "script:retention:{}",
            compiled_script::retention_name(record.retention).unwrap_or("unknown")
        ));
        if record.flags & 1 != 0 {
            add("script:lone_surrogates".to_owned());
        }
        if record.version < 3 {
            add("script:without_origin".to_owned());
        }
        if record.text_claimed() {
            let session = event_window::unsigned(&event["session_id"]).unwrap_or(0);
            let claim = 1i64 << record.retention;
            let entry = self.digests.entry((session, record.sha256)).or_default();
            entry.0 |= claim;
            entry.1 += 1;
        }
    }

    pub(super) fn write(&mut self, transaction: &Transaction<'_>) -> Result<()> {
        for (name, count) in self.counts.drain() {
            bump(transaction, &name, count)?;
        }
        for ((session, sha256), (claims, records)) in self.digests.drain() {
            transaction
                .prepare_cached(
                    "INSERT INTO summary_scripts(session, sha256, claims, records) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(session, sha256) DO UPDATE SET
                        claims = claims | excluded.claims, records = records + excluded.records",
                )
                .sql()?
                .execute(params![
                    index_db::key(session),
                    &sha256[..],
                    claims,
                    clamp(records.max(0) as u64)
                ])
                .sql()?;
        }
        Ok(())
    }
}

/// What the join found for the digests of one session's claimed texts.
#[derive(Default, Debug, PartialEq)]
pub(super) struct Join {
    /// Distinct (session, digest) pairs claimed, and how many were checked.
    claimed: u64,
    checked: u64,
    /// Found as a stored source (a compiled script or generated JavaScript, or
    /// a Wasm module).
    stored_source: u64,
    /// Found only as a stored response body, as retention 3 says.
    network_body: u64,
    /// Not found, by the cause the claim names.
    queued_text_missing: u64,
    network_body_missing: u64,
    /// The artifact index had not reached the end of the manifest, so a digest
    /// not found may still arrive.
    manifest_complete: bool,
}

impl Join {
    /// What the completeness verdict takes from the join. A text the network
    /// service was to keep is left to the summary: its body may be stored in
    /// another charset, under another digest.
    pub(super) fn texts(&self) -> ScriptTexts {
        let unread = self.claimed.saturating_sub(self.checked);
        if self.manifest_complete {
            ScriptTexts {
                missing: self.queued_text_missing,
                unchecked: unread,
            }
        } else {
            ScriptTexts {
                missing: 0,
                unchecked: unread.saturating_add(self.queued_text_missing),
            }
        }
    }
}

/// A session and the SHA-256 of one script text.
type SessionDigest = (u64, [u8; 32]);

/// The distinct digests the records claimed, up to `limit`, with their claims.
fn claimed(connection: &Connection, limit: usize) -> Result<(u64, Vec<(SessionDigest, i64)>)> {
    let total: i64 = connection
        .query_row("SELECT count(*) FROM summary_scripts", [], |row| row.get(0))
        .sql()?;
    let rows = connection
        .prepare_cached(
            "SELECT session, sha256, claims FROM summary_scripts ORDER BY session, sha256 LIMIT ?1",
        )
        .sql()?
        .query_map([limit as i64], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .sql()?
        .map(|row| row.sql())
        .collect::<Result<Vec<_>>>()?;
    let rows = rows
        .into_iter()
        .filter_map(|(session, sha256, claims)| {
            Some((
                (
                    session as u64,
                    <[u8; 32]>::try_from(sha256.as_slice()).ok()?,
                ),
                claims,
            ))
        })
        .collect();
    Ok((total as u64, rows))
}

/// Looks the claimed texts up in the artifact manifest under `artifacts`.
pub(super) fn join(connection: &Connection, artifacts: &Path, deadline: Instant) -> Result<Join> {
    let (total, claims) = claimed(connection, JOIN_DIGESTS)?;
    // Sessions are stored as their identifier's bits (`index_db::key`).
    let wanted = claims
        .iter()
        .map(|((session, sha256), _)| (*session, *sha256))
        .collect::<Vec<_>>();
    let presence = artifact_lookup::presence(
        artifacts,
        &[Content::Source, Content::Body],
        &wanted,
        deadline,
    )?;
    let mut join = Join {
        claimed: total,
        checked: wanted.len() as u64,
        manifest_complete: presence.caught_up,
        ..Join::default()
    };
    for ((_, claim), found) in claims.iter().zip(&presence.found) {
        if found & (1 << Content::Source as u8) != 0 {
            join.stored_source += 1;
        } else if found & (1 << Content::Body as u8) != 0 {
            join.network_body += 1;
        } else if claim & (QUEUED | DUPLICATE) != 0 {
            join.queued_text_missing += 1;
        } else if claim & NETWORK != 0 {
            join.network_body_missing += 1;
        }
    }
    Ok(join)
}

/// A session with no compiled script record: nothing to join.
pub(super) fn empty_document() -> Value {
    json!({"records": "0", "join": null, "causes": []})
}

/// The summary's compiled script section, and the checks that name a cause
/// for each script whose text is not in the session.
pub(super) fn document(connection: &Connection, join: &Join) -> Result<(Value, Vec<Value>)> {
    let count = |name: &str| -> Result<u64> { super::count_named(connection, name) };
    let by = |prefix: &str| -> Result<Value> {
        Ok(Value::Object(
            counts_named(connection, prefix)?
                .into_iter()
                .map(|(name, count)| (name, json!(count.to_string())))
                .collect(),
        ))
    };
    let records = count("script:records")?;
    let mut checks = Vec::new();
    if records == 0 {
        return Ok((empty_document(), checks));
    }
    let retention = counts_named(connection, "script:retention:")?;
    let held = |name: &str| retention.get(name).copied().unwrap_or(0);
    // Records whose text was not kept, each with the cause the record names.
    let mut causes = Vec::new();
    for (name, meaning) in [
        (
            "not_permitted",
            "the session did not capture request content, which retaining script text needs",
        ),
        (
            "transfer_backlog",
            "the renderer was still waiting for the browser to copy out earlier sources when the script compiled",
        ),
        (
            "unavailable",
            "V8 could not give the text, or the compile had none (a refused eval of something that is not a string)",
        ),
        (
            "source_budget",
            "a source budget of the browser that recorded this session; current capture keeps every source",
        ),
        (
            "too_large",
            "a size limit of the browser that recorded this session; current capture keeps every source",
        ),
    ] {
        if held(name) > 0 {
            causes.push((name, held(name), meaning));
        }
    }
    for (name, count, meaning) in [
        (
            "queued_text_missing",
            join.queued_text_missing,
            "a record says the text was sent to the artifact receiver, and no stored source has its digest: the browser refused it, the channel ended, or the receiver has not written it (artifact_capture_failed names the reason when the renderer or browser saw it)",
        ),
        (
            "network_body_missing",
            join.network_body_missing,
            "a record says the text is the response body the network service retained, and no stored response body or source has its digest: the body was left out (response_bodies counts why), differs from V8's UTF-8 text (a byte order mark or another charset), or came from a load the browser proxy did not see",
        ),
    ] {
        if count > 0 {
            causes.push((name, count, meaning));
        }
    }
    for (name, count, meaning) in &causes {
        let mut item = super::check(
            "script_text_missing",
            "warning",
            format!(
                "{count} {} {name}: {meaning}.",
                if matches!(*name, "queued_text_missing" | "network_body_missing") {
                    "distinct script texts are"
                } else {
                    "script records are"
                }
            ),
        );
        item["reason"] = json!(name);
        item["count"] = json!(count.to_string());
        checks.push(item);
    }
    if join.checked < join.claimed {
        let mut item = super::check(
            "script_join_limited",
            "info",
            format!(
                "The script text join checked {} of {}; the rest are not counted as found or missing.",
                join.checked,
                plural(
                    join.claimed,
                    "distinct claimed text",
                    "distinct claimed texts"
                )
            ),
        );
        item["count"] = json!((join.claimed - join.checked).to_string());
        checks.push(item);
    }
    if !join.manifest_complete && join.queued_text_missing + join.network_body_missing > 0 {
        checks.push(super::check(
            "script_join_indexing",
            "info",
            "The artifact manifest is still being indexed, so a text counted missing here may still be found. Read the summary again shortly.",
        ));
    }
    let document = json!({
        "records": records.to_string(),
        "by_kind": by("script:kind:")?,
        "by_outcome": by("script:outcome:")?,
        "by_origin": by("script:origin:")?,
        "by_retention": by("script:retention:")?,
        "lone_surrogate_records": count("script:lone_surrogates")?.to_string(),
        "records_without_origin": count("script:without_origin")?.to_string(),
        "join": {
            "claimed": join.claimed.to_string(),
            "checked": join.checked.to_string(),
            "stored_source": join.stored_source.to_string(),
            "network_body": join.network_body.to_string(),
            "queued_text_missing": join.queued_text_missing.to_string(),
            "network_body_missing": join.network_body_missing.to_string(),
            "manifest_complete": join.manifest_complete,
        },
        "causes": causes.iter().map(|(name, count, meaning)| json!({
            "reason": name, "count": count.to_string(), "meaning": meaning,
        })).collect::<Vec<_>>(),
    });
    Ok((document, checks))
}
