//! The artifact manifest indexed by artifact ID on disk (`index_db`), so a
//! record of any age is found in a manifest of any length. Every appended
//! row is validated once as it is indexed. A malformed or oversized row hides
//! only itself: its byte range is kept, and an artifact that is not found is
//! answered with it. Two rows of one artifact ID fail the reads of that ID
//! alone. Content integrity is never cached: a caller
//! verifies the bytes a record names when it reads them. The index also
//! counts the manifest's records by kind for the session summary. JavaScript
//! artifacts are kept by content digest and URL, so a saved invocation site
//! finds the retained versions of its script in a manifest of any length,
//! and Wasm modules by ID, so the session context lists the newest of them.
use crate::{
    error::{Code, Error, Result},
    evidence,
    index_db::{
        self, Indexed, Position, SqlResult, Unreadable, leave_out,
        unreadable::{CUT_OFF, DUPLICATE, LINE, NOT_A_RECORD, TOO_LONG},
    },
};
use hex::FromHex;
use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

mod responses;
pub use responses::response_sources;

pub const SUFFIX: &str = ".lookup-v1";
/// The second layout adds the summary's counts and manifest order, the
/// third JavaScript artifacts by digest and URL, the fourth Wasm modules.
/// The fifth folds records of any URL length, which the fourth recorded as
/// damage past 8 KiB, the sixth adds the flow graph's content by SHA-256, and
/// the seventh the retained response bodies, which the compiled script join
/// reads, the eighth the scripts and modules by the response that created
/// them, which the HAR export reads, and the ninth the byte range of every row
/// left out.
const FORMAT: &str = "reb-artifact-lookup-v1/9";
const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS artifacts(id INTEGER PRIMARY KEY, start INTEGER NOT NULL, end INTEGER NOT NULL, parent INTEGER NOT NULL);
    CREATE INDEX IF NOT EXISTS artifacts_parent ON artifacts(parent) WHERE parent != 0;
    CREATE INDEX IF NOT EXISTS artifacts_order ON artifacts(start);
    -- Artifact IDs that more than one record has. `artifacts` keeps the first.
    CREATE TABLE IF NOT EXISTS duplicates(id INTEGER PRIMARY KEY);
    CREATE TABLE IF NOT EXISTS kinds(kind TEXT PRIMARY KEY, count INTEGER NOT NULL) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS scripts(id INTEGER PRIMARY KEY, sha256 TEXT NOT NULL, url TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS scripts_sha256 ON scripts(sha256);
    CREATE INDEX IF NOT EXISTS scripts_url ON scripts(url);
    CREATE TABLE IF NOT EXISTS wasm(id INTEGER PRIMARY KEY);
    -- The newest record of each SHA-256 per session and content (1 stack
    -- artifacts, 2 scripts and modules), as the flow graph reads them.
    CREATE TABLE IF NOT EXISTS digests(session INTEGER NOT NULL, content INTEGER NOT NULL,
        sha256 BLOB NOT NULL, start INTEGER NOT NULL, end INTEGER NOT NULL,
        PRIMARY KEY(session, content, sha256)) WITHOUT ROWID;
    -- Scripts and modules a network response created, by its response_started.
    CREATE TABLE IF NOT EXISTS responses(session INTEGER NOT NULL, creator INTEGER NOT NULL,
        start INTEGER NOT NULL, end INTEGER NOT NULL,
        PRIMARY KEY(session, creator, start)) WITHOUT ROWID;";
/// A manifest line, its newline included, as the receiver writes it: one
/// with a URL as long as Chromium carries, 2 MiB, fits.
pub const RECORD_BYTES: usize = crate::artifact_query::MANIFEST_RECORD_BYTES;
/// Bytes folded per call, so a lookup never holds the index for long.
const FOLD_BYTES: u64 = 64 * 1024 * 1024;
/// How long one lookup may spend bringing the index up to the manifest.
pub const LOOKUP_DEADLINE: Duration = Duration::from_secs(5);
/// Open indexes kept between lookups. A cache of connections, not of rows:
/// a root dropped from it is reopened from disk when it is next used.
const OPEN_ROOTS: usize = 8;

pub struct ArtifactIndex {
    index: Indexed,
}

type Shared = Arc<Mutex<ArtifactIndex>>;
/// Open indexes by manifest path, least recently used first.
static OPEN: LazyLock<Mutex<Vec<(PathBuf, Shared)>>> = LazyLock::new(Mutex::default);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The index of the manifest under `root`, shared by every caller in the
/// process so it is folded once.
fn index(root: &Path) -> Shared {
    let manifest = root.join("manifest.jsonl");
    let mut open = lock(&OPEN);
    if let Some(at) = open.iter().position(|(path, _)| *path == manifest) {
        let entry = open.remove(at);
        let index = entry.1.clone();
        open.push(entry);
        return index;
    }
    let index = Arc::new(Mutex::new(ArtifactIndex {
        index: Indexed::new(&manifest, SUFFIX, FORMAT, SCHEMA),
    }));
    open.push((manifest, index.clone()));
    if open.len() > OPEN_ROOTS {
        open.remove(0);
    }
    index
}

/// What `read` answers from the index of the manifest under `root`, once more
/// when the first try meets a damaged index. Every caller reads this way, so
/// an action that needs a record gets it without being run twice itself.
fn with<T>(root: &Path, mut read: impl FnMut(&mut ArtifactIndex) -> Result<T>) -> Result<T> {
    let index = index(root);
    let mut index = lock(&index);
    index_db::again(|| read(&mut index))
}

/// Closes the open indexes, for a backend that ends: nothing else drops a
/// static, and an index kept in a temporary folder would leave it behind.
pub fn close() {
    lock(&OPEN).clear();
}

/// The validated manifest record of `id`, from the whole manifest.
pub fn find(root: &Path, id: &str, deadline: Instant) -> Result<Value> {
    with(root, |index| index.find(id, deadline))
}

/// The validated manifest records of `ids` the manifest has, keyed by ID,
/// after one catch-up for all of them.
pub fn find_many(root: &Path, ids: &[&str], deadline: Instant) -> Result<HashMap<String, Value>> {
    with(root, |index| index.find_many(ids, deadline))
}

/// Brings the index of `root` up to its manifest within `deadline`, for the
/// backend's background indexer. Returns whether it is caught up.
pub fn catch_up(root: &Path, deadline: Instant) -> Result<bool> {
    let refreshed = with(root, |index| index.refresh(deadline))?;
    Ok(refreshed.is_none_or(|(_, position)| position.caught_up(RECORD_BYTES as u64)))
}

/// The validated records whose parent is `parent`, in manifest order.
pub fn children(root: &Path, parent: u64, deadline: Instant) -> Result<Vec<Value>> {
    with(root, |index| index.children(parent, deadline))
}

/// The validated JavaScript records whose content has `sha256` or whose URL
/// is `url`, from the whole manifest in manifest order.
pub fn scripts(
    root: &Path,
    sha256: &str,
    url: Option<&str>,
    deadline: Instant,
) -> Result<Vec<Value>> {
    with(root, |index| index.scripts(sha256, url, deadline))
}

/// `lines` could not be read, and one of them may be the artifact's record.
fn not_found(lines: &Unreadable) -> Error {
    match lines.sentence("the artifact manifest") {
        None => Error::new(404, "Artifact not found"),
        Some(lines) => Error::new(
            404,
            format!("Artifact not found. {lines}. Its record may be one of them."),
        ),
    }
}

fn duplicate(id: &str) -> Error {
    Error::new(
        500,
        format!(
            "The artifact manifest has more than one record of artifact {id}, so none is served. The records around them are not affected."
        ),
    )
    .with_code(Code::ArtifactIntegrity)
}

fn parse(bytes: &[u8]) -> Result<Value> {
    let mut value = serde_json::from_slice(bytes)
        .map_err(|_| Error::new(500, "The artifact manifest contains malformed JSON"))?;
    evidence::validate_artifact(&mut value)?;
    Ok(value)
}

fn read(file: &mut File, start: u64, end: u64) -> Result<Vec<u8>> {
    let mut bytes = vec![0; (end - start) as usize];
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

impl ArtifactIndex {
    /// The manifest and the index brought up to it until `deadline`, which
    /// the time to open the index does not count against; None when there is
    /// no manifest.
    fn refresh(&mut self, deadline: Instant) -> Result<Option<(File, Position)>> {
        let Some((mut file, position, deadline)) = self.index.open_by(deadline)? else {
            return Ok(None);
        };
        let position = self.fold(&mut file, position, deadline)?;
        Ok(Some((file, position)))
    }

    fn fold(
        &mut self,
        file: &mut File,
        mut position: Position,
        deadline: Instant,
    ) -> Result<Position> {
        let sidecar = self.index.sidecar();
        while !position.caught_up(0) {
            let before = position.indexed_to;
            position = sidecar.fold(file, &position, FOLD_BYTES, deadline, RECORD_BYTES, &mut |tx: &rusqlite::Transaction<'_>, line: &[u8], start: u64, end: u64| {
                if line.len() + 1 > RECORD_BYTES {
                    return leave_out(tx, (start, end), LINE, TOO_LONG);
                }
                if line.iter().all(u8::is_ascii_whitespace) {
                    return Ok(());
                }
                let Ok(value) = parse(line) else {
                    return leave_out(tx, (start, end), LINE, NOT_A_RECORD);
                };
                let parent = value["parent_artifact_id"].as_str().unwrap().parse::<u64>().unwrap();
                let inserted = tx
                    .execute(
                        "INSERT OR IGNORE INTO artifacts(id, start, end, parent) VALUES (?1, ?2, ?3, ?4)",
                        params![index_db::key(artifact_key(&value)), start as i64, end as i64, index_db::key(parent)],
                    )
                    .sql()?;
                if inserted == 0 {
                    tx.prepare_cached("INSERT OR IGNORE INTO duplicates(id) VALUES (?1)")
                        .sql()?
                        .execute([index_db::key(artifact_key(&value))])
                        .sql()?;
                    let reason = format!("another record of artifact {}", artifact_key(&value));
                    return leave_out(tx, (start, end), DUPLICATE, &reason);
                }
                digest(tx, &value, start, end)?;
                responses::fold(tx, &value, start, end)?;
                count(tx, &value)
            })?;
            let moved = position.indexed_to != before || position.long_line;
            if !moved || Instant::now() >= deadline {
                break;
            }
        }
        Ok(position)
    }

    /// The index caught up with every complete line and the manifest's last
    /// record if it still lacks its newline. An answer stands for the whole
    /// manifest but for the rows in `unreadable`.
    fn ready(&mut self, deadline: Instant) -> Result<Option<Ready>> {
        let Some((mut file, position)) = self.refresh(deadline)? else {
            return Ok(None);
        };
        let behind = || Error::new(408, "Artifact manifest read exceeded its deadline");
        let Some(last) = last_line(&mut file, &position)? else {
            return Err(behind());
        };
        let torn = matches!(last, Last::Torn);
        let mut unterminated = match last {
            Last::Record(value) => Some(value),
            Last::Torn | Last::Folded => None,
        };
        let mut repeated = None;
        if let Some(value) = &unterminated {
            let key = artifact_key(value);
            let known = self
                .index
                .sidecar()
                .connection()
                .prepare_cached("SELECT 1 FROM artifacts WHERE id = ?1")
                .sql()?
                .exists([index_db::key(key)])
                .sql()?;
            if known {
                repeated = Some(key);
                unterminated = None;
            }
        }
        Ok(Some(Ready {
            file,
            position,
            unterminated,
            torn,
            repeated,
        }))
    }

    fn row(&mut self, file: &mut File, start: i64, end: i64) -> Result<Value> {
        let connection = self.index.sidecar().connection();
        index_db::record(connection, file, start, end, |line| parse(line).ok())
    }

    fn find(&mut self, id: &str, deadline: Instant) -> Result<Value> {
        let Some(mut ready) = self.ready(deadline)? else {
            return Err(not_found(&Unreadable::default()));
        };
        if self.is_duplicate(&ready, id)? {
            return Err(duplicate(id));
        }
        match self.found(&mut ready, id)? {
            Some(value) => Ok(value),
            None => {
                let connection = self.index.sidecar().connection();
                let mut lines = Unreadable::read(connection, &ready.position, LINE)?;
                if ready.torn {
                    lines.push(ready.position.indexed_to, ready.position.file_end, CUT_OFF);
                }
                Err(not_found(&lines))
            }
        }
    }

    /// Whether more than one record has this ID.
    fn is_duplicate(&mut self, ready: &Ready, id: &str) -> Result<bool> {
        let Some(key) = canonical(id) else {
            return Ok(false);
        };
        let connection = self.index.sidecar().connection();
        Ok(ready.repeated == Some(key)
            || connection
                .prepare_cached("SELECT 1 FROM duplicates WHERE id = ?1")
                .sql()?
                .exists([index_db::key(key)])
                .sql()?)
    }

    /// The records of `ids` the manifest has exactly once.
    fn find_many(&mut self, ids: &[&str], deadline: Instant) -> Result<HashMap<String, Value>> {
        let mut found = HashMap::new();
        let Some(mut ready) = self.ready(deadline)? else {
            return Ok(found);
        };
        for &id in ids {
            if !self.is_duplicate(&ready, id)?
                && let Some(value) = self.found(&mut ready, id)?
            {
                found.insert(id.to_owned(), value);
            }
        }
        Ok(found)
    }

    fn found(&mut self, ready: &mut Ready, id: &str) -> Result<Option<Value>> {
        let Some(key) = canonical(id) else {
            return Ok(None);
        };
        if let Some(value) = ready
            .unterminated
            .as_ref()
            .filter(|value| artifact_key(value) == key)
        {
            return Ok(Some(value.clone()));
        }
        let range: Option<(i64, i64)> = self
            .index
            .sidecar()
            .connection()
            .prepare_cached("SELECT start, end FROM artifacts WHERE id = ?1")
            .sql()?
            .query_row([index_db::key(key)], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()
            .sql()?;
        let Some((start, end)) = range else {
            return Ok(None);
        };
        let value = self.row(&mut ready.file, start, end)?;
        // The anchors cover only the prefix ends; the row itself must still say so.
        if value["artifact_id"] != id {
            return Err(index_db::distrust(self.index.sidecar().connection()));
        }
        Ok(Some(value))
    }

    fn children(&mut self, parent: u64, deadline: Instant) -> Result<Vec<Value>> {
        let Some(mut ready) = self.ready(deadline)? else {
            return Ok(Vec::new());
        };
        let ranges: Vec<(i64, i64)> = self
            .index
            .sidecar()
            .connection()
            // `parent != 0` lets SQLite use the partial index, which a bound
            // parameter alone never implies.
            .prepare_cached(
                "SELECT start, end FROM artifacts WHERE parent = ?1 AND parent != 0 ORDER BY start",
            )
            .sql()?
            .query_map([index_db::key(parent)], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .sql()?
            .collect::<rusqlite::Result<_>>()
            .sql()?;
        let mut children = ranges
            .into_iter()
            .map(|(start, end)| self.row(&mut ready.file, start, end))
            .collect::<Result<Vec<_>>>()?;
        children.extend(ready.unterminated.filter(|value| {
            value["parent_artifact_id"].as_str() == Some(parent.to_string().as_str())
        }));
        Ok(children)
    }
}

impl ArtifactIndex {
    fn scripts(
        &mut self,
        sha256: &str,
        url: Option<&str>,
        deadline: Instant,
    ) -> Result<Vec<Value>> {
        let Some(mut ready) = self.ready(deadline)? else {
            return Ok(Vec::new());
        };
        // Each arm of the OR reads its own index.
        let ranges: Vec<(i64, i64)> = self
            .index
            .sidecar()
            .connection()
            .prepare_cached(
                "SELECT a.start, a.end FROM scripts s JOIN artifacts a ON a.id = s.id
                 WHERE s.sha256 = ?1 OR s.url = ?2 ORDER BY a.start",
            )
            .sql()?
            .query_map(params![sha256, url], |row| Ok((row.get(0)?, row.get(1)?)))
            .sql()?
            .collect::<rusqlite::Result<_>>()
            .sql()?;
        let mut scripts = ranges
            .into_iter()
            .map(|(start, end)| self.row(&mut ready.file, start, end))
            .collect::<Result<Vec<_>>>()?;
        scripts.extend(ready.unterminated.filter(|value| {
            value["kind"] == "javascript"
                && (value["sha256"] == sha256 || url.is_some_and(|url| value["url"] == url))
        }));
        Ok(scripts)
    }
}

/// What follows the manifest's last newline.
enum Last {
    /// Nothing, or a line the index already names as too long.
    Folded,
    /// A whole record that still lacks its newline.
    Record(Value),
    /// Part of a record: one still being written, or one its writer never
    /// finished. The records before it stand.
    Torn,
}

/// The manifest's last line, or None when the index is further behind it.
fn last_line(file: &mut File, position: &Position) -> Result<Option<Last>> {
    if position.long_line && position.scanned_to >= position.file_end {
        return Ok(Some(Last::Folded));
    }
    if position.file_end - position.indexed_to > RECORD_BYTES as u64 {
        return Ok(None);
    }
    let bytes = read(file, position.indexed_to, position.file_end)?;
    Ok(if bytes.contains(&b'\n') {
        None
    } else if bytes.iter().all(u8::is_ascii_whitespace) {
        Some(Last::Folded)
    } else {
        Some(parse(&bytes).map_or(Last::Torn, Last::Record))
    })
}

struct Ready {
    file: File,
    position: Position,
    /// The manifest's last record when it still lacks its newline.
    unterminated: Option<Value>,
    /// The manifest ends in part of a record.
    torn: bool,
    /// The ID of that record when an earlier one has it already.
    repeated: Option<u64>,
}

/// An artifact ID as the manifest writes it.
fn canonical(id: &str) -> Option<u64> {
    id.parse::<u64>().ok().filter(|key| key.to_string() == id)
}

/// A validated record's canonical decimal artifact ID.
fn artifact_key(value: &Value) -> u64 {
    value["artifact_id"].as_str().unwrap().parse().unwrap()
}

/// What is read by SHA-256: a stack artifact, the retained source of a script
/// or module, or a retained response body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    Stack = 1,
    Source = 2,
    Body = 3,
}

/// Keeps a stack, script or module record as the newest of its SHA-256 in
/// its session; later manifest records are newer and win.
fn digest(
    transaction: &rusqlite::Transaction<'_>,
    value: &Value,
    start: u64,
    end: u64,
) -> Result<()> {
    let content = match value["kind"].as_str() {
        Some("stack") => Content::Stack,
        Some("javascript" | "wasm") => Content::Source,
        Some("response_body") => Content::Body,
        _ => return Ok(()),
    };
    // A validated record has a canonical session and a lowercase hex digest.
    let session: u64 = value["session_id"].as_str().unwrap().parse().unwrap();
    let sha256 = <[u8; 32]>::from_hex(value["sha256"].as_str().unwrap()).unwrap();
    transaction
        .prepare_cached(
            "INSERT INTO digests(session, content, sha256, start, end) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(session, content, sha256) DO UPDATE SET start = excluded.start, end = excluded.end",
        )
        .sql()?
        .execute(params![
            index_db::key(session),
            content as i64,
            &sha256[..],
            start as i64,
            end as i64
        ])
        .sql()?;
    Ok(())
}

/// Manifest records found by SHA-256, and how far the index had reached.
pub struct Digests {
    /// Changes whenever the index is rebuilt from byte 0.
    pub epoch: String,
    /// The manifest bytes the index covers; a digest not found can appear
    /// only once this grows.
    pub indexed_to: u64,
    /// Every complete manifest record was indexed.
    pub caught_up: bool,
    /// The validated newest record of each digest found, in the order asked.
    pub found: Vec<([u8; 32], Value)>,
    /// The manifest lines that could not be read, as a sentence.
    pub damage: Option<String>,
}

/// The newest validated record of each digest of `session` and `content`,
/// from the index brought up to the manifest until `deadline`.
pub fn by_digest(
    root: &Path,
    session: u64,
    content: Content,
    digests: &[[u8; 32]],
    deadline: Instant,
) -> Result<Digests> {
    with(root, |index| {
        digests_in(index, session, content, digests, deadline)
    })
}

fn digests_in(
    index: &mut ArtifactIndex,
    session: u64,
    content: Content,
    digests: &[[u8; 32]],
    deadline: Instant,
) -> Result<Digests> {
    let Some((mut file, position)) = index.refresh(deadline)? else {
        return Ok(Digests {
            epoch: String::new(),
            indexed_to: 0,
            caught_up: true,
            found: Vec::new(),
            damage: None,
        });
    };
    let connection = index.index.sidecar().connection();
    let mut statement = connection
        .prepare_cached(
            "SELECT start, end FROM digests WHERE session = ?1 AND content = ?2 AND sha256 = ?3",
        )
        .sql()?;
    let mut found = Vec::new();
    for sha256 in digests {
        let range: Option<(i64, i64)> = statement
            .query_row(
                params![index_db::key(session), content as i64, &sha256[..]],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .sql()?;
        if let Some((start, end)) = range {
            // The anchors cover only the prefix ends; the row itself must still say so.
            let value = index_db::record(connection, &mut file, start, end, |line| {
                parse(line)
                    .ok()
                    .filter(|value| value["sha256"].as_str() == Some(hex::encode(sha256).as_str()))
            })?;
            found.push((*sha256, value));
        }
    }
    Ok(Digests {
        epoch: position.epoch.clone(),
        indexed_to: position.indexed_to,
        caught_up: position.caught_up(RECORD_BYTES as u64),
        damage: Unreadable::read(connection, &position, LINE)?.sentence("the artifact manifest"),
        found,
    })
}

/// Which of the wanted digests the manifest holds, and whether the index had
/// reached the end of the manifest.
pub struct Presence {
    /// Every complete manifest record was indexed, so a digest not found is
    /// not in the manifest.
    pub caught_up: bool,
    /// For each wanted digest, in the order asked, a mask with bit
    /// `1 << content` set for each of the contents asked that holds it.
    pub found: Vec<u8>,
}

/// For each (session, SHA-256) of `wanted`, which of `contents` the manifest
/// holds, from the index brought up to the manifest until `deadline`. It reads
/// no record, so it costs one index probe per digest and content.
pub fn presence(
    root: &Path,
    contents: &[Content],
    wanted: &[(u64, [u8; 32])],
    deadline: Instant,
) -> Result<Presence> {
    with(root, |index| presence_in(index, contents, wanted, deadline))
}

fn presence_in(
    index: &mut ArtifactIndex,
    contents: &[Content],
    wanted: &[(u64, [u8; 32])],
    deadline: Instant,
) -> Result<Presence> {
    let Some((_, position)) = index.refresh(deadline)? else {
        return Ok(Presence {
            caught_up: true,
            found: vec![0; wanted.len()],
        });
    };
    let connection = index.index.sidecar().connection();
    let mut statement = connection
        .prepare_cached("SELECT 1 FROM digests WHERE session = ?1 AND content = ?2 AND sha256 = ?3")
        .sql()?;
    let mut found = Vec::with_capacity(wanted.len());
    for (session, sha256) in wanted {
        let mut mask = 0u8;
        for content in contents {
            let present: Option<i64> = statement
                .query_row(
                    params![index_db::key(*session), *content as i64, &sha256[..]],
                    |row| row.get(0),
                )
                .optional()
                .sql()?;
            if present.is_some() {
                mask |= 1 << (*content as u8);
            }
        }
        found.push(mask);
    }
    Ok(Presence {
        caught_up: position.caught_up(RECORD_BYTES as u64),
        found,
    })
}

/// Counts one indexed record for the summary, keeps a script by its digest
/// and URL, and a Wasm module by its ID.
fn count(transaction: &rusqlite::Transaction<'_>, value: &Value) -> Result<()> {
    let kind = value["kind"].as_str().unwrap_or("");
    if kind == "wasm" {
        transaction
            .prepare_cached("INSERT INTO wasm(id) VALUES (?1)")
            .sql()?
            .execute([index_db::key(artifact_key(value))])
            .sql()?;
    }
    if kind == "javascript" {
        transaction
            .prepare_cached("INSERT INTO scripts(id, sha256, url) VALUES (?1, ?2, ?3)")
            .sql()?
            .execute(params![
                index_db::key(artifact_key(value)),
                value["sha256"].as_str().unwrap_or(""),
                value["url"].as_str().unwrap_or("")
            ])
            .sql()?;
    }
    transaction
        .prepare_cached(
            "INSERT INTO kinds(kind, count) VALUES (?1, 1)
             ON CONFLICT(kind) DO UPDATE SET count = count + 1",
        )
        .sql()?
        .execute([kind])
        .sql()?;
    Ok(())
}

/// What the session summary reports of the manifest, as far as it is indexed.
#[derive(Default)]
pub struct Summary {
    /// Every complete record is indexed.
    pub complete: bool,
    pub indexed_to: u64,
    pub file_end: u64,
    pub total: u64,
    pub by_kind: Vec<(String, u64)>,
    /// The newest records, newest first, with public fields only.
    pub newest: Vec<Value>,
    /// The rows no count includes: those that could not be read and those
    /// that repeat an artifact ID.
    pub unreadable: Unreadable,
    /// Why the index cannot read past `indexed_to`, when it cannot.
    pub stopped: Option<String>,
}

/// The manifest's counts and its `items` newest records, from the index
/// brought up to the manifest until `deadline`.
pub fn summary(root: &Path, items: usize, deadline: Instant) -> Result<Summary> {
    counted(root, deadline, &|connection, file, summary| {
        let pairs = |sql: &str| -> Result<Vec<(String, u64)>> {
            connection
                .prepare_cached(sql)
                .sql()?
                .query_map([], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)))
                .sql()?
                .map(|row| row.sql())
                .collect()
        };
        summary.by_kind = pairs("SELECT kind, count FROM kinds ORDER BY kind")?;
        summary.total = summary
            .by_kind
            .iter()
            .fold(0u64, |sum, (_, count)| sum.saturating_add(*count));
        summary.newest = newest(
            connection,
            file,
            "SELECT start, end FROM artifacts ORDER BY start DESC LIMIT ?1",
            items,
        )?;
        Ok(())
    })
}

/// The manifest's Wasm modules as far as it is indexed: their count as
/// `total` and `by_kind`, and the `items` newest as `newest`, in the
/// summary's form.
pub fn wasm(root: &Path, items: usize, deadline: Instant) -> Result<Summary> {
    counted(root, deadline, &|connection, file, summary| {
        summary.total = connection
            .query_row("SELECT count FROM kinds WHERE kind = 'wasm'", [], |row| {
                row.get::<_, i64>(0)
            })
            .optional()
            .sql()?
            .map_or(0, |count| count as u64);
        summary.by_kind = vec![("wasm".to_owned(), summary.total)];
        summary.newest = newest(
            connection,
            file,
            "SELECT a.start, a.end FROM wasm w JOIN artifacts a ON a.id = w.id
             ORDER BY a.start DESC LIMIT ?1",
            items,
        )?;
        Ok(())
    })
}

/// Brings the index up to the manifest until `deadline`, then lets `fill`
/// read its counts. A bad row is left out of the counts and named. An index
/// that cannot be brought up to the manifest is counted as far as it stands.
fn counted(root: &Path, deadline: Instant, fill: Fill<'_>) -> Result<Summary> {
    with(root, |index| counted_in(index, deadline, fill))
}

type Fill<'a> = &'a dyn Fn(&rusqlite::Connection, &mut File, &mut Summary) -> Result<()>;

fn counted_in(index: &mut ArtifactIndex, deadline: Instant, fill: Fill<'_>) -> Result<Summary> {
    // The error is an answer here, so a damaged index is tried again first.
    let refreshed = match index_db::again(|| index.refresh(deadline)) {
        Ok(refreshed) => refreshed.map(|(file, position)| (file, position, None)),
        Err(error) => index
            .index
            .open()?
            .map(|(file, position)| (file, position, Some(error.message))),
    };
    let Some((mut file, position, stopped)) = refreshed else {
        return Ok(Summary {
            complete: true,
            ..Summary::default()
        });
    };
    let connection = index.index.sidecar().connection();
    let mut summary = Summary {
        complete: stopped.is_none() && position.caught_up(RECORD_BYTES as u64),
        unreadable: Unreadable::read(connection, &position, LINE | DUPLICATE)?,
        stopped,
        indexed_to: position.indexed_to,
        file_end: position.file_end,
        ..Summary::default()
    };
    if summary.complete && matches!(last_line(&mut file, &position)?, Some(Last::Torn)) {
        summary
            .unreadable
            .push(position.indexed_to, position.file_end, CUT_OFF);
    }
    fill(connection, &mut file, &mut summary)?;
    Ok(summary)
}

/// The records `sql` ranges, newest first, with public fields only.
fn newest(
    connection: &rusqlite::Connection,
    file: &mut File,
    sql: &str,
    items: usize,
) -> Result<Vec<Value>> {
    let ranges: Vec<(i64, i64)> = connection
        .prepare_cached(sql)
        .sql()?
        .query_map([i64::try_from(items).unwrap_or(i64::MAX)], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .sql()?
        .collect::<rusqlite::Result<_>>()
        .sql()?;
    ranges
        .into_iter()
        .map(|(start, end)| {
            index_db::record(connection, file, start, end, |line| {
                parse(line)
                    .ok()
                    .map(|value| evidence::public_artifact(&value))
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
