//! The index beside a stream: a SQLite file that lets a reader open any place
//! of a stream of many gigabytes without walking it from the start.
//!
//! It holds checkpoints (the frame stack and the cursor at a place), what the
//! stream defines (blobs, modules, instances, functions), counts per function
//! and per site, which functions ran in each stretch, and where each copied
//! event stands. The stream is the only authority: a file that cannot be read
//! or was built by another version is removed and built again, and every
//! answer that comes from it can be checked by walking the stream.
//!
//! One transaction writes a checkpoint with everything that was counted up to
//! it, so a builder that is stopped, or a process that dies, leaves an index
//! that is complete up to its last checkpoint and nothing beyond.
use super::{
    error::{Reason, Result, StreamError},
    inputs::{Group, Inputs, More, Open, Tail},
    registry::{
        Begin, BlobInfo, Import, InstanceInfo, JsFunction, JsScript, ModuleInfo, Registry,
        ScriptOrigin,
    },
    stats::{Bloom, EventRow, FnStat, Stats},
    walk::{Frame, FrameKind, FuncKey, Skipped, Snapshot},
    words::Pos,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::{
    fs::{DirBuilder, OpenOptions},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

/// Words between two checkpoints: a jump to any place walks at most this many
/// words (512 KiB) before it is there.
pub const CHECKPOINT_WORDS: u64 = 65_536;
/// Steps between two checkpoints at most. A word can hold 62 decisions and a
/// decision a whole loop body, so a cadence in words alone would leave a jump
/// into a dense stretch to walk hundreds of millions of steps.
pub const CHECKPOINT_STEPS: u64 = 1 << 22;
const VERSION: i64 = 20;

fn sql(error: rusqlite::Error) -> StreamError {
    StreamError::new(Reason::Index, error.to_string())
}

const SCHEMA: &str = "
CREATE TABLE meta(k TEXT PRIMARY KEY, v) WITHOUT ROWID;
CREATE TABLE checkpoint(word INTEGER PRIMARY KEY, bits INTEGER NOT NULL,
  step INTEGER NOT NULL, snap BLOB NOT NULL);
CREATE INDEX checkpoint_step ON checkpoint(step);
CREATE TABLE blob(number INTEGER PRIMARY KEY, kind INTEGER NOT NULL,
  len INTEGER NOT NULL, begin INTEGER NOT NULL, sha BLOB NOT NULL,
  units INTEGER, lone INTEGER NOT NULL DEFAULT 0);
CREATE TABLE jsscript(ord INTEGER PRIMARY KEY, id INTEGER NOT NULL,
  blob INTEGER NOT NULL, units INTEGER NOT NULL, name_blob INTEGER NOT NULL,
  flags INTEGER NOT NULL, word INTEGER NOT NULL,
  origin INTEGER NOT NULL);
CREATE TABLE module(number INTEGER PRIMARY KEY, sha BLOB NOT NULL,
  len INTEGER NOT NULL, blob INTEGER NOT NULL);
CREATE TABLE instance(number INTEGER PRIMARY KEY, module INTEGER NOT NULL,
  imports BLOB NOT NULL);
CREATE TABLE jsfn(number INTEGER PRIMARY KEY, script_id INTEGER NOT NULL,
  literal_id INTEGER NOT NULL, start INTEGER NOT NULL, end INTEGER NOT NULL,
  blob INTEGER NOT NULL, flags INTEGER NOT NULL);
CREATE TABLE fn_stat(wasm INTEGER, id INTEGER, func INTEGER,
  entered INTEGER NOT NULL, steps INTEGER NOT NULL,
  PRIMARY KEY(wasm, id, func)) WITHOUT ROWID;
CREATE TABLE site(wasm INTEGER, id INTEGER, func INTEGER, off INTEGER,
  outcome INTEGER, count INTEGER NOT NULL,
  PRIMARY KEY(wasm, id, func, off, outcome)) WITHOUT ROWID;
CREATE TABLE edge(c_wasm INTEGER, c_id INTEGER, c_func INTEGER,
  d_wasm INTEGER, d_id INTEGER, d_func INTEGER, count INTEGER NOT NULL,
  PRIMARY KEY(c_wasm, c_id, c_func, d_wasm, d_id, d_func)) WITHOUT ROWID;
CREATE TABLE call_site(c_wasm INTEGER, c_id INTEGER, c_func INTEGER,
  off INTEGER, d_wasm INTEGER, d_id INTEGER, d_func INTEGER,
  count INTEGER NOT NULL,
  PRIMARY KEY(c_wasm, c_id, c_func, off, d_wasm, d_id, d_func)) WITHOUT ROWID;
CREATE INDEX edge_callee ON edge(d_wasm, d_id, d_func);
CREATE TABLE segment(word INTEGER PRIMARY KEY, bloom BLOB NOT NULL);
CREATE TABLE event(process_id INTEGER, sequence INTEGER, word INTEGER NOT NULL,
  step INTEGER NOT NULL, category INTEGER NOT NULL, type INTEGER NOT NULL,
  thread_id INTEGER NOT NULL, time_ns INTEGER NOT NULL,
  PRIMARY KEY(process_id, sequence)) WITHOUT ROWID;
";

/// A place the walker can start from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    pub snapshot: Snapshot,
}

impl Checkpoint {
    pub fn word(&self) -> u64 {
        self.snapshot.pos.word
    }
    pub fn step(&self) -> u64 {
        self.snapshot.step
    }
}

/// Everything one transaction adds.
pub struct Batch {
    pub checkpoint: Checkpoint,
    pub stats: Stats,
    /// Functions that ran since the previous checkpoint, stored for the
    /// stretch that begins at `segment`.
    pub segment: u64,
    pub bloom: Bloom,
    pub events: Vec<EventRow>,
    /// Function numbers defined since the previous checkpoint.
    pub new_functions: Vec<u32>,
}

pub struct Index {
    conn: Connection,
    path: PathBuf,
    /// How much of the registry the file already holds.
    stored: Stored,
}

#[derive(Default, Clone, Copy)]
struct Stored {
    scripts: usize,
    blobs: usize,
    modules: usize,
    instances: usize,
}

impl Index {
    /// The index at `path` as it is now, for one answer: whatever a builder
    /// adds while the answer is made is not in it, and neither waits for the
    /// other.
    pub fn snapshot(path: &Path) -> Result<Index> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(sql)?;
        conn.execute_batch("PRAGMA busy_timeout=5000; PRAGMA query_only=ON; BEGIN;")
            .map_err(sql)?;
        let index = Index {
            conn,
            path: path.to_path_buf(),
            stored: Stored::default(),
        };
        // The first read fixes what the transaction sees.
        index.checkpoint_count()?;
        Ok(index)
    }

    /// Opens the index of one stream, making it if it is not there and
    /// making it again when it cannot be used.
    pub fn open(path: &Path) -> Result<Index> {
        if let Some(parent) = path.parent() {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)
                .map_err(|e| {
                    StreamError::new(Reason::Index, format!("{}: {e}", parent.display()))
                })?;
        }
        for attempt in 0..2 {
            match Self::try_open(path) {
                Ok(index) => return Ok(index),
                Err(error) if attempt == 0 => {
                    let _ = error;
                    remove_files(path);
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!("the second attempt returns")
    }

    fn try_open(path: &Path) -> Result<Index> {
        // The file is made private before SQLite opens it, so its journal
        // and write-ahead log are private too.
        OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| StreamError::new(Reason::Index, format!("{}: {e}", path.display())))?;
        let conn = Connection::open(path).map_err(sql)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-16384;
             PRAGMA temp_store=FILE; PRAGMA busy_timeout=5000;",
        )
        .map_err(sql)?;
        let has_meta: bool = conn
            .query_row(
                "SELECT count(*) > 0 FROM sqlite_master WHERE name = 'meta'",
                [],
                |row| row.get(0),
            )
            .map_err(sql)?;
        let mut index = Index {
            conn,
            path: path.to_path_buf(),
            stored: Stored::default(),
        };
        if has_meta {
            let version = index.meta_int("version")?;
            if version != Some(VERSION) {
                return Err(StreamError::new(
                    Reason::Index,
                    "the index was built by another version",
                ));
            }
            index.stored = Stored {
                scripts: index.count("jsscript")?,
                blobs: index.count("blob")?,
                modules: index.count("module")?,
                instances: index.count("instance")?,
            };
        } else {
            index.conn.execute_batch(SCHEMA).map_err(sql)?;
            index.set_meta_int("version", VERSION)?;
        }
        Ok(index)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Empties the index: what a reader does when it was built from some
    /// other stream. The digests taken of the chunk files stay
    /// (`chunk_check`): each names the state of the file it is about.
    pub fn wipe(&mut self) -> Result<()> {
        self.conn
            .execute_batch(
                "DELETE FROM meta WHERE k NOT LIKE 'digest:%' OR v LIKE 'read:%';
                 DELETE FROM checkpoint; DELETE FROM blob;
                 DELETE FROM module; DELETE FROM instance; DELETE FROM jsfn; DELETE FROM jsscript;
                 DELETE FROM fn_stat; DELETE FROM site; DELETE FROM edge;
                 DELETE FROM call_site;
                 DELETE FROM segment; DELETE FROM event;",
            )
            .map_err(sql)?;
        self.stored = Stored::default();
        self.set_meta_int("version", VERSION)
    }

    fn count(&self, table: &str) -> Result<usize> {
        self.conn
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .map(|n| n as usize)
            .map_err(sql)
    }

    pub fn meta_int(&self, key: &str) -> Result<Option<i64>> {
        self.conn
            .query_row("SELECT v FROM meta WHERE k = ?1", [key], |r| r.get(0))
            .optional()
            .map_err(sql)
    }
    pub fn set_meta_int(&self, key: &str, value: i64) -> Result<()> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO meta VALUES (?1, ?2)",
                params![key, value],
            )
            .map(|_| ())
            .map_err(sql)
    }
    pub fn meta_text(&self, key: &str) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT v FROM meta WHERE k = ?1", [key], |r| r.get(0))
            .optional()
            .map_err(sql)
    }
    pub fn set_meta_text(&self, key: &str, value: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO meta VALUES (?1, ?2)",
                params![key, value],
            )
            .map(|_| ())
            .map_err(sql)
    }
    /// Every text entry whose key starts with `prefix`.
    pub fn meta_with_prefix(&self, prefix: &str) -> Result<Vec<(String, String)>> {
        let mut statement = self
            .conn
            .prepare("SELECT k, v FROM meta WHERE substr(k, 1, length(?1)) = ?1")
            .map_err(sql)?;
        let rows = statement
            .query_map([prefix], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(sql)?;
        rows.collect::<rusqlite::Result<_>>().map_err(sql)
    }
    pub fn clear_meta(&self, key: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM meta WHERE k = ?1", [key])
            .map(|_| ())
            .map_err(sql)
    }

    /// The last checkpoint stored, where a builder goes on.
    pub fn last_checkpoint(&self) -> Result<Option<Checkpoint>> {
        self.checkpoint_where("ORDER BY word DESC LIMIT 1", [])
    }
    /// The last checkpoint at or before `word`.
    pub fn checkpoint_before_word(&self, word: u64) -> Result<Option<Checkpoint>> {
        self.checkpoint_where("WHERE word <= ?1 ORDER BY word DESC LIMIT 1", [word as i64])
    }
    /// The last checkpoint whose step is before `step`, so every record that
    /// belongs to `step` is still ahead of it: a checkpoint at the step may
    /// stand after a return or a call that is reported at that step. The
    /// first checkpoint serves step 0.
    pub fn checkpoint_before_step(&self, step: u64) -> Result<Option<Checkpoint>> {
        match self.checkpoint_where(
            "WHERE step < ?1 ORDER BY step DESC, word DESC LIMIT 1",
            [step as i64],
        )? {
            Some(found) => Ok(Some(found)),
            None => self.checkpoint_where("ORDER BY word LIMIT 1", []),
        }
    }
    /// The first checkpoint after `word`, where a stretch ends.
    pub fn checkpoint_after_word(&self, word: u64) -> Result<Option<Checkpoint>> {
        self.checkpoint_where("WHERE word > ?1 ORDER BY word LIMIT 1", [word as i64])
    }

    fn checkpoint_where<P: rusqlite::Params>(
        &self,
        tail: &str,
        params: P,
    ) -> Result<Option<Checkpoint>> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row(
                &format!("SELECT snap FROM checkpoint {tail}"),
                params,
                |r| r.get(0),
            )
            .optional()
            .map_err(sql)?;
        blob.map(|bytes| decode_snapshot(&bytes).map(|snapshot| Checkpoint { snapshot }))
            .transpose()
    }

    pub fn checkpoint_count(&self) -> Result<u64> {
        self.count("checkpoint").map(|n| n as u64)
    }

    /// What `stream_begin` said, once the index has passed it.
    pub fn begin(&self) -> Result<Option<Begin>> {
        Ok(self.meta_text("begin")?.and_then(|text| {
            let n: Vec<u64> = text.split(',').filter_map(|p| p.parse().ok()).collect();
            (n.len() == 5).then(|| Begin {
                time: n[0],
                v8_version: n[1],
                flag_hash: n[2],
                coverage: n[3],
                version: n[4],
            })
        }))
    }

    /// Rebuilds the registry the index holds.
    pub fn load_registry(&self) -> Result<Registry> {
        let mut reg = Registry::default();
        reg.begin = self.begin()?;
        reg.bytecode_table = self.meta_int("bytecode_table")?.map(|n| n as u64);
        reg.applied_to = self.meta_int("applied_to")?.unwrap_or(0) as u64;
        let digest = |bytes: Vec<u8>| -> [u8; 32] {
            let mut out = [0u8; 32];
            let n = bytes.len().min(32);
            out[..n].copy_from_slice(&bytes[..n]);
            out
        };
        let mut stmt = self
            .conn
            .prepare("SELECT number, kind, len, begin, sha, units, lone FROM blob ORDER BY number")
            .map_err(sql)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(BlobInfo {
                    number: r.get::<_, i64>(0)? as u64,
                    kind: r.get::<_, i64>(1)? as u8,
                    len: r.get::<_, i64>(2)? as u64,
                    begin: r.get::<_, i64>(3)? as u64,
                    sha256: digest(r.get(4)?),
                    units: r.get::<_, Option<i64>>(5)?.map(|u| u as u64),
                    lone_surrogate: r.get::<_, i64>(6)? != 0,
                })
            })
            .map_err(sql)?;
        for row in rows {
            reg.blobs.push(row.map_err(sql)?);
        }
        let mut stmt = self
            .conn
            .prepare("SELECT number, sha, len, blob FROM module ORDER BY number")
            .map_err(sql)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(ModuleInfo {
                    number: r.get::<_, i64>(0)? as u32,
                    sha256: digest(r.get(1)?),
                    len: r.get::<_, i64>(2)? as u64,
                    blob: r.get::<_, i64>(3)? as u64,
                })
            })
            .map_err(sql)?;
        for row in rows {
            reg.modules.push(row.map_err(sql)?);
        }
        let mut stmt = self
            .conn
            .prepare("SELECT number, module, imports FROM instance ORDER BY number")
            .map_err(sql)?;
        let rows = stmt
            .query_map([], |r| {
                let bytes: Vec<u8> = r.get(2)?;
                let imports = bytes
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|c| {
                        let word = u64::from_le_bytes(*c);
                        if word == u64::MAX {
                            Import::Host
                        } else {
                            Import::Wasm {
                                instance: word as u32,
                                function: (word >> 32) as u32,
                            }
                        }
                    })
                    .collect();
                Ok(InstanceInfo {
                    number: r.get::<_, i64>(0)? as u32,
                    module: r.get::<_, i64>(1)? as u32,
                    imports,
                })
            })
            .map_err(sql)?;
        for row in rows {
            let instance = row.map_err(sql)?;
            reg.imports += instance.imports.len() as u64;
            reg.instances.push(instance);
        }
        let mut stmt = self
            .conn
            .prepare("SELECT number, script_id, literal_id, start, end, blob, flags FROM jsfn")
            .map_err(sql)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(JsFunction {
                    number: r.get::<_, i64>(0)? as u32,
                    script_id: r.get::<_, i64>(1)? as u32,
                    literal_id: r.get::<_, i64>(2)? as u32,
                    start: r.get::<_, i64>(3)? as u32,
                    end: r.get::<_, i64>(4)? as u32,
                    blob: r.get::<_, i64>(5)? as u64,
                    flags: r.get::<_, i64>(6)? as u64,
                })
            })
            .map_err(sql)?;
        for row in rows {
            let f = row.map_err(sql)?;
            let at = f.number as usize;
            if reg.functions.len() <= at {
                reg.functions.resize(at + 1, None);
            }
            reg.functions[at] = Some(f);
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, blob, units, name_blob, flags, word, origin FROM jsscript ORDER BY ord",
            )
            .map_err(sql)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(JsScript {
                    id: r.get::<_, i64>(0)? as u32,
                    blob: r.get::<_, i64>(1)? as u64,
                    units: r.get::<_, i64>(2)? as u64,
                    name_blob: r.get::<_, i64>(3)? as u64,
                    flags: r.get::<_, i64>(4)? as u64,
                    word: r.get::<_, i64>(5)? as u64,
                    origin: ScriptOrigin::from_word(r.get::<_, i64>(6)? as u64),
                })
            })
            .map_err(sql)?;
        for row in rows {
            reg.push_script(row.map_err(sql)?);
        }
        Ok(reg)
    }

    /// Writes one checkpoint and what was counted up to it, in one
    /// transaction.
    pub fn commit(&mut self, batch: &Batch, reg: &Registry) -> Result<()> {
        let tx = self.conn.transaction().map_err(sql)?;
        let snap = &batch.checkpoint.snapshot;
        tx.execute(
            "INSERT OR REPLACE INTO checkpoint VALUES (?1, ?2, ?3, ?4)",
            params![
                snap.pos.word as i64,
                snap.pos.bits as i64,
                snap.step as i64,
                encode_snapshot(snap)
            ],
        )
        .map_err(sql)?;
        for blob in &reg.blobs[self.stored.blobs.min(reg.blobs.len())..] {
            tx.execute(
                "INSERT OR REPLACE INTO blob VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    blob.number as i64,
                    blob.kind as i64,
                    blob.len as i64,
                    blob.begin as i64,
                    &blob.sha256[..],
                    blob.units.map(|u| u as i64),
                    blob.lone_surrogate as i64
                ],
            )
            .map_err(sql)?;
        }
        let from = self.stored.scripts.min(reg.scripts.len());
        for (at, script) in reg.scripts.iter().enumerate().skip(from) {
            tx.execute(
                "INSERT OR REPLACE INTO jsscript VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    at as i64,
                    script.id as i64,
                    script.blob as i64,
                    script.units as i64,
                    script.name_blob as i64,
                    script.flags as i64,
                    script.word as i64,
                    script.origin.to_word() as i64
                ],
            )
            .map_err(sql)?;
        }
        for module in &reg.modules[self.stored.modules.min(reg.modules.len())..] {
            tx.execute(
                "INSERT OR REPLACE INTO module VALUES (?1, ?2, ?3, ?4)",
                params![
                    module.number as i64,
                    &module.sha256[..],
                    module.len as i64,
                    module.blob as i64
                ],
            )
            .map_err(sql)?;
        }
        // An instance whose import list continued in a later record is
        // written again by the transaction that sees its last record.
        let from = self
            .stored
            .instances
            .saturating_sub(1)
            .min(reg.instances.len());
        for instance in &reg.instances[from..] {
            let mut bytes = Vec::with_capacity(instance.imports.len() * 8);
            for import in &instance.imports {
                let word = match import {
                    Import::Host => u64::MAX,
                    Import::Wasm { instance, function } => {
                        (*function as u64) << 32 | *instance as u64
                    }
                };
                bytes.extend_from_slice(&word.to_le_bytes());
            }
            tx.execute(
                "INSERT OR REPLACE INTO instance VALUES (?1, ?2, ?3)",
                params![instance.number as i64, instance.module as i64, bytes],
            )
            .map_err(sql)?;
        }
        for number in &batch.new_functions {
            if let Some(f) = reg.function(*number) {
                tx.execute(
                    "INSERT OR REPLACE INTO jsfn VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        f.number as i64,
                        f.script_id as i64,
                        f.literal_id as i64,
                        f.start as i64,
                        f.end as i64,
                        f.blob as i64,
                        f.flags as i64
                    ],
                )
                .map_err(sql)?;
            }
        }
        if let Some(begin) = reg.begin {
            tx.execute(
                "INSERT OR REPLACE INTO meta VALUES ('begin', ?1)",
                [format!(
                    "{},{},{},{},{}",
                    begin.time, begin.v8_version, begin.flag_hash, begin.coverage, begin.version
                )],
            )
            .map_err(sql)?;
        }
        if let Some(table) = reg.bytecode_table {
            tx.execute(
                "INSERT OR REPLACE INTO meta VALUES ('bytecode_table', ?1)",
                [table as i64],
            )
            .map_err(sql)?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO meta VALUES ('applied_to', ?1)",
            [reg.applied_to as i64],
        )
        .map_err(sql)?;
        tx.execute(
            "INSERT OR REPLACE INTO meta VALUES ('indexed_words', ?1)",
            [snap.pos.word as i64],
        )
        .map_err(sql)?;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO fn_stat VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT DO UPDATE SET entered = entered + excluded.entered,
                       steps = steps + excluded.steps",
                )
                .map_err(sql)?;
            for (key, stat) in &batch.stats.funcs {
                stmt.execute(params![
                    key.wasm as i64,
                    key.id as i64,
                    key.func as i64,
                    stat.entered as i64,
                    stat.steps as i64
                ])
                .map_err(sql)?;
            }
        }
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO site VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT DO UPDATE SET count = count + excluded.count",
                )
                .map_err(sql)?;
            for ((key, offset, outcome), count) in &batch.stats.sites {
                stmt.execute(params![
                    key.wasm as i64,
                    key.id as i64,
                    key.func as i64,
                    *offset as i64,
                    *outcome as i64,
                    *count as i64
                ])
                .map_err(sql)?;
            }
        }
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO edge VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT DO UPDATE SET count = count + excluded.count",
                )
                .map_err(sql)?;
            for ((caller, callee), count) in &batch.stats.edges {
                // 2 stands for the host or the top of the stack.
                let (cw, ci, cf) =
                    caller.map_or((2, 0, 0), |k| (k.wasm as i64, k.id as i64, k.func as i64));
                stmt.execute(params![
                    cw,
                    ci,
                    cf,
                    callee.wasm as i64,
                    callee.id as i64,
                    callee.func as i64,
                    *count as i64
                ])
                .map_err(sql)?;
            }
        }
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO call_site VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT DO UPDATE SET count = count + excluded.count",
                )
                .map_err(sql)?;
            for ((caller, offset, callee), count) in &batch.stats.calls {
                stmt.execute(params![
                    caller.wasm as i64,
                    caller.id as i64,
                    caller.func as i64,
                    *offset as i64,
                    callee.wasm as i64,
                    callee.id as i64,
                    callee.func as i64,
                    *count as i64
                ])
                .map_err(sql)?;
            }
        }
        if !batch.bloom.is_empty() {
            // At the end of the words, straight code runs on without a word of
            // its own: this checkpoint took the place of the one the stretch
            // began at, and the stretch before it is longer now.
            let at: Option<i64> = tx
                .query_row(
                    "SELECT max(word) FROM checkpoint WHERE word < ?1",
                    [snap.pos.word as i64],
                    |r| r.get(0),
                )
                .map_err(sql)?;
            let at = at.unwrap_or(0).min(batch.segment as i64);
            let held: Option<Vec<u8>> = tx
                .query_row("SELECT bloom FROM segment WHERE word = ?1", [at], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(sql)?;
            let mut bits = batch.bloom.bits.clone();
            for (bit, held) in bits.iter_mut().zip(held.unwrap_or_default()) {
                *bit |= held;
            }
            tx.execute(
                "INSERT OR REPLACE INTO segment VALUES (?1, ?2)",
                params![at, bits],
            )
            .map_err(sql)?;
        }
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT OR REPLACE INTO event VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                )
                .map_err(sql)?;
            for e in &batch.events {
                stmt.execute(params![
                    e.process_id as i64,
                    e.sequence as i64,
                    e.word as i64,
                    e.step as i64,
                    e.category as i64,
                    e.kind as i64,
                    e.thread_id as i64,
                    e.time_ns as i64
                ])
                .map_err(sql)?;
            }
        }
        tx.commit().map_err(sql)?;
        self.stored = Stored {
            scripts: reg.scripts.len(),
            blobs: reg.blobs.len(),
            modules: reg.modules.len(),
            instances: reg.instances.len(),
        };
        Ok(())
    }

    /// The stretch that starts at `word` and its filter, if any function ran
    /// in it.
    pub fn bloom_at(&self, word: u64) -> Result<Option<Bloom>> {
        let bytes: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT bloom FROM segment WHERE word = ?1",
                [word as i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql)?;
        Ok(bytes.and_then(Bloom::from_bytes))
    }

    /// Checkpoint words in order, from `first`, for a search that visits the
    /// stretches one after another.
    pub fn checkpoint_words(&self, first: u64, limit: usize) -> Result<Vec<u64>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT word FROM checkpoint WHERE word >= ?1 ORDER BY word LIMIT ?2")
            .map_err(sql)?;
        let rows = stmt
            .query_map(params![first as i64, limit as i64], |r| r.get::<_, i64>(0))
            .map_err(sql)?;
        rows.map(|r| r.map(|w| w as u64).map_err(sql)).collect()
    }

    pub fn fn_stat(&self, key: FuncKey) -> Result<Option<FnStat>> {
        self.conn
            .query_row(
                "SELECT entered, steps FROM fn_stat WHERE wasm = ?1 AND id = ?2 AND func = ?3",
                params![key.wasm as i64, key.id as i64, key.func as i64],
                |r| {
                    Ok(FnStat {
                        entered: r.get::<_, i64>(0)? as u64,
                        steps: r.get::<_, i64>(1)? as u64,
                    })
                },
            )
            .optional()
            .map_err(sql)
    }

    /// Functions by times entered, then by key, after `after`.
    pub fn functions(
        &self,
        wasm: Option<bool>,
        id: Option<u32>,
        after: Option<FuncKey>,
        limit: usize,
    ) -> Result<Vec<(FuncKey, FnStat)>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT wasm, id, func, entered, steps FROM fn_stat
                 WHERE (?1 IS NULL OR wasm = ?1) AND (?2 IS NULL OR id = ?2)
                   AND (wasm, id, func) > (?3, ?4, ?5)
                 ORDER BY wasm, id, func LIMIT ?6",
            )
            .map_err(sql)?;
        let after = after.map_or((-1i64, 0i64, 0i64), |k| {
            (k.wasm as i64, k.id as i64, k.func as i64)
        });
        let rows = stmt
            .query_map(
                params![
                    wasm.map(|w| w as i64),
                    id.map(|i| i as i64),
                    after.0,
                    after.1,
                    after.2,
                    limit as i64
                ],
                |r| {
                    Ok((
                        FuncKey {
                            wasm: r.get::<_, i64>(0)? != 0,
                            id: r.get::<_, i64>(1)? as u32,
                            func: r.get::<_, i64>(2)? as u32,
                        },
                        FnStat {
                            entered: r.get::<_, i64>(3)? as u64,
                            steps: r.get::<_, i64>(4)? as u64,
                        },
                    ))
                },
            )
            .map_err(sql)?;
        rows.map(|r| r.map_err(sql)).collect()
    }

    /// Every counted outcome of the sites of one function.
    pub fn sites(&self, key: FuncKey) -> Result<Vec<(u32, u32, u64)>> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT off, outcome, count FROM site
                 WHERE wasm = ?1 AND id = ?2 AND func = ?3 ORDER BY off, outcome",
            )
            .map_err(sql)?;
        let rows = stmt
            .query_map(
                params![key.wasm as i64, key.id as i64, key.func as i64],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)? as u32,
                        r.get::<_, i64>(1)? as u32,
                        r.get::<_, i64>(2)? as u64,
                    ))
                },
            )
            .map_err(sql)?;
        rows.map(|r| r.map_err(sql)).collect()
    }

    /// Functions that called at least `least` different functions from one
    /// place, or took at least `least` different decisions, the ones that did
    /// so most often first.
    pub fn varied_functions(&self, least: usize) -> Result<Vec<FuncKey>> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT wasm, id, func, max(n) AS most FROM (
                   SELECT c_wasm AS wasm, c_id AS id, c_func AS func, sum(count) AS n
                     FROM call_site GROUP BY c_wasm, c_id, c_func, off HAVING count(*) >= ?1
                   UNION ALL
                   SELECT wasm, id, func, sum(count) AS n
                     FROM site GROUP BY wasm, id, func HAVING count(*) >= ?1)
                 GROUP BY wasm, id, func ORDER BY most DESC, wasm, id, func",
            )
            .map_err(sql)?;
        let rows = stmt
            .query_map(params![least as i64], |r| {
                Ok(FuncKey {
                    wasm: r.get::<_, i64>(0)? != 0,
                    id: r.get::<_, i64>(1)? as u32,
                    func: r.get::<_, i64>(2)? as u32,
                })
            })
            .map_err(sql)?;
        rows.map(|r| r.map_err(sql)).collect()
    }

    /// What each call site of a function entered: site offset, callee, times.
    pub fn call_sites(&self, key: FuncKey) -> Result<Vec<(u32, FuncKey, u64)>> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT off, d_wasm, d_id, d_func, count FROM call_site
                 WHERE c_wasm = ?1 AND c_id = ?2 AND c_func = ?3
                 ORDER BY off, d_wasm, d_id, d_func",
            )
            .map_err(sql)?;
        let rows = stmt
            .query_map(
                params![key.wasm as i64, key.id as i64, key.func as i64],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)? as u32,
                        FuncKey {
                            wasm: r.get::<_, i64>(1)? != 0,
                            id: r.get::<_, i64>(2)? as u32,
                            func: r.get::<_, i64>(3)? as u32,
                        },
                        r.get::<_, i64>(4)? as u64,
                    ))
                },
            )
            .map_err(sql)?;
        rows.map(|r| r.map_err(sql)).collect()
    }

    /// Callers of a function (`callers`) or its callees, most frequent first.
    pub fn edges(
        &self,
        key: FuncKey,
        callers: bool,
        limit: usize,
    ) -> Result<Vec<(Option<FuncKey>, u64)>> {
        let query = if callers {
            "SELECT c_wasm, c_id, c_func, count FROM edge
             WHERE d_wasm = ?1 AND d_id = ?2 AND d_func = ?3 ORDER BY count DESC LIMIT ?4"
        } else {
            "SELECT d_wasm, d_id, d_func, count FROM edge
             WHERE c_wasm = ?1 AND c_id = ?2 AND c_func = ?3 ORDER BY count DESC LIMIT ?4"
        };
        let mut stmt = self.conn.prepare_cached(query).map_err(sql)?;
        let rows = stmt
            .query_map(
                params![
                    key.wasm as i64,
                    key.id as i64,
                    key.func as i64,
                    limit as i64
                ],
                |r| {
                    let wasm: i64 = r.get(0)?;
                    let key = (wasm != 2).then(|| FuncKey {
                        wasm: wasm != 0,
                        id: r.get::<_, i64>(1).unwrap_or(0) as u32,
                        func: r.get::<_, i64>(2).unwrap_or(0) as u32,
                    });
                    Ok((key, r.get::<_, i64>(3)? as u64))
                },
            )
            .map_err(sql)?;
        rows.map(|r| r.map_err(sql)).collect()
    }

    /// Where an event copy stands, by the process and sequence it carries.
    pub fn event(&self, process_id: u32, sequence: u64) -> Result<Option<EventRow>> {
        self.conn
            .query_row(
                "SELECT word, step, category, type, thread_id, time_ns FROM event
                 WHERE process_id = ?1 AND sequence = ?2",
                params![process_id as i64, sequence as i64],
                |r| {
                    Ok(EventRow {
                        process_id,
                        sequence,
                        word: r.get::<_, i64>(0)? as u64,
                        step: r.get::<_, i64>(1)? as u64,
                        category: r.get::<_, i64>(2)? as u16,
                        kind: r.get::<_, i64>(3)? as u16,
                        thread_id: r.get::<_, i64>(4)? as u32,
                        time_ns: r.get::<_, i64>(5)? as u64,
                    })
                },
            )
            .optional()
            .map_err(sql)
    }

    pub fn event_count(&self) -> Result<u64> {
        self.count("event").map(|n| n as u64)
    }
}

fn remove_files(path: &Path) {
    let _ = std::fs::remove_file(path);
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        let _ = std::fs::remove_file(name);
    }
}

fn put_frame(out: &mut Vec<u8>, f: &Frame) {
    out.push((f.kind == FrameKind::Js) as u8);
    out.extend_from_slice(&f.flags.to_le_bytes());
    out.push(f.route);
    out.extend_from_slice(&f.id.to_le_bytes());
    out.extend_from_slice(&f.func.to_le_bytes());
    out.extend_from_slice(&f.pc.to_le_bytes());
    out.extend_from_slice(&f.realm.to_le_bytes());
}

fn encode_snapshot(s: &Snapshot) -> Vec<u8> {
    let mut out = Vec::with_capacity(64 + s.frames.len() * 24);
    out.push(5);
    out.extend_from_slice(&s.pos.word.to_le_bytes());
    out.extend_from_slice(&s.pos.bits.to_le_bytes());
    out.extend_from_slice(&s.step.to_le_bytes());
    out.extend_from_slice(&s.last_realm.to_le_bytes());
    out.push(s.realm_named as u8);
    out.extend_from_slice(&s.ended.unwrap_or(u64::MAX).to_le_bytes());
    out.extend_from_slice(&(s.frames.len() as u32).to_le_bytes());
    for f in &s.frames {
        put_frame(&mut out, f);
    }
    out.extend_from_slice(&(s.suspended.len() as u32).to_le_bytes());
    for (number, frames) in &s.suspended {
        out.extend_from_slice(&number.to_le_bytes());
        out.extend_from_slice(&(frames.len() as u32).to_le_bytes());
        for f in frames {
            put_frame(&mut out, f);
        }
    }
    let put = |out: &mut Vec<u8>, v: u64| out.extend_from_slice(&v.to_le_bytes());
    put(&mut out, s.skipped.records);
    match s.skipped.first {
        Some((word, kind, sub)) => {
            out.push(1);
            put(&mut out, word);
            out.push(kind);
            out.push(sub.is_some() as u8);
            out.extend_from_slice(&sub.unwrap_or(0).to_le_bytes());
        }
        None => out.push(0),
    }
    match s.skipped.uncovered {
        Some((word, reason)) => {
            out.push(1);
            put(&mut out, word);
            put(&mut out, reason);
        }
        None => out.push(0),
    }
    let i = &s.inputs;
    for v in [
        i.records,
        i.entities,
        i.crossings,
        i.lost,
        i.places,
        i.place,
        i.wasm_call,
        i.wasm_named,
    ] {
        put(&mut out, v);
    }
    match i.first_lost {
        Some((word, reason)) => {
            out.push(1);
            put(&mut out, word);
            out.push(reason);
        }
        None => out.push(0),
    }
    for v in i.marks {
        put(&mut out, v);
    }
    match i.first_mark {
        Some((word, reason)) => {
            out.push(1);
            put(&mut out, word);
            out.push(reason);
        }
        None => out.push(0),
    }
    put(&mut out, i.undescribed);
    put(&mut out, i.unread_own);
    put(&mut out, i.shared_buffers);
    put(&mut out, i.dropped);
    match i.first_dropped {
        Some(word) => {
            out.push(1);
            put(&mut out, word);
        }
        None => out.push(0),
    }
    match i.more {
        Some(m) => {
            out.push(1);
            out.push(m.kind);
            put(&mut out, m.at);
            out.push(m.full as u8 | (m.straddle as u8) << 1 | (m.last3 as u8) << 2);
            let (tag, a, b) = m.tail.to_parts();
            out.push(tag);
            put(&mut out, a);
            put(&mut out, b);
        }
        None => out.push(0),
    }
    match i.group {
        Some(g) => {
            out.push(1);
            put(&mut out, g.entity);
            out.push(g.kind);
            put(&mut out, g.reach);
        }
        None => out.push(0),
    }
    out.extend_from_slice(&(i.open.len() as u32).to_le_bytes());
    for open in &i.open {
        put(
            &mut out,
            match open {
                Open::Call(callback) => *callback,
                Open::Enter => u64::MAX,
            },
        );
    }
    out
}

struct Take<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Take<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let slice = self
            .bytes
            .get(self.at..self.at + n)
            .ok_or_else(|| StreamError::new(Reason::Index, "a checkpoint is not a snapshot"))?;
        self.at += n;
        Ok(slice)
    }
}

fn read_frame<'a>(take: &mut impl FnMut(usize) -> Result<&'a [u8]>) -> Result<Frame> {
    let kind = if take(1)?[0] != 0 {
        FrameKind::Js
    } else {
        FrameKind::Wasm
    };
    let flags = u16::from_le_bytes(take(2)?.try_into().unwrap());
    let route = take(1)?[0];
    let id = u32::from_le_bytes(take(4)?.try_into().unwrap());
    let func = u32::from_le_bytes(take(4)?.try_into().unwrap());
    let pc = u32::from_le_bytes(take(4)?.try_into().unwrap());
    let realm = u64::from_le_bytes(take(8)?.try_into().unwrap());
    Ok(Frame {
        kind,
        flags,
        route,
        id,
        func,
        pc,
        realm,
    })
}

fn decode_snapshot(bytes: &[u8]) -> Result<Snapshot> {
    let bad = || StreamError::new(Reason::Index, "a checkpoint is not a snapshot");
    let mut reader = Take { bytes, at: 0 };
    let mut take = |n: usize| reader.take(n);
    if take(1)?[0] != 5 {
        return Err(bad());
    }
    let u64_ = |b: &[u8]| u64::from_le_bytes(b.try_into().unwrap());
    let u32_ = |b: &[u8]| u32::from_le_bytes(b.try_into().unwrap());
    let word = u64_(take(8)?);
    let bits = u32_(take(4)?);
    let step = u64_(take(8)?);
    let last_realm = u64_(take(8)?);
    let realm_named = take(1)?[0] != 0;
    let ended = match u64_(take(8)?) {
        u64::MAX => None,
        e => Some(e),
    };
    let n = u32_(take(4)?) as usize;
    if n > 1 << 20 {
        return Err(bad());
    }
    let mut frames = Vec::with_capacity(n);
    for _ in 0..n {
        frames.push(read_frame(&mut take)?);
    }
    let stacks = u32_(take(4)?) as usize;
    if stacks > 1 << 22 {
        return Err(bad());
    }
    let mut suspended = Vec::with_capacity(stacks);
    for _ in 0..stacks {
        let number = u64_(take(8)?);
        let count = u32_(take(4)?) as usize;
        if count > 1 << 20 {
            return Err(bad());
        }
        let mut aside = Vec::with_capacity(count);
        for _ in 0..count {
            aside.push(read_frame(&mut take)?);
        }
        suspended.push((number, aside));
    }
    let mut skipped = Skipped {
        records: u64_(take(8)?),
        first: None,
        uncovered: None,
    };
    if take(1)?[0] != 0 {
        let word = u64_(take(8)?);
        let kind = take(1)?[0];
        let has_sub = take(1)?[0] != 0;
        let sub = u32_(take(4)?);
        skipped.first = Some((word, kind, has_sub.then_some(sub)));
    }
    if take(1)?[0] != 0 {
        let word = u64_(take(8)?);
        skipped.uncovered = Some((word, u64_(take(8)?)));
    }
    let mut inputs = Inputs {
        records: u64_(take(8)?),
        entities: u64_(take(8)?),
        crossings: u64_(take(8)?),
        lost: u64_(take(8)?),
        places: u64_(take(8)?),
        place: u64_(take(8)?),
        wasm_call: u64_(take(8)?),
        wasm_named: u64_(take(8)?),
        ..Inputs::default()
    };
    if take(1)?[0] != 0 {
        let word = u64_(take(8)?);
        inputs.first_lost = Some((word, take(1)?[0]));
    }
    for mark in &mut inputs.marks {
        *mark = u64_(take(8)?);
    }
    if take(1)?[0] != 0 {
        let word = u64_(take(8)?);
        inputs.first_mark = Some((word, take(1)?[0]));
    }
    inputs.undescribed = u64_(take(8)?);
    inputs.unread_own = u64_(take(8)?);
    inputs.shared_buffers = u64_(take(8)?);
    inputs.dropped = u64_(take(8)?);
    if take(1)?[0] != 0 {
        inputs.first_dropped = Some(u64_(take(8)?));
    }
    if take(1)?[0] != 0 {
        let kind = take(1)?[0];
        let at = u64_(take(8)?);
        let bits = take(1)?[0];
        let tag = take(1)?[0];
        let (a, b) = (u64_(take(8)?), u64_(take(8)?));
        let tail = Tail::from_parts(tag, a, b).ok_or_else(bad)?;
        inputs.more = Some(More {
            kind,
            at,
            full: bits & 1 != 0,
            tail,
            straddle: bits & 2 != 0,
            last3: bits & 4 != 0,
        });
    }
    if take(1)?[0] != 0 {
        let entity = u64_(take(8)?);
        let kind = take(1)?[0];
        let reach = u64_(take(8)?);
        inputs.group = Some(Group {
            entity,
            kind,
            reach,
        });
    }
    let open = u32_(take(4)?) as usize;
    if open > 1 << 26 {
        return Err(bad());
    }
    for _ in 0..open {
        inputs.open.push(match u64_(take(8)?) {
            u64::MAX => Open::Enter,
            callback => Open::Call(callback),
        });
    }
    Ok(Snapshot {
        pos: Pos::new(word, bits),
        step,
        last_realm,
        realm_named,
        ended,
        frames,
        suspended,
        skipped,
        inputs,
    })
}
