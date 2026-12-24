//! The stored bytecode of a JavaScript function, as the decoder walks it.
//!
//! The stream names a function by number and says what its conditional jumps
//! did. Everything else comes from here: the function's own stored bytes, the
//! table that says how long each bytecode is, where each jump goes, which
//! handler covers which range, and the source position of each place. The
//! reader needs no V8: the table in the stream says the operand sizes at the
//! build that recorded it.
use super::error::{Reason, Result, StreamError};
use crate::count_text::plural;
use serde::Deserialize;

const TABLE_SCHEMA: &str = "reb-js-bytecode-table-v1";
const CODE_VERSION: u32 = 1;

fn bad(message: impl Into<String>) -> StreamError {
    StreamError::new(Reason::BadCode, message)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JClass {
    /// Control goes to the next bytecode and nothing is recorded.
    Plain,
    /// `Jump`, `JumpConstant`: always taken, no decision.
    Jump,
    /// `JumpIf*` and their constant forms: one decision.
    JumpIf,
    /// `JumpLoop`: one decision, always 1.
    JumpLoop,
    /// `SwitchOnSmiNoFeedback`, `SwitchOnGeneratorState`: one `js_switch`.
    Switch,
    Return,
    /// `Throw`, `ReThrow`: the frame does not continue.
    Throw,
    TraceEnter,
    WidePrefix,
    ExtraWidePrefix,
    /// A bytecode the table says is a jump or a switch of a kind this reader
    /// does not know, or one that must not run in recorded code (`Illegal`,
    /// `Abort`, `DebugBreak*`). The code may hold it; the walk stops if it
    /// gets there, rather than step past it.
    Bad,
}

impl JClass {
    pub fn stops(self) -> bool {
        !matches!(self, JClass::Plain | JClass::TraceEnter)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operand {
    /// An unsigned immediate: a jump offset, a table length.
    UImm,
    Imm,
    /// An index into the constant pool.
    Constant,
    Other,
}

/// One operand of a bytecode as a value analysis reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// A register the bytecode reads, by its operand value.
    Reg(i64),
    /// A register it writes.
    RegOut(i64),
    /// An immediate, a constant-pool index or a context slot.
    Value(i64),
    /// Which feedback slot it keeps its counters in: says nothing about what
    /// it computes.
    Slot,
    /// More than one register, or a kind this reader has no name for.
    Other,
}

/// Registers one operand names: `count` of them, the first by its operand
/// value and each next one a value lower.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Registers {
    pub first: i64,
    pub count: u32,
    pub read: bool,
    pub written: bool,
}

#[derive(Clone, Debug)]
struct OpInfo {
    name: String,
    operands: Vec<Operand>,
    types: Vec<String>,
    sizes: [Vec<u8>; 3],
    class: JClass,
    /// The constant form of a jump takes its distance from the pool.
    through_pool: bool,
    /// A call bytecode: `Call*` that is not `CallRuntime` or
    /// `CallRuntimeForPair`. The one kind a direct entry (route 0) can come
    /// from. `CallJSRuntime` is one: it calls `Reflect.apply` for a call with
    /// more than one spread, which hands its frame to the function.
    call: bool,
}

#[derive(Deserialize)]
struct RawTable {
    schema: String,
    #[serde(default)]
    v8: String,
    bytecodes: Vec<RawOp>,
}

#[derive(Deserialize)]
struct RawOp {
    id: u32,
    name: String,
    /// V8's own answers (`jump`, `conditional_jump`, `constant_jump`,
    /// `forward_jump`, `switch`, `returns`, `throws`). A table without them
    /// is refused: guessing them from names is how a new jump goes unseen.
    flags: Option<Vec<String>>,
    operands: Vec<String>,
    sizes: Vec<Vec<u8>>,
}

#[derive(Clone, Debug)]
pub struct BytecodeTable {
    pub v8: String,
    ops: Vec<Option<OpInfo>>,
}

/// How the walker follows a bytecode, from what the table's flags say V8
/// answers and not from its name, except where the stream's own records are
/// named after it: the two switches, `JumpLoop` and the scaling prefixes.
fn classify(name: &str, flags: &[String]) -> (JClass, bool, bool) {
    let has = |flag: &str| flags.iter().any(|f| f == flag);
    let pool = has("constant_jump");
    let call = name.starts_with("Call") && !name.starts_with("CallRuntime");
    let class = match name {
        "Wide" => JClass::WidePrefix,
        "ExtraWide" => JClass::ExtraWidePrefix,
        "TraceEnter" => JClass::TraceEnter,
        "Illegal" | "Abort" => JClass::Bad,
        _ if name.starts_with("DebugBreak") => JClass::Bad,
        _ if has("jump") => {
            if has("conditional_jump") {
                JClass::JumpIf
            } else if has("forward_jump") {
                JClass::Jump
            } else if name == "JumpLoop" {
                JClass::JumpLoop
            } else {
                JClass::Bad
            }
        }
        _ if has("switch") => match name {
            "SwitchOnSmiNoFeedback" | "SwitchOnGeneratorState" => JClass::Switch,
            _ => JClass::Bad,
        },
        // `Return` and `SuspendGenerator`: each leaves the frame and appends
        // one decision bit, always 0.
        _ if has("returns") => JClass::Return,
        _ if has("throws") => JClass::Throw,
        _ => JClass::Plain,
    };
    (class, pool && has("jump"), call)
}

impl BytecodeTable {
    pub fn parse(json: &[u8]) -> Result<Self> {
        let raw: RawTable = serde_json::from_slice(json).map_err(|error| {
            bad(format!(
                "the bytecode table is not JSON of its schema: {error}"
            ))
        })?;
        if raw.schema != TABLE_SCHEMA {
            return Err(bad(format!("bytecode table schema {:?}", raw.schema)));
        }
        let mut ops: Vec<Option<OpInfo>> = vec![None; 256];
        for op in raw.bytecodes {
            if op.id > 255
                || op.sizes.len() != 3
                || op.sizes.iter().any(|s| s.len() != op.operands.len())
            {
                return Err(bad(format!("bytecode {} has a malformed entry", op.name)));
            }
            let flags = op.flags.as_deref().ok_or_else(|| {
                bad(format!(
                    "bytecode {} has no flags in the table: this reader does not guess what a bytecode does from its name",
                    op.name
                ))
            })?;
            let (class, through_pool, call) = classify(&op.name, flags);
            let operands = op
                .operands
                .iter()
                .map(|name| match name.as_str() {
                    "UImm" => Operand::UImm,
                    "Imm" => Operand::Imm,
                    "ConstantPoolIndex" | "Idx" => Operand::Constant,
                    _ => Operand::Other,
                })
                .collect();
            let [a, b, c]: [Vec<u8>; 3] = op.sizes.try_into().unwrap();
            ops[op.id as usize] = Some(OpInfo {
                name: op.name,
                operands,
                types: op.operands,
                sizes: [a, b, c],
                class,
                through_pool,
                call,
            });
        }
        Ok(Self { v8: raw.v8, ops })
    }

    pub fn name(&self, opcode: u8) -> &str {
        self.ops[opcode as usize]
            .as_ref()
            .map_or("unknown", |op| op.name.as_str())
    }
}

/// One decoded bytecode.
#[derive(Clone, Copy, Debug)]
pub struct Insn {
    /// Offset of the first byte, a `Wide` or `ExtraWide` prefix included.
    pub offset: u32,
    /// Offset of the opcode byte, which a frame reports for a scaled one.
    pub op_offset: u32,
    pub opcode: u8,
    pub class: JClass,
    /// A call bytecode, as `OpInfo::call` says.
    pub call: bool,
    /// Jump target ordinal; table start (constant index) of a switch.
    pub a: u32,
    /// Table length of a switch.
    pub b: u32,
    /// The case value of the first entry of a `switch`'s table.
    pub case_base: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handler {
    pub start: u32,
    pub end: u32,
    pub handler: u32,
    pub data: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourcePosition {
    pub offset: u32,
    pub position: u32,
    /// 1 statement, 2 breakable.
    pub flags: u32,
}

#[derive(Debug)]
pub struct JsCode {
    pub insns: Vec<Insn>,
    ord_of: Vec<u32>,
    pub run_end: Vec<u32>,
    pub handlers: Vec<Handler>,
    /// The positions that stand at a bytecode, in offset order.
    pub positions: Vec<SourcePosition>,
    /// The function's own position, which the table holds under the offset
    /// 2^32 - 1.
    pub entry_position: Option<SourcePosition>,
    smis: Vec<Option<i64>>,
    pub parameters: u32,
    pub registers: u32,
    pub bytecode_len: u32,
    bytes: Vec<u8>,
}

fn le32(bytes: &[u8], at: usize) -> Result<u32> {
    bytes
        .get(at..at + 4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .ok_or_else(|| bad("the stored code is cut short"))
}

fn pad8(n: usize) -> usize {
    n.div_ceil(8) * 8
}

impl JsCode {
    pub fn parse(blob: &[u8], table: &BytecodeTable) -> Result<Self> {
        if blob.len() < 32 || le32(blob, 0)? != CODE_VERSION {
            return Err(bad("the stored code is not version 1"));
        }
        let (code_bytes, n_handlers, n_positions, n_constants) = (
            le32(blob, 4)? as usize,
            le32(blob, 8)? as usize,
            le32(blob, 12)? as usize,
            le32(blob, 16)? as usize,
        );
        let parameters = le32(blob, 20)?;
        let registers = le32(blob, 24)?;
        let mut at = 32usize;
        let code = blob
            .get(at..at + code_bytes)
            .ok_or_else(|| bad("the stored bytecode is cut short"))?;
        at += pad8(code_bytes);
        let mut handlers = Vec::with_capacity(n_handlers.min(1 << 16));
        for i in 0..n_handlers {
            let base = at + i * 16;
            handlers.push(Handler {
                start: le32(blob, base)?,
                end: le32(blob, base + 4)?,
                handler: le32(blob, base + 8)?,
                data: le32(blob, base + 12)?,
            });
        }
        at += pad8(n_handlers * 16);
        let mut positions = Vec::with_capacity(n_positions.min(1 << 16));
        let mut entry_position = None;
        for i in 0..n_positions {
            let base = at + i * 12;
            let position = SourcePosition {
                offset: le32(blob, base)?,
                position: le32(blob, base + 4)?,
                flags: le32(blob, base + 8)?,
            };
            if position.offset == u32::MAX {
                entry_position = Some(position);
            } else {
                positions.push(position);
            }
        }
        at += pad8(n_positions * 12);
        // Constants are packed one after another; the part is padded as a whole.
        let mut smis = Vec::with_capacity(n_constants.min(1 << 16));
        for _ in 0..n_constants {
            let (kind, len) = (le32(blob, at)?, le32(blob, at + 4)? as usize);
            at += 8;
            let data = blob
                .get(at..at + len)
                .ok_or_else(|| bad("a stored constant is cut short"))?;
            smis.push(
                (kind == 1 && len == 8).then(|| i64::from_le_bytes(data.try_into().unwrap())),
            );
            at += len;
        }

        // Pass one: the shape of every bytecode.
        let mut insns: Vec<Insn> = Vec::new();
        let mut raws: Vec<(u32, u32, i64)> = Vec::new();
        let mut ord_of = vec![u32::MAX; code_bytes + 1];
        let mut off = 0usize;
        while off < code_bytes {
            let (mut op_off, mut scale) = (off, 0usize);
            let first = table.ops[code[off] as usize].as_ref().ok_or_else(|| {
                bad(format!(
                    "bytecode {:#x} at {off} is not in the table",
                    code[off]
                ))
            })?;
            if matches!(first.class, JClass::WidePrefix | JClass::ExtraWidePrefix) {
                scale = if first.class == JClass::WidePrefix {
                    1
                } else {
                    2
                };
                op_off += 1;
                if op_off >= code_bytes {
                    return Err(bad("a scaling prefix ends the code"));
                }
            }
            let info = table.ops[code[op_off] as usize]
                .as_ref()
                .filter(|info| !matches!(info.class, JClass::WidePrefix | JClass::ExtraWidePrefix))
                .ok_or_else(|| {
                    bad(format!(
                        "bytecode {:#x} at {op_off} is not in the table",
                        code[op_off]
                    ))
                })?;
            let sizes = &info.sizes[scale];
            let size = (op_off - off) + 1 + sizes.iter().map(|s| *s as usize).sum::<usize>();
            if off + size > code_bytes {
                return Err(bad(format!(
                    "the bytecode at {off} runs past the end of the code"
                )));
            }
            // Operand values of the first operands we use.
            let mut pos = op_off + 1;
            let mut first_value = 0i64;
            let mut seen_const = false;
            let (mut table_start, mut table_len, mut case_base) = (0u32, 0u32, 0i32);
            for (k, size) in sizes.iter().enumerate() {
                let raw = &code[pos..pos + *size as usize];
                let mut word = 0u64;
                for (i, b) in raw.iter().enumerate() {
                    word |= (*b as u64) << (8 * i);
                }
                let value = match info.operands[k] {
                    Operand::Imm => {
                        let bits = 8 * *size as u32;
                        ((word << (64 - bits)) as i64) >> (64 - bits)
                    }
                    _ => word as i64,
                };
                if k == 0 {
                    first_value = value;
                }
                match info.operands[k] {
                    Operand::Constant if !seen_const => {
                        seen_const = true;
                        table_start = word as u32;
                    }
                    Operand::UImm if info.class == JClass::Switch => table_len = word as u32,
                    Operand::Imm if info.name == "SwitchOnSmiNoFeedback" => {
                        case_base = value as i32;
                    }
                    _ => {}
                }
                pos += *size as usize;
            }
            ord_of[off] = insns.len() as u32;
            let (a, b) = if info.class == JClass::Switch {
                (table_start, table_len)
            } else {
                (0, 0)
            };
            insns.push(Insn {
                offset: off as u32,
                op_offset: op_off as u32,
                opcode: code[op_off],
                class: info.class,
                call: info.call,
                a,
                b,
                case_base,
            });
            raws.push((
                info.through_pool as u32,
                matches!(info.class, JClass::Jump | JClass::JumpIf | JClass::JumpLoop) as u32,
                first_value,
            ));
            off += size;
        }

        // Pass two: where each jump goes.
        for (ordinal, insn) in insns.iter_mut().enumerate() {
            let (through_pool, is_jump, value) = raws[ordinal];
            if is_jump == 0 {
                continue;
            }
            let relative = if through_pool == 1 {
                smis.get(value as usize).copied().flatten().ok_or_else(|| {
                    bad(format!(
                        "the jump at {} names no integer constant",
                        insn.offset
                    ))
                })?
            } else if insn.class == JClass::JumpLoop {
                -value
            } else {
                value
            };
            let target = insn.op_offset as i64 + relative;
            let ord = u32::try_from(target)
                .ok()
                .and_then(|t| ord_of.get(t as usize).copied())
                .filter(|o| *o != u32::MAX)
                .ok_or_else(|| {
                    bad(format!(
                        "the jump at {} lands inside a bytecode",
                        insn.offset
                    ))
                })?;
            insn.a = ord;
        }
        let n = insns.len();
        let mut run_end = vec![n as u32; n + 1];
        for i in (0..n).rev() {
            run_end[i] = if insns[i].class.stops() {
                i as u32
            } else {
                run_end[i + 1]
            };
        }
        Ok(Self {
            insns,
            ord_of,
            run_end,
            handlers,
            positions,
            entry_position,
            smis,
            parameters,
            registers,
            bytecode_len: code_bytes as u32,
            bytes: code.to_vec(),
        })
    }

    /// The ordinal of the bytecode whose first byte is at `offset`. A frame
    /// holds the offset of the first byte, a scaling prefix included, and the
    /// stream names no other: an offset inside a bytecode is refused.
    pub fn ordinal(&self, offset: u32) -> Option<u32> {
        self.ord_of
            .get(offset as usize)
            .copied()
            .filter(|o| *o != u32::MAX)
    }

    /// The operands of the bytecode at `ordinal`: type, value, and value read
    /// as a signed number.
    fn operands<'t>(
        &self,
        ordinal: u32,
        table: &'t BytecodeTable,
    ) -> impl Iterator<Item = (&'t str, u64, i64)> {
        let insn = &self.insns[ordinal as usize];
        let scale = if insn.op_offset == insn.offset {
            0
        } else if table.name(self.bytes[insn.offset as usize]) == "Wide" {
            1
        } else {
            2
        };
        let mut at = insn.op_offset as usize + 1;
        table.ops[insn.opcode as usize]
            .iter()
            .flat_map(move |info| info.types.iter().zip(&info.sizes[scale]))
            .map(move |(name, size)| {
                let size = *size as usize;
                let mut raw = [0u8; 8];
                raw[..size].copy_from_slice(&self.bytes[at..at + size]);
                at += size;
                let word = u64::from_le_bytes(raw);
                let shift = 64 - 8 * size as u32;
                let signed = if size == 0 {
                    0
                } else {
                    ((word << shift) as i64) >> shift
                };
                (name.as_str(), word, signed)
            })
    }

    /// The operands of the bytecode at `ordinal`. `table` is the one the code
    /// was parsed with.
    pub fn uses(&self, ordinal: u32, table: &BytecodeTable) -> Vec<Use> {
        self.operands(ordinal, table)
            .map(|(name, word, signed)| match name {
                "Reg" => Use::Reg(signed),
                "RegOut" => Use::RegOut(signed),
                "FeedbackSlot" => Use::Slot,
                "Imm" => Use::Value(signed),
                other if other.starts_with("Reg") => Use::Other,
                _ => Use::Value(word as i64),
            })
            .collect()
    }

    /// The registers the operands of the bytecode at `ordinal` name.
    pub fn registers(&self, ordinal: u32, table: &BytecodeTable) -> Vec<Registers> {
        let mut found: Vec<Registers> = Vec::new();
        let mut list = None;
        for (name, word, signed) in self.operands(ordinal, table) {
            if name == "RegCount" {
                // It counts the list it follows.
                if let Some(at) = list.take() {
                    let list: &mut Registers = &mut found[at];
                    list.count = word.min(u32::MAX as u64) as u32;
                }
                continue;
            }
            let Some(kind) = name.strip_prefix("Reg") else {
                continue;
            };
            if kind.ends_with("List") {
                list = Some(found.len());
            }
            found.push(Registers {
                first: signed,
                count: match kind {
                    k if k.ends_with("Pair") => 2,
                    k if k.ends_with("Triple") => 3,
                    _ => 1,
                },
                read: !kind.starts_with("Out"),
                written: kind.contains("Out"),
            });
        }
        found
    }

    /// Where control can go after the bytecode at `ordinal` when it does not
    /// throw.
    pub fn next(&self, ordinal: u32, out: &mut Vec<u32>) {
        let insn = &self.insns[ordinal as usize];
        match insn.class {
            JClass::Plain | JClass::TraceEnter => out.push(ordinal + 1),
            JClass::Jump | JClass::JumpLoop => out.push(insn.a),
            JClass::JumpIf => out.extend([ordinal + 1, insn.a]),
            JClass::Switch => {
                out.push(ordinal + 1);
                out.extend((0..insn.b).filter_map(|i| self.switch_target(ordinal, i).ok()));
            }
            _ => {}
        }
    }

    /// The target of table entry `index` of the switch at `ordinal`.
    pub fn switch_target(&self, ordinal: u32, index: u32) -> Result<u32> {
        let insn = &self.insns[ordinal as usize];
        if index >= insn.b {
            return Err(bad(format!(
                "the switch at {} has {} and the stream takes {index}",
                insn.offset,
                plural(insn.b, "entry", "entries")
            )));
        }
        let relative = self
            .smis
            .get((insn.a + index) as usize)
            .copied()
            .flatten()
            .ok_or_else(|| {
                bad(format!(
                    "the switch at {} names no integer constant",
                    insn.offset
                ))
            })?;
        u32::try_from(insn.op_offset as i64 + relative)
            .ok()
            .and_then(|t| self.ord_of.get(t as usize).copied())
            .filter(|o| *o != u32::MAX)
            .ok_or_else(|| {
                bad(format!(
                    "a switch at {} lands inside a bytecode",
                    insn.offset
                ))
            })
    }

    /// The innermost handler range that covers `offset`. V8's table lists an
    /// enclosing range before the ranges nested in it, and V8 takes the last
    /// range that covers the offset (`HandlerTable::LookupHandlerIndexForRange`),
    /// so the first would be the outermost.
    pub fn handler_at(&self, offset: u32) -> Option<&Handler> {
        self.handlers
            .iter()
            .rev()
            .find(|h| h.start <= offset && offset < h.end)
    }

    /// The source position of the entry at or before `offset`, and whether it
    /// is a statement; the function's own position before the first.
    pub fn position_at(&self, offset: u32) -> Option<SourcePosition> {
        let at = self.positions.partition_point(|p| p.offset <= offset);
        at.checked_sub(1)
            .map(|i| self.positions[i])
            .or(self.entry_position)
    }
}
