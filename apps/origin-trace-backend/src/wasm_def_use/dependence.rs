//! `control` edges from the post-dominator tree of the body's basic
//! blocks: into each join from the decisions its paths depend on, and into
//! each decision from the decisions it depends on.
use super::{EdgeKind, NONE, NodeKind, Sim, Value, Via, WHAT};
use crate::error::{Result, check_cancelled};
use wasmparser::FunctionBody;

impl Sim<'_, '_> {
    /// `control` edges: into each join from the decisions its incoming
    /// paths depend on (and from the incoming branch itself when it is
    /// conditional), and into each decision from the decisions it depends
    /// on, so a backward walk from a join reaches the selector that chose
    /// it and everything that decided that.
    pub(super) fn control_edges(&mut self, body: &FunctionBody<'_>) -> Result<()> {
        let flow = crate::wasm_graph::control_flow(body, self.cancelled)?;
        let dependences = crate::control_dependence::dependences(&flow, self.cancelled)?;
        let simulated = self.instructions.len() as u32;
        let decision = |sim: &Self, instruction: u32| -> Option<u32> {
            let node = *sim.instruction_nodes.get(instruction as usize)?;
            (node != NONE && sim.nodes[node as usize].kind == NodeKind::Branch).then_some(node)
        };
        let last_of = |block: u32| -> u32 {
            flow.leaders
                .get(block as usize + 1)
                .map_or(simulated.saturating_sub(1), |next| next - 1)
        };
        let instruction_at = |sim: &Self, offset: u32| -> Option<u32> {
            sim.instructions
                .binary_search(&offset)
                .ok()
                .map(|i| i as u32)
        };
        let mut pairs: Vec<(u32, u32)> = Vec::new();
        for position in 0..self.edges.len() {
            if position & 4095 == 0 {
                check_cancelled(self.cancelled, WHAT)?;
            }
            let edge = self.edges[position];
            if edge.kind != EdgeKind::Merge || edge.via_offset == NONE {
                continue;
            }
            let Some(at) = instruction_at(self, edge.via_offset) else {
                continue;
            };
            // The path's last instruction: a fallthrough or loop entry ends
            // just before the `end` or `loop` that names it.
            let transfer = match edge.via {
                Via::Fallthrough | Via::Entry => at.saturating_sub(1),
                _ => at,
            };
            if transfer >= simulated {
                continue;
            }
            if matches!(edge.via, Via::BrIf | Via::BrTable | Via::IfFalse)
                && let Some(node) = decision(self, at)
            {
                pairs.push((edge.to, node));
            }
            for block in dependences.of(flow.block_of(transfer)) {
                if let Some(node) = decision(self, last_of(*block)) {
                    pairs.push((edge.to, node));
                }
            }
        }
        for block in 0..flow.leaders.len() as u32 {
            let Some(own) = decision(self, last_of(block)) else {
                continue;
            };
            for other in dependences.of(block) {
                if let Some(node) = decision(self, last_of(*other))
                    && node != own
                {
                    pairs.push((own, node));
                }
            }
        }
        pairs.sort_unstable();
        pairs.dedup();
        for (to, from) in pairs {
            let at = self.nodes[from as usize].offset;
            self.edge(Value::of(from), to, 0, EdgeKind::Control, Via::None, at);
        }
        Ok(())
    }
}
