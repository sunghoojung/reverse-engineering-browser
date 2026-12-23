//! One function's basic blocks, derived on demand from the inspection decoder.
//!
//! Wasm control flow is structured, so every branch names a label whose target
//! is a byte position in the same body and this module never guesses. What it
//! cannot resolve from the body (tail calls, a throw that may leave the
//! function, a label past the frames it decoded) stays an explicit unresolved
//! edge with a label. Nothing here runs
//! the module, and a graph is one function at a time: nothing retains a
//! whole-module structure.
mod blocks;
mod decoder;
mod document;
mod index;
mod operands;

use crate::{
    error::{Error, Result},
    evidence, validation,
};
use blocks::build;
use decoder::decode;
use serde_json::Value;
use std::{path::Path, sync::atomic::AtomicBool};

pub(crate) use document::{Out, function_graph_to};
pub(crate) use index::{Functions, function_index_named, functions};
pub(crate) use operands::operands;

/// Web engines reject a body above this size, so a longer one cannot have run.
pub(crate) const MAX_BODY_BYTES: usize = 7_654_321;
const MAX_NAME_BYTES: usize = 128;
/// Edge kinds in the order `edge_kinds` lists them.
const EDGE_KINDS: [&str; 8] = [
    "fallthrough",
    "branch",
    "taken",
    "not_taken",
    "table",
    "table_default",
    "exception",
    "unresolved",
];
const FALLTHROUGH: u8 = 0;
const BRANCH: u8 = 1;
const TAKEN: u8 = 2;
const NOT_TAKEN: u8 = 3;
const TABLE: u8 = 4;
const TABLE_DEFAULT: u8 = 5;
const EXCEPTION: u8 = 6;
const UNRESOLVED: u8 = 7;
const ENTRY: u32 = 1;
const REACHABLE: u32 = 2;
const EXIT: u32 = 4;
const TRAP: u32 = 8;

fn bad(error: wasmparser::BinaryReaderError) -> Error {
    Error::protocol(format!("WASM decoding failed: {error}"))
}

pub(crate) struct Artifact {
    pub(crate) bytes: Vec<u8>,
    pub(crate) artifact_id: Value,
    pub(crate) sha256: Value,
    /// Why the bytes may be only the start of the module.
    pub(crate) cut_short: Option<&'static str>,
}

pub(crate) fn artifact(root: &Path, id: &str) -> Result<Artifact> {
    validation::canonical(&serde_json::json!(id), 64, true, "Artifact ID")?;
    let record = evidence::find_artifact(root, id)?;
    if record["kind"] != "wasm" {
        return Err(Error::bad("Artifact is not WebAssembly"));
    }
    // A module of any size is read whole: one analysis holds it once.
    let bytes = evidence::read(root, &record)?;
    Ok(Artifact {
        bytes,
        artifact_id: record["artifact_id"].clone(),
        sha256: record["sha256"].clone(),
        cut_short: evidence::cut_short(&record),
    })
}

/// Lists a module's functions without decoding any instruction.
pub fn function_index(root: &Path, id: &str) -> Result<String> {
    function_index_named(root, id, None, None, &AtomicBool::new(false))
}

#[derive(Clone, Copy, PartialEq)]
enum FrameKind {
    Function,
    Block,
    Loop,
    If,
    Try,
}

struct Frame {
    kind: FrameKind,
    start: u32,
    end: u32,
    else_at: u32,
}

const NONE: u32 = u32::MAX;

/// Structural control operations, retained per instruction index. Frames and
/// flows use indices so an in-progress graph costs a few words per operator.
#[derive(Clone, Copy)]
enum Flow {
    Br(u32),
    BrIf(u32),
    BrOn(u32),
    BrTable {
        arms: u32,
        count: u32,
        default: u32,
    },
    If(u32),
    Else(u32),
    Catch(u32),
    Return,
    Trap,
    /// A transfer this function's bytes cannot resolve (tail call).
    Out(&'static str),
    /// `throw`, `throw_ref` or `rethrow`: its edges are the handlers in
    /// `Decoded::throws`, and only an exception that may leave the function
    /// is unresolved.
    Throw,
    /// A label deeper than the frames decoded so far.
    BadDepth,
}

/// One exception handler scope: a legacy `try` body or a `try_table`.
struct Scope {
    /// The `try` or `try_table` instruction, so scopes are ordered by it.
    start: u32,
    /// The scope an exception goes to when no clause here catches it: the one
    /// covering this scope's opening, or NONE for the caller.
    outer: u32,
    /// A legacy `try ... delegate` hands its exceptions to this scope (NONE
    /// for the caller) instead of to clauses.
    delegate: Option<u32>,
    clauses: Vec<Clause>,
}

struct Clause {
    /// None catches every tag.
    tag: Option<u32>,
    /// A legacy catch's instruction (its handler starts after it), or a
    /// try_table clause's label frame with FRAME_REF set, or NONE for a label
    /// past the open frames.
    handler: u32,
    name: &'static str,
}

/// An instruction that may raise an exception into a local handler.
struct Throw {
    at: u32,
    /// The innermost scope covering the instruction, or NONE.
    scope: u32,
    /// The tag thrown, when the instruction names it.
    tag: Option<u32>,
    /// A call's callee may throw; a call outside every scope adds no edge,
    /// since any call can leave the function that way.
    call: bool,
    what: &'static str,
}

struct Decoded {
    offsets: Vec<u32>,
    flows: Vec<(u32, Flow)>,
    frames: Vec<Frame>,
    arms: Vec<u32>,
    scopes: Vec<Scope>,
    throws: Vec<Throw>,
    /// Imported tags take the lowest indices, and two of them can be one tag.
    /// The body alone does not say how many there are, so `decode` starts at
    /// u32::MAX (any two tags may be one) and a caller that read the import
    /// section narrows it.
    imported_tags: u32,
    byte_end: u32,
    omissions: Vec<String>,
}

struct Bits(Vec<u64>);
impl Bits {
    fn new(size: usize) -> Self {
        Self(vec![0; size / 64 + 1])
    }
    fn set(&mut self, index: usize) {
        self.0[index / 64] |= 1 << (index % 64);
    }
    fn get(&self, index: usize) -> bool {
        self.0[index / 64] & (1 << (index % 64)) != 0
    }
}

struct Graph {
    /// Instruction index of each block leader; a block runs to the next.
    leaders: Vec<u32>,
    edges: Vec<(u32, Option<u32>, u8, Option<String>)>,
    flags: Vec<u32>,
    omissions: Vec<String>,
}

/// Basic blocks for one defined function, or a provider error a caller shows.
pub fn function_graph(root: &Path, id: &str, function: u32) -> Result<String> {
    function_graph_to(
        root,
        id,
        function,
        None,
        None,
        &AtomicBool::new(false),
        String::new,
    )
}

/// One body's basic blocks as successor lists, for analyses that need the
/// control flow graph itself rather than a document (value flow's control
/// dependence). The blocks are exactly the graph route's.
pub(crate) struct ControlFlow {
    /// Instruction index of each block leader; a block runs to the next.
    pub(crate) leaders: Vec<u32>,
    successor_start: Vec<u32>,
    successors: Vec<u32>,
    /// Blocks that leave the function: a return, the final `end`, a trap, a
    /// tail call, a throw or a branch whose target is unresolved.
    pub(crate) exits: Vec<bool>,
}

impl ControlFlow {
    pub(crate) fn successors(&self, block: u32) -> &[u32] {
        let start = self.successor_start[block as usize] as usize;
        let end = self.successor_start[block as usize + 1] as usize;
        &self.successors[start..end]
    }
    /// The block holding instruction `index`.
    pub(crate) fn block_of(&self, index: u32) -> u32 {
        self.leaders.partition_point(|leader| *leader <= index) as u32 - 1
    }
}

pub(crate) fn control_flow(
    body: &wasmparser::FunctionBody<'_>,
    cancelled: &AtomicBool,
) -> Result<ControlFlow> {
    let decoded = decode(body, cancelled)?;
    let graph = build(&decoded);
    let blocks = graph.leaders.len();
    let mut exits = vec![false; blocks];
    // A br_table's cases to one label are one edge already; a block can
    // still name the same successor twice (a br_if to the next block).
    let mut pairs: Vec<(u32, u32)> = Vec::with_capacity(graph.edges.len());
    for (from, to, _, _) in &graph.edges {
        match to {
            Some(to) => pairs.push((*from, *to)),
            None => exits[*from as usize] = true,
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    for (block, flags) in graph.flags.iter().enumerate() {
        if flags & (EXIT | TRAP) != 0 {
            exits[block] = true;
        }
    }
    let mut successor_start = vec![0u32; blocks + 1];
    for (from, _) in &pairs {
        successor_start[*from as usize + 1] += 1;
    }
    for block in 0..blocks {
        successor_start[block + 1] += successor_start[block];
    }
    let successors: Vec<u32> = pairs.into_iter().map(|(_, to)| to).collect();
    Ok(ControlFlow {
        leaders: graph.leaders,
        successor_start,
        successors,
        exits,
    })
}

#[cfg(test)]
mod tests;
