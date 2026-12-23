//! How instructions name the slots of a list they write.
use super::{
    Finder, Reading,
    code::Operand,
    tally::Tally,
    window::{List, Map, Slot},
};
use crate::vm_state::{
    machine::{Cell, Part},
    spread::some_of,
    value::Value,
};
use std::collections::BTreeSet;

/// Writes that are looked at first.
const SOME: usize = 128;

/// How an instruction names the slot it writes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Turn {
    Same,
    Xor(i64),
    Add(i64),
}

impl Turn {
    pub fn of(self, number: i64) -> i64 {
        match self {
            Self::Same => number,
            // As a page does it, in 32 bits.
            Self::Xor(key) => i64::from(number as i32 ^ key as i32),
            Self::Add(key) => number + key,
        }
    }
}

/// How well the operands of the instructions name the slots of a list.
#[derive(Clone, Debug)]
pub struct Link {
    pub hits: usize,
    pub total: usize,
    pub places: usize,
    pub slots: usize,
    pub turn: Turn,
    /// Which operand it is, by operation.
    pub by_op: Map<Value, usize>,
    pub(super) gain: f64,
}

impl Link {
    /// Whether it is not by chance that the instructions name the slots.
    pub(super) fn is_clear(&self) -> bool {
        self.hits * 10 >= self.total * 8 && self.slots >= 2 && self.places >= 3
    }
}

impl Finder<'_> {
    /// The writes of a list that an instruction may have named, without the slot
    /// the position itself is in.
    pub(super) fn slots(&self, list: &List, position: Cell) -> Vec<Slot> {
        let own = |slot: &&Slot| (list.place, Part::Item(slot.at)) != position;
        list.slots.iter().filter(own).copied().collect()
    }

    /// Whether the instruction names the slot of a list that changes: directly, or
    /// after one fixed XOR or addition.
    pub(super) fn link(&self, one: &Reading, list: &List) -> Option<Link> {
        let slots = self.slots(list, one.position);
        let of = |slots: &[Slot]| {
            let ops: Vec<Option<Value>> = slots.iter().map(|slot| one.ops[slot.t]).collect();
            let operand = |t, which| self.operand(one, t, which);
            let at = &self.movers[one.mover].at;
            link(slots, &one.operands, &ops, operand, at)
        };
        // Only a link that explains eight of ten writes is of use, and some of them say
        // that it is far from that.
        if slots.len() > SOME * 4 {
            of(&some_of(&slots, SOME)).filter(|link| link.hits * 10 >= link.total * 6)?;
        }
        of(&slots)
    }
}

/// The same of some writes. `ops` has the operation of each, `operand` tells an operand
/// at a step, and `at` is where the position stands.
pub(super) fn link(
    slots: &[Slot],
    operands: &[Operand],
    ops: &[Option<Value>],
    operand: impl Fn(usize, Operand) -> Option<i64>,
    at: &[i64],
) -> Option<Link> {
    if slots.is_empty() {
        return None;
    }
    let read = |which: &Operand| slots.iter().map(|slot| operand(slot.t, *which)).collect();
    let values: Vec<Vec<Option<i64>>> = operands.iter().map(read).collect();
    let mut turns = vec![Turn::Same];
    for (which, values) in operands.iter().zip(&values) {
        if which.part || !which.cut.is_whole() {
            continue;
        }
        let pairs = || {
            values
                .iter()
                .zip(slots)
                .filter_map(|(v, s)| Some(((*v)?, s.at as i64)))
        };
        let xor: Tally<i64> = pairs()
            .map(|(v, at)| i64::from(v as i32 ^ at as i32))
            .collect();
        let add: Tally<i64> = pairs().map(|(v, at)| at - v).collect();
        for (most, turn) in [
            (xor.most(), Turn::Xor as fn(i64) -> Turn),
            (add.most(), Turn::Add),
        ] {
            if let Some((key, count)) = most
                && key != 0
                && count as usize * 100 >= slots.len() * 15
                && !turns.contains(&turn(key))
            {
                turns.push(turn(key));
            }
        }
    }
    let mut by_op: Vec<(Option<Value>, Vec<usize>)> = Vec::new();
    let mut index: Map<Option<Value>, usize> = Map::default();
    for (nth, op) in ops.iter().enumerate() {
        let op = *op;
        let at = *index.entry(op).or_insert(by_op.len());
        if at == by_op.len() {
            by_op.push((op, Vec::new()));
        }
        by_op[at].1.push(nth);
    }
    let different = slots
        .iter()
        .map(|slot| slot.at)
        .collect::<BTreeSet<_>>()
        .len();
    let each = (different.clamp(2, 64) as f64).ln();
    let mut top: Option<Link> = None;
    for turn in turns {
        let fits = |which: usize, nth: &usize| {
            values[which][*nth].is_some_and(|value| turn.of(value) == slots[*nth].at as i64)
        };
        let mut link = Link {
            hits: 0,
            total: slots.len(),
            places: 0,
            slots: different,
            turn,
            by_op: Map::default(),
            gain: if turn == Turn::Same { 0.0 } else { -4.0 },
        };
        let mut places = BTreeSet::new();
        for (op, list) in &by_op {
            let counts =
                (0..operands.len()).map(|which| list.iter().filter(|nth| fits(which, nth)).count());
            let win = counts
                .enumerate()
                .fold((0, 0), |a, b| if b.1 > a.1 { b } else { a });
            if win.1 == 0 {
                continue;
            }
            link.hits += win.1;
            if let Some(op) = op {
                link.by_op.insert(*op, win.0);
            }
            let here: BTreeSet<i64> = list
                .iter()
                .filter(|nth| fits(win.0, nth))
                .map(|nth| at[slots[*nth].t])
                .collect();
            // The first place only picks the operand.
            let tells = (here.len() - 1) as f64 * each - (operands.len() as f64).ln() / 2.0;
            link.gain += tells.max(0.0);
            places.extend(here);
        }
        link.places = places.len();
        link.gain *= link.hits as f64 / link.total as f64;
        let clearly = |top: &Link| link.hits as f64 > top.hits as f64 + slots.len() as f64 * 0.03;
        if top.as_ref().is_none_or(clearly) {
            top = Some(link);
        }
    }
    top
}
