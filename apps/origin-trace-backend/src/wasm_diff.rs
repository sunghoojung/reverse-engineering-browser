//! Function matching between two captured Wasm modules.
//!
//! Each function gets two fingerprints computed from its declared body: a
//! normalized body hash that survives renumbering, and a coarser structural
//! fingerprint. Matching then runs in a fixed order (import names,
//! byte-identical, normalized-identical, export names, call-graph
//! propagation, structural similarity) and never forces a one-to-one pick between tied
//! candidates. Every result is a correspondence hypothesis with its method and
//! score, keyed by each side's module SHA-256 and function index. Nothing here
//! executes either module, and no instruction text or constant value leaves
//! this module: the report is structure only.
//!
//! A comparison of modules of any size runs whole. A cap on similarity
//! scores bounds the matching passes, and cancellation, checked inside every
//! body and every loop that can grow with the module, stops the work once the
//! request is gone. A step the score cap stops leaves its functions
//! unclassified rather than guessed.
mod analyze;
mod fingerprint;
mod matcher;
mod propagation;
mod report;
mod structural;

use crate::{
    error::{Error, Result},
    evidence, validation,
};
use report::{compare_with, render};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

pub use report::{Page, requested_statuses};

/// Bumped whenever a normalization rule, a structural input or the decoder
/// spelling a fingerprint depends on changes, so a stored fingerprint is never
/// compared with one computed under different rules.
pub const FINGERPRINT_VERSION: u32 = 1;
/// Web engines reject a body above this size, so a longer one cannot have run.
const MAX_BODY_BYTES: usize = 7_654_321;
/// Web engines reject a function with more locals than this.
const MAX_LOCALS: usize = 50_000;
/// Similarity scores computed by propagation and the structural pass together.
const MAX_COMPARISONS: u64 = 4_000_000;
/// Nearest-size candidates scored for one function in the structural pass.
/// Fewer are scored when the comparisons left, shared by every open function,
/// cannot pay for this many, so the pass can still finish.
const MAX_CANDIDATES: usize = 64;
/// Below this many candidates each, a mutual best says too little, and the
/// pass is not run.
const MIN_CANDIDATES: usize = 4;
/// Open callees or callers of a matched pair compared with each other. A hub
/// called from more places proposes nothing, so one function called from
/// everywhere cannot make propagation quadratic.
const MAX_NEIGHBOURHOOD: usize = 64;
/// Rounds of exact matching between propagation steps: a later round only
/// resolves ties whose other members propagation matched meanwhile.
const MAX_EXACT_ROUNDS: usize = 4;
/// Instructions decoded between two cancellation checks inside one body.
const CHECK_EVERY: u32 = 4096;
/// What a cancelled request names.
const WHAT: &str = "WASM comparison";
const SIMILARITY_THRESHOLD: f64 = 0.75;
/// A propagated match must still look like the function it claims to be.
const PROPAGATION_FLOOR: f64 = 0.5;
/// Two candidates whose scores differ by less than this are a tie.
const TIE_MARGIN: f64 = 0.01;
/// Constants and memory offsets below this are kept even inside the static
/// data span: small integers are far more often counts and flags than
/// addresses, and common toolchains place static data at or above 1,024.
const MIN_ADDRESS: u64 = 1024;
const MAX_NAME_BYTES: usize = 128;
const MAX_TYPE_TEXT: usize = 256;
pub const PAGE_MAX_ROWS: usize = 1000;
pub const PAGE_DEFAULT_ROWS: usize = 200;
/// A page's whole document, pretty-printed as the MCP server measures it,
/// stays below this, which leaves room under the 131,072-byte inline limit.
const PAGE_BYTES: usize = 122_880;
/// The MCP server's inline limit, which a page must stay under.
const _: () = assert!(PAGE_BYTES < 131_072);
/// Reports kept so paging a comparison does not repeat it.
const CACHED_REPORTS: usize = 2;
const NONE: u32 = u32::MAX;

/// Row statuses in page order: what changed first, then what stayed.
const STATUSES: [&str; 7] = [
    "changed",
    "added",
    "removed",
    "ambiguous",
    "unclassified",
    "renumbered",
    "identical",
];
const CHANGED: u8 = 0;
const ADDED: u8 = 1;
const REMOVED: u8 = 2;
const AMBIGUOUS: u8 = 3;
const UNCLASSIFIED: u8 = 4;
const RENUMBERED: u8 = 5;
const IDENTICAL: u8 = 6;

pub(crate) const METHODS: [&str; 7] = [
    "identical",
    "normalized",
    "import_name",
    "export_name",
    "name",
    "call_graph",
    "structural",
];
const BY_BYTES: u8 = 0;
const BY_NORMALIZED: u8 = 1;
const BY_IMPORT: u8 = 2;
const BY_EXPORT: u8 = 3;
const BY_NAME: u8 = 4;
const BY_CALL_GRAPH: u8 = 5;
const BY_STRUCTURE: u8 = 6;

/// Opcode classes for the histogram, in the order the contract lists them.
const CATEGORIES: usize = 17;

/// Steps the budget can stop, named in omissions and in test hooks.
const FINGERPRINTING: &str = "fingerprinting";
const EXACT: &str = "exact matching";
const PROPAGATION: &str = "call-graph propagation";
const STRUCTURAL: &str = "structural matching";
const PARSING: &str = "section parsing";

fn bad(error: wasmparser::BinaryReaderError) -> Error {
    Error::protocol(format!("WASM decoding failed: {error}"))
}

/// FNV-1a: a fixed, documented hash for the small structural inputs, so a
/// fingerprint does not depend on a hasher's per-process seed.
fn fnv(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn first8(digest: &[u8]) -> u64 {
    u64::from_be_bytes(digest[..8].try_into().expect("digest prefix"))
}

/// A name stays one inert line of bounded text, whatever the module supplied.
fn bounded(name: &str) -> String {
    let mut text = String::new();
    for character in name.chars().flat_map(char::escape_debug) {
        if text.len() + character.len_utf8() > MAX_NAME_BYTES {
            text.push_str("...");
            break;
        }
        text.push(character);
    }
    text
}

/// The work limits. Production uses [`Limits::DEFAULT`]; tests shrink them,
/// or name a step whose next check stops, so every truncation path is covered
/// without depending on how fast the machine is.
#[derive(Clone, Copy)]
struct Limits {
    max_comparisons: u64,
    /// Stops `step` at its check after this many of its own checks passed.
    stop_in: Option<(&'static str, u64)>,
    /// Stops at the check after this many, wherever it falls.
    stop_after_checks: Option<u64>,
}

impl Limits {
    const DEFAULT: Self = Self {
        max_comparisons: MAX_COMPARISONS,
        stop_in: None,
        stop_after_checks: None,
    };
}

/// The shared budget. Once a check fails it stays failed, and `stopped` says
/// which step stopped and why. `started` only times the report.
struct Budget<'c> {
    started: Instant,
    cancelled: &'c AtomicBool,
    limits: Limits,
    comparisons: u64,
    checks: u64,
    /// Checks made by the step `limits.stop_in` names.
    step_checks: u64,
    stopped: Option<(&'static str, &'static str)>,
}

impl<'c> Budget<'c> {
    fn new(limits: Limits, cancelled: &'c AtomicBool) -> Self {
        Self {
            started: Instant::now(),
            cancelled,
            limits,
            comparisons: 0,
            checks: 0,
            step_checks: 0,
            stopped: None,
        }
    }
    /// Whether `step` must stop now.
    fn late(&mut self, step: &'static str) -> bool {
        self.checks += 1;
        let named = self.limits.stop_in.filter(|(name, _)| *name == step);
        if named.is_some() {
            self.step_checks += 1;
        }
        if self.stopped.is_none() {
            if named.is_some_and(|(_, after)| self.step_checks > after)
                || self
                    .limits
                    .stop_after_checks
                    .is_some_and(|n| self.checks > n)
            {
                self.stopped = Some((step, "test stop"));
            } else if self.cancelled.load(Ordering::Relaxed) {
                self.stopped = Some((step, "cancellation"));
            }
        }
        self.stopped.is_some()
    }
    /// Takes one similarity score from the cap; false once the cap is spent.
    fn score(&mut self, step: &'static str) -> bool {
        if self.stopped.is_some() {
            return false;
        }
        if self.comparisons >= self.limits.max_comparisons {
            self.stopped = Some((step, "comparison limit"));
            return false;
        }
        self.comparisons += 1;
        true
    }
}

/// Structure that survives renaming and renumbering, used for the coarse
/// fingerprint and for similarity scores.
#[derive(Clone, Default)]
struct Shape {
    histogram: [u32; CATEGORIES],
    instructions: u32,
    blocks: u32,
    loops: u32,
    branches: u32,
    calls: u32,
    callees: u32,
    skeleton: u64,
}

/// An import's identity: its names, and its position among the imports that
/// share them, so a module that imports `env.f` twice still pairs each one.
#[derive(Clone)]
struct Import {
    module: String,
    name: String,
    /// Position among imports with the same names and signature.
    same_signature: u32,
    /// Position among imports with the same names.
    same_name: u32,
}

struct Func {
    index: u32,
    import: Option<Import>,
    start: usize,
    end: usize,
    ty: u32,
    signature: u64,
    export: Option<String>,
    section_name: Option<String>,
    body: [u8; 16],
    /// Whether the body names nothing by an index that can renumber: no
    /// call, function reference, global, table, element, data segment, tag,
    /// type index or static data address. Only such a body's bytes mean the
    /// same thing in both modules.
    pure: bool,
    normalized: u64,
    /// Where each static data address points, as data segment and offset in
    /// it, so a relocation can be told from a changed constant.
    addresses: u64,
    structure: u64,
    shape: Shape,
    /// Direct call targets in call-site order.
    calls: Vec<u32>,
    /// `ref.func` targets in instruction order.
    refs: Vec<u32>,
    /// The same targets, sorted and distinct.
    callees: Vec<u32>,
}

/// The sections that give meaning to the indices a body names: types,
/// imports, function types, tables, memories, globals, elements, data, the
/// data count and tags. The code section is not one of them.
const INDEX_SECTIONS: [u8; 10] = [1, 2, 3, 4, 5, 6, 9, 11, 12, 13];

/// The bytes-pass key: a defined, index-free body and its signature.
fn bytes_key(f: &Func) -> Option<(u64, [u8; 16])> {
    (f.import.is_none() && f.pure).then_some((f.signature, f.body))
}

struct Module {
    imported: u32,
    defined: u32,
    funcs: Vec<Func>,
    callers: Vec<Vec<u32>>,
    type_text: Vec<String>,
    /// Functions the budget stopped before they were fingerprinted.
    truncated: bool,
    /// Each `INDEX_SECTIONS` section's id and byte range, in module order.
    index_sections: Vec<(u8, std::ops::Range<usize>)>,
}

impl Module {
    fn declared(&self) -> usize {
        self.imported as usize + self.defined as usize
    }
}

/// One ambiguous group: functions on both sides that tie, with the method
/// that tied them. Every member is its own row, so paging reaches them all.
struct Group {
    method: u8,
    score: f64,
    a: Vec<u32>,
    b: Vec<u32>,
}

#[derive(Clone)]
struct Row {
    status: u8,
    method: Option<u8>,
    score: f64,
    a: Option<u32>,
    b: Option<u32>,
    group: Option<u32>,
}

struct Matcher<'m> {
    a: &'m Module,
    b: &'m Module,
    a_to_b: Vec<u32>,
    b_to_a: Vec<u32>,
    method: Vec<(u8, f64)>,
    grouped_a: Vec<bool>,
    grouped_b: Vec<bool>,
    groups: Vec<Group>,
    budget: Budget<'m>,
    /// A matched pair whose positional proposals were already made.
    positional_done: Vec<bool>,
    /// Similarity scores already paid for during propagation.
    scores: HashMap<(u32, u32), f64>,
    structural_incomplete: bool,
    /// Whether both modules' `INDEX_SECTIONS` are byte-equal, so every
    /// global, type, table, element, data or tag index means the same item
    /// in both.
    same_index_space: bool,
}

/// What a page needs of one function after matching; call lists are dropped.
struct Side {
    index: u32,
    start: usize,
    end: usize,
    import: Option<(String, String)>,
    name: Option<String>,
    ty: u32,
    instructions: u32,
    normalized: u64,
    structure: u64,
}

struct Report {
    a: Value,
    b: Value,
    a_sides: Vec<Side>,
    b_sides: Vec<Side>,
    a_types: Vec<String>,
    b_types: Vec<String>,
    rows: Vec<Row>,
    /// Member counts of each ambiguous group, by group id.
    groups: Vec<(usize, usize)>,
    summary: Value,
    omissions: Vec<String>,
    complete: bool,
}

static REPORTS: Mutex<Vec<(String, Arc<Report>)>> = Mutex::new(Vec::new());

fn record(root: &Path, id: &str) -> Result<Value> {
    validation::canonical(&json!(id), 64, true, "Artifact ID")?;
    let record = evidence::find_artifact(root, id)?;
    if record["kind"] != "wasm" {
        return Err(Error::bad("Artifact is not WebAssembly"));
    }
    Ok(record)
}

/// Compares two captured modules and returns one page of the match table.
///
/// Modules of any size are compared with no deadline; `cancelled` stops the
/// work when the request goes away. A report is cached in this process by
/// both artifact IDs and SHA-256 digests, so paging the same pair does not
/// repeat the comparison. A report the score cap left partial is cached too:
/// the cap stops at the same point every time.
pub fn diff(
    root: &Path,
    a_id: &str,
    b_id: &str,
    page: &Page,
    cancelled: &AtomicBool,
) -> Result<Value> {
    diff_with(root, a_id, b_id, page, Limits::DEFAULT, cancelled)
}

fn diff_with(
    root: &Path,
    a_id: &str,
    b_id: &str,
    page: &Page,
    limits: Limits,
    cancelled: &AtomicBool,
) -> Result<Value> {
    let report = report(root, a_id, b_id, limits, cancelled)?;
    render(&report, page)
}

/// One matched or unmatched function of module A, for a caller that acts on
/// the match table instead of showing it.
pub(crate) struct Pairing {
    pub(crate) status: &'static str,
    pub(crate) method: Option<&'static str>,
    pub(crate) a: u32,
    pub(crate) b: Option<u32>,
}
pub(crate) struct Pairings {
    pub(crate) a_sha256: Value,
    pub(crate) b_sha256: Value,
    /// Whether every function was compared.
    pub(crate) complete: bool,
    pub(crate) rows: Vec<Pairing>,
}
/// The whole table `diff` pages, A's side of it.
pub(crate) fn pairings(
    root: &Path,
    a_id: &str,
    b_id: &str,
    cancelled: &AtomicBool,
) -> Result<Pairings> {
    let report = report(root, a_id, b_id, Limits::DEFAULT, cancelled)?;
    Ok(Pairings {
        a_sha256: report.a["sha256"].clone(),
        b_sha256: report.b["sha256"].clone(),
        complete: report.complete,
        rows: report
            .rows
            .iter()
            .filter_map(|row| {
                Some(Pairing {
                    status: STATUSES[row.status as usize],
                    method: row.method.map(|method| METHODS[method as usize]),
                    a: row.a?,
                    b: row.b,
                })
            })
            .collect(),
    })
}

fn report(
    root: &Path,
    a_id: &str,
    b_id: &str,
    limits: Limits,
    cancelled: &AtomicBool,
) -> Result<Arc<Report>> {
    if a_id == b_id {
        return Err(Error::bad("Compare two different artifacts"));
    }
    let a = record(root, a_id)?;
    let b = record(root, b_id)?;
    // The store is part of the key: two stores can hold the same IDs.
    let key = format!(
        "{}:{a_id}:{}:{b_id}:{}",
        root.display(),
        a["sha256"],
        b["sha256"]
    );
    let cached = REPORTS.lock().ok().and_then(|reports| {
        reports
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, r)| r.clone())
    });
    let report = match cached {
        Some(report) => report,
        None => {
            let a_bytes = evidence::read(root, &a)?;
            let b_bytes = evidence::read(root, &b)?;
            let meta = |record: &Value, bytes: &[u8]| {
                json!({"artifact_id": record["artifact_id"], "sha256": record["sha256"],
                    "session_id": record["session_id"], "byte_size": bytes.len()})
            };
            let report = Arc::new(compare_with(
                &a_bytes,
                &b_bytes,
                meta(&a, &a_bytes),
                meta(&b, &b_bytes),
                limits,
                cancelled,
            )?);
            if let Ok(mut reports) = REPORTS.lock() {
                reports.retain(|(k, _)| *k != key);
                reports.push((key, report.clone()));
                while reports.len() > CACHED_REPORTS {
                    reports.remove(0);
                }
            }
            report
        }
    };
    Ok(report)
}

#[cfg(test)]
mod tests;
