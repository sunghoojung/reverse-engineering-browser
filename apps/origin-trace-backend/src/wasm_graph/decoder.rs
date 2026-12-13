//! Decodes one body into the structural facts a graph needs: each
//! instruction's offset, its control flow, the frames it opened, and the
//! exception scopes, clauses and throw sites, with the handler each resolves to.
use super::{Clause, Decoded, Flow, Frame, FrameKind, NONE, Scope, Throw, bad};
use crate::error::{Error, Result, check_cancelled};
use std::sync::atomic::AtomicBool;
use wasmparser::Operator;

pub(super) fn decode(
    body: &wasmparser::FunctionBody<'_>,
    cancelled: &AtomicBool,
) -> Result<Decoded> {
    let mut decoded = Decoded {
        offsets: Vec::new(),
        flows: Vec::new(),
        frames: vec![Frame {
            kind: FrameKind::Function,
            start: 0,
            end: NONE,
            else_at: NONE,
        }],
        arms: Vec::new(),
        scopes: Vec::new(),
        throws: Vec::new(),
        imported_tags: u32::MAX,
        byte_end: body.range().end as u32,
        omissions: Vec::new(),
    };
    let mut stack: Vec<u32> = vec![0];
    // The scopes whose handlers cover the current instruction, innermost
    // last, each with its frame's position in `stack`. A legacy try leaves it
    // at its first catch: an exception in a catch body goes further out.
    let mut covering: Vec<(u32, usize)> = Vec::new();
    let mut reader = body.get_operators_reader().map_err(bad)?;
    let mut ended_function = false;
    while !reader.eof() {
        if decoded.offsets.len() & 4095 == 0 {
            check_cancelled(cancelled, "WASM block graph")?;
        }
        let (op, offset) = reader.read_with_offset().map_err(bad)?;
        let index = decoded.offsets.len() as u32;
        decoded.offsets.push(offset as u32);
        if ended_function {
            return Err(Error::protocol(
                "WASM function has instructions after its end",
            ));
        }
        // A depth counts from the innermost open frame, so the target frame is
        // known the moment the branch is read.
        let frame_at = |stack: &[u32], depth: u32| -> Option<u32> {
            let position = stack.len().checked_sub(depth as usize + 1)?;
            stack.get(position).copied()
        };
        let mut flow = None;
        match op {
            Operator::Block { .. } => {
                decoded.frames.push(Frame {
                    kind: FrameKind::Block,
                    start: index,
                    end: NONE,
                    else_at: NONE,
                });
                stack.push(decoded.frames.len() as u32 - 1);
            }
            Operator::Loop { .. } => {
                decoded.frames.push(Frame {
                    kind: FrameKind::Loop,
                    start: index,
                    end: NONE,
                    else_at: NONE,
                });
                stack.push(decoded.frames.len() as u32 - 1);
            }
            Operator::If { .. } => {
                decoded.frames.push(Frame {
                    kind: FrameKind::If,
                    start: index,
                    end: NONE,
                    else_at: NONE,
                });
                let id = decoded.frames.len() as u32 - 1;
                stack.push(id);
                flow = Some(Flow::If(id));
            }
            Operator::Else => {
                let id = *stack
                    .last()
                    .ok_or_else(|| Error::protocol("WASM else without a block"))?;
                let frame = &mut decoded.frames[id as usize];
                if frame.kind != FrameKind::If || frame.else_at != NONE {
                    return Err(Error::protocol("WASM else does not match an if"));
                }
                frame.else_at = index;
                flow = Some(Flow::Else(id));
            }
            Operator::End => {
                let id = stack
                    .pop()
                    .ok_or_else(|| Error::protocol("WASM end without a block"))?;
                decoded.frames[id as usize].end = index;
                if covering.last().is_some_and(|(_, at)| *at == stack.len()) {
                    covering.pop();
                }
                if stack.is_empty() {
                    ended_function = true;
                }
            }
            Operator::Br { relative_depth } => {
                flow = Some(frame_at(&stack, relative_depth).map_or(Flow::BadDepth, Flow::Br));
            }
            Operator::BrIf { relative_depth } => {
                flow = Some(frame_at(&stack, relative_depth).map_or(Flow::BadDepth, Flow::BrIf));
            }
            Operator::BrOnNull { relative_depth }
            | Operator::BrOnNonNull { relative_depth }
            | Operator::BrOnCast { relative_depth, .. }
            | Operator::BrOnCastFail { relative_depth, .. } => {
                flow = Some(frame_at(&stack, relative_depth).map_or(Flow::BadDepth, Flow::BrOn));
            }
            Operator::BrTable { targets } => {
                let start = decoded.arms.len() as u32;
                let mut count = 0u32;
                let mut bad_depth = false;
                for target in targets.targets() {
                    let depth = target.map_err(bad)?;
                    match frame_at(&stack, depth) {
                        Some(frame) => decoded.arms.push(frame),
                        None => {
                            decoded.arms.push(NONE);
                            bad_depth = true;
                        }
                    }
                    count += 1;
                }
                let default = frame_at(&stack, targets.default());
                if bad_depth || default.is_none() {
                    decoded.omissions.push(format!(
                        "A br_table at byte {offset} names a label past the open frames; those arms stay unresolved."
                    ));
                }
                flow = Some(Flow::BrTable {
                    arms: start,
                    count,
                    default: default.unwrap_or(NONE),
                });
            }
            Operator::Return => flow = Some(Flow::Return),
            Operator::Unreachable => flow = Some(Flow::Trap),
            Operator::ReturnCall { .. } => flow = Some(Flow::Out("tail call")),
            Operator::ReturnCallIndirect { .. } | Operator::ReturnCallRef { .. } => {
                flow = Some(Flow::Out("indirect tail call"));
            }
            Operator::Throw { tag_index } => {
                decoded.throws.push(Throw {
                    at: index,
                    scope: covering.last().map_or(NONE, |(scope, _)| *scope),
                    tag: Some(tag_index),
                    call: false,
                    what: "throw",
                });
                flow = Some(Flow::Throw);
            }
            Operator::ThrowRef => {
                decoded.throws.push(Throw {
                    at: index,
                    scope: covering.last().map_or(NONE, |(scope, _)| *scope),
                    tag: None,
                    call: false,
                    what: "throw_ref",
                });
                flow = Some(Flow::Throw);
            }
            Operator::Rethrow { relative_depth } => {
                // The exception is the one its catch caught, so a `catch t`
                // rethrows tag t. It starts outside that try, which no longer
                // covers its own catch bodies.
                let tag = frame_at(&stack, relative_depth)
                    .filter(|frame| decoded.frames[*frame as usize].kind == FrameKind::Try)
                    .and_then(|frame| {
                        scope_of(&decoded.scopes, decoded.frames[frame as usize].start)
                    })
                    .and_then(|scope| decoded.scopes[scope as usize].clauses.last())
                    .and_then(|clause| clause.tag);
                decoded.throws.push(Throw {
                    at: index,
                    scope: covering.last().map_or(NONE, |(scope, _)| *scope),
                    tag,
                    call: false,
                    what: "rethrow",
                });
                flow = Some(Flow::Throw);
            }
            Operator::Call { .. } | Operator::CallIndirect { .. } | Operator::CallRef { .. } => {
                if let Some((scope, _)) = covering.last() {
                    decoded.throws.push(Throw {
                        at: index,
                        scope: *scope,
                        tag: None,
                        call: true,
                        what: "call",
                    });
                }
            }
            Operator::Try { .. } => {
                decoded.frames.push(Frame {
                    kind: FrameKind::Try,
                    start: index,
                    end: NONE,
                    else_at: NONE,
                });
                stack.push(decoded.frames.len() as u32 - 1);
                let outer = covering.last().map_or(NONE, |(scope, _)| *scope);
                covering.push((decoded.scopes.len() as u32, stack.len() - 1));
                decoded.scopes.push(Scope {
                    start: index,
                    outer,
                    delegate: None,
                    clauses: Vec::new(),
                });
            }
            Operator::Catch { .. } | Operator::CatchAll => {
                let id = *stack
                    .last()
                    .ok_or_else(|| Error::protocol("WASM catch without a try"))?;
                let frame = &decoded.frames[id as usize];
                if frame.kind != FrameKind::Try {
                    return Err(Error::protocol("WASM catch does not match a try"));
                }
                let scope = scope_of(&decoded.scopes, frame.start).expect("a try opens a scope");
                if covering
                    .last()
                    .is_some_and(|(_, at)| *at == stack.len() - 1)
                {
                    covering.pop();
                }
                let tag = match op {
                    Operator::Catch { tag_index } => Some(tag_index),
                    _ => None,
                };
                decoded.scopes[scope as usize].clauses.push(Clause {
                    tag,
                    handler: index,
                    name: if tag.is_some() { "catch" } else { "catch_all" },
                });
                flow = Some(Flow::Catch(id));
            }
            Operator::Delegate { relative_depth } => {
                let id = stack
                    .pop()
                    .ok_or_else(|| Error::protocol("WASM delegate without a try"))?;
                decoded.frames[id as usize].end = index;
                if covering.last().is_some_and(|(_, at)| *at == stack.len()) {
                    covering.pop();
                }
                // The label counts from the frame around the try. An
                // exception goes on as if thrown just inside that frame: to
                // its own handlers when it is a try still in its body, else
                // to the scope covering it. The function's label is the caller.
                let target = stack.len().checked_sub(relative_depth as usize + 1);
                if target.is_none() {
                    decoded.omissions.push(format!(
                        "A delegate at byte {offset} names a label past the open frames; its exceptions are shown leaving the function."
                    ));
                }
                let to = target
                    .filter(|position| *position > 0)
                    .and_then(|position| covering.iter().rev().find(|(_, at)| *at <= position))
                    .map_or(NONE, |(scope, _)| *scope);
                if let Some(scope) = scope_of(&decoded.scopes, decoded.frames[id as usize].start) {
                    decoded.scopes[scope as usize].delegate = Some(to);
                }
            }
            Operator::TryTable { try_table } => {
                decoded.frames.push(Frame {
                    kind: FrameKind::Block,
                    start: index,
                    end: NONE,
                    else_at: NONE,
                });
                stack.push(decoded.frames.len() as u32 - 1);
                let mut clauses = Vec::with_capacity(try_table.catches.len());
                for catch in &try_table.catches {
                    let (tag, label, name) = match *catch {
                        wasmparser::Catch::One { tag, label } => (Some(tag), label, "catch"),
                        wasmparser::Catch::OneRef { tag, label } => (Some(tag), label, "catch_ref"),
                        wasmparser::Catch::All { label } => (None, label, "catch_all"),
                        wasmparser::Catch::AllRef { label } => (None, label, "catch_all_ref"),
                    };
                    // A catch clause names a label outside this try_table,
                    // relative to the frame around it.
                    let handler = match frame_at(&stack[..stack.len() - 1], label) {
                        Some(frame) => encode_frame(frame),
                        None => {
                            decoded.omissions.push(format!(
                                "A try_table catch at byte {offset} names a label past the open frames; that handler stays unresolved."
                            ));
                            NONE
                        }
                    };
                    clauses.push(Clause { tag, handler, name });
                }
                let outer = covering.last().map_or(NONE, |(scope, _)| *scope);
                covering.push((decoded.scopes.len() as u32, stack.len() - 1));
                decoded.scopes.push(Scope {
                    start: index,
                    outer,
                    delegate: None,
                    clauses,
                });
            }
            _ => {}
        }
        if let Some(flow) = flow {
            decoded.flows.push((index, flow));
        }
    }
    reader.finish().map_err(bad)?;
    if !ended_function || !stack.is_empty() {
        return Err(Error::protocol(
            "WASM function control structure is unterminated",
        ));
    }
    Ok(decoded)
}

/// Exception handlers of a try_table name a frame, not an instruction; the
/// target is resolved once every frame has closed. The top bit marks them.
const FRAME_REF: u32 = 1 << 31;
fn encode_frame(frame: u32) -> u32 {
    frame | FRAME_REF
}

pub(super) fn frame_target(frames: &[Frame], frame: u32) -> Option<u32> {
    let frame = &frames[frame as usize];
    let target = if frame.kind == FrameKind::Loop {
        frame.start
    } else {
        frame.end
    };
    (target != NONE).then_some(target)
}

/// The instruction a clause's handler starts at. A try's handler is the
/// instruction after its catch; a try_table's is a frame's target, known once
/// frames have closed.
pub(super) fn clause_target(decoded: &Decoded, clause: &Clause) -> Option<u32> {
    if clause.handler == NONE {
        None
    } else if clause.handler & FRAME_REF != 0 {
        frame_target(&decoded.frames, clause.handler & !FRAME_REF)
    } else {
        ((clause.handler as usize) + 1 < decoded.offsets.len()).then_some(clause.handler + 1)
    }
}

/// The scope a `try` or `try_table` at instruction `start` opened.
pub(super) fn scope_of(scopes: &[Scope], start: u32) -> Option<u32> {
    scopes
        .binary_search_by_key(&start, |scope| scope.start)
        .ok()
        .map(|position| position as u32)
}

/// Where one throw site's exception can go: `clause(scope, clause)` for every
/// clause that may catch it, innermost first. True when one of them certainly
/// catches it; false when it may also leave the function.
pub(super) fn raise(decoded: &Decoded, site: &Throw, mut clause: impl FnMut(&Clause)) -> bool {
    let mut scope = site.scope;
    while scope != NONE {
        let current = &decoded.scopes[scope as usize];
        if let Some(to) = current.delegate {
            scope = to;
            continue;
        }
        for candidate in &current.clauses {
            match (candidate.tag, site.tag) {
                (None, _) => {
                    clause(candidate);
                    return true;
                }
                (Some(caught), Some(thrown)) if caught == thrown => {
                    clause(candidate);
                    return true;
                }
                // Only imported tags can alias: each defined tag is its own.
                (Some(caught), Some(thrown))
                    if caught >= decoded.imported_tags || thrown >= decoded.imported_tags => {}
                _ => clause(candidate),
            }
        }
        scope = current.outer;
    }
    false
}
