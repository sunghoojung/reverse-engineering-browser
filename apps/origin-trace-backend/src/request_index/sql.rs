//! The index's SQLite side: its schema, row loads, the condition and order a
//! query compiles to, and the functions its connections register.
use super::{
    NO_ALPN, Row, TIMELINE_BUCKETS, clamp,
    query::{RequestQuery, TabScope, glob},
};
use crate::{
    error::Result,
    index_db::{self, SqlResult},
};
use rusqlite::{Connection, OptionalExtension, params, types::Value as SqlValue};

/// One row per request: the columns queries filter, sort and count by,
/// derived from its folded state at each write. The state itself is in
/// `states`, so a query that scans every row reads only these. Times and
/// offsets are below 2^63 (`clamp`); tab IDs keep their bits (`index_db::key`).
pub(super) const SCHEMA: &str = concat!(
    "
CREATE TABLE IF NOT EXISTS rows(
    ordinal INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    first_ns INTEGER NOT NULL,
    last_ns INTEGER NOT NULL,
    tab INTEGER NOT NULL,
    tab_set TEXT,
    extension TEXT,
    resource TEXT NOT NULL,
    failed INTEGER NOT NULL,
    internal INTEGER NOT NULL,
    main_frame INTEGER NOT NULL,
    domain TEXT NOT NULL,
    domain_lower TEXT NOT NULL,
    host_lower TEXT NOT NULL,
    site TEXT,
    haystack TEXT NOT NULL,
    method TEXT NOT NULL,
    status_code INTEGER,
    transfer INTEGER,
    decoded INTEGER,
    mime TEXT,
    protocol TEXT,
    name TEXT NOT NULL,
    name_fold TEXT NOT NULL,
    type_label TEXT NOT NULL,
    initiator_label TEXT,
    duration_us INTEGER,
    root_session TEXT,
    root_process INTEGER,
    root_sequence TEXT,
    body_case TEXT NOT NULL,
    body_withheld INTEGER NOT NULL,
    body_earlier INTEGER NOT NULL,
    first_offset INTEGER NOT NULL,
    end_offset INTEGER NOT NULL,
    loader INTEGER NOT NULL,
    start_request TEXT,
    cookie_lists INTEGER NOT NULL,
    -- What of its headers and cookies was lost, and why (`lost_headers::Lost`).
    lost INTEGER NOT NULL);
-- Each row's folded state as JSON (`encode`).
CREATE TABLE IF NOT EXISTS states(ordinal INTEGER PRIMARY KEY, data BLOB NOT NULL);
-- Third-party rows compare their site with their tab's latest document.
CREATE INDEX IF NOT EXISTS rows_documents ON rows(tab, first_ns, ordinal)
    WHERE main_frame = 1 AND tab != 0;
-- A CORS preflight names the request_started of the request it was sent for:
-- the row that has it, as its first or as a later one, and the preflights
-- that name one.
CREATE INDEX IF NOT EXISTS rows_starts ON rows(root_session, root_process, root_sequence)
    WHERE start_request IS NOT NULL;
CREATE TABLE IF NOT EXISTS later_starts(
    session TEXT NOT NULL,
    process INTEGER NOT NULL,
    sequence TEXT NOT NULL,
    ordinal INTEGER NOT NULL,
    PRIMARY KEY (session, process, sequence)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS preflights(
    session TEXT NOT NULL,
    process INTEGER NOT NULL,
    sequence TEXT NOT NULL,
    ordinal INTEGER NOT NULL,
    PRIMARY KEY (session, process, sequence, ordinal)) WITHOUT ROWID;
-- The requests of a session with a cookie list that has no record (1) or may
-- still come (2), which the provenance of a cookie counts.
CREATE INDEX IF NOT EXISTS rows_cookie_lists ON rows(root_session, cookie_lists)
    WHERE cookie_lists != 0;
-- The session summary counts every row's body case from this compact index,
-- without reading the rows or sorting them.
CREATE INDEX IF NOT EXISTS rows_body_cases ON rows(body_case, body_withheld, body_earlier);
-- The rows each (session, process, request) member belongs to.
CREATE TABLE IF NOT EXISTS members(
    request TEXT NOT NULL,
    session TEXT NOT NULL,
    process INTEGER NOT NULL,
    ordinal INTEGER NOT NULL,
    PRIMARY KEY (request, session, process, ordinal)) WITHOUT ROWID;
-- Browser request keys to the row id a renderer record gave them.
CREATE TABLE IF NOT EXISTS keys(key TEXT PRIMARY KEY, id TEXT NOT NULL) WITHOUT ROWID;
-- Worker tab sets (protocol/native-network-v3.md `tab_set`): each set's total
-- and the tabs of its parts seen so far.
CREATE TABLE IF NOT EXISTS tab_sets(key TEXT PRIMARY KEY, total INTEGER NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS set_tabs(
    set_key TEXT NOT NULL,
    tab INTEGER NOT NULL,
    PRIMARY KEY (set_key, tab)) WITHOUT ROWID;
-- The newest `script_identity` payload of each script, for the Initiator
-- column's innermost frame.
CREATE TABLE IF NOT EXISTS identities(
    session TEXT NOT NULL,
    process INTEGER NOT NULL,
    isolate INTEGER NOT NULL,
    script INTEGER NOT NULL,
    payload TEXT NOT NULL,
    PRIMARY KEY (session, process, isolate, script)) WITHOUT ROWID;
-- Each session's `script_cookie` records by byte range: a cookie spans the
-- session, so provenance reads its script calls wherever they sit.
CREATE TABLE IF NOT EXISTS script_cookies(
    session TEXT NOT NULL,
    start INTEGER NOT NULL,
    end INTEGER NOT NULL,
    PRIMARY KEY (session, start)) WITHOUT ROWID;
-- Each session's `cookie_list` records of an indexed request by byte range,
-- for the same reason: provenance reads every list that set or sent a name.
CREATE TABLE IF NOT EXISTS cookie_lists(
    session TEXT NOT NULL,
    start INTEGER NOT NULL,
    end INTEGER NOT NULL,
    PRIMARY KEY (session, start)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS counts(id INTEGER PRIMARY KEY CHECK (id = 0), malformed INTEGER NOT NULL);
INSERT OR IGNORE INTO counts VALUES (0, 0);
",
    include_str!("../websocket/schema.sql")
);

fn decode(connection: &Connection, data: &[u8]) -> Result<Row> {
    serde_json::from_slice(data).map_err(|_| index_db::distrust(connection))
}

pub(super) fn load(connection: &Connection, ordinal: i64) -> Result<Row> {
    let data: Vec<u8> = connection
        .prepare_cached("SELECT data FROM states WHERE ordinal = ?1")
        .sql()?
        .query_row([ordinal], |row| row.get(0))
        .sql()?;
    decode(connection, &data)
}

pub(super) fn load_id(connection: &Connection, id: &str) -> Result<Option<Row>> {
    let data: Option<Vec<u8>> = connection
        .prepare_cached(
            "SELECT s.data FROM rows r JOIN states s ON s.ordinal = r.ordinal WHERE r.id = ?1",
        )
        .sql()?
        .query_row([id], |row| row.get(0))
        .optional()
        .sql()?;
    data.map(|data| decode(connection, &data)).transpose()
}

/// The row's own tab and its linked set's tabs; empty is a capture error.
pub(super) fn row_tabs(connection: &Connection, row: &Row) -> Result<Vec<u64>> {
    let mut tabs = match &row.tab_set {
        Some(key) => connection
            .prepare_cached("SELECT tab FROM set_tabs WHERE set_key = ?1 ORDER BY tab")
            .sql()?
            .query_map([key], |row| row.get::<_, i64>(0))
            .sql()?
            .map(|tab| tab.map(|tab| tab as u64))
            .collect::<rusqlite::Result<Vec<_>>>()
            .sql()?,
        None => Vec::new(),
    };
    if row.tab != 0 && !tabs.contains(&row.tab) {
        tabs.push(row.tab);
        tabs.sort_unstable();
    }
    Ok(tabs)
}

/// The row a CORS preflight was sent for, once the index holds it.
pub(super) fn asking_row(connection: &Connection, row: &Row) -> Result<Option<Row>> {
    let Some((session, process, sequence)) = &row.preflight_of else {
        return Ok(None);
    };
    let ordinal: Option<i64> = connection
        .prepare_cached(
            "SELECT ordinal FROM rows WHERE start_request IS NOT NULL
             AND root_session = ?1 AND root_process = ?2 AND root_sequence = ?3
             UNION ALL
             SELECT ordinal FROM later_starts
             WHERE session = ?1 AND process = ?2 AND sequence = ?3",
        )
        .sql()?
        .query_row(params![session, process, sequence], |row| row.get(0))
        .optional()
        .sql()?;
    ordinal.map(|ordinal| load(connection, ordinal)).transpose()
}

/// The CORS preflights sent for a row, one for each hop that needed one.
pub(super) fn preflights(connection: &Connection, row: &Row) -> Result<Vec<Row>> {
    let mut ordinals = Vec::new();
    for start in row.roots[0].iter().chain(&row.later_starts) {
        ordinals.extend(collect(
            connection
                .prepare_cached(
                    "SELECT ordinal FROM preflights
                     WHERE session = ?1 AND process = ?2 AND sequence = ?3",
                )
                .sql()?
                .query_map(
                    params![start.session, start.process, start.sequence],
                    |row| row.get::<_, i64>(0),
                ),
        )?);
    }
    ordinals.sort_unstable();
    ordinals
        .into_iter()
        .map(|ordinal| load(connection, ordinal))
        .collect()
}

/// A query's condition over `rows r`, with its parameters in the order the
/// SQL names them.
pub(super) struct Condition {
    pub(super) sql: String,
    pub(super) values: Vec<SqlValue>,
}
impl Condition {
    fn and(&mut self, sql: &str, values: impl IntoIterator<Item = SqlValue>) {
        self.sql.push_str(" AND ");
        self.sql.push_str(sql);
        self.values.extend(values);
    }

    /// Tab 0 selects the rows with no tab and no extension.
    pub(super) fn tab(&mut self, scope: &TabScope) {
        match scope {
            TabScope::Extension(id) => self.and("r.extension = ?", [SqlValue::Text(id.clone())]),
            TabScope::Tab(0) => self.and(
                "r.tab = 0 AND r.extension IS NULL
                 AND NOT EXISTS (SELECT 1 FROM set_tabs s WHERE s.set_key = r.tab_set)",
                [],
            ),
            TabScope::Tab(tab) => self.and(
                "(r.tab = ? OR EXISTS (SELECT 1 FROM set_tabs s WHERE s.set_key = r.tab_set AND s.tab = ?))",
                [SqlValue::Integer(index_db::key(*tab)), SqlValue::Integer(index_db::key(*tab))],
            ),
        }
    }
}

/// Rows of the first `through` whose site differs from their tab's latest
/// top-level document at their start.
const THIRD_PARTY: &str = "COALESCE(r.site != (SELECT d.site FROM rows d
    WHERE d.main_frame = 1 AND d.tab != 0 AND d.tab = r.tab AND d.ordinal < ?
      AND (d.first_ns, d.ordinal) <= (r.first_ns, r.ordinal)
    ORDER BY d.first_ns DESC, d.ordinal DESC LIMIT 1), 0) = 1";

/// Every filter except the time range and the browser-internal switch.
pub(super) fn matching(query: &RequestQuery, through: usize) -> Condition {
    let through = SqlValue::Integer(i64::try_from(through).unwrap_or(i64::MAX));
    let mut condition = Condition {
        sql: "r.ordinal < ?".into(),
        values: vec![through.clone()],
    };
    if let Some(tab) = &query.tab {
        condition.tab(tab);
    }
    if let Some(domain) = &query.domain {
        condition.and("r.domain = ?", [SqlValue::Text(domain.clone())]);
    }
    if let Some(kind) = query.kind {
        condition.and("r.resource = ?", [SqlValue::Text(kind.into())]);
    }
    if query.failed {
        condition.and("r.failed = 1", []);
    }
    if query.third_party {
        condition.and(THIRD_PARTY, [through]);
    }
    let filter = &query.filter;
    if !filter.active() {
        return condition;
    }
    let (mut found, mut values) = (Vec::new(), Vec::new());
    if !filter.text.is_empty() {
        let mut text = "instr(r.haystack, ?) > 0".to_owned();
        values.push(SqlValue::Text(filter.text.clone()));
        if !query.named.is_empty() {
            text.push_str(&format!(
                " OR (r.root_session, r.root_process, r.root_sequence) IN (VALUES {})",
                vec!["(?, ?, ?)"; query.named.len()].join(", ")
            ));
            for (session, process, sequence) in &query.named {
                values.extend([
                    SqlValue::Text(session.clone()),
                    SqlValue::Integer(i64::from(*process)),
                    SqlValue::Text(sequence.clone()),
                ]);
            }
        }
        found.push(format!("({text})"));
    }
    for exclude in &filter.exclude {
        found.push("instr(r.haystack, ?) = 0".into());
        values.push(SqlValue::Text(exclude.clone()));
    }
    for token in &filter.tokens {
        let value = SqlValue::Text(token.value.clone());
        let test = match token.key {
            "domain" => {
                values.extend([value.clone(), value]);
                "(reb_glob(?, r.domain_lower) OR reb_glob(?, r.host_lower))"
            }
            "method" => {
                values.push(value);
                "lower(r.method) = ?"
            }
            "status-code" => {
                values.push(SqlValue::Integer(token.value.parse().unwrap_or(-1)));
                "r.status_code = ?"
            }
            "larger-than" => {
                values.push(SqlValue::Integer(clamp(token.bytes)));
                "r.transfer > ?"
            }
            _ => {
                values.push(value);
                "r.mime = ?"
            }
        };
        found.push(format!(
            "COALESCE({test}, 0) = {}",
            if token.negated { 0 } else { 1 }
        ));
    }
    let expected = if query.invert { 0 } else { 1 };
    condition.and(
        &format!("COALESCE({}, 0) = {expected}", found.join(" AND ")),
        values,
    );
    condition
}

/// Nulls last in either direction, then capture order; text compares
/// case-folded first, then exactly, by code point: `trafficTextOrder` of the
/// page is the same order.
pub(super) fn order(sort: &str, descending: bool) -> String {
    let direction = if descending { "DESC" } else { "ASC" };
    let numeric = |column: &str| format!("{column} IS NULL, {column} {direction}, r.ordinal");
    let text = |column: &str, folded: &str| {
        format!("{column} IS NULL, {folded} {direction}, {column} {direction}, r.ordinal")
    };
    match sort {
        "capture" => format!("r.ordinal {direction}"),
        // Traffic compares the displayed microseconds.
        "time" => numeric("r.duration_us"),
        "status" => numeric("r.status_code"),
        "size" => numeric("r.transfer"),
        "start" => numeric("r.first_ns"),
        "name" => text("r.name", "r.name_fold"),
        // These labels are ASCII, which SQL's lower() folds as Rust does.
        "type" => text("r.type_label", "lower(r.type_label)"),
        "initiator" => text("r.initiator_label", "lower(r.initiator_label)"),
        // A row whose answer names no protocol sorts with those that have none.
        "protocol" => text(
            &format!("NULLIF(r.protocol, '{NO_ALPN}')"),
            &format!("lower(NULLIF(r.protocol, '{NO_ALPN}'))"),
        ),
        _ => text("r.method", "lower(r.method)"),
    }
}

/// SQL functions the queries use, on every connection that answers them.
pub(super) fn register(connection: &Connection) -> rusqlite::Result<()> {
    use rusqlite::functions::FunctionFlags;
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    connection.create_scalar_function("reb_glob", 2, flags, |context| {
        Ok(glob(
            context.get_raw(0).as_str()?,
            context.get_raw(1).as_str()?,
        ))
    })?;
    // The timeline bucket of a start between `first` and `last`.
    connection.create_scalar_function("reb_bucket", 3, flags, |context| {
        let (at, first, last) = (
            i128::from(context.get::<i64>(0)?),
            i128::from(context.get::<i64>(1)?),
            i128::from(context.get::<i64>(2)?),
        );
        let span = (last - first) as u128 + 1;
        Ok(((at - first) as u128 * TIMELINE_BUCKETS as u128 / span) as i64)
    })?;
    Ok(())
}

pub(super) fn collect<T, F>(rows: rusqlite::Result<rusqlite::MappedRows<'_, F>>) -> Result<Vec<T>>
where
    F: FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
{
    rows.sql()?.collect::<rusqlite::Result<Vec<_>>>().sql()
}
