//! A readable lifted listing of one Wasm function, derived on request.
//!
//! The operand stack and the open frames are simulated with `wasm_stack`, the
//! layer value flow also builds on, and instructions fold into nested
//! expressions, as `wasm2wat --fold-exprs`
//! and `wasm-decompile` do: `l3 = i32.load(l1, offset 8) + 1`. Every decoded
//! instruction is owned by exactly one output line, and every line carries the
//! original module byte ranges it covers, so a line can always be checked
//! against the disassembly and the hex. What the lift does not model (code
//! after an unconditional transfer, an operator whose stack effect is unknown,
//! exception handler delivery, GC casts that branch, stack switching) stays
//! the raw instruction text on a counted fallback line, never a guess.
//!
//! Folding never reorders observable effects: before a line is emitted, every
//! pending stack value it could conflict with (two effects, or a local one of
//! them writes and the other reads) is first assigned to a temporary `tN` on
//! its own line, deepest first. A value a branch discards is assigned too, so
//! no instruction disappears. Names come only from the module: its name
//! section, exports and imports (`display_name`). Nothing here runs the module.
mod control;
mod lift;
mod operators;
mod stack;
#[cfg(test)]
mod tests;
mod text;
mod window;

use crate::{
    count_text::plural,
    error::{Error, Result},
    result_cache::{Cache, kept},
    wasm_graph,
    wasm_stack::{Control, Kind, ModuleTypes},
};
use lift::{lift, scan};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::{Mutex, atomic::AtomicBool},
};
use text::display_name;
use wasmparser::{MemArg, Operator};
use window::window_document;

const MAX_LINE_TEXT: usize = 2048;
/// Deeper or longer expressions are assigned to a temporary first, so a line
/// stays readable and nesting cannot grow with the body.
const MAX_EXPR_DEPTH: u16 = 12;
const MAX_EXPR_TEXT: usize = 200;
const MAX_INDENT: u32 = 24;
const MAX_NAME_BYTES: usize = 96;
const MAX_STORED_NAME_BYTES: usize = 1024;
const MAX_IMMEDIATE_TEXT: usize = 96;
const MAX_CASE_TEXT: usize = 240;
const MAX_FRAMES_LISTED: usize = 256;
/// Byte ranges listed per line before the rest merge into one span, so a
/// single line cannot push a page past the inline limit.
const MAX_LINE_RANGES: usize = 64;
pub const DEFAULT_LINE_LIMIT: usize = 400;
pub const MAX_LINE_LIMIT: usize = 2000;
/// The MCP server inlines a result of at most 131,072 bytes in both its
/// compact and its pretty-printed JSON; a window is cut until the whole
/// document fits 120 KiB in both, leaving room for the tool envelope.
const WINDOW_BYTES: usize = 120 * 1024;
/// The lift's size budgets. Production has none: a function lifts whole,
/// since web engines already bound its body (7,654,321 bytes) and the request
/// stops it by going away. Tests set small ones to reach the stopping paths.
#[derive(Clone, Copy)]
struct Budget {
    instructions: usize,
    lines: usize,
    text_bytes: usize,
    /// Treat the request as cancelled once this much ordering work is done.
    /// Tests use it to check where cancellation is looked at without
    /// depending on timing; production leaves it unset.
    work: Option<u64>,
}
const BUDGET: Budget = Budget {
    instructions: usize::MAX,
    lines: usize::MAX,
    text_bytes: usize::MAX,
    work: None,
};
/// Stack entries visited between cancellation checks.
const WORK_CHECK: u64 = 1 << 16;
/// Lifts kept between windows, by module digest and function. A body of
/// millions of instructions takes about a second to lift, so each later
/// window of it reads the kept lift instead; two let a researcher page one
/// function while looking at another.
const CACHED_LIFTS: usize = 2;

const LINE_KINDS: [&str; 7] = [
    "header",
    "statement",
    "open",
    "middle",
    "close",
    "case",
    "fallback",
];
#[derive(Clone, Copy, PartialEq)]
enum LineKind {
    Header = 0,
    Statement = 1,
    Open = 2,
    Middle = 3,
    Close = 4,
    Case = 5,
    Fallback = 6,
}

const FALLBACK_REASONS: [&str; 6] = [
    "unreachable_code",
    "unknown_effect",
    "exception_handler",
    "gc_branch",
    "stack_switching",
    "label_out_of_range",
];
const UNREACHABLE_CODE: usize = 0;
const UNKNOWN_EFFECT: usize = 1;
const EXCEPTION_HANDLER: usize = 2;
const GC_BRANCH: usize = 3;
const STACK_SWITCHING: usize = 4;
const LABEL_OUT_OF_RANGE: usize = 5;

fn bad(error: wasmparser::BinaryReaderError) -> Error {
    Error::protocol(format!("WASM decoding failed: {error}"))
}

/// Module-supplied names, each bounded and kept per function index.
#[derive(Default)]
struct Names {
    section: HashMap<u32, String>,
    exports: HashMap<u32, String>,
    imports: HashMap<u32, String>,
}

/// Reads of and writes to locals, as a 64-bit bloom of local indexes. A
/// false positive only assigns a temporary earlier than needed.
#[derive(Clone, Copy, Default)]
struct Effects {
    /// Calls, memory, globals, tables, traps: anything whose order matters.
    impure: bool,
    /// Calls of every kind and throws: control can leave here for a handler.
    throws: bool,
    reads: u64,
    writes: u64,
}
/// The effects of a call or a throw.
const THROWING: Effects = Effects {
    impure: true,
    throws: true,
    reads: 0,
    writes: 0,
};
impl Effects {
    /// Whether two effects must keep their order. While a catching frame of
    /// this function is open (`catching`), a local write also keeps its order
    /// with anything that can throw: a handler in this function reads the
    /// local as it was when control left. Outside one, a throw leaves the
    /// function and its locals are never read again, so the write may move.
    fn conflicts(self, other: Effects, catching: bool) -> bool {
        (self.impure && other.impure)
            || self.writes & (other.reads | other.writes) != 0
            || self.reads & other.writes != 0
            || (catching
                && ((self.writes != 0 && other.throws) || (self.throws && other.writes != 0)))
    }
    fn union(self, other: Effects) -> Effects {
        Effects {
            impure: self.impure || other.impure,
            throws: self.throws || other.throws,
            reads: self.reads | other.reads,
            writes: self.writes | other.writes,
        }
    }
}
fn local_bit(index: u32) -> u64 {
    1 << (index % 64)
}

/// One pending stack value: its folded text and the instructions it owns.
#[derive(Clone, Default)]
struct Expr {
    text: String,
    infix: bool,
    depth: u16,
    instrs: Vec<u32>,
    calls: Vec<u32>,
    effects: Effects,
    /// A constant or a temporary: never needs a temporary of its own.
    stable: bool,
}
impl Expr {
    fn constant(text: String, instr: u32) -> Self {
        Expr {
            text,
            instrs: vec![instr],
            stable: true,
            ..Default::default()
        }
    }
    fn temp(name: String) -> Self {
        Expr {
            text: name,
            stable: true,
            ..Default::default()
        }
    }
    /// A pop past the frame's known values: only after an unknown effect.
    fn unknown() -> Self {
        Expr::temp("?".into())
    }
    fn operand(&self) -> String {
        if self.infix {
            format!("({})", self.text)
        } else {
            self.text.clone()
        }
    }
}

struct Line {
    depth: u32,
    kind: LineKind,
    text: String,
    owned: Vec<u32>,
    /// Instructions the line names without owning (a switch's cases).
    refs: Vec<u32>,
    /// Bytes that are not instructions: the body header and local groups.
    span: Option<(u32, u32)>,
    /// A label shown at this text position when some branch targets it.
    label: Option<(u32, usize)>,
    /// A collapsed run of plain `block` openers: first label and count.
    run: Option<(u32, u32)>,
}

/// What the lift keeps per open frame, beside the shared frame facts.
#[derive(Default)]
struct Fold {
    /// Parameters as temporaries, restored for an `else` or `catch` arm.
    arm_params: Vec<Expr>,
    label: u32,
    /// Temporaries a branch to this frame assigns: a loop's parameters, any
    /// other frame's results. Allocated on first use.
    slots: Vec<String>,
    /// Temporaries a loop's results reach its end in. A branch to a loop
    /// goes back to its start, so its results are not its branch values.
    /// Every other frame's results are its branch values, `slots`.
    result_slots: Vec<String>,
    unreachable: bool,
    /// A frame whose body can catch: a legacy `try` before its first catch
    /// arm, or a `try_table` with catch clauses.
    catching: bool,
    /// Structured instructions opened inside unreachable code.
    dead: u32,
    open_line: usize,
    open_offset: u32,
}

/// One closed frame, for the nesting summary.
struct Closed {
    open_line: usize,
    close_line: Option<usize>,
    depth: u32,
    kind: Kind,
    label: u32,
    byte_offset: u32,
}

struct Lifter<'m> {
    module: &'m ModuleTypes,
    names: &'m Names,
    params: u32,
    starts: Vec<u32>,
    ends: Vec<u32>,
    lines: Vec<Line>,
    stack: Vec<Expr>,
    control: Control<Fold>,
    targeted: Vec<bool>,
    next_temp: u32,
    fallbacks: [u32; 6],
    spills: u32,
    unknown_operands: u32,
    clipped_lines: u32,
    text_bytes: usize,
    closed: Vec<Closed>,
    calls: Vec<(u32, u32)>,
    counts: BTreeMap<&'static str, u32>,
    max_depth: u32,
    omissions: Vec<String>,
    /// The line and instruction of the last collapsed `block` opener.
    run: Option<(usize, u32)>,
    ended: bool,
    /// Pending-stack entries visited while ordering effects. A deep operand
    /// stack makes each statement cost its height, so cancellation is
    /// checked by this work as well as by instruction count.
    work: u64,
    /// Catching frames open in this function; see `Effects::conflicts`.
    catching: u32,
    budget: Budget,
    /// A line or text budget ran out inside one instruction (a br_table's
    /// cases); the lift stops after it.
    halted: bool,
}

/// What the lift of one function produced, before windowing.
struct Lift {
    /// Pending-stack entries visited while ordering effects; the
    /// cancellation tests read it.
    #[cfg_attr(not(test), allow(dead_code))]
    work: u64,
    lines: Vec<Line>,
    starts: Vec<u32>,
    ends: Vec<u32>,
    targeted: Vec<bool>,
    instruction_count: usize,
    fallbacks: [u32; 6],
    spills: u32,
    unknown_operands: u32,
    clipped_lines: u32,
    closed: Vec<Closed>,
    calls: Vec<(u32, u32)>,
    counts: BTreeMap<&'static str, u32>,
    max_depth: u32,
    truncated_instructions: bool,
    truncated_lines: bool,
    /// The request went away before the lift finished; nothing reads it.
    cancelled: bool,
    omissions: Vec<String>,
}

/// A finished lift with the ownership counts every window reports.
struct Lifted {
    lift: Lift,
    locals: u32,
    unowned: usize,
    repeated: usize,
    lifted: usize,
}

/// A field of an operator whose memory argument is split from the rest by
/// autoref specialization, so no operator's debug text is parsed.
struct Field<'a, T>(&'a T);
trait MemArgField {
    fn memarg(&self) -> Option<MemArg>;
}
impl MemArgField for Field<'_, MemArg> {
    fn memarg(&self) -> Option<MemArg> {
        Some(*self.0)
    }
}
trait OtherField {
    fn memarg(&self) -> Option<MemArg>;
}
impl<T> OtherField for &Field<'_, T> {
    fn memarg(&self) -> Option<MemArg> {
        None
    }
}

macro_rules! immediates {
    ($(@$proposal:ident $op:ident $({ $($arg:ident: $argty:ty),* })? => $visit:ident ($($ann:tt)*))*) => {
        /// The operator's memory argument, with every other immediate
        /// appended to `out` by field name.
        fn immediates(op: &Operator<'_>, out: &mut Vec<(&'static str, String)>) -> Option<MemArg> {
            #[allow(unused_mut)]
            let mut memarg = None;
            #[allow(unreachable_patterns)]
            match op {
                $(Operator::$op $({ $($arg),* })? => {
                    $($(
                        match (&Field($arg)).memarg() {
                            Some(found) => memarg = Some(found),
                            None => out.push((stringify!($arg), format!("{:?}", $arg))),
                        }
                    )*)?
                })*
                _ => {}
            }
            memarg
        }
    };
}
wasmparser::for_each_operator!(immediates);

/// The readable lift of one defined function, one window of lines at a time.
pub fn pseudocode(
    root: &Path,
    id: &str,
    function: u32,
    line_offset: usize,
    line_limit: usize,
) -> Result<String> {
    pseudocode_named(
        root,
        id,
        Target::Function(function),
        Window {
            line_offset: Some(line_offset),
            line_limit,
            text_only: false,
        },
        None,
        &AtomicBool::new(false),
    )
}

/// The function a listing is of: by index, or the one whose body holds a
/// module byte, listed from the line that owns that byte.
#[derive(Clone, Copy)]
pub enum Target {
    Function(u32),
    Byte(usize),
}

/// The lines a listing shows, and whether it is their text alone. Line
/// structure, ranges, frames and callees are several times the text.
#[derive(Clone, Copy)]
pub struct Window {
    /// The first line; without one, the line `Target::Byte` finds, else 0.
    pub line_offset: Option<usize>,
    pub line_limit: usize,
    pub text_only: bool,
}

/// The members of the whole listing its text view keeps: whose text it is and
/// what of the function it covers.
const TEXT_VIEW: [&str; 17] = [
    "schema",
    "artifact_id",
    "sha256",
    "function_index",
    "name",
    "analyst_name",
    "analyst_comments",
    "byte_offset",
    "byte_end",
    "evidence",
    "status",
    "line_count",
    "fallback_count",
    "text",
    "window",
    "truncation",
    "omissions",
];

/// The defined function whose body holds module byte `byte`.
fn function_at(root: &Path, id: &str, byte: usize, cancelled: &AtomicBool) -> Result<u32> {
    let functions = wasm_graph::functions(root, id, cancelled)?;
    functions.at(byte).ok_or_else(|| {
        Error::new(
            404,
            format!("No WASM function body holds module byte {byte}"),
        )
    })
}

/// [`pseudocode`] with researcher names joined, as the loopback route does
/// (protocol/wasm-function-names-v1.md): the function's own `analyst_name`
/// and the module's names in `analyst_names`, beside the module-supplied
/// names, never in place of them. They join inside the window loop, so the
/// measured page still fits the inline limit with them.
pub fn pseudocode_named(
    root: &Path,
    id: &str,
    target: Target,
    window: Window,
    analyst: Option<&crate::wasm_annotations::Names>,
    cancelled: &AtomicBool,
) -> Result<String> {
    let line_limit = window.line_limit;
    if line_limit == 0 || line_limit > MAX_LINE_LIMIT {
        return Err(Error::bad(format!(
            "line_limit must be between 1 and {MAX_LINE_LIMIT}"
        )));
    }
    let function = match target {
        Target::Function(function) => function,
        Target::Byte(byte) => function_at(root, id, byte, cancelled)?,
    };
    let artifact = wasm_graph::artifact(root, id)?;
    let scan = scan(&artifact.bytes, function)?;
    let imported = scan.module.imported_functions();
    let (Some(body), Some(type_index)) = (scan.body.clone(), scan.type_index) else {
        if function < imported {
            return Err(Error::new(
                404,
                format!("WASM function {function} is imported and has no body in this module"),
            ));
        }
        return Err(Error::new(
            404,
            format!("WASM function {function} is not defined by this module"),
        ));
    };
    // Module validation already refused any body past the 7,654,321-byte
    // limit web engines enforce, in this function or another one.
    let range = body.range();
    // The digest names the bytes the lift was read from; the manifest's
    // record of them is verified when they are read.
    let key = (
        artifact.sha256.as_str().unwrap_or_default().to_owned(),
        function,
    );
    static LIFTS: Cache<(String, u32), Lifted> = Mutex::new(Vec::new());
    let kept = kept(&LIFTS, key, CACHED_LIFTS, || {
        let (lift, locals) = lift(&scan, &body, type_index, function, cancelled, BUDGET)?;
        if lift.cancelled {
            return Err(Error::cancelled("WASM readable view"));
        }
        // Ownership is checked, not assumed: a lift is complete only when
        // every decoded instruction is owned by exactly one line.
        let mut owners = vec![0u8; lift.instruction_count];
        for line in &lift.lines {
            for &instruction in &line.owned {
                if let Some(count) = owners.get_mut(instruction as usize) {
                    *count = count.saturating_add(1);
                }
            }
        }
        Ok(Lifted {
            unowned: owners.iter().filter(|count| **count == 0).count(),
            repeated: owners.iter().filter(|count| **count > 1).count(),
            lifted: owners.iter().filter(|count| **count > 0).count(),
            lift,
            locals,
        })
    })?;
    let Lifted {
        lift,
        locals,
        unowned,
        repeated,
        lifted,
    } = &*kept;
    let (locals, unowned, repeated, lifted) = (*locals, *unowned, *repeated, *lifted);
    let byte_line = match target {
        Target::Function(_) => None,
        Target::Byte(byte) => Some(window::line_of(lift, byte)),
    };
    let line_offset = window.line_offset.or(byte_line).unwrap_or(0);
    if line_offset > lift.lines.len() {
        return Err(Error::bad("line_offset exceeds the line count"));
    }
    let stopped = lift.truncated_instructions || lift.truncated_lines;
    let complete = !stopped && unowned == 0 && repeated == 0;
    let fallback_count: u32 = lift.fallbacks.iter().sum();
    let mut fallbacks = serde_json::Map::new();
    for (name, count) in FALLBACK_REASONS.iter().zip(lift.fallbacks) {
        fallbacks.insert((*name).to_owned(), json!(count));
    }
    let (name, name_source) = display_name(&scan.names, function);
    let signature = scan.module.func_type(type_index);
    let mut nesting = serde_json::Map::new();
    nesting.insert("max_depth".into(), json!(lift.max_depth));
    for kind in [
        "block",
        "loop",
        "if",
        "else",
        "try",
        "try_table",
        "br_table",
    ] {
        nesting.insert(
            kind.into(),
            json!(lift.counts.get(kind).copied().unwrap_or(0)),
        );
    }
    let mut omissions = lift.omissions.clone();
    if !stopped && (unowned > 0 || repeated > 0) {
        omissions.insert(
            0,
            format!(
                "{} owned by no line and {repeated} by more than one; this lift is not a complete reading.",
                plural(unowned, "instruction is", "instructions are")
            ),
        );
    }
    if fallback_count > 0 {
        omissions.push(format!(
            "{}; fallbacks names why.",
            plural(
                fallback_count,
                "instruction is a raw fallback line",
                "instructions are raw fallback lines"
            )
        ));
    }
    let limits = json!({
        "max_body_bytes": wasm_graph::MAX_BODY_BYTES,
        "max_line_text_bytes": MAX_LINE_TEXT,
        "max_expression_depth": MAX_EXPR_DEPTH,
        "max_line_limit": MAX_LINE_LIMIT,
        "window_bytes": WINDOW_BYTES,
        "max_frames_listed": MAX_FRAMES_LISTED,
        "max_line_ranges": MAX_LINE_RANGES,
    });
    let available = line_limit.min(lift.lines.len() - line_offset);
    let mut count = available;
    loop {
        let mut document = json!({
            "schema": "wasm-pseudocode-v1",
            "artifact_id": artifact.artifact_id,
            "sha256": artifact.sha256,
            "byte_size": artifact.bytes.len(),
            "function_index": function,
            "name": name,
            "name_source": name_source,
            "byte_offset": range.start,
            "byte_end": range.end,
            "type_index": type_index,
            "params": signature.map_or(0, |ty| ty.params().len()),
            "results": signature.map_or(0, |ty| ty.results().len()),
            "locals": locals,
            "evidence": "static_lift",
            "status": if complete { "complete" } else { "partial" },
            "instruction_count": lift.instruction_count,
            "lifted_instructions": lifted,
            "unowned_instructions": unowned,
            "repeated_instructions": repeated,
            "line_count": lift.lines.len(),
            "fallback_count": fallback_count,
            "fallbacks": fallbacks,
            "spill_count": lift.spills,
            "unknown_operands": lift.unknown_operands,
            "nesting": nesting,
            "frame_fields": ["open_line", "close_line", "depth", "kind", "label", "byte_offset"],
            "line_kinds": LINE_KINDS,
            "line_fields": ["depth", "kind", "instructions", "ranges"],
            "callee_fields": ["function_index", "name", "name_source"],
            "omissions": omissions,
            "limits": limits,
            "notice": "Static lift of declared stack effects; the module was not executed. A complete lift owns every instruction on exactly one line, and folding keeps the order of calls, memory, globals, tables, traps and branches, and of local writes with whatever can throw to a handler in this function. Fallback lines keep the raw instruction text. Names come from the module's name section, exports and imports.",
        });
        if let (Some(names), Some(sha)) = (analyst, artifact.sha256.as_str()) {
            if let Some(name) = names.function(sha, function) {
                document["analyst_name"] = json!(name);
            }
            if let Some(comments) = names.function_comments(sha, function) {
                document["analyst_comments"] = comments;
            }
            let mut refers_to = window::callees(lift, line_offset, count);
            refers_to.push(function);
            document["analyst_names"] =
                names.module_member(sha, scan.module.function_count(), &refers_to);
        }
        let mut merged = 0usize;
        let frames_truncated = window_document(
            &mut merged,
            &mut document,
            lift,
            &scan.names,
            line_offset,
            count,
        );
        let stop = line_offset + count;
        document["window"] = json!({
            "line_offset": line_offset,
            "line_limit": line_limit,
            "lines": count,
            "next_line_offset": if stop < lift.lines.len() { json!(stop) } else { Value::Null },
        });
        if let Some(line) = byte_line {
            document["window"]["byte_line"] = json!(line);
        }
        document["truncation"] = json!({
            "instructions": lift.truncated_instructions,
            "lines": lift.truncated_lines,
            // The lift has no deadline; v1 keeps the member, always false.
            "deadline": false,
            "clipped_lines": lift.clipped_lines,
            "window_bytes": count < available,
            "frames": frames_truncated,
            "merged_ranges": merged,
        });
        if window.text_only {
            document["schema"] = json!("wasm-pseudocode-text-v1");
            if let Some(fields) = document.as_object_mut() {
                fields.retain(|name, _| TEXT_VIEW.contains(&name.as_str()));
            }
        }
        // The MCP server inlines a result only when both its compact and its
        // pretty form fit, so the window is measured in both.
        let compact = document.to_string();
        let pretty = serde_json::to_string_pretty(&document).map_or(usize::MAX, |text| text.len());
        if count <= 1 || (compact.len() <= WINDOW_BYTES && pretty <= WINDOW_BYTES) {
            return Ok(compact);
        }
        let largest = compact.len().max(pretty);
        count = (count * WINDOW_BYTES / largest).clamp(1, count - 1);
    }
}
