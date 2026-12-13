//! The complete value-flow slice for one Wasm instruction operand or one
//! local, `wasm-value-flow-v2` (protocol/wasm-value-flow-v2.md), and the
//! direct call sites of one function, `wasm-call-sites-v1`.
//!
//! The def-use graph of each function comes from [`crate::wasm_def_use`], the
//! slice from [`crate::wasm_value_slice`], function summaries from
//! [`crate::wasm_summaries`] and call sites from [`crate::wasm_call_index`].
//! This module resolves the seed, keeps what those analyses build in caches
//! keyed by the module's SHA-256 (the hash itself is recomputed from the bytes
//! on every request, since content integrity is never cached), and writes the
//! documents a page at a time: the slice is complete, and a request names the
//! page of nodes, sources, sinks and join entries it wants. Structure (kinds,
//! byte offsets, indices, edges) is separate from content: `text` and
//! `expression` carry instruction text derived from captured bytes and are
//! the only content fields. Nothing here runs the module, and raw evidence is
//! never modified.
mod document;
mod provider;
mod query;
mod seed;
mod texts;

use crate::{
    error::{Error, Result, check_cancelled},
    js_worker_alloc, result_cache,
    wasm_call_index::CallIndex,
    wasm_def_use::{self, Module, Simulation},
    wasm_graph,
    wasm_summaries::Reach,
    wasm_value_slice::Slice,
};
use provider::call_index;
use seed::resolve_seed;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::atomic::AtomicBool,
    sync::{Arc, Mutex},
};

pub use crate::wasm_value_slice::{Direction, Options, Seed};
pub use query::{Page, Request, SitesRequest, parse_query, parse_sites_query};

/// Nodes a page lists unless the request says otherwise.
pub const DEFAULT_NODE_LIMIT: usize = 256;
/// Sources or sinks a page lists unless the request says otherwise.
pub const DEFAULT_END_LIMIT: usize = 100;
/// Incoming entries each join of a page lists unless the request says otherwise.
pub const DEFAULT_JOIN_LIMIT: usize = 64;
/// Call sites a `wasm-call-sites-v1` page lists unless the request says otherwise.
pub const DEFAULT_SITE_LIMIT: usize = 100;
const MAX_EXPRESSION_BYTES: usize = 160;
const MAX_TEXT_BYTES: usize = 160;
/// Catch clauses an instruction's text lists before a count.
const MAX_LISTED_CLAUSES: usize = 8;
const EXPRESSION_DEPTH: u32 = 3;
/// Web engines reject a body above this size, so a longer one cannot have run.
const MAX_BODY_BYTES: usize = 7_654_321;
const QUERY_KEYS: [&str; 18] = [
    "artifact_id",
    "function",
    "offset",
    "operand",
    "local",
    "direction",
    "control",
    "interprocedural",
    "node_offset",
    "node_limit",
    "source_offset",
    "source_limit",
    "source_kind",
    "sink_offset",
    "sink_limit",
    "sink_kind",
    "join_offset",
    "join_limit",
];
const SITES_QUERY_KEYS: [&str; 4] = ["artifact_id", "function", "offset", "limit"];
const WHAT: &str = "WASM value flow";

// Caches of what the analyses build, keyed by the module's SHA-256 so a
// changed module never reuses a stale result. Each is bounded by what it
// holds, in bytes, since one entry can be kilobytes or hundreds of megabytes.
type SimulationKey = (String, u32, bool);
static SIMULATIONS: result_cache::Cache<SimulationKey, Simulation> = Mutex::new(Vec::new());
type SliceKey = (String, u32, Seed, Options);
static SLICES: result_cache::Cache<SliceKey, Slice> = Mutex::new(Vec::new());
static CALL_INDEXES: result_cache::Cache<String, CallIndex> = Mutex::new(Vec::new());
static REACHES: result_cache::Cache<String, Reach> = Mutex::new(Vec::new());
/// Summaries one module holds are small; a handful of modules are kept.
const CACHED_REACHES: usize = 8;

/// Half of what a simulation may hold: the cached simulations of recent
/// requests together take at most this, so a new one always has room.
fn simulation_cache_budget() -> u64 {
    wasm_def_use::memory_budget() / 2
}

fn slice_cache_budget() -> u64 {
    js_worker_alloc::machine_ceiling() / 16
}

fn call_index_cache_budget() -> u64 {
    js_worker_alloc::machine_ceiling() / 16
}

/// What a request can see of a module: its simulations (the seed's and any
/// callee's), summaries and call index, each cached by the module's hash.
struct Functions<'m> {
    module: &'m Module<'m>,
    sha256: String,
    control: bool,
    cancelled: &'m AtomicBool,
    reach: Arc<Reach>,
    /// Callees that could not be entered, by function, each noted once.
    notes: Mutex<BTreeMap<u32, String>>,
}

/// Instruction texts of one function's page nodes.
struct Texts<'s> {
    sim: &'s Simulation,
    /// `None` when no instruction of the function is on the page.
    instructions: Option<&'s HashMap<u32, String>>,
}

/// The native helper's entry point: the route's query without its artifact_id.
pub fn value_flow_query(root: &Path, id: &str, query: &str) -> Result<Value> {
    let request = parse_query(query)?;
    if request.artifact_id.is_some() {
        return Err(Error::bad(
            "Pass the artifact with --artifact-id, not in the query",
        ));
    }
    value_flow(root, id, &request, &AtomicBool::new(false))
}

/// The value-flow document for one request, or a provider error. The slice
/// has no deadline: it runs until it is done or `cancelled` is set, when the
/// request that asked for it has gone away.
pub fn value_flow(
    root: &Path,
    id: &str,
    request: &Request,
    cancelled: &AtomicBool,
) -> Result<Value> {
    let artifact = wasm_graph::artifact(root, id)?;
    value_flow_of(&artifact, request, cancelled)
}

/// The call sites document for one request.
pub fn call_sites(
    root: &Path,
    id: &str,
    request: &SitesRequest,
    cancelled: &AtomicBool,
) -> Result<Value> {
    let artifact = wasm_graph::artifact(root, id)?;
    call_sites_of(&artifact, request, cancelled)
}

/// The native helper's entry point for call sites.
pub fn call_sites_query(root: &Path, id: &str, query: &str) -> Result<Value> {
    let request = parse_sites_query(query)?;
    if request.artifact_id.is_some() {
        return Err(Error::bad(
            "Pass the artifact with --artifact-id, not in the query",
        ));
    }
    call_sites(root, id, &request, &AtomicBool::new(false))
}

pub(crate) fn call_sites_of(
    artifact: &wasm_graph::Artifact,
    request: &SitesRequest,
    cancelled: &AtomicBool,
) -> Result<Value> {
    let module = Module::read(&artifact.bytes)?;
    let function = request.function;
    if u64::from(function) >= module.types.function_count() {
        return Err(Error::new(
            404,
            format!("WASM function {function} is not declared by this module"),
        ));
    }
    let sha256 = artifact.sha256.as_str().unwrap_or_default().to_owned();
    let index = call_index(&module, &sha256, cancelled)?;
    let sites = index.callers(function);
    let (listed, next) = request.page.of(sites);
    let rows: Vec<Value> = listed
        .iter()
        .map(|(_, site)| json!({"caller": site.caller, "byte_offset": site.offset, "tail": site.tail}))
        .collect();
    Ok(json!({
        "schema": "wasm-call-sites-v1",
        "artifact_id": artifact.artifact_id,
        "sha256": artifact.sha256,
        "byte_size": artifact.bytes.len(),
        "function_index": function,
        "imported": function < module.imported_functions,
        "count": sites.len(),
        "offset": request.page.offset,
        "limit": request.page.limit,
        "next_offset": next,
        "sites": rows,
        "indirect": {
            "exported": module.exported.contains(&function),
            "start": module.start == Some(function),
            "element": module.element_functions.contains(&function),
            "referenced": index.referenced(function),
        },
        "undecoded": index.undecoded,
        "notice": "Direct call and return_call sites from the module bytes; indirect names what else can reach the function. Nothing was executed.",
    }))
}

/// The document for verified artifact bytes already in memory.
pub(crate) fn value_flow_of(
    artifact: &wasm_graph::Artifact,
    request: &Request,
    cancelled: &AtomicBool,
) -> Result<Value> {
    let module = Module::read(&artifact.bytes)?;
    let function = request.function;
    let sha256 = artifact.sha256.as_str().unwrap_or_default().to_owned();
    let reach = result_cache::kept(&REACHES, sha256.clone(), CACHED_REACHES, || {
        Ok(Reach::default())
    })?;
    let functions = Functions {
        module: &module,
        sha256: sha256.clone(),
        control: request.options.control,
        cancelled,
        reach,
        notes: Mutex::new(BTreeMap::new()),
    };
    let body = functions.body(function)?;
    let range = body.range();
    let sim = functions.simulate(function)?;
    check_cancelled(cancelled, WHAT)?;
    let (roots, seed) = resolve_seed(&sim, body, function, request.seed)?;
    let key = (sha256.clone(), function, request.seed, request.options);
    let mut cached = true;
    let slice =
        result_cache::kept_within(&SLICES, key, slice_cache_budget(), Slice::bytes, || {
            cached = false;
            Slice::compute(
                &functions,
                function,
                sim.clone(),
                roots,
                request.options,
                cancelled,
            )
        })?;
    check_cancelled(cancelled, WHAT)?;
    let callers = if request.options.interprocedural {
        let index = call_index(&module, &sha256, cancelled)?;
        json!({
            "count": index.callers(function).len(),
            "indirect": index.reachable_indirectly(&module, function),
            "undecoded": index.undecoded.len(),
        })
    } else {
        Value::Null
    };
    let document = Document {
        artifact,
        module: &module,
        slice: &slice,
        request,
        functions: &functions,
    };
    document.render(range, &sim, &seed, cached, callers)
}

/// What the document says about a request's seed.
struct SeedInfo {
    offset: Option<u32>,
    operand: Option<u32>,
    local: Option<u32>,
    operand_count: Option<usize>,
    /// Said when the seed names a local nothing simulated touches.
    note: Option<String>,
}

/// Writes the paged document from a complete slice.
struct Document<'d> {
    artifact: &'d wasm_graph::Artifact,
    module: &'d Module<'d>,
    slice: &'d Slice,
    request: &'d Request,
    functions: &'d Functions<'d>,
}

#[cfg(test)]
mod tests;
