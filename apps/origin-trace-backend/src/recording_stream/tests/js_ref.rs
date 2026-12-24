//! JavaScript for tests: a bytecode table and functions written by hand, an
//! encoder that lays them out and stores them as the contract says, and a
//! small executor that runs them and writes the stream.
//!
//! The functions run on an accumulator and four registers. They stand in for
//! V8's: the reader needs only how long each bytecode is, where it jumps and
//! which ones take a decision, and the table in the stream says all three.
use super::reference::{Exc, NO_CALLER, World};
use std::{collections::HashMap, rc::Rc};

const TABLE: &[(u8, &str, &[&str])] = &[
    (0, "Wide", &[]),
    (1, "ExtraWide", &[]),
    (2, "TraceEnter", &[]),
    (3, "LdaSmi", &["Imm"]),
    (4, "Star", &["RegOut"]),
    (5, "Ldar", &["Reg"]),
    (6, "Add", &["Reg"]),
    (7, "Sub", &["Reg"]),
    (8, "Jump", &["UImm"]),
    (9, "JumpIfTrue", &["UImm"]),
    (10, "JumpIfFalse", &["UImm"]),
    (11, "JumpLoop", &["UImm", "UImm"]),
    (12, "JumpConstant", &["ConstantPoolIndex"]),
    (13, "JumpIfTrueConstant", &["ConstantPoolIndex"]),
    (14, "JumpIfFalseConstant", &["ConstantPoolIndex"]),
    (
        15,
        "SwitchOnSmiNoFeedback",
        &["ConstantPoolIndex", "UImm", "Imm"],
    ),
    (16, "Return", &[]),
    (17, "Throw", &[]),
    (18, "CallFn", &["UImm"]),
    (19, "CallVia", &["UImm"]),
    (20, "CallHost", &["UImm"]),
    (21, "CallWasm", &["UImm", "UImm"]),
    (22, "Inc", &[]),
    (23, "SuspendGenerator", &[]),
    (24, "CallUndefinedReceiver0", &[]),
    (25, "StaGlobal", &[]),
    (26, "CallJSRuntime", &["UImm"]),
    (27, "CallRuntime", &["UImm"]),
    (28, "TestEqualStrict", &["Reg"]),
    (29, "Mov", &["Reg", "RegOut"]),
    (30, "LdaCurrentContextSlot", &["ContextSlot"]),
    (31, "LdaImmutableCurrentContextSlot", &["ContextSlot"]),
];

/// V8's own answers for a bytecode of the table, as the stream's table says
/// them: what is a jump, a switch, a return, a throw.
fn flags_of(name: &str) -> &'static [&'static str] {
    match name {
        "Jump" => &["jump", "forward_jump"],
        "JumpConstant" => &["jump", "forward_jump", "constant_jump"],
        "JumpIfTrue" | "JumpIfFalse" => &["jump", "conditional_jump", "forward_jump"],
        "JumpIfTrueConstant" | "JumpIfFalseConstant" => {
            &["jump", "conditional_jump", "constant_jump", "forward_jump"]
        }
        "JumpLoop" => &["jump"],
        "SwitchOnSmiNoFeedback" => &["switch"],
        "Return" | "SuspendGenerator" => &["returns"],
        "Throw" => &["throws"],
        _ => &[],
    }
}

pub fn table_json() -> String {
    let rows: Vec<String> = TABLE
        .iter()
        .map(|(id, name, operands)| {
            let ops: Vec<String> = operands.iter().map(|o| format!("\"{o}\"")).collect();
            let size = |bytes: u8| -> String {
                let sizes: Vec<String> = operands.iter().map(|_| bytes.to_string()).collect();
                format!("[{}]", sizes.join(","))
            };
            let flags: Vec<String> = flags_of(name).iter().map(|f| format!("\"{f}\"")).collect();
            format!(
                "{{\"id\":{id},\"name\":\"{name}\",\"flags\":[{}],\"operands\":[{}],\"sizes\":[{},{},{}]}}",
                flags.join(","),
                ops.join(","),
                size(1),
                size(2),
                size(4)
            )
        })
        .collect();
    format!(
        "{{\"schema\":\"reb-js-bytecode-table-v1\",\"v8\":\"15.7.1.2\",\"bytecodes\":[{}]}}",
        rows.join(",")
    )
}

#[derive(Clone, Debug)]
pub enum JI {
    /// Where the next bytecode is, for jumps and handler ranges.
    Label(usize),
    /// The source position of the next bytecode, which begins a statement or an
    /// expression there. In a function that names one, every other bytecode has
    /// none; in one that names none, each has a position of its own.
    Statement(u32),
    Expression(u32),
    Smi(i64),
    Star(u8),
    Ldar(u8),
    Add(u8),
    Sub(u8),
    Inc,
    /// Whether the accumulator is what the register holds: 1 or 0.
    Same(u8),
    /// Copies the first register to the second.
    Mov(u8, u8),
    /// What a variable of the scope holds, for which a register stands in here:
    /// one the program may assign again, and one that it never does.
    Variable(u8),
    Constant(u8),
    Jump(usize),
    JumpIfTrue(usize),
    JumpIfFalse(usize),
    JumpLoop(usize),
    JumpConst(usize),
    JumpIfTrueConst(usize),
    JumpIfFalseConst(usize),
    /// Targets by value, then the value of the first.
    Switch(Vec<usize>, i32),
    Return,
    /// `SuspendGenerator`: returns from the frame like `Return`.
    Suspend,
    Throw,
    /// Calls the function whose number the accumulator holds.
    CallAcc,
    /// Stores the accumulator where only other code sees it.
    Store,
    CallFn(u32),
    /// `CallJSRuntime` of `Reflect.apply`, which leaves no frame of its own.
    CallReflect(u32),
    /// `CallRuntime`, from which no function of the page is called directly.
    CallRuntime(u32),
    CallVia(u32),
    CallHost(u32),
    CallWasm(u32, u32),
    /// Calls the Wasm function of an instance whose index the accumulator
    /// holds.
    CallWasmAcc(u32),
}

#[derive(Clone, Debug)]
pub struct Ins {
    pub op: JI,
    /// 0 single, 1 `Wide`, 2 `ExtraWide`.
    pub scale: u8,
}

pub fn i(op: JI) -> Ins {
    Ins { op, scale: 0 }
}
pub fn wide(op: JI) -> Ins {
    Ins { op, scale: 1 }
}
pub fn extra(op: JI) -> Ins {
    Ins { op, scale: 2 }
}

#[derive(Clone, Debug)]
pub struct JsFn {
    pub ins: Vec<Ins>,
    /// (first label, end label, handler label) of each range.
    pub handlers: Vec<(usize, usize, usize)>,
    pub realm: u64,
}

pub fn func(ins: Vec<Ins>) -> JsFn {
    JsFn {
        ins,
        handlers: Vec::new(),
        realm: 7,
    }
}

struct Flat {
    id: u8,
    scale: u8,
    op: JI,
    position: Option<(u32, u32)>,
}

pub struct Encoded {
    pub code: Vec<u8>,
    /// Where each bytecode starts (a prefix included) and where its opcode is.
    pub starts: Vec<u32>,
    pub op_offs: Vec<u32>,
    flat: Vec<Flat>,
    label: HashMap<usize, usize>,
    handlers: Vec<(usize, usize, usize)>,
}

fn id_of(op: &JI) -> u8 {
    match op {
        JI::Smi(_) => 3,
        JI::Star(_) => 4,
        JI::Ldar(_) => 5,
        JI::Add(_) => 6,
        JI::Sub(_) => 7,
        JI::Jump(_) => 8,
        JI::JumpIfTrue(_) => 9,
        JI::JumpIfFalse(_) => 10,
        JI::JumpLoop(_) => 11,
        JI::JumpConst(_) => 12,
        JI::JumpIfTrueConst(_) => 13,
        JI::JumpIfFalseConst(_) => 14,
        JI::Switch(..) => 15,
        JI::Return => 16,
        JI::Throw => 17,
        JI::CallFn(_) => 18,
        JI::CallVia(_) => 19,
        JI::CallHost(_) => 20,
        JI::CallWasm(..) | JI::CallWasmAcc(_) => 21,
        JI::Inc => 22,
        JI::Suspend => 23,
        JI::CallAcc => 24,
        JI::Store => 25,
        JI::CallReflect(_) => 26,
        JI::CallRuntime(_) => 27,
        JI::Same(_) => 28,
        JI::Mov(..) => 29,
        JI::Variable(_) => 30,
        JI::Constant(_) => 31,
        JI::Label(_) | JI::Statement(_) | JI::Expression(_) => unreachable!(),
    }
}

fn operand_count(id: u8) -> usize {
    TABLE[id as usize].2.len()
}

fn pad8(v: &mut Vec<u8>) {
    while !v.len().is_multiple_of(8) {
        v.push(0);
    }
}

pub fn encode(f: &JsFn) -> Encoded {
    let mut flat = vec![Flat {
        id: 2,
        scale: 0,
        op: JI::Inc,
        position: None,
    }];
    let mut label = HashMap::new();
    let mut position = None;
    for ins in &f.ins {
        match ins.op {
            JI::Label(l) => {
                label.insert(l, flat.len());
            }
            JI::Statement(at) => position = Some((at, 1)),
            JI::Expression(at) => position = Some((at, 0)),
            _ => flat.push(Flat {
                id: id_of(&ins.op),
                scale: ins.scale,
                op: ins.op.clone(),
                position: position.take(),
            }),
        }
    }
    if flat.iter().all(|op| op.position.is_none()) {
        for (n, op) in flat.iter_mut().enumerate() {
            op.position = Some((10 + 2 * n as u32, 1));
        }
    }
    let positions: Vec<(usize, (u32, u32))> = flat
        .iter()
        .enumerate()
        .filter_map(|(n, op)| Some((n, op.position?)))
        .collect();
    // Layout.
    let (mut starts, mut op_offs) = (Vec::new(), Vec::new());
    let mut at = 0u32;
    for op in &flat {
        let prefix = (op.scale > 0) as u32;
        starts.push(at);
        op_offs.push(at + prefix);
        let width = [1u32, 2, 4][op.scale as usize];
        at += prefix + 1 + operand_count(op.id) as u32 * width;
    }
    let total = at;
    // Operands and constants.
    let mut code = Vec::new();
    let mut constants: Vec<i64> = Vec::new();
    for (n, op) in flat.iter().enumerate() {
        if op.scale > 0 {
            code.push(op.scale - 1);
        }
        code.push(op.id);
        let width = [1usize, 2, 4][op.scale as usize];
        let rel = |l: &usize| starts[label[l]] as i64 - op_offs[n] as i64;
        let values: Vec<i64> = match &op.op {
            JI::Smi(v) => vec![*v],
            JI::Star(r) | JI::Ldar(r) | JI::Add(r) | JI::Sub(r) | JI::Same(r) => vec![*r as i64],
            JI::Mov(from, to) => vec![*from as i64, *to as i64],
            JI::Variable(slot) | JI::Constant(slot) => vec![*slot as i64],
            JI::Jump(l) | JI::JumpIfTrue(l) | JI::JumpIfFalse(l) => vec![rel(l)],
            JI::JumpLoop(l) => vec![-rel(l), 0],
            JI::JumpConst(l) | JI::JumpIfTrueConst(l) | JI::JumpIfFalseConst(l) => {
                constants.push(rel(l));
                vec![constants.len() as i64 - 1]
            }
            JI::Switch(labels, base) => {
                let start = constants.len() as i64;
                constants.extend(labels.iter().map(rel));
                vec![start, labels.len() as i64, *base as i64]
            }
            JI::CallFn(g)
            | JI::CallReflect(g)
            | JI::CallRuntime(g)
            | JI::CallVia(g)
            | JI::CallHost(g) => vec![*g as i64],
            JI::CallWasm(a, b) => vec![*a as i64, *b as i64],
            JI::CallWasmAcc(a) => vec![*a as i64, 0],
            _ => vec![],
        };
        for v in values {
            let bytes = v.to_le_bytes();
            let fits = if v < 0 {
                v >= -(1i64 << (8 * width - 1))
            } else {
                v < 1i64 << (8 * width)
            };
            assert!(
                fits,
                "operand {v} of {:?} does not fit {width} bytes",
                op.op
            );
            code.extend_from_slice(&bytes[..width]);
        }
    }
    assert_eq!(code.len() as u32, total);
    let mut handlers: Vec<(usize, usize, usize)> = f
        .handlers
        .iter()
        .map(|(a, b, c)| {
            (
                label[a],
                label.get(b).copied().unwrap_or(flat.len()),
                label[c],
            )
        })
        .collect();
    // V8's table lists an enclosing range before the ranges nested in it, and
    // an exception takes the last range that covers its offset.
    handlers.sort_by_key(|(start, end, _)| (*start, std::cmp::Reverse(*end)));
    // The blob: header, bytecode, handlers, positions, constants.
    let mut blob = Vec::new();
    for v in [
        1u32,
        total,
        handlers.len() as u32,
        // The positions of the bytecodes and the function's own, first.
        positions.len() as u32 + 1,
        constants.len() as u32,
        1,
        4,
        u32::MAX,
    ] {
        blob.extend_from_slice(&v.to_le_bytes());
    }
    blob.extend_from_slice(&code);
    pad8(&mut blob);
    let end_of = |at: usize| starts.get(at).copied().unwrap_or(total);
    for (a, b, c) in &handlers {
        for v in [end_of(*a), end_of(*b), end_of(*c), 0] {
            blob.extend_from_slice(&v.to_le_bytes());
        }
    }
    pad8(&mut blob);
    for v in [u32::MAX, 5, 1] {
        blob.extend_from_slice(&v.to_le_bytes());
    }
    for (n, (position, flags)) in positions {
        for v in [starts[n], position, flags] {
            blob.extend_from_slice(&v.to_le_bytes());
        }
    }
    pad8(&mut blob);
    for v in &constants {
        blob.extend_from_slice(&1u32.to_le_bytes());
        blob.extend_from_slice(&8u32.to_le_bytes());
        blob.extend_from_slice(&v.to_le_bytes());
    }
    pad8(&mut blob);
    Encoded {
        code: blob,
        starts,
        op_offs,
        flat,
        label,
        handlers,
    }
}

#[derive(Default)]
pub struct JsState {
    pub fns: Vec<Rc<(JsFn, Encoded)>>,
    /// The realm the last `js_realm` named.
    pub realm: Option<u64>,
}

const NONE: u64 = (1 << 48) - 1;

enum After {
    Next(usize),
    Fail(Exc),
}

impl World {
    /// Stores the bytecode table and then each function; returns their
    /// numbers.
    pub fn define_js(&mut self, fns: Vec<JsFn>) -> Vec<u32> {
        self.define_js_at(fns, |_| 0)
    }

    /// As `define_js`, with the fifth word of each function's `js_script` the
    /// one `origin` gives for the function's number.
    pub fn define_js_at(&mut self, fns: Vec<JsFn>, origin: impl Fn(u32) -> u64) -> Vec<u32> {
        self.w.blob(1, table_json().as_bytes());
        fns.into_iter()
            .map(|f| {
                let enc = encode(&f);
                let blob = self.w.blob(2, &enc.code);
                let number = self.js.fns.len() as u32;
                // Script ID 0 is no script, so the scripts count from 1.
                let script = number as u64 + 1;
                self.w.script_at(
                    script,
                    &format!("function f{number}(a) {{ return a + {number}; }}"),
                    Some(&format!("https://example.test/f{number}.js")),
                    0,
                    origin(number),
                );
                self.w
                    .record(0x10, number as u64, &[script | 1 << 32, 100 << 32, blob, 0]);
                self.js.fns.push(Rc::new((f, enc)));
                number
            })
            .collect()
    }

    /// The host calls a JavaScript function: the entry, then its bytecodes.
    pub fn js_call(&mut self, f: u32, route: u8, caller: u32, arg: i64) -> Result<i64, Exc> {
        if self.exec_from.is_none() {
            self.w.flush();
            self.exec_from = Some(self.w.words.len());
        }
        let code = self.js.fns[f as usize].clone();
        let realm = code.0.realm;
        if self.js.realm != Some(realm) {
            self.w.record(0x15, realm, &[]);
            self.js.realm = Some(realm);
        }
        self.w.entry(route, f, caller);
        let enc = &code.1;
        let (mut acc, mut regs, mut pc) = (arg, [0i64; 4], 1usize);
        regs[0] = arg;
        // The `TraceEnter` that the entry word stands for.
        self.truth.push((u32::MAX, f, 0));
        loop {
            let op = &enc.flat[pc];
            self.truth.push((u32::MAX, f, enc.starts[pc]));
            let after = if self.fuel == 0 {
                After::Fail(Exc::Stop)
            } else {
                self.fuel -= 1;
                self.js_op(f, enc, pc, op, &mut acc, &mut regs)
            };
            match after {
                After::Next(next) if matches!(op.op, JI::Return | JI::Suspend) => {
                    let _ = next;
                    // A return leaves one decision bit, always 0.
                    self.w.bit(false);
                    return Ok(acc);
                }
                After::Next(next) => pc = next,
                After::Fail(e) => pc = self.js_raise(f, enc, pc, e)?,
            }
        }
    }

    fn js_raise(&mut self, f: u32, enc: &Encoded, pc: usize, e: Exc) -> Result<usize, Exc> {
        self.flush_unwound();
        let at = enc.starts[pc];
        if e != Exc::Stop {
            let found = enc.handlers.iter().rev().find(|(a, b, _)| {
                let end = enc.starts.get(*b).copied().unwrap_or(u32::MAX);
                enc.starts[*a] <= at && at < end
            });
            if let Some((_, _, h)) = found {
                self.w.record(
                    0x14,
                    enc.starts[*h] as u64,
                    &[f as u64 | (enc.starts[pc] as u64) << 32],
                );
                return Ok(*h);
            }
        }
        let flags: u64 = 1 | if e == Exc::Stop { 4 } else { 0 };
        self.w
            .record(0x13, enc.starts[pc] as u64, &[f as u64 | flags << 32]);
        if e == Exc::Stop {
            self.stopped = true;
        }
        Err(e)
    }

    fn js_op(
        &mut self,
        f: u32,
        enc: &Encoded,
        pc: usize,
        op: &Flat,
        acc: &mut i64,
        regs: &mut [i64; 4],
    ) -> After {
        let to = |l: &usize| enc.label[l];
        let branch = |w: &mut World, taken: bool, l: &usize| {
            w.w.bit(taken);
            After::Next(if taken { to(l) } else { pc + 1 })
        };
        match &op.op {
            JI::Smi(v) => *acc = *v,
            JI::Star(r) => regs[*r as usize] = *acc,
            JI::Ldar(r) | JI::Variable(r) | JI::Constant(r) => *acc = regs[*r as usize],
            JI::Add(r) => *acc += regs[*r as usize],
            JI::Sub(r) => *acc -= regs[*r as usize],
            JI::Inc => *acc += 1,
            JI::Same(r) => *acc = i64::from(*acc == regs[*r as usize]),
            JI::Mov(from, to) => regs[*to as usize] = regs[*from as usize],
            JI::Jump(l) | JI::JumpConst(l) => return After::Next(to(l)),
            JI::JumpIfTrue(l) | JI::JumpIfTrueConst(l) => return branch(self, *acc != 0, l),
            JI::JumpIfFalse(l) | JI::JumpIfFalseConst(l) => return branch(self, *acc == 0, l),
            JI::JumpLoop(l) => return branch(self, true, l),
            JI::Switch(labels, base) => {
                let v = *acc - *base as i64;
                if (0..labels.len() as i64).contains(&v) {
                    self.w.record(0x12, v as u64, &[]);
                    return After::Next(to(&labels[v as usize]));
                }
                self.w.record(0x12, NONE, &[]);
            }
            JI::Return | JI::Suspend => return After::Next(pc),
            JI::Throw => return After::Fail(Exc::Js),
            JI::CallFn(g)
            | JI::CallReflect(g)
            | JI::CallRuntime(g)
            | JI::CallVia(g)
            | JI::CallHost(g) => {
                let route = match op.op {
                    JI::CallFn(_) | JI::CallReflect(_) | JI::CallRuntime(_) => 0,
                    JI::CallVia(_) => 1,
                    _ => 2,
                };
                match self.js_call(*g, route, enc.starts[pc], *acc) {
                    Ok(v) => *acc = v,
                    Err(e) => return After::Fail(e),
                }
            }
            JI::CallAcc => match self.js_call(*acc as u32, 0, enc.starts[pc], *acc) {
                Ok(v) => *acc = v,
                Err(e) => return After::Fail(e),
            },
            JI::Store => {}
            JI::CallWasm(inst, func) => {
                if let Err(e) = self.enter(*inst, *func, enc.starts[pc]) {
                    return After::Fail(e);
                }
            }
            JI::CallWasmAcc(inst) => {
                if let Err(e) = self.enter(*inst, *acc as u32, enc.starts[pc]) {
                    return After::Fail(e);
                }
            }
            JI::Label(_) | JI::Statement(_) | JI::Expression(_) => unreachable!(),
        }
        let _ = (f, NO_CALLER);
        After::Next(pc + 1)
    }
}
