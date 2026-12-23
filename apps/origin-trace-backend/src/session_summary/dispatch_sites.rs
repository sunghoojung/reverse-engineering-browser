//! The armed JavaScript dispatch sites of the summary: the contexts that
//! compiled one and have neither a record nor a gap for it
//! (`js_dispatch_quiet`). The facts are folded as records arrive. A read
//! looks up only the armed texts' compiles and, once for each context and
//! thread among them, their records and gaps, so its cost does not grow with
//! the session's other scripts or records.
use super::check;
use crate::{
    artifact_lookup::{self, Content},
    count_text::plural,
    error::Result,
    index_db::{self, SqlResult},
    js_dispatch_quiet::{self, Armed, Fact, Place, Report, Seen, Sha},
};
use rusqlite::{Connection, Transaction, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashSet},
    path::Path,
    time::Instant,
};

/// Contexts the answer names; it says how many it leaves out.
const CONTEXTS: usize = 256;

/// One fold's facts, each kept once and written in the tables' key order, so
/// random digests do not scatter the inserts.
#[derive(Default)]
pub(super) struct Folded(BTreeSet<Fact>);

impl Folded {
    pub(super) fn record(&mut self, event: &Value) {
        self.0.extend(js_dispatch_quiet::fact(event));
    }

    pub(super) fn write(&mut self, transaction: &Transaction<'_>) -> Result<()> {
        let key = index_db::key;
        for fact in std::mem::take(&mut self.0) {
            match fact {
                Fact::Compiled { digest, place } => transaction
                    .prepare_cached(
                        "INSERT OR IGNORE INTO dispatch_compiles(sha256, session, context, process, thread, document)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    )
                    .sql()?
                    .execute(params![
                        &digest[..],
                        key(place.session),
                        key(place.context),
                        key(place.process),
                        key(place.thread),
                        place.document
                    ]),
                Fact::Observed {
                    session,
                    context,
                    source_sha256,
                    anchor,
                } => transaction
                    .prepare_cached(
                        "INSERT OR IGNORE INTO dispatch_seen(session, context, sha256, anchor)
                         VALUES (?1, ?2, ?3, ?4)",
                    )
                    .sql()?
                    .execute(params![key(session), key(context), &source_sha256[..], anchor]),
                Fact::Unarmed {
                    session,
                    process,
                    thread,
                    slot,
                } => transaction
                    .prepare_cached(
                        "INSERT OR IGNORE INTO dispatch_unarmed(session, process, thread, slot)
                         VALUES (?1, ?2, ?3, ?4)",
                    )
                    .sql()?
                    .execute(params![key(session), key(process), key(thread), slot as i64]),
            }
            .sql()?;
        }
        Ok(())
    }
}

/// The facts that bear on `armed`, from the index.
fn seen(connection: &Connection, armed: &Armed) -> Result<Seen> {
    // Identifiers are stored as their bits (`index_db::key`).
    let mut seen = Seen::default();
    let digests = armed
        .sites
        .iter()
        .flat_map(|site| &site.digests)
        .copied()
        .collect::<HashSet<Sha>>();
    let mut contexts = HashSet::new();
    let mut threads = HashSet::new();
    let mut compiles = connection
        .prepare_cached(
            "SELECT session, context, process, thread, document FROM dispatch_compiles
             WHERE sha256 = ?1",
        )
        .sql()?;
    for digest in digests {
        let rows = compiles
            .query_map([&digest[..]], |row| {
                Ok(Place {
                    session: row.get::<_, i64>(0)? as u64,
                    context: row.get::<_, i64>(1)? as u64,
                    process: row.get::<_, i64>(2)? as u64,
                    thread: row.get::<_, i64>(3)? as u64,
                    document: row.get(4)?,
                })
            })
            .sql()?;
        for row in rows {
            let place = row.sql()?;
            seen.add(Fact::Compiled { digest, place });
            contexts.insert((place.session, place.context));
            threads.insert((place.session, place.process, place.thread));
        }
    }
    let mut observed = connection
        .prepare_cached(
            "SELECT sha256, anchor FROM dispatch_seen WHERE session = ?1 AND context = ?2",
        )
        .sql()?;
    for (session, context) in contexts {
        let rows = observed
            .query_map(
                params![index_db::key(session), index_db::key(context)],
                |row| Ok((row.get::<_, Sha>(0)?, row.get::<_, u32>(1)?)),
            )
            .sql()?;
        for row in rows {
            let (source_sha256, anchor) = row.sql()?;
            seen.add(Fact::Observed {
                session,
                context,
                source_sha256,
                anchor,
            });
        }
    }
    let mut unarmed = connection
        .prepare_cached(
            "SELECT slot FROM dispatch_unarmed
             WHERE session = ?1 AND process = ?2 AND thread = ?3",
        )
        .sql()?;
    for (session, process, thread) in threads {
        let rows = unarmed
            .query_map(
                params![
                    index_db::key(session),
                    index_db::key(process),
                    index_db::key(thread)
                ],
                |row| row.get::<_, i64>(0),
            )
            .sql()?;
        for row in rows {
            seen.add(Fact::Unarmed {
                session,
                process,
                thread,
                slot: row.sql()? as usize,
            });
        }
    }
    Ok(seen)
}

/// The slots of `report.without_compiled_script` whose text the session holds
/// all the same, as a source or a response body, and that no
/// `compiled_before_arming` gap names: V8 reports such a gap when a
/// configuration arrives after the compile, which then has no record.
fn stored_without_compile(
    connection: &Connection,
    artifacts: &Path,
    armed: &Armed,
    report: &Report,
    deadline: Instant,
) -> Result<Vec<usize>> {
    if report.without_compiled_script.is_empty() {
        return Ok(Vec::new());
    }
    let marked = connection
        .prepare_cached("SELECT DISTINCT slot FROM dispatch_unarmed")
        .sql()?
        .query_map([], |row| row.get::<_, i64>(0))
        .sql()?
        .map(|row| row.sql().map(|slot| slot as usize))
        .collect::<Result<HashSet<_>>>()?;
    let sessions = connection
        .prepare_cached("SELECT session FROM summary_sessions")
        .sql()?
        .query_map([], |row| row.get::<_, i64>(0))
        .sql()?
        .map(|row| row.sql().map(|session| session as u64))
        .collect::<Result<Vec<_>>>()?;
    let (slots, wanted): (Vec<_>, Vec<_>) = report
        .without_compiled_script
        .iter()
        .filter(|slot| !marked.contains(slot))
        .flat_map(|&slot| {
            armed.sites[slot]
                .digests
                .iter()
                .map(move |sha| (slot, *sha))
        })
        .flat_map(|(slot, sha)| sessions.iter().map(move |&session| (slot, (session, sha))))
        .unzip();
    let contents = [Content::Source, Content::Body];
    let presence = artifact_lookup::presence(artifacts, &contents, &wanted, deadline)?;
    let mut stored = slots
        .into_iter()
        .zip(presence.found)
        .filter_map(|(slot, found)| (found != 0).then_some(slot))
        .collect::<Vec<_>>();
    stored.dedup();
    Ok(stored)
}

fn section(armed: &Armed, report: &Report, stored: &[usize]) -> Value {
    let listed = report
        .contexts
        .iter()
        .take(CONTEXTS)
        .map(|quiet| {
            json!({
                "session_id": quiet.place.session.to_string(),
                "execution_context_id": quiet.place.context.to_string(),
                "realm": quiet.realm(),
                "process_id": quiet.place.process,
                "thread_id": quiet.place.thread,
                "site_slots": quiet.slots,
            })
        })
        .collect::<Vec<_>>();
    json!({
        "armed": armed.sites.len().to_string(),
        "without_compiled_script": report.without_compiled_script.len().to_string(),
        "stored_without_compile": stored,
        "quiet_contexts": report.contexts.len().to_string(),
        "contexts_omitted": report.contexts.len().saturating_sub(listed.len()).to_string(),
        "contexts": listed,
    })
}

/// The summary's armed sites section, none when the session armed none, and
/// its checks.
pub(super) fn document(
    connection: &Connection,
    store: &Path,
    artifacts: &Path,
    deadline: Instant,
) -> Result<(Option<Value>, Vec<Value>)> {
    let armed = match Armed::load(store, artifacts) {
        Ok(Some(armed)) => armed,
        Ok(None) => return Ok((None, Vec::new())),
        Err(cause) => {
            let message = format!(
                "The session's armed JavaScript dispatch site file cannot be read ({cause}), so nothing says which contexts ran an armed site without recording it."
            );
            return Ok((
                None,
                vec![check("js_dispatch_sites_unreadable", "warning", message)],
            ));
        }
    };
    let report = js_dispatch_quiet::report(&armed, &seen(connection, &armed)?);
    let mut checks = Vec::new();
    let quiet = report.contexts.len();
    if quiet > 0 {
        let mut item = check(
            "js_dispatch_sites_quiet",
            "info",
            format!(
                "{} a script that holds an armed JavaScript dispatch site, with no record and no gap for it; js_dispatch_sites.contexts names them. This is not a known loss: the site may not have run.",
                plural(
                    quiet,
                    "execution context compiled",
                    "execution contexts compiled"
                )
            ),
        );
        item["count"] = json!(quiet.to_string());
        checks.push(item);
    }
    let stored = stored_without_compile(connection, artifacts, &armed, &report, deadline)?;
    if !stored.is_empty() {
        let mut item = check(
            "js_dispatch_sites_compile_not_recorded",
            "info",
            format!(
                "{} in a script this session stores, with no recorded compile, no record and no gap; js_dispatch_sites.stored_without_compile lists them. Either nothing compiled it, or it compiled before capture was configured in its process, which only a Brave with V8 patch 0047 marks with a gap.",
                if stored.len() == 1 {
                    "1 armed JavaScript dispatch site is".to_owned()
                } else {
                    format!("{} armed JavaScript dispatch sites are", stored.len())
                }
            ),
        );
        item["count"] = json!(stored.len().to_string());
        checks.push(item);
    }
    Ok((Some(section(&armed, &report, &stored)), checks))
}
