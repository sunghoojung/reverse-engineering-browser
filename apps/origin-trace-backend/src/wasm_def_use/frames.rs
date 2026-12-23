//! Control frames: local writes and the entry values they replace,
//! branches to a frame, loop header joins, `try` handler joins, and the merge
//! at a frame's end that joins every path reaching it.
use super::{EdgeKind, Flow, Incoming, Join, NONE, NodeKind, Sim, Stop, Value, Via, join_of};
use crate::{count_text::plural, wasm_stack::Kind};
use wasmparser::BlockType;

impl Sim<'_, '_> {
    pub(super) fn write_local(&mut self, local: u32, value: Value, offset: u32) {
        // Nothing reads a dead local again: no merge, restore or handler
        // needs its entry value or this definition.
        if !self.live(local, self.at) {
            self.locals[local as usize] = value;
            return;
        }
        let old = self.locals[local as usize];
        let mut walked = 0u64;
        for frame in self.control.iter_mut().rev() {
            if frame.state.saved.contains_key(&local) {
                break;
            }
            walked += 1;
            frame.state.saved.insert(local, old);
        }
        self.tick(walked);
        if self.reachable {
            for position in 0..self.open_tries.len() {
                if !self.tick(1) {
                    break;
                }
                let frame = self.open_tries[position];
                self.control[frame]
                    .state
                    .try_writes
                    .push((local, value, offset));
            }
        }
        self.locals[local as usize] = value;
    }

    pub(super) fn snapshot(&mut self, frame: usize) -> Vec<(u32, Value)> {
        let mut locals: Vec<(u32, Value)> = self.control[frame]
            .state
            .saved
            .keys()
            .map(|local| (*local, self.locals[*local as usize]))
            .collect();
        locals.sort_unstable_by_key(|(local, _)| *local);
        self.tick(locals.len() as u64);
        locals
    }

    pub(super) fn returns(&mut self, offset: u32, index: u32, values: &[Value]) -> u32 {
        self.tick(values.len() as u64);
        let node = self.node(NodeKind::Return, offset, index, NONE, 0);
        for (operand, value) in values.iter().enumerate() {
            self.edge(
                *value,
                node,
                operand as u32,
                EdgeKind::Return,
                Via::None,
                NONE,
            );
        }
        node
    }

    /// Carries `values` and the current locals to the frame at `target`.
    /// Each target costs its values again (a return's edges, a loop's
    /// parameter edges or a stored incoming path), so a `br_table` with many
    /// targets is charged per target and stops once the budget is spent.
    pub(super) fn branch_to(
        &mut self,
        target: usize,
        values: Vec<Value>,
        via: Via,
        offset: u32,
        index: u32,
    ) {
        if !self.tick(values.len() as u64) {
            return;
        }
        match self.control[target].kind {
            Kind::Function => {
                let node = self.returns(offset, index, &values);
                if self.instruction_nodes[index as usize] == NONE {
                    self.instruction_nodes[index as usize] = node;
                }
            }
            Kind::Loop => {
                let params = self.control[target].state.loop_param_phis.clone();
                for (slot, phi) in params.iter().enumerate() {
                    if let Some(value) = values.get(slot)
                        && !self.same(*value, Value::of(*phi))
                    {
                        self.edge(*value, *phi, slot as u32, EdgeKind::Merge, via, offset);
                    }
                }
                let locals = self.control[target].state.loop_local_phis.clone();
                for (local, phi) in locals {
                    if !self.tick(1) {
                        break;
                    }
                    let value = self.locals[local as usize];
                    if !self.same(value, Value::of(phi)) {
                        self.edge(value, phi, 0, EdgeKind::Merge, via, offset);
                    }
                }
            }
            _ => {
                let locals = self.snapshot(target);
                let values = values.into_iter().map(|v| self.materialize(v)).collect();
                let path = Incoming {
                    via,
                    via_offset: offset,
                    values,
                    locals,
                };
                self.control[target].state.incoming.push(path);
            }
        }
    }

    pub(super) fn branch(&mut self, depth: u32, via: Via, offset: u32, index: u32) {
        if !self.reachable {
            return;
        }
        let Some(target) = self.control.target(depth) else {
            self.omissions.push(format!(
                "A branch at byte 0x{offset:x} names a label past the open frames; its values are not followed."
            ));
            return;
        };
        let arity = self.control[target].branch_arity();
        let values = self.top(arity);
        self.branch_to(target, values, via, offset, index);
    }

    pub(super) fn unreachable(&mut self) {
        let height = self.control.base();
        self.stack.truncate(height);
        self.reachable = false;
    }

    pub(super) fn push_frame(
        &mut self,
        kind: Kind,
        offset: u32,
        index: u32,
        ty: BlockType,
    ) -> std::result::Result<(), Stop> {
        let (params, results) = self.module.types.block_arity(ty).ok_or_else(|| {
            Stop::Unsupported("A block type that is not a function type".to_owned())
        })?;
        let param_values = self.top(params);
        let height = self
            .stack
            .len()
            .saturating_sub(params as usize)
            .max(self.control.base());
        // A block's parameters stay on the stack as the values they are.
        self.stack.truncate(height);
        self.stack.extend(param_values.iter().copied());
        self.control.push(
            kind,
            (params, results),
            height,
            Flow {
                offset,
                instruction: index,
                param_values,
                reachable_at_entry: self.reachable,
                ..Flow::default()
            },
        );
        Ok(())
    }

    pub(super) fn enter_loop(&mut self, offset: u32, index: u32) {
        // A loop no path reaches has no header joins: nothing can enter it.
        if !self.reachable {
            return;
        }
        let frame = self.control.len() - 1;
        let params = self.control[frame].state.param_values.clone();
        let height = self.control[frame].height();
        let mut phis = Vec::with_capacity(params.len());
        for (slot, value) in params.iter().enumerate() {
            let phi = self.node(NodeKind::Phi, offset, index, NONE, 1);
            self.nodes[phi as usize].aux = slot as u32;
            self.nodes[phi as usize].join = Join::Loop;
            self.edge(
                *value,
                phi,
                slot as u32,
                EdgeKind::Merge,
                Via::Entry,
                offset,
            );
            phis.push(phi);
        }
        self.stack.truncate(height);
        self.stack.extend(phis.iter().map(|phi| Value::of(*phi)));
        self.control[frame].state.loop_param_phis = phis;
        let written = self.loop_writes.get(&index).cloned().unwrap_or_default();
        let mut local_phis = Vec::with_capacity(written.len());
        for local in written {
            if local as usize >= self.locals.len() {
                continue;
            }
            if !self.tick(1) {
                break;
            }
            let phi = self.node(NodeKind::Phi, offset, index, local, 1);
            self.nodes[phi as usize].join = Join::Loop;
            let value = self.locals[local as usize];
            self.edge(value, phi, 0, EdgeKind::Merge, Via::Entry, offset);
            self.write_local(local, Value::of(phi), offset);
            local_phis.push((local, phi));
        }
        self.control[frame].state.loop_local_phis = local_phis;
    }

    pub(super) fn restore_locals(&mut self, frame: usize) {
        let saved: Vec<(u32, Value)> = self.control[frame]
            .state
            .saved
            .iter()
            .map(|(local, value)| (*local, *value))
            .collect();
        self.tick(saved.len() as u64);
        for (local, value) in saved {
            self.locals[local as usize] = value;
        }
    }

    /// Joins for every local a `try` body defined, with the entry value and
    /// each definition as incoming edges. Created once per `try`.
    pub(super) fn catch_phis(&mut self, frame: usize) -> Vec<(u32, u32)> {
        if let Some(phis) = &self.control[frame].state.catch_phis {
            return phis.clone();
        }
        let writes = std::mem::take(&mut self.control[frame].state.try_writes);
        let offset = self.control[frame].state.offset;
        let instruction = self.control[frame].state.instruction;
        let mut by_local: Vec<(u32, Value, u32)> = writes;
        // Handlers start here: a local nothing reads again needs no join.
        by_local.retain(|(local, _, _)| self.live(*local, self.at));
        by_local.sort_by_key(|(local, _, _)| *local);
        let mut phis = Vec::new();
        let mut position = 0;
        while position < by_local.len() {
            let local = by_local[position].0;
            let entry = self.control[frame]
                .state
                .saved
                .get(&local)
                .copied()
                .unwrap_or(self.locals[local as usize]);
            let phi = self.node(NodeKind::Phi, offset, instruction, local, 1);
            self.nodes[phi as usize].join = Join::Try;
            self.edge(entry, phi, 0, EdgeKind::Merge, Via::Entry, offset);
            while position < by_local.len() && by_local[position].0 == local {
                let (_, value, at) = by_local[position];
                if !self.tick(1) {
                    // Ends both loops: the rest of the joins are cut with the
                    // simulation, which stops after this instruction.
                    position = by_local.len();
                    break;
                }
                self.edge(value, phi, 0, EdgeKind::Merge, Via::Catch, at);
                position += 1;
            }
            phis.push((local, phi));
        }
        self.control[frame].state.catch_phis = Some(phis.clone());
        phis
    }

    pub(super) fn close_try_body(&mut self, frame: usize) {
        self.open_tries.retain(|open| *open != frame);
    }

    /// `live` is whether a throw can reach the handler: for a `try_table`
    /// clause that is the body's reachability at entry, not at its `end`
    /// (a compiled body usually ends in `br`, `return` or a throw).
    pub(super) fn exception_values(
        &mut self,
        offset: u32,
        index: u32,
        tag: u32,
        count: u32,
        live: bool,
    ) -> Vec<Value> {
        if count == 0 {
            return Vec::new();
        }
        if !live {
            let unknown = self.unknown_value();
            return vec![unknown; count as usize];
        }
        let node = self.node(NodeKind::ExceptionValue, offset, index, tag, count);
        if self.instruction_nodes[index as usize] == NONE {
            self.instruction_nodes[index as usize] = node;
        }
        (0..count).map(|result| Value { node, result }).collect()
    }

    /// Closes the innermost frame at its `end` (or `delegate`), merging every
    /// path that reaches the instruction after it. The block's results, merged
    /// or passed through, are recorded as the `end`'s operands so the `end`
    /// itself can be traced.
    pub(super) fn close(&mut self, offset: u32, index: u32) {
        let height = self.control.base();
        self.merge(offset, index);
        let results = self.stack.len().saturating_sub(height);
        if self.reachable && results > 0 {
            let values: Vec<Value> = self.stack[self.stack.len() - results..].to_vec();
            self.record(index, &values);
        }
    }

    fn merge(&mut self, offset: u32, index: u32) {
        let position = self.control.len() - 1;
        if matches!(self.control[position].kind, Kind::Try | Kind::TryTable) {
            self.close_try_body(position);
        }
        if self.control[position].kind == Kind::TryTable {
            self.route_try_table(position);
        }
        if self.control[position].kind == Kind::Loop {
            let frame = self.control.pop().expect("loop frame");
            if let Some(start) = self.loops.pop()
                && self.loops.is_empty()
            {
                self.loop_ends.insert(start, index);
            }
            let results = frame.results;
            if self.reachable {
                let values = self.top_at(frame.height(), results);
                self.stack.truncate(frame.height());
                self.stack.extend(values);
            } else {
                self.stack.truncate(frame.height());
                for _ in 0..results {
                    let unknown = self.unknown_value();
                    self.stack.push(unknown);
                }
            }
            return;
        }
        let results = self.control[position].results;
        let mut incomings = std::mem::take(&mut self.control[position].state.incoming);
        if let Some(then) = self.control[position].state.then_end.take() {
            incomings.insert(0, then);
        }
        if self.reachable {
            let height = self.control[position].height();
            self.note_leftover(height, results, offset);
            let values = self.top_at(height, results);
            let values = values.into_iter().map(|v| self.materialize(v)).collect();
            let locals = self.snapshot(position);
            incomings.push(Incoming {
                via: Via::Fallthrough,
                via_offset: offset,
                values,
                locals,
            });
        }
        if self.control[position].kind == Kind::If
            && self.control[position].state.reachable_at_entry
        {
            let entry = self.control[position].state.offset;
            let values = self.control[position].state.param_values.clone();
            let values = values.into_iter().map(|v| self.materialize(v)).collect();
            let mut locals: Vec<(u32, Value)> = self.control[position]
                .state
                .saved
                .iter()
                .map(|(local, value)| (*local, *value))
                .collect();
            locals.sort_unstable_by_key(|(local, _)| *local);
            incomings.push(Incoming {
                via: Via::IfFalse,
                via_offset: entry,
                values,
                locals,
            });
        }
        let frame = self.control.pop().expect("frame");
        self.stack.truncate(frame.height());
        if incomings.is_empty() {
            self.reachable = false;
            for (local, value) in &frame.state.saved {
                self.locals[*local as usize] = *value;
            }
            for _ in 0..results {
                let unknown = self.unknown_value();
                self.stack.push(unknown);
            }
            return;
        }
        self.reachable = true;
        // Every path must carry the block's result count. A body that does not
        // validate can carry fewer or more; the merge pads with unknown values
        // or drops the extra ones, and says so.
        let unknown = self.unknown_value();
        for incoming in incomings.iter_mut() {
            let carried = incoming.values.len();
            if carried == results as usize {
                continue;
            }
            let from = incoming.via_offset;
            self.omissions.push(format!(
                "At byte 0x{offset:x} a path from byte 0x{from:x} carries {} where the block declares {results}; the module may not validate, and missing values are unknown.",
                plural(carried, "value", "values")
            ));
            incoming.values.resize(results as usize, unknown);
        }
        self.tick(results as u64 * incomings.len() as u64);
        for slot in 0..results as usize {
            if self.interrupted {
                break;
            }
            let first = incomings[0].values[slot];
            if incomings
                .iter()
                .all(|incoming| self.same(incoming.values[slot], first))
            {
                self.stack.push(first);
                continue;
            }
            let phi = self.node(NodeKind::Phi, offset, index, NONE, 1);
            self.nodes[phi as usize].aux = slot as u32;
            self.nodes[phi as usize].join = join_of(frame.opened);
            for incoming in &incomings {
                self.edge(
                    incoming.values[slot],
                    phi,
                    slot as u32,
                    EdgeKind::Merge,
                    incoming.via,
                    incoming.via_offset,
                );
            }
            self.stack.push(Value::of(phi));
        }
        let mut written: Vec<(u32, Value)> = frame
            .state
            .saved
            .iter()
            .map(|(local, value)| (*local, *value))
            .collect();
        written.sort_unstable_by_key(|(local, _)| *local);
        for (local, entry) in written {
            if !self.tick(incomings.len() as u64) {
                break;
            }
            let value_in = |incoming: &Incoming| {
                incoming
                    .locals
                    .binary_search_by_key(&local, |(l, _)| *l)
                    .map_or(entry, |found| incoming.locals[found].1)
            };
            let first = value_in(&incomings[0]);
            // A local not read again needs no join: any incoming value will do.
            if !self.live(local, index)
                || incomings
                    .iter()
                    .all(|incoming| self.same(value_in(incoming), first))
            {
                self.locals[local as usize] = first;
                continue;
            }
            let phi = self.node(NodeKind::Phi, offset, index, local, 1);
            self.nodes[phi as usize].join = join_of(frame.opened);
            for incoming in &incomings {
                let value = value_in(incoming);
                self.edge(
                    value,
                    phi,
                    0,
                    EdgeKind::Merge,
                    incoming.via,
                    incoming.via_offset,
                );
            }
            self.write_local(local, Value::of(phi), offset);
        }
    }

    pub(super) fn top_at(&mut self, height: usize, count: u32) -> Vec<Value> {
        // Copies of carried values are kept per branch, so they count against
        // the budget like any other retained entry: a block with many results
        // and many branches to it is bounded in time and memory.
        self.tick(count as u64);
        let available = self.stack.len().saturating_sub(height);
        let count = count as usize;
        if available < count {
            self.note_short(count, available);
        }
        let mut values = Vec::with_capacity(count);
        for _ in available..count {
            values.push(self.unknown_value());
        }
        let take = count.min(available);
        values.extend_from_slice(&self.stack[self.stack.len() - take..]);
        values
    }

    /// Values left above a block's results at its end flow nowhere; a body
    /// that leaves them does not validate.
    pub(super) fn note_leftover(&mut self, height: usize, results: u32, offset: u32) {
        let extra = self.stack.len().saturating_sub(height + results as usize);
        if extra > 0 {
            self.omissions.push(format!(
                "{} left on the operand stack at the end at byte 0x{offset:x}; the module may not validate, and {} nowhere.",
                plural(extra, "value is", "values are"),
                if extra == 1 { "it flows" } else { "they flow" }
            ));
        }
    }

    /// A `try_table` catch clause branches to its label from anywhere in the
    /// body, so it carries exception values and the body's definitions.
    fn route_try_table(&mut self, position: usize) {
        if !self.control[position].state.reachable_at_entry
            || self.control[position].state.catches.is_empty()
        {
            return;
        }
        let phis = self.catch_phis(position);
        let entry_offset = self.control[position].state.offset;
        let instruction = self.control[position].state.instruction;
        let catches: Vec<(usize, u32, u32)> = self.control[position]
            .state
            .catches
            .iter()
            .map(|catch| (catch.target, catch.tag, catch.values))
            .collect();
        let saved = self.control[position].state.saved.clone();
        for (target, tag, count) in catches {
            // A try_table may name thousands of clauses with tags of up to a
            // thousand values each: every clause is charged before it is built.
            if !self.tick(u64::from(count) + 1) {
                break;
            }
            let values = self.exception_values(entry_offset, instruction, tag, count, true);
            let local_value = |local: u32, current: Value| -> Value {
                if let Ok(found) = phis.binary_search_by_key(&local, |(l, _)| *l) {
                    Value::of(phis[found].1)
                } else {
                    saved.get(&local).copied().unwrap_or(current)
                }
            };
            match self.control[target].kind {
                Kind::Function => {
                    self.returns(entry_offset, instruction, &values);
                }
                Kind::Loop => {
                    let params = self.control[target].state.loop_param_phis.clone();
                    for (slot, phi) in params.iter().enumerate() {
                        if let Some(value) = values.get(slot) {
                            self.edge(
                                *value,
                                *phi,
                                slot as u32,
                                EdgeKind::Merge,
                                Via::Catch,
                                entry_offset,
                            );
                        }
                    }
                    let locals = self.control[target].state.loop_local_phis.clone();
                    for (local, phi) in locals {
                        if !self.tick(1) {
                            break;
                        }
                        let value = local_value(local, self.locals[local as usize]);
                        if !self.same(value, Value::of(phi)) {
                            self.edge(value, phi, 0, EdgeKind::Merge, Via::Catch, entry_offset);
                        }
                    }
                }
                _ => {
                    let mut locals: Vec<(u32, Value)> = self.control[target]
                        .state
                        .saved
                        .keys()
                        .map(|local| (*local, local_value(*local, self.locals[*local as usize])))
                        .collect();
                    locals.sort_unstable_by_key(|(local, _)| *local);
                    self.tick(locals.len() as u64);
                    let path = Incoming {
                        via: Via::Catch,
                        via_offset: entry_offset,
                        values,
                        locals,
                    };
                    self.control[target].state.incoming.push(path);
                }
            }
        }
    }
}
