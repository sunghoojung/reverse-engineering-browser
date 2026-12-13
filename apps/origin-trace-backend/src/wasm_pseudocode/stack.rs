//! The lift's pending values and lines: temporaries, the spills that keep
//! effects in order before a line is emitted, statements, folding operands into
//! one expression, and the finished lift.
use super::{
    BUDGET, Closed, Effects, Expr, Fold, Lift, Lifter, Line, LineKind, MAX_EXPR_DEPTH,
    MAX_EXPR_TEXT, MAX_LINE_TEXT, Names, text::clip,
};
use crate::wasm_stack::{Control, ModuleTypes};
use std::collections::BTreeMap;

impl<'m> Lifter<'m> {
    pub(super) fn new(
        module: &'m ModuleTypes,
        names: &'m Names,
        type_index: u32,
        params: u32,
    ) -> Self {
        let results = module
            .func_type(type_index)
            .map_or(0, |ty| ty.results().len() as u32);
        Lifter {
            module,
            names,
            params,
            starts: Vec::new(),
            ends: Vec::new(),
            lines: Vec::new(),
            stack: Vec::new(),
            control: Control::new(results, Fold::default()),
            targeted: vec![false],
            next_temp: 0,
            fallbacks: [0; 6],
            spills: 0,
            unknown_operands: 0,
            clipped_lines: 0,
            text_bytes: 0,
            closed: Vec::new(),
            calls: Vec::new(),
            counts: BTreeMap::new(),
            max_depth: 0,
            omissions: Vec::new(),
            run: None,
            ended: false,
            work: 0,
            catching: 0,
            budget: BUDGET,
            halted: false,
        }
    }

    pub(super) fn local(&self, index: u32) -> String {
        if index < self.params {
            format!("p{index}")
        } else {
            format!("l{index}")
        }
    }
    pub(super) fn temp(&mut self) -> String {
        let name = format!("t{}", self.next_temp);
        self.next_temp += 1;
        name
    }
    pub(super) fn top(&mut self) -> &mut Fold {
        &mut self.control.last_mut().expect("an open frame").state
    }
    pub(super) fn base(&self) -> usize {
        self.control.base()
    }
    fn depth(&self) -> u32 {
        self.control.len() as u32 + self.control.last().map_or(0, |frame| frame.state.dead)
    }

    pub(super) fn push_line(
        &mut self,
        kind: LineKind,
        mut text: String,
        owned: Vec<u32>,
        calls: &[u32],
    ) -> usize {
        if clip(&mut text, MAX_LINE_TEXT) {
            self.clipped_lines += 1;
        }
        self.text_bytes += text.len() + 1;
        let index = self.lines.len();
        for &function in calls {
            self.calls.push((index as u32, function));
        }
        self.lines.push(Line {
            depth: self.depth(),
            kind,
            text,
            owned,
            refs: Vec::new(),
            span: None,
            label: None,
            run: None,
        });
        self.run = None;
        index
    }

    /// Assigns every pending value that must be evaluated before `effects`
    /// to a temporary, deepest first. A value must go first when it conflicts
    /// with `effects` or with a value above it that must go first.
    pub(super) fn spill_before(&mut self, effects: Effects) {
        self.spill_forced(effects, |_, _| false);
    }
    /// `spill_before`, also assigning every value `forced` selects. Marking
    /// runs from the top down and adds each marked value's effects, so a
    /// value below a forced one that conflicts with it (a read of a local the
    /// forced value writes) is assigned first too. Assigning a forced value
    /// alone would move it ahead of such a value and change what it reads.
    pub(super) fn spill_forced(&mut self, effects: Effects, forced: impl Fn(usize, &Expr) -> bool) {
        let base = self.base();
        self.work += (self.stack.len() - base) as u64;
        let mut must = vec![false; self.stack.len() - base];
        let mut pending = effects;
        for position in (base..self.stack.len()).rev() {
            let entry = &self.stack[position];
            if !entry.stable
                && (forced(position, entry) || entry.effects.conflicts(pending, self.catching > 0))
            {
                must[position - base] = true;
                pending = pending.union(entry.effects);
            }
        }
        for position in base..self.stack.len() {
            if must[position - base] {
                let entry = std::mem::take(&mut self.stack[position]);
                self.stack[position] = self.spill_line(entry);
            }
        }
    }
    /// Assigns every non-constant pending value of this frame to a temporary.
    pub(super) fn spill_all(&mut self) {
        self.work += (self.stack.len() - self.base()) as u64;
        for position in self.base()..self.stack.len() {
            if !self.stack[position].stable {
                let entry = std::mem::take(&mut self.stack[position]);
                self.stack[position] = self.spill_line(entry);
            }
        }
    }
    /// One value as `tN = value`; the caller has ordered it.
    pub(super) fn spill_line(&mut self, entry: Expr) -> Expr {
        let name = self.temp();
        self.spills += 1;
        let text = format!("{name} = {}", entry.text);
        self.push_line(LineKind::Statement, text, entry.instrs, &entry.calls);
        Expr::temp(name)
    }
    /// A value consumed out of order of the stack (an operand that is too
    /// deep, a branch value read twice) becomes a temporary after whatever it
    /// must follow.
    pub(super) fn spill_value(&mut self, entry: Expr) -> Expr {
        if entry.stable {
            return entry;
        }
        self.spill_before(entry.effects);
        self.spill_line(entry)
    }
    /// Values a transfer discards are still evaluated: each pending value of
    /// the frame with instructions becomes its own line.
    pub(super) fn flush(&mut self) {
        let base = self.base();
        self.work += (self.stack.len() - base) as u64;
        let pending = self.stack.split_off(base);
        for entry in pending {
            if !entry.instrs.is_empty() || !entry.stable {
                self.spill_line(entry);
            }
        }
    }

    pub(super) fn pop(&mut self) -> Expr {
        if self.stack.len() > self.base() {
            self.stack.pop().expect("a pending value")
        } else {
            self.unknown_operands += 1;
            Expr::unknown()
        }
    }
    pub(super) fn pop_n(&mut self, count: u32) -> Vec<Expr> {
        let mut values: Vec<Expr> = (0..count).map(|_| self.pop()).collect();
        values.reverse();
        values
    }

    /// Emits a statement after every pending value it must follow.
    pub(super) fn statement(
        &mut self,
        kind: LineKind,
        text: String,
        values: Vec<Expr>,
        own: u32,
        extra: Effects,
    ) -> usize {
        let mut effects = extra;
        let mut owned = Vec::new();
        let mut calls = Vec::new();
        for value in values {
            effects = effects.union(value.effects);
            owned.extend(value.instrs);
            calls.extend(value.calls);
        }
        owned.push(own);
        self.spill_before(effects);
        self.push_line(kind, text, owned, &calls)
    }

    /// Folds `children` into one value, assigning operands to temporaries
    /// first when the result would be too deep or too long to read.
    pub(super) fn combine(
        &mut self,
        mut children: Vec<Expr>,
        own: u32,
        effects: Effects,
        infix: bool,
        render: impl Fn(&[Expr]) -> String,
    ) -> Expr {
        let deep = children
            .iter()
            .any(|child| child.depth + 1 > MAX_EXPR_DEPTH);
        let long = children
            .iter()
            .map(|child| child.text.len() + 2)
            .sum::<usize>()
            > MAX_EXPR_TEXT;
        if deep || long {
            for child in children.iter_mut() {
                if !child.stable {
                    let taken = std::mem::take(child);
                    *child = self.spill_value(taken);
                }
            }
        }
        let text = render(&children);
        let mut value = Expr {
            text,
            infix,
            depth: children.iter().map(|child| child.depth).max().unwrap_or(0) + 1,
            effects,
            ..Default::default()
        };
        for child in children {
            value.effects = value.effects.union(child.effects);
            value.instrs.extend(child.instrs);
            value.calls.extend(child.calls);
        }
        value.instrs.push(own);
        value
    }

    pub(super) fn count(&mut self, what: &'static str) {
        *self.counts.entry(what).or_insert(0) += 1;
    }
    pub(super) fn over_budget(&self) -> bool {
        self.lines.len() >= self.budget.lines || self.text_bytes >= self.budget.text_bytes
    }

    pub(super) fn finish(
        mut self,
        stopped: Option<&'static str>,
        instruction_count: usize,
    ) -> Lift {
        // Frames still open when a limit stopped the lift.
        let open: Vec<Closed> = self
            .control
            .iter()
            .enumerate()
            .skip(1)
            .map(|(depth, frame)| Closed {
                open_line: frame.state.open_line,
                close_line: None,
                depth: depth as u32,
                kind: frame.opened,
                label: frame.state.label,
                byte_offset: frame.state.open_offset,
            })
            .collect();
        self.closed.extend(open);
        self.closed
            .sort_by_key(|frame| (frame.open_line, frame.depth));
        Lift {
            lines: self.lines,
            starts: self.starts,
            ends: self.ends,
            targeted: self.targeted,
            instruction_count,
            fallbacks: self.fallbacks,
            spills: self.spills,
            unknown_operands: self.unknown_operands,
            clipped_lines: self.clipped_lines,
            closed: self.closed,
            calls: self.calls,
            counts: self.counts,
            max_depth: self.max_depth,
            truncated_instructions: stopped == Some("instructions"),
            truncated_lines: stopped == Some("lines"),
            cancelled: stopped == Some("cancelled"),
            work: self.work,
            omissions: self.omissions,
        }
    }
}
