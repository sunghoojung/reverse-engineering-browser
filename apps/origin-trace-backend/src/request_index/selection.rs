//! One query's ordered selection over the index, the row documents and
//! facets a page reads from it, and the whole selection an export reads.
use super::{
    Member, NO_ALPN, RequestIndex, Row, Summary, TAB_DOMAINS, TIMELINE_BUCKETS, clamp,
    lost_headers::{self, lost},
    query::RequestQuery,
    redirects, root, scheme_name,
    sql::{Condition, asking_row, collect, load, load_id, matching, order, preflights, row_tabs},
    view::{
        body_document, duration, initiator, main_frame, milliseconds, outcome, sizes,
        source_mismatch, view,
    },
};
use crate::{
    artifact_lookup,
    error::{Error, Result},
    event_query::{RequestBytes, store_changed},
    event_window::unsigned_text,
    index_db::{self, SqlResult},
    websocket::{document, records::Recorder, store},
};
use rusqlite::{OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

/// Which connection a read is about.
pub(crate) struct SocketQuery {
    pub(crate) session: String,
    pub(crate) request: String,
    pub(crate) process: Option<u32>,
}

/// A connection as the index holds it. Its messages are read without the index.
pub(crate) struct Socket {
    pub(crate) row: Value,
    /// None when only the renderer's request is stored.
    pub(crate) connection: Option<store::Connection>,
    pub(crate) parts: Vec<store::Part>,
    pub(crate) recorder: Option<Recorder>,
    /// Changes with every record the index reads.
    pub(crate) marker: String,
    /// Which store the index read; a cleared one is another.
    pub(crate) epoch: String,
    pub(crate) index: Value,
}

impl RequestIndex {
    pub(super) fn select(&mut self, query: &RequestQuery, through: usize) -> Result<Summary> {
        let key = query.order_key(through);
        if let Some((cached, generation, summary)) = &self.selection
            && *cached == key
            && *generation == self.generation
        {
            return Ok(summary.clone());
        }
        self.selection = None;
        let db = self.db();
        let condition = matching(query, through);
        let hidden = if query.hide_internal {
            "r.internal = 1"
        } else {
            "0"
        };
        // ?1 and ?2 come first in each statement, so the condition's own
        // parameters number from 3.
        let mut values = vec![
            SqlValue::Integer(clamp(query.to)),
            SqlValue::Integer(clamp(query.from)),
        ];
        values.extend(condition.values.iter().cloned());
        let in_range = "(r.first_ns <= ?1 AND r.last_ns >= ?2)";
        // What SUMs over the rows the page would list.
        let listed = format!("NOT ({hidden}) AND {in_range}");
        let (hidden_internal, first, last, transferred, resources, unknown) = db
            .query_row(
                &format!(
                    "SELECT COALESCE(SUM({hidden} AND {in_range}), 0),
                        MIN(CASE WHEN NOT ({hidden}) THEN r.first_ns END),
                        MAX(CASE WHEN NOT ({hidden}) THEN r.last_ns END),
                        COALESCE(SUM(CASE WHEN {listed} THEN r.transfer END), 0),
                        COALESCE(SUM(CASE WHEN {listed} THEN r.decoded END), 0),
                        COALESCE(SUM({listed} AND r.transfer IS NULL), 0),
                        COALESCE(SUM({listed} AND r.decoded IS NULL), 0)
                     FROM rows r WHERE {}",
                    condition.sql
                ),
                params_from_iter(&values),
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                        [row.get::<_, i64>(5)?, row.get::<_, i64>(6)?],
                    ))
                },
            )
            .sql()?;
        let timeline = match first.zip(last) {
            Some((first, last)) => {
                let mut buckets = vec![0u64; TIMELINE_BUCKETS];
                let mut bounds = vec![SqlValue::Integer(first), SqlValue::Integer(last)];
                bounds.extend(condition.values.iter().cloned());
                let mut statement = db
                    .prepare(&format!(
                        "SELECT reb_bucket(r.first_ns, ?1, ?2), COUNT(*) FROM rows r
                         WHERE {} AND NOT ({hidden}) GROUP BY 1",
                        condition.sql
                    ))
                    .sql()?;
                let counts = collect(statement.query_map(params_from_iter(&bounds), |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
                }))?;
                for (bucket, count) in counts {
                    buckets[bucket as usize] = count as u64;
                }
                Some((first as u64, last as u64, buckets))
            }
            None => None,
        };
        db.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS selection(position INTEGER PRIMARY KEY, ordinal INTEGER NOT NULL);
             DELETE FROM temp.selection;",
        )
        .sql()?;
        // Positions number from 1 in this order: the table starts empty.
        let matching = db
            .execute(
                &format!(
                    "INSERT INTO temp.selection(ordinal) SELECT r.ordinal FROM rows r
                     WHERE {in_range} AND {} AND NOT ({hidden}) ORDER BY {}",
                    condition.sql,
                    order(query.sort, query.descending)
                ),
                params_from_iter(&values),
            )
            .sql()?;
        let headers_lost = lost_headers::total(db)?;
        let summary = Summary {
            matching,
            hidden_internal: hidden_internal as u64,
            transferred: transferred as u64,
            resources: resources as u64,
            transferred_unknown: unknown[0] as u64,
            resources_unknown: unknown[1] as u64,
            headers_lost,
            timeline,
        };
        self.selection = Some((key, self.generation, summary.clone()));
        Ok(summary)
    }

    pub(super) fn row_document(&self, ordinal: i64) -> Result<Value> {
        Ok(self.document_of(ordinal)?.0)
    }

    /// The connection of a WebSocket's row: of the browser's request, or of the
    /// page's when its own security refused it. The browser's start may be lost,
    /// so every request of the row is asked for, not only the one it began with.
    fn connection(&self, row: &Row) -> Result<Option<store::Connection>> {
        if row.resource != "socket" {
            return Ok(None);
        }
        self.connection_of(row.members.iter().map(|member| {
            let number = |text: &str| text.parse().ok();
            Some(store::Key {
                session: number(&member.session)?,
                process: u64::from(member.process),
                request: number(&member.request)?,
            })
        }))
    }

    fn connection_of(
        &self,
        members: impl Iterator<Item = Option<store::Key>>,
    ) -> Result<Option<store::Connection>> {
        for key in members.flatten() {
            if let Some(found) = store::load(self.db(), key)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// Asks the list of stored artifacts for the segments of WebSocket logs that a
    /// failure mark names. One it holds is stored, whatever the browser thought
    /// when it wrote the mark. Every read of a connection asks first.
    pub(super) fn settle_marks(&mut self) -> Result<()> {
        let Some(artifacts) = &self.artifacts else {
            return Ok(());
        };
        let open: Vec<String> = store::marked(self.db())?
            .into_keys()
            .filter(|id| !self.stored_segments.contains(id))
            .map(|id| id.to_string())
            .collect();
        if open.is_empty() {
            return Ok(());
        }
        let ids: Vec<&str> = open.iter().map(String::as_str).collect();
        let deadline = Instant::now() + artifact_lookup::LOOKUP_DEADLINE;
        let found = artifact_lookup::find_many(artifacts, &ids, deadline)?;
        self.stored_segments
            .extend(found.keys().filter_map(|id| id.parse::<u64>().ok()));
        Ok(())
    }

    fn socket(&self, row: &Row) -> Result<Value> {
        Ok(match self.connection(row)? {
            None => Value::Null,
            Some(connection) => {
                let loss = store::loss(
                    self.db(),
                    &connection,
                    &HashSet::new(),
                    &self.stored_segments,
                )?;
                document::connection(&connection, &loss)
            }
        })
    }

    /// The connection of a WebSocket's row document and the parts of its log.
    pub(crate) fn connection_log(
        &mut self,
        document: &Value,
    ) -> Result<Option<(store::Connection, Vec<store::Part>)>> {
        let number = |value: &Value| value.as_str().and_then(|text| text.parse().ok());
        let members = document["members"].as_array().into_iter().flatten();
        let keys = members.map(|member| {
            Some(store::Key {
                session: number(&member["session_id"])?,
                process: member["process_id"].as_u64()?,
                request: number(&member["request_id"])?,
            })
        });
        let Some(connection) = self.connection_of(keys)? else {
            return Ok(None);
        };
        self.settle_marks()?;
        let parts = store::parts(self.db(), &connection, &self.stored_segments)?;
        Ok(Some((connection, parts)))
    }

    /// The connection a request is of, with its row and the parts of its log.
    /// Either ID names it: the browser's, or the one the page's process gave.
    pub(crate) fn websocket(&mut self, wanted: &SocketQuery) -> Result<Socket> {
        self.read()?;
        self.settle_marks()?;
        let mut statement = self
            .db()
            .prepare_cached(
                "SELECT r.ordinal, r.resource FROM rows r WHERE r.ordinal IN
                     (SELECT m.ordinal FROM members m WHERE m.request = ?1
                          AND m.session = ?2 AND (?3 IS NULL OR m.process = ?3))
                 ORDER BY r.resource != 'socket', r.ordinal",
            )
            .sql()?;
        let found = collect(statement.query_map(
            params![wanted.request, wanted.session, wanted.process],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        ))?;
        drop(statement);
        let sockets = found.iter().filter(|(_, kind)| kind == "socket").count();
        let ordinal = match (sockets, found.first()) {
            (1, Some((ordinal, _))) => *ordinal,
            (0, Some(_)) => {
                return Err(Error::bad(format!(
                    "Request {} is no WebSocket. List them with get_requests and type=socket",
                    wanted.request
                )));
            }
            (0, None) => {
                let behind = if self.is_caught_up() {
                    ""
                } else {
                    ". Indexing is still under way, so read again"
                };
                return Err(Error::new(
                    404,
                    format!("The session has no request {}{behind}", wanted.request),
                ));
            }
            _ => {
                return Err(Error::bad(format!(
                    "{sockets} processes have a WebSocket with request {}. Add process_id",
                    wanted.request
                )));
            }
        };
        let (row, state) = self.document_of(ordinal)?;
        let connection = self.connection(&state)?;
        let parts = match &connection {
            Some(connection) => store::parts(self.db(), connection, &self.stored_segments)?,
            None => Vec::new(),
        };
        let (indexed_to, store_end) = self.extent();
        Ok(Socket {
            row,
            connection,
            parts,
            recorder: store::recorder(self.db())?,
            marker: self.progress_marker(),
            epoch: self.position().map_or_else(String::new, |(epoch, _)| epoch),
            index: json!({"indexed_end": indexed_to.to_string(), "store_end": store_end.to_string(),
                "complete": self.is_caught_up()}),
        })
    }

    #[cfg(test)]
    pub(crate) fn connection_facts(&mut self) -> Result<store::Facts> {
        self.settle_marks()?;
        store::facts(self.db(), &self.stored_segments)
    }

    /// Adds to each match a search found in a message log the request of its
    /// connection, which is what the reads of its messages take.
    pub(crate) fn name_connections(&mut self, matches: &mut [Value]) -> Result<()> {
        self.read()?;
        let number = |value: &Value| value.as_str().and_then(|text| text.parse().ok());
        for found in matches.iter_mut().filter(|m| m["websocket"].is_object()) {
            let owner = match (number(&found["session_id"]), number(&found["artifact_id"])) {
                (Some(session), Some(artifact)) => store::owner(self.db(), session, artifact)?,
                _ => None,
            };
            found["websocket"]["process_id"] = json!(owner.map(|key| key.process));
            found["websocket"]["request_id"] = json!(owner.map(|key| key.request.to_string()));
        }
        Ok(())
    }

    fn document_of(&self, ordinal: i64) -> Result<(Value, Row)> {
        let db = self.db();
        let row = load(db, ordinal)?;
        let view = view(&row);
        let (transfer, decoded) = sizes(&row);
        let tabs = row_tabs(db, &row)?;
        let member = |member: &Member| {
            json!({"session_id": member.session, "process_id": member.process,
            "request_id": member.request, "records": member.records})
        };
        let set: Option<(i64, i64)> = match &row.tab_set {
            Some(key) => db
                .prepare_cached(
                    "SELECT total, (SELECT COUNT(*) FROM set_tabs s WHERE s.set_key = t.key)
                     FROM tab_sets t WHERE t.key = ?1",
                )
                .sql()?
                .query_row([key], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()
                .sql()?,
            None => None,
        };
        let mut document = json!({
            "id": row.id, "ordinal": ordinal, "method": row.method, "path": view.path,
            "target_kind": view.target_kind, "host": view.host, "target": view.target,
            "url_truncated": view.url_truncated, "target_length": view.target_length,
            "target_malformed": view.target_malformed, "status": view.status,
            "failed": outcome(&row).0, "interrupted": outcome(&row).1,
            "time": duration(&row).map_or_else(|| "pending".to_owned(), milliseconds),
            "duration_ns": duration(&row).map(|d| d.to_string()),
            "type": row.resource, "tab_id": row.tab.to_string(), "operation": row.operation,
            "tab_ids": tabs.iter().map(u64::to_string).collect::<Vec<_>>(),
            "tab_link": (row.tab_link.0 != 0).then(|| {
                json!({"kind": row.tab_link.0, "count": row.tab_link.1,
                    "complete": set.is_some_and(|(total, tabs)| tabs == total)})
            }),
            "first_time_ns": row.first_ns.to_string(), "last_time_ns": row.last_ns.to_string(),
            "domain": view.domain,
            "root": root(&row).map(|root| json!({"session_id": root.session, "process_id": root.process,
                "sequence_number": root.sequence, "request_id": root.request})),
            "members": row.members.iter().map(member).collect::<Vec<_>>(),
            "first_offset": row.first_offset.to_string(), "end_offset": row.end_offset.to_string(),
            "records": row.records,
            "transfer_size": transfer, "resource_size": decoded,
            "from_cache": row.cache, "from_service_worker": row.worker_served,
            "shields": row.shields,
            "mime_type": row.mime, "protocol": row.protocol.as_deref().filter(|name| *name != NO_ALPN),
            "response_time_ns": row.response_ns.map(|time| time.to_string()),
            "error_code": outcome(&row).3, "loader_observed": row.loader, "initiator": initiator(&row),
            "main_frame": main_frame(&row), "browser_internal": view.internal,
        });
        document["blocked_reason"] = json!(row.blocked);
        document["unfollowed_redirect"] = redirects::document(&row);
        document["headers_lost"] = json!(
            lost(&row)
                .named()
                .map(|(part, reason)| json!({"part": part, "reason": reason}))
                .collect::<Vec<_>>()
        );
        document["extension_id"] = json!(row.extension);
        document["watch"] = json!(row.watch.as_ref().map(|watch| json!({
            "session_id": watch.session, "process_id": watch.process,
            "sequence_number": watch.sequence, "frame_id": watch.frame,
            "rule": watch.rule, "method_matched": watch.method_matched})));
        document["memory_cache"] = json!(row.memory_cache);
        document["static_data"] = json!(row.static_data);
        document["race_network"] = json!(row.worker_answer.is_some() && row.browser);
        document["end_lost"] = json!(row.end_lost);
        document["response_body"] = body_document(&row);
        document["socket"] = self.socket(&row)?;
        // The reused response's own row, when this session recorded it.
        document["memory_cache_source"] = match &row.memory_cache_source {
            None => Value::Null,
            Some(id) => {
                let source = load_id(db, id)?;
                let reason = match &source {
                    None => Some("not_recorded"),
                    Some(source) => source_mismatch(&row, source),
                };
                let shown = source.as_ref().filter(|_| reason.is_none());
                json!({"id": id, "found": shown.is_some(), "reason": reason,
                    "response_body": shown.map(body_document),
                    "method": shown.map(|row| row.method.clone()), "path": shown.map(|row| row.path.clone()),
                    "type": shown.map(|row| row.resource.clone()), "mime_type": shown.and_then(|row| row.mime.clone())})
            }
        };
        let named = |row: &Row| {
            let view = super::view::view(row);
            json!({"id": row.id, "method": view.method, "path": view.path, "status": view.status})
        };
        // The request a CORS preflight was sent for, null until the index holds
        // it, and the preflights that were sent for this row.
        document["preflight_for"] = json!(asking_row(db, &row)?.as_ref().map(named));
        document["preflights"] = json!(preflights(db, &row)?.iter().map(named).collect::<Vec<_>>());
        let owned = row.extension.is_some() || !tabs.is_empty();
        document["tab_reason"] = json!((!owned).then(|| {
            crate::request_tabs::unresolved_reason(
                row.renderer_start
                    .map(|(kind, frame)| (u64::from(kind), frame)),
                row.browser_start.map(u64::from),
            )
        }));
        // Raw; the get_requests handler replaces it with the frame's resolution.
        document["initiator_frame"] = match &row.stack_frame {
            None => Value::Null,
            Some((session, process, isolate, frame)) => {
                let script = u32::from_le_bytes(frame[4..8].try_into().unwrap());
                let identity: Option<String> = db
                    .prepare_cached(
                        "SELECT payload FROM identities
                         WHERE session = ?1 AND process = ?2 AND isolate = ?3 AND script = ?4",
                    )
                    .sql()?
                    .query_row(
                        params![session, process, index_db::key(*isolate), script],
                        |row| row.get(0),
                    )
                    .optional()
                    .sql()?;
                json!({"session_id": session, "process_id": process, "isolate_key": isolate.to_string(),
                    "thread": row.stack_thread, "frame": hex::encode(frame), "identity": identity})
            }
        };
        Ok((document, row))
    }

    /// Owners and domains of the first `through` rows, and how many failed.
    pub(super) fn facets(&mut self, query: &RequestQuery, through: usize) -> Result<(Value, i64)> {
        let key = format!("{through}:{:?}", query.tab);
        if let Some((cached, generation, facets)) = &self.facets
            && *cached == key
            && *generation == self.generation
        {
            return Ok(facets.clone());
        }
        let db = self.db();
        let limit = i64::try_from(through).unwrap_or(i64::MAX);
        // Tab ids, `extension:<id>` and `0` for rows with no owner, each with
        // its first TAB_DOMAINS domains in capture order and one more to tell
        // whether there are others.
        let mut statement = db
            .prepare_cached(
                "WITH owned(owner, ordinal, first_ns, domain) AS (
                    SELECT CAST(r.tab AS TEXT), r.ordinal, r.first_ns, r.domain FROM rows r
                     WHERE r.ordinal < ?1 AND r.tab != 0
                    UNION
                    SELECT CAST(s.tab AS TEXT), r.ordinal, r.first_ns, r.domain
                      FROM rows r JOIN set_tabs s ON s.set_key = r.tab_set WHERE r.ordinal < ?1
                    UNION ALL
                    SELECT 'extension:' || r.extension, r.ordinal, r.first_ns, r.domain FROM rows r
                     WHERE r.ordinal < ?1 AND r.extension IS NOT NULL
                    UNION ALL
                    SELECT '0', r.ordinal, r.first_ns, r.domain FROM rows r
                     WHERE r.ordinal < ?1 AND r.tab = 0 AND r.extension IS NULL
                       AND NOT EXISTS (SELECT 1 FROM set_tabs s WHERE s.set_key = r.tab_set))
                 SELECT owner, domain, place, count, first FROM (
                    SELECT owner, domain,
                        ROW_NUMBER() OVER (PARTITION BY owner ORDER BY MIN(ordinal)) AS place,
                        SUM(COUNT(*)) OVER (PARTITION BY owner) AS count,
                        MIN(MIN(first_ns)) OVER (PARTITION BY owner) AS first
                    FROM owned GROUP BY owner, domain)
                 WHERE place <= ?2 ORDER BY owner, place",
            )
            .sql()?;
        let listed = collect(
            statement.query_map(params![limit, TAB_DOMAINS as i64 + 1], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            }),
        )?;
        drop(statement);
        let mut tabs: Vec<(String, i64, i64, Vec<String>, bool)> = Vec::new();
        for (owner, domain, place, count, first) in listed {
            if tabs.last().is_none_or(|tab| tab.0 != owner) {
                tabs.push((owner, count, first, Vec::new(), false));
            }
            let tab = tabs.last_mut().unwrap();
            if place as usize <= TAB_DOMAINS {
                tab.3.push(domain);
            } else {
                tab.4 = true;
            }
        }
        tabs.sort_by_key(|(tab, _, first, _, _)| {
            (
                tab == "0",
                *first,
                tab.parse::<u64>().unwrap_or(u64::MAX),
                tab.clone(),
            )
        });
        // Each tab's newest document names the page it shows, so tabs of one
        // host can be told apart.
        let mut statement = db
            .prepare_cached(
                "SELECT owner, ordinal FROM (
                    SELECT CAST(tab AS TEXT) AS owner, ordinal,
                        ROW_NUMBER() OVER (PARTITION BY tab ORDER BY first_ns DESC, ordinal DESC) AS place
                    FROM rows WHERE main_frame = 1 AND tab != 0 AND ordinal < ?1)
                 WHERE place = 1",
            )
            .sql()?;
        let documents = collect(statement.query_map([limit], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        }))?;
        drop(statement);
        let mut pages = HashMap::with_capacity(documents.len());
        for (owner, ordinal) in documents {
            pages.insert(owner, view(&load(db, ordinal)?).path);
        }
        let mut scope = Condition {
            sql: "r.ordinal < ?".into(),
            values: vec![SqlValue::Integer(limit)],
        };
        if let Some(tab) = &query.tab {
            scope.tab(tab);
        }
        let mut statement = db
            .prepare(&format!(
                "SELECT r.domain, COUNT(*) FROM rows r WHERE {} GROUP BY r.domain ORDER BY r.domain",
                scope.sql
            ))
            .sql()?;
        let domains = collect(statement.query_map(params_from_iter(&scope.values), |row| {
            Ok(json!({"domain": row.get::<_, String>(0)?, "count": row.get::<_, i64>(1)?}))
        }))?;
        drop(statement);
        let failed: i64 = db
            .prepare_cached("SELECT COUNT(*) FROM rows WHERE ordinal < ?1 AND failed = 1")
            .sql()?
            .query_row([limit], |row| row.get(0))
            .sql()?;
        let facets = (
            json!({
                "tabs": tabs.iter().map(|(tab, count, first, domains, more)| json!({"tab_id": tab,
                    "count": count, "first_time_ns": first.to_string(), "domains": domains,
                    "domains_truncated": more, "page": pages.get(tab)}))
                    .collect::<Vec<_>>(),
                "domains": domains,
            }),
            failed,
        );
        self.facets = Some((key, self.generation, facets.clone()));
        Ok(facets)
    }

    /// Every row `query` selects, in its order with no page bound, as the
    /// ordinals an export reads in batches; and the index state they are from.
    pub fn export_rows(&mut self, query: &RequestQuery) -> Result<(Vec<i64>, Value)> {
        self.read()?;
        self.settle_marks()?;
        let position = self.position.clone().expect("a refreshed index");
        let through = query.through.unwrap_or(self.total).min(self.total);
        let ordinals = if query.rows.is_empty() {
            self.select(query, through)?;
            collect(
                self.db()
                    .prepare_cached("SELECT ordinal FROM temp.selection ORDER BY position")
                    .sql()?
                    .query_map([], |row| row.get::<_, i64>(0)),
            )?
        } else {
            let mut statement = self
                .db()
                .prepare_cached("SELECT ordinal FROM rows WHERE id = ?1")
                .sql()?;
            let mut ordinals = Vec::with_capacity(query.rows.len());
            for id in &query.rows {
                let ordinal: Option<i64> = statement
                    .query_row([id], |row| row.get(0))
                    .optional()
                    .sql()?;
                ordinals.push(
                    ordinal
                        .ok_or_else(|| Error::new(404, format!("No request row has ID {id}")))?,
                );
            }
            ordinals
        };
        let index = json!({
            "epoch": position.epoch, "indexed_end": position.indexed_to.to_string(),
            "store_end": position.file_end.to_string(), "complete": self.is_caught_up(),
            "malformed_records": self.malformed_records(&position), "through": through,
            "websockets_recorded": store::recorder(self.db())?.is_some(),
        });
        Ok((ordinals, index))
    }

    /// An error once the rows are no longer those of `epoch`, which `export_rows`
    /// named: the same number is another row of a store that was cleared.
    fn still(&self, epoch: &str) -> Result<()> {
        match &self.position {
            Some(position) if position.epoch == epoch => Ok(()),
            _ => Err(store_changed()),
        }
    }

    /// The root request of each of these rows that has one, with the answer a
    /// service worker gave it, and the bytes the records of each are in.
    pub fn export_requests(&self, epoch: &str, ordinals: &[i64]) -> Result<Vec<RequestBytes>> {
        self.still(epoch)?;
        let mut requests = Vec::with_capacity(ordinals.len());
        for ordinal in ordinals {
            let row = load(self.db(), *ordinal)?;
            let Some(root) = root(&row) else { continue };
            let answers = row
                .members
                .iter()
                .filter(|member| member.answers_as_worker());
            let ids = std::iter::once((&root.session, &root.request))
                .chain(answers.map(|member| (&member.session, &member.request)));
            requests.extend(ids.filter_map(|(session, request)| {
                Some(RequestBytes {
                    session: unsigned_text(session)?,
                    request: unsigned_text(request)?,
                    first: row.first_offset,
                    end: row.end_offset,
                })
            }));
        }
        Ok(requests)
    }

    /// The `get_requests` documents of these rows, read as they are now.
    pub fn export_documents(&self, epoch: &str, ordinals: &[i64]) -> Result<Vec<Value>> {
        self.still(epoch)?;
        ordinals
            .iter()
            .map(|ordinal| {
                let (mut document, row) = self.document_of(*ordinal)?;
                document["scheme"] = json!(scheme_name(row.scheme_class));
                Ok(document)
            })
            .collect()
    }
}
