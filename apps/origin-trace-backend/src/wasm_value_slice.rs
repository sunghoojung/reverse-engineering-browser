//! The complete value-flow slice of one seed: every node a value reaches
//! backward (what feeds it) and forward (where it goes), each with the edge
//! to its parent toward the seed, so any node's path to the seed is a walk
//! up the tree. There is no node, edge or depth cap: the walk is a breadth
//! first search over the def-use graphs of the functions it enters, linear
//! in the slice, and it runs until it is done or the request is cancelled.
//!
//! Edges have classes, and the walk runs in class order: proven value edges
//! first, then the address operands of memory reads, then `memory_may` edges
//! through memory cells, then (on request) `control` edges from joins and
//! decisions to what decided them. A node's class is the weakest edge on its
//! path to the seed, so a reader can tell a value that provably feeds the seed
//! from one that only computed an address, one that may be the value (through
//! memory), or one that only decided which path ran. Each node is discovered
//! once, by the strongest path: a phase runs to exhaustion before the next
//! begins.
//!
//! Calls are crossed, not stopped at. Forward, an argument enters the callee's
//! parameter and the walk continues inside the callee; the results that
//! parameter reaches ([`crate::wasm_summaries`]) carry the value on at the
//! call site over a `summary` edge, so the flow returns to the right caller.
//! Backward, a call's result enters the callee's returns, and the arguments
//! the result depends on continue in the caller. Inside a callee, a parameter
//! reached backward and a return reached forward are boundaries, not ends:
//! the summary edge at the call site already carries the value across them.
//!
//! Chains of `local.get`, `local.set` and `local.tee` move a value without
//! changing it; they are walked and counted but not listed, and the edge to a
//! listed node names the locals the value passed through.
mod backward;
mod forward;
mod walk;

use crate::error::Result;
use crate::wasm_def_use::{Edge, EdgeKind, NONE, NodeKind, Simulation, Value, Via};
use crate::wasm_summaries::{Bodies, Mask};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

const WHAT: &str = "WASM value flow";
/// No slot: a queue entry whose node needs no result or argument slot.
const ANY: u16 = u16::MAX;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Direction {
    Backward,
    Forward,
    Both,
}

impl Direction {
    pub fn name(self) -> &'static str {
        match self {
            Self::Backward => "backward",
            Self::Forward => "forward",
            Self::Both => "both",
        }
    }
    pub fn backward(self) -> bool {
        self != Self::Forward
    }
    pub fn forward(self) -> bool {
        self != Self::Backward
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Seed {
    /// One instruction, by its original byte offset, and optionally one of
    /// its operands in text order.
    Instruction {
        offset: u32,
        operand: Option<u32>,
    },
    Local(u32),
}

/// What one slice follows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Options {
    pub direction: Direction,
    /// Follow `control` edges backward from joins and decisions.
    pub control: bool,
    /// Enter the functions a call names.
    pub interprocedural: bool,
}

/// The weakest edge on a node's path to the seed, in walk order: a value
/// edge is exact, an address edge is exact structure that is not the value,
/// a `memory_may` edge is possible flow, and a `control` edge is a decision.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
#[repr(u8)]
pub enum Class {
    Value,
    Address,
    MemoryMay,
    Control,
}

impl Class {
    pub const ALL: [Class; 4] = [Self::Value, Self::Address, Self::MemoryMay, Self::Control];
    pub fn name(self) -> &'static str {
        match self {
            Self::Value => "value",
            Self::MemoryMay => "memory_may",
            Self::Address => "address",
            Self::Control => "control",
        }
    }
    fn of(edge: EdgeKind) -> Self {
        match edge {
            EdgeKind::MemoryMay => Self::MemoryMay,
            EdgeKind::Address => Self::Address,
            EdgeKind::Control => Self::Control,
            _ => Self::Value,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    Seed,
    Backward,
    Forward,
}

impl Dir {
    pub fn name(self) -> &'static str {
        match self {
            Self::Seed => "seed",
            Self::Backward => "backward",
            Self::Forward => "forward",
        }
    }
}

/// How a node is joined to its parent toward the seed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LinkKind {
    /// A def-use edge of the simulation.
    Edge(EdgeKind),
    /// A call's argument entering the callee's parameter.
    CallParam,
    /// A callee's return feeding the call's result.
    CallResult,
    /// A call's argument carried to one of its results by the callee's summary.
    Summary,
    /// A seed root.
    None,
}

impl LinkKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Edge(kind) => kind.name(),
            Self::CallParam => "call_param",
            Self::CallResult => "call_result",
            Self::Summary => "summary",
            Self::None => "seed",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Link {
    pub kind: LinkKind,
    pub operand: u16,
    pub result: u16,
    pub via: Via,
    pub via_offset: u32,
}

impl Link {
    const ROOT: Link = Link {
        kind: LinkKind::None,
        operand: 0,
        result: 0,
        via: Via::None,
        via_offset: NONE,
    };
    fn edge(edge: &Edge) -> Self {
        Self {
            kind: LinkKind::Edge(edge.kind),
            operand: edge.operand,
            result: edge.result,
            via: edge.via,
            via_offset: edge.via_offset,
        }
    }
    fn plain(kind: LinkKind, operand: u16, result: u16) -> Self {
        Self {
            kind,
            operand,
            result,
            via: Via::None,
            via_offset: NONE,
        }
    }
}

/// A function the slice entered.
pub struct Function {
    pub index: u32,
    pub sim: Arc<Simulation>,
    /// The parameter node of each parameter, `NONE` when it is never read.
    params: Vec<u32>,
    /// The `return` nodes, in body order.
    returns: Vec<u32>,
    /// Slice node of each simulation node, per direction (backward, forward).
    visited: [Vec<u32>; 2],
}

impl Function {
    fn new(index: u32, sim: Arc<Simulation>) -> Self {
        let mut params = vec![NONE; sim.params as usize];
        let mut returns = Vec::new();
        for (position, node) in sim.nodes.iter().enumerate() {
            match node.kind {
                NodeKind::Param => {
                    if let Some(slot) = params.get_mut(node.index as usize) {
                        *slot = position as u32;
                    }
                }
                NodeKind::Return => returns.push(position as u32),
                _ => {}
            }
        }
        Self {
            index,
            sim,
            params,
            returns,
            visited: [Vec::new(), Vec::new()],
        }
    }

    /// The backward slice node of a simulation node, if it was reached.
    pub fn backward_id(&self, node: u32) -> Option<u32> {
        self.visited[0]
            .get(node as usize)
            .copied()
            .filter(|id| *id != NONE)
    }
}

/// One node of the slice: a simulation node of one function, reached in one
/// direction, with the edge to its parent toward the seed.
#[derive(Clone, Copy, Debug)]
pub struct SliceNode {
    /// Index into [`Slice::functions`].
    pub function: u32,
    pub node: u32,
    /// Slice node toward the seed; `NONE` for a root.
    pub parent: u32,
    pub link: Link,
    pub dir: Dir,
    pub class: Class,
    /// A root of the walk: the seed instruction, a definition of the seed
    /// local, or the producer of a seed operand.
    pub seed: bool,
    /// The seed instruction itself, walked over every operand and result.
    /// A rooted producer is not: it follows the rules of its own kind.
    pub whole: bool,
    /// Where the value comes from: a producer with no followed inputs.
    pub source: bool,
    /// Where the value stops flowing as itself.
    pub sink: bool,
    /// A callee's parameter or return: the value crosses back to the call
    /// site, which the summary edge there already carries.
    pub boundary: bool,
    /// A `local.get`, `local.set` or `local.tee` the value passes through
    /// unchanged: walked and counted, not listed.
    pub transport: bool,
}

pub struct Slice {
    pub functions: Vec<Function>,
    pub nodes: Vec<SliceNode>,
    /// Ids of listed nodes (everything but transport), in walk order.
    pub listed: Vec<u32>,
    /// Walk position of each node, `NONE` for transport nodes.
    pub position: Vec<u32>,
    pub seeds: Vec<u32>,
}

/// What a slice needs from its caller: the simulation of any function (the
/// seed's or a callee's, cached by the caller) and function summaries.
pub trait Provider: Bodies {
    fn reach(&self, function: u32, param: u32) -> Result<Arc<Mask>>;
}

/// Where a walk starts, resolved by the caller from the seed.
pub struct Roots {
    /// Seed nodes: walked backward from all their inputs (or the operand's
    /// edge alone) and forward from all their results.
    pub nodes: Vec<u32>,
    /// Values the walk starts from when the seed is an operand or has no node
    /// of its own: backward from the value's producer and forward from the
    /// value, each rooted at the seed node when there is one.
    pub values: Vec<Value>,
    /// The seed operand's edge into the seed node, when both exist.
    pub operand_edge: Option<u32>,
}

/// A queue entry: a slice node, the slot its expansion is about (a call's
/// result backward, a call's argument forward, `ANY` otherwise) and the class
/// of the path that asked for it.
type Entry = (u32, u16, Class);

struct Walker<'p> {
    provider: &'p dyn Provider,
    options: Options,
    cancelled: &'p AtomicBool,
    slice: Slice,
    /// Function slot by function index.
    slots: HashMap<u32, u32>,
    /// Functions whose simulation was refused, each noted by the provider.
    refused: HashSet<u32>,
    /// Forward: the result slots a node carries the value out through, when
    /// not all of them (a call reached through an argument, a seed operand).
    carried: HashMap<u32, Mask>,
    /// Forward: call arguments entered, by slice node and argument slot.
    entered: HashSet<(u32, u16)>,
    /// Backward: call results and callee returns expanded, by slice node and
    /// result slot.
    expanded: HashSet<(u32, u16)>,
    /// Phase each node was discovered in.
    discovered: Vec<u8>,
    /// Phases each node's slot-free expansion ran in: bits 0-3 backward,
    /// 4-7 forward.
    done: Vec<u8>,
    steps: u64,
}

/// The function slot, node and link a discovery names.
struct Found {
    function: u32,
    node: u32,
    link: Link,
}

impl Slice {
    /// Computes the slice from `roots` in `function`, whose simulation is
    /// `sim`.
    pub fn compute(
        provider: &dyn Provider,
        function: u32,
        sim: Arc<Simulation>,
        roots: Roots,
        options: Options,
        cancelled: &AtomicBool,
    ) -> Result<Slice> {
        let mut walker = Walker {
            provider,
            options,
            cancelled,
            slice: Slice {
                functions: Vec::new(),
                nodes: Vec::new(),
                listed: Vec::new(),
                position: Vec::new(),
                seeds: Vec::new(),
            },
            slots: HashMap::new(),
            refused: HashSet::new(),
            carried: HashMap::new(),
            entered: HashSet::new(),
            expanded: HashSet::new(),
            discovered: Vec::new(),
            done: Vec::new(),
            steps: 0,
        };
        let slot = walker.slot_for(function, sim);
        walker.walk(slot, roots)?;
        let mut slice = walker.slice;
        slice.position = vec![NONE; slice.nodes.len()];
        for (id, node) in slice.nodes.iter().enumerate() {
            if !node.transport {
                slice.position[id] = slice.listed.len() as u32;
                slice.listed.push(id as u32);
            }
        }
        Ok(slice)
    }

    /// The listed parent of `id` with the chain between them condensed: the
    /// node's own edge, the edge that enters the parent when transport nodes
    /// were skipped (how the parent consumed or produced the value), and the
    /// locals the value passed through on the way, nearest first.
    pub fn listed_parent(&self, id: u32) -> (u32, Link, Option<Link>, Vec<u32>) {
        let own = self.nodes[id as usize].link;
        let mut through = None;
        let mut locals = Vec::new();
        let mut parent = self.nodes[id as usize].parent;
        while parent != NONE && self.nodes[parent as usize].transport {
            let node = &self.nodes[parent as usize];
            let local = self.functions[node.function as usize].sim.nodes[node.node as usize].index;
            if locals.last() != Some(&local) {
                locals.push(local);
            }
            through = Some(node.link);
            parent = node.parent;
        }
        (parent, own, through, locals)
    }

    /// Listed ancestors of `id` toward the seed, nearest first.
    pub fn ancestors(&self, id: u32) -> Vec<u32> {
        let mut path = Vec::new();
        let (mut parent, _, _, _) = self.listed_parent(id);
        while parent != NONE {
            path.push(parent);
            parent = self.listed_parent(parent).0;
        }
        path
    }

    /// Listed depth: listed ancestors between `id` and its root.
    pub fn depth(&self, id: u32) -> u32 {
        self.ancestors(id).len() as u32
    }

    pub fn transport_count(&self) -> usize {
        self.nodes.len() - self.listed.len()
    }

    /// What the slice holds, for a cache bounded by bytes. Simulations are
    /// shared with their own cache and not counted here.
    pub fn bytes(&self) -> u64 {
        (self.nodes.len() * std::mem::size_of::<SliceNode>()
            + self.listed.len() * 4
            + self.position.len() * 4
            + self
                .functions
                .iter()
                .map(|function| {
                    (function.params.len() + function.returns.len()) * 4
                        + function.visited.iter().map(|v| v.len() * 4).sum::<usize>()
                })
                .sum::<usize>()) as u64
    }
}
