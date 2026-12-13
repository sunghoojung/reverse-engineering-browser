//! Forward expansion: where a value goes, its sink and boundary ends, and
//! the callee parameters and caller results it enters.
use super::{ANY, Class, Dir, Entry, Found, Link, LinkKind, Walker, walk::carries};
use crate::error::Result;
use crate::wasm_def_use::{Edge, EdgeKind, NONE, NodeKind};
use crate::wasm_summaries::Mask;
use std::collections::VecDeque;

/// The class of an edge followed forward: a control edge never carries a
/// value, a `memory_may` edge carries it as possible flow, and every other
/// edge (an address operand included: the value reaches that read or write)
/// carries it as the value itself.
fn forward_class(edge: EdgeKind) -> Option<Class> {
    match edge {
        EdgeKind::Control => None,
        EdgeKind::MemoryMay => Some(Class::MemoryMay),
        _ => Some(Class::Value),
    }
}

impl Walker<'_> {
    /// Marks a node reached forward over an edge the value does not pass
    /// through as a sink or boundary.
    fn arrive_forward(&mut self, id: u32, kind: NodeKind, edge: EdgeKind) {
        let entry = self.slice.nodes[id as usize];
        let in_callee = entry.function != 0;
        let interprocedural = self.options.interprocedural;
        let function = self.sim(entry.function).nodes[entry.node as usize].index;
        let defined = self.defined(function);
        let slice_node = &mut self.slice.nodes[id as usize];
        match kind {
            NodeKind::Return if in_callee && interprocedural => slice_node.boundary = true,
            // Decided when the callee is entered: a sink only when the
            // callee cannot be followed or never reads the parameter.
            NodeKind::Call if interprocedural && defined && edge == EdgeKind::Argument => {}
            _ => slice_node.sink = true,
        }
    }

    pub(super) fn expand_forward(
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
        let entered_call = node.kind == NodeKind::Call
            && self.defined(node.index)
            && self.options.interprocedural
            && !entry.whole;
        if slot != ANY {
            if !entered_call || !self.entered.insert((id, slot)) {
                return Ok(());
            }
            // An argument reached this call: enter the callee and carry the
            // value to the results the parameter reaches.
            let Some(callee) = self.callee(node.index)? else {
                self.slice.nodes[id as usize].sink = true;
                return Ok(());
            };
            let param = self.slice.functions[callee as usize]
                .params
                .get(slot as usize)
                .copied()
                .unwrap_or(NONE);
            let mask = self.provider.reach(node.index, u32::from(slot))?;
            if param == NONE && mask.is_empty() {
                // The callee never reads the parameter: the value stops here.
                self.slice.nodes[id as usize].sink = true;
            }
            if param != NONE {
                let found = Found {
                    function: callee,
                    node: param,
                    link: Link::plain(LinkKind::CallParam, slot, 0),
                };
                let (child, new) = self.discover(Dir::Forward, found, id, class, phase);
                if new {
                    queue.push_back((child, ANY, class));
                }
            }
            let carried = self.carried.entry(id).or_insert_with(|| Mask::empty(0));
            let mut grew = Vec::new();
            for bit in mask.bits() {
                if !carried.get(bit) {
                    carried.set(bit);
                    grew.push(bit as u16);
                }
            }
            for edge in sim.adjacency.uses(entry.node) {
                let edge = sim.edges[*edge as usize];
                let Some(edge_class) = forward_class(edge.kind) else {
                    continue;
                };
                if !grew.contains(&edge.result) {
                    continue;
                }
                let link = Link {
                    kind: LinkKind::Summary,
                    operand: slot,
                    result: edge.result,
                    via: edge.via,
                    via_offset: edge.via_offset,
                };
                self.reach_forward(id, &edge, link, class.max(edge_class), phase, queue);
            }
            return Ok(());
        }
        // The result slots this node carries the value out through.
        let results: Vec<u16> = if let Some(mask) = self.carried.get(&id) {
            mask.bits().map(|bit| bit as u16).collect()
        } else if entered_call {
            Vec::new()
        } else if entry.whole {
            (0..node.results).collect()
        } else {
            (0..node.results.max(1)).collect()
        };
        for edge in sim.adjacency.uses(entry.node) {
            let edge = sim.edges[*edge as usize];
            if !results.contains(&edge.result) {
                continue;
            }
            let Some(edge_class) = forward_class(edge.kind) else {
                continue;
            };
            if !self.follows(id, phase, edge_class) {
                continue;
            }
            let link = Link::edge(&edge);
            self.reach_forward(id, &edge, link, class.max(edge_class), phase, queue);
        }
        Ok(())
    }

    /// Follows one use edge of node `id` forward.
    fn reach_forward(
        &mut self,
        id: u32,
        edge: &Edge,
        link: Link,
        class: Class,
        phase: Class,
        queue: &mut VecDeque<Entry>,
    ) {
        let function = self.slice.nodes[id as usize].function;
        let found = Found {
            function,
            node: edge.to,
            link,
        };
        let (child, _) = self.discover(Dir::Forward, found, id, class, phase);
        let target = self.sim(function).nodes[edge.to as usize];
        // A node can be reached over a carrying edge and a stopping one (a
        // select's operand and its selector), in either order: it is a sink
        // and it continues.
        if carries(target.kind, edge.kind) {
            queue.push_back((child, ANY, class));
        } else {
            self.arrive_forward(child, target.kind, edge.kind);
        }
        if target.kind == NodeKind::Call
            && edge.kind == EdgeKind::Argument
            && self.options.interprocedural
            && self.defined(target.index)
        {
            // Each argument slot enters the callee once.
            queue.push_back((child, edge.operand, class));
        }
    }
}
