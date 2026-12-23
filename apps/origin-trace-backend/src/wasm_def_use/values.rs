//! The primitives every simulated instruction is built from: nodes, edges,
//! the abstract operand stack, recorded inputs, and the work count that
//! polls for cancellation.
use super::{Edge, EdgeKind, Join, NONE, Node, NodeKind, Sim, Value, Via};
use crate::count_text::plural;
use std::sync::atomic::Ordering;

impl Sim<'_, '_> {
    /// Counts work toward the next cancellation poll, so a single instruction
    /// that fans out (a wide `br_table`, a join of many paths) still notices a
    /// cancelled request. False once it is cancelled; the main loop then
    /// gives up the simulation.
    pub(super) fn tick(&mut self, units: u64) -> bool {
        if self.interrupted {
            return false;
        }
        let before = self.ticks;
        self.ticks += units;
        if before >> 12 != self.ticks >> 12 && self.cancelled.load(Ordering::Relaxed) {
            self.interrupted = true;
            return false;
        }
        true
    }

    pub(super) fn node(
        &mut self,
        kind: NodeKind,
        offset: u32,
        instruction: u32,
        index: u32,
        results: u32,
    ) -> u32 {
        self.nodes.push(Node {
            kind,
            join: Join::None,
            results: results as u16,
            offset,
            instruction,
            index,
            aux: 0,
        });
        self.nodes.len() as u32 - 1
    }

    pub(super) fn unknown_value(&mut self) -> Value {
        if self.unknown == NONE {
            self.unknown = self.node(NodeKind::Unknown, self.body_offset, NONE, NONE, 1);
        }
        Value::of(self.unknown)
    }

    pub(super) fn materialize(&mut self, value: Value) -> Value {
        if value.node != NONE {
            return value;
        }
        let local = value.result;
        if self.init_nodes[local as usize] == NONE {
            let (kind, offset) = if local < self.params {
                (NodeKind::Param, self.body_offset)
            } else {
                let group = self
                    .local_offsets
                    .partition_point(|(first, _)| *first <= local)
                    .saturating_sub(1);
                (
                    NodeKind::LocalInit,
                    self.local_offsets
                        .get(group)
                        .map_or(self.body_offset, |(_, offset)| *offset),
                )
            };
            self.init_nodes[local as usize] = self.node(kind, offset, NONE, local, 1);
        }
        Value::of(self.init_nodes[local as usize])
    }

    pub(super) fn same(&self, a: Value, b: Value) -> bool {
        let norm = |value: Value| {
            if value.node == NONE && self.init_nodes[value.result as usize] != NONE {
                Value::of(self.init_nodes[value.result as usize])
            } else {
                value
            }
        };
        norm(a) == norm(b)
    }

    pub(super) fn edge(
        &mut self,
        from: Value,
        to: u32,
        operand: u32,
        kind: EdgeKind,
        via: Via,
        via_offset: u32,
    ) {
        let from = self.materialize(from);
        self.edges.push(Edge {
            from: from.node,
            to,
            via_offset,
            result: from.result as u16,
            operand: operand as u16,
            kind,
            via,
        });
    }

    pub(super) fn pop(&mut self, offset: u32) -> Value {
        let height = self.control.base();
        if self.stack.len() > height {
            return self.stack.pop().expect("stack above height");
        }
        if self.reachable && !self.underflow_noted {
            self.underflow_noted = true;
            self.omissions.push(format!(
                "The operand stack is empty at byte 0x{offset:x}; the module may not validate, and the missing operand is an unknown value."
            ));
        }
        self.unknown_value()
    }

    /// Pops `count` operands and returns them in operand order.
    pub(super) fn pop_n(&mut self, count: u32, offset: u32) -> Vec<Value> {
        let mut values: Vec<Value> = (0..count).map(|_| self.pop(offset)).collect();
        values.reverse();
        values
    }

    /// The top `count` values without popping, padded with unknown values.
    pub(super) fn top(&mut self, count: u32) -> Vec<Value> {
        let height = self.control.base();
        self.top_at(height, count)
    }

    /// A reachable instruction found fewer operands than it carries: noted
    /// once per body, since such a body does not validate.
    pub(super) fn note_short(&mut self, wanted: usize, available: usize) {
        if self.reachable && !self.underflow_noted {
            self.underflow_noted = true;
            let offset = self
                .instructions
                .last()
                .copied()
                .unwrap_or(self.body_offset);
            self.omissions.push(format!(
                "The instruction at byte 0x{offset:x} carries {} but the operand stack holds {available}; the module may not validate, and the missing values are unknown.",
                plural(wanted, "value", "values")
            ));
        }
    }

    /// The values instruction `index` consumed, in operand order: the row the
    /// main loop opened for it in `input_start`.
    pub(super) fn record(&mut self, index: u32, values: &[Value]) {
        debug_assert_eq!(self.instructions.len(), index as usize + 1);
        self.tick(values.len() as u64);
        for value in values {
            let value = self.materialize(*value);
            self.inputs.push(value);
        }
    }

    /// One consumer node for `values`, operand kinds from `kind_of`.
    pub(super) fn consume(
        &mut self,
        kind: NodeKind,
        index: u32,
        target: u32,
        results: u32,
        values: &[Value],
        kind_of: impl Fn(usize) -> EdgeKind,
    ) -> u32 {
        self.record(index, values);
        let offset = self.instructions[index as usize];
        let node = self.node(kind, offset, index, target, results);
        for (operand, value) in values.iter().enumerate() {
            self.edge(
                *value,
                node,
                operand as u32,
                kind_of(operand),
                Via::None,
                NONE,
            );
        }
        self.instruction_nodes[index as usize] = node;
        for result in 0..results {
            self.stack.push(Value { node, result });
        }
        node
    }

    /// The values a branch to `depth` carries, read without popping.
    pub(super) fn carried(&mut self, depth: u32) -> Vec<Value> {
        match self.control.target(depth) {
            Some(target) => {
                let arity = self.control[target].branch_arity();
                self.top(arity)
            }
            None => Vec::new(),
        }
    }

    /// A branch node for `if`, `br_if` or `br_table`. Its operands, in text
    /// order, are the carried values and then the selector; only the selector
    /// is consumed here, since the carried values flow to the branch target.
    pub(super) fn selector(&mut self, index: u32, carried: &[Value], selector: Value) {
        self.record(index, carried);
        self.record(index, &[selector]);
        let offset = self.instructions[index as usize];
        let node = self.node(NodeKind::Branch, offset, index, NONE, 0);
        self.edge(
            selector,
            node,
            carried.len() as u32,
            EdgeKind::Selector,
            Via::None,
            NONE,
        );
        self.instruction_nodes[index as usize] = node;
    }
}
