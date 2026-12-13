//! Whether a traced selector is re-derived each loop iteration or fires once,
//! and the per-site query that combines the traces.
use super::{
    MAX_QUERY_STEPS, Memory, Repeats, Source,
    facts::{Facts, Node, NodeId, Query, SlotKey, Trace},
    priority,
};

impl<'a> Facts<'a> {
    /// A stored value that adds to or subtracts from the slot's prior value,
    /// following at most two local writes. Every write of a followed local
    /// is examined, with no prefix cut; each (local, slot) walk is memoized
    /// and charged to the meter.
    fn slot_advance(&self, value: NodeId, slot: &SlotKey, carrier: Option<u32>, depth: u8) -> bool {
        match self.nodes[value] {
            Node::Bin { op, a, b } if op.ends_with(".add") || op.ends_with(".sub") => {
                self.slot_read(a, slot, carrier) || self.slot_read(b, slot, carrier)
            }
            Node::Local(local) if depth < 2 => {
                let key = (local, slot.clone(), carrier);
                if let Some(advances) = self.slot_advance_memo.borrow().get(&key) {
                    self.meter.charge(1);
                    return *advances;
                }
                // A cycle through this local contributes no advance.
                self.slot_advance_memo
                    .borrow_mut()
                    .insert(key.clone(), false);
                let defs = self.definitions(local);
                self.meter.charge(defs.len() as u64);
                let advances = defs
                    .iter()
                    .any(|(_, def)| self.slot_advance(*def, slot, carrier, depth + 1));
                if self.memory.keep(128 + slot.0.len() as u64) {
                    self.slot_advance_memo.borrow_mut().insert(key, advances);
                }
                advances
            }
            _ => false,
        }
    }

    /// Whether a loop stores an advance of `slot` back, walked once per
    /// (slot, carrier, loop) however many sites read the slot.
    fn stores_back(
        &self,
        slot: &SlotKey,
        carrier: Option<u32>,
        (start, end): (usize, usize),
    ) -> bool {
        let key = (slot.clone(), carrier);
        if !self.loop_store_memo.borrow().contains_key(&key) {
            let mut advanced = Vec::new();
            for (offset, value) in self.stores_for(slot) {
                if !self.meter.charge(1) {
                    break;
                }
                if self.slot_advance(*value, slot, carrier, 0) {
                    advanced.push(*offset);
                }
            }
            if !self
                .memory
                .keep((advanced.capacity() * 8 + 96 + slot.0.len()) as u64)
            {
                return false;
            }
            self.loop_store_memo
                .borrow_mut()
                .insert(key.clone(), advanced);
        }
        let memo = self.loop_store_memo.borrow();
        let offsets = &memo[&key];
        self.meter.charge(32);
        let first = offsets.partition_point(|offset| *offset <= start);
        offsets.get(first).is_some_and(|offset| *offset < end)
    }

    fn slot_read(&self, value: NodeId, slot: &SlotKey, carrier: Option<u32>) -> bool {
        match self.nodes[value] {
            Node::Local(local) => {
                Some(local) == carrier || self.reloaded(local).as_ref() == Some(slot)
            }
            Node::Load { addr, offset, .. } => self.slot_key(addr, offset) == *slot,
            _ => false,
        }
    }

    /// Whether a local has a write strictly inside a loop range. Writes are
    /// recorded in offset order, so this is a binary search.
    fn written_inside(&self, local: u32, (start, end): (usize, usize)) -> bool {
        let defs = self.definitions(local);
        let first = defs.partition_point(|(offset, _)| *offset <= start);
        defs.get(first).is_some_and(|(offset, _)| *offset < end)
    }

    fn repeats(&self, trace: &Trace, site: usize) -> (Repeats, Option<(usize, usize)>) {
        self.meter.charge(32);
        let loops = self.loop_index();
        let Some(index) = loops.at(site) else {
            return (Repeats::Once, None);
        };
        let innermost = loops.ranges[index];
        // A helper advances its own persistent cursor on every call, so a
        // loop around the call re-derives the selector each iteration.
        if trace.helper.is_some() || trace.chained {
            let matching = loops.matching(index, |(start, end)| {
                trace
                    .anchor
                    .is_some_and(|anchor| start < anchor && anchor < end)
            });
            return matching.map_or((Repeats::Unknown, Some(innermost)), |range| {
                (Repeats::Loop, Some(range))
            });
        }
        if !matches!(
            trace.source,
            Source::CursorIndex
                | Source::CursorPointer
                | Source::FrameSlot
                | Source::Constant
                | Source::HandlerAddress
        ) {
            return (Repeats::Unknown, Some(innermost));
        }
        if (trace.source == Source::FrameSlot && trace.slots.is_empty())
            || (trace.source != Source::FrameSlot
                && trace.advancing.is_empty()
                && trace.globals.is_empty())
        {
            return (Repeats::Unknown, Some(innermost));
        }
        let matching = loops.matching(index, |(start, end)| {
            self.meter.charge(32);
            if trace
                .anchor
                .is_some_and(|anchor| !(start < anchor && anchor < end))
            {
                return false;
            }
            match trace.source {
                Source::FrameSlot => trace.slots.iter().any(|(local, slot)| {
                    local.is_none_or(|local| self.written_inside(local, (start, end)))
                        && self.stores_back(slot, *local, (start, end))
                }),
                _ => {
                    trace
                        .advancing
                        .iter()
                        .any(|local| self.written_inside(*local, (start, end)))
                        || trace
                            .globals
                            .iter()
                            .any(|global| self.global_written_inside(*global, (start, end)))
                }
            }
        });
        matching.map_or((Repeats::Unknown, Some(innermost)), |range| {
            (Repeats::Loop, Some(range))
        })
    }

    /// The reaching source that best explains a site: one re-derived in a
    /// loop with a cursor-like selector, then any loop, then by source.
    fn choose(&self, traces: Vec<Trace>, site: usize) -> (Trace, Repeats, Option<(usize, usize)>) {
        let evaluated = traces
            .into_iter()
            .map(|trace| {
                let (repeats, range) = self.repeats(&trace, site);
                (trace, repeats, range)
            })
            .collect::<Vec<_>>();
        let position = evaluated
            .iter()
            .position(|(trace, repeats, _)| *repeats == Repeats::Loop && trace.source.cursor_like())
            .or_else(|| {
                evaluated
                    .iter()
                    .position(|(_, repeats, _)| *repeats == Repeats::Loop)
            })
            .unwrap_or_else(|| {
                let best = evaluated
                    .iter()
                    .map(|(trace, _, _)| priority(trace.source))
                    .max()
                    .unwrap_or(0);
                evaluated
                    .iter()
                    .position(|(trace, _, _)| priority(trace.source) == best)
                    .unwrap_or(0)
            });
        evaluated.into_iter().nth(position).unwrap_or((
            Trace::new(Source::Unknown),
            Repeats::Unknown,
            None,
        ))
    }

    /// Classify one selector under a fresh per-query step budget. A query a
    /// bound cut short, or one in a function that ran out of symbolic nodes,
    /// is an honest unknown, reported through the returned flag.
    /// None when the artifact meter ran out during the query: the site is
    /// then unclassified, not unknown.
    pub(super) fn query(&self, selector: NodeId, site: usize) -> Option<Query> {
        let temporary = Memory::new(self.meter);
        if !temporary.keep(1 << 20) {
            return None;
        }
        self.steps.set(0);
        self.step_limit.set(MAX_QUERY_STEPS);
        self.deepest.set(0);
        self.limited.set(false);
        self.depth_cut.set(false);
        let (traces, _) = self.classify(selector, 0);
        let limited = self.limited.get() || self.nodes_exhausted;
        let (trace, repeats, range) = if limited {
            let trace = Trace::new(Source::Unknown);
            let (repeats, range) = self.repeats(&trace, site);
            (trace, repeats, range)
        } else {
            self.choose(traces, site)
        };
        if self.meter.exhausted() {
            return None;
        }
        Some(Query {
            trace,
            repeats,
            range,
            limited,
        })
    }

    /// The source of a cursor fetch this function returns at a position it
    /// advances itself: a global it advances, or a frame slot it stores back
    /// advanced. A cursor held only in a local starts fresh on every call,
    /// and a second-level lookup is a walk, so neither makes a fetch helper.
    pub(super) fn fetch_summary(&self) -> Option<Source> {
        for &value in self.returns.iter().take(16) {
            self.steps.set(0);
            self.step_limit.set(MAX_QUERY_STEPS);
            self.deepest.set(0);
            self.limited.set(false);
            self.depth_cut.set(false);
            let (traces, _) = self.classify(value, 0);
            if self.limited.get() || self.nodes_exhausted {
                continue;
            }
            for trace in traces {
                if self.persistent(&trace) {
                    return Some(trace.source);
                }
            }
        }
        None
    }

    /// Every value this function returns is a constant: a handler that ends
    /// a threaded chain, such as halt. A function with more returns than a
    /// summary examines is not terminal.
    pub(super) fn terminal(&self) -> bool {
        self.returns.len() <= 16
            && self
                .returns
                .iter()
                .all(|value| matches!(self.nodes[self.strip(*value)], Node::Const(_)))
    }

    /// A cursor fetch whose position outlives one call of this function: a
    /// global it advances, a frame slot it stores back advanced, or a fetch
    /// helper or threaded chain that advances its own.
    pub(super) fn persistent(&self, trace: &Trace) -> bool {
        !trace.through_lookup
            && (trace.helper.is_some()
                || trace.chained
                || match trace.source {
                    Source::CursorIndex | Source::CursorPointer => !trace.globals.is_empty(),
                    Source::FrameSlot => trace
                        .slots
                        .iter()
                        .any(|(carrier, slot)| self.stores_back(slot, *carrier, (0, usize::MAX))),
                    _ => false,
                })
    }
}
