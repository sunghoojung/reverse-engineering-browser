//! One fold pass's writes: tab sets and identities, the rows a pass holds
//! and writes back, and the `index_db::Fold` a refresh drives.
use super::{
    CHILD_TYPES, HELD_KEYS, HELD_ROWS, RECORD_BYTES, Row, clamp,
    fold::{fold_child, fold_lifecycle},
    lost_headers::{lists, lost},
    number,
    records::{browser_key, correlated_identity, legacy_key, rank, renderer_identity, worker_end},
    root,
    sql::load,
    text,
    view::{
        body_case, duration, host_of, initiator_label, main_frame, outcome, site, sizes,
        type_label, view,
    },
};
use crate::{
    app::validate_event,
    error::{Error, Result},
    index_db::{self, SqlResult},
    request_stack, websocket,
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;
use std::collections::{HashMap, hash_map::Entry};

fn fold_tab_set(transaction: &Transaction<'_>, event: &Value) -> Result<()> {
    let Ok(bytes) = hex::decode(event["payload"].as_str().unwrap_or("")) else {
        return Ok(());
    };
    if bytes.len() != 128 {
        return Ok(());
    }
    let set_id = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
    let total = u32::from_le_bytes(bytes[16..20].try_into().unwrap());
    let count = usize::from(u16::from_le_bytes([bytes[20], bytes[21]])).min(26);
    let key = format!("{}:{set_id}", text(&event["session_id"]));
    // The first part names the set's total.
    transaction
        .prepare_cached("INSERT OR IGNORE INTO tab_sets(key, total) VALUES (?1, ?2)")
        .sql()?
        .execute(params![key, total])
        .sql()?;
    let mut insert = transaction
        .prepare_cached("INSERT OR IGNORE INTO set_tabs(set_key, tab) VALUES (?1, ?2)")
        .sql()?;
    for slot in bytes[24..24 + 4 * count].as_chunks::<4>().0 {
        let tab = u32::from_le_bytes(*slot);
        if tab != 0 {
            insert.execute(params![key, tab]).sql()?;
        }
    }
    Ok(())
}

fn fold_identity(transaction: &Transaction<'_>, event: &Value) -> Result<()> {
    let payload = event["payload"].as_str().unwrap_or("");
    // Script IDs are unique per isolate. The stack resolver's own decoder names
    // the isolate, so a payload version it learns is indexed the same way. A
    // record it refuses names no script and leaves the one stored before it.
    let Some((isolate, script, _)) = hex::decode(payload)
        .ok()
        .and_then(|bytes| request_stack::decode_identity(&bytes))
    else {
        return Ok(());
    };
    transaction
        .prepare_cached(
            "INSERT OR REPLACE INTO identities(session, process, isolate, script, payload)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .sql()?
        .execute(params![
            text(&event["session_id"]),
            number(&event["process_id"]),
            index_db::key(isolate),
            script,
            payload
        ])
        .sql()?;
    Ok(())
}

const INSERT_ROW: &str = "INSERT OR REPLACE INTO rows(ordinal, id, first_ns, last_ns, tab,
    tab_set, extension, resource, failed, internal, main_frame, domain, domain_lower, host_lower,
    site, haystack, method, status_code, transfer, decoded, mime, protocol, name, name_fold,
    type_label, initiator_label, duration_us, root_session, root_process, root_sequence,
    body_case, body_withheld, body_earlier, first_offset, end_offset, loader, start_request,
    cookie_lists, lost)
    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19,
    ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34, ?35, ?36, ?37, ?38,
    ?39)";
const INSERT_STATE: &str = "INSERT OR REPLACE INTO states(ordinal, data) VALUES (?1, ?2)";

/// Writes a row's state and the columns its queries filter, sort and count by.
fn write_row(transaction: &Transaction<'_>, ordinal: i64, row: &Row) -> Result<()> {
    let view = view(row);
    let (transfer, decoded) = sizes(row);
    let (case, body) = body_case(row);
    let withheld = body
        .and_then(|body| body.record.as_ref())
        .is_some_and(|record| record.flags & 0x80 != 0);
    // A refused or malformed newest record whose row names an earlier
    // snapshot, as body_document's earlier_snapshot does.
    let earlier = body.is_some_and(|body| {
        body.snapshot.is_some()
            && body
                .record
                .as_ref()
                .is_none_or(|record| record.artifact == "0")
    });
    let root = root(row);
    let domain_lower = view.domain.to_lowercase();
    transaction
        .prepare_cached(INSERT_STATE)
        .sql()?
        .execute(params![ordinal, encode(row)?])
        .sql()?;
    transaction
        .prepare_cached(INSERT_ROW)
        .sql()?
        .execute(params![
            ordinal,
            row.id,
            clamp(row.first_ns),
            clamp(row.last_ns),
            index_db::key(row.tab),
            row.tab_set,
            row.extension,
            row.resource,
            outcome(row).0,
            view.internal,
            main_frame(row),
            view.domain,
            domain_lower,
            host_of(&domain_lower),
            site(&view.domain),
            view.haystack,
            view.method,
            view.status.as_i64(),
            transfer,
            decoded,
            row.mime,
            row.protocol,
            view.name,
            view.name.to_lowercase(),
            type_label(&row.resource),
            initiator_label(row),
            duration(row).map(|d| (d / 1000) as i64),
            root.map(|root| &root.session),
            root.map(|root| root.process),
            root.map(|root| &root.sequence),
            case,
            withheld,
            earlier,
            clamp(row.first_offset),
            clamp(row.end_offset),
            row.loader,
            row.roots[0].as_ref().map(|root| &root.request),
            lists(row) as u8,
            lost(row).bits(),
        ])
        .sql()?;
    for start in &row.later_starts {
        transaction
            .prepare_cached(
                "INSERT OR IGNORE INTO later_starts(session, process, sequence, ordinal)
                 VALUES (?1, ?2, ?3, ?4)",
            )
            .sql()?
            .execute(params![
                start.session,
                start.process,
                start.sequence,
                ordinal
            ])
            .sql()?;
    }
    if let Some((session, process, sequence)) = &row.preflight_of {
        transaction
            .prepare_cached(
                "INSERT OR IGNORE INTO preflights(session, process, sequence, ordinal)
                 VALUES (?1, ?2, ?3, ?4)",
            )
            .sql()?
            .execute(params![session, process, sequence, ordinal])
            .sql()?;
    }
    Ok(())
}

/// A row's JSON without its null, false and empty-list fields: most rows hold
/// their default in most of them. Only an `Option` serializes as null, a
/// `bool` as false and a `Vec` as an empty list, so each restores exactly.
/// Zero and empty text stay: a `Some(0)` would come back as `None`.
fn encode(row: &Row) -> Result<Vec<u8>> {
    let failed = |error: serde_json::Error| Error::new(500, error.to_string());
    let mut value = serde_json::to_value(row).map_err(failed)?;
    if let Value::Object(fields) = &mut value {
        fields.retain(|_, field| match field {
            Value::Null | Value::Bool(false) => false,
            Value::Array(items) => !items.is_empty(),
            _ => true,
        });
    }
    serde_json::to_vec(&value).map_err(failed)
}

/// One fold's working set. Rows it changes stay in memory and are written
/// back before the fold commits, or sooner once `HELD_ROWS` are held: a
/// request's records sit close together in the store, so most records find
/// their row here and each row is written once per fold instead of once per
/// record. Request keys are written through; ids and keys read from the
/// index are remembered until the next write-back.
#[derive(Default)]
pub(super) struct Batch {
    rows: HashMap<i64, Row>,
    ids: HashMap<String, Option<i64>>,
    keys: HashMap<String, Option<String>>,
    next: Option<i64>,
    malformed: u64,
}
impl Batch {
    fn ordinal(&mut self, transaction: &Transaction<'_>, id: &str) -> Result<Option<i64>> {
        if let Some(found) = self.ids.get(id) {
            return Ok(*found);
        }
        let found = transaction
            .prepare_cached("SELECT ordinal FROM rows WHERE id = ?1")
            .sql()?
            .query_row([id], |row| row.get(0))
            .optional()
            .sql()?;
        self.ids.insert(id.to_owned(), found);
        Ok(found)
    }

    fn row(&mut self, transaction: &Transaction<'_>, ordinal: i64) -> Result<&mut Row> {
        Ok(match self.rows.entry(ordinal) {
            Entry::Occupied(held) => held.into_mut(),
            Entry::Vacant(slot) => slot.insert(load(transaction, ordinal)?),
        })
    }

    fn create(
        &mut self,
        transaction: &Transaction<'_>,
        id: String,
        kind: &str,
        start: u64,
        end: u64,
    ) -> Result<i64> {
        let ordinal = match self.next {
            Some(next) => next,
            None => transaction
                .query_row(
                    "SELECT COALESCE(MAX(ordinal) + 1, 0) FROM rows",
                    [],
                    |row| row.get(0),
                )
                .sql()?,
        };
        self.next = Some(ordinal + 1);
        self.ids.insert(id.clone(), Some(ordinal));
        self.rows.insert(ordinal, Row::new(id, kind, start, end));
        Ok(ordinal)
    }

    fn key(&mut self, transaction: &Transaction<'_>, key: &str) -> Result<Option<String>> {
        if let Some(found) = self.keys.get(key) {
            return Ok(found.clone());
        }
        let found: Option<String> = transaction
            .prepare_cached("SELECT id FROM keys WHERE key = ?1")
            .sql()?
            .query_row([key], |row| row.get(0))
            .optional()
            .sql()?;
        self.keys.insert(key.to_owned(), found.clone());
        Ok(found)
    }

    /// Records the row a browser key names; the first key learned stays
    /// unless `replace`.
    fn learn(
        &mut self,
        transaction: &Transaction<'_>,
        key: String,
        id: String,
        replace: bool,
    ) -> Result<()> {
        if !replace && matches!(self.keys.get(&key), Some(Some(_))) {
            return Ok(());
        }
        let sql = if replace {
            "INSERT OR REPLACE INTO keys(key, id) VALUES (?1, ?2)"
        } else {
            "INSERT OR IGNORE INTO keys(key, id) VALUES (?1, ?2)"
        };
        let changed = transaction
            .prepare_cached(sql)
            .sql()?
            .execute(params![key, id])
            .sql()?;
        if changed == 1 {
            self.keys.insert(key, Some(id));
        } else {
            self.keys.remove(&key);
        }
        Ok(())
    }

    fn learn_keys(&mut self, transaction: &Transaction<'_>, event: &Value) -> Result<()> {
        if text(&event["request_id"]) == "0" {
            return Ok(());
        }
        if event["type"] == "request_initiated" || event["type"] == "memory_cache_reuse" {
            if let Some(key) = legacy_key(event) {
                self.learn(transaction, key, renderer_identity(event), true)?;
            }
            return Ok(());
        }
        if number(&event["initiator_process_id"]) == 0 {
            return Ok(());
        }
        let identity = correlated_identity(event);
        for key in [browser_key(event), legacy_key(event)]
            .into_iter()
            .flatten()
        {
            self.learn(transaction, key, identity.clone(), false)?;
        }
        Ok(())
    }

    /// Port of `requestIdentity` over the browser keys learned so far.
    fn identity(&mut self, transaction: &Transaction<'_>, event: &Value) -> Result<String> {
        if matches!(
            event["type"].as_str(),
            Some("request_initiated" | "request_initiator_stack" | "memory_cache_reuse")
        ) || worker_end(event)
        {
            return Ok(renderer_identity(event));
        }
        let request = text(&event["request_id"]);
        let correlated = if number(&event["initiator_process_id"]) > 0 {
            correlated_identity(event)
        } else if request != "0" {
            browser_key(event).expect("nonzero request")
        } else {
            format!(
                "S{}:P{}:E{}",
                text(&event["session_id"]),
                number(&event["process_id"]),
                text(&event["sequence_number"])
            )
        };
        Ok(match browser_key(event) {
            Some(key) => self.key(transaction, &key)?.unwrap_or(correlated),
            None => correlated,
        })
    }

    fn fold(
        &mut self,
        transaction: &Transaction<'_>,
        line: &[u8],
        start: u64,
        end: u64,
    ) -> Result<()> {
        // Of a line past the limit only the first bytes may be here.
        if line.len() <= RECORD_BYTES && line.iter().all(u8::is_ascii_whitespace) {
            return Ok(());
        }
        // Only a network record names its category in its bytes. A line that is
        // no complete object may have lost those bytes, so it cannot be skipped.
        let names = |mark: &[u8; 7]| line.windows(7).any(|window| window == mark);
        if line.len() <= RECORD_BYTES && !names(b"network") {
            // A receiver's refusal can name a segment of a WebSocket's log.
            if names(websocket::store::FAILURE_MARK)
                && let Ok(event) = serde_json::from_slice::<Value>(line)
                && validate_event(&event).is_ok()
            {
                return websocket::store::fold(transaction, &event);
            }
            if line.trim_ascii().first() != Some(&b'{') || line.trim_ascii().last() != Some(&b'}') {
                self.malformed += 1;
            }
            return Ok(());
        }
        let event = match serde_json::from_slice::<Value>(line) {
            Ok(event) if line.len() <= RECORD_BYTES && validate_event(&event).is_ok() => event,
            _ => {
                self.malformed += 1;
                return Ok(());
            }
        };
        let kind = event["type"].as_str().unwrap_or("");
        websocket::store::fold(transaction, &event)?;
        if event["category"] != "network" {
            return Ok(());
        }
        let Some(incoming) = rank(kind) else {
            // A service worker's end the renderer could not join to its start
            // names the row as a request_tab_link would.
            if kind == "gap"
                && number(&event["initiator_process_id"]) > 0
                && hex::decode(event["payload"].as_str().unwrap_or(""))
                    .ok()
                    .as_deref()
                    == Some(b"service_worker_end_lost".as_slice())
            {
                if let Some(ordinal) = self.ordinal(transaction, &correlated_identity(&event))? {
                    self.row(transaction, ordinal)?.end_lost = true;
                }
                return Ok(());
            }
            match kind {
                "tab_set" => fold_tab_set(transaction, &event)?,
                "script_identity" => fold_identity(transaction, &event)?,
                "script_cookie" => {
                    transaction
                        .prepare_cached(
                            "INSERT OR IGNORE INTO script_cookies(session, start, end) VALUES (?1, ?2, ?3)",
                        )
                        .sql()?
                        .execute(params![text(&event["session_id"]), clamp(start), clamp(end)])
                        .sql()?;
                }
                _ if CHILD_TYPES.contains(&kind) => {
                    let id = self.identity(transaction, &event)?;
                    let known = self.ordinal(transaction, &id)?;
                    if known.is_none() && websocket::store::of_connection(&event) {
                        // The start of this connection was lost and the end has
                        // not come, or was lost too. What it says of itself makes
                        // its row, so that no connection the session counts is
                        // missing from Traffic.
                        let ordinal = self.create(transaction, id, kind, start, end)?;
                        fold_lifecycle(
                            self.row(transaction, ordinal)?,
                            &event,
                            kind,
                            0,
                            start,
                            end,
                        );
                    } else if let Some(ordinal) = known {
                        fold_child(self.row(transaction, ordinal)?, &event, kind, start, end);
                        if kind == "cookie_list" {
                            transaction
                                .prepare_cached(
                                    "INSERT OR IGNORE INTO cookie_lists(session, start, end) VALUES (?1, ?2, ?3)",
                                )
                                .sql()?
                                .execute(params![
                                    text(&event["session_id"]),
                                    clamp(start),
                                    clamp(end)
                                ])
                                .sql()?;
                        }
                    }
                }
                _ => {}
            }
            return Ok(());
        };
        self.learn_keys(transaction, &event)?;
        let id = self.identity(transaction, &event)?;
        let ordinal = match self.ordinal(transaction, &id)? {
            Some(ordinal) => ordinal,
            None => self.create(transaction, id, kind, start, end)?,
        };
        let row = self.row(transaction, ordinal)?;
        fold_lifecycle(row, &event, kind, incoming, start, end);
        Ok(())
    }

    /// Writes every held row back and forgets what was read from the index.
    fn flush(&mut self, transaction: &Transaction<'_>) -> Result<()> {
        let mut members = transaction
            .prepare_cached(
                "INSERT OR IGNORE INTO members(request, session, process, ordinal) VALUES (?1, ?2, ?3, ?4)",
            )
            .sql()?;
        // In ordinal order, so new rows append to full pages.
        let mut rows = self.rows.drain().collect::<Vec<_>>();
        rows.sort_unstable_by_key(|(ordinal, _)| *ordinal);
        for (ordinal, row) in rows {
            write_row(transaction, ordinal, &row)?;
            for member in &row.members {
                members
                    .execute(params![
                        member.request,
                        member.session,
                        member.process,
                        ordinal
                    ])
                    .sql()?;
            }
        }
        self.ids.clear();
        self.keys.clear();
        Ok(())
    }
}
impl index_db::Fold for Batch {
    fn line(
        &mut self,
        transaction: &Transaction<'_>,
        line: &[u8],
        start: u64,
        end: u64,
    ) -> Result<()> {
        self.fold(transaction, line, start, end)?;
        if self.rows.len() >= HELD_ROWS || self.ids.len() + self.keys.len() >= HELD_KEYS {
            self.flush(transaction)?;
        }
        Ok(())
    }

    fn finish(&mut self, transaction: &Transaction<'_>) -> Result<()> {
        self.flush(transaction)?;
        transaction
            .execute(
                "UPDATE counts SET malformed = malformed + ?1 WHERE id = 0",
                [clamp(std::mem::take(&mut self.malformed))],
            )
            .sql()?;
        Ok(())
    }
}
