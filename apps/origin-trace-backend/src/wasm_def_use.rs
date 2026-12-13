//! Operand-stack and local def-use simulation for one WebAssembly function.
//!
//! Interface. [`Module::read`] collects what a body needs from its module:
//! types, function declarations, tags, function imports, exports, element
//! references and every code body. [`simulate`] walks one body once, in
//! instruction order, with an abstract operand stack and abstract locals, and
//! returns a [`Simulation`]:
//!
//! - one [`Node`] for every instruction that produces or consumes a value, at
//!   that instruction's original byte offset;
//! - synthetic nodes for parameters, the zero value of declared locals,
//!   exception values a handler receives, a value popped from an empty
//!   unreachable stack, phi-like joins where control paths merge, and memory
//!   cells that stand for one address read and written in the function;
//! - [`Edge`]s from each produced value to each operand that consumes it, with
//!   the operand position and an [`EdgeKind`]; a join's incoming edges also
//!   name the branch that carried the value ([`Via`]) and its offset.
//!
//! Joins are built from structured control flow only. A block, `if` or `try`
//! join is placed at its `end` (or handler), and a loop join at its `loop`
//! instruction for every loop parameter and every local the loop writes that
//! is read again: at or after the loop, or anywhere in a loop around it. A
//! local nothing reads again gets no join and records no entry value, so a
//! loop nest that writes thousands of dead locals stays linear. A join is
//! created only where incoming values differ, so a value that reaches a merge
//! unchanged keeps its producer.
//!
//! Memory has two layers. Exact: a full-width load reads the value of an
//! earlier full-width store of the same type to the same address in the same
//! basic block when nothing between them may have overwritten it; the
//! address is a constant, or a base value plus a static offset, and stores to
//! other offsets of the same base or other constant addresses do not
//! interfere. That store's value is linked to the load as a `forwarded_store`
//! edge, and a `global.set` reaches a later `global.get` of the same global
//! in the same block, with no call between, as `forwarded_global`. May:
//! every load and store of one width at one address key (a constant, or a
//! base value plus offset) meets at a `memory_cell` node, joined by
//! `memory_may` edges. Other bases may alias, so these edges are possible,
//! not proven, flow.
//!
//! Control: each join has `control` edges from the decisions (`if`, `br_if`,
//! `br_table`) its incoming paths are control dependent on, and each decision
//! from the decisions it depends on, from the post-dominator tree of the
//! body's basic blocks.
//!
//! This is a structural simulation of the bytes, not validation and not
//! execution. A malformed stack shape becomes an `unknown` value and a named
//! omission, never a panic. Operators whose stack effect this module does not
//! model (stack switching) stop the simulation with a named omission, and the
//! prefix before them stays valid. There is no instruction or work budget:
//! the walk runs to the end of the body unless the caller's request is
//! cancelled. One guard protects the machine: the prescan predicts the memory
//! the simulation will hold from the body's instruction, join and branch
//! counts, and a body that would need more than the machine can spare is
//! refused before anything is allocated.
//!
//! Each operator's stack effect and the open control frames come from
//! [`crate::wasm_stack`], the layer the readable lifted view also folds with;
//! this module keeps only its payload: values, nodes, edges and the paths that
//! merge at each frame.
mod dependence;
mod frames;
mod memory;
mod module;
mod prescan;
mod step;
mod values;

use crate::error::{Error, Result, check_cancelled};
use crate::wasm_stack::{Control, Kind};
use memory::{Access, Facts};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use wasmparser::FunctionBody;

pub use memory::ABSOLUTE;
pub use module::Module;

pub const NONE: u32 = u32::MAX;
const WHAT: &str = "WASM value flow";
/// Engines reject a function with more locals than this, so a body declaring
/// more cannot have run.
pub const MAX_LOCALS: u64 = 50_000;

/// What one simulation may hold and build. Tests lower `memory` to reach the
/// refusal; summaries of other functions leave out control and memory cells.
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    /// Bytes the simulation may be predicted to need before it is refused.
    pub memory: u64,
    /// Build `control` edges from the body's post-dominator tree.
    pub control: bool,
    /// Build `memory_cell` nodes and their `memory_may` edges.
    pub cells: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            memory: memory_budget(),
            control: true,
            cells: true,
        }
    }
}

/// Half of what this machine can hold without swapping: the rest stays for
/// the slice, the document and the other requests the backend serves.
pub fn memory_budget() -> u64 {
    crate::js_worker_alloc::machine_ceiling() / 2
}

pub(crate) fn bad(error: wasmparser::BinaryReaderError) -> Error {
    Error::protocol(format!("WASM decoding failed: {error}"))
}

/// What a node is. The names are the contract's `kind` vocabulary.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[repr(u8)]
pub enum NodeKind {
    Param,
    LocalInit,
    Phi,
    ExceptionValue,
    Unknown,
    Const,
    LocalGet,
    LocalSet,
    LocalTee,
    GlobalGet,
    GlobalSet,
    Load,
    Store,
    Atomic,
    Memory,
    Table,
    Call,
    ImportCall,
    CallIndirect,
    CallRef,
    Select,
    Operation,
    Branch,
    Return,
    Throw,
    Drop,
    /// One address key's loads and stores of one width (`memory_may`).
    MemoryCell,
}

impl NodeKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Param => "param",
            Self::LocalInit => "local_init",
            Self::Phi => "phi",
            Self::ExceptionValue => "exception_value",
            Self::Unknown => "unknown",
            Self::Const => "const",
            Self::LocalGet => "local_get",
            Self::LocalSet => "local_set",
            Self::LocalTee => "local_tee",
            Self::GlobalGet => "global_get",
            Self::GlobalSet => "global_set",
            Self::Load => "load",
            Self::Store => "store",
            Self::Atomic => "atomic",
            Self::Memory => "memory",
            Self::Table => "table",
            Self::Call => "call",
            Self::ImportCall => "import_call",
            Self::CallIndirect => "call_indirect",
            Self::CallRef => "call_ref",
            Self::Select => "select",
            Self::Operation => "operation",
            Self::Branch => "branch",
            Self::Return => "return",
            Self::Throw => "throw",
            Self::Drop => "drop",
            Self::MemoryCell => "memory_cell",
        }
    }
}

/// How a value reaches its consumer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum EdgeKind {
    Operand,
    /// A local's current definition read by `local.get`.
    Local,
    LocalSet,
    GlobalSet,
    Address,
    StoredValue,
    ForwardedStore,
    Argument,
    CalleeIndex,
    CalleeRef,
    /// The condition of `if`, `br_if`, `select` or the index of `br_table`.
    Selector,
    Return,
    Drop,
    /// An incoming edge of a join.
    Merge,
    /// A `global.set` value read by a later `global.get` in the same block.
    ForwardedGlobal,
    /// A store into a memory cell, or a cell into a load: possible flow.
    MemoryMay,
    /// A decision into a join or a decision that depends on it.
    Control,
}

impl EdgeKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Operand => "operand",
            Self::Local => "local",
            Self::LocalSet => "local_set",
            Self::GlobalSet => "global_set",
            Self::Address => "address",
            Self::StoredValue => "stored_value",
            Self::ForwardedStore => "forwarded_store",
            Self::Argument => "argument",
            Self::CalleeIndex => "callee_index",
            Self::CalleeRef => "callee_ref",
            Self::Selector => "selector",
            Self::Return => "return",
            Self::Drop => "drop",
            Self::Merge => "merge",
            Self::ForwardedGlobal => "forwarded_global",
            Self::MemoryMay => "memory_may",
            Self::Control => "control",
        }
    }
}

/// The control transfer that carried a value into a join.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Via {
    None,
    /// The value a loop header or handler had on entry.
    Entry,
    Fallthrough,
    Br,
    BrIf,
    BrTable,
    BrOn,
    /// The end of an `if` arm, merged at `end`.
    ThenEnd,
    /// The implicit false path of an `if` without `else`.
    IfFalse,
    /// A definition inside a `try` body that a handler may observe.
    Catch,
    /// The store a `forwarded_store` or `memory_may` edge came from.
    Store,
    /// The `global.set` a `forwarded_global` edge came from.
    GlobalSet,
}

impl Via {
    pub fn name(self) -> Option<&'static str> {
        Some(match self {
            Self::None => return None,
            Self::Entry => "entry",
            Self::Fallthrough => "fallthrough",
            Self::Br => "br",
            Self::BrIf => "br_if",
            Self::BrTable => "br_table",
            Self::BrOn => "br_on",
            Self::ThenEnd => "then_end",
            Self::IfFalse => "if_false",
            Self::Catch => "catch",
            Self::Store => "store",
            Self::GlobalSet => "global_set",
        })
    }
}

/// The construct a join belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Join {
    None,
    Block,
    Loop,
    If,
    Try,
}

impl Join {
    pub fn name(self) -> Option<&'static str> {
        Some(match self {
            Self::None => return None,
            Self::Block => "block",
            Self::Loop => "loop",
            Self::If => "if",
            Self::Try => "try",
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Value {
    pub node: u32,
    pub result: u32,
}

impl Value {
    fn of(node: u32) -> Self {
        Self { node, result: 0 }
    }
    /// The not-yet-materialized initial value of local `local`.
    fn initial(local: u32) -> Self {
        Self {
            node: NONE,
            result: local,
        }
    }
}

/// 20 bytes: a body at the engine size limit has millions of nodes, and a
/// cached simulation keeps them all.
#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub kind: NodeKind,
    pub join: Join,
    /// Values produced; a type declares at most 1,000 results.
    pub results: u16,
    /// Original module byte offset of the instruction, or of the declaration
    /// for parameters and declared locals.
    pub offset: u32,
    /// Instruction position in the body, `NONE` for synthetic nodes.
    pub instruction: u32,
    /// The local, global, function, type, tag or memory cell index the node
    /// names; a constant's low 32 bits.
    pub index: u32,
    /// A join's result slot, the table of `call_indirect`, or a constant's
    /// high 32 bits.
    pub aux: u32,
}

impl Node {
    /// A constant's bits, as `i64` for integers and IEEE bits for floats.
    pub fn constant(&self) -> u64 {
        (u64::from(self.aux) << 32) | u64::from(self.index)
    }
}

/// 20 bytes. Operand and result positions fit 16 bits: a type declares at
/// most 1,000 parameters and 1,000 results.
#[derive(Clone, Copy, Debug)]
pub struct Edge {
    pub from: u32,
    pub to: u32,
    pub via_offset: u32,
    pub result: u16,
    pub operand: u16,
    pub kind: EdgeKind,
    pub via: Via,
}

const _: () = assert!(std::mem::size_of::<Node>() == 20);
const _: () = assert!(std::mem::size_of::<Edge>() == 20);

/// The address one memory cell stands for: the effective address
/// `(base + displacement) + offset`, with the constant `displacement` when
/// `base` is [`ABSOLUTE`]. `displacement` is what adds of constants to the
/// base sum to, wrapped in the address type as the adds wrap; `offset` is the
/// instruction's static offset, which is added without wrapping. Two
/// accesses with the same base and displacement wrap alike, so their offsets
/// alone decide whether their bytes overlap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Cell {
    pub memory: u32,
    pub base: Value,
    pub displacement: u64,
    pub offset: u64,
    pub width: u8,
}

pub struct Simulation {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// Byte offset of each simulated instruction, in order.
    pub instructions: Vec<u32>,
    /// The node an instruction created, `NONE` when it created none.
    pub instruction_nodes: Vec<u32>,
    /// Whether declared control flow reaches each instruction. Unreachable
    /// instructions create no node, so dead code never feeds a slice.
    pub instruction_live: Vec<bool>,
    input_start: Vec<u32>,
    inputs: Vec<Value>,
    pub type_index: u32,
    pub params: u32,
    pub locals: u32,
    pub results: u32,
    /// Byte offset where simulation stopped early, with the omissions naming why.
    pub stopped_at: Option<u32>,
    pub omissions: Vec<String>,
    /// Header joins of loops still open where the simulation stopped: their
    /// back edges after the stop were never read, so they are incomplete.
    pub open_joins: HashSet<u32>,
    /// The address of each `memory_cell` node, by the node's `index`.
    pub cells: Vec<Cell>,
    /// Instructions in the whole body, simulated or not.
    pub body_instructions: u32,
    /// The prescan's prediction of what this simulation holds, in bytes.
    pub predicted_bytes: u64,
    pub adjacency: Adjacency,
}

/// Compressed adjacency over a simulation's edges.
pub struct Adjacency {
    in_start: Vec<u32>,
    in_edges: Vec<u32>,
    out_start: Vec<u32>,
    out_edges: Vec<u32>,
}

impl Adjacency {
    fn new(nodes: usize, edges: &[Edge]) -> Self {
        let mut in_count = vec![0u32; nodes + 1];
        let mut out_count = vec![0u32; nodes + 1];
        for edge in edges {
            in_count[edge.to as usize + 1] += 1;
            out_count[edge.from as usize + 1] += 1;
        }
        for index in 0..nodes {
            in_count[index + 1] += in_count[index];
            out_count[index + 1] += out_count[index];
        }
        let mut in_edges = vec![0u32; edges.len()];
        let mut out_edges = vec![0u32; edges.len()];
        let mut in_fill = in_count.clone();
        let mut out_fill = out_count.clone();
        for (position, edge) in edges.iter().enumerate() {
            in_edges[in_fill[edge.to as usize] as usize] = position as u32;
            in_fill[edge.to as usize] += 1;
            out_edges[out_fill[edge.from as usize] as usize] = position as u32;
            out_fill[edge.from as usize] += 1;
        }
        Self {
            in_start: in_count,
            in_edges,
            out_start: out_count,
            out_edges,
        }
    }
    /// Edges into `node`, in creation order.
    pub fn inputs(&self, node: u32) -> &[u32] {
        &self.in_edges
            [self.in_start[node as usize] as usize..self.in_start[node as usize + 1] as usize]
    }
    /// Edges out of `node`, in creation order.
    pub fn uses(&self, node: u32) -> &[u32] {
        &self.out_edges
            [self.out_start[node as usize] as usize..self.out_start[node as usize + 1] as usize]
    }
}

impl Simulation {
    /// What this simulation holds, for a cache bounded by bytes.
    pub fn bytes(&self) -> u64 {
        let words = self.instructions.len() * 2
            + self.input_start.len()
            + self.inputs.len() * 2
            + self.adjacency.in_start.len() * 2
            + self.edges.len() * 2;
        (self.nodes.len() * std::mem::size_of::<Node>()
            + self.edges.len() * std::mem::size_of::<Edge>()
            + self.instruction_live.len()
            + words * 4
            + self.cells.len() * std::mem::size_of::<Cell>()) as u64
    }
    pub fn instruction_at(&self, offset: u32) -> Option<u32> {
        self.instructions
            .binary_search(&offset)
            .ok()
            .map(|index| index as u32)
    }
    /// The values an instruction consumed, in operand (text) order.
    pub fn inputs(&self, instruction: u32) -> &[Value] {
        let start = self.input_start[instruction as usize] as usize;
        let end = self
            .input_start
            .get(instruction as usize + 1)
            .map_or(self.inputs.len(), |end| *end as usize);
        &self.inputs[start..end]
    }
}

struct Incoming {
    via: Via,
    via_offset: u32,
    values: Vec<Value>,
    /// Locals written since the frame was entered, sorted by local index.
    /// A local not listed still had its entry value.
    locals: Vec<(u32, Value)>,
}

struct TryCatch {
    /// Absolute index of the frame the clause branches to.
    target: usize,
    tag: u32,
    values: u32,
}

/// What the simulation keeps per open frame, beside the shared frame facts.
#[derive(Default)]
struct Flow {
    offset: u32,
    instruction: u32,
    param_values: Vec<Value>,
    /// Entry value of every local written since this frame was entered.
    saved: HashMap<u32, Value>,
    incoming: Vec<Incoming>,
    then_end: Option<Incoming>,
    loop_param_phis: Vec<u32>,
    loop_local_phis: Vec<(u32, u32)>,
    reachable_at_entry: bool,
    /// Reachable local definitions inside an open `try` or `try_table` body.
    try_writes: Vec<(u32, Value, u32)>,
    catch_phis: Option<Vec<(u32, u32)>>,
    catches: Vec<TryCatch>,
}

/// The construct a frame's joins belong to.
fn join_of(kind: Kind) -> Join {
    match kind {
        Kind::Loop => Join::Loop,
        Kind::If | Kind::Else => Join::If,
        Kind::Try | Kind::Catch | Kind::TryTable => Join::Try,
        Kind::Function | Kind::Block => Join::Block,
    }
}

enum Stop {
    Unsupported(String),
}

struct Sim<'m, 'a> {
    module: &'m Module<'a>,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    instructions: Vec<u32>,
    instruction_nodes: Vec<u32>,
    instruction_live: Vec<bool>,
    input_start: Vec<u32>,
    inputs: Vec<Value>,
    stack: Vec<Value>,
    locals: Vec<Value>,
    init_nodes: Vec<u32>,
    local_offsets: Vec<(u32, u32)>,
    params: u32,
    body_offset: u32,
    control: Control<Flow>,
    open_tries: Vec<usize>,
    reachable: bool,
    unknown: u32,
    /// Locals each loop writes that are read again, by loop instruction.
    loop_writes: HashMap<u32, Vec<u32>>,
    /// Instruction index of each local's last `local.get`, `NONE` if none.
    last_get: Vec<u32>,
    /// Instruction index of each open loop, outermost first.
    loops: Vec<u32>,
    /// End instruction of each closed outermost loop, by its start.
    loop_ends: HashMap<u32, u32>,
    /// The instruction being simulated.
    at: u32,
    facts: Facts,
    /// The latest `global.set` of each global in this block.
    globals: HashMap<u32, (Value, u32)>,
    /// Address keys resolved so far, by node.
    keys: HashMap<u32, (Value, u64)>,
    /// `i32.add` and `i64.add` nodes with a constant operand: the other
    /// operand, the constant and the add's wrap mask.
    adds: HashMap<u32, (Value, u64, u64)>,
    accesses: Vec<Access>,
    settings: Settings,
    predicted: u64,
    ticks: u64,
    cancelled: &'m AtomicBool,
    /// Set once the request is cancelled inside an instruction; the main loop
    /// then gives up the whole simulation.
    interrupted: bool,
    omissions: Vec<String>,
    underflow_noted: bool,
}

/// Simulates one body. `function` is its index in the module's function index
/// space; `cancelled` is the caller's request, which stops the simulation
/// once it goes away.
pub fn simulate(
    module: &Module<'_>,
    function: u32,
    body: &FunctionBody<'_>,
    cancelled: &AtomicBool,
) -> Result<Simulation> {
    simulate_with(module, function, body, cancelled, Settings::default())
}

/// [`simulate`] with explicit settings.
pub fn simulate_with(
    module: &Module<'_>,
    function: u32,
    body: &FunctionBody<'_>,
    cancelled: &AtomicBool,
    settings: Settings,
) -> Result<Simulation> {
    let type_index = module
        .types
        .function_type_index(function)
        .ok_or_else(|| Error::new(404, "WASM function is not declared"))?;
    let (params, results) = module.types.type_arity(type_index).ok_or_else(|| {
        Error::protocol(format!(
            "WASM function {function} declares type {type_index}, which is not a function type"
        ))
    })?;
    let mut locals_reader = body.get_locals_reader().map_err(bad)?;
    let mut total = params as u64;
    let mut local_offsets = Vec::new();
    for _ in 0..locals_reader.get_count() {
        let offset = locals_reader.original_position() as u32;
        let (count, _) = locals_reader.read().map_err(bad)?;
        local_offsets.push((total as u32, offset));
        total += count as u64;
        if total > MAX_LOCALS {
            return Err(Error::bad(format!(
                "WASM function {function} declares more than the {MAX_LOCALS} locals engines accept"
            )));
        }
    }
    let local_count = total as u32;
    let body_offset = body.range().start as u32;
    let mut sim = Sim {
        module,
        nodes: Vec::new(),
        edges: Vec::new(),
        instructions: Vec::new(),
        instruction_nodes: Vec::new(),
        instruction_live: Vec::new(),
        input_start: Vec::new(),
        inputs: Vec::new(),
        stack: Vec::new(),
        locals: (0..local_count).map(Value::initial).collect(),
        init_nodes: vec![NONE; local_count as usize],
        local_offsets,
        params,
        body_offset,
        control: Control::new(
            results,
            Flow {
                offset: body_offset,
                instruction: NONE,
                reachable_at_entry: true,
                ..Flow::default()
            },
        ),
        open_tries: Vec::new(),
        reachable: true,
        unknown: NONE,
        loop_writes: HashMap::new(),
        last_get: vec![NONE; local_count as usize],
        loops: Vec::new(),
        loop_ends: HashMap::new(),
        at: 0,
        facts: Facts::default(),
        globals: HashMap::new(),
        keys: HashMap::new(),
        adds: HashMap::new(),
        accesses: Vec::new(),
        settings,
        predicted: 0,
        ticks: 0,
        cancelled,
        interrupted: false,
        omissions: Vec::new(),
        underflow_noted: false,
    };
    let body_instructions = sim.prescan(function, body)?;
    let mut stopped_at = None;
    sim.nodes.reserve(body_instructions as usize);
    sim.instructions.reserve(body_instructions as usize);
    sim.instruction_nodes.reserve(body_instructions as usize);
    sim.instruction_live.reserve(body_instructions as usize);
    sim.input_start.reserve(body_instructions as usize);
    {
        let mut reader = body.get_operators_reader().map_err(bad)?;
        let mut ended = false;
        while !reader.eof() {
            if sim.instructions.len() & 1023 == 0 {
                check_cancelled(cancelled, WHAT)?;
            }
            let (op, offset) = reader.read_with_offset().map_err(bad)?;
            if ended {
                return Err(Error::protocol(
                    "WASM function has instructions after its end",
                ));
            }
            let index = sim.instructions.len() as u32;
            sim.at = index;
            sim.instructions.push(offset as u32);
            sim.instruction_nodes.push(NONE);
            sim.instruction_live.push(sim.reachable);
            sim.input_start.push(sim.inputs.len() as u32);
            let step = sim.step(&op, offset as u32, index);
            if sim.reachable {
                sim.instruction_live[index as usize] = true;
            }
            if sim.interrupted {
                return Err(Error::cancelled(WHAT));
            }
            match step {
                Ok(done) => ended = done,
                Err(Stop::Unsupported(what)) => {
                    sim.omissions.push(format!(
                        "{what} at byte 0x{offset:x} is not modeled; value flow after it is not computed."
                    ));
                    stopped_at = Some(offset as u32);
                    break;
                }
            }
        }
        if stopped_at.is_none() {
            reader.finish().map_err(bad)?;
            if !ended {
                return Err(Error::protocol(
                    "WASM function control structure is unterminated",
                ));
            }
        }
    }
    let mut open_joins = HashSet::new();
    if let Some(stop) = stopped_at {
        for frame in sim.control.iter().filter(|frame| frame.kind == Kind::Loop) {
            let phis = frame
                .state
                .loop_param_phis
                .iter()
                .chain(frame.state.loop_local_phis.iter().map(|(_, phi)| phi));
            open_joins.extend(phis.copied());
            sim.omissions.push(format!(
                "The loop at byte 0x{:x} was still open where simulation stopped at byte 0x{stop:x}; values read in it may also arrive by back edges after the stop, and its header joins are incomplete.",
                frame.state.offset
            ));
        }
    }
    let mut cells = Vec::new();
    if settings.cells {
        cells = sim.memory_cells();
    }
    if settings.control {
        sim.control_edges(body)?;
    }
    if sim.interrupted {
        return Err(Error::cancelled(WHAT));
    }
    let adjacency = Adjacency::new(sim.nodes.len(), &sim.edges);
    Ok(Simulation {
        nodes: sim.nodes,
        edges: sim.edges,
        instructions: sim.instructions,
        instruction_nodes: sim.instruction_nodes,
        instruction_live: sim.instruction_live,
        input_start: sim.input_start,
        inputs: sim.inputs,
        type_index,
        params,
        locals: local_count,
        results,
        stopped_at,
        omissions: sim.omissions,
        open_joins,
        cells,
        body_instructions,
        predicted_bytes: sim.predicted,
        adjacency,
    })
}
