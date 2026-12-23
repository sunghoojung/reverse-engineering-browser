//! Which branches of a JavaScript function decide one thing together.
//!
//! A `switch` over numbers close to each other is one bytecode. The same choice
//! written as an if ladder, a search by halves or a `switch` with no jump table
//! is many: each test compares the same value and passes control to the next.
//! This module joins such tests into one tree, whose leaves are the places the
//! choice can end at, so that a reader sees one choice whatever its shape is.
//!
//! Two tests belong to one tree when control comes to the second only from
//! tests of the tree, nothing between them can be a handler's work (no store, no
//! call, no register written that is read after the second test), and both look
//! at the same value. What a value is comes from
//! numbering what the bytecodes compute, from the stored code alone: nothing
//! here reads a value of the recorded run.
//!
//! V8 writes tests of its own before a jump table, for a value that is no small
//! integer: such a value goes to the `default` from there. They are part of the
//! choice, though they keep the integer in a register that the table reads.
//! That no source position stands at them tells them from a handler's work.
use super::js_code::{BytecodeTable, JClass, JsCode, Registers, Use};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The operand value of register 0. V8 writes the short forms `Star0` to
/// `Star15` with no operand; every other bytecode names a register by this
/// minus its number. It is a frame slot: the context, the function, the argument
/// count, the bytecode array, the offset and the feedback vector stand between
/// the frame pointer and register 0, on x64 and arm64 alike
/// (`UnoptimizedFrameConstants::kRegisterFileFromFp`). A wrong value here would
/// only leave tests unjoined.
const REGISTER_ZERO: i64 = -7;

/// A decision of a branch: 0 or 1, a table index, or `u32::MAX` for a switch
/// that found no entry.
pub type Outcome = u32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tree {
    /// Ordinal of the first test.
    pub root: u32,
    /// Every decision that ends the choice, and the ordinal it ends at.
    pub leaves: BTreeMap<(u32, Outcome), u32>,
}

type Id = u32;

#[derive(Clone, PartialEq, Eq, Hash)]
enum Value {
    Const,
    /// What a register held where the tree's code begins.
    LiveIn(i64),
    LiveInAccumulator,
    /// Something new each time: the result of a bytecode this module does not
    /// follow.
    Fresh(u32),
    /// A computation: the same inputs give the same value while nothing was
    /// stored, which `epoch` counts.
    Of {
        opcode: u8,
        epoch: u32,
        args: Vec<Arg>,
    },
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Arg {
    Id(Id),
    Value(i64),
}

#[derive(Default)]
struct Values {
    all: Vec<Value>,
    ids: HashMap<Value, Id>,
    fresh: u32,
    /// Per value: whether its inputs are what a test is about, and not itself.
    arithmetic: Vec<bool>,
}

impl Values {
    fn id(&mut self, value: Value, arithmetic: bool) -> Id {
        if let Some(id) = self.ids.get(&value) {
            return *id;
        }
        let id = self.all.len() as Id;
        self.all.push(value.clone());
        self.arithmetic.push(arithmetic);
        self.ids.insert(value, id);
        id
    }
    fn new_one(&mut self) -> Id {
        self.fresh += 1;
        self.id(Value::Fresh(self.fresh), false)
    }
    /// The values a test of `id` is about: the inputs of its arithmetic and
    /// comparisons, constants left out.
    fn about(&self, id: Id, out: &mut BTreeSet<Id>, budget: &mut usize) {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        match &self.all[id as usize] {
            Value::Const => {}
            Value::Of { args, .. } if self.arithmetic[id as usize] => {
                for arg in args {
                    if let Arg::Id(id) = arg {
                        self.about(*id, out, budget);
                    }
                }
            }
            _ => {
                out.insert(id);
            }
        }
    }
}

/// What the accumulator and the registers hold.
#[derive(Clone, Default)]
struct Env {
    accumulator: Option<Id>,
    registers: BTreeMap<i64, Id>,
    epoch: u32,
}

/// What a bytecode does, by the name the stream's own table gives it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Does {
    Constant,
    /// `Ldar`, `Star`, `Mov`.
    Copy,
    /// Computes from its inputs and nothing else.
    Arithmetic,
    /// Reads the heap: the same answer until something is stored.
    Load,
    Nothing,
    /// Can change anything: a store, a call, an allocation, or a bytecode this
    /// module has no name for.
    Anything,
}

fn does(name: &str) -> Does {
    const CONSTANTS: [&str; 9] = [
        "LdaZero",
        "LdaSmi",
        "LdaUndefined",
        "LdaNull",
        "LdaTheHole",
        "LdaTrue",
        "LdaFalse",
        "LdaConstant",
        "LdaSmiExtraWide",
    ];
    const ARITHMETIC: [&str; 24] = [
        "Add",
        "Sub",
        "Mul",
        "Div",
        "Mod",
        "Exp",
        "BitwiseOr",
        "BitwiseXor",
        "BitwiseAnd",
        "ShiftLeft",
        "ShiftRight",
        "ShiftRightLogical",
        "Inc",
        "Dec",
        "Negate",
        "BitwiseNot",
        "LogicalNot",
        "ToBooleanLogicalNot",
        "ToBoolean",
        "TypeOf",
        "ToNumber",
        "ToNumeric",
        "ToString",
        "ToName",
    ];
    if CONSTANTS.contains(&name) {
        return Does::Constant;
    }
    if name == "Ldar" || name == "Mov" || name.starts_with("Star") {
        return Does::Copy;
    }
    if name.starts_with("Test") || ARITHMETIC.contains(&name.trim_end_matches("Smi")) {
        return Does::Arithmetic;
    }
    if name == "TraceEnter" || name == "IncBlockCounter" {
        return Does::Nothing;
    }
    let load = name.starts_with("LdaGlobal")
        || name.starts_with("LdaCurrent")
        || name.starts_with("LdaImmutable")
        || name.starts_with("LdaContextSlot")
        || name.starts_with("GetNamedProperty")
        || name.starts_with("GetKeyedProperty");
    if load { Does::Load } else { Does::Anything }
}

struct Reader<'a> {
    code: &'a JsCode,
    table: &'a BytecodeTable,
    values: Values,
}

impl Reader<'_> {
    fn register(&mut self, env: &Env, register: i64) -> Id {
        match env.registers.get(&register) {
            Some(id) => *id,
            None => self.values.id(Value::LiveIn(register), false),
        }
    }
    fn accumulator(&mut self, env: &Env) -> Id {
        env.accumulator
            .unwrap_or_else(|| self.values.id(Value::LiveInAccumulator, false))
    }

    /// Runs one straight-line bytecode over `env`. False when it can change
    /// anything.
    fn step(&mut self, env: &mut Env, ordinal: u32) -> bool {
        let opcode = self.code.insns[ordinal as usize].opcode;
        let name = self.table.name(opcode);
        let what = does(name);
        let uses = self.code.uses(ordinal, self.table);
        match what {
            Does::Nothing => {}
            Does::Constant => env.accumulator = Some(self.values.id(Value::Const, false)),
            Does::Copy => match (name, uses.as_slice()) {
                ("Ldar", [Use::Reg(from)]) => {
                    env.accumulator = Some(self.register(env, *from));
                }
                ("Mov", [Use::Reg(from), Use::RegOut(to)]) => {
                    let id = self.register(env, *from);
                    env.registers.insert(*to, id);
                }
                ("Star", [Use::RegOut(to)]) => {
                    let id = self.accumulator(env);
                    env.registers.insert(*to, id);
                }
                _ => {
                    let Some(register) = short_star(name) else {
                        return self.anything(env, &uses);
                    };
                    let id = self.accumulator(env);
                    env.registers.insert(register, id);
                }
            },
            Does::Arithmetic | Does::Load => {
                let mut args = vec![Arg::Id(self.accumulator(env))];
                for one in &uses {
                    match one {
                        Use::Reg(r) => args.push(Arg::Id(self.register(env, *r))),
                        Use::Value(v) => args.push(Arg::Value(*v)),
                        Use::Slot => {}
                        Use::RegOut(_) | Use::Other => return self.anything(env, &uses),
                    }
                }
                // A named or global load does not read the accumulator, whose
                // leftover would make two equal loads look different.
                if what == Does::Load && !name.starts_with("GetKeyedProperty") {
                    args.remove(0);
                }
                let arithmetic = what == Does::Arithmetic;
                let epoch = if arithmetic { 0 } else { env.epoch };
                env.accumulator = Some(self.values.id(
                    Value::Of {
                        opcode,
                        epoch,
                        args,
                    },
                    arithmetic,
                ));
            }
            Does::Anything => return self.anything(env, &uses),
        }
        true
    }

    fn anything(&mut self, env: &mut Env, uses: &[Use]) -> bool {
        self.values.fresh += 1;
        env.epoch = self.values.fresh;
        env.accumulator = Some(self.values.new_one());
        for one in uses {
            match one {
                Use::RegOut(r) => {
                    let id = self.values.new_one();
                    env.registers.insert(*r, id);
                }
                Use::Other => {
                    // Registers it may write are not named one by one.
                    env.registers.clear();
                }
                _ => {}
            }
        }
        false
    }

    fn about(&mut self, env: &Env) -> BTreeSet<Id> {
        let mut out = BTreeSet::new();
        let id = self.accumulator(env);
        self.values.about(id, &mut out, &mut 256);
        out
    }
}

/// Bytecodes looked at in all to find who reads the registers of one function.
/// Past it a register counts as read, which leaves tests unjoined.
const LIVE_BUDGET: usize = 1 << 22;

/// Which registers a later bytecode reads.
struct Live<'a> {
    code: &'a JsCode,
    table: &'a BytecodeTable,
    known: HashMap<(u32, i64), bool>,
    /// Per ordinal, the last question that went through it.
    seen: Vec<u32>,
    asked: u32,
    budget: usize,
}

impl Live<'_> {
    /// Every register the bytecode writes.
    fn written(&self, ordinal: u32) -> Vec<i64> {
        if let Some(register) = short_star(self.name(ordinal)) {
            return vec![register];
        }
        self.code
            .registers(ordinal, self.table)
            .iter()
            .filter(|r| r.written)
            .flat_map(|r| (0..r.count as i64).map(|i| r.first - i))
            .collect()
    }

    fn name(&self, ordinal: u32) -> &str {
        self.table.name(self.code.insns[ordinal as usize].opcode)
    }

    /// Whether what `register` holds after the bytecode at `ordinal` may be
    /// read before it is written again.
    fn after(&mut self, ordinal: u32, register: i64) -> bool {
        if let Some(known) = self.known.get(&(ordinal, register)) {
            return *known;
        }
        let live = self.look(ordinal, register);
        self.known.insert((ordinal, register), live);
        live
    }

    fn look(&mut self, ordinal: u32, register: i64) -> bool {
        self.asked += 1;
        let mut open = Vec::new();
        self.code.next(ordinal, &mut open);
        self.thrown(ordinal, &mut open);
        while let Some(at) = open.pop() {
            let Some(seen) = self.seen.get_mut(at as usize) else {
                continue;
            };
            if std::mem::replace(seen, self.asked) == self.asked {
                continue;
            }
            if self.budget == 0 {
                return true;
            }
            self.budget -= 1;
            let names = |r: &Registers| (0..r.count as i64).contains(&(r.first - register));
            let registers = self.code.registers(at, self.table);
            if registers.iter().any(|r| r.read && names(r)) {
                return true;
            }
            // A bytecode that throws has not written what it was to write.
            self.thrown(at, &mut open);
            if registers.iter().any(|r| r.written && names(r))
                || short_star(self.name(at)) == Some(register)
            {
                continue;
            }
            self.code.next(at, &mut open);
        }
        false
    }

    fn thrown(&self, ordinal: u32, open: &mut Vec<u32>) {
        let offset = self.code.insns[ordinal as usize].offset;
        if let Some(handler) = self.code.handler_at(offset) {
            open.extend(self.code.ordinal(handler.handler));
        }
    }
}

/// The register a `Star0` to `Star15` writes.
fn short_star(name: &str) -> Option<i64> {
    let n: i64 = name.strip_prefix("Star")?.parse().ok()?;
    Some(REGISTER_ZERO - n)
}

/// A way control comes to an ordinal.
#[derive(Clone, Copy)]
struct Edge {
    /// The branch and its decision; `None` for the function's entry, a loop's
    /// jump back and an exception handler.
    from: Option<(u32, Outcome)>,
    to: u32,
}

struct Node {
    tree: usize,
    env: Env,
    about: BTreeSet<Id>,
}

/// The trees of a function, by root. A branch alone is a tree of one test.
pub fn trees(code: &JsCode, table: &BytecodeTable) -> Vec<Tree> {
    let n = code.insns.len();
    // The first branch control meets from each ordinal, over straight code and
    // unconditional jumps, which only go forward.
    let mut next = vec![u32::MAX; n + 1];
    for at in (0..n).rev() {
        let insn = &code.insns[at];
        next[at] = match insn.class {
            JClass::Plain | JClass::TraceEnter => next[at + 1],
            JClass::Jump if insn.a as usize > at => next[insn.a as usize],
            JClass::JumpIf | JClass::Switch => at as u32,
            _ => u32::MAX,
        };
    }
    let mut edges = vec![Edge { from: None, to: 0 }];
    for (at, insn) in code.insns.iter().enumerate() {
        let at = at as u32;
        match insn.class {
            JClass::JumpIf => {
                edges.push(Edge {
                    from: Some((at, 0)),
                    to: at + 1,
                });
                edges.push(Edge {
                    from: Some((at, 1)),
                    to: insn.a,
                });
            }
            JClass::JumpLoop => edges.push(Edge {
                from: None,
                to: insn.a,
            }),
            JClass::Switch => {
                edges.push(Edge {
                    from: Some((at, u32::MAX)),
                    to: at + 1,
                });
                for index in 0..insn.b {
                    // An entry the table leaves out goes nowhere of its own.
                    if let Ok(to) = code.switch_target(at, index) {
                        edges.push(Edge {
                            from: Some((at, index)),
                            to,
                        });
                    }
                }
            }
            _ => {}
        }
    }
    for handler in &code.handlers {
        if let Some(to) = code.ordinal(handler.handler) {
            edges.push(Edge { from: None, to });
        }
    }
    let mut into: BTreeMap<u32, Vec<Edge>> = BTreeMap::new();
    for edge in &edges {
        let at = next.get(edge.to as usize).copied().unwrap_or(u32::MAX);
        if at != u32::MAX {
            into.entry(at).or_default().push(*edge);
        }
    }
    let mut reader = Reader {
        code,
        table,
        values: Values::default(),
    };
    let mut live = Live {
        code,
        table,
        known: HashMap::new(),
        seen: vec![0; n],
        asked: 0,
        budget: LIVE_BUDGET,
    };
    let mut nodes: BTreeMap<u32, Node> = BTreeMap::new();
    let mut trees: Vec<Tree> = Vec::new();
    let mut inside: BTreeSet<(u32, Outcome)> = BTreeSet::new();
    for (at, insn) in code.insns.iter().enumerate() {
        if !matches!(insn.class, JClass::JumpIf | JClass::Switch) {
            continue;
        }
        let at = at as u32;
        let coming = into.get(&at).map_or(&[][..], Vec::as_slice);
        if let Some(node) = joined(&mut reader, &mut live, &nodes, at, coming) {
            inside.extend(coming.iter().filter_map(|e| e.from));
            nodes.insert(at, node);
            continue;
        }
        // A tree of its own: what it tests is read from the straight code
        // before it.
        let mut start = at;
        while start > 0 && !code.insns[start as usize - 1].class.stops() {
            start -= 1;
        }
        let mut env = Env::default();
        for ordinal in start..at {
            reader.step(&mut env, ordinal);
        }
        let about = reader.about(&env);
        nodes.insert(
            at,
            Node {
                tree: trees.len(),
                env,
                about,
            },
        );
        trees.push(Tree {
            root: at,
            leaves: BTreeMap::new(),
        });
    }
    for edge in &edges {
        if let Some(from) = edge.from
            && !inside.contains(&from)
        {
            trees[nodes[&from.0].tree].leaves.insert(from, edge.to);
        }
    }
    trees
}

/// Whether the bytecodes from one ordinal up to the test at another are V8's
/// own: they stand one after the other and no source position is at any of them.
fn unplaced(code: &JsCode, from: u32, test: u32) -> bool {
    let offset = |ordinal: u32| code.insns[ordinal as usize].offset;
    let first = code.positions.partition_point(|p| p.offset < offset(from));
    from <= test
        && code
            .positions
            .get(first)
            .is_none_or(|p| p.offset > offset(test))
}

/// The node of a test that goes on with the choice of the tests before it, or
/// `None` when it begins one.
fn joined(
    reader: &mut Reader,
    live: &mut Live,
    nodes: &BTreeMap<u32, Node>,
    at: u32,
    coming: &[Edge],
) -> Option<Node> {
    let mut found: Option<Node> = None;
    // The entries of one switch that go to the same place are one way.
    let mut seen = BTreeSet::new();
    for edge in coming {
        let (branch, _) = edge.from?;
        let parent = nodes.get(&branch)?;
        if branch >= at {
            return None;
        }
        if !seen.insert((branch, edge.to)) {
            continue;
        }
        let mut env = parent.env.clone();
        let mut ordinal = edge.to;
        let own = unplaced(reader.code, edge.to, at);
        while ordinal != at {
            let insn = &reader.code.insns[ordinal as usize];
            if insn.class == JClass::Jump {
                ordinal = insn.a;
                continue;
            }
            if !reader.step(&mut env, ordinal) {
                return None;
            }
            // `case 2: a = a + b; break;` is a handler, though nothing it does
            // leaves the frame.
            if !own && live.written(ordinal).iter().any(|r| live.after(at, *r)) {
                return None;
            }
            ordinal += 1;
        }
        let same: BTreeSet<Id> = reader
            .about(&env)
            .intersection(&parent.about)
            .copied()
            .collect();
        if same.is_empty() {
            return None;
        }
        found = Some(match found {
            None => Node {
                tree: parent.tree,
                env,
                about: same,
            },
            Some(mut node) => {
                if node.tree != parent.tree || node.about != same {
                    return None;
                }
                // Two ways here: only what both agree on is known.
                let names: Vec<i64> = node
                    .env
                    .registers
                    .keys()
                    .chain(env.registers.keys())
                    .copied()
                    .collect();
                for r in names {
                    if node.env.registers.get(&r) != env.registers.get(&r) {
                        node.env.registers.insert(r, reader.values.new_one());
                    }
                }
                if node.env.accumulator != env.accumulator {
                    node.env.accumulator = Some(reader.values.new_one());
                }
                if node.env.epoch != env.epoch {
                    return None;
                }
                node
            }
        });
    }
    found
}
