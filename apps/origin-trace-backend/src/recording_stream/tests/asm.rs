//! A small Wasm assembler for tests. Every function has the type `() -> ()`,
//! every block has the empty type, and the only values are 32-bit integers
//! and function references, so a program is valid by construction. The encoder
//! records the module offset of every instruction itself, which is what the
//! reference executor reports and the reader must find again.

#[derive(Clone, Debug, PartialEq)]
pub enum Catch {
    /// `catch tag label`
    Tag(u32, u32),
    /// `catch_all label`
    All(u32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Nop,
    Unreachable,
    Const(i32),
    LGet(u32),
    LSet(u32),
    Add,
    Sub,
    DivS,
    Eqz,
    And,
    Drop,
    Load,
    Store,
    Block,
    Loop,
    If,
    Else,
    End,
    TryTable(Vec<Catch>),
    Br(u32),
    BrIf(u32),
    BrTable(Vec<u32>, u32),
    Return,
    Call(u32),
    CallIndirect,
    /// `ref.func f` then `call_ref`: two instructions.
    CallRef(u32),
    ReturnCall(u32),
    ReturnCallIndirect,
    Throw(u32),
}

#[derive(Clone, Debug, Default)]
pub struct Asm {
    pub ops: Vec<Op>,
}

macro_rules! simple {
    ($($name:ident => $op:expr),* $(,)?) => {
        $(pub fn $name(mut self) -> Self { self.ops.push($op); self })*
    };
}

impl Asm {
    pub fn new() -> Self {
        Self::default()
    }
    simple! {
        nop => Op::Nop, unreachable => Op::Unreachable, add => Op::Add, sub => Op::Sub,
        div_s => Op::DivS, eqz => Op::Eqz, and => Op::And, drop_ => Op::Drop,
        load => Op::Load, store => Op::Store, block => Op::Block, loop_ => Op::Loop,
        if_ => Op::If, else_ => Op::Else, end => Op::End, return_ => Op::Return,
        call_indirect => Op::CallIndirect, return_call_indirect => Op::ReturnCallIndirect,
    }
    pub fn push(mut self, op: Op) -> Self {
        self.ops.push(op);
        self
    }
    pub fn const_(self, v: i32) -> Self {
        self.push(Op::Const(v))
    }
    pub fn lget(self, l: u32) -> Self {
        self.push(Op::LGet(l))
    }
    pub fn lset(self, l: u32) -> Self {
        self.push(Op::LSet(l))
    }
    pub fn br(self, d: u32) -> Self {
        self.push(Op::Br(d))
    }
    pub fn br_if(self, d: u32) -> Self {
        self.push(Op::BrIf(d))
    }
    pub fn br_table(self, targets: &[u32], default: u32) -> Self {
        self.push(Op::BrTable(targets.to_vec(), default))
    }
    pub fn call(self, f: u32) -> Self {
        self.push(Op::Call(f))
    }
    pub fn call_ref(self, f: u32) -> Self {
        self.push(Op::CallRef(f))
    }
    pub fn return_call(self, f: u32) -> Self {
        self.push(Op::ReturnCall(f))
    }
    pub fn throw(self, tag: u32) -> Self {
        self.push(Op::Throw(tag))
    }
    pub fn try_table(self, catches: Vec<Catch>) -> Self {
        self.push(Op::TryTable(catches))
    }
}

pub const LOCALS: u32 = 4;

fn leb_u(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn leb_s(out: &mut Vec<u8>, mut v: i64) {
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        let done = (v == 0 && byte & 0x40 == 0) || (v == -1 && byte & 0x40 != 0);
        out.push(if done { byte } else { byte | 0x80 });
        if done {
            return;
        }
    }
}

/// One function body: its bytes and, for each op, its offset in them.
pub fn encode_body(asm: &Asm) -> (Vec<u8>, Vec<u32>) {
    let mut out = Vec::new();
    // Locals: one group of `LOCALS` i32.
    leb_u(&mut out, 1);
    leb_u(&mut out, LOCALS as u64);
    out.push(0x7f);
    let mut offsets = Vec::new();
    let put = |out: &mut Vec<u8>, offsets: &mut Vec<u32>, bytes: &[u8]| {
        offsets.push(out.len() as u32);
        out.extend_from_slice(bytes);
    };
    for op in asm.ops.iter().chain(std::iter::once(&Op::End)) {
        let mut b = Vec::new();
        match op {
            Op::Nop => b.push(0x01),
            Op::Unreachable => b.push(0x00),
            Op::Const(v) => {
                b.push(0x41);
                leb_s(&mut b, *v as i64);
            }
            Op::LGet(l) => {
                b.push(0x20);
                leb_u(&mut b, *l as u64);
            }
            Op::LSet(l) => {
                b.push(0x21);
                leb_u(&mut b, *l as u64);
            }
            Op::Add => b.push(0x6a),
            Op::Sub => b.push(0x6b),
            Op::DivS => b.push(0x6d),
            Op::Eqz => b.push(0x45),
            Op::And => b.push(0x71),
            Op::Drop => b.push(0x1a),
            Op::Load => b.extend_from_slice(&[0x28, 0x02, 0x00]),
            Op::Store => b.extend_from_slice(&[0x36, 0x02, 0x00]),
            Op::Block => b.extend_from_slice(&[0x02, 0x40]),
            Op::Loop => b.extend_from_slice(&[0x03, 0x40]),
            Op::If => b.extend_from_slice(&[0x04, 0x40]),
            Op::Else => b.push(0x05),
            Op::End => b.push(0x0b),
            Op::TryTable(catches) => {
                b.extend_from_slice(&[0x1f, 0x40]);
                leb_u(&mut b, catches.len() as u64);
                for catch in catches {
                    match catch {
                        Catch::Tag(tag, label) => {
                            b.push(0x00);
                            leb_u(&mut b, *tag as u64);
                            leb_u(&mut b, *label as u64);
                        }
                        Catch::All(label) => {
                            b.push(0x02);
                            leb_u(&mut b, *label as u64);
                        }
                    }
                }
            }
            Op::Br(d) => {
                b.push(0x0c);
                leb_u(&mut b, *d as u64);
            }
            Op::BrIf(d) => {
                b.push(0x0d);
                leb_u(&mut b, *d as u64);
            }
            Op::BrTable(targets, default) => {
                b.push(0x0e);
                leb_u(&mut b, targets.len() as u64);
                for t in targets {
                    leb_u(&mut b, *t as u64);
                }
                leb_u(&mut b, *default as u64);
            }
            Op::Return => b.push(0x0f),
            Op::Call(f) => {
                b.push(0x10);
                leb_u(&mut b, *f as u64);
            }
            Op::CallIndirect => b.extend_from_slice(&[0x11, 0x00, 0x00]),
            Op::CallRef(f) => {
                // `ref.func f`, then `call_ref $type0`; two instructions.
                let mut first = vec![0xd2];
                leb_u(&mut first, *f as u64);
                put(&mut out, &mut offsets, &first);
                b.extend_from_slice(&[0x14, 0x00]);
            }
            Op::ReturnCall(f) => {
                b.push(0x12);
                leb_u(&mut b, *f as u64);
            }
            Op::ReturnCallIndirect => b.extend_from_slice(&[0x13, 0x00, 0x00]),
            Op::Throw(tag) => {
                b.push(0x08);
                leb_u(&mut b, *tag as u64);
            }
        }
        put(&mut out, &mut offsets, &b);
    }
    (out, offsets)
}

/// How many instructions an op takes in the module.
pub fn instruction_count(op: &Op) -> usize {
    if matches!(op, Op::CallRef(_)) { 2 } else { 1 }
}

/// A module and what the encoder knew while building it.
pub struct Built {
    pub bytes: Vec<u8>,
    /// For each defined function, the module offset of each instruction, the
    /// closing `end` included.
    pub offsets: Vec<Vec<u32>>,
    pub imports: u32,
}

/// `imports` host-or-Wasm function imports of type `() -> ()`, then the
/// bodies, one table that holds every function, `tags` tags, one memory page.
pub fn build_module(imports: u32, bodies: &[Asm], tags: u32) -> Built {
    let mut out = b"\0asm\x01\0\0\0".to_vec();
    let section = |out: &mut Vec<u8>, id: u8, body: &[u8]| {
        out.push(id);
        leb_u(out, body.len() as u64);
        out.extend_from_slice(body);
    };
    section(&mut out, 1, &[1, 0x60, 0, 0]);
    if imports > 0 {
        let mut b = Vec::new();
        leb_u(&mut b, imports as u64);
        for i in 0..imports {
            b.extend_from_slice(&[1, b'h']);
            let name = format!("i{i}");
            b.push(name.len() as u8);
            b.extend_from_slice(name.as_bytes());
            b.extend_from_slice(&[0, 0]);
        }
        section(&mut out, 2, &b);
    }
    let mut b = Vec::new();
    leb_u(&mut b, bodies.len() as u64);
    b.extend(std::iter::repeat_n(0u8, bodies.len()));
    section(&mut out, 3, &b);
    let total = imports + bodies.len() as u32;
    let mut b = Vec::new();
    leb_u(&mut b, 1);
    b.push(0x70);
    b.push(0);
    leb_u(&mut b, total as u64);
    section(&mut out, 4, &b);
    section(&mut out, 5, &[1, 0, 1]);
    if tags > 0 {
        let mut b = Vec::new();
        leb_u(&mut b, tags as u64);
        for _ in 0..tags {
            b.extend_from_slice(&[0, 0]);
        }
        section(&mut out, 13, &b);
    }
    let mut b = Vec::new();
    leb_u(&mut b, 1);
    b.extend_from_slice(&[0x00, 0x41, 0x00, 0x0b]);
    leb_u(&mut b, total as u64);
    for f in 0..total {
        leb_u(&mut b, f as u64);
    }
    section(&mut out, 9, &b);

    // The code section: bodies are sized before they are placed.
    let encoded: Vec<(Vec<u8>, Vec<u32>)> = bodies.iter().map(encode_body).collect();
    let mut code = Vec::new();
    leb_u(&mut code, bodies.len() as u64);
    let mut rel_starts = Vec::new();
    for (bytes, _) in &encoded {
        leb_u(&mut code, bytes.len() as u64);
        rel_starts.push(code.len());
        code.extend_from_slice(bytes);
    }
    out.push(10);
    leb_u(&mut out, code.len() as u64);
    let code_start = out.len();
    out.extend_from_slice(&code);
    let offsets = encoded
        .iter()
        .zip(&rel_starts)
        .map(|((_, rel), start)| {
            rel.iter()
                .map(|o| (code_start + start) as u32 + o)
                .collect()
        })
        .collect();
    Built {
        bytes: out,
        offsets,
        imports,
    }
}
