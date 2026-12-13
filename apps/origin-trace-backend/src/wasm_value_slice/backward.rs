//! Backward expansion: what feeds a node, its source and boundary ends, and
//! the parameters and results that carry a value across calls.
use super::{ANY, Class, Dir, Entry, Found, Link, LinkKind, Walker};
use crate::error::Result;
use crate::wasm_def_use::{Edge, EdgeKind, NONE, NodeKind, Via};
use std::collections::VecDeque;

/// Kinds whose value has no producer inside this function's data flow; a
/// defined call is one only when calls are not entered.
fn leaf(kind: NodeKind, calls_opaque: bool) -> bool {
    match kind {
        NodeKind::Param
        | NodeKind::LocalInit
        | NodeKind::Const
        | NodeKind::GlobalGet
        | NodeKind::ExceptionValue
        | NodeKind::Unknown
        | NodeKind::ImportCall
        | NodeKind::CallIndirect
        | NodeKind::CallRef
        | NodeKind::Memory
        | NodeKind::Load
        | NodeKind::Atomic
        | NodeKind::Table => true,
        NodeKind::Call => calls_opaque,
        _ => false,
    }
}

impl Walker<'_> {
    /// Marks the ends of a node reached backward from its kind.
    pub(super) fn ends_backward(&mut self, id: u32) {
        let entry = self.slice.nodes[id as usize];
        let sim = self.sim(entry.function).clone();
        let node = sim.nodes[entry.node as usize];
        let in_callee = entry.function != 0;
        let has_input = |kind: EdgeKind| {
            sim.adjacency
                .inputs(entry.node)
                .iter()
                .any(|edge| sim.edges[*edge as usize].kind == kind)
        };
        let interprocedural = self.options.interprocedural;
        let refused = self.refused.contains(&node.index);
        let slice_node = &mut self.slice.nodes[id as usize];
        match node.kind {
            NodeKind::Param => {
                if in_callee && interprocedural {
                    slice_node.boundary = true;
                } else {
                    slice_node.source = true;
                }
            }
            NodeKind::LocalInit
            | NodeKind::Const
            | NodeKind::ExceptionValue
            | NodeKind::Unknown
            | NodeKind::ImportCall
            | NodeKind::CallIndirect
            | NodeKind::CallRef
            | NodeKind::Memory
            | NodeKind::Atomic
            | NodeKind::Table => slice_node.source = true,
            NodeKind::GlobalGet => slice_node.source = !has_input(EdgeKind::ForwardedGlobal),
            NodeKind::Load => slice_node.source = !has_input(EdgeKind::ForwardedStore),
            NodeKind::Call => slice_node.source = !interprocedural || refused,
            _ => {}
        }
    }

    /// Follows one input edge of node `id` backward; the child's class is
    /// the weakest of the path so far and the edge.
    pub(super) fn reach_backward(
        &mut self,
        id: u32,
        edge: &Edge,
        class: Class,
        phase: Class,
        queue: &mut VecDeque<Entry>,
    ) {
        let function = self.slice.nodes[id as usize].function;
        let class = class.max(Class::of(edge.kind));
        let found = Found {
            function,
            node: edge.from,
            link: Link::edge(edge),
        };
        let (child, new) = self.discover(Dir::Backward, found, id, class, phase);
        let kind = self.sim(function).nodes[edge.from as usize].kind;
        if new {
            self.ends_backward(child);
        } else if self.reopen(child, phase) {
            // The seed instruction met again as a producer (its value fed the
            // operand around a loop): from here on it is an ordinary node of
            // its kind, every operand followed.
            self.ends_backward(child);
            queue.push_back((child, ANY, class));
            return;
        }
        if kind == NodeKind::Call {
            // A call is expanded per result reached: its returns for that
            // result and the arguments the result depends on.
            queue.push_back((child, edge.result, class));
        } else if new {
            queue.push_back((child, ANY, class));
        }
    }

    pub(super) fn expand_backward(
        &mut self,
        id: u32,
        slot: u16,
        class: Class,
        phase: Class,
        queue: &mut VecDeque<Entry>,
    ) -> Result<()> {
        let entry = self.slice.nodes[id as usize];
        let sim = self.sim(entry.function).clone();
        let node = sim.nodes[entry.node as usize];
        let seed = entry.whole;
        let inputs: Vec<Edge> = sim
            .adjacency
            .inputs(entry.node)
            .iter()
            .map(|edge| sim.edges[*edge as usize])
            .collect();
        match node.kind {
            NodeKind::Call if !seed && self.options.interprocedural && self.defined(node.index) => {
                // Reached through result `slot`: entered once per slot, in
                // the phase that reached it.
                if slot == ANY || !self.expanded.insert((id, slot)) {
                    return Ok(());
                }
                let Some(callee) = self.callee(node.index)? else {
                    self.slice.nodes[id as usize].source = true;
                    return Ok(());
                };
                let returns = self.slice.functions[callee as usize].returns.clone();
                let callee_sim = self.sim(callee).clone();
                for ret in returns {
                    let carries = callee_sim.adjacency.inputs(ret).iter().any(|edge| {
                        let edge = callee_sim.edges[*edge as usize];
                        edge.kind == EdgeKind::Return && edge.operand == slot
                    });
                    if !carries {
                        continue;
                    }
                    let found = Found {
                        function: callee,
                        node: ret,
                        link: Link::plain(LinkKind::CallResult, 0, slot),
                    };
                    let (child, new) = self.discover(Dir::Backward, found, id, class, phase);
                    if new {
                        self.slice.nodes[child as usize].boundary = true;
                    }
                    queue.push_back((child, slot, class));
                }
                for edge in inputs.iter().filter(|edge| edge.kind == EdgeKind::Argument) {
                    let mask = self.provider.reach(node.index, u32::from(edge.operand))?;
                    if !mask.get(u32::from(slot)) {
                        continue;
                    }
                    let mut summary = *edge;
                    // The link names the call's argument and result; the
                    // producer's result slot stays the edge's.
                    summary.kind = EdgeKind::Operand;
                    let found = Found {
                        function: entry.function,
                        node: edge.from,
                        link: Link {
                            kind: LinkKind::Summary,
                            operand: edge.operand,
                            result: slot,
                            via: Via::None,
                            via_offset: NONE,
                        },
                    };
                    let (child, new) = self.discover(Dir::Backward, found, id, class, phase);
                    if new {
                        self.ends_backward(child);
                    }
                    if sim.nodes[edge.from as usize].kind == NodeKind::Call {
                        queue.push_back((child, summary.result, class));
                    } else if new {
                        queue.push_back((child, ANY, class));
                    }
                }
                Ok(())
            }
            NodeKind::Call if !seed => Ok(()),
            NodeKind::Return if !seed => {
                // A callee's return entered for one result slot.
                if slot == ANY || !self.expanded.insert((id, slot)) {
                    return Ok(());
                }
                for edge in &inputs {
                    if edge.kind == EdgeKind::Return && edge.operand == slot {
                        self.reach_backward(id, edge, class, phase, queue);
                    }
                }
                Ok(())
            }
            NodeKind::Branch if !seed => {
                // A decision reached as control dependence: what decided it.
                if !self.follows(id, phase, Class::Control) {
                    return Ok(());
                }
                for edge in &inputs {
                    if matches!(edge.kind, EdgeKind::Selector | EdgeKind::Control) {
                        self.reach_backward(id, edge, Class::Control, phase, queue);
                    }
                }
                Ok(())
            }
            _ => {
                let addressed = matches!(
                    node.kind,
                    NodeKind::Load | NodeKind::Atomic | NodeKind::Table
                );
                if !seed
                    && node.kind != NodeKind::Phi
                    && node.kind != NodeKind::MemoryCell
                    && leaf(node.kind, !self.options.interprocedural)
                    && !addressed
                    && node.kind != NodeKind::GlobalGet
                {
                    return Ok(());
                }
                for edge in &inputs {
                    let edge_class = match (node.kind, edge.kind) {
                        // A read-modify-write returns the old memory value:
                        // the stored operand does not feed it.
                        (NodeKind::Atomic, EdgeKind::StoredValue) if !seed => continue,
                        // Only `table.get` depends on its (one) index.
                        (NodeKind::Table, _)
                            if !seed && (inputs.len() != 1 || node.results != 1) =>
                        {
                            continue;
                        }
                        (NodeKind::Table, _) if !seed => Class::Address,
                        (NodeKind::GlobalGet, kind) if kind != EdgeKind::ForwardedGlobal => {
                            continue;
                        }
                        (_, kind) => Class::of(kind),
                    };
                    if !self.follows(id, phase, edge_class) {
                        continue;
                    }
                    self.reach_backward(id, edge, class.max(edge_class), phase, queue);
                }
                Ok(())
            }
        }
    }
}
