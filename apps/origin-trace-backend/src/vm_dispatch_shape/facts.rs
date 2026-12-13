//! Symbolic facts of one Wasm function body: the value nodes, the operand-stack
//! simulation that records them, and the traces a selector query returns.
use super::{Intervals, MAX_QUERY_STEPS, Memory, Meter, Repeats, Source, priority};
use crate::vm::wasm_control::{BlockKind, Control};
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{BTreeMap, HashMap},
};
use wasmparser::{FuncValidator, FunctionBody, Operator, ValidatorResources};

pub(super) type NodeId = usize;
pub(super) const UNKNOWN: NodeId = 0;

#[derive(Clone, Debug)]
pub(super) enum Node {
    Unknown,
    Const(i64),
    Local(u32),
    Global(u32),
    Load {
        op: &'static str,
        addr: NodeId,
        offset: u64,
        at: usize,
    },
    Bin {
        op: &'static str,
        a: NodeId,
        b: NodeId,
    },
    Un {
        op: &'static str,
        a: NodeId,
    },
    Call {
        callee: Option<u32>,
        at: usize,
    },
}

pub(super) enum DispatchOp {
    BrTable { arms: u32 },
    CallIndirect { table: u32, ty: u32, tail: bool },
}

pub(super) struct Query {
    pub(super) trace: Trace,
    pub(super) repeats: Repeats,
    pub(super) range: Option<(usize, usize)>,
    pub(super) limited: bool,
}

pub(super) struct Dispatch {
    pub(super) op: DispatchOp,
    pub(super) offset: usize,
    pub(super) size: usize,
    pub(super) selector: NodeId,
}

pub(super) struct Compare {
    pub(super) subject: NodeId,
    pub(super) constant: i64,
    pub(super) offset: usize,
    pub(super) size: usize,
}

struct Frame {
    height: usize,
    is_loop: bool,
    start: usize,
}

/// Symbolic facts of one function body: an operand-stack simulation typed
/// by validator arity, so an unmodeled operator consumes and produces the
/// right number of unknown values instead of wiping the stack.
pub(super) struct Facts<'a> {
    pub(super) meter: &'a Meter,
    pub(super) memory: Memory,
    pub(super) params: u32,
    pub(super) nodes: Vec<Node>,
    pub(super) defs: BTreeMap<u32, Vec<(usize, NodeId)>>,
    /// (offset, address, memarg offset, stored value)
    pub(super) stores: Vec<(usize, NodeId, u64, NodeId)>,
    pub(super) loops: Vec<(usize, usize)>,
    pub(super) dispatch: Vec<Dispatch>,
    pub(super) compares: Vec<Compare>,
    /// Writes of each global, in offset order.
    pub(super) global_defs: BTreeMap<u32, Vec<(usize, NodeId)>>,
    /// Values left as the function's result at `return` or its final `end`.
    pub(super) returns: Vec<NodeId>,
    /// Functions of the module whose result is a cursor fetch at a position
    /// they advance themselves, with that fetch's source.
    pub(super) fetchers: std::rc::Rc<HashMap<u32, Source>>,
    /// Per (table, type) of an indirect call whose reachable handlers each
    /// return a persistent fetch or only constants, at least one fetching:
    /// that fetch's source, or None when too many handlers to check.
    pub(super) chains: std::rc::Rc<HashMap<(u32, u32), Option<Source>>>,
    pub(super) local_memo: RefCell<BTreeMap<u32, Memo>>,
    pub(super) in_progress: RefCell<Vec<u32>>,
    pub(super) steps: Cell<u64>,
    pub(super) step_limit: Cell<u64>,
    /// Deepest trace depth reached by the current computation.
    pub(super) deepest: Cell<u8>,
    /// A bound cut the current query short: its result is an honest unknown.
    pub(super) limited: Cell<bool>,
    /// The depth bound cut the current computation; it is never memoized,
    /// because a shallower query could complete it.
    pub(super) depth_cut: Cell<bool>,
    /// The function ran out of symbolic nodes during simulation.
    pub(super) nodes_exhausted: bool,
    /// Stores grouped by the memory slot they write, built once.
    pub(super) stores_by_slot: OnceCell<HashMap<SlotKey, Vec<(usize, NodeId)>>>,
    pub(super) advanced_memo: RefCell<BTreeMap<u32, bool>>,
    pub(super) reloaded_memo: RefCell<BTreeMap<u32, Option<SlotKey>>>,
    /// Whether a local's writes advance a given slot, keyed by (local, slot,
    /// carrier); each (local, slot) is walked once.
    pub(super) slot_advance_memo: RefCell<HashMap<SlotAdvanceKey, bool>>,
    /// Whether a loop stores an advance of a slot back, keyed by (slot,
    /// carrier, loop): every site reading that slot shares one walk.
    pub(super) loop_store_memo: RefCell<HashMap<LoopStoreKey, Vec<usize>>>,
    /// Loops sorted by start with each one's enclosing loop, built once, so
    /// a containment query walks only the nesting chain.
    pub(super) loop_tree: OnceCell<Intervals>,
}

/// (followed local, slot, carrier local).
type SlotAdvanceKey = (u32, SlotKey, Option<u32>);
/// (slot, carrier local, loop range).
type LoopStoreKey = (SlotKey, Option<u32>);

/// A local trace plus what computing it fresh costs: the steps it consumes
/// and how many levels below its own depth it reaches. A memo hit charges
/// both, so a result never depends on the order sites are queried. When the
/// step budget cut the computation, `cost` is a lower bound: a hit that
/// cannot afford it is limited, exactly as recomputing would be, and any
/// other hit recomputes.
#[derive(Clone)]
pub(super) struct Memo {
    pub(super) traces: Vec<Trace>,
    pub(super) cost: u64,
    pub(super) height: u8,
    pub(super) exhausted: bool,
}

/// A memory slot as (rendered base, byte offset).
pub(super) type SlotKey = (String, u64);

pub(super) fn preferred(traces: &[Trace]) -> Trace {
    traces
        .iter()
        .max_by_key(|trace| (priority(trace.source), std::cmp::Reverse(trace.anchor)))
        .cloned()
        .unwrap_or_else(|| Trace::new(Source::Unknown))
}

#[derive(Clone, Debug)]
pub(super) struct Trace {
    pub(super) source: Source,
    /// Locals whose writes advance a cursor or state variable.
    pub(super) advancing: Vec<u32>,
    /// Memory slots (rendered base, byte offset) a frame_slot selector or
    /// its pc is reloaded from, with the reloaded local when there is one.
    pub(super) slots: Vec<(Option<u32>, (String, u64))>,
    /// Offset of the closest producing write or load, when not at the site.
    pub(super) anchor: Option<usize>,
    /// The single local definition used, rendered for evidence.
    pub(super) definition: Option<NodeId>,
    /// The selector is a table read keyed by a cursor-loaded value, not the
    /// fetched value itself.
    pub(super) through_lookup: bool,
    /// Globals the function advances arithmetically, used as the cursor.
    pub(super) globals: Vec<u32>,
    /// The function whose result is the fetched value, when the selector is
    /// a call to a helper that fetches at a cursor it advances itself.
    pub(super) helper: Option<u32>,
    /// The selector is an earlier indirect call's result, and every handler
    /// that call can reach returns such a fetch or ends the chain with a
    /// constant: a threaded chain.
    pub(super) chained: bool,
}

impl Trace {
    pub(super) fn new(source: Source) -> Self {
        Self {
            source,
            advancing: Vec::new(),
            slots: Vec::new(),
            anchor: None,
            definition: None,
            through_lookup: false,
            globals: Vec::new(),
            helper: None,
            chained: false,
        }
    }
}

fn binary_op(op: &Operator<'_>) -> Option<&'static str> {
    Some(match op {
        Operator::I32Add => "i32.add",
        Operator::I32Sub => "i32.sub",
        Operator::I32Mul => "i32.mul",
        Operator::I32DivU => "i32.div_u",
        Operator::I32RemU => "i32.rem_u",
        Operator::I32And => "i32.and",
        Operator::I32Or => "i32.or",
        Operator::I32Xor => "i32.xor",
        Operator::I32Shl => "i32.shl",
        Operator::I32ShrU => "i32.shr_u",
        Operator::I32ShrS => "i32.shr_s",
        Operator::I32Eq => "i32.eq",
        Operator::I32Ne => "i32.ne",
        Operator::I64Add => "i64.add",
        Operator::I64Sub => "i64.sub",
        Operator::I64Mul => "i64.mul",
        Operator::I64And => "i64.and",
        Operator::I64Or => "i64.or",
        Operator::I64Xor => "i64.xor",
        Operator::I64Shl => "i64.shl",
        Operator::I64ShrU => "i64.shr_u",
        Operator::I64ShrS => "i64.shr_s",
        Operator::I64Eq => "i64.eq",
        Operator::I64Ne => "i64.ne",
        _ => return None,
    })
}

fn unary_op(op: &Operator<'_>) -> Option<&'static str> {
    Some(match op {
        Operator::I32Eqz => "i32.eqz",
        Operator::I64Eqz => "i64.eqz",
        Operator::I32WrapI64 => "i32.wrap_i64",
        Operator::I64ExtendI32U => "i64.extend_i32_u",
        Operator::I64ExtendI32S => "i64.extend_i32_s",
        Operator::I32Extend8S => "i32.extend8_s",
        Operator::I32Extend16S => "i32.extend16_s",
        _ => return None,
    })
}

fn load_op(op: &Operator<'_>) -> Option<(&'static str, u64)> {
    Some(match op {
        Operator::I32Load { memarg } => ("i32.load", memarg.offset),
        Operator::I32Load8U { memarg } => ("i32.load8_u", memarg.offset),
        Operator::I32Load8S { memarg } => ("i32.load8_s", memarg.offset),
        Operator::I32Load16U { memarg } => ("i32.load16_u", memarg.offset),
        Operator::I32Load16S { memarg } => ("i32.load16_s", memarg.offset),
        Operator::I64Load { memarg } => ("i64.load", memarg.offset),
        Operator::I64Load8U { memarg } => ("i64.load8_u", memarg.offset),
        Operator::I64Load16U { memarg } => ("i64.load16_u", memarg.offset),
        Operator::I64Load32U { memarg } => ("i64.load32_u", memarg.offset),
        _ => return None,
    })
}

pub(super) fn store_offset(op: &Operator<'_>) -> Option<u64> {
    Some(match op {
        Operator::I32Store { memarg }
        | Operator::I32Store8 { memarg }
        | Operator::I32Store16 { memarg }
        | Operator::I64Store { memarg }
        | Operator::I64Store8 { memarg }
        | Operator::I64Store16 { memarg }
        | Operator::I64Store32 { memarg } => memarg.offset,
        _ => return None,
    })
}

fn ends_flow(op: &Operator<'_>) -> bool {
    matches!(
        op,
        Operator::Br { .. }
            | Operator::BrTable { .. }
            | Operator::Return
            | Operator::Unreachable
            | Operator::ReturnCall { .. }
            | Operator::ReturnCallIndirect { .. }
            | Operator::ReturnCallRef { .. }
            | Operator::Throw { .. }
            | Operator::ThrowRef
            | Operator::Rethrow { .. }
    )
}

impl<'a> Facts<'a> {
    fn node(&mut self, node: Node) -> NodeId {
        if !self.memory.push(&mut self.nodes, node) {
            self.nodes_exhausted = true;
            return UNKNOWN;
        }
        self.nodes.len() - 1
    }

    /// None when the body does not decode or the meter runs out.
    pub(super) fn simulate(
        body: &FunctionBody<'_>,
        mut validator: Option<FuncValidator<ValidatorResources>>,
        params: u32,
        meter: &'a Meter,
    ) -> Option<Self> {
        let mut facts = Facts {
            meter,
            memory: Memory::new(meter),
            params,
            nodes: vec![Node::Unknown],
            defs: BTreeMap::new(),
            stores: Vec::new(),
            loops: Vec::new(),
            dispatch: Vec::new(),
            compares: Vec::new(),
            global_defs: BTreeMap::new(),
            returns: Vec::new(),
            fetchers: std::rc::Rc::default(),
            chains: std::rc::Rc::default(),
            local_memo: RefCell::new(BTreeMap::new()),
            in_progress: RefCell::new(Vec::new()),
            steps: Cell::new(0),
            step_limit: Cell::new(MAX_QUERY_STEPS),
            deepest: Cell::new(0),
            limited: Cell::new(false),
            depth_cut: Cell::new(false),
            nodes_exhausted: false,
            stores_by_slot: OnceCell::new(),
            advanced_memo: RefCell::new(BTreeMap::new()),
            reloaded_memo: RefCell::new(BTreeMap::new()),
            slot_advance_memo: RefCell::new(HashMap::new()),
            loop_store_memo: RefCell::new(HashMap::new()),
            loop_tree: OnceCell::new(),
        };
        if !facts
            .memory
            .keep((std::mem::size_of::<Node>() + 128) as u64)
        {
            return None;
        }
        if let Some(v) = validator.as_mut() {
            let mut locals = body.get_locals_reader().ok()?;
            for _ in 0..locals.get_count() {
                let offset = locals.original_position();
                let (count, ty) = locals.read().ok()?;
                if v.define_locals(offset, count, ty).is_err() {
                    validator = None;
                    break;
                }
            }
        }
        let temporary = Memory::new(meter);
        let mut reader = body.get_operators_reader().ok()?;
        let mut stack: Vec<NodeId> = Vec::new();
        let mut frames: Vec<Frame> = Vec::new();
        while !reader.eof() {
            if !meter.charge(1) {
                return None;
            }
            let start = reader.original_position();
            let op = reader.read().ok()?;
            let end = reader.original_position();
            let arity = validator.as_ref().and_then(|v| op.operator_arity(v));
            if let Some(v) = validator.as_mut()
                && v.op(start, &op).is_err()
            {
                validator = None;
            }
            let floor = frames.last().map_or(0, |frame| frame.height);
            let pop = |stack: &mut Vec<NodeId>| {
                if stack.len() > floor {
                    stack.pop().unwrap_or(UNKNOWN)
                } else {
                    UNKNOWN
                }
            };
            let control = crate::vm::wasm_control::control(&op);
            match &op {
                _ if matches!(control, Control::Open(_)) => {
                    if control == Control::Open(BlockKind::If) {
                        let condition = pop(&mut stack);
                        facts.compare(condition, start, end - start);
                    }
                    let carried = arity.map_or(0, |(_, results)| results as usize);
                    for _ in 0..carried {
                        pop(&mut stack);
                    }
                    temporary.push(
                        &mut frames,
                        Frame {
                            height: stack.len(),
                            is_loop: control == Control::Open(BlockKind::Loop),
                            start,
                        },
                    );
                    for _ in 0..carried {
                        if !meter.charge(1) || !temporary.push(&mut stack, UNKNOWN) {
                            return None;
                        }
                    }
                }
                // `else`, `catch` and `catch_all` restart the frame's stack.
                _ if matches!(control, Control::Arm(_)) => {
                    if let Some(frame) = frames.last() {
                        stack.truncate(frame.height);
                    }
                    let carried = arity.map_or(0, |(_, params)| params as usize);
                    for _ in 0..carried {
                        if !meter.charge(1) || !temporary.push(&mut stack, UNKNOWN) {
                            return None;
                        }
                    }
                }
                _ if matches!(control, Control::Close { .. }) => {
                    if let Some(frame) = frames.pop() {
                        stack.truncate(frame.height);
                        if frame.is_loop {
                            facts.memory.push(&mut facts.loops, (frame.start, end));
                        }
                        let results = arity.map_or(0, |(_, results)| results as usize);
                        for _ in 0..results {
                            if !meter.charge(1) || !temporary.push(&mut stack, UNKNOWN) {
                                return None;
                            }
                        }
                    } else if let Some(&value) = stack.last() {
                        // The function's final `end`: its result.
                        facts.memory.push(&mut facts.returns, value);
                    }
                }
                Operator::GlobalSet { global_index } => {
                    let value = pop(&mut stack);
                    if !facts.global_defs.contains_key(global_index) && !facts.memory.keep(96) {
                        return None;
                    }
                    facts.memory.push(
                        facts.global_defs.entry(*global_index).or_default(),
                        (start, value),
                    );
                }
                Operator::LocalGet { local_index } => {
                    let id = facts.node(Node::Local(*local_index));
                    temporary.push(&mut stack, id);
                }
                Operator::LocalSet { local_index } | Operator::LocalTee { local_index } => {
                    let value = pop(&mut stack);
                    if !facts.defs.contains_key(local_index) && !facts.memory.keep(96) {
                        return None;
                    }
                    facts
                        .memory
                        .push(facts.defs.entry(*local_index).or_default(), (start, value));
                    if matches!(op, Operator::LocalTee { .. }) {
                        temporary.push(&mut stack, value);
                    }
                }
                Operator::GlobalGet { global_index } => {
                    let id = facts.node(Node::Global(*global_index));
                    temporary.push(&mut stack, id);
                }
                Operator::I32Const { value } => {
                    let id = facts.node(Node::Const(i64::from(*value)));
                    temporary.push(&mut stack, id);
                }
                Operator::I64Const { value } => {
                    let id = facts.node(Node::Const(*value));
                    temporary.push(&mut stack, id);
                }
                Operator::BrIf { .. } => {
                    let condition = pop(&mut stack);
                    facts.compare(condition, start, end - start);
                }
                Operator::BrTable { targets } => {
                    let selector = pop(&mut stack);
                    facts.memory.push(
                        &mut facts.dispatch,
                        Dispatch {
                            op: DispatchOp::BrTable {
                                arms: targets.len(),
                            },
                            offset: start,
                            size: end - start,
                            selector,
                        },
                    );
                    if let Some(frame) = frames.last() {
                        stack.truncate(frame.height);
                    } else {
                        stack.clear();
                    }
                }
                Operator::CallIndirect {
                    type_index,
                    table_index,
                }
                | Operator::ReturnCallIndirect {
                    type_index,
                    table_index,
                } => {
                    let selector = pop(&mut stack);
                    facts.memory.push(
                        &mut facts.dispatch,
                        Dispatch {
                            op: DispatchOp::CallIndirect {
                                table: *table_index,
                                ty: *type_index,
                                tail: matches!(op, Operator::ReturnCallIndirect { .. }),
                            },
                            offset: start,
                            size: end - start,
                            selector,
                        },
                    );
                    let Some((params, results)) = arity else {
                        // Without arity the call's operands and results are
                        // unknown: drop to the frame floor, never guess.
                        stack.truncate(floor);
                        continue;
                    };
                    for _ in 1..params {
                        pop(&mut stack);
                    }
                    if ends_flow(&op) {
                        stack.truncate(floor);
                    } else {
                        for index in 0..results {
                            let id = if index == 0 {
                                facts.node(Node::Call {
                                    callee: None,
                                    at: start,
                                })
                            } else {
                                UNKNOWN
                            };
                            temporary.push(&mut stack, id);
                        }
                    }
                }
                Operator::Call { function_index } => {
                    let Some((params, results)) = arity else {
                        stack.truncate(floor);
                        continue;
                    };
                    for _ in 0..params {
                        pop(&mut stack);
                    }
                    for index in 0..results {
                        let id = if index == 0 {
                            facts.node(Node::Call {
                                callee: Some(*function_index),
                                at: start,
                            })
                        } else {
                            UNKNOWN
                        };
                        temporary.push(&mut stack, id);
                    }
                }
                other => {
                    if matches!(other, Operator::Return) && stack.len() > floor {
                        let value = *stack.last().expect("returned value");
                        facts.memory.push(&mut facts.returns, value);
                    }
                    if let Some((name, offset)) = load_op(other) {
                        let addr = pop(&mut stack);
                        let id = facts.node(Node::Load {
                            op: name,
                            addr,
                            offset,
                            at: start,
                        });
                        temporary.push(&mut stack, id);
                    } else if let Some(offset) = store_offset(other) {
                        let value = pop(&mut stack);
                        let addr = pop(&mut stack);
                        facts
                            .memory
                            .push(&mut facts.stores, (start, addr, offset, value));
                    } else if let Some(name) = binary_op(other) {
                        let b = pop(&mut stack);
                        let a = pop(&mut stack);
                        let id = facts.node(Node::Bin { op: name, a, b });
                        temporary.push(&mut stack, id);
                    } else if let Some(name) = unary_op(other) {
                        let a = pop(&mut stack);
                        let id = facts.node(Node::Un { op: name, a });
                        temporary.push(&mut stack, id);
                    } else if let Some((params, results)) = arity {
                        for _ in 0..params {
                            pop(&mut stack);
                        }
                        for _ in 0..results {
                            if !meter.charge(1) || !temporary.push(&mut stack, UNKNOWN) {
                                return None;
                            }
                        }
                    } else {
                        // Without validator arity the effect is unknown; drop
                        // to the frame floor so no stale value becomes a selector.
                        stack.truncate(floor);
                    }
                    if ends_flow(other) {
                        stack.truncate(floor);
                    }
                }
            }
        }
        (!meter.exhausted()).then_some(facts)
    }

    fn compare(&mut self, condition: NodeId, offset: usize, size: usize) {
        let pair = match self.nodes[condition] {
            Node::Bin {
                op: "i32.eq" | "i32.ne" | "i64.eq" | "i64.ne",
                a,
                b,
            } => match (&self.nodes[a], &self.nodes[b]) {
                (_, Node::Const(value)) => Some((a, *value)),
                (Node::Const(value), _) => Some((b, *value)),
                _ => None,
            },
            Node::Un {
                op: "i32.eqz" | "i64.eqz",
                a,
            } => Some((a, 0)),
            _ => None,
        };
        if let Some((subject, constant)) = pair {
            self.memory.push(
                &mut self.compares,
                Compare {
                    subject,
                    constant,
                    offset,
                    size,
                },
            );
        }
    }
}
