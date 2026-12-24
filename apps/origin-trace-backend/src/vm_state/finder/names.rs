//! Registers that are variables or properties of their own, as in `regs.eax`. The
//! instruction names one of them by a number, as it names an item of a list.
use super::{
    Finder, Reading, Told,
    code::Operand,
    slots::{Link, Turn},
    tally::Tally,
    window::{Map, Scalar, Slot, Window},
};
use crate::vm_state::value::Value;
use foldhash::fast::FixedState;
use std::{collections::BTreeMap, hash::BuildHasher};

/// Variables that stand side by side and of which one instruction changes one.
const FEWEST: usize = 4;

/// Variables of one place, or those of the dispatcher itself.
pub(super) struct Family {
    /// Their numbers in the window.
    scalars: Vec<usize>,
    /// The changes of them, with which of them it was.
    slots: Vec<Slot>,
}

/// Which variable a number of the instruction names, and how well that fits.
#[derive(Clone)]
pub struct Names {
    pub places: Map<i64, u32>,
    pub link: Link,
}

fn moved(scalar: &Scalar) -> impl Iterator<Item = usize> + '_ {
    let pairs = scalar.at.windows(2).enumerate();
    pairs
        .filter(|(_, pair)| pair[0] != pair[1])
        .map(|one| one.0)
}

/// Those in which almost every step that changes any of them changes one alone. A variable
/// that moves on most steps is the interpreter's own.
pub(super) fn families(window: &Window) -> Vec<Family> {
    let mut by: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (nth, scalar) in window.scalars.iter().enumerate() {
        let count = moved(scalar).count();
        if count > 0 && count * 10 < window.moves() * 6 {
            let parent = window.machine.place(scalar.place).parent;
            by.entry(parent).or_default().push(nth);
        }
    }
    let family = |scalars: Vec<usize>| {
        let mut changes: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
        for (at, nth) in scalars.iter().enumerate() {
            for t in moved(&window.scalars[*nth]) {
                let change = changes.entry(t).or_insert((0, at));
                change.0 += 1;
            }
        }
        let all = changes.len();
        let slots: Vec<Slot> = (changes.into_iter())
            .filter(|(_, change)| change.0 == 1)
            .map(|(t, change)| Slot {
                t,
                at: change.1 as u64,
            })
            .collect();
        (slots.len() * 10 >= all * 9).then_some(Family { scalars, slots })
    };
    by.into_values()
        .filter(|scalars| scalars.len() >= FEWEST)
        .filter_map(family)
        .collect()
}

/// The variable that each number stands for, when each has one of its own, and the
/// changes that this explains.
fn pairs(values: &[Option<i64>], slots: &[Slot]) -> (Map<i64, u64>, usize) {
    let both = values.iter().zip(slots);
    let tally: Tally<(i64, u64)> = both
        .filter_map(|(value, slot)| Some(((*value)?, slot.at)))
        .collect();
    let mut seen = tally.seen;
    seen.sort_by_key(|one| std::cmp::Reverse(one.1));
    let (mut of, mut taken) = (Map::default(), Map::default());
    let mut hits = 0;
    for ((value, at), count) in seen {
        if !of.contains_key(&value) && !taken.contains_key(&at) {
            of.insert(value, at);
            taken.insert(at, ());
            hits += count as usize;
        }
    }
    (of, hits)
}

impl Finder<'_> {
    /// Looks for variables that the instructions of a reading name by a number. What the
    /// operation tells is then weighed without which of them it was: a number that only
    /// names one would seem to tell all that the step does.
    pub(super) fn name_registers(&self, one: &mut Reading) {
        for family in &self.families {
            let own: Vec<Option<i64>> = family
                .slots
                .iter()
                .map(|slot| one.ops[slot.t]?.as_whole())
                .collect();
            let (of, hits) = pairs(&own, &family.slots);
            let is_name = of.len() >= FEWEST && hits * 10 >= family.slots.len() * 9;
            let names = if is_name {
                None
            } else {
                self.names(one, family)
            };
            if is_name || names.is_some() {
                one.got = self.told_without(one, family);
                one.weight = one.got.weight;
            }
            if let Some(names) = names
                && one
                    .names
                    .as_ref()
                    .is_none_or(|best| best.link.gain < names.link.gain)
            {
                one.names = Some(names);
            }
        }
        one.weight += one.names.as_ref().map_or(0.0, |names| names.link.gain);
    }

    fn names(&self, one: &Reading, family: &Family) -> Option<Names> {
        let slots = &family.slots;
        let read = |which: &Operand| -> Vec<Option<i64>> {
            let all = slots.iter();
            all.map(|slot| self.operand(one, slot.t, *which)).collect()
        };
        let values: Vec<Vec<Option<i64>>> = one.operands.iter().map(read).collect();
        let (of, hits) = (values.iter())
            .map(|values| pairs(values, slots))
            .filter(|(of, _)| of.len() >= FEWEST)
            .reduce(|a, b| if b.1 > a.1 { b } else { a })?;
        if hits * 10 < slots.len() * 5 {
            return None;
        }
        let mut by: Map<Option<Value>, Vec<usize>> = Map::default();
        for (nth, slot) in slots.iter().enumerate() {
            by.entry(one.ops[slot.t]).or_default().push(nth);
        }
        let mut link = Link {
            hits: 0,
            total: slots.len(),
            places: 0,
            slots: of.len(),
            turn: Turn::Same,
            by_op: Map::default(),
            gain: 0.0,
        };
        let at = &self.movers[one.mover].at;
        let each = (of.len() as f64).ln();
        for (op, list) in by {
            let fits = |which: usize| {
                let is_it = |nth: &&usize| {
                    values[which][**nth]
                        .is_some_and(|value| of.get(&value) == Some(&slots[**nth].at))
                };
                list.iter().filter(is_it).copied().collect::<Vec<_>>()
            };
            let all = (0..values.len()).map(|which| (which, fits(which)));
            let best = all.reduce(|a, b| if b.1.len() > a.1.len() { b } else { a });
            let Some((which, fits)) = best.filter(|best| !best.1.is_empty()) else {
                continue;
            };
            link.hits += fits.len();
            if let Some(op) = op {
                link.by_op.insert(op, which);
            }
            let mut here: Vec<i64> = fits.iter().map(|nth| at[slots[*nth].t]).collect();
            here.sort_unstable();
            here.dedup();
            link.places += here.len();
            // The first place only picks the operand.
            link.gain += (here.len() - 1) as f64 * each;
        }
        // And one of each number says what it stands for.
        link.gain -= of.len() as f64 * each;
        let places = of
            .into_iter()
            .map(|(value, nth)| {
                (
                    value,
                    self.window.scalars[family.scalars[nth as usize]].place,
                )
            })
            .collect();
        (link.hits * 10 >= link.total * 9 && link.gain > 0.0).then_some(Names { places, link })
    }

    /// What the operation tells when it does not count which of them changed.
    fn told_without(&self, one: &Reading, family: &Family) -> Told {
        let hash = FixedState::default();
        let mut effects = self.effects.clone();
        for nth in &family.scalars {
            let place = self.window.scalars[*nth].place;
            for (t, part) in self.parts.get(&place).into_iter().flatten() {
                effects[*t] = effects[*t].wrapping_sub(*part);
            }
        }
        for slot in &family.slots {
            effects[slot.t] = effects[slot.t].wrapping_add(hash.hash_one("one of them"));
        }
        self.told(
            one,
            effects,
            &self.spots(&one.code, &one.codes, (one.mover, one.off)),
        )
    }
}
