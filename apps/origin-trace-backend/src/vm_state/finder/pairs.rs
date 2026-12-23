//! Which lists are tried as the program of which numbers. Weighing two of them on every
//! step takes milliseconds, and a page can keep hundreds of tables beside its machine.
//! So a glance at a few hundred steps says first which are worth it.
use super::{
    Chosen, Finder,
    code::{self, Candidate, Cut},
    codes::{PLACES as PLACES_OF_ONE, REACH},
    grouped,
    pieces::FAR,
    slots::link,
    tally::told_elsewhere,
    window::{List, Move, Slot, depth},
};
use crate::vm_state::{spread::some_of, value::Value};
use std::collections::BTreeSet;

/// Pairs that are weighed on every step.
const WEIGHED: usize = 16;
/// Pairs that are glanced at.
const GLANCED: usize = 1024;
/// Numbers that are tried.
const MOVERS: usize = 256;
/// One of so many steps can be outside of the program.
const FEW: usize = 50;
/// Where the operation most often is, counted from the position.
const NEXT: [i64; 6] = [0, -1, -2, -3, 1, 2];
/// Steps of a glance, each from another place of the program.
const PLACES: usize = 384;
/// Lists whose writes a glance holds against the operands, the busiest first, and how
/// many writes of each.
const LISTS: usize = 6;
const SLOTS: usize = 96;
/// Changes of a list that are held against a number to see whether they go along.
const GLANCES: usize = 32;

/// A list of the window and a number that can walk through it.
pub(super) struct Pair {
    pub list: usize,
    pub mover: usize,
    /// What can be added to the number to get to the operation.
    pub offs: Vec<i64>,
}

/// Where a number stands over the window.
struct Reach {
    /// Each place, with the steps up to and with it.
    steps: Vec<(i64, usize)>,
    /// A step at some of the places.
    seen: Vec<usize>,
    /// Items the shortest list has that it can walk through.
    needs: u64,
}

impl Reach {
    fn new(at: &[i64]) -> Self {
        let mut order: Vec<(i64, usize)> = at.iter().enumerate().map(|(t, at)| (*at, t)).collect();
        order.sort_unstable();
        let mut steps: Vec<(i64, usize)> = Vec::new();
        let mut first = Vec::new();
        for (count, (at, t)) in order.into_iter().enumerate() {
            match steps.last_mut() {
                Some(last) if last.0 == at => last.1 = count + 1,
                _ => {
                    steps.push((at, count + 1));
                    first.push(t);
                }
            }
        }
        let mut out = Self {
            steps,
            seen: some_of(&first, PLACES),
            needs: 0,
        };
        let needs = FAR.into_iter().chain(NEXT).filter_map(|off| {
            let most = out.all() - out.all() / FEW + out.below(-off);
            let last = out.steps.partition_point(|one| one.1 < most);
            u64::try_from(out.steps.get(last)?.0 + off + 1).ok()
        });
        out.needs = needs.min().unwrap_or(u64::MAX);
        out
    }

    fn all(&self) -> usize {
        self.steps.last().map_or(0, |last| last.1)
    }

    /// Steps on which it stands below a place.
    fn below(&self, place: i64) -> usize {
        match self.steps.partition_point(|one| one.0 < place) {
            0 => 0,
            next => self.steps[next - 1].1,
        }
    }

    /// Whether it stays inside a list, so far from its own place, but for a few steps.
    fn is_inside(&self, long: u64, off: i64) -> bool {
        let long = long.min(1 << 53) as i64;
        let there = self.below(long - off).saturating_sub(self.below(-off));
        self.all() - there <= self.all() / FEW
    }
}

/// What nothing was tried with.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct LeftOut {
    pub lists: usize,
    pub movers: usize,
}

impl LeftOut {
    pub fn words(self) -> String {
        format!(
            "There was too much to try it all: {} more lists and {} more numbers that move, all of them farther from the dispatcher, were left out. Choose a program or a position to look at one of them.",
            grouped(self.lists),
            grouped(self.movers)
        )
    }
}

impl Finder<'_> {
    /// The lists that can be programs, the pairs of them that are worth weighing, and
    /// what was left out.
    pub(super) fn pairs(&self, chosen: Chosen) -> (Vec<Candidate>, Vec<Pair>, LeftOut) {
        let machine = self.window.machine;
        let is_chosen = |one: &usize| {
            let own = |cell| cell == self.movers[*one].cell;
            chosen.position.is_none_or(own)
        };
        let mut movers: Vec<usize> = (0..self.movers.len()).filter(is_chosen).collect();
        // Those that stand nearest to the dispatcher come first, of the lists as well.
        movers.sort_by_key(|one| depth(machine, self.movers[*one].cell.0));
        let mut left_out = LeftOut {
            movers: movers.len().saturating_sub(MOVERS),
            lists: 0,
        };
        movers.truncate(MOVERS);
        let reach = |one: &usize| Reach::new(&self.movers[*one].at[..self.moves()]);
        let reaches: Vec<Reach> = movers.iter().map(reach).collect();
        let shortest = reaches.iter().map(|one| one.needs).min();
        let is_opened = |list: &List| movers.iter().any(|one| self.is_opened(list, *one));
        let (lists, more) = code::programs(
            self.window,
            shortest.unwrap_or(u64::MAX),
            chosen.program,
            is_opened,
        );
        left_out.lists = more;
        let longest = |one: &Candidate| {
            let changed = one.changes.iter().map(|change| change.length);
            changed.fold(one.length, u64::max)
        };
        let long: Vec<u64> = lists.iter().map(longest).collect();
        let offs = |list: usize, mover: usize| {
            let (reach, long) = (&reaches[mover], long[list]);
            if let Some(off) = chosen.offset {
                return vec![off];
            }
            if long < reach.needs {
                return Vec::new();
            }
            let mut offs = NEXT.to_vec();
            offs.extend(self.far_offsets(&lists[list].code, movers[mover]));
            offs.retain(|off| reach.is_inside(long, *off));
            offs
        };
        let mut near: Vec<usize> = (0..lists.len()).collect();
        near.sort_by_key(|nth| depth(machine, lists[*nth].code.place));
        let mut pairs: Vec<Pair> = Vec::new();
        'all: for ring in 0..near.len().max(movers.len()) {
            if self.is_ended() {
                break;
            }
            let row = (0..=ring).map(|other| (ring, other));
            let column = (0..ring).map(|other| (other, ring));
            for (list, mover) in row.chain(column) {
                if list >= near.len() || mover >= movers.len() {
                    continue;
                }
                if pairs.len() == GLANCED {
                    left_out.lists += near.len().saturating_sub(ring);
                    left_out.movers += movers.len().saturating_sub(ring);
                    break 'all;
                }
                let offs = offs(near[list], mover);
                if !offs.is_empty() {
                    let list = near[list];
                    pairs.push(Pair { list, mover, offs });
                }
            }
        }
        pairs.sort_by_key(|pair| (pair.list, movers[pair.mover]));
        if pairs.len() > WEIGHED {
            let writes = self.busiest();
            let weigh = |pair: &Pair| {
                let (one, reach) = (&lists[pair.list], &reaches[pair.mover]);
                let glance = |off: &i64| match self.is_ended() {
                    true => 0.0,
                    false => self.glance(one, movers[pair.mover], *off, reach, &writes),
                };
                pair.offs.iter().map(glance).fold(0.0, f64::max)
            };
            let mut weights: Vec<(f64, usize)> = pairs
                .iter()
                .map(weigh)
                .enumerate()
                .map(|(nth, weight)| (weight, nth))
                .collect();
            weights.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            weights.truncate(WEIGHED);
            let mut nth = 0..;
            pairs.retain(|_| {
                nth.next()
                    .is_some_and(|nth| weights.iter().any(|one| one.1 == nth))
            });
        }
        for pair in &mut pairs {
            pair.mover = movers[pair.mover];
        }
        (lists, pairs, left_out)
    }

    /// Whether what changes in a list goes along with a number, at some of its steps. That
    /// is so where each instruction is decrypted in its place before it runs, and put
    /// back behind that. `Codes` looks at all of them.
    fn is_opened(&self, list: &List, mover: usize) -> bool {
        let mover = &self.movers[mover];
        if mover.points || list.up + list.down + list.swaps > 0 || list.text || list.turns {
            return false;
        }
        let moves: Vec<(usize, &Move)> = list.moves.iter().map(|one| (*one.0, one.1)).collect();
        let near = |(t, one): &(usize, &Move)| {
            let near = |at: i64, item: &u64| (*item as i64 - at).abs() <= REACH;
            let (before, after) = (mover.at[*t], mover.at[*t + 1]);
            let mut cells = one.cells.iter();
            cells.all(|item| near(before, item) || near(after, item))
        };
        let some = some_of(&moves, GLANCES);
        let places: BTreeSet<i64> = some.iter().map(|one| mover.at[one.0 + 1]).collect();
        places.len() >= PLACES_OF_ONE && some.iter().all(near)
    }

    /// Some writes of the lists that are written to most.
    fn busiest(&self) -> Vec<(usize, Vec<Slot>)> {
        let lists = super::busiest(self.window, LISTS);
        let some = |nth: usize| (nth, some_of(&self.window.lists[nth].slots, SLOTS));
        lists.into_iter().map(some).collect()
    }

    /// About how much speaks for a reading, from a few hundred steps.
    fn glance(
        &self,
        one: &Candidate,
        mover: usize,
        off: i64,
        reach: &Reach,
        writes: &[(usize, Vec<Slot>)],
    ) -> f64 {
        let position = &self.movers[mover];
        let own = position.cell.0;
        let read = |t: usize| {
            let step = self.window.from + t as u32;
            one.code
                .read(self.window.machine, step, position.at[t] + off)
        };
        let raw: Vec<(usize, Option<Value>)> = reach.seen.iter().map(|t| (*t, read(*t))).collect();
        let effects = |t: usize| {
            let went = position.at[t + 1] - position.at[t];
            let went = if (1..=12).contains(&went) { went } else { 0 };
            (went, self.effects[t], self.written[t])
        };
        let effects: Vec<(i64, u64, u64)> = reach.seen.iter().map(|t| effects(*t)).collect();
        let mut best = (0.0f64, Cut::WHOLE);
        for view in one.code.cuts() {
            let op = |nth: usize| raw[nth].1.map(|value| super::cut(value, view));
            // With what every variable did, and with what was done to the lists alone:
            // variables that hold the instruction change with every step.
            for lists in [false, true] {
                let told = told_elsewhere((0..raw.len()).map(|nth| {
                    let (went, all, written) = effects[nth];
                    let effect = if lists { written } else { all };
                    (raw[nth].0 as i64, op(nth), (went, effect))
                }));
                if told.weight > best.0 {
                    best = (told.weight, view);
                }
            }
        }
        let mut linked = 0.0f64;
        for view in [Some(best.1), (!best.1.is_whole()).then_some(Cut::WHOLE)] {
            let Some(view) = view else { continue };
            let operands = one.code.operands(view);
            let mut gain = 0.0;
            for (nth, slots) in writes {
                if *nth == one.list || self.window.lists[*nth].place == own {
                    continue;
                }
                let ops: Vec<_> = slots
                    .iter()
                    .map(|slot| read(slot.t).map(|value| super::cut(value, view)))
                    .collect();
                let operand = |t: usize, which| {
                    let step = self.window.from + t as u32;
                    let at = position.at[t] + off;
                    one.code.operand(self.window.machine, step, at, which)
                };
                let link = link(slots, &operands, &ops, operand, &position.at);
                if let Some(link) = link
                    && link.hits * 10 >= link.total * 8
                    && link.slots >= 2
                {
                    gain += link.gain.max(0.0);
                }
            }
            linked = linked.max(gain);
        }
        best.0 + linked
    }
}
