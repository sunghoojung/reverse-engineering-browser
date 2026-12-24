//! Session-wide request index for Traffic; contract in protocol/request-index-v2.md.
//!
//! Rows live in a SQLite index beside the event store (`index_db`), one per
//! request of the whole session, so Traffic filters, sorts and pages a session
//! of any length with the database's bounded page cache in memory. Each row
//! keeps its folded state as JSON beside the columns its queries filter, sort
//! and count by; a query's ordered rows sit in a temporary table that the next
//! page reads instead of sorting again.
use crate::{
    error::Result,
    event_query::RecordRange,
    index_db::{self, Indexed, Position, SqlResult},
    request_cookies::RequestsWithoutLists,
    websocket::store,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

mod batch;
mod fold;
mod lost_headers;
mod query;
mod records;
mod redirects;
mod selection;
mod shared;
mod sql;
#[cfg(test)]
mod tests;
mod view;

pub use query::RequestQuery;
pub(crate) use records::{
    UNKNOWN_SCHEME, decode_target, network_target, response_metadata, reuse_host, scheme_name,
    spelled_scheme,
};
pub(crate) use selection::{Socket, SocketQuery};
pub use shared::SharedIndex;
pub(crate) use view::{reuse_host_differs, site};

use batch::Batch;
use lost_headers::{HeaderFacts, Lists};
use query::TabScope;
use redirects::Redirects;
use sql::{SCHEMA, collect, register};

pub const SIDECAR_SUFFIX: &str = ".requests-v2";
/// Version 1 kept at most 131,072 rows in one JSON file; version 2 removes it.
const LEGACY_SUFFIX: &str = ".requests-v1";
const FORMAT: &str = "reb-request-index-v2";
/// The index's row layout; an index of another layout is rebuilt from byte 0.
const LAYOUT: &str = "reb-request-index-v2/13";
const RECORD_BYTES: usize = 4096;
/// How long a read folds new records before it answers from what is indexed.
/// The backend's indexer folds the rest in the background, so a long store
/// answers with partial coverage while it is first indexed.
const READ_FOLD: Duration = Duration::from_millis(200);
/// One background fold: a read waits for the index at most this long.
pub const FOLD_SLICE: Duration = Duration::from_millis(250);
/// Rows a fold holds before writing them back (`Batch`).
const HELD_ROWS: usize = 4096;
/// Row ids and request keys a fold remembers between write-backs.
const HELD_KEYS: usize = 65_536;
const DEFAULT_PAGE: usize = 100;
const MAX_PAGE: usize = 500;
/// The browser numbers the answers of service workers from here up, far past
/// every other request ID and below 2^53.
pub(crate) const FIRST_WORKER_ANSWER: u64 = 0b11 << 51;
/// What Chromium names a connection that negotiated no protocol, as plain HTTP
/// does. The record keeps it; a row answers null, as it does for no protocol.
const NO_ALPN: &str = "unknown";
/// Domains a tab facet previews; the domain facet of that tab lists them all.
const TAB_DOMAINS: usize = 8;
const MAX_NAMED: usize = 64;
const MAX_LOCATE: usize = 4;
const MAX_TEXT: usize = 512;
const TIMELINE_BUCKETS: usize = 120;
/// A list of WebSockets from a session that did not look for any.
const NO_RECORDER: &str = "This browser did not record WebSocket connections, so none listed does not mean that no page opened one.";
/// `script_identity` payloads of one renderer, keyed by isolate key and script
/// ID: script IDs are unique only within one isolate.
pub type IdentityPayloads = HashMap<(u64, u32), String>;
const UNIDENTIFIED: &str = "Unidentified network event";
/// Records that belong to a row without changing its lifecycle; a selected
/// row reads them back by member (protocol/native-network-v2.md and v3).
const CHILD_TYPES: [&str; 14] = [
    "request_target",
    "request_body",
    "response_body",
    "request_headers",
    "response_headers",
    "cookie_list",
    "request_initiator_stack",
    "request_tab_link",
    "navigation_initiator_link",
    "request_extension_link",
    "request_watch_match",
    "websocket_opened",
    "websocket_messages",
    "websocket_closed",
];

const TYPES: [(&str, &str); 10] = [
    ("xhr", "Fetch/XHR"),
    ("doc", "Document"),
    ("css", "CSS"),
    ("js", "Script"),
    ("font", "Font"),
    ("img", "Image"),
    ("media", "Media"),
    ("socket", "WebSocket"),
    ("wasm", "Wasm"),
    ("other", "Other"),
];

#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct Root {
    session: String,
    process: u32,
    sequence: String,
    request: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct Member {
    session: String,
    process: u32,
    request: String,
    records: u64,
}
impl Member {
    /// Whether its records are the answer a service worker gave.
    fn answers_as_worker(&self) -> bool {
        let number = self.request.parse::<u64>();
        number.is_ok_and(|number| number > FIRST_WORKER_ANSWER)
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Target {
    pub(crate) scheme: Option<String>,
    pub(crate) port: u16,
    pub(crate) length: u32,
    pub(crate) text: String,
}
/// A `response_body` child (protocol/native-network-v3.md), decoded as
/// `decodeResponseBodyRecord` does.
#[derive(Clone, Serialize, Deserialize)]
struct BodyRecord {
    state: u8,
    flags: u8,
    body_length: u64,
    captured: u64,
    partial_index: u16,
    artifact: String,
    sha256: Option<String>,
}
/// The newest `response_body` child of one lifecycle record: its parent, its
/// own sequence and time, and the record (`None` is malformed).
#[derive(Clone, Serialize, Deserialize)]
struct BodyChild {
    parent: (String, u32, u64),
    sequence: u64,
    time: u64,
    record: Option<BodyRecord>,
    /// The newest partial record of the same parent that names retained
    /// bytes: its sequence, time and record. A later refusal does not remove
    /// the snapshot the receiver holds.
    #[serde(default)]
    snapshot: Option<(u64, u64, BodyRecord)>,
}
/// The first `request_watch_match` of a row: the record, and its rule slot
/// and method flag as the debugger decoder reads them, or None for a record
/// the core refuses (protocol/native-debugger-observation-v1.md).
#[derive(Clone, Serialize, Deserialize)]
struct Watch {
    session: String,
    process: u32,
    sequence: String,
    frame: String,
    rule: Option<u64>,
    method_matched: Option<bool>,
}
/// First `request_target` child of a lifecycle record; `None` is malformed.
#[derive(Clone, Serialize, Deserialize)]
struct Child {
    parent: (String, u32, String),
    target: Option<Target>,
}

/// What the page received of a request a service worker handled, as the
/// renderer's completion says it (protocol/native-network-v3.md).
#[derive(Clone, Serialize, Deserialize)]
struct WorkerAnswer {
    failed: bool,
    code: i64,
    error: i64,
    /// It was a redirect, and nothing asked for its target.
    redirected: bool,
}

/// A request's folded state. It is stored without the fields that hold
/// their default (`encode`), which `#[serde(default)]` restores.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Row {
    id: String,
    path: String,
    method: String,
    code: i64,
    rank: u8,
    status_rank: u8,
    target_rank: u8,
    target_event: Option<(String, u32, String)>,
    children: Vec<Child>,
    resource: String,
    tab: u64,
    operation: String,
    first_ns: u64,
    last_ns: u64,
    failed: bool,
    interrupted: bool,
    /// request_started, request_initiated, then any record with a request ID.
    roots: [Option<Root>; 3],
    members: Vec<Member>,
    first_offset: u64,
    end_offset: u64,
    records: u64,
    /// The last terminal record's `encoded_data_length` and `decoded_body_length`;
    /// `view::sizes` says what the row knows of them.
    transfer: Option<i64>,
    decoded: Option<i64>,
    cache: bool,
    worker_served: bool,
    /// Shields refused the request (`blocked`) or answered it themselves
    /// (`replaced`); protocol/native-network-v3.md.
    shields: Option<String>,
    /// Why Blink refused the request before it reached the network.
    blocked: Option<String>,
    /// A `memory_cache_reuse` row (protocol/native-network-v3.md) and its
    /// static-data flag.
    memory_cache: bool,
    static_data: bool,
    /// The row a version 2 reuse names as the request whose response Blink reused.
    memory_cache_source: Option<String>,
    /// The newest `response_started`: its session, process and sequence.
    response: Option<(String, u32, u64)>,
    /// `response_body` children, the newest of each parent.
    bodies: Vec<BodyChild>,
    /// The row has a `request_redirected` record.
    redirected: bool,
    /// Where its loader is in the chain of redirects; None without one.
    redirects: Option<Redirects>,
    /// The target names only a scheme (`data:`); its child then gives the URL.
    scheme_only: bool,
    /// A renderer completion with from_service_worker.
    worker_answer: Option<WorkerAnswer>,
    /// `response` is what a service worker answered with.
    worker_response: bool,
    /// A record of the row carries a BrowserContext: the browser proxy saw it.
    browser: bool,
    /// A service_worker_end_lost gap names the row.
    end_lost: bool,
    mime: Option<String>,
    protocol: Option<String>,
    response_ns: Option<u64>,
    error: i64,
    /// Any lifecycle record other than the renderer's `request_initiated`.
    loader: bool,
    renderer: bool,
    worker_started: bool,
    main_frame: bool,
    /// Its loader was asked for a script, whatever the answer says it is.
    script: bool,
    /// The newest nonzero envelope scheme class (protocol/native-network-v3.md).
    scheme_class: u8,
    /// The renderer's request_initiator_stack state, or 0.
    stack_state: u8,
    /// A navigation_initiator_link names the renderer stack that started it.
    navigation_script: bool,
    stack_frame: Option<(String, u32, u64, [u8; 16])>,
    /// The thread a stack names from version 3 on: 1 document, 2-4 a worker; else 0.
    stack_thread: u8,
    /// Byte 96 of a version 4 stack with no script: what asked for the request.
    stack_starter: u8,
    /// The newest `request_tab_link`: its set key, kind and tab count.
    tab_set: Option<String>,
    tab_link: (u8, u32),
    /// The extension a `request_extension_link` names.
    extension: Option<String>,
    /// The request watch rule that matched the row's request, if one did.
    watch: Option<Watch>,
    /// The renderer `request_initiated`'s loader kind and whether it had a
    /// frame, and the browser `request_started`'s newest nonzero loader kind:
    /// why a row without an owner has none (`request_tabs::unresolved_reason`).
    renderer_start: Option<(u8, bool)>,
    browser_start: Option<u8>,
    /// A CORS preflight: the `request_started` of the request it was sent for.
    preflight_of: Option<(String, u32, String)>,
    /// Every `request_started` after the row's first, which a preflight can
    /// name as well.
    later_starts: Vec<Root>,
    /// What the browser recorded of the request's end (`Lifecycle::bits`).
    lifecycle: u8,
    /// Its header blocks and cookie lists; None in a metadata session.
    headers: Option<HeaderFacts>,
}

struct View {
    path: String,
    target_kind: &'static str,
    host: Option<String>,
    target: Option<String>,
    url_truncated: bool,
    target_length: Option<u32>,
    target_malformed: bool,
    status: Value,
    domain: String,
    haystack: String,
    name: String,
    method: String,
    internal: bool,
}

pub struct RequestIndex {
    store: PathBuf,
    /// The folder of the session's stored artifacts, which `with_artifacts` names.
    artifacts: Option<PathBuf>,
    /// The segments of WebSocket logs a failure mark names and the list of stored
    /// artifacts holds, as far as `settle_marks` asked for them.
    stored_segments: HashSet<u64>,
    index: Indexed,
    /// Answers for a store that does not exist yet, or no longer does.
    empty: Option<Connection>,
    empty_epoch: String,
    /// Where the index stood at the last refresh; None before the first.
    position: Option<Position>,
    /// [`READ_FOLD`]. None at all keeps the index behind its store, for a test
    /// of what is answered meanwhile however fast the machine is.
    pub(crate) read_fold: Duration,
    /// The store did not exist at the last refresh.
    missing: bool,
    /// Changes whenever the indexed rows may have changed.
    generation: u64,
    total: usize,
    malformed: u64,
    legacy_removed: bool,
    /// The query whose ordered rows the temporary `selection` table holds.
    selection: Option<(String, u64, Summary)>,
    facets: Option<(String, u64, (Value, i64))>,
}

/// What the footer and timing strip show for one query's rows.
#[derive(Clone)]
struct Summary {
    matching: usize,
    hidden_internal: u64,
    transferred: u64,
    resources: u64,
    /// Matching rows each total leaves out, because their size is not known.
    transferred_unknown: u64,
    resources_unknown: u64,
    /// Matching rows that lost headers or cookies, and how many lost each part
    /// for each reason.
    headers_lost: Value,
    /// First start, last record and per-bucket starts of every row the time range would admit.
    timeline: Option<(u64, u64, Vec<u64>)>,
}

pub enum Answer {
    Unchanged(String),
    Document(Value, String),
}

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}
fn number(value: &Value) -> i64 {
    value.as_i64().unwrap_or(0)
}

// Matches TextDecoder (drops a leading BOM) and JavaScript's whitespace set.
pub(crate) fn payload_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned()
}
fn js_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// A stored time for SQL comparison: monotonic times stay below 2^63.
fn clamp(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn root(row: &Row) -> Option<&Root> {
    row.roots.iter().flatten().next()
}

impl RequestIndex {
    pub fn new(store: &Path) -> Self {
        Self {
            store: store.to_owned(),
            index: Indexed::new(store, SIDECAR_SUFFIX, LAYOUT, SCHEMA).with_setup(register),
            empty: None,
            empty_epoch: hex::encode(
                &Sha256::digest(format!(
                    "{}:{}:{:?}",
                    std::process::id(),
                    store.display(),
                    std::time::SystemTime::now()
                ))[..8],
            ),
            artifacts: None,
            stored_segments: HashSet::new(),
            position: None,
            read_fold: READ_FOLD,
            missing: false,
            generation: 0,
            total: 0,
            malformed: 0,
            legacy_removed: false,
            selection: None,
            facets: None,
        }
    }

    /// Names the folder of the session's stored artifacts, whose list says whether
    /// a segment with a failure mark is stored all the same. Without it the marks
    /// stand.
    pub fn with_artifacts(mut self, artifacts: &Path) -> Self {
        self.artifacts = Some(artifacts.to_owned());
        self
    }

    /// Removes the index from disk before a capture clear empties the store.
    pub fn discard(&mut self) -> Result<()> {
        self.index.discard()?;
        self.remove_legacy()?;
        self.stored_segments.clear();
        self.position = None;
        self.selection = None;
        self.facets = None;
        self.generation += 1;
        Ok(())
    }

    /// Version 1 kept every row in one JSON file that nothing reads now.
    fn remove_legacy(&mut self) -> Result<()> {
        self.legacy_removed = true;
        match std::fs::remove_file(index_db::sidecar_path(&self.store, LEGACY_SUFFIX)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    /// The connection that answers queries: the index, or an empty one while
    /// the store does not exist.
    fn db(&self) -> &Connection {
        match self.index.connection() {
            Some(connection) if !self.missing => connection,
            _ => self.empty.as_ref().expect("a refreshed index"),
        }
    }

    /// Folds what the store gained for `slice`; the background indexer folds
    /// the rest. A rewritten or replaced store rebuilds from byte 0. The slice
    /// starts once the index is open, so a slow first open on a busy machine
    /// cannot use it up and answer with nothing folded.
    pub fn refresh(&mut self, slice: Duration) -> Result<()> {
        if !self.legacy_removed {
            // A read-only evidence directory keeps its old file.
            let _ = self.remove_legacy();
        }
        index_db::again(|| self.fold_for(slice))
    }

    fn fold_for(&mut self, slice: Duration) -> Result<()> {
        let position = match self.index.open()? {
            Some((mut file, position)) => {
                self.missing = false;
                self.index.sidecar().fold(
                    &mut file,
                    &position,
                    u64::MAX,
                    Instant::now() + slice,
                    RECORD_BYTES,
                    &mut Batch::default(),
                )?
            }
            None => {
                self.missing = true;
                if self.empty.is_none() {
                    let connection = Connection::open_in_memory().sql()?;
                    connection.execute_batch(SCHEMA).sql()?;
                    register(&connection).sql()?;
                    self.empty = Some(connection);
                }
                Position {
                    epoch: self.empty_epoch.clone(),
                    indexed_to: 0,
                    scanned_to: 0,
                    file_end: 0,
                    long_line: false,
                    reopened: false,
                }
            }
        };
        let moved = self
            .position
            .as_ref()
            .is_none_or(|old| old.epoch != position.epoch || old.indexed_to != position.indexed_to);
        if self
            .position
            .as_ref()
            .is_some_and(|old| old.epoch != position.epoch)
        {
            self.stored_segments.clear();
        }
        self.position = Some(position);
        if moved {
            self.generation += 1;
            let db = self.db();
            let total: i64 = db
                .query_row(
                    "SELECT COALESCE(MAX(ordinal) + 1, 0) FROM rows",
                    [],
                    |row| row.get(0),
                )
                .sql()?;
            let malformed: i64 = db
                .query_row("SELECT malformed FROM counts WHERE id = 0", [], |row| {
                    row.get(0)
                })
                .sql()?;
            (self.total, self.malformed) = (total as usize, malformed as u64);
        }
        Ok(())
    }

    pub fn read(&mut self) -> Result<()> {
        self.refresh(self.read_fold)
    }

    /// Whether the index has folded every complete record in the store, as of
    /// the last refresh. A route uses this to tell a transient "not named
    /// yet" from a final one.
    pub fn is_caught_up(&self) -> bool {
        self.position
            .as_ref()
            .is_some_and(|position| position.caught_up(RECORD_BYTES as u64))
    }

    /// The store epoch the index rows belong to and the byte offset folded
    /// up to, as of the last refresh: what a cached answer derived from the
    /// index depends on.
    pub fn position(&self) -> Option<(String, u64)> {
        self.position
            .as_ref()
            .map(|position| (position.epoch.clone(), position.indexed_to))
    }

    /// The bytes of the rows that have this member, across rows when several do.
    /// Without a process, a request number is ambiguous: renderers and the
    /// browser count requests separately, so the same number can name unrelated
    /// rows far apart. Only the browser's own row is chosen when one has it.
    pub fn member_range(
        &mut self,
        session: Option<&str>,
        process: Option<u32>,
        request: &str,
    ) -> Result<Option<RecordRange>> {
        self.read()?;
        let db = self.db();
        let named = "SELECT MIN(r.first_offset), MAX(r.end_offset) FROM rows r
            WHERE r.ordinal IN (SELECT m.ordinal FROM members m WHERE m.request = ?1
                AND (?2 IS NULL OR m.session = ?2) AND (?3 IS NULL OR m.process = ?3))";
        // A row's browser identity is its request_started record's.
        let browser = format!(
            "{named} AND ?3 IS NULL AND r.loader = 1
                AND (r.start_request IS NULL OR r.start_request = ?1)"
        );
        let range = |sql: &str| -> Result<Option<(i64, i64)>> {
            let (first, end): (Option<i64>, Option<i64>) = db
                .prepare_cached(sql)
                .sql()?
                .query_row(params![request, session, process], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .sql()?;
            Ok(first.zip(end))
        };
        let found = match range(&browser)? {
            Some(found) => Some(found),
            None => range(named)?,
        };
        let indexed = self.is_caught_up();
        Ok(found.map(|(first, end)| RecordRange {
            first: first as u64,
            end: end as u64,
            indexed,
        }))
    }

    /// Who answered `request` in a service worker's place: the process and the
    /// request ID its answer's records have, which are not the request's own.
    /// None for the answer's own ID and for a request nothing says that of. Of
    /// several requests with this number the browser's own is meant, as in
    /// `member_range`; when renderers alone gave it, none can be told apart.
    pub fn service_worker_answer(
        &mut self,
        session: &str,
        request: &str,
    ) -> Result<Option<(u32, String)>> {
        self.read()?;
        let named = "SELECT r.ordinal FROM rows r WHERE r.ordinal IN
            (SELECT m.ordinal FROM members m WHERE m.request = ?1 AND m.session = ?2)";
        let rows = |sql: &str| -> Result<Vec<i64>> {
            let mut statement = self.db().prepare_cached(sql).sql()?;
            collect(statement.query_map([request, session], |row| row.get(0)))
        };
        let mut found = rows(&format!("{named} AND r.start_request = ?1 LIMIT 2"))?;
        if found.is_empty() {
            found = rows(&format!("{named} LIMIT 2"))?;
        }
        let [row] = found[..] else { return Ok(None) };
        let members = sql::load(self.db(), row)?.members;
        let answer = members.into_iter().find(|member| {
            member.session == session && member.request != request && member.answers_as_worker()
        });
        Ok(answer.map(|member| (member.process, member.request)))
    }

    /// Identifies how far the index has reached while it is behind the store,
    /// so a validator on a detail answer changes as its coverage can change.
    /// The record boundary the index has folded to and the store's length,
    /// as of the last refresh.
    pub fn extent(&self) -> (u64, u64) {
        self.position
            .as_ref()
            .map_or((0, 0), |position| (position.indexed_to, position.file_end))
    }

    /// What an answer derived from the index is cached and tagged under. It
    /// names how far the index had read, not only that it was caught up: an
    /// index caught up with an empty store and one caught up with a long one
    /// must never share a tag, or the answer read between them is served for
    /// as long as the store stays the same.
    pub fn progress_marker(&self) -> String {
        match &self.position {
            Some(position) => format!(
                "{}:{}:{}",
                position.epoch,
                position.indexed_to,
                self.is_caught_up()
            ),
            None => "unopened".to_owned(),
        }
    }

    /// `script_identity` payloads of one renderer by isolate key and script
    /// ID, and whether a script missing from them is missing from the store.
    pub fn identities(&mut self, session: &str, process: u32) -> Result<(IdentityPayloads, bool)> {
        self.read()?;
        let mut statement = self
            .db()
            .prepare_cached(
                "SELECT isolate, script, payload FROM identities WHERE session = ?1 AND process = ?2",
            )
            .sql()?;
        let identities = collect(statement.query_map(params![session, process], |row| {
            Ok((
                (row.get::<_, i64>(0)? as u64, row.get::<_, u32>(1)?),
                row.get::<_, String>(2)?,
            ))
        }))?;
        Ok((identities.into_iter().collect(), self.is_caught_up()))
    }

    /// Byte ranges of a session's `script_cookie` records, oldest first, and
    /// whether they are every one the store holds.
    pub fn script_cookies(&mut self, session: &str) -> Result<(Vec<RecordRange>, bool)> {
        self.session_ranges(
            "SELECT start, end FROM script_cookies WHERE session = ?1 ORDER BY start",
            session,
        )
    }

    /// Byte ranges of the `cookie_list` records of a session's indexed
    /// requests, oldest first, and whether they are every one the store holds.
    pub fn cookie_lists(&mut self, session: &str) -> Result<(Vec<RecordRange>, bool)> {
        self.session_ranges(
            "SELECT start, end FROM cookie_lists WHERE session = ?1 ORDER BY start",
            session,
        )
    }

    /// The requests of a session that the browser sent and whose cookie lists
    /// are not all recorded.
    pub fn requests_without_lists(&mut self, session: &str) -> Result<RequestsWithoutLists> {
        self.read()?;
        let db = self.db();
        let count = |lists: Lists| {
            db.prepare_cached(
                "SELECT COUNT(*) FROM rows WHERE root_session = ?1 AND cookie_lists = ?2
                     AND cookie_lists != 0",
            )
            .sql()?
            .query_row(params![session, lists as u8], |row| row.get::<_, i64>(0))
            .sql()
            .map(|count| count as u64)
        };
        Ok(RequestsWithoutLists {
            lost: count(Lists::Missing)?,
            open: count(Lists::Open)?,
        })
    }

    fn session_ranges(&mut self, query: &str, session: &str) -> Result<(Vec<RecordRange>, bool)> {
        self.read()?;
        let mut statement = self.db().prepare_cached(query).sql()?;
        let ranges = collect(statement.query_map([session], |row| {
            Ok(RecordRange {
                first: row.get::<_, i64>(0)? as u64,
                end: row.get::<_, i64>(1)? as u64,
                indexed: true,
            })
        }))?;
        Ok((ranges, self.is_caught_up()))
    }

    /// Every row's body case, counted for `get_session_summary`, and whether
    /// the index has caught up with the store.
    pub fn response_bodies(&mut self) -> Result<Value> {
        self.read()?;
        let mut statement = self
            .db()
            .prepare_cached(
                "SELECT body_case, COUNT(*), SUM(body_withheld), SUM(body_earlier)
                 FROM rows GROUP BY body_case ORDER BY body_case",
            )
            .sql()?;
        let counted = collect(statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        }))?;
        let (mut cases, mut earlier, mut withheld) =
            (serde_json::Map::new(), serde_json::Map::new(), 0);
        for (case, count, held, snapshots) in counted {
            withheld += held;
            if snapshots > 0 {
                earlier.insert(case.clone(), json!(snapshots.to_string()));
            }
            cases.insert(case, json!(count.to_string()));
        }
        Ok(json!({
            "complete": self.is_caught_up(),
            "requests": self.total.to_string(),
            "snapshots_withheld": withheld.to_string(),
            "cases": cases,
            "earlier_snapshots": earlier,
        }))
    }

    /// The records of the store that no row can be made of. A last line that
    /// is already too long is not folded, yet no record.
    fn malformed_records(&self, position: &Position) -> String {
        (self.malformed + u64::from(position.long_line)).to_string()
    }

    pub fn respond(&mut self, query: &RequestQuery, etag: Option<&str>) -> Result<Answer> {
        self.read()?;
        // A list that cannot be read now leaves the marks as they are for this
        // answer. The next one asks again, and its tag differs once one is stored.
        let _ = self.settle_marks();
        let position = self.position.clone().expect("a refreshed index");
        let tag = format!(
            "\"{}\"",
            digest(
                format!(
                    "{}:{}:{}:{}:{}:{}",
                    position.epoch,
                    self.generation,
                    position.indexed_to,
                    position.file_end,
                    self.stored_segments.len(),
                    query.raw
                )
                .as_bytes()
            )
        );
        if etag == Some(tag.as_str()) {
            return Ok(Answer::Unchanged(tag));
        }
        let total = self.total;
        let through = query.through.unwrap_or(total).min(total);
        let index = json!({
            "epoch": position.epoch, "indexed_end": position.indexed_to.to_string(),
            "store_end": position.file_end.to_string(), "complete": self.is_caught_up(),
            "malformed_records": self.malformed_records(&position),
            "reopened": position.reopened,
            "persisted": self.index.temporary_reason().is_none(),
            "persist_error": self.index.temporary_reason(),
        });
        let (facets, failed) = self.facets(query, through)?;
        let summary = self.select(query, through)?;
        let db = self.db();
        let recorder = store::recorder(db)?;
        let clamped = |value: usize| i64::try_from(value).unwrap_or(i64::MAX);
        let ordinals = collect(
            db.prepare_cached(
                "SELECT ordinal FROM temp.selection WHERE position > ?1 ORDER BY position LIMIT ?2",
            )
            .sql()?
            .query_map(
                params![clamped(query.offset), clamped(query.limit)],
                |row| row.get::<_, i64>(0),
            ),
        )?;
        let page = ordinals
            .into_iter()
            .map(|ordinal| self.row_document(ordinal))
            .collect::<Result<Vec<_>>>()?;
        let matching = summary.matching;
        let mut document = json!({
            "format": FORMAT, "total": total, "matching": matching, "through": through,
            "offset": query.offset, "limit": query.limit, "returned": page.len(),
            "next_offset": (query.offset.saturating_add(page.len()) < matching).then_some(query.offset + page.len()),
            "previous_offset": (query.offset > 0).then(|| query.offset.saturating_sub(query.limit)),
            "failed": failed, "facets": facets, "index": index,
            "sizes": {"transferred": summary.transferred, "resources": summary.resources,
                "transferred_unknown": summary.transferred_unknown,
                "resources_unknown": summary.resources_unknown},
            "headers_lost": summary.headers_lost,
            "hidden_internal": summary.hidden_internal,
            "timeline": match &summary.timeline {
                Some((first, last, buckets)) => json!({"first_time_ns": first.to_string(),
                    "last_time_ns": last.to_string(), "buckets": buckets}),
                None => json!({"first_time_ns": null, "last_time_ns": null, "buckets": vec![0; TIMELINE_BUCKETS]}),
            },
            "connections": crate::websocket::document::recorder(recorder),
            "query": {"sort": query.sort, "order": if query.descending { "desc" } else { "asc" }, "q": query.needle,
                "tab_id": query.tab.as_ref().map(|tab| match tab {
                    TabScope::Tab(0) => "unattributed".to_owned(),
                    TabScope::Tab(tab) => tab.to_string(),
                    TabScope::Extension(id) => format!("extension:{id}"),
                }),
                "domain": query.domain, "type": query.kind, "named": query.named.len(),
                "failed": query.failed, "invert": query.invert, "hide_internal": query.hide_internal,
                "third_party": query.third_party,
                "from_ns": (query.from > 0).then(|| query.from.to_string()),
                "to_ns": (query.to < u64::MAX).then(|| query.to.to_string())},
            "requests": page,
        });
        if recorder.is_none() && query.kind == Some("socket") {
            document["incomplete"] = json!(NO_RECORDER);
        }
        if let Some(since) = query.since {
            let added: i64 = db
                .prepare_cached("SELECT COUNT(*) FROM temp.selection WHERE ordinal >= ?1")
                .sql()?
                .query_row([clamped(since)], |row| row.get(0))
                .sql()?;
            document["added"] = json!(added);
        }
        if !query.locate.is_empty() {
            let mut statement = db
                .prepare_cached(
                    "SELECT s.position - 1 FROM temp.selection s
                     WHERE s.ordinal = (SELECT ordinal FROM rows WHERE id = ?1)",
                )
                .sql()?;
            let mut located = serde_json::Map::new();
            for id in &query.locate {
                let at: Option<i64> = statement
                    .query_row([id], |row| row.get(0))
                    .optional()
                    .sql()?;
                located.insert(id.clone(), json!(at));
            }
            document["located"] = Value::Object(located);
        }
        Ok(Answer::Document(document, tag))
    }
}
