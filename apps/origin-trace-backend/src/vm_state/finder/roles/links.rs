//! Which value says where in a list an operation writes.
use super::{super::code::Operand, *};
use foldhash::fast::FixedState;
use std::collections::HashSet;

/// The steps that write to a list, with all that one of them wrote together: one that
/// swaps two values writes to the slot a number points at and to the one beside it.
pub(super) fn steps(slots: &[Slot]) -> impl Iterator<Item = &[Slot]> {
    slots.chunk_by(|one, next| one.t == next.t)
}

/// A number that says which slot changes and moves by one or two, as a stack's does, and
/// how many of the steps that write fit.
pub(super) fn best_pointer<'a>(
    search: &Search<'a>,
    list: &List,
    slots: &[Slot],
) -> Option<(&'a Pointer, usize)> {
    let mut best: Option<(&Pointer, usize)> = None;
    let count = steps(slots).count();
    let position = search.reading.map(|one| one.position);
    for pointer in search.pointers.iter().filter(|one| one.steady) {
        let own = pointer.cell.0 == list.place && pointer.cell.1 != Part::Itself;
        if own || Some(pointer.cell) == position || search.registers.contains(&pointer.cell.0) {
            continue;
        }
        for later in [0, 1] {
            let Some(hits) = beside(pointer, slots, later, count) else {
                continue;
            };
            let at = |slot: &Slot| pointer.at(slot.t + later);
            let seen = slots.iter().map(at).collect::<BTreeSet<_>>().len();
            let enough = seen >= 3 || seen == 2 && hits >= 10 && hits == count;
            if enough && best.is_none_or(|(_, most)| hits > most) {
                best = Some((pointer, hits));
            }
        }
    }
    best
}

/// How many of the `count` steps write always as far from a number, and nowhere more than
/// two away from it. `None` when that is not nine of ten.
fn beside(pointer: &Pointer, slots: &[Slot], later: usize, count: usize) -> Option<usize> {
    const WAY: i64 = 2;
    let mut apart = [0usize; 2 * WAY as usize + 1];
    for (nth, step) in steps(slots).enumerate() {
        let mut seen = [false; 2 * WAY as usize + 1];
        let at = pointer.at(step[0].t + later);
        let is_near = step.iter().all(|slot| {
            let gap = at.map(|at| slot.at as i64 - at);
            let gap = gap.filter(|gap| gap.abs() <= WAY);
            gap.inspect(|gap| seen[(gap + WAY) as usize] = true)
                .is_some()
        });
        for (count, seen) in apart.iter_mut().zip(seen) {
            *count += usize::from(is_near && seen);
        }
        let most = apart.iter().max().expect("some ways");
        if (nth + 1 - most) * 10 > count {
            return None;
        }
    }
    apart.into_iter().max()
}

/// Each instruction may have its own way: a slot it names, or the slot a pointer is
/// at. The pointer, the writes the instructions named, and those at the pointer.
pub(super) fn mixed<'a>(
    search: &Search<'a>,
    list: &List,
    slots: &[Slot],
    link: Option<&Link>,
) -> Option<(&'a Pointer, usize, usize)> {
    let one = search.reading?;
    if slots.len() < 10 {
        return None;
    }
    let turn = link
        .filter(|link| link.hits * 10 >= link.total * 8)
        .map_or(Turn::Same, |link| link.turn);
    let groups = by_op(one, slots);
    let is_named = |slot: &Slot, which| {
        let value = search.finder.operand(one, slot.t, which);
        value.is_some_and(|value| turn.of(value) == slot.at as i64)
    };
    // The operand that names the most writes of each operation, and how many.
    let named: Vec<(usize, Option<Operand>)> = groups
        .iter()
        .map(|group| {
            let hits = |which| group.iter().filter(|slot| is_named(slot, which)).count();
            let all = one
                .operands
                .iter()
                .map(|which| (hits(*which), Some(*which)));
            all.reduce(|a, b| if b.0 > a.0 { b } else { a })
                .unwrap_or((0, None))
        })
        .collect();
    // Some writes that no operand names, by which most numbers are left out at once.
    let left: Vec<Slot> = groups
        .iter()
        .zip(&named)
        .flat_map(|(group, (_, which))| {
            let is_left = |slot: &&&Slot| !which.is_some_and(|which| is_named(slot, which));
            group.iter().filter(is_left).map(|slot| **slot)
        })
        .collect();
    let few = slots.len() / 20;
    let other = |pointer: &Pointer, slot: &Slot| {
        !(0..2).any(|later| {
            pointer
                .at(slot.t + later)
                .is_some_and(|at| (at - slot.at as i64).abs() <= 1)
        })
    };
    let mut best: Option<(&Pointer, usize, usize)> = None;
    for pointer in search.pointers {
        let own = pointer.cell.0 == list.place && pointer.cell.1 != Part::Itself;
        if own
            || pointer.cell == one.position
            || !pointer.moves
            || left
                .iter()
                .filter(|slot| other(pointer, slot))
                .nth(few)
                .is_some()
        {
            continue;
        }
        let (mut direct, mut through, mut kinds) = (0, 0, 0);
        for (group, (named, _)) in groups.iter().zip(&named) {
            let mut most = 0;
            for later in [0, 1] {
                for gap in [-1, 0, 1] {
                    let fits = |slot: &&&Slot| {
                        pointer
                            .at(slot.t + later)
                            .is_some_and(|at| at + gap == slot.at as i64)
                    };
                    most = most.max(group.iter().filter(fits).count());
                }
            }
            if most >= *named {
                through += most;
                kinds += 1;
            } else {
                direct += named;
            }
        }
        let all = (direct + through) * 100 >= slots.len() * 95;
        if all
            && kinds >= 2
            && direct > 0
            && through > 0
            && best.is_none_or(|(_, _, most)| through > most)
        {
            best = Some((pointer, direct, through));
        }
    }
    best
}

/// Writes to a slot whose number a register the instruction names holds.
pub(super) fn addressed(search: &Search, list: &List, slots: &[Slot]) -> Option<(u32, usize)> {
    let one = search.reading?;
    let registers = *search
        .registers
        .iter()
        .find(|place| **place != list.place)?;
    let turn = one.links.get(&registers)?.turn;
    let window = search.finder.window;
    let hits = |group: &[&Slot], which| {
        let fits = |slot: &&&Slot| {
            let Some(named) = search.finder.operand(one, slot.t, which) else {
                return false;
            };
            let Ok(register) = u64::try_from(turn.of(named)) else {
                return false;
            };
            let value = window
                .at((registers, Part::Item(register)), slot.t)
                .as_whole();
            let length = window
                .machine
                .length(list.place, window.from + slot.t as u32) as i64;
            value.is_some_and(|value| length > 0 && value.rem_euclid(length) == slot.at as i64)
        };
        group.iter().filter(fits).count()
    };
    let named = by_op(one, slots)
        .iter()
        .map(|group| {
            one.operands
                .iter()
                .map(|which| hits(group, *which))
                .max()
                .unwrap_or(0)
        })
        .sum();
    Some((registers, named))
}

/// Whether nearly all writes go to a slot whose number the machine held anywhere, and that
/// is not by chance: how many of them, and how many were looked at.
pub(super) fn near(
    search: &Search,
    list: &List,
    slots: &[Slot],
    known: &[u32],
) -> Option<(usize, usize)> {
    let window = search.finder.window;
    let machine = window.machine;
    let own = |cell: Cell| cell.0 == list.place && cell.1 != Part::Itself;
    let moving: Vec<&Pointer> = search
        .pointers
        .iter()
        .filter(|one| !own(one.cell))
        .collect();
    // What changes in the other lists is among those.
    let still: Vec<i64> = known
        .iter()
        .flat_map(|other| {
            let items = 0..machine.length(*other, window.from).min(ITEMS);
            items.filter_map(|item| window.at((*other, Part::Item(item)), 0).as_whole())
        })
        .take(STILL)
        .collect();
    let slots = some_of(slots, NEAR);
    let (mut near, mut chance, mut looked) = (0, 0.0, 0);
    let mut held: HashSet<i64, FixedState> = HashSet::default();
    for (nth, slot) in slots.iter().enumerate() {
        let length = machine.length(list.place, window.from + slot.t as u32) as i64;
        if length == 0 {
            continue;
        }
        held.clear();
        held.extend(
            moving
                .iter()
                .filter_map(|one| Some(one.at(slot.t)?.rem_euclid(length))),
        );
        held.extend(still.iter().map(|value| value.rem_euclid(length)));
        looked += 1;
        near += usize::from(held.contains(&(slot.at as i64)));
        chance += held.len() as f64 / length as f64;
        // The rest cannot turn it round, or it would be a wonder.
        let missed = (looked - near) * 10 > slots.len();
        if missed || nth % 32 == 31 && looked as f64 - chance < looked as f64 * 0.2 {
            return None;
        }
    }
    let told = near * 10 >= looked * 9 && near as f64 - chance >= looked as f64 * 0.3;
    told.then_some((near, looked))
}
