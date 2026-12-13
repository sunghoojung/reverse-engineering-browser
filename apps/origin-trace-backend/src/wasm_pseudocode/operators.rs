//! Lifting one reachable instruction by its effect: calls, locals, globals and
//! constants by name, every other operator by its declared effect with infix
//! arithmetic where it reads as such, and the counted fallbacks for what the
//! lift does not model.
use super::{
    EXCEPTION_HANDLER, Effects, Expr, Fold, GC_BRANCH, LABEL_OUT_OF_RANGE, Lifter, LineKind,
    MAX_IMMEDIATE_TEXT, STACK_SWITCHING, THROWING, UNKNOWN_EFFECT, UNREACHABLE_CODE, immediates,
    local_bit,
    text::{clip, display_name, float32, float64, joined},
};
use crate::{
    error::{Error, Result},
    wasm,
    wasm_stack::{self, Callee, Clause, Effect, Kind},
};
use std::fmt::Write as _;
use wasmparser::{BlockType, Operator};

fn infix(suffix: &str, float: bool) -> Option<&'static str> {
    Some(match (suffix, float) {
        ("add", _) => "+",
        ("sub", _) => "-",
        ("mul", _) => "*",
        ("div", true) | ("div_s", false) => "/",
        ("div_u", false) => "/u",
        ("rem_s", false) => "%",
        ("rem_u", false) => "%u",
        ("and", false) => "&",
        ("or", false) => "|",
        ("xor", false) => "^",
        ("shl", false) => "<<",
        ("shr_s", false) => ">>",
        ("shr_u", false) => ">>>",
        ("eq", _) => "==",
        ("ne", _) => "!=",
        ("lt", true) | ("lt_s", false) => "<",
        ("lt_u", false) => "<u",
        ("gt", true) | ("gt_s", false) => ">",
        ("gt_u", false) => ">u",
        ("le", true) | ("le_s", false) => "<=",
        ("le_u", false) => "<=u",
        ("ge", true) | ("ge_s", false) => ">=",
        ("ge_u", false) => ">=u",
        _ => return None,
    })
}

/// Whether an operator without a memory argument can be reordered past
/// another effect: numeric and vector arithmetic that never traps.
pub(super) fn pure(mnemonic: &str) -> bool {
    let (prefix, suffix) = mnemonic.split_once('.').unwrap_or((mnemonic, ""));
    match prefix {
        "i32" | "i64" => {
            !matches!(suffix, "div_s" | "div_u" | "rem_s" | "rem_u")
                && !suffix.starts_with("trunc_f")
                && !suffix.starts_with("atomic")
        }
        "f32" | "f64" | "v128" | "i8x16" | "i16x8" | "i32x4" | "i64x2" | "f32x4" | "f64x2" => true,
        "ref" => matches!(suffix, "null" | "func" | "is_null" | "eq" | "i31"),
        _ => false,
    }
}

impl<'m> Lifter<'m> {
    fn fallback(&mut self, reason: usize, op: &Operator<'_>, index: u32) {
        self.fallbacks[reason] += 1;
        let text = wasm::instruction(op);
        self.push_line(LineKind::Fallback, text, vec![index], &[]);
    }
    /// An operator the lift does not fold, with its declared stack effect
    /// bound to temporaries on the line: `t9 = <instruction> (t7, t8)`.
    fn fallback_with_effect(
        &mut self,
        reason: usize,
        op: &Operator<'_>,
        index: u32,
        pops: u32,
        pushes: u32,
    ) {
        self.spill_all();
        let inputs = self.pop_n(pops);
        let outputs: Vec<String> = (0..pushes).map(|_| self.temp()).collect();
        let mut text = String::new();
        if !outputs.is_empty() {
            let _ = write!(text, "{} = ", outputs.join(", "));
        }
        text.push_str(&wasm::instruction(op));
        if !inputs.is_empty() {
            let _ = write!(text, " ({})", joined(&inputs));
        }
        self.fallbacks[reason] += 1;
        let mut owned = Vec::new();
        for input in inputs {
            owned.extend(input.instrs);
        }
        owned.push(index);
        self.push_line(LineKind::Fallback, text, owned, &[]);
        for name in outputs {
            self.stack.push(Expr::temp(name));
        }
    }

    pub(super) fn step(&mut self, op: &Operator<'_>, index: u32) -> Result<()> {
        if self.ended {
            return Err(Error::protocol(
                "WASM function has instructions after its end",
            ));
        }
        let run = self.run.take();
        let effect = wasm_stack::effect(op);
        if self
            .control
            .last()
            .is_some_and(|frame| frame.state.unreachable)
        {
            let dead = self.control.last().map_or(0, |frame| frame.state.dead);
            match effect {
                Effect::Open { .. } => {
                    self.fallback(UNREACHABLE_CODE, op, index);
                    self.top().dead += 1;
                    return Ok(());
                }
                Effect::End | Effect::Delegate { .. } if dead > 0 => {
                    self.top().dead -= 1;
                    self.fallback(UNREACHABLE_CODE, op, index);
                    return Ok(());
                }
                Effect::Else | Effect::Catch { .. } if dead > 0 => {
                    self.top().dead -= 1;
                    self.fallback(UNREACHABLE_CODE, op, index);
                    self.top().dead += 1;
                    return Ok(());
                }
                Effect::Else | Effect::Catch { .. } | Effect::End | Effect::Delegate { .. } => {}
                _ => {
                    self.fallback(UNREACHABLE_CODE, op, index);
                    return Ok(());
                }
            }
        }
        self.apply(effect, op, index, run)?;
        if effect.ends_path() {
            self.unreachable_after();
        }
        Ok(())
    }

    /// Lifts one reachable instruction by its effect.
    fn apply(
        &mut self,
        effect: Effect<'_>,
        op: &Operator<'_>,
        index: u32,
        run: Option<(usize, u32)>,
    ) -> Result<()> {
        match effect {
            Effect::Open {
                kind,
                block_type,
                catches,
            } => {
                // A run of plain openers (a dispatcher's) reads as one line.
                if kind == Kind::Block
                    && let Some((line, last)) = run
                    && block_type == BlockType::Empty
                    && last + 1 == index
                    && self.stack.len() == self.base()
                {
                    let label = self.targeted.len() as u32;
                    self.targeted.push(false);
                    let entry = &mut self.lines[line];
                    entry.owned.push(index);
                    let (first, count) = entry.run.unwrap_or((label - 1, 1));
                    entry.run = Some((first, count + 1));
                    let height = self.stack.len();
                    self.control.push(
                        Kind::Block,
                        (0, 0),
                        height,
                        Fold {
                            label,
                            open_line: line,
                            open_offset: self.starts[index as usize],
                            ..Fold::default()
                        },
                    );
                    self.max_depth = self.max_depth.max(self.control.len() as u32 - 1);
                    self.count("block");
                    self.run = Some((line, index));
                    return Ok(());
                }
                self.count(kind.name());
                let cond = (kind == Kind::If).then(|| self.pop());
                // Catch clauses name labels outside this frame and deliver
                // values the lift does not assign, so the opener is counted.
                let mut clauses = Vec::new();
                for catch in catches {
                    let clause = Clause::of(catch, self.module, &self.control);
                    let what = match (clause.tag, clause.with_ref) {
                        (Some(tag), false) => format!("catch tag {tag}"),
                        (Some(tag), true) => format!("catch_ref tag {tag}"),
                        (None, false) => "catch_all".to_owned(),
                        (None, true) => "catch_all_ref".to_owned(),
                    };
                    let target = match clause.target {
                        Some(frame) if self.control[frame].kind == Kind::Function => {
                            "return".to_owned()
                        }
                        Some(frame) => self.label_name(frame),
                        None => format!("label {} (out of range)", clause.label),
                    };
                    clauses.push(format!("{what} -> {target}"));
                }
                let extra = if clauses.is_empty() {
                    String::new()
                } else {
                    format!(" {}", clauses.join(", "))
                };
                self.open(kind, block_type, index, cond, extra)?;
                if kind == Kind::Block && block_type == BlockType::Empty {
                    self.run = Some((self.lines.len() - 1, index));
                }
                if !catches.is_empty() {
                    self.top().catching = true;
                    self.catching += 1;
                    self.fallbacks[EXCEPTION_HANDLER] += 1;
                    let line = self.control.last().map_or(0, |frame| frame.state.open_line);
                    self.lines[line].kind = LineKind::Fallback;
                }
            }
            Effect::Else => {
                if !self.control.accepts(&effect) {
                    return Err(Error::protocol("WASM else does not match an if"));
                }
                self.count("else");
                self.middle(Kind::Else, index, "} else".to_owned(), 0);
            }
            Effect::Catch { tag } => {
                if !self.control.accepts(&effect) {
                    return Err(Error::protocol("WASM catch does not match a try"));
                }
                match tag {
                    Some(tag) => {
                        let pushes = self.module.tag_params(tag).unwrap_or(0);
                        self.middle(Kind::Catch, index, format!("}} catch tag {tag}"), pushes);
                    }
                    None => self.middle(Kind::Catch, index, "} catch_all".to_owned(), 0),
                }
            }
            Effect::End => self.close(index, String::new()),
            Effect::Delegate { depth } => {
                if !self.control.accepts(&effect) {
                    return Err(Error::protocol("WASM delegate does not match a try"));
                }
                let suffix = match self.control.delegate_target(depth) {
                    Some(frame) if self.control[frame].kind == Kind::Function => {
                        " delegate caller".to_owned()
                    }
                    Some(frame) => format!(" delegate {}", self.label_name(frame)),
                    None => format!(" delegate label {depth} (out of range)"),
                };
                self.close(index, suffix);
            }
            Effect::Branch {
                depth,
                conditional: false,
            } => {
                let Some(frame) = self.target(depth) else {
                    self.fallback(LABEL_OUT_OF_RANGE, op, index);
                    return Ok(());
                };
                let values = self.pop_n(self.control[frame].branch_arity());
                self.flush();
                let text = self.branch_text("br", frame, &values, None);
                self.statement(LineKind::Statement, text, values, index, Effects::default());
            }
            Effect::Branch {
                depth,
                conditional: true,
            } => {
                let Some(frame) = self.target(depth) else {
                    self.fallback(LABEL_OUT_OF_RANGE, op, index);
                    return Ok(());
                };
                let cond = self.pop();
                let count = self.control[frame].branch_arity() as usize;
                // Everything pending ran before the branch whether or not it
                // is taken, so a value with an effect (a call, a load, a
                // global, a local write) is assigned first, deepest first.
                // The carried values stay on the stack when the branch is not
                // taken, so they are read twice and become temporaries too.
                // A pure pending value can wait: on the taken path it is
                // discarded unobserved.
                // The condition was evaluated last, so what conflicts with it
                // is assigned too.
                let carried_from = self.stack.len().saturating_sub(count).max(self.base());
                self.spill_forced(cond.effects, |position, entry| {
                    position >= carried_from || entry.effects.impure || entry.effects.writes != 0
                });
                let mut values = self.pop_n(count as u32);
                let text = self.branch_text("br_if", frame, &values, Some(&cond.text));
                let constants: Vec<Expr> = values
                    .iter_mut()
                    .map(|value| Expr {
                        instrs: std::mem::take(&mut value.instrs),
                        ..Default::default()
                    })
                    .collect();
                let mut inputs = vec![cond];
                inputs.extend(constants);
                self.statement(LineKind::Statement, text, inputs, index, Effects::default());
                self.stack.extend(values);
            }
            Effect::BrTable(targets) => self.br_table(targets, index)?,
            Effect::Return => {
                let results = self.control[0].results;
                let values = self.pop_n(results);
                self.flush();
                let text = if values.is_empty() {
                    "return".to_owned()
                } else {
                    format!("return {}", joined(&values))
                };
                self.statement(LineKind::Statement, text, values, index, Effects::default());
            }
            Effect::Unreachable => {
                self.flush();
                self.statement(
                    LineKind::Statement,
                    "unreachable".into(),
                    Vec::new(),
                    index,
                    Effects::default(),
                );
            }
            Effect::Call { callee, tail } => self.call(op, callee, tail, index),
            Effect::Throw { tag: Some(tag) } => {
                let pops = self.module.tag_params(tag).unwrap_or(0);
                let args = self.pop_n(pops);
                self.flush();
                let text = format!("throw tag {tag}({})", joined(&args));
                let impure = THROWING;
                self.statement(LineKind::Statement, text, args, index, impure);
            }
            Effect::Throw { tag: None } => {
                let value = self.pop();
                self.flush();
                let text = format!("throw_ref({})", value.text);
                self.statement(LineKind::Statement, text, vec![value], index, THROWING);
            }
            Effect::Rethrow { depth } => {
                self.flush();
                let text = match self.target(depth) {
                    Some(frame) => format!("rethrow {}", self.label_name(frame)),
                    None => format!("rethrow label {depth} (out of range)"),
                };
                self.statement(LineKind::Statement, text, Vec::new(), index, THROWING);
            }
            Effect::BrOn { depth, test } => {
                let target = self.target(depth);
                if let Some(frame) = target {
                    self.label_name(frame);
                }
                match target.and_then(|frame| test.arity(self.control[frame].branch_arity())) {
                    Some((pops, pushes)) => {
                        self.fallback_with_effect(GC_BRANCH, op, index, pops, pushes)
                    }
                    None => {
                        self.fallback_unknown(op, index);
                    }
                }
            }
            Effect::Switching => match wasm_stack::plain_arity(op, self.module) {
                Some((pops, pushes)) => {
                    self.fallback_with_effect(STACK_SWITCHING, op, index, pops, pushes)
                }
                None => {
                    self.fallback_unknown(op, index);
                }
            },
            Effect::Plain => self.plain(op, index),
        }
        Ok(())
    }

    /// A call folds its arguments, then its callee operand for an indirect
    /// or reference call, into one expression.
    fn call(&mut self, op: &Operator<'_>, callee: Callee, tail: bool, index: u32) {
        let Some((params, pushes)) = self.module.call_arity(callee) else {
            self.fallback_unknown(op, index);
            return;
        };
        let impure = THROWING;
        let call = match callee {
            Callee::Function(function) => {
                let args = self.pop_n(params);
                let (name, _) = display_name(self.names, function);
                let mut call = self.combine(args, index, impure, false, |values| {
                    format!("{name}({})", joined(values))
                });
                call.calls.push(function);
                call
            }
            Callee::Indirect { type_index, table } => {
                let callee = self.pop();
                let mut args = self.pop_n(params);
                args.push(callee);
                self.combine(args, index, impure, false, |values| {
                    let (callee, args) = values.split_last().expect("a callee");
                    if args.is_empty() {
                        format!(
                            "call_indirect(index {}, type {type_index}, table {table})",
                            callee.text
                        )
                    } else {
                        format!(
                            "call_indirect({}; index {}, type {type_index}, table {table})",
                            joined(args),
                            callee.text
                        )
                    }
                })
            }
            Callee::Ref { type_index } => {
                let callee = self.pop();
                let mut args = self.pop_n(params);
                args.push(callee);
                self.combine(args, index, impure, false, |values| {
                    let (callee, args) = values.split_last().expect("a callee");
                    if args.is_empty() {
                        format!("call_ref(ref {}, type {type_index})", callee.text)
                    } else {
                        format!(
                            "call_ref({}; ref {}, type {type_index})",
                            joined(args),
                            callee.text
                        )
                    }
                })
            }
        };
        self.push_call(call, pushes, tail);
    }

    /// An operator with no control effect: locals, globals, constants and
    /// `select` fold by name, everything else by its declared effect.
    fn plain(&mut self, op: &Operator<'_>, index: u32) {
        match op {
            Operator::Nop => {
                self.push_line(LineKind::Statement, "nop".into(), vec![index], &[]);
            }
            Operator::Drop => {
                let value = self.pop();
                let text = format!("drop({})", value.text);
                self.statement(
                    LineKind::Statement,
                    text,
                    vec![value],
                    index,
                    Effects::default(),
                );
            }
            Operator::LocalGet { local_index } => {
                self.stack.push(Expr {
                    text: self.local(*local_index),
                    instrs: vec![index],
                    effects: Effects {
                        reads: local_bit(*local_index),
                        ..Default::default()
                    },
                    ..Default::default()
                });
            }
            Operator::LocalSet { local_index } => {
                let value = self.pop();
                let text = format!("{} = {}", self.local(*local_index), value.text);
                let writes = Effects {
                    writes: local_bit(*local_index),
                    ..Default::default()
                };
                self.statement(LineKind::Statement, text, vec![value], index, writes);
            }
            Operator::LocalTee { local_index } => {
                let value = self.pop();
                let name = self.local(*local_index);
                let writes = Effects {
                    writes: local_bit(*local_index),
                    ..Default::default()
                };
                let folded = self.combine(vec![value], index, writes, true, |values| {
                    format!("{name} = {}", values[0].text)
                });
                self.stack.push(folded);
            }
            Operator::GlobalGet { global_index } => {
                self.stack.push(Expr {
                    text: format!("g{global_index}"),
                    instrs: vec![index],
                    effects: Effects {
                        impure: true,
                        ..Default::default()
                    },
                    ..Default::default()
                });
            }
            Operator::GlobalSet { global_index } => {
                let value = self.pop();
                let text = format!("g{global_index} = {}", value.text);
                let effects = Effects {
                    impure: true,
                    ..Default::default()
                };
                self.statement(LineKind::Statement, text, vec![value], index, effects);
            }
            Operator::I32Const { value } => {
                self.stack.push(Expr::constant(value.to_string(), index));
            }
            Operator::I64Const { value } => {
                self.stack.push(Expr::constant(format!("{value}L"), index));
            }
            Operator::F32Const { value } => {
                self.stack
                    .push(Expr::constant(float32(value.bits()), index));
            }
            Operator::F64Const { value } => {
                self.stack
                    .push(Expr::constant(float64(value.bits()), index));
            }
            Operator::V128Const { value } => {
                let hex: String = value
                    .bytes()
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                self.stack
                    .push(Expr::constant(format!("v128(0x{hex})"), index));
            }
            Operator::RefNull { hty } => {
                let text = wasmparser::RefType::new(true, *hty).map_or_else(
                    || format!("ref.null({hty:?})"),
                    |ty| format!("ref.null({ty})"),
                );
                self.stack.push(Expr::constant(text, index));
            }
            Operator::Select | Operator::TypedSelect { .. } => {
                let cond = self.pop();
                let second = self.pop();
                let first = self.pop();
                let folded = self.combine(
                    vec![first, second, cond],
                    index,
                    Effects::default(),
                    false,
                    |values| {
                        format!(
                            "select({}, {}, {})",
                            values[0].text, values[1].text, values[2].text
                        )
                    },
                );
                self.stack.push(folded);
            }
            _ => self.generic(op, index),
        }
    }

    /// A call's result: a pending value, a statement, temporaries for several
    /// results, or the return of a tail call.
    fn push_call(&mut self, call: Expr, pushes: u32, tail: bool) {
        if tail {
            // A tail call replaces this function's frame before the callee
            // runs, so no handler of this function catches what it throws,
            // even inside a try body or a try_table. It reads as
            // `return_call`, never as a `return` of a call the braces guard.
            self.flush();
            let text = format!("return_call {}", call.text);
            let calls = call.calls.clone();
            self.spill_before(call.effects);
            self.push_line(LineKind::Statement, text, call.instrs, &calls);
            return;
        }
        match pushes {
            0 => {
                let calls = call.calls.clone();
                self.spill_before(call.effects);
                self.push_line(LineKind::Statement, call.text, call.instrs, &calls);
            }
            1 => self.stack.push(call),
            _ => self.push_results(call, pushes),
        }
    }
    /// Several results are named on one line: `t4, t5 = f(x)`.
    fn push_results(&mut self, value: Expr, pushes: u32) {
        let outputs: Vec<String> = (0..pushes).map(|_| self.temp()).collect();
        let text = format!("{} = {}", outputs.join(", "), value.text);
        let calls = value.calls.clone();
        self.spill_before(value.effects);
        self.push_line(LineKind::Statement, text, value.instrs, &calls);
        for name in outputs {
            self.stack.push(Expr::temp(name));
        }
    }
    /// An operator with no declared effect leaves its frame's stack shape
    /// unknown: what was pending is assigned first, and later pops read `?`.
    fn fallback_unknown(&mut self, op: &Operator<'_>, index: u32) {
        let offset = self.starts[index as usize];
        self.flush();
        self.fallback(UNKNOWN_EFFECT, op, index);
        let message = format!(
            "The stack effect at byte {offset} is unknown; later operands of its frame may read ?."
        );
        if self.omissions.len() < 8 && !self.omissions.contains(&message) {
            self.omissions.push(message);
        }
    }

    /// Every other operator folds by its declared effect: infix arithmetic,
    /// typed loads and stores with their offset and alignment, and calls of
    /// the mnemonic for the rest.
    fn generic(&mut self, op: &Operator<'_>, index: u32) {
        let Some((pops, pushes)) = wasm_stack::plain_arity(op, self.module) else {
            self.fallback_unknown(op, index);
            return;
        };
        let mnemonic = wasm::mnemonic(op);
        let mut fields = Vec::new();
        let memarg = immediates(op, &mut fields);
        let mut suffix = String::new();
        if let Some(memarg) = memarg {
            if memarg.offset != 0 {
                let _ = write!(suffix, ", offset {}", memarg.offset);
            }
            if memarg.align != memarg.max_align {
                let _ = write!(suffix, ", align {}", 1u64 << memarg.align.min(63));
            }
            if memarg.memory != 0 {
                let _ = write!(suffix, ", memory {}", memarg.memory);
            }
        }
        for (name, mut value) in fields {
            if matches!(
                name,
                "mem" | "dst_mem" | "src_mem" | "table" | "dst_table" | "src_table"
            ) && value == "0"
            {
                continue;
            }
            clip(&mut value, MAX_IMMEDIATE_TEXT);
            let _ = write!(suffix, ", {name}: {value}");
        }
        let effects = Effects {
            impure: memarg.is_some() || !pure(&mnemonic),
            ..Default::default()
        };
        let args = self.pop_n(pops);
        let (prefix, operation) = mnemonic.split_once('.').unwrap_or((&mnemonic, ""));
        let numeric = matches!(prefix, "i32" | "i64" | "f32" | "f64");
        let float = prefix.starts_with('f');
        if numeric
            && memarg.is_none()
            && pops == 2
            && pushes == 1
            && let Some(symbol) = infix(operation, float)
        {
            let folded = self.combine(args, index, effects, true, |values| {
                format!("{} {symbol} {}", values[0].operand(), values[1].operand())
            });
            self.stack.push(folded);
            return;
        }
        if numeric && operation == "eqz" && pops == 1 {
            let zero = if prefix == "i64" { "0L" } else { "0" };
            let folded = self.combine(args, index, effects, true, |values| {
                format!("{} == {zero}", values[0].operand())
            });
            self.stack.push(folded);
            return;
        }
        if memarg.is_some() && pops == 2 && pushes == 0 {
            // A store reads as an assignment to the typed location.
            let stored = self.combine(args, index, effects, false, |values| {
                format!(
                    "{}({}{suffix}) = {}",
                    mnemonic, values[0].text, values[1].text
                )
            });
            let calls = stored.calls.clone();
            self.spill_before(stored.effects);
            self.push_line(LineKind::Statement, stored.text, stored.instrs, &calls);
            return;
        }
        let folded = self.combine(args, index, effects, false, |values| {
            let mut text = format!("{mnemonic}({}", joined(values));
            let rest = if values.is_empty() {
                suffix.trim_start_matches(", ")
            } else {
                suffix.as_str()
            };
            text.push_str(rest);
            text.push(')');
            text
        });
        match pushes {
            0 => {
                let calls = folded.calls.clone();
                self.spill_before(folded.effects);
                self.push_line(LineKind::Statement, folded.text, folded.instrs, &calls);
            }
            1 => self.stack.push(folded),
            _ => self.push_results(folded, pushes),
        }
    }
}
