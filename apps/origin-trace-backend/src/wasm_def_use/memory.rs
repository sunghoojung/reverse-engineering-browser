//! Memory: exact store-to-load forwarding within a basic block, address
//! keys, and the `memory_cell` nodes that join every load and store of one
//! address key as possible flow.
use super::{Cell, EdgeKind, NONE, NodeKind, Sim, Value, Via};
use std::collections::{BTreeMap, HashMap};
use wasmparser::Operator;

/// The constant base of an absolute address key.
pub const ABSOLUTE: Value = Value {
    node: NONE,
    result: NONE,
};

/// A store a later load of the same address may read exactly.
#[derive(Clone, Copy)]
struct Fact {
    /// Full-width type class (`i32`, `i64`, `f32`, `f64`, `v128`).
    class: u8,
    width: u8,
    value: Value,
    at: u32,
}

/// Exact store facts of the current basic block, grouped by memory, base
/// and displacement. A store through one group may write any address
/// another group names (another base can hold any address, and a different
/// displacement can wrap onto it), so at most one group per memory holds
/// facts; stores in the same group at other offsets keep each other's.
#[derive(Default)]
pub(super) struct Facts {
    groups: Vec<(u32, Value, u64, BTreeMap<u64, Fact>)>,
}

impl Facts {
    pub(super) fn clear(&mut self) {
        self.groups.clear();
    }
    /// A store of `cell.width` bytes at `cell`; a full-width one (`fact`:
    /// its type class, value and offset) is kept for later loads.
    fn store(&mut self, cell: &Cell, fact: Option<(u8, Value, u32)>) {
        self.groups.retain(|(memory, base, displacement, _)| {
            *memory != cell.memory || (*base == cell.base && *displacement == cell.displacement)
        });
        let position = match self
            .groups
            .iter()
            .position(|(memory, _, _, _)| *memory == cell.memory)
        {
            Some(position) => position,
            None => {
                self.groups
                    .push((cell.memory, cell.base, cell.displacement, BTreeMap::new()));
                self.groups.len() - 1
            }
        };
        let facts = &mut self.groups[position].3;
        let (offset, width) = (cell.offset, cell.width);
        let end = offset.saturating_add(u64::from(width));
        // A fact is at most 16 bytes wide, so only those starting within 15
        // bytes before this store can reach into it.
        let overwritten: Vec<u64> = facts
            .range(offset.saturating_sub(15)..end)
            .filter(|(start, held)| start.saturating_add(u64::from(held.width)) > offset)
            .map(|(start, _)| *start)
            .collect();
        for start in overwritten {
            facts.remove(&start);
        }
        if let Some((class, value, at)) = fact {
            facts.insert(
                offset,
                Fact {
                    class,
                    width,
                    value,
                    at,
                },
            );
        }
    }
    fn load(&self, cell: &Cell, class: u8) -> Option<Fact> {
        self.groups
            .iter()
            .find(|(memory, base, displacement, _)| {
                *memory == cell.memory && *base == cell.base && *displacement == cell.displacement
            })
            .and_then(|(_, _, _, facts)| facts.get(&cell.offset))
            .filter(|fact| fact.class == class && fact.width == cell.width)
            .copied()
    }
}

/// One plain load or store, for memory cells.
pub(super) struct Access {
    node: u32,
    instruction: u32,
    store: bool,
    cell: Cell,
    /// A store's value.
    value: Value,
    /// The outermost loop around the access, `NONE` outside loops.
    outer: u32,
}

/// A plain load or store: whether it stores, its width, its full-width type
/// class (for exact forwarding), its memory and its static offset. Atomic
/// accesses take part in memory cells only.
fn access(op: &Operator<'_>) -> Option<(bool, u8, Option<u8>, u32, u64)> {
    use Operator as O;
    let (store, width, class, memarg) = match op {
        O::I32Load { memarg } => (false, 4, Some(0), memarg),
        O::I64Load { memarg } => (false, 8, Some(1), memarg),
        O::F32Load { memarg } => (false, 4, Some(2), memarg),
        O::F64Load { memarg } => (false, 8, Some(3), memarg),
        O::V128Load { memarg } => (false, 16, Some(4), memarg),
        O::I32Load8S { memarg }
        | O::I32Load8U { memarg }
        | O::I64Load8S { memarg }
        | O::I64Load8U { memarg }
        | O::I32AtomicLoad8U { memarg }
        | O::I64AtomicLoad8U { memarg } => (false, 1, None, memarg),
        O::I32Load16S { memarg }
        | O::I32Load16U { memarg }
        | O::I64Load16S { memarg }
        | O::I64Load16U { memarg }
        | O::I32AtomicLoad16U { memarg }
        | O::I64AtomicLoad16U { memarg } => (false, 2, None, memarg),
        O::I64Load32S { memarg }
        | O::I64Load32U { memarg }
        | O::I32AtomicLoad { memarg }
        | O::I64AtomicLoad32U { memarg } => (false, 4, None, memarg),
        O::I64AtomicLoad { memarg } => (false, 8, None, memarg),
        O::I32Store { memarg } => (true, 4, Some(0), memarg),
        O::I64Store { memarg } => (true, 8, Some(1), memarg),
        O::F32Store { memarg } => (true, 4, Some(2), memarg),
        O::F64Store { memarg } => (true, 8, Some(3), memarg),
        O::V128Store { memarg } => (true, 16, Some(4), memarg),
        O::I32Store8 { memarg }
        | O::I64Store8 { memarg }
        | O::I32AtomicStore8 { memarg }
        | O::I64AtomicStore8 { memarg } => (true, 1, None, memarg),
        O::I32Store16 { memarg }
        | O::I64Store16 { memarg }
        | O::I32AtomicStore16 { memarg }
        | O::I64AtomicStore16 { memarg } => (true, 2, None, memarg),
        O::I64Store32 { memarg }
        | O::I32AtomicStore { memarg }
        | O::I64AtomicStore32 { memarg } => (true, 4, None, memarg),
        O::I64AtomicStore { memarg } => (true, 8, None, memarg),
        _ => return None,
    };
    Some((store, width, class, memarg.memory, memarg.offset))
}

fn atomic(op: &Operator<'_>) -> bool {
    crate::wasm::mnemonic(op).contains(".atomic")
}

impl Sim<'_, '_> {
    /// The address key of `value`: a base value and a displacement, or
    /// `ABSOLUTE` and the constant address. `local.get` and `local.tee` read
    /// through to the definition, and an add of a constant moves the
    /// displacement, so every `local.get regs; i32.load offset=16` of one
    /// definition of `regs` names one key. Keys are kept per node, so a chain
    /// is walked once.
    fn address_key(&mut self, value: Value) -> (Value, u64) {
        let mut chain: Vec<(u32, u64)> = Vec::new();
        let mut current = value;
        let mut total = 0u64;
        // The address type's wrap, from the first add met; a chain is one type.
        let mut mask = u64::MAX;
        let key = loop {
            if current.node == NONE {
                break (current, total);
            }
            if let Some((base, displacement)) = self.keys.get(&current.node) {
                break (*base, total.wrapping_add(*displacement));
            }
            let node = self.nodes[current.node as usize];
            match node.kind {
                NodeKind::Const => break (ABSOLUTE, total.wrapping_add(node.constant())),
                NodeKind::LocalGet | NodeKind::LocalTee if node.instruction != NONE => {
                    chain.push((current.node, total));
                    current = self.inputs[self.input_start[node.instruction as usize] as usize];
                }
                NodeKind::Operation => match self.adds.get(&current.node).copied() {
                    Some((other, bits, wrap)) => {
                        chain.push((current.node, total));
                        if mask == u64::MAX {
                            mask = wrap;
                        }
                        total = total.wrapping_add(bits);
                        current = other;
                    }
                    None => break (current, total),
                },
                _ => break (current, total),
            }
        };
        let key = (key.0, key.1 & mask);
        for (node, before) in chain {
            self.keys
                .insert(node, (key.0, key.1.wrapping_sub(before) & mask));
        }
        key
    }

    /// Exact forwarding and the cell record of one load or store node.
    pub(super) fn memory_access(
        &mut self,
        op: &Operator<'_>,
        kind: NodeKind,
        node: u32,
        index: u32,
        offset: u32,
        args: &[Value],
    ) {
        let Some((store, width, class, memory, static_offset)) = access(op) else {
            // A lane store or another shape no key describes may change any
            // address of its memory.
            if kind == NodeKind::Store {
                self.facts.clear();
            }
            return;
        };
        let Some(address) = args.first().copied() else {
            return;
        };
        let (base, displacement) = self.address_key(address);
        let cell = Cell {
            memory,
            base,
            displacement,
            offset: static_offset,
            width,
        };
        let atomic = atomic(op);
        let outer = self.loops.first().copied().unwrap_or(NONE);
        if store {
            let value = args
                .get(1)
                .copied()
                .map_or(ABSOLUTE, |v| self.materialize(v));
            if atomic {
                self.facts.clear();
            } else {
                self.facts
                    .store(&cell, class.map(|class| (class, value, offset)));
            }
            if self.settings.cells {
                self.accesses.push(Access {
                    node,
                    instruction: index,
                    store: true,
                    cell,
                    value,
                    outer,
                });
            }
            return;
        }
        if let Some(class) = class
            && !atomic
            && let Some(fact) = self.facts.load(&cell, class)
        {
            // Proven: nothing between may have written these bytes.
            self.edge(
                fact.value,
                node,
                1,
                EdgeKind::ForwardedStore,
                Via::Store,
                fact.at,
            );
            return;
        }
        if self.settings.cells {
            self.accesses.push(Access {
                node,
                instruction: index,
                store: false,
                cell,
                value: ABSOLUTE,
                outer,
            });
        }
    }

    /// One `memory_cell` node per address key with both stores and loads.
    /// A load joins the cell only when one of the key's stores comes before
    /// it or sits in the same outermost loop, since otherwise no path from a
    /// store reaches it. The edges are `memory_may`: a store through another
    /// base can alias the same bytes, so a cell is possible flow.
    pub(super) fn memory_cells(&mut self) -> Vec<Cell> {
        let mut groups: HashMap<Cell, Vec<u32>> = HashMap::new();
        for (position, access) in self.accesses.iter().enumerate() {
            groups.entry(access.cell).or_default().push(position as u32);
        }
        let mut keyed: Vec<(Cell, Vec<u32>)> = groups.into_iter().collect();
        // Creation order follows the body, so ids are deterministic.
        keyed.sort_by_key(|(_, members)| members[0]);
        let mut cells = Vec::new();
        for (cell, members) in keyed {
            if !self.tick(members.len() as u64) {
                break;
            }
            let stores: Vec<u32> = members
                .iter()
                .copied()
                .filter(|member| self.accesses[*member as usize].store)
                .collect();
            if stores.is_empty() {
                continue;
            }
            let first_store = self.accesses[stores[0] as usize].instruction;
            let store_at: Vec<u32> = stores
                .iter()
                .map(|member| self.accesses[*member as usize].instruction)
                .collect();
            let loads: Vec<u32> = members
                .iter()
                .copied()
                .filter(|member| {
                    let load = &self.accesses[*member as usize];
                    if load.store {
                        return false;
                    }
                    if first_store < load.instruction {
                        return true;
                    }
                    load.outer != NONE && {
                        let end = self.loop_ends.get(&load.outer).copied().unwrap_or(NONE);
                        let from = store_at.partition_point(|at| *at < load.outer);
                        store_at.get(from).is_some_and(|at| *at <= end)
                    }
                })
                .collect();
            if loads.is_empty() {
                continue;
            }
            let first = self.accesses[members[0] as usize].node;
            let offset = self.nodes[first as usize].offset;
            let node = self.node(NodeKind::MemoryCell, offset, NONE, cells.len() as u32, 1);
            cells.push(cell);
            for (position, member) in stores.iter().enumerate() {
                let store = &self.accesses[*member as usize];
                let (value, at) = (store.value, self.nodes[store.node as usize].offset);
                self.edge(
                    value,
                    node,
                    position.min(u16::MAX as usize) as u32,
                    EdgeKind::MemoryMay,
                    Via::Store,
                    at,
                );
            }
            for member in loads {
                let load = self.accesses[member as usize].node;
                self.edge(
                    Value::of(node),
                    load,
                    1,
                    EdgeKind::MemoryMay,
                    Via::None,
                    NONE,
                );
            }
        }
        cells
    }
}
