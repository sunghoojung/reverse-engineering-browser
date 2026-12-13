//! The walk itself: function slots and callee entry, discovery of each
//! reached node, the phase queues and the rule for reopening a node in a
//! later phase.
use super::{
    ANY, Class, Dir, Entry, Found, Function, Link, LinkKind, Roots, SliceNode, WHAT, Walker,
};
use crate::error::{Result, check_cancelled};
use crate::wasm_def_use::{EdgeKind, NONE, NodeKind, Simulation};
use crate::wasm_summaries::Mask;
use std::collections::VecDeque;
use std::sync::Arc;

/// Whether a value reaching `kind` over `edge` keeps flowing on as itself.
pub(super) fn carries(kind: NodeKind, edge: EdgeKind) -> bool {
    match kind {
        NodeKind::Operation
        | NodeKind::LocalSet
        | NodeKind::LocalTee
        | NodeKind::LocalGet
        | NodeKind::Phi
        | NodeKind::MemoryCell => true,
        NodeKind::Select => edge == EdgeKind::Operand,
        NodeKind::Load => matches!(edge, EdgeKind::ForwardedStore | EdgeKind::MemoryMay),
        NodeKind::GlobalGet => edge == EdgeKind::ForwardedGlobal,
        _ => false,
    }
}

impl Walker<'_> {
    pub(super) fn slot_for(&mut self, function: u32, sim: Arc<Simulation>) -> u32 {
        if let Some(slot) = self.slots.get(&function) {
            return *slot;
        }
        let slot = self.slice.functions.len() as u32;
        self.slice.functions.push(Function::new(function, sim));
        self.slots.insert(function, slot);
        slot
    }

    /// The slot of a callee, entering it if its body can be simulated. A
    /// refusal is noted by the provider and the call stays opaque.
    pub(super) fn callee(&mut self, function: u32) -> Result<Option<u32>> {
        if let Some(slot) = self.slots.get(&function) {
            return Ok(Some(*slot));
        }
        if self.refused.contains(&function) {
            return Ok(None);
        }
        match self.provider.simulation(function)? {
            Some(sim) => Ok(Some(self.slot_for(function, sim))),
            None => {
                self.refused.insert(function);
                Ok(None)
            }
        }
    }

    pub(super) fn sim(&self, slot: u32) -> &Arc<Simulation> {
        &self.slice.functions[slot as usize].sim
    }

    pub(super) fn defined(&self, function: u32) -> bool {
        function >= self.provider.imported_functions()
    }

    fn tick(&mut self) -> Result<()> {
        self.steps += 1;
        if self.steps & 4095 == 0 {
            check_cancelled(self.cancelled, WHAT)?;
        }
        Ok(())
    }

    /// Records a node reached in `dir` in `phase` unless it was reached
    /// already; returns its id and whether it is new.
    pub(super) fn discover(
        &mut self,
        dir: Dir,
        found: Found,
        parent: u32,
        class: Class,
        phase: Class,
    ) -> (u32, bool) {
        let side = usize::from(dir == Dir::Forward);
        {
            let function = &mut self.slice.functions[found.function as usize];
            if function.visited[side].is_empty() {
                function.visited[side] = vec![NONE; function.sim.nodes.len()];
            }
            let known = function.visited[side][found.node as usize];
            if known != NONE {
                return (known, false);
            }
        }
        let id = self.slice.nodes.len() as u32;
        self.slice.functions[found.function as usize].visited[side][found.node as usize] = id;
        let kind = self.sim(found.function).nodes[found.node as usize].kind;
        let transport = matches!(
            kind,
            NodeKind::LocalGet | NodeKind::LocalSet | NodeKind::LocalTee
        ) && parent != NONE;
        self.slice.nodes.push(SliceNode {
            function: found.function,
            node: found.node,
            parent,
            link: found.link,
            dir,
            class,
            seed: parent == NONE,
            whole: false,
            source: false,
            sink: false,
            boundary: false,
            transport,
        });
        self.discovered.push(phase as u8);
        self.done.push(0);
        if parent == NONE {
            self.slice.seeds.push(id);
        }
        (id, true)
    }

    pub(super) fn walk(&mut self, seed_slot: u32, roots: Roots) -> Result<()> {
        let backward = self.options.direction.backward();
        let forward = self.options.direction.forward();
        let mut back: VecDeque<Entry> = VecDeque::new();
        let mut fore: VecDeque<Entry> = VecDeque::new();
        let sim = self.sim(seed_slot).clone();
        for node in &roots.nodes {
            let found = Found {
                function: seed_slot,
                node: *node,
                link: Link::ROOT,
            };
            let (id, _) = self.discover(Dir::Seed, found, NONE, Class::Value, Class::Value);
            // Walked as a whole instruction unless one operand was named.
            self.slice.nodes[id as usize].whole = roots.values.is_empty();
            // A local seed's parameter or zero value is also where the local's
            // value comes from.
            if matches!(
                sim.nodes[*node as usize].kind,
                NodeKind::Param | NodeKind::LocalInit
            ) {
                self.slice.nodes[id as usize].source = true;
            }
            if roots.values.is_empty() {
                if backward {
                    back.push_back((id, ANY, Class::Value));
                }
                if forward {
                    fore.push_back((id, ANY, Class::Value));
                }
            } else {
                // An operand seed: the walk starts from the operand's value
                // alone, never from the instruction's other operands or its
                // own results.
                self.done[id as usize] = 0xff;
                if backward && let Some(edge) = roots.operand_edge {
                    let edge = sim.edges[edge as usize];
                    self.reach_backward(id, &edge, Class::Value, Class::Value, &mut back);
                }
            }
        }
        // Rooted values: the operand's producer, or the producers of a
        // nodeless instruction's operands. Without a seed node they are the
        // seeds themselves.
        let root = self.slice.seeds.first().copied().unwrap_or(NONE);
        for value in &roots.values {
            let link = Link::plain(LinkKind::Edge(EdgeKind::Operand), 0, value.result as u16);
            if backward {
                let found = Found {
                    function: seed_slot,
                    node: value.node,
                    link,
                };
                let (id, new) =
                    self.discover(Dir::Backward, found, root, Class::Value, Class::Value);
                if new {
                    self.ends_backward(id);
                    back.push_back((id, value.result as u16, Class::Value));
                }
            }
            if forward {
                let found = Found {
                    function: seed_slot,
                    node: value.node,
                    link,
                };
                let (id, new) =
                    self.discover(Dir::Forward, found, root, Class::Value, Class::Value);
                if new {
                    let mut mask = Mask::empty(0);
                    mask.set(value.result);
                    self.carried.insert(id, mask);
                    fore.push_back((id, ANY, Class::Value));
                }
            }
        }
        for phase in Class::ALL {
            if phase == Class::Control && !self.options.control {
                break;
            }
            if backward {
                self.phase_backward(phase, &mut back)?;
            }
            // Forward, an address operand carries the value to its read or
            // write as the value itself: only may edges open a later phase.
            if forward && matches!(phase, Class::Value | Class::MemoryMay) {
                self.phase_forward(phase, &mut fore)?;
            }
        }
        Ok(())
    }

    /// One backward phase: every node reached so far expands its edges of
    /// `phase`'s class; nodes reached in this phase expand every class up to
    /// it. Each (node, class) pair is expanded once over the whole walk.
    fn phase_backward(&mut self, phase: Class, queue: &mut VecDeque<Entry>) -> Result<()> {
        if phase != Class::Value {
            for id in 0..self.slice.nodes.len() as u32 {
                let node = self.slice.nodes[id as usize];
                if node.dir != Dir::Forward {
                    queue.push_back((id, ANY, node.class));
                }
            }
        }
        while let Some((id, slot, class)) = queue.pop_front() {
            self.tick()?;
            if slot == ANY {
                let bit = 1u8 << (phase as u8);
                if self.done[id as usize] & bit != 0 {
                    continue;
                }
                self.done[id as usize] |= bit;
            }
            self.expand_backward(id, slot, class, phase, queue)?;
        }
        Ok(())
    }

    fn phase_forward(&mut self, phase: Class, queue: &mut VecDeque<Entry>) -> Result<()> {
        if phase != Class::Value {
            for id in 0..self.slice.nodes.len() as u32 {
                let node = self.slice.nodes[id as usize];
                if node.dir != Dir::Backward {
                    queue.push_back((id, ANY, node.class));
                }
            }
        }
        while let Some((id, slot, class)) = queue.pop_front() {
            self.tick()?;
            if slot == ANY {
                let bit = 16u8 << (phase as u8);
                if self.done[id as usize] & bit != 0 {
                    continue;
                }
                self.done[id as usize] |= bit;
            }
            self.expand_forward(id, slot, class, phase, queue)?;
        }
        Ok(())
    }

    /// An operand seed's instruction starts the walk from that operand alone.
    /// Reached again backward as a producer, it opens for expansion like any
    /// node reached in this phase. True the first time.
    pub(super) fn reopen(&mut self, id: u32, phase: Class) -> bool {
        let node = self.slice.nodes[id as usize];
        if !node.seed || node.whole || self.done[id as usize] & 0x0f != 0x0f {
            return false;
        }
        self.done[id as usize] &= 0xf0;
        self.discovered[id as usize] = phase as u8;
        true
    }

    /// Whether an edge of `class` is followed from node `id` in `phase`: a
    /// node reached in this phase follows every class up to it, an older
    /// node only the phase's own.
    pub(super) fn follows(&self, id: u32, phase: Class, class: Class) -> bool {
        if self.discovered[id as usize] == phase as u8 {
            class <= phase
        } else {
            class == phase
        }
    }
}
