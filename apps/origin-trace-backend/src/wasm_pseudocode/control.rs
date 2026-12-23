//! Structured control: frames opened, continued and closed with their labels
//! and result slots, branch text, and `br_table` written as a switch of cases.
use super::{
    Closed, Effects, Expr, Fold, LABEL_OUT_OF_RANGE, Lifter, LineKind, MAX_CASE_TEXT, bad,
    text::joined,
};
use crate::{
    count_text::plural,
    error::{Error, Result},
    wasm,
    wasm_stack::Kind,
};
use std::{collections::HashMap, fmt::Write as _};
use wasmparser::{BlockType, Operator};

impl<'m> Lifter<'m> {
    pub(super) fn label_name(&mut self, frame: usize) -> String {
        let label = self.control[frame].state.label;
        self.targeted[label as usize] = true;
        format!("L{label}")
    }
    fn slots(&mut self, frame: usize) -> Vec<String> {
        let wanted = self.control[frame].branch_arity() as usize;
        while self.control[frame].state.slots.len() < wanted {
            let name = self.temp();
            self.control[frame].state.slots.push(name);
        }
        self.control[frame].state.slots.clone()
    }
    /// The temporaries a frame's results reach its end in: a loop's own
    /// result slots, any other frame's branch slots.
    fn result_slots(&mut self, frame: usize) -> Vec<String> {
        if self.control[frame].kind != Kind::Loop {
            return self.slots(frame);
        }
        let wanted = self.control[frame].results as usize;
        while self.control[frame].state.result_slots.len() < wanted {
            let name = self.temp();
            self.control[frame].state.result_slots.push(name);
        }
        self.control[frame].state.result_slots.clone()
    }
    /// The text of a branch to `frame` carrying `values`, taken when `cond`
    /// holds if there is one. A branch to the function's frame is a return.
    pub(super) fn branch_text(
        &mut self,
        keyword: &str,
        frame: usize,
        values: &[Expr],
        cond: Option<&str>,
    ) -> String {
        if self.control[frame].kind == Kind::Function {
            let back = if values.is_empty() {
                "return".to_owned()
            } else {
                format!("return {}", joined(values))
            };
            return match cond {
                Some(cond) => format!("if ({cond}) {back}"),
                None => back,
            };
        }
        let label = self.label_name(frame);
        let slots = self.slots(frame);
        let mut text = format!("{keyword} {label}");
        if let Some(cond) = cond {
            let _ = write!(text, " ({cond})");
        }
        if !values.is_empty() {
            text.push_str(" with ");
            let pairs: Vec<String> = slots
                .iter()
                .zip(values)
                .map(|(slot, value)| format!("{slot} = {}", value.text))
                .collect();
            text.push_str(&pairs.join(", "));
        }
        text
    }
    pub(super) fn target(&self, depth: u32) -> Option<usize> {
        self.control.target(depth)
    }
    /// Values reaching a frame's end by falling through are assigned to its
    /// result slots, as a branch out of it would.
    fn assign_slots(&mut self, frame: usize, values: Vec<Expr>) {
        let slots = self.result_slots(frame);
        let extra = values.len().saturating_sub(slots.len());
        let mut values = values.into_iter();
        // More values than slots means an unknown effect upset the stack
        // shape; the extras are still evaluated, never dropped.
        for value in values.by_ref().take(extra) {
            if !value.instrs.is_empty() || !value.stable {
                self.spill_value(value);
            }
        }
        for (slot, value) in slots.into_iter().zip(values) {
            if value.text == slot && value.instrs.is_empty() {
                continue;
            }
            let text = format!("{slot} = {}", value.text);
            let effects = value.effects;
            let calls = value.calls.clone();
            self.spill_before(effects);
            self.push_line(LineKind::Statement, text, value.instrs, &calls);
        }
    }

    pub(super) fn open(
        &mut self,
        kind: Kind,
        block_type: BlockType,
        index: u32,
        cond: Option<Expr>,
        extra: String,
    ) -> Result<()> {
        let Some((params, results)) = self.module.block_arity(block_type) else {
            return Err(Error::protocol(
                "WASM block type names a type this module does not declare",
            ));
        };
        if self.stack.len() < self.base() + params as usize {
            self.unknown_operands += params;
            for _ in 0..params {
                self.stack.push(Expr::unknown());
            }
        }
        // Code inside a frame runs after everything pending outside it, so
        // nothing non-constant crosses the boundary unassigned. The condition
        // of an if was evaluated last, so its line follows these.
        self.spill_all();
        let mut values = self.stack.split_off(self.stack.len() - params as usize);
        // An else or catch arm starts from the same parameters, so they are
        // temporaries even when constant.
        if matches!(kind, Kind::If | Kind::Try) {
            for value in values.iter_mut() {
                if !value.instrs.is_empty() {
                    let taken = std::mem::take(value);
                    *value = self.spill_line(taken);
                }
            }
        }
        let label = self.targeted.len() as u32;
        self.targeted.push(false);
        let mut owned = Vec::new();
        let mut text = match kind {
            Kind::If => {
                let cond = cond.expect("an if condition");
                owned.extend(cond.instrs);
                format!("if ({})", cond.text)
            }
            Kind::Loop => "loop".to_owned(),
            Kind::Try => "try".to_owned(),
            Kind::TryTable => "try_table".to_owned(),
            _ => "block".to_owned(),
        };
        let at = text.len();
        let mut slots = Vec::new();
        let mut inner = values.clone();
        if kind == Kind::Loop && params > 0 {
            // A loop's parameters are what a branch back assigns.
            let mut pairs = Vec::new();
            inner.clear();
            for value in &values {
                let slot = self.temp();
                pairs.push(format!("{slot} = {}", value.text));
                inner.push(Expr::temp(slot.clone()));
                slots.push(slot);
            }
            let _ = write!(text, " with {}", pairs.join(", "));
            for value in &values {
                owned.extend(value.instrs.iter().copied());
            }
            values.clear();
        }
        text.push_str(&extra);
        text.push_str(" {");
        owned.push(index);
        let line = self.push_line(LineKind::Open, text, owned, &[]);
        self.lines[line].label = Some((label, at));
        let height = self.stack.len();
        self.control.push(
            kind,
            (params, results),
            height,
            Fold {
                arm_params: values
                    .iter()
                    .map(|value| Expr::temp(value.text.clone()))
                    .collect(),
                label,
                slots,
                catching: kind == Kind::Try,
                open_line: line,
                open_offset: self.starts[index as usize],
                ..Fold::default()
            },
        );
        if kind == Kind::Try {
            self.catching += 1;
        }
        self.max_depth = self.max_depth.max(self.control.len() as u32 - 1);
        self.stack.extend(inner);
        Ok(())
    }

    /// The `else`, `catch` and `catch_all` of the innermost frame.
    pub(super) fn middle(&mut self, kind: Kind, index: u32, text: String, pushes: u32) {
        let frame = self.control.len() - 1;
        if !self.control[frame].state.unreachable {
            let results = self.control[frame].results;
            let values = self.pop_n(results);
            self.assign_slots(frame, values);
            self.flush();
        }
        let base = self.base();
        self.stack.truncate(base);
        let params = self.control[frame].state.arm_params.clone();
        self.stack.extend(params);
        let outputs: Vec<String> = (0..pushes).map(|_| self.temp()).collect();
        let mut text = text;
        if !outputs.is_empty() {
            let _ = write!(text, " -> {}", outputs.join(", "));
        }
        text.push_str(" {");
        self.control.enter_arm(kind);
        let top = self.top();
        top.unreachable = false;
        top.dead = 0;
        // A catch arm runs after the throw it handles; a throw inside it
        // goes to an outer handler.
        let was_catching = std::mem::take(&mut top.catching);
        if was_catching {
            self.catching -= 1;
        }
        // The arm's opener reads at the frame's own depth.
        let line = self.push_line(LineKind::Middle, text, vec![index], &[]);
        self.lines[line].depth -= 1;
        for name in outputs {
            self.stack.push(Expr::temp(name));
        }
    }

    /// The `end` or `delegate` of the innermost frame.
    pub(super) fn close(&mut self, index: u32, suffix: String) {
        let frame = self.control.len() - 1;
        let kind = self.control[frame].kind;
        let opened = self.control[frame].opened;
        let results = self.control[frame].results;
        let mut carried = None;
        if !self.control[frame].state.unreachable {
            let values = self.pop_n(results);
            if kind == Kind::Function {
                self.flush();
                if !values.is_empty() {
                    let text = format!("return {}", joined(&values));
                    let mut effects = Effects::default();
                    let mut owned = Vec::new();
                    let mut calls = Vec::new();
                    for value in values {
                        effects = effects.union(value.effects);
                        owned.extend(value.instrs);
                        calls.extend(value.calls);
                    }
                    self.spill_before(effects);
                    self.push_line(LineKind::Statement, text, owned, &calls);
                }
            } else if kind == Kind::Block
                && !self.targeted[self.control[frame].state.label as usize]
            {
                // The only way out is falling through, so the result stays a
                // pending value instead of a temporary. A try_table's result
                // is assigned inside it instead: carried past its end, the
                // value would read as computed outside the protected region.
                self.flush();
                carried = Some(values);
            } else {
                self.assign_slots(frame, values);
                self.flush();
            }
        }
        let mut text = "}".to_owned();
        if kind == Kind::If && results > 0 {
            // No else arm: the false path passes the parameters through.
            let slots = self.slots(frame);
            let params = &self.control[frame].state.arm_params;
            let pairs: Vec<String> = slots
                .iter()
                .zip(params)
                .map(|(slot, value)| format!("{slot} = {}", value.text))
                .collect();
            let _ = write!(text, " else {{ {} }}", pairs.join(", "));
        }
        text.push_str(&suffix);
        let slots = if carried.is_none() && kind != Kind::Function {
            self.result_slots(frame)
        } else {
            Vec::new()
        };
        let closing = self.control.pop().expect("an open frame");
        if closing.state.catching {
            self.catching -= 1;
        }
        self.stack.truncate(closing.height());
        let line = self.push_line(LineKind::Close, text, vec![index], &[]);
        self.closed.push(Closed {
            open_line: closing.state.open_line,
            close_line: Some(line),
            depth: self.control.len() as u32,
            kind: opened,
            label: closing.state.label,
            byte_offset: closing.state.open_offset,
        });
        if kind == Kind::Function {
            self.ended = true;
            return;
        }
        match carried {
            Some(values) => self.stack.extend(values),
            None => {
                for slot in slots.into_iter().take(results as usize) {
                    self.stack.push(Expr::temp(slot));
                }
            }
        }
    }

    pub(super) fn unreachable_after(&mut self) {
        let base = self.base();
        self.stack.truncate(base);
        self.top().unreachable = true;
    }

    pub(super) fn br_table(&mut self, targets: &wasmparser::BrTable<'_>, index: u32) -> Result<()> {
        let default = targets.default();
        let Some(default_frame) = self.target(default) else {
            self.fallbacks[LABEL_OUT_OF_RANGE] += 1;
            let text = wasm::instruction(&Operator::BrTable {
                targets: targets.clone(),
            });
            self.flush();
            self.push_line(LineKind::Fallback, text, vec![index], &[]);
            return Ok(());
        };
        self.count("br_table");
        let selector = self.pop();
        let count = self.control[default_frame].branch_arity();
        let mut values = self.pop_n(count);
        for value in values.iter_mut() {
            let taken = std::mem::take(value);
            *value = self.spill_value(taken);
        }
        self.flush();
        // Cases are grouped by target in order of first appearance.
        let mut order: Vec<u32> = Vec::new();
        let mut cases: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
        for (case, depth) in targets.targets().enumerate() {
            let depth = depth.map_err(bad)?;
            let runs = cases.entry(depth).or_insert_with(|| {
                order.push(depth);
                Vec::new()
            });
            let case = case as u32;
            match runs.last_mut() {
                Some((_, stop)) if *stop + 1 == case => *stop = case,
                _ => runs.push((case, case)),
            }
        }
        let mut owned = selector.instrs.clone();
        for value in values.iter_mut() {
            owned.append(&mut value.instrs);
        }
        owned.push(index);
        let text = format!("switch ({}) {{", selector.text);
        self.spill_before(selector.effects);
        self.push_line(LineKind::Open, text, owned, &selector.calls);
        for depth in order {
            // One br_table can name tens of thousands of targets, so the line
            // and text budgets are checked per case line, not per instruction.
            if self.over_budget() {
                self.halted = true;
                return Ok(());
            }
            let runs = &cases[&depth];
            let mut label = String::new();
            for (shown, (start, stop)) in runs.iter().enumerate() {
                let piece = if start == stop {
                    start.to_string()
                } else {
                    format!("{start}-{stop}")
                };
                if label.len() + piece.len() + 2 > MAX_CASE_TEXT {
                    let more: u32 = runs[shown..].iter().map(|(a, b)| b - a + 1).sum();
                    let _ = write!(label, ", ... (+{})", plural(more, "case", "cases"));
                    break;
                }
                if !label.is_empty() {
                    label.push_str(", ");
                }
                label.push_str(&piece);
            }
            let (text, kind) = match self.target(depth) {
                Some(frame) => (
                    format!(
                        "case {label}: {}",
                        self.branch_text("br", frame, &values, None)
                    ),
                    LineKind::Case,
                ),
                None => {
                    // Counted as a fallback, so it is a fallback line.
                    self.fallbacks[LABEL_OUT_OF_RANGE] += 1;
                    (
                        format!("case {label}: label {depth} (out of range)"),
                        LineKind::Fallback,
                    )
                }
            };
            self.case_line(text, index, kind);
        }
        if self.over_budget() {
            self.halted = true;
            return Ok(());
        }
        let text = format!(
            "default: {}",
            self.branch_text("br", default_frame, &values, None)
        );
        self.case_line(text, index, LineKind::Case);
        let close = self.push_line(LineKind::Close, "}".into(), Vec::new(), &[]);
        self.lines[close].refs.push(index);
        Ok(())
    }
    fn case_line(&mut self, text: String, index: u32, kind: LineKind) {
        let line = self.push_line(kind, text, Vec::new(), &[]);
        self.lines[line].depth += 1;
        self.lines[line].refs.push(index);
    }
}
