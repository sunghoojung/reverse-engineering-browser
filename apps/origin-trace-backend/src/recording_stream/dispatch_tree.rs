//! Which branches of a JavaScript function decide one thing together.
//!
//! A `switch` over numbers close to each other is one bytecode. The same choice
//! written as an if ladder, a search by halves or a `switch` with no jump table
//! is many: each test compares the same value and passes control to the next.
//! This module joins such tests into one tree, whose leaves are the places the
//! choice can end at, so that a reader sees one choice whatever its shape is.
//!
//! Two tests belong to one tree when control comes to the second only from
//! tests of the tree, nothing between them can be a handler's work, and both look
//! at the same value. What a value is comes from numbering what the bytecodes
//! compute, from the stored code alone: nothing here reads a value of the
//! recorded run.
//!
//! No handler's work is code that stores nothing, calls nothing and writes no
//! register that is read later. Neither is the code that works out what the
//! value is compared with, whatever it does: `case name('0x1'):` calls a function
//! before each test, and so does `else if (n === next())`. V8's own test before a
//! jump table keeps the integer it made in a register that the table reads. Such
//! code is told from a handler's by where it stands ([`Flow::starts`]): it ends
//! in the comparison, every way there goes through all of it, no statement begins
//! in it, for V8 keeps the position of each, and it runs only while the value has
//! equalled nothing. A statement may begin in the label of a `switch`, which
//! [`switch_labels`] knows by its shape.
use super::{
    js_code::{BytecodeTable, Insn, JClass, JsCode, Registers, Use},
    switch_labels,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The operand value of register 0. V8 writes the short forms `Star0` to
/// `Star15` with no operand; every other bytecode names a register by this
/// minus its number. It is a frame slot: the context, the function, the argument
/// count, the bytecode array, the offset and the feedback vector stand between
/// the frame pointer and register 0, on x64 and arm64 alike
/// (`UnoptimizedFrameConstants::kRegisterFileFromFp`). A wrong value here would
/// only leave tests unjoined.
const REGISTER_ZERO: i64 = -7;

/// `SourcePosition::flags` of a position that begins a statement.
const STATEMENT: u32 = 1;

/// A decision of a branch: 0 or 1, a table index, or `u32::MAX` for a switch
/// that found no entry.
pub type Outcome = u32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tree {
    /// Ordinal of the first test.
    pub root: u32,
    /// Every decision that ends the choice, and the ordinal it ends at.
    pub leaves: BTreeMap<(u32, Outcome), u32>,
    /// Another tree holds more tests of the same `switch`, and nothing shows how
    /// control goes from one to the other.
    pub apart: bool,
}

type Id = u32;

#[derive(Clone, PartialEq, Eq, Hash)]
enum Value {
    /// The bytecode that loads it and its operand.
    Const(u8, i64),
    /// What a register held where the tree's code begins.
    LiveIn(i64),
    LiveInAccumulator,
    /// Something new each time: the result of a bytecode this module does not
    /// follow.
    Fresh(u32),
    /// A computation: the same inputs give the same value while nothing was
    /// stored, which `epoch` counts. A variable that is never assigned again
    /// keeps its value for as long as its scope lasts, and `epoch` counts those.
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
            Value::Const(..) => {}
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
    /// What an equality compares the accumulator with. A `switch` keeps what it
    /// chooses on in a register and compares each label with it.
    fn compared(&self, id: Id, table: &BytecodeTable) -> Option<Id> {
        match &self.all[id as usize] {
            Value::Of { opcode, args, .. }
                if [STRICTLY, "TestEqual"].contains(&table.name(*opcode)) =>
            {
                args.iter().skip(1).find_map(|arg| match arg {
                    Arg::Id(id) => Some(*id),
                    Arg::Value(_) => None,
                })
            }
            _ => None,
        }
    }
}

/// The bytecode of `===`, and how a `switch` compares each label.
pub const STRICTLY: &str = "TestEqualStrict";

/// What the accumulator and the registers hold.
#[derive(Clone, Default)]
struct Env {
    accumulator: Option<Id>,
    registers: BTreeMap<i64, Id>,
    epoch: u32,
    scope: u32,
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
            Does::Constant => {
                let operand = uses.iter().find_map(|one| match one {
                    Use::Value(value) => Some(*value),
                    _ => None,
                });
                let value = Value::Const(opcode, operand.unwrap_or(0));
                env.accumulator = Some(self.values.id(value, false));
            }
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
                        return self.anything(env, ordinal);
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
                        Use::RegOut(_) | Use::Other => return self.anything(env, ordinal),
                    }
                }
                // A named or global load does not read the accumulator, whose
                // leftover would make two equal loads look different.
                if what == Does::Load && !name.starts_with("GetKeyedProperty") {
                    args.remove(0);
                }
                let arithmetic = what == Does::Arithmetic;
                let epoch = if arithmetic {
                    0
                } else if name.starts_with("LdaImmutable") {
                    env.scope
                } else {
                    env.epoch
                };
                env.accumulator = Some(self.values.id(
                    Value::Of {
                        opcode,
                        epoch,
                        args,
                    },
                    arithmetic,
                ));
            }
            Does::Anything => return self.anything(env, ordinal),
        }
        true
    }

    fn anything(&mut self, env: &mut Env, ordinal: u32) -> bool {
        self.values.fresh += 1;
        env.epoch = self.values.fresh;
        let name = self.table.name(self.code.insns[ordinal as usize].opcode);
        if ["PushContext", "PopContext"].contains(&name) {
            env.scope = env.epoch;
        }
        env.accumulator = Some(self.values.new_one());
        for register in written(self.code, self.table, ordinal) {
            let id = self.values.new_one();
            env.registers.insert(register, id);
        }
        false
    }

    /// Runs the code from `start` up to the test at `at`, which has no other way
    /// in and none out ([`Flow::starts`]).
    fn work_out(&mut self, env: &mut Env, flow: &Flow, start: u32, at: u32) {
        let mut straight = start;
        for ordinal in start..at {
            if self.code.insns[ordinal as usize].class.stops()
                || flow.into[ordinal as usize + 1].is_some()
            {
                straight = ordinal + 1;
            }
        }
        for ordinal in start..straight {
            // What a branch or a loop leaves behind depends on the way.
            self.anything(env, ordinal);
        }
        for ordinal in straight..at {
            self.step(env, ordinal);
        }
    }
}

/// Every register the bytecode at `ordinal` gives another value.
pub fn written(code: &JsCode, table: &BytecodeTable, ordinal: u32) -> Vec<i64> {
    let name = table.name(code.insns[ordinal as usize].opcode);
    if let Some(register) = short_star(name) {
        return vec![register];
    }
    if name == "ResumeGenerator" {
        // It puts back what the frame held when it was suspended.
        return Vec::new();
    }
    code.registers(ordinal, table)
        .iter()
        .filter(|r| r.written)
        .flat_map(|r| (0..r.count as i64).map(|i| r.first - i))
        .collect()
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
    fn name(&self, ordinal: u32) -> &str {
        self.table.name(self.code.insns[ordinal as usize].opcode)
    }

    /// Whether what `register` holds when control comes to `ordinal` may be read
    /// before it is written again.
    fn at(&mut self, ordinal: u32, register: i64) -> bool {
        if let Some(known) = self.known.get(&(ordinal, register)) {
            return *known;
        }
        let live = self.look(ordinal, register);
        self.known.insert((ordinal, register), live);
        live
    }

    fn look(&mut self, ordinal: u32, register: i64) -> bool {
        self.asked += 1;
        let mut open = vec![ordinal];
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
    /// The bytecode it leaves; `None` for the function's entry and an exception
    /// handler.
    from: Option<u32>,
    /// What a branch decided there; `None` for a loop's jump back.
    decided: Option<Outcome>,
    to: u32,
}

/// Bytecodes looked at in all to find where the code of each test begins. Past
/// it only tests with nothing between them are joined.
const FLOW_BUDGET: usize = 1 << 22;

/// Which statement begins an ordinal of the function and what jumps to it.
struct Flow<'a> {
    code: &'a JsCode,
    table: &'a BytecodeTable,
    /// Per ordinal, where the statement it is in begins.
    statements: Vec<u32>,
    /// The first and the last bytecode that comes to an ordinal other than by
    /// going on from the one before it.
    into: Vec<Option<(u32, u32)>>,
    budget: usize,
}

impl<'a> Flow<'a> {
    fn new(code: &'a JsCode, table: &'a BytecodeTable) -> Self {
        let n = code.insns.len();
        let mut flow = Flow {
            code,
            table,
            statements: vec![0; n],
            into: vec![None; n + 1],
            budget: FLOW_BUDGET,
        };
        let begins: BTreeSet<u32> = code
            .positions
            .iter()
            .filter(|position| position.flags & STATEMENT != 0)
            .filter_map(|position| code.ordinal(position.offset))
            .collect();
        let mut last = 0;
        for (at, statement) in (0..).zip(&mut flow.statements) {
            // Nothing may say where a statement begins. Then each bytecode may.
            if begins.is_empty() || begins.contains(&at) {
                last = at;
            }
            *statement = last;
        }
        let mut targets = Vec::new();
        for (at, insn) in code.insns.iter().enumerate() {
            let at = at as u32;
            targets.clear();
            match insn.class {
                JClass::Jump | JClass::JumpIf | JClass::JumpLoop => targets.push(insn.a),
                // It goes on where the function was suspended, which is the
                // bytecode before the one it goes to.
                JClass::Switch if !flow.resumes(at) => code.next(at, &mut targets),
                _ => {}
            }
            for to in &targets {
                flow.comes(at, *to);
            }
        }
        for handler in &code.handlers {
            if let Some(to) = code.ordinal(handler.handler) {
                let inside = |i: &Insn| i.offset < handler.end;
                let end = code.insns.partition_point(inside) as u32;
                flow.comes(code.ordinal(handler.start).unwrap_or(0), to);
                flow.comes(end.saturating_sub(1), to);
            }
        }
        flow
    }

    fn begins_statement(&self, at: u32) -> bool {
        self.statements[at as usize] == at
    }

    /// The `switch` V8 puts at the start of a function that can be suspended.
    fn resumes(&self, at: u32) -> bool {
        self.table.name(self.code.insns[at as usize].opcode) == "SwitchOnGeneratorState"
    }

    /// Whether a branch on an equality decided that it holds.
    fn equal(&self, at: u32, decided: Outcome) -> bool {
        let name = self.table.name(self.code.insns[at as usize].opcode);
        decided == u32::from(!name.contains("False"))
    }

    fn comes(&mut self, from: u32, to: u32) {
        if let Some(into) = self.into.get_mut(to as usize) {
            let (first, last) = into.unwrap_or((from, from));
            *into = Some((first.min(from), last.max(from)));
        }
    }

    /// Where the code that works out what the test at `at` compares may begin,
    /// the test itself first. From each place control stays between it and the
    /// test until it is at the test or has left the function; it comes in only
    /// at the place; and no statement begins past it.
    fn starts(&mut self, at: u32) -> Vec<u32> {
        let mut starts = vec![at];
        let (mut start, mut least) = (at, at);
        while start > 0 && self.budget > 0 && !self.begins_statement(start) {
            self.budget -= 1;
            if let Some((first, last)) = self.into[start as usize] {
                if last >= at {
                    break;
                }
                least = least.min(first);
            }
            start -= 1;
            let insn = &self.code.insns[start as usize];
            match insn.class {
                JClass::Jump | JClass::JumpIf if insn.a > at => break,
                JClass::JumpLoop => least = least.min(insn.a),
                JClass::Switch if self.resumes(start) => break,
                JClass::Switch => {
                    let mut targets = Vec::new();
                    self.code.next(start, &mut targets);
                    if targets.iter().any(|to| *to > at) {
                        break;
                    }
                }
                _ => {}
            }
            if least < start {
                continue;
            }
            let decided = start > 0
                && matches!(
                    self.code.insns[start as usize - 1].class,
                    JClass::JumpIf | JClass::Switch
                );
            if decided || self.into[start as usize].is_some() || self.begins_statement(start) {
                starts.push(start);
            }
        }
        starts
    }

    /// Whether control that comes in at `start` is the only one between it and
    /// the test at `at`, and stays there until it is at the test or has left the
    /// function. No when the budget does not reach that far.
    fn closed(&mut self, start: u32, at: u32) -> bool {
        (start..=at).all(|ordinal| {
            if self.budget == 0 {
                return false;
            }
            self.budget -= 1;
            let into = self.into[ordinal as usize];
            let comes = into.is_none_or(|(first, last)| first >= start && last < at);
            let insn = &self.code.insns[ordinal as usize];
            let stays = match insn.class {
                JClass::Jump | JClass::JumpIf => insn.a <= at,
                JClass::JumpLoop => insn.a >= start,
                JClass::Switch => false,
                _ => true,
            };
            (ordinal == start || comes) && (ordinal == at || stays)
        })
    }
}

struct Node {
    tree: usize,
    env: Env,
    about: BTreeSet<Id>,
    /// The register's value when the test is of an equality.
    compared: Option<Id>,
}

/// The trees of a function, by root. A branch alone is a tree of one test.
pub fn trees(code: &JsCode, table: &BytecodeTable) -> Vec<Tree> {
    let n = code.insns.len();
    // The first bytecode control meets from each ordinal that does not just go
    // on: past straight code and unconditional jumps, which only go forward.
    let mut next = vec![u32::MAX; n + 1];
    for at in (0..n).rev() {
        let insn = &code.insns[at];
        next[at] = match insn.class {
            JClass::Plain | JClass::TraceEnter => next[at + 1],
            JClass::Jump if insn.a as usize > at => next[insn.a as usize],
            _ => at as u32,
        };
    }
    // Those that leave no bytecode come first, the others in its order.
    let entries = code.handlers.iter().filter_map(|h| code.ordinal(h.handler));
    let mut edges: Vec<Edge> = std::iter::once(0)
        .chain(entries)
        .map(|to| Edge {
            from: None,
            decided: None,
            to,
        })
        .collect();
    for (at, insn) in code.insns.iter().enumerate() {
        let from = Some(at as u32);
        let mut edge = |decided, to| edges.push(Edge { from, decided, to });
        match insn.class {
            JClass::JumpIf => {
                edge(Some(0), at as u32 + 1);
                edge(Some(1), insn.a);
            }
            JClass::JumpLoop => edge(None, insn.a),
            JClass::Switch => {
                edge(Some(u32::MAX), at as u32 + 1);
                for index in 0..insn.b {
                    // An entry the table leaves out goes nowhere of its own.
                    if let Ok(to) = code.switch_target(at as u32, index) {
                        edge(Some(index), to);
                    }
                }
            }
            _ => {}
        }
    }
    let mut into: BTreeMap<u32, Vec<Edge>> = BTreeMap::new();
    for edge in &edges {
        let at = next.get(edge.to as usize).copied().unwrap_or(u32::MAX);
        if at != u32::MAX {
            into.entry(at).or_default().push(*edge);
        }
    }
    let mut join = Join {
        reader: Reader {
            code,
            table,
            values: Values::default(),
        },
        live: Live {
            code,
            table,
            known: HashMap::new(),
            seen: vec![0; n],
            asked: 0,
            budget: LIVE_BUDGET,
        },
        flow: Flow::new(code, table),
        nodes: BTreeMap::new(),
    };
    let labels = switch_labels::labels(code, table);
    let mut trees: Vec<Tree> = Vec::new();
    let mut inside: BTreeSet<(u32, Outcome)> = BTreeSet::new();
    for (at, insn) in code.insns.iter().enumerate() {
        if !matches!(insn.class, JClass::JumpIf | JClass::Switch) {
            continue;
        }
        let at = at as u32;
        let goes_on = |join: &mut Join, start: u32, label: bool| {
            let first = next[start as usize];
            let mut coming = into.get(&first).cloned().unwrap_or_default();
            // A loop in the code of the test comes back to where it begins.
            coming.retain(|e| e.from.is_none_or(|from| !(start..at).contains(&from)));
            Some((start, join.joined(start, at, &coming, label)?, coming))
        };
        let label = labels.get(&at).copied();
        let mut found = label
            .filter(|start| join.flow.closed(*start, at))
            .and_then(|start| goes_on(&mut join, start, true));
        if found.is_none() {
            let mut starts = join.flow.starts(at).into_iter();
            found = starts.find_map(|start| goes_on(&mut join, start, false));
        }
        let node = if let Some((start, node, coming)) = found {
            let decision = |e: &Edge| Some((e.from?, e.decided?));
            inside.extend(coming.iter().filter_map(decision));
            // A test of the same value in the code of this one decides which
            // way that code goes, and no way ends there.
            for (own, other) in join.nodes.range(start..at) {
                if other.tree == node.tree {
                    let first = edges.partition_point(|e| e.from < Some(*own));
                    let left = edges[first..].iter().take_while(|e| e.from == Some(*own));
                    inside.extend(left.filter_map(decision));
                }
            }
            node
        } else {
            // A tree of its own: what it tests is read from the straight code
            // before it.
            let mut start = at;
            while start > 0
                && !code.insns[start as usize - 1].class.stops()
                && join.flow.into[start as usize].is_none()
            {
                start -= 1;
            }
            let mut env = Env::default();
            for ordinal in start..at {
                join.reader.step(&mut env, ordinal);
            }
            let node = join.node(trees.len(), env);
            trees.push(Tree {
                root: at,
                leaves: BTreeMap::new(),
                // Without a budget nobody looked for the tests it goes on with.
                apart: node.compared.is_some() && join.flow.budget == 0,
            });
            node
        };
        if let Some(start) = label {
            let before = join.nodes[&(start - 1)].tree;
            if before != node.tree {
                trees[before].apart = true;
                trees[node.tree].apart = true;
            }
        }
        join.nodes.insert(at, node);
    }
    for edge in &edges {
        if let (Some(from), Some(decided)) = (edge.from, edge.decided)
            && !inside.contains(&(from, decided))
        {
            let tree = join.nodes[&from].tree;
            trees[tree].leaves.insert((from, decided), edge.to);
        }
    }
    trees
}

/// The tests of a function as they are joined, in the order they stand.
struct Join<'a> {
    reader: Reader<'a>,
    live: Live<'a>,
    flow: Flow<'a>,
    nodes: BTreeMap<u32, Node>,
}

impl Join<'_> {
    fn node(&mut self, tree: usize, env: Env) -> Node {
        let test = self.reader.accumulator(&env);
        let values = &self.reader.values;
        let mut about = BTreeSet::new();
        values.about(test, &mut about, &mut 256);
        Node {
            tree,
            compared: values.compared(test, self.reader.table),
            env,
            about,
        }
    }

    /// The node of the test at `at`, whose own code begins at `start`, when it
    /// goes on with the choice of the tests `coming` leave. `None` when it does
    /// not. `label` says that the test is known to be of a label of their
    /// `switch`.
    fn joined(&mut self, start: u32, at: u32, coming: &[Edge], label: bool) -> Option<Node> {
        let works = start < at;
        let mut tree = None;
        let mut placed = works && self.flow.begins_statement(start);
        let mut ways = Vec::new();
        // The entries of one switch that go to the same place are one way.
        let mut seen = BTreeSet::new();
        for edge in coming {
            let (branch, decided) = (edge.from?, edge.decided?);
            if branch >= at {
                return None;
            }
            if !seen.insert((branch, edge.to)) {
                continue;
            }
            let parent = self.nodes.get(&branch)?;
            if *tree.get_or_insert(parent.tree) != parent.tree
                || works && parent.compared.is_some() && self.flow.equal(branch, decided)
            {
                return None;
            }
            let mut env = parent.env.clone();
            placed |= self.come(&mut env, edge.to, start)?;
            ways.push((branch, env));
        }
        let tree = tree?;
        placed &= !label;
        // In a statement of its own a test may keep what it works out for the
        // code after it, as `switch (n >> 2)` in a `case` does for its labels.
        // Then it is the first test of another choice.
        if placed && (start..at).any(|ordinal| self.keeps(ordinal, at)) {
            return None;
        }
        let mut env = self.agreed(&ways);
        if works {
            self.reader.work_out(&mut env, &self.flow, start, at);
            ways.iter_mut().for_each(|way| way.1 = env.clone());
        }
        let mut about: Option<BTreeSet<Id>> = None;
        for (branch, way) in ways {
            let node = self.node(tree, way);
            if works && node.compared.is_none() {
                return None;
            }
            let parent = &self.nodes[&branch];
            let mut same: BTreeSet<Id> = node.about.intersection(&parent.about).copied().collect();
            if same.is_empty() {
                // `switch (true)` compares each label with a constant.
                if placed || node.compared.is_none() || node.compared != parent.compared {
                    return None;
                }
                same = node.about;
            }
            if *about.get_or_insert_with(|| same.clone()) != same {
                return None;
            }
        }
        let mut node = self.node(tree, env);
        node.about = about?;
        Some(node)
    }

    /// What is known where several ways meet: what they agree on.
    fn agreed(&mut self, ways: &[(u32, Env)]) -> Env {
        let mut ways = ways.iter().map(|(_, env)| env);
        let mut all = ways.next().cloned().unwrap_or_default();
        for env in ways {
            let names: Vec<i64> = all
                .registers
                .keys()
                .chain(env.registers.keys())
                .copied()
                .collect();
            let values = &mut self.reader.values;
            for r in names {
                if all.registers.get(&r) != env.registers.get(&r) {
                    all.registers.insert(r, values.new_one());
                }
            }
            if all.accumulator != env.accumulator {
                all.accumulator = Some(values.new_one());
            }
            if all.epoch != env.epoch {
                values.fresh += 1;
                all.epoch = values.fresh;
            }
            if all.scope != env.scope {
                values.fresh += 1;
                all.scope = values.fresh;
            }
        }
        all
    }

    /// Goes with `env` from where a test sent control to `start`, and says
    /// whether a statement begins on the way. `None` when a handler may be there.
    fn come(&mut self, env: &mut Env, from: u32, start: u32) -> Option<bool> {
        let (mut ordinal, mut placed) = (from, false);
        while ordinal != start {
            let insn = self.reader.code.insns.get(ordinal as usize)?;
            placed |= self.flow.begins_statement(ordinal);
            if insn.class == JClass::Jump {
                ordinal = insn.a;
                continue;
            }
            // `case 2: a = a + b; break;` is a handler, though nothing it does
            // leaves the frame.
            if insn.class.stops() || !self.reader.step(env, ordinal) || self.keeps(ordinal, start) {
                return None;
            }
            ordinal += 1;
        }
        Some(placed)
    }

    /// Whether a register the bytecode at `ordinal` writes is read later, when
    /// control comes to `at`.
    fn keeps(&mut self, ordinal: u32, at: u32) -> bool {
        written(self.reader.code, self.reader.table, ordinal)
            .iter()
            .any(|register| self.live.at(at, *register))
    }
}
