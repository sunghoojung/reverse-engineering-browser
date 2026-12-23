//! Which value says where in a list an operation writes.
use super::*;

/// A number that says which slot changes and moves by one or two, as a stack's does.
pub(super) fn best_pointer<'a>(
    search: &Search<'a>,
    list: &List,
    slots: &[Slot],
) -> Option<(&'a Pointer, usize)> {
    let mut best: Option<(&Pointer, usize)> = None;
    let position = search.reading.map(|one| one.position);
    for pointer in search.pointers {
        let own = pointer.cell.0 == list.place && pointer.cell.1 != Part::Itself;
        if own || Some(pointer.cell) == position {
            continue;
        }
        for later in [0, 1] {
            let at = |slot: &Slot| pointer.at[slot.t + later];
            let apart: Tally<i64> = slots
                .iter()
                .filter_map(|slot| Some(slot.at as i64 - at(slot)?))
                .collect();
            let Some((gap, hits)) = apart.most() else {
                continue;
            };
            let hits = hits as usize;
            let seen = slots.iter().map(at).collect::<BTreeSet<_>>().len();
            let enough = seen >= 3 || seen == 2 && hits >= 10 && hits == slots.len();
            if enough
                && gap.abs() <= 2
                && hits * 10 >= slots.len() * 9
                && best.is_none_or(|(_, most)| hits > most)
            {
                best = Some((pointer, hits));
            }
        }
    }
    let (pointer, hits) = best?;
    let pairs = || {
        pointer
            .at
            .windows(2)
            .filter_map(|pair| pair[0].zip(pair[1]))
    };
    let small = pairs().all(|(a, b)| (b - a).abs() <= 2) && pairs().any(|(a, b)| b < a);
    (small && !search.registers.contains(&pointer.cell.0)).then_some((pointer, hits))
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
    let named: Vec<usize> = groups
        .iter()
        .map(|group| {
            let hits = |which| {
                let fits = |slot: &&&Slot| {
                    let value = search.finder.operand(one, slot.t, which);
                    value.is_some_and(|value| turn.of(value) == slot.at as i64)
                };
                group.iter().filter(fits).count()
            };
            one.operands
                .iter()
                .map(|which| hits(*which))
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut best: Option<(&Pointer, usize, usize)> = None;
    for pointer in search.pointers {
        let own = pointer.cell.0 == list.place && pointer.cell.1 != Part::Itself;
        if own
            || pointer.cell == one.position
            || pointer.at.windows(2).all(|pair| pair[0] == pair[1])
        {
            continue;
        }
        let (mut direct, mut through, mut kinds) = (0, 0, 0);
        for (group, named) in groups.iter().zip(&named) {
            let mut most = 0;
            for later in [0, 1] {
                for gap in [-1, 0, 1] {
                    let fits = |slot: &&&Slot| {
                        pointer.at[slot.t + later].is_some_and(|at| at + gap == slot.at as i64)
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

/// Writes to a slot whose number the machine held anywhere, how many that would be by
/// chance, and how many writes were looked at.
pub(super) fn near(
    search: &Search,
    list: &List,
    slots: &[Slot],
    known: &[u32],
) -> (usize, f64, usize) {
    let window = search.finder.window;
    let machine = window.machine;
    let (mut near, mut chance, mut looked) = (0, 0.0, 0);
    let mut held = BTreeSet::new();
    for slot in some_of(slots, NEAR) {
        let step = window.from + slot.t as u32;
        let length = machine.length(list.place, step) as i64;
        if length == 0 {
            continue;
        }
        held.clear();
        let pointers = search
            .pointers
            .iter()
            .filter(|one| !(one.cell.0 == list.place && one.cell.1 != Part::Itself));
        held.extend(pointers.filter_map(|one| Some(one.at[slot.t]?.rem_euclid(length))));
        for other in known {
            for item in 0..machine.length(*other, step).min(ITEMS) {
                let value = machine.at((*other, Part::Item(item)), step).as_whole();
                held.extend(value.map(|value| value.rem_euclid(length)));
            }
        }
        looked += 1;
        near += usize::from(held.contains(&(slot.at as i64)));
        chance += held.len() as f64 / length as f64;
    }
    (near, chance, looked)
}
