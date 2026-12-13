//! Selector tracing over the facts: locals, loads, stores and globals followed
//! to the source of a dispatch selector under the query's step budget.
use super::{
    Intervals, MAX_ALTERNATIVES, MAX_TRACE_DEPTH, Source,
    facts::{DispatchOp, Facts, Memo, Node, NodeId, SlotKey, Trace, UNKNOWN, preferred},
};
use std::collections::HashMap;

impl<'a> Facts<'a> {
    fn is_const(&self, id: NodeId) -> bool {
        matches!(self.nodes[id], Node::Const(_))
    }

    /// Remove masks, constant offsets and width conversions around a value.
    pub(super) fn strip(&self, mut id: NodeId) -> NodeId {
        for _ in 0..16 {
            match self.nodes[id] {
                Node::Bin { op, a, b }
                    if self.is_const(b) && !op.ends_with(".eq") && !op.ends_with(".ne") =>
                {
                    id = a
                }
                Node::Bin { op, a, b }
                    if self.is_const(a)
                        && [".add", ".and", ".or", ".xor", ".mul"]
                            .iter()
                            .any(|suffix| op.ends_with(suffix)) =>
                {
                    id = b
                }
                Node::Un { op, a } if !op.ends_with("eqz") => id = a,
                _ => break,
            }
        }
        id
    }

    /// Non-constant address terms, marking ones scaled by a constant.
    fn terms(&self, id: NodeId, scaled: bool, out: &mut Vec<(NodeId, bool)>, depth: u8) {
        if depth > 8 || out.len() > 8 {
            out.push((UNKNOWN, scaled));
            return;
        }
        match self.nodes[id] {
            Node::Const(_) => (),
            Node::Bin { op, a, b } if op.ends_with(".add") => {
                self.terms(a, scaled, out, depth + 1);
                self.terms(b, scaled, out, depth + 1);
            }
            Node::Bin { op, a, b }
                if (op.ends_with(".shl") || op.ends_with(".mul")) && self.is_const(b) =>
            {
                self.terms(a, true, out, depth + 1)
            }
            Node::Bin { op, a, b } if op.ends_with(".mul") && self.is_const(a) => {
                self.terms(b, true, out, depth + 1)
            }
            Node::Bin { a, b, .. } if self.is_const(b) => self.terms(a, scaled, out, depth + 1),
            Node::Un { op, a } if !op.ends_with("eqz") => self.terms(a, scaled, out, depth + 1),
            _ => out.push((id, scaled)),
        }
    }

    fn references(&self, id: NodeId, local: u32, depth: u8) -> bool {
        if depth > 6 {
            return false;
        }
        match self.nodes[id] {
            Node::Local(l) => l == local,
            Node::Load { addr, .. } => self.references(addr, local, depth + 1),
            Node::Bin { a, b, .. } => {
                self.references(a, local, depth + 1) || self.references(b, local, depth + 1)
            }
            Node::Un { a, .. } => self.references(a, local, depth + 1),
            _ => false,
        }
    }

    /// Every write of a local. Walking them is charged per step, so a local
    /// with many writes ends in an honest limit, never a silent prefix.
    pub(super) fn definitions(&self, local: u32) -> &[(usize, NodeId)] {
        self.defs.get(&local).map_or(&[], Vec::as_slice)
    }

    /// Masks and width conversions only; constant offsets stay.
    fn strip_masks(&self, mut id: NodeId) -> NodeId {
        for _ in 0..16 {
            match self.nodes[id] {
                Node::Bin { op, a, b }
                    if self.is_const(b)
                        && [".and", ".or", ".xor", ".shr_u", ".shr_s", ".rem_u"]
                            .iter()
                            .any(|suffix| op.ends_with(suffix)) =>
                {
                    id = a
                }
                Node::Un { op, a } if !op.ends_with("eqz") => id = a,
                _ => break,
            }
        }
        id
    }

    /// `local = local ± n`, through masks or width casts. A linked-list step
    /// (`p = p->next`), a pop or a reload is not an arithmetic advance.
    fn advances_itself(&self, def: NodeId, local: u32) -> bool {
        match self.nodes[self.strip_masks(def)] {
            Node::Bin { op, a, b } if op.ends_with(".add") || op.ends_with(".sub") => [a, b]
                .iter()
                .any(|side| matches!(self.nodes[self.strip_masks(*side)], Node::Local(l) if l == local)),
            _ => false,
        }
    }

    /// A local some write advances arithmetically (`pc = pc + n`). Computed
    /// once per local over all of its writes.
    fn advanced(&self, local: u32) -> bool {
        if let Some(advanced) = self.advanced_memo.borrow().get(&local) {
            return *advanced;
        }
        let defs = self.definitions(local);
        self.meter.charge(defs.len() as u64);
        let advanced = defs
            .iter()
            .any(|(_, def)| self.advances_itself(*def, local));
        if self.memory.keep(64) {
            self.advanced_memo.borrow_mut().insert(local, advanced);
        }
        advanced
    }

    /// A global some write in this function advances arithmetically
    /// (`global.set g (global.get g + n)`): a program position that
    /// persists across calls.
    fn advanced_global(&self, global: u32) -> bool {
        let defs = self.global_defs.get(&global).map_or(&[][..], Vec::as_slice);
        self.meter.charge(defs.len() as u64);
        defs.iter().any(|(_, def)| {
            match self.nodes[self.strip_masks(*def)] {
                Node::Bin { op, a, b } if op.ends_with(".add") || op.ends_with(".sub") => [a, b]
                    .iter()
                    .any(|side| matches!(self.nodes[self.strip_masks(*side)], Node::Global(g) if g == global)),
                _ => false,
            }
        })
    }

    /// The advanced global an address term reads, directly or through a
    /// local every write of which copies it (`pc = global.get g`).
    fn global_cursor(&self, term: NodeId) -> Option<u32> {
        match self.nodes[term] {
            Node::Global(global) => self.advanced_global(global).then_some(global),
            Node::Local(local) if local >= self.params => {
                let defs = self.definitions(local);
                self.meter.charge(defs.len() as u64);
                let mut global = None;
                for (_, def) in defs.iter().take(64) {
                    match self.nodes[self.strip(*def)] {
                        Node::Global(g) if global.is_none_or(|known| known == g) => {
                            global = Some(g)
                        }
                        _ => return None,
                    }
                }
                global.filter(|global| defs.len() <= 64 && self.advanced_global(*global))
            }
            _ => None,
        }
    }

    pub(super) fn global_written_inside(&self, global: u32, (start, end): (usize, usize)) -> bool {
        let defs = self.global_defs.get(&global).map_or(&[][..], Vec::as_slice);
        let first = defs.partition_point(|(offset, _)| *offset <= start);
        defs.get(first).is_some_and(|(offset, _)| *offset < end)
    }

    pub(super) fn loop_index(&self) -> &Intervals {
        self.loop_tree
            .get_or_init(|| Intervals::new(self.loops.iter().copied(), self.meter))
    }

    pub(super) fn in_any_loop(&self, offset: usize) -> bool {
        self.meter.charge(32);
        self.loop_index().at(offset).is_some()
    }

    pub(super) fn innermost_loop(&self, offset: Option<usize>) -> Option<(usize, usize)> {
        self.meter.charge(32);
        self.loop_index().innermost(offset?)
    }

    /// One logical trace step against the query's budget, and one unit of
    /// real work on the artifact meter.
    fn step(&self) -> bool {
        let used = self.steps.get();
        if used >= self.step_limit.get() || !self.meter.charge(1) {
            self.limited.set(true);
            return false;
        }
        self.steps.set(used + 1);
        true
    }

    pub(super) fn slot_key(&self, addr: NodeId, offset: u64) -> SlotKey {
        let mut addend = 0i64;
        let mut base = addr;
        for _ in 0..8 {
            match self.nodes[base] {
                Node::Bin { op, a, b } if op.ends_with(".add") => {
                    if let Node::Const(value) = self.nodes[b] {
                        addend = addend.wrapping_add(value);
                        base = a;
                    } else if let Node::Const(value) = self.nodes[a] {
                        addend = addend.wrapping_add(value);
                        base = b;
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
        (self.render(base, 0), offset.wrapping_add(addend as u64))
    }

    /// Stores grouped by the slot they write, built once per function.
    pub(super) fn stores_for(&self, slot: &SlotKey) -> &[(usize, NodeId)] {
        let groups = self.stores_by_slot.get_or_init(|| {
            self.meter.charge(self.stores.len() as u64);
            let mut groups = HashMap::<SlotKey, Vec<(usize, NodeId)>>::new();
            for (offset, addr, store_offset, value) in &self.stores {
                let key = self.slot_key(*addr, *store_offset);
                if !groups.contains_key(&key) && !self.memory.keep(128 + key.0.len() as u64) {
                    break;
                }
                if !self
                    .memory
                    .push(groups.entry(key).or_default(), (*offset, *value))
                {
                    break;
                }
            }
            groups
        });
        groups.get(slot).map_or(&[], Vec::as_slice)
    }

    /// The fixed memory slot a local is reloaded from: one write loads a
    /// field of a stable base (or a constant address), not an indexed or
    /// advancing position, so a loaded opcode is never mistaken for a pc.
    /// Computed once per local.
    pub(super) fn reloaded(&self, local: u32) -> Option<SlotKey> {
        if let Some(slot) = self.reloaded_memo.borrow().get(&local) {
            return slot.clone();
        }
        self.meter.charge(self.definitions(local).len() as u64);
        let slot = self.definitions(local).iter().find_map(|(_, def)| {
            let Node::Load { addr, offset, .. } = self.nodes[self.strip(*def)] else {
                return None;
            };
            let mut terms = Vec::new();
            self.terms(addr, false, &mut terms, 0);
            let stable = match terms.as_slice() {
                [] => true,
                [(term, false)] => match self.nodes[*term] {
                    Node::Local(base) => base != local && !self.advanced(base),
                    Node::Global(_) => true,
                    _ => false,
                },
                _ => false,
            };
            stable.then(|| self.slot_key(addr, offset))
        });
        if self
            .memory
            .keep(96 + slot.as_ref().map_or(0, |slot| slot.0.len()) as u64)
        {
            self.reloaded_memo.borrow_mut().insert(local, slot.clone());
        }
        slot
    }

    fn reach(&self, depth: u8) {
        if depth > self.deepest.get() {
            self.deepest.set(depth);
        }
    }

    /// Every source that can reach a value, one alternative per producing
    /// write. The flag is true when a cycle cut the trace short; such
    /// results are never memoized. A depth, step or alternatives bound sets
    /// `limited`, which turns the whole query into an honest unknown.
    pub(super) fn classify(&self, id: NodeId, depth: u8) -> (Vec<Trace>, bool) {
        self.reach(depth);
        if depth > MAX_TRACE_DEPTH {
            self.limited.set(true);
            self.depth_cut.set(true);
            return (vec![Trace::new(Source::Unknown)], true);
        }
        if !self.step() {
            return (vec![Trace::new(Source::Unknown)], true);
        }
        let core = self.strip(id);
        match self.nodes[core] {
            Node::Const(_) => (vec![Trace::new(Source::Constant)], false),
            Node::Local(local) => self.local(local, depth),
            Node::Load { .. } => self.load(core, depth),
            Node::Call { callee: None, at } => {
                let mut trace = Trace::new(Source::HandlerAddress);
                trace.anchor = Some(at);
                let call = self
                    .dispatch
                    .binary_search_by_key(&at, |dispatch| dispatch.offset)
                    .ok()
                    .and_then(|position| match self.dispatch[position].op {
                        DispatchOp::CallIndirect { table, ty, .. } => Some((table, ty)),
                        DispatchOp::BrTable { .. } => None,
                    });
                match call.and_then(|call| self.chains.get(&call)) {
                    Some(Some(source)) => {
                        trace.source = *source;
                        trace.chained = true;
                    }
                    // Too many reachable handlers to prove: an honest limit.
                    Some(None) => self.limited.set(true),
                    None => (),
                }
                (vec![trace], false)
            }
            Node::Call {
                callee: Some(callee),
                at,
            } => {
                let mut trace = Trace::new(Source::Unknown);
                if let Some(source) = self.fetchers.get(&callee) {
                    trace.source = *source;
                    trace.helper = Some(callee);
                    trace.anchor = Some(at);
                }
                (vec![trace], false)
            }
            _ => (vec![Trace::new(Source::Unknown)], false),
        }
    }

    fn local(&self, local: u32, depth: u8) -> (Vec<Trace>, bool) {
        let memo = self.local_memo.borrow().get(&local).cloned();
        if let Some(memo) = memo {
            // Replay what computing it fresh would cost here.
            self.reach(depth.saturating_add(memo.height));
            if depth.saturating_add(memo.height) > MAX_TRACE_DEPTH {
                self.limited.set(true);
                self.depth_cut.set(true);
                return (vec![Trace::new(Source::Unknown)], true);
            }
            let used = self.steps.get();
            if used.saturating_add(memo.cost) >= self.step_limit.get()
                && (memo.exhausted || used.saturating_add(memo.cost) > self.step_limit.get())
            {
                self.steps.set(self.step_limit.get());
                self.limited.set(true);
                return (vec![Trace::new(Source::Unknown)], true);
            }
            if !memo.exhausted {
                // The meter sees only the lookup this hit performs.
                self.meter.charge(1 + memo.traces.len() as u64);
                self.steps.set(used + memo.cost);
                return (memo.traces, false);
            }
        }
        if self.in_progress.borrow().contains(&local) {
            return (vec![Trace::new(Source::Unknown)], true);
        }
        let outer_deepest = self.deepest.replace(depth);
        let outer_limited = self.limited.replace(false);
        let outer_depth_cut = self.depth_cut.replace(false);
        let before = self.steps.get();
        self.in_progress.borrow_mut().push(local);
        let (traces, provisional) = self.local_uncached(local, depth);
        self.in_progress.borrow_mut().pop();
        let height = self.deepest.get() - depth;
        let limited = self.limited.get();
        let depth_cut = self.depth_cut.get();
        // A cycle or the depth bound depends on where the query started, so
        // only budget-independent outcomes and budget exhaustion are kept.
        if !depth_cut
            && (!provisional || limited)
            && self.memory.keep(
                128 + traces
                    .iter()
                    .map(|trace| {
                        256 + trace.advancing.capacity() as u64 * 4
                            + trace
                                .slots
                                .iter()
                                .map(|(_, slot)| 64 + slot.0.len() as u64)
                                .sum::<u64>()
                    })
                    .sum::<u64>(),
            )
        {
            self.local_memo.borrow_mut().insert(
                local,
                Memo {
                    traces: traces.clone(),
                    cost: self.steps.get() - before,
                    height,
                    exhausted: limited,
                },
            );
        }
        self.deepest.set(outer_deepest.max(self.deepest.get()));
        self.limited.set(outer_limited || limited);
        self.depth_cut.set(outer_depth_cut || depth_cut);
        (traces, provisional || limited)
    }

    fn local_uncached(&self, local: u32, depth: u8) -> (Vec<Trace>, bool) {
        let defs = self.definitions(local);
        let parameter = local < self.params;
        let mut traces: Vec<Trace> = Vec::new();
        let mut provisional = false;
        // The incoming argument reaches every use the function does not
        // overwrite first; without flow order it is always an alternative.
        if parameter {
            traces.push(Trace::new(Source::CallArgument));
        } else if defs.is_empty() {
            traces.push(Trace::new(Source::Constant));
        }
        for (at, def) in defs {
            if !self.step() {
                provisional = true;
                break;
            }
            // An advance (`pc + 1`), a normalization (`key & 255`) or another
            // self-derived write adds no new value source.
            if self.advances_itself(*def, local)
                || matches!(self.nodes[self.strip(*def)], Node::Local(l) if l == local)
                || self.references(*def, local, 0)
            {
                continue;
            }
            let (sources, cut) = self.classify(*def, depth + 1);
            provisional |= cut;
            for mut trace in sources {
                if trace.anchor.is_none() {
                    trace.anchor = Some(*at);
                }
                trace.definition = Some(*def);
                match trace.source {
                    Source::Constant => {
                        trace.advancing = vec![local];
                        trace.anchor = Some(*at);
                    }
                    Source::HandlerAddress => trace.advancing.push(local),
                    _ => (),
                }
                // Constant and handler writes differ only by where they land:
                // one per enclosing loop explains every repeat decision.
                let merges = matches!(trace.source, Source::Constant | Source::HandlerAddress);
                let duplicate = traces.iter().any(|known| {
                    known.source == trace.source
                        && known.through_lookup == trace.through_lookup
                        && if merges {
                            self.innermost_loop(known.anchor) == self.innermost_loop(trace.anchor)
                                && known.anchor.is_some() == trace.anchor.is_some()
                        } else {
                            known.anchor == trace.anchor
                        }
                });
                if duplicate {
                    continue;
                }
                if traces.len() >= MAX_ALTERNATIVES {
                    self.limited.set(true);
                    break;
                }
                traces.push(trace);
            }
        }
        // Constant writes inside a loop make the argument only the seed of a
        // flattened state machine. Outside loops they are guards or defaults.
        if parameter
            && traces.iter().any(|trace| {
                trace.source == Source::Constant
                    && trace.anchor.is_some_and(|at| self.in_any_loop(at))
            })
        {
            traces.retain(|trace| trace.source != Source::CallArgument);
        }
        if traces.is_empty() {
            traces.push(Trace::new(Source::Unknown));
        }
        (traces, provisional)
    }

    fn load(&self, core: NodeId, depth: u8) -> (Vec<Trace>, bool) {
        let Node::Load {
            addr, offset, at, ..
        } = self.nodes[core]
        else {
            return (vec![Trace::new(Source::Unknown)], false);
        };
        let mut terms = Vec::new();
        self.terms(addr, false, &mut terms, 0);
        let mut trace = Trace::new(Source::Unknown);
        trace.anchor = Some(at);
        let mut provisional = false;
        let locals = terms
            .iter()
            .filter_map(|(term, _)| match self.nodes[*term] {
                Node::Local(local) => Some(local),
                _ => None,
            })
            .collect::<Vec<_>>();
        // A scaled loaded value or non-advancing local indexes a table in
        // memory (a handler-pointer or remap table). The selector is that
        // inner value, read through a lookup.
        if let Some((inner, _)) = terms.iter().find(|(term, scaled)| {
            *scaled
                && match self.nodes[*term] {
                    Node::Load { .. } => true,
                    Node::Local(local) => !self.advanced(local),
                    _ => false,
                }
        }) {
            let (mut inner, cut) = self.classify(*inner, depth + 1);
            provisional |= cut;
            if inner.iter().any(|trace| trace.source != Source::Unknown) {
                for trace in &mut inner {
                    trace.through_lookup |= trace.source.cursor_like();
                }
                return (inner, provisional);
            }
        }
        let advanced = locals
            .iter()
            .copied()
            .filter(|local| self.advanced(*local))
            .collect::<Vec<_>>();
        if !advanced.is_empty() {
            trace.source = if terms.len() >= 2 {
                Source::CursorIndex
            } else {
                Source::CursorPointer
            };
            trace.advancing = advanced;
            return (vec![trace], provisional);
        }
        let globals = terms
            .iter()
            .filter_map(|(term, _)| self.global_cursor(*term))
            .collect::<Vec<_>>();
        if !globals.is_empty() {
            trace.source = if terms.len() >= 2 {
                Source::CursorIndex
            } else {
                Source::CursorPointer
            };
            trace.globals = globals;
            return (vec![trace], provisional);
        }
        // A pc reloaded from a saved slot before each fetch: frame_slot.
        let reloaded = locals
            .iter()
            .filter_map(|local| Some((Some(*local), self.reloaded(*local)?)))
            .collect::<Vec<_>>();
        if !reloaded.is_empty() {
            trace.source = Source::FrameSlot;
            trace.slots = reloaded;
            return (vec![trace], provisional);
        }
        if let Some((term, _)) = terms
            .iter()
            .find(|(term, _)| matches!(self.nodes[*term], Node::Load { .. }))
            && let Node::Load {
                addr: inner,
                offset: inner_offset,
                ..
            } = self.nodes[*term]
        {
            // A pointer loaded from memory, then dereferenced.
            trace.source = Source::FrameSlot;
            trace.slots = vec![(None, self.slot_key(inner, inner_offset))];
            return (vec![trace], provisional);
        }
        if terms.len() >= 2 {
            // A table read at an index nothing advances is a lookup, not a
            // cursor: its source is the source of the index values. An index
            // loaded at a cursor makes a second-level lookup.
            let mut sources = Vec::new();
            for (term, _) in &terms {
                match self.nodes[*term] {
                    Node::Local(local) => {
                        let (alternatives, cut) = self.local(local, depth + 1);
                        provisional |= cut;
                        let best = preferred(&alternatives);
                        if best.source.cursor_like() {
                            let mut lookup = best;
                            lookup.through_lookup = true;
                            return (vec![lookup], provisional);
                        }
                        sources.push(best.source);
                    }
                    Node::Global(_) => (),
                    _ => sources.push(Source::Unknown),
                }
            }
            trace.source = if sources.iter().all(|source| *source == Source::CallArgument) {
                Source::CallArgument
            } else if sources
                .iter()
                .all(|source| matches!(source, Source::CallArgument | Source::Constant))
            {
                trace.advancing = locals;
                Source::Constant
            } else {
                Source::Unknown
            };
            if trace.source == Source::CallArgument {
                trace.anchor = None;
            }
            return (vec![trace], provisional);
        }
        if terms
            .iter()
            .all(|(term, _)| matches!(self.nodes[*term], Node::Local(_) | Node::Global(_)))
        {
            // A field of an object or a fixed memory slot.
            trace.source = Source::FrameSlot;
            trace.slots = vec![(None, self.slot_key(addr, offset))];
        }
        (vec![trace], provisional)
    }
}
