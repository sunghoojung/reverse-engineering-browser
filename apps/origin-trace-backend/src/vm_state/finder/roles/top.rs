//! Where the top of a stack is that stays as long as it is when something is taken off,
//! as one is that has a number for it: `stack[sp++] = x`.
use super::{Pointer, Search, by_op, links::steps};
use crate::vm_state::{
    finder::{
        tally::Tally,
        window::{Map, Slot},
    },
    machine::{Cell, Machine},
    value::Value,
};

/// Runs of an instruction that say whether it ever puts something on the stack.
const RUNS: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Top {
    /// The number that moves with it.
    pub pointer: Cell,
    /// From that number to the item on top, as an instruction leaves them.
    pub add: i64,
    /// By how much a push moves it: 1 or -1, or 0 when nothing says which.
    pub way: i64,
}

impl Top {
    /// The number of the item on top.
    pub fn at(&self, machine: &Machine, step: u32) -> Option<i64> {
        machine
            .at(self.pointer, step)
            .as_whole()?
            .checked_add(self.add)
    }
}

/// An instruction that has something to leave on a stack leaves it on top, whatever it
/// took off before.
pub(super) fn top(search: &Search, slots: &[Slot], pointer: &Pointer) -> Option<Top> {
    let after = |slot: &Slot| Some(slot.at as i64 - pointer.at(slot.t + 1)?);
    let apart: Tally<i64> = slots.iter().filter_map(after).collect();
    let (add, count) = apart.most()?;
    (count as usize * 10 >= steps(slots).count() * 9).then(|| Top {
        pointer: pointer.cell,
        add,
        way: way(search, slots, pointer),
    })
}

/// Which way a stack grows. It starts empty, so it does not get behind where it started,
/// and what only takes something off never writes to it.
fn way(search: &Search, slots: &[Slot], pointer: &Pointer) -> i64 {
    let machine = search.finder.window.machine;
    let whole = |value: Value| value.as_whole();
    let first = whole(machine.at(pointer.cell, 0)).or_else(|| {
        let mut writes = machine.writes(pointer.cell, 0, machine.steps() - 1);
        writes.find_map(|write| whole(write.value))
    });
    let is = |fits: &dyn Fn(i64, i64) -> bool| {
        let mut at = (0..pointer.at.len()).filter_map(|t| pointer.at(t));
        first.is_some_and(|first| at.all(|at| fits(at, first)))
    };
    let started = match (is(&|at, first| at >= first), is(&|at, first| at <= first)) {
        (true, false) => 1,
        (false, true) => -1,
        _ => 0,
    };
    let Some(one) = search.reading else {
        return started;
    };
    let wrote: Map<Option<Value>, usize> = by_op(one, slots)
        .iter()
        .map(|slots| (one.ops[slots[0].t], slots.len()))
        .collect();
    let mut moved: Map<Option<Value>, Tally<i64>> = Map::default();
    for (t, op) in one.ops.iter().enumerate() {
        if let (Some(a), Some(b)) = (pointer.at(t), pointer.at(t + 1)) {
            moved.entry(*op).or_default().add((b - a).signum());
        }
    }
    let mut taken = [false; 2];
    for (op, moved) in moved.iter().filter(|(op, _)| !wrote.contains_key(*op)) {
        if let [(way, runs)] = moved.seen[..]
            && way != 0
            && runs as usize >= RUNS
            && op.is_some()
        {
            taken[usize::from(way > 0)] = true;
        }
    }
    let popped = match taken {
        [true, false] => 1,
        [false, true] => -1,
        _ => 0,
    };
    match (started, popped) {
        (0, way) | (way, 0) => way,
        (a, b) if a == b => a,
        _ => 0,
    }
}
