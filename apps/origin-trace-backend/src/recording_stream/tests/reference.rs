//! A reference executor for the test Wasm programs. It runs the program from
//! its syntax tree, writes the stream as the contract says a recorder would,
//! and keeps the exact list of instructions it executed. The reader is correct
//! when it rebuilds that list from the stream and the module bytes alone.
//!
//! What counts as an executed instruction: every instruction control reaches,
//! structural ones too. A `br` to a block lands past its `end`; a `br` to a
//! loop goes to the loop's first instruction; an `else` reached by falling out
//! of the then-arm jumps past the `end`; a false `if` without `else` goes to
//! its `end`; one with `else` goes past the `else`.
use super::{
    asm::{Asm, Built, Catch, LOCALS, Op, build_module},
    writer::{Writer, fn_ref},
};
use std::rc::Rc;

pub const NO_CALLER: u32 = u32::MAX;
pub const PROLOGUE: u32 = u32::MAX;

/// Which element of the contract a writer leaves out, to show that the
/// element is needed.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Ablate {
    pub prologue_bit: bool,
    pub loop_tick: bool,
    pub return_bit: bool,
    pub table_min_one_bit: bool,
    pub frame_counts: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Exc {
    Throw(u32),
    /// A JavaScript exception: `catch_all` takes it, a tag does not.
    Js,
    Trap,
    Stop,
}

pub type HostFn = Rc<dyn Fn(&mut World, u32, u32) -> Result<(), Exc>>;

#[derive(Clone)]
pub enum Bind {
    Host(HostFn),
    Wasm(u32, u32),
}

enum Node {
    I(usize),
    Block(usize, Vec<Node>, usize),
    Loop(usize, Vec<Node>, usize),
    If(usize, Vec<Node>, Option<(usize, Vec<Node>)>, usize),
    Try(usize, Vec<Node>, usize),
}

fn tree(ops: &[Op]) -> Vec<Node> {
    fn parse(ops: &[Op], at: &mut usize) -> Vec<Node> {
        let mut out = Vec::new();
        while *at < ops.len() {
            let i = *at;
            match &ops[i] {
                Op::End | Op::Else => return out,
                Op::Block | Op::Loop | Op::TryTable(_) => {
                    *at += 1;
                    let body = parse(ops, at);
                    let end = *at;
                    *at += 1;
                    out.push(match &ops[i] {
                        Op::Block => Node::Block(i, body, end),
                        Op::Loop => Node::Loop(i, body, end),
                        _ => Node::Try(i, body, end),
                    });
                }
                Op::If => {
                    *at += 1;
                    let then = parse(ops, at);
                    let els = if matches!(ops[*at], Op::Else) {
                        let e = *at;
                        *at += 1;
                        Some((e, parse(ops, at)))
                    } else {
                        None
                    };
                    let end = *at;
                    *at += 1;
                    out.push(Node::If(i, then, els, end));
                }
                _ => {
                    *at += 1;
                    out.push(Node::I(i));
                }
            }
        }
        out
    }
    let mut at = 0;
    parse(ops, &mut at)
}

struct Func {
    ops: Vec<Op>,
    tree: Rc<Vec<Node>>,
    /// Offset of the instruction an op starts at, by op index; the closing
    /// `end` is at `ops.len()`.
    off: Vec<u32>,
    /// For `CallRef`, the offset of the `call_ref` after its `ref.func`.
    second: Vec<u32>,
}

struct Module {
    funcs: Vec<Func>,
    imports: u32,
}

struct Inst {
    module: usize,
    binds: Vec<Bind>,
    mem: [i32; 16],
    calls: Vec<u32>,
}

pub struct World {
    pub w: Writer,
    /// (instance, function, module offset) of every executed instruction.
    pub truth: Vec<(u32, u32, u32)>,
    modules: Vec<Module>,
    insts: Vec<Inst>,
    pub ablate: Ablate,
    pub fuel: u64,
    pub max_depth: u32,
    frames: u32,
    pub(super) unwound: u32,
    pub stopped: bool,
    pub js: super::js_ref::JsState,
    /// Index of the first word written by an execution.
    pub exec_from: Option<usize>,
}

enum Flow {
    Next,
    Br(u32),
    Tail(u32, u32, bool),
}

struct Fr {
    inst: u32,
    func: u32,
    stack: Vec<i32>,
    locals: [i32; LOCALS as usize],
    labels: Vec<bool>,
}

fn symbol_width(n: u32) -> u32 {
    (32 - n.leading_zeros()).max(1)
}

impl World {
    pub fn new() -> Self {
        Self {
            w: Writer::new(),
            truth: Vec::new(),
            modules: Vec::new(),
            insts: Vec::new(),
            ablate: Ablate::default(),
            fuel: u64::MAX,
            max_depth: 200,
            frames: 0,
            unwound: 0,
            stopped: false,
            js: Default::default(),
            exec_from: None,
        }
    }

    /// Adds a module built from `bodies` and writes its definition.
    pub fn module(&mut self, imports: u32, bodies: &[Asm], tags: u32) -> u32 {
        let built: Built = build_module(imports, bodies, tags);
        self.w.module(&built.bytes);
        let funcs = bodies
            .iter()
            .zip(&built.offsets)
            .map(|(asm, offs)| {
                let mut off = Vec::new();
                let mut second = vec![0; asm.ops.len() + 1];
                let mut at = 0;
                for (i, op) in asm.ops.iter().enumerate() {
                    off.push(offs[at]);
                    if matches!(op, Op::CallRef(_)) {
                        second[i] = offs[at + 1];
                        at += 1;
                    }
                    at += 1;
                }
                off.push(offs[at]);
                Func {
                    tree: Rc::new(tree(&asm.ops)),
                    ops: asm.ops.clone(),
                    off,
                    second,
                }
            })
            .collect();
        self.modules.push(Module { funcs, imports });
        self.modules.len() as u32
    }

    /// An instance of a module (numbered from 1) with its imports bound.
    pub fn instance(&mut self, module: u32, binds: Vec<Bind>) -> u32 {
        let imports: Vec<Option<(u32, u32)>> = binds
            .iter()
            .map(|b| match b {
                Bind::Host(_) => None,
                Bind::Wasm(i, f) => Some((*i, *f)),
            })
            .collect();
        assert_eq!(
            imports.len() as u32,
            self.modules[module as usize - 1].imports
        );
        let n = self.w.instance(module, &imports);
        self.insts.push(Inst {
            module: module as usize - 1,
            binds,
            mem: [0; 16],
            calls: vec![0; self.modules[module as usize - 1].imports as usize],
        });
        n
    }

    /// A frame count as the stream carries it.
    fn counted(&self, n: u32) -> u64 {
        if self.ablate.frame_counts {
            0
        } else {
            n as u64
        }
    }

    /// The stream and the list of executed instructions, the stream ended.
    pub fn finish(mut self) -> (Vec<u64>, Vec<(u32, u32, u32)>) {
        self.w.end(2);
        (self.w.finish(), self.truth)
    }

    /// Only the words an execution wrote, without the definitions before them.
    pub fn finish_exec(mut self) -> (Vec<u64>, Vec<(u32, u32, u32)>) {
        let from = self.exec_from.unwrap_or(0);
        self.w.flush();
        (self.w.finish()[from..].to_vec(), self.truth)
    }

    fn bit(&mut self, v: bool) {
        self.w.bit(v);
    }

    fn func(&self, inst: u32, func: u32) -> &Func {
        let m = &self.modules[self.insts[inst as usize - 1].module];
        &m.funcs[(func - m.imports) as usize]
    }

    fn step(&mut self, inst: u32, func: u32, off: u32) {
        self.truth.push((inst, func, off));
    }

    /// Called before an instruction runs: time passes. Termination is only
    /// noticed at the stack checks, in a function's prologue and at a loop
    /// header, which is where V8 looks for it.
    fn tick(&mut self, _inst: u32, _func: u32, _off: u32) -> Result<(), Exc> {
        self.fuel = self.fuel.saturating_sub(1);
        Ok(())
    }

    /// The stack check of a loop header, `off` the offset of its `loop`.
    fn check_loop(&mut self, inst: u32, func: u32, off: u32) -> Result<(), Exc> {
        if self.fuel == 0 {
            self.w.record(
                0x28,
                fn_ref(inst, func),
                &[off as u64 | 1 << 32, self.counted(self.frames)],
            );
            self.stopped = true;
            return Err(Exc::Stop);
        }
        Ok(())
    }

    fn trap(&mut self, inst: u32, func: u32, off: u32, reason: u32) -> Result<(), Exc> {
        self.w.record(
            0x25,
            fn_ref(inst, func),
            &[
                off as u64 | (reason as u64) << 32,
                self.counted(self.frames),
            ],
        );
        Err(Exc::Trap)
    }

    pub(super) fn flush_unwound(&mut self) {
        if self.unwound > 0 {
            self.w.record(0x27, self.counted(self.unwound), &[]);
            self.unwound = 0;
        }
    }

    /// The host calls a Wasm export: the entry the stream records.
    pub fn enter(&mut self, inst: u32, func: u32, caller: u32) -> Result<(), Exc> {
        if self.exec_from.is_none() {
            self.w.flush();
            self.exec_from = Some(self.w.words.len());
        }
        self.w.record(0x22, fn_ref(inst, func), &[caller as u64]);
        let r = self.call(inst, func, Some(caller));
        r.map_err(|e| {
            self.flush_unwound();
            e
        })
    }

    /// Runs one call from outside; the harness's own end of an exception.
    pub fn call_export(&mut self, inst: u32, func: u32) -> Result<(), Exc> {
        self.enter(inst, func, NO_CALLER)
    }

    /// `entered` is the caller word of the `wasm_enter` that started this
    /// activation, when the host started it: a tail call then appends the
    /// record again for the callee.
    fn call(&mut self, mut inst: u32, mut func: u32, entered: Option<u32>) -> Result<(), Exc> {
        loop {
            self.frames += 1;
            if !self.ablate.prologue_bit {
                self.bit(true);
            }
            if self.frames > self.max_depth || self.fuel == 0 {
                let reason: u64 = if self.frames > self.max_depth { 2 } else { 1 };
                self.w.record(
                    0x28,
                    fn_ref(inst, func),
                    &[PROLOGUE as u64 | reason << 32, self.counted(self.frames)],
                );
                self.frames -= 1;
                self.unwound += 1;
                self.stopped = true;
                return Err(Exc::Stop);
            }
            let mut fr = Fr {
                inst,
                func,
                stack: Vec::new(),
                locals: [0; LOCALS as usize],
                labels: Vec::new(),
            };
            let nodes = self.func(inst, func).tree.clone();
            let out = self.body(&mut fr, &nodes);
            self.frames -= 1;
            match out {
                Err(e) => {
                    self.unwound += 1;
                    return Err(e);
                }
                Ok(Flow::Tail(i, f, host)) => {
                    if host {
                        return self.host(i, f);
                    }
                    if let Some(caller) = entered {
                        self.w.record(0x22, fn_ref(i, f), &[caller as u64]);
                    }
                    inst = i;
                    func = f;
                }
                Ok(_) => return Ok(()),
            }
        }
    }

    /// Runs the host function bound to import `import` of `inst`.
    fn host(&mut self, inst: u32, import: u32) -> Result<(), Exc> {
        let n = {
            let slot = &mut self.insts[inst as usize - 1].calls[import as usize];
            *slot += 1;
            *slot
        };
        let Bind::Host(h) = self.insts[inst as usize - 1].binds[import as usize].clone() else {
            unreachable!("a host call names a host import");
        };
        let r = h(self, inst, n);
        if r.is_err() {
            self.flush_unwound();
        }
        r
    }

    /// The function a call lands on, with its record, then the call itself.
    /// `target` is an index in the function index space of `inst`'s module.
    fn invoke(&mut self, fr: &Fr, target: u32, record: bool, tail: bool) -> Result<Flow, Exc> {
        let imports = self.modules[self.insts[fr.inst as usize - 1].module].imports;
        let (inst, func, host) = if target < imports {
            match self.insts[fr.inst as usize - 1].binds[target as usize].clone() {
                Bind::Host(_) => (fr.inst, target, true),
                Bind::Wasm(i, f) => (i, f, false),
            }
        } else {
            (fr.inst, target, false)
        };
        if record {
            if host {
                self.w.record(0x24, 0, &[]);
            } else {
                self.w.record(0x23, fn_ref(inst, func), &[]);
            }
        }
        if tail {
            return Ok(Flow::Tail(inst, func, host));
        }
        if host {
            self.host(inst, func)?;
        } else {
            self.call(inst, func, None)?;
        }
        if !self.ablate.return_bit {
            self.bit(false);
        }
        Ok(Flow::Next)
    }

    fn body(&mut self, fr: &mut Fr, nodes: &[Node]) -> Result<Flow, Exc> {
        // The function's own label is outside `labels`: a branch that gets
        // past every block leaves the function.
        let flow = self.nodes(fr, nodes)?;
        match flow {
            Flow::Next => {
                let off = self.func(fr.inst, fr.func).off.last().copied().unwrap();
                self.tick(fr.inst, fr.func, off)?;
                self.step(fr.inst, fr.func, off);
                Ok(Flow::Next)
            }
            other => Ok(other),
        }
    }

    fn nodes(&mut self, fr: &mut Fr, nodes: &[Node]) -> Result<Flow, Exc> {
        for node in nodes {
            match self.node(fr, node)? {
                Flow::Next => {}
                other => return Ok(other),
            }
        }
        Ok(Flow::Next)
    }

    fn at(&mut self, fr: &Fr, op: usize) -> Result<u32, Exc> {
        let off = self.func(fr.inst, fr.func).off[op];
        self.tick(fr.inst, fr.func, off)?;
        self.step(fr.inst, fr.func, off);
        Ok(off)
    }

    /// A branch out of `depth` labels: a flow the enclosing nodes unwind.
    fn after_block(flow: Flow) -> Flow {
        match flow {
            Flow::Br(0) => Flow::Next,
            Flow::Br(n) => Flow::Br(n - 1),
            other => other,
        }
    }

    fn node(&mut self, fr: &mut Fr, node: &Node) -> Result<Flow, Exc> {
        match node {
            Node::I(op) => self.simple(fr, *op),
            Node::Block(start, body, end) => {
                self.at(fr, *start)?;
                fr.labels.push(false);
                let flow = self.nodes(fr, body);
                fr.labels.pop();
                let flow = flow?;
                if matches!(flow, Flow::Next) {
                    self.at(fr, *end)?;
                }
                Ok(Self::after_block(flow))
            }
            Node::Loop(start, body, end) => {
                self.at(fr, *start)?;
                let header = self.func(fr.inst, fr.func).off[*start];
                loop {
                    self.check_loop(fr.inst, fr.func, header)?;
                    fr.labels.push(true);
                    let flow = self.nodes(fr, body);
                    fr.labels.pop();
                    match flow? {
                        Flow::Next => {
                            self.at(fr, *end)?;
                            return Ok(Flow::Next);
                        }
                        Flow::Br(0) => continue,
                        Flow::Br(n) => return Ok(Flow::Br(n - 1)),
                        tail => return Ok(tail),
                    }
                }
            }
            Node::If(start, then, els, end) => {
                self.at(fr, *start)?;
                let cond = Self::pop(fr) != 0;
                self.bit(cond);
                fr.labels.push(false);
                let flow = if cond {
                    self.nodes(fr, then)
                } else if let Some((_, arm)) = els {
                    self.nodes(fr, arm)
                } else {
                    Ok(Flow::Next)
                };
                fr.labels.pop();
                let flow = flow?;
                if matches!(flow, Flow::Next) {
                    // Falling out of the then-arm reaches the `else`, which
                    // jumps past the `end`; every other way reaches the `end`.
                    let reached = match els {
                        Some((e, _)) if cond => *e,
                        _ => *end,
                    };
                    self.at(fr, reached)?;
                    return Ok(Flow::Next);
                }
                Ok(Self::after_block(flow))
            }
            Node::Try(start, body, end) => {
                let start_off = self.at(fr, *start)?;
                fr.labels.push(false);
                let flow = self.nodes(fr, body);
                fr.labels.pop();
                match flow {
                    Ok(flow) => {
                        if matches!(flow, Flow::Next) {
                            self.at(fr, *end)?;
                        }
                        Ok(Self::after_block(flow))
                    }
                    Err(exc @ (Exc::Throw(_) | Exc::Js)) => {
                        let Op::TryTable(catches) = &self.func(fr.inst, fr.func).ops[*start] else {
                            unreachable!()
                        };
                        let catches = catches.clone();
                        let removed = std::mem::take(&mut self.unwound);
                        self.w.record(
                            0x26,
                            fn_ref(fr.inst, fr.func),
                            &[start_off as u64, self.counted(removed)],
                        );
                        let taken = catches.iter().position(|c| match c {
                            Catch::Tag(t, _) => exc == Exc::Throw(*t),
                            Catch::All(_) => true,
                        });
                        let n = catches.len() as u32;
                        self.w
                            .symbol(symbol_width(n), taken.map_or(n, |t| t as u32));
                        match taken {
                            None => Err(exc),
                            Some(t) => match catches[t] {
                                Catch::Tag(_, label) | Catch::All(label) => Ok(Flow::Br(label)),
                            },
                        }
                    }
                    Err(other) => Err(other),
                }
            }
        }
    }

    fn pop(fr: &mut Fr) -> i32 {
        fr.stack
            .pop()
            .expect("the program keeps its stack balanced")
    }

    fn simple(&mut self, fr: &mut Fr, op_index: usize) -> Result<Flow, Exc> {
        let op = self.func(fr.inst, fr.func).ops[op_index].clone();
        let off = if let Op::CallRef(_) = op {
            // `ref.func` first, the call after it.
            self.at(fr, op_index)?;
            let second = self.func(fr.inst, fr.func).second[op_index];
            self.tick(fr.inst, fr.func, second)?;
            self.step(fr.inst, fr.func, second);
            second
        } else {
            self.at(fr, op_index)?
        };
        match op {
            Op::Nop => {}
            Op::Drop => {
                Self::pop(fr);
            }
            Op::Const(v) => fr.stack.push(v),
            Op::LGet(l) => fr.stack.push(fr.locals[l as usize]),
            Op::LSet(l) => fr.locals[l as usize] = Self::pop(fr),
            Op::Add => {
                let (b, a) = (Self::pop(fr), Self::pop(fr));
                fr.stack.push(a.wrapping_add(b));
            }
            Op::Sub => {
                let (b, a) = (Self::pop(fr), Self::pop(fr));
                fr.stack.push(a.wrapping_sub(b));
            }
            Op::And => {
                let (b, a) = (Self::pop(fr), Self::pop(fr));
                fr.stack.push(a & b);
            }
            Op::Eqz => {
                let a = Self::pop(fr);
                fr.stack.push((a == 0) as i32);
            }
            Op::DivS => {
                let (b, a) = (Self::pop(fr), Self::pop(fr));
                if b == 0 {
                    self.trap(fr.inst, fr.func, off, 1)?;
                }
                fr.stack.push(a.wrapping_div(b));
            }
            Op::Load => {
                let a = Self::pop(fr) as usize & 15;
                fr.stack.push(self.insts[fr.inst as usize - 1].mem[a]);
            }
            Op::Store => {
                let (v, a) = (Self::pop(fr), Self::pop(fr) as usize & 15);
                self.insts[fr.inst as usize - 1].mem[a] = v;
            }
            Op::Unreachable => {
                self.trap(fr.inst, fr.func, off, 0)?;
            }
            Op::Br(d) => {
                let is_loop = fr
                    .labels
                    .len()
                    .checked_sub(1 + d as usize)
                    .map(|i| fr.labels[i])
                    .unwrap_or(false);
                if is_loop && !self.ablate.loop_tick {
                    self.bit(true);
                }
                return Ok(Flow::Br(d));
            }
            Op::BrIf(d) => {
                let taken = Self::pop(fr) != 0;
                self.bit(taken);
                if taken {
                    return Ok(Flow::Br(d));
                }
            }
            Op::BrTable(targets, default) => {
                let n = targets.len() as u32;
                let v = Self::pop(fr) as u32;
                let index = v.min(n);
                let width = if self.ablate.table_min_one_bit {
                    (32 - n.leading_zeros()).max(0)
                } else {
                    symbol_width(n)
                };
                if width > 0 {
                    self.w.symbol(width, index);
                }
                let d = if index < n {
                    targets[index as usize]
                } else {
                    default
                };
                return Ok(Flow::Br(d));
            }
            Op::Return => return Ok(Flow::Br(u32::MAX >> 1)),
            Op::Call(f) => return self.invoke(fr, f, false, false),
            Op::CallIndirect => {
                let total = self.modules[self.insts[fr.inst as usize - 1].module]
                    .funcs
                    .len() as u32
                    + self.modules[self.insts[fr.inst as usize - 1].module].imports;
                let index = Self::pop(fr) as u32;
                if index >= total {
                    self.trap(fr.inst, fr.func, off, 2)?;
                }
                return self.invoke(fr, index, true, false);
            }
            Op::CallRef(f) => return self.invoke(fr, f, true, false),
            Op::ReturnCall(f) => return self.invoke(fr, f, false, true),
            Op::ReturnCallIndirect => {
                let total = self.modules[self.insts[fr.inst as usize - 1].module]
                    .funcs
                    .len() as u32
                    + self.modules[self.insts[fr.inst as usize - 1].module].imports;
                let index = Self::pop(fr) as u32;
                if index >= total {
                    self.trap(fr.inst, fr.func, off, 2)?;
                }
                return self.invoke(fr, index, true, true);
            }
            Op::Throw(tag) => return Err(Exc::Throw(tag)),
            Op::Block | Op::Loop | Op::If | Op::Else | Op::End | Op::TryTable(_) => {
                unreachable!("structure is handled by nodes")
            }
        }
        Ok(Flow::Next)
    }
}
