//! The static shape of one Wasm function, as the decoder walks it.
//!
//! The stream records only what the code did not already say. The decoder
//! therefore needs, for every instruction, its module offset, where control
//! goes next, and whether it takes a decision or a record. This module reads
//! that from the module's wire bytes once per function and keeps it as flat
//! arrays indexed by instruction ordinal.
//!
//! One convention fixes which instructions count as executed. Every
//! instruction control reaches is executed once: `block`, `loop`, and the
//! `end` that control falls into are steps of no effect; an `else` is reached
//! by falling out of the then-arm and jumps past its `end`; a `br` to a block
//! jumps past that block's `end`, a `br` to a loop goes to its first body
//! instruction. The reference interpreters of the tests and the decoder share
//! this one convention and nothing else.
use super::error::{Reason, Result, StreamError};
use wasmparser::{Catch, Operator, OperatorsReader, Parser, Payload};

/// "Return from the function" as a branch target.
pub const RET: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WKind {
    /// Control goes to the next instruction and nothing is recorded.
    Plain,
    /// `try_table`: plain, and its clauses are what a landing selects from.
    TryTable,
    /// Legacy `try`: plain, with the catch clauses of its body. A `try` that
    /// a `delegate` closes has the catch clauses of the `try` the delegate
    /// names, which an exception it forwards is judged by, and none when the
    /// delegate names the caller.
    Try,
    /// A legacy `try` that a `delegate` to the caller closes: plain, and a
    /// landing here has no symbol, because no clause is there to choose
    /// from; the exception goes on from the frame.
    TryToCaller,
    /// `if`: takes a decision. `a` is the false target.
    If,
    /// `else` reached from the then-arm, or a legacy `catch`/`catch_all`
    /// reached from the try body: jumps to `a`, past the block's `end`.
    Jump,
    /// The `end` that closes the function.
    FuncEnd,
    /// `br`: `a` is the target, `b` is 1 for a loop (which takes a tick).
    Br,
    /// `br_if` and the `br_on_*` family: a decision, `a` is the target.
    BrIf,
    /// `br_table`: `a` indexes `targets`, `b` is the count besides the default.
    BrTable,
    Return,
    /// `call`: `a` is the function index.
    Call,
    CallIndirect,
    CallRef,
    /// `return_call`: `a` is the function index.
    ReturnCall,
    ReturnCallIndirect,
    ReturnCallRef,
    Throw,
    Rethrow,
    ThrowRef,
    Unreachable,
}

impl WKind {
    /// Whether the decoder has to look at the instruction: it takes a
    /// decision, calls, leaves, throws or traps. Everything else is a plain
    /// run the decoder crosses without looking.
    pub fn stops(self) -> bool {
        !matches!(
            self,
            WKind::Plain | WKind::TryTable | WKind::Try | WKind::TryToCaller
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub struct WOp {
    pub kind: WKind,
    pub a: u32,
    pub b: u32,
}

impl WOp {
    /// The `loop` instruction itself: plain, and `b` is 1.
    pub fn is_loop_header(&self) -> bool {
        self.kind == WKind::Plain && self.b == 1
    }
}

/// One catch clause of a `try_table` or a legacy `try`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clause {
    /// 0 catch, 1 catch_ref, 2 catch_all, 3 catch_all_ref; 4 legacy catch,
    /// 5 legacy catch_all.
    pub kind: u8,
    pub tag: u32,
    /// The ordinal control continues at after a landing here, or `RET`.
    pub target: u32,
}

#[derive(Debug)]
pub struct WasmFn {
    /// Module byte offset of each instruction.
    pub offsets: Vec<u32>,
    pub ops: Vec<WOp>,
    /// `run_end[i]` is the first ordinal at or after `i` the decoder has to
    /// look at; `ops.len()` when none.
    pub run_end: Vec<u32>,
    pub targets: Vec<u32>,
    pub clauses: Vec<Clause>,
}

impl WasmFn {
    pub fn ordinal(&self, offset: u32) -> Option<u32> {
        self.offsets.binary_search(&offset).ok().map(|at| at as u32)
    }
    pub fn clauses_of(&self, op: &WOp) -> &[Clause] {
        &self.clauses[op.a as usize..(op.a + op.b) as usize]
    }
    pub fn table_of(&self, op: &WOp) -> &[u32] {
        &self.targets[op.a as usize..(op.a + op.b + 1) as usize]
    }
    /// Bytes this map holds, for the cache that keeps it.
    pub fn weight(&self) -> usize {
        self.offsets.len() * (4 + 12 + 4) + self.targets.len() * 4 + self.clauses.len() * 12 + 64
    }
}

fn bad(message: impl Into<String>) -> StreamError {
    StreamError::new(Reason::BadCode, message)
}

/// A module's function bodies, found without reading any of them.
pub struct WasmModule {
    pub bytes: Vec<u8>,
    pub imported_functions: u32,
    bodies: Vec<std::ops::Range<usize>>,
}

impl WasmModule {
    pub fn parse(bytes: Vec<u8>) -> Result<Self> {
        let mut imported = 0u32;
        let mut bodies = Vec::new();
        for payload in Parser::new(0).parse_all(&bytes) {
            match payload.map_err(|error| bad(format!("the module does not parse: {error}")))? {
                Payload::ImportSection(reader) => {
                    for import in reader {
                        let import = import
                            .map_err(|error| bad(format!("an import does not parse: {error}")))?;
                        if matches!(import.ty, wasmparser::TypeRef::Func(_)) {
                            imported += 1;
                        }
                    }
                }
                Payload::CodeSectionEntry(body) => bodies.push(body.range()),
                _ => {}
            }
        }
        Ok(Self {
            bytes,
            imported_functions: imported,
            bodies,
        })
    }

    pub fn defined_functions(&self) -> u32 {
        self.bodies.len() as u32
    }

    /// Whether the module holds the body of function `index`: an import has
    /// none, and neither has an index past the last function.
    pub fn defines(&self, index: u32) -> bool {
        self.body(index).is_some()
    }

    fn body(&self, index: u32) -> Option<&std::ops::Range<usize>> {
        self.bodies
            .get(index.checked_sub(self.imported_functions)? as usize)
    }

    /// The map of function `index` in the module's function index space.
    pub fn function(&self, index: u32) -> Result<WasmFn> {
        let Some(range) = self.body(index) else {
            return Err(bad(format!(
                "function {index} is not a defined function of its module"
            )));
        };
        let body = wasmparser::BinaryReader::new(&self.bytes[range.clone()], range.start);
        let mut reader = wasmparser::FunctionBody::new(body)
            .get_operators_reader()
            .map_err(|error| bad(format!("function {index}: {error}")))?;
        build(&mut reader, index)
    }

    /// The mnemonic of the instruction at a module offset.
    pub fn mnemonic_at(&self, offset: u32) -> Option<String> {
        let at = offset as usize;
        if at >= self.bytes.len() {
            return None;
        }
        let reader = wasmparser::BinaryReader::new(&self.bytes[at..], at);
        let mut operators = OperatorsReader::new(reader);
        operators.read().ok().map(|op| crate::wasm::mnemonic(&op))
    }
}

struct Ctl {
    kind: CtlKind,
    start: u32,
    else_ord: Option<u32>,
    end: u32,
    /// Legacy catch clauses: the ordinal of each `catch` op and its tag.
    catches: Vec<(u32, Option<u32>)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CtlKind {
    Func,
    Block,
    Loop,
    If,
    Try,
    TryTable,
}

/// A branch target seen before its block's `end` was.
enum Patch {
    Op(usize, usize),
    Table(usize, usize),
    Clause(usize, usize),
    /// An op's `a` that is the ordinal after the block's `end`.
    After(usize, usize),
}

/// A `br_table`-like op and the (kind, label depth, arena) targets it names.
type TableTargets = (usize, Vec<(u8, u32, usize)>);

fn build(reader: &mut OperatorsReader<'_>, index: u32) -> Result<WasmFn> {
    let mut f = WasmFn {
        offsets: Vec::new(),
        ops: Vec::new(),
        run_end: Vec::new(),
        targets: Vec::new(),
        clauses: Vec::new(),
    };
    let mut arena = vec![Ctl {
        kind: CtlKind::Func,
        start: 0,
        else_ord: None,
        end: 0,
        catches: Vec::new(),
    }];
    let mut stack = vec![0usize];
    let mut patches: Vec<Patch> = Vec::new();
    let mut try_clauses: Vec<(usize, usize)> = Vec::new(); // (op ordinal, arena)
    // A `try` closed by `delegate`, and the arena entry of the `try` it names
    // (`None` for the caller): its clauses are the target's.
    let mut delegates: std::collections::HashMap<usize, Option<usize>> =
        std::collections::HashMap::new();
    let mut table_ops: Vec<(usize, Vec<usize>)> = Vec::new();
    let mut tt_ops: Vec<TableTargets> = Vec::new();
    let err = |error: wasmparser::BinaryReaderError| bad(format!("function {index}: {error}"));

    let label = |stack: &[usize], depth: u32| -> Result<usize> {
        stack
            .len()
            .checked_sub(1 + depth as usize)
            .map(|at| stack[at])
            .ok_or_else(|| {
                bad(format!(
                    "function {index}: a branch names a label that is not there"
                ))
            })
    };

    while !reader.eof() {
        let offset = reader.original_position() as u32;
        let op = reader.read().map_err(err)?;
        let ord = f.ops.len();
        f.offsets.push(offset);
        let mut wop = WOp {
            kind: WKind::Plain,
            a: 0,
            b: 0,
        };
        match op {
            Operator::Block { .. } | Operator::Loop { .. } | Operator::If { .. } => {
                let kind = match op {
                    Operator::Block { .. } => CtlKind::Block,
                    Operator::Loop { .. } => CtlKind::Loop,
                    _ => CtlKind::If,
                };
                arena.push(Ctl {
                    kind,
                    start: ord as u32,
                    else_ord: None,
                    end: 0,
                    catches: Vec::new(),
                });
                stack.push(arena.len() - 1);
                if kind == CtlKind::If {
                    wop.kind = WKind::If;
                }
                if kind == CtlKind::Loop {
                    // The mark of a loop header, which a stop names.
                    wop.b = 1;
                }
            }
            Operator::Try { .. } => {
                arena.push(Ctl {
                    kind: CtlKind::Try,
                    start: ord as u32,
                    else_ord: None,
                    end: 0,
                    catches: Vec::new(),
                });
                stack.push(arena.len() - 1);
                try_clauses.push((ord, arena.len() - 1));
                wop.kind = WKind::Try;
            }
            Operator::TryTable { ref try_table } => {
                // The clauses name labels outside the block.
                let mut list = Vec::new();
                for catch in &try_table.catches {
                    let (kind, tag, depth) = match *catch {
                        Catch::One { tag, label } => (0u8, tag, label),
                        Catch::OneRef { tag, label } => (1, tag, label),
                        Catch::All { label } => (2, 0, label),
                        Catch::AllRef { label } => (3, 0, label),
                    };
                    list.push((kind, tag, label(&stack, depth)?));
                }
                tt_ops.push((ord, list));
                arena.push(Ctl {
                    kind: CtlKind::TryTable,
                    start: ord as u32,
                    else_ord: None,
                    end: 0,
                    catches: Vec::new(),
                });
                stack.push(arena.len() - 1);
                wop.kind = WKind::TryTable;
            }
            Operator::Else => {
                let top = *stack.last().unwrap();
                arena[top].else_ord = Some(ord as u32);
                wop.kind = WKind::Jump;
                patches.push(Patch::After(ord, top));
            }
            Operator::Catch { tag_index } => {
                let top = *stack.last().unwrap();
                arena[top].catches.push((ord as u32, Some(tag_index)));
                wop.kind = WKind::Jump;
                patches.push(Patch::After(ord, top));
            }
            Operator::CatchAll => {
                let top = *stack.last().unwrap();
                arena[top].catches.push((ord as u32, None));
                wop.kind = WKind::Jump;
                patches.push(Patch::After(ord, top));
            }
            Operator::Delegate { relative_depth } => {
                let top = stack
                    .pop()
                    .ok_or_else(|| bad(format!("function {index}: a delegate closes nothing")))?;
                if arena[top].kind != CtlKind::Try || !arena[top].catches.is_empty() {
                    return Err(bad(format!(
                        "function {index}: a delegate closes something that is not a try without handlers"
                    )));
                }
                arena[top].end = ord as u32;
                // The label counts the blocks outside the `try` the delegate
                // closes; the function itself is the caller.
                let target = label(&stack, relative_depth)?;
                let named = match arena[target].kind {
                    CtlKind::Try => Some(target),
                    CtlKind::Func => None,
                    _ => {
                        return Err(bad(format!(
                            "function {index}: a delegate names a label that is not a try"
                        )));
                    }
                };
                delegates.insert(arena[top].start as usize, named);
            }
            Operator::End => {
                let top = stack
                    .pop()
                    .ok_or_else(|| bad(format!("function {index}: an end closes nothing")))?;
                arena[top].end = ord as u32;
                if arena[top].kind == CtlKind::Func {
                    wop.kind = WKind::FuncEnd;
                    if !stack.is_empty() {
                        return Err(bad(format!("function {index}: blocks are left open")));
                    }
                }
            }
            Operator::Br { relative_depth } => {
                let target = label(&stack, relative_depth)?;
                wop.kind = WKind::Br;
                patches.push(Patch::Op(ord, target));
            }
            Operator::BrIf { relative_depth }
            | Operator::BrOnNull { relative_depth }
            | Operator::BrOnNonNull { relative_depth }
            | Operator::BrOnCast { relative_depth, .. }
            | Operator::BrOnCastFail { relative_depth, .. } => {
                let target = label(&stack, relative_depth)?;
                wop.kind = WKind::BrIf;
                patches.push(Patch::Op(ord, target));
            }
            Operator::BrTable { ref targets } => {
                let mut list = Vec::new();
                for depth in targets.targets() {
                    list.push(label(&stack, depth.map_err(err)?)?);
                }
                list.push(label(&stack, targets.default())?);
                wop.kind = WKind::BrTable;
                wop.b = (list.len() - 1) as u32;
                table_ops.push((ord, list));
            }
            Operator::Return => wop.kind = WKind::Return,
            Operator::Call { function_index } => {
                wop.kind = WKind::Call;
                wop.a = function_index;
            }
            Operator::CallIndirect { .. } => wop.kind = WKind::CallIndirect,
            Operator::CallRef { .. } => wop.kind = WKind::CallRef,
            Operator::ReturnCall { function_index } => {
                wop.kind = WKind::ReturnCall;
                wop.a = function_index;
            }
            Operator::ReturnCallIndirect { .. } => wop.kind = WKind::ReturnCallIndirect,
            Operator::ReturnCallRef { .. } => wop.kind = WKind::ReturnCallRef,
            Operator::Throw { .. } => wop.kind = WKind::Throw,
            Operator::Rethrow { .. } => wop.kind = WKind::Rethrow,
            Operator::ThrowRef => wop.kind = WKind::ThrowRef,
            Operator::Unreachable => wop.kind = WKind::Unreachable,
            _ => {}
        }
        f.ops.push(wop);
    }
    if !stack.is_empty() || f.ops.is_empty() {
        return Err(bad(format!("function {index}: the body is not closed")));
    }

    let after = |c: &Ctl| c.end + 1;
    let resolve = |arena: &[Ctl], at: usize| -> (u32, u32) {
        let c = &arena[at];
        match c.kind {
            CtlKind::Func => (RET, 0),
            CtlKind::Loop => (c.start + 1, 1),
            _ => (after(c), 0),
        }
    };
    for patch in patches {
        match patch {
            Patch::Op(ord, target) => {
                let (to, tick) = resolve(&arena, target);
                f.ops[ord].a = to;
                f.ops[ord].b = tick;
            }
            Patch::After(ord, target) => f.ops[ord].a = after(&arena[target]),
            Patch::Table(..) | Patch::Clause(..) => {}
        }
    }
    for (ord, list) in table_ops {
        f.ops[ord].a = f.targets.len() as u32;
        for target in list {
            f.targets.push(resolve(&arena, target).0);
        }
    }
    for (ord, list) in tt_ops {
        f.ops[ord].a = f.clauses.len() as u32;
        f.ops[ord].b = list.len() as u32;
        for (kind, tag, target) in list {
            f.clauses.push(Clause {
                kind,
                tag,
                target: resolve(&arena, target).0,
            });
        }
    }
    for (ord, at) in try_clauses {
        // The landing of a `delegate` names its own `try`; the exception is
        // then judged by the handlers of the `try` the delegate names.
        // A target that a `delegate` ends too hands the exception on, so the
        // handlers are those of the first target no `delegate` ends, or none
        // when the chain ends at the caller.
        let mut at = at;
        let mut hops = 0;
        if let Some(&first) = delegates.get(&ord) {
            let mut next = first;
            at = loop {
                match next {
                    None => {
                        f.ops[ord].kind = WKind::TryToCaller;
                        break usize::MAX;
                    }
                    Some(target) => match delegates.get(&(arena[target].start as usize)) {
                        Some(&onward) if hops <= arena.len() => {
                            hops += 1;
                            next = onward;
                        }
                        Some(_) => return Err(bad(format!("function {index}: delegates loop"))),
                        None => break target,
                    },
                }
            };
        }
        let catches: &[(u32, Option<u32>)] = arena.get(at).map_or(&[], |c| &c.catches);
        f.ops[ord].a = f.clauses.len() as u32;
        f.ops[ord].b = catches.len() as u32;
        for &(catch, tag) in catches {
            f.clauses.push(Clause {
                kind: if tag.is_some() { 4 } else { 5 },
                tag: tag.unwrap_or(0),
                target: catch + 1,
            });
        }
    }
    // An `if` without `else` goes to its `end` when false; with one, past the
    // `else`.
    for ctl in &arena {
        if ctl.kind == CtlKind::If {
            let target = ctl.else_ord.map_or(ctl.end, |e| e + 1);
            f.ops[ctl.start as usize].a = target;
        }
    }
    let n = f.ops.len();
    f.run_end = vec![n as u32; n + 1];
    for i in (0..n).rev() {
        f.run_end[i] = if f.ops[i].kind.stops() {
            i as u32
        } else {
            f.run_end[i + 1]
        };
    }
    Ok(f)
}
