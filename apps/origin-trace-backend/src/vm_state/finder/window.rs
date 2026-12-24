//! Some thousand steps of a machine as the finder looks at them: which numbers
//! moved, and what each list did between one step and the next.
use super::super::{
    machine::{Cell, Event, Key, Machine, NONE, Part},
    value::{Tag, Value},
};
use foldhash::fast::FixedState;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Steps of a window.
pub const STEPS: u32 = 4096;
/// Values of changing variables a window may hold: with more variables it has
/// fewer steps.
const VALUES: usize = 16 << 20;
/// Changes of lists a window may hold, for the same reason.
const MOVES: usize = 1 << 20;
/// Steps a window has at least, whatever changes.
const FEWEST: usize = 256;
/// Bytes from which on a text can be a program.
const TEXT: u64 = 8;

pub type Map<K, V> = HashMap<K, V, FixedState>;

/// A variable or a property that is no list and no object, and that changed.
pub struct Scalar {
    pub place: u32,
    pub at: Vec<Value>,
}

/// What a list did between two steps.
#[derive(Clone, Default)]
pub struct Move {
    /// The items that differ, the first few of them; and how many there are. Those
    /// the list got or lost at its end do not count.
    pub cells: Vec<u64>,
    pub count: u64,
    pub grew: i64,
    /// More than half of the list differs: a call or a return can put another
    /// frame's registers behind the same name.
    pub swapped: bool,
}

impl Move {
    pub fn quiet(&self) -> bool {
        self.count == 0 && self.grew == 0 && !self.swapped
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Slot {
    /// The step that wrote it is this one of the window; the write shows at the next.
    pub t: usize,
    pub at: u64,
}

pub struct List {
    pub place: u32,
    pub text: bool,
    /// The place says which list it is the same as, and that changed.
    pub turns: bool,
    /// By the step they lead away from. Empty when nothing changed.
    pub moves: BTreeMap<usize, Move>,
    /// Items when the window starts, or bytes of a text.
    pub length: u64,
    /// Writes of a few items at a time, with the item: what an instruction may
    /// have named.
    pub slots: Vec<Slot>,
    /// Those that were not a first write at the end.
    pub rewritten: usize,
    pub up: usize,
    pub down: usize,
    pub swaps: usize,
}

impl List {
    pub fn touched(&self) -> usize {
        self.moves.len()
    }
}

pub struct Window<'m> {
    pub machine: &'m Machine,
    pub from: u32,
    /// Steps in it.
    pub steps: usize,
    pub scalars: Vec<Scalar>,
    pub lists: Vec<List>,
    /// Items that changed, and on how many steps.
    pub items: Vec<(Cell, u32)>,
}

/// How many places a place stands below.
pub fn depth(machine: &Machine, place: u32) -> usize {
    let of = |place: &u32| Some(machine.place(*place).parent).filter(|up| *up != NONE);
    std::iter::successors(Some(place), of).count()
}

/// What stands at a place: an item stands in its list.
pub fn standing(machine: &Machine, place: u32) -> Cell {
    let one = machine.place(place);
    if one.kind == Key::Item {
        (one.parent, Part::Item(one.key))
    } else {
        (place, Part::Itself)
    }
}

/// Whether a change of a cell is one the program made. An object stands at the
/// shortest way to it and is "the same" everywhere else. So when a variable starts
/// to hold what an item of a list holds, the item's value changes and the list does
/// not.
pub fn is_write(machine: &Machine, before: Value, after: Value, step: u32) -> bool {
    let moved = |value: Value| {
        value.tag() == Tag::Same && {
            let cell = standing(machine, value.bits() as u32);
            machine
                .last_write(cell, step)
                .is_some_and(|write| write.step == step)
        }
    };
    !(before.holds() && after.holds() && (moved(before) || moved(after)))
}

/// The place whose properties and items a value at a place has: the place itself,
/// or the one it says it is the same as.
pub fn behind(machine: &Machine, place: u32, step: u32) -> (u32, Value) {
    let (mut place, mut value) = (place, machine.at(standing(machine, place), step));
    for _ in 0..8 {
        if value.tag() != Tag::Same {
            break;
        }
        place = value.bits() as u32;
        value = machine.at(standing(machine, place), step);
    }
    (place, value)
}

impl<'m> Window<'m> {
    pub fn new(machine: &'m Machine, from: u32, most: u32) -> Self {
        let mut to = machine.steps().min(from + most);
        let mut changed = changed(machine, from, to);
        to = changed.to;
        let few = (VALUES / changed.scalars.len().max(1)).max(FEWEST);
        if (to - from) as usize > few {
            to = from + few as u32;
            changed = self::changed(machine, from, to);
        }
        let steps = (to - from) as usize;
        let scalars = changed
            .scalars
            .into_iter()
            .map(|place| Scalar {
                place,
                at: track(machine, (place, Part::Itself), from, steps),
            })
            .filter(|one| one.at.iter().any(|v| !v.holds() && !v.is_absent()))
            .collect();
        let mut lists = Vec::new();
        for place in 0..machine.places() {
            let own = standing(machine, place);
            if !machine.is_mine(place) || machine.is_memory(place) || machine.is_note(place) {
                continue;
            }
            let text = machine.at(own, from);
            let text = (text.tag() == Tag::Text).then(|| machine.texts.len(text.bits()));
            if let Some(length) = text.filter(|length| *length >= TEXT) {
                let mut list = List::new(place, true, length);
                for write in machine.writes(own, from + 1, to - 1) {
                    let one = Move {
                        cells: vec![0],
                        count: 1,
                        ..Move::default()
                    };
                    list.moves.insert((write.step - from) as usize - 1, one);
                }
                lists.push(list);
            }
            let moves = changed.lists.remove(&place);
            let length = machine.length(place, from);
            let turns = changed.turning.contains(&place);
            // An object with items, such as `arguments` or a `Map`, is one as well.
            if moves.is_some() || turns || length > 0 && machine.at(own, from).holds() {
                let mut list = List::new(place, false, length);
                list.turns = turns;
                list.moves = moves.unwrap_or_default();
                list.count(machine, from);
                lists.push(list);
            }
        }
        Self {
            machine,
            from,
            steps,
            scalars,
            lists,
            items: changed.items,
        }
    }

    /// Moves there are between the steps.
    pub fn moves(&self) -> usize {
        self.steps - 1
    }

    pub fn at(&self, cell: Cell, t: usize) -> Value {
        self.machine.at(cell, self.from + t as u32)
    }

    /// What a cell held at every step.
    pub fn track(&self, cell: Cell) -> Vec<Value> {
        track(self.machine, cell, self.from, self.steps)
    }
}

impl List {
    fn new(place: u32, text: bool, length: u64) -> Self {
        Self {
            place,
            text,
            turns: false,
            moves: BTreeMap::new(),
            length,
            slots: Vec::new(),
            rewritten: 0,
            up: 0,
            down: 0,
            swaps: 0,
        }
    }

    fn count(&mut self, machine: &Machine, from: u32) {
        for (t, one) in &self.moves {
            self.up += usize::from(one.grew > 0);
            self.down += usize::from(one.grew < 0);
            self.swaps += usize::from(one.swapped);
            if one.grew == 0 && !one.swapped && (1..=3).contains(&one.count) {
                self.slots
                    .extend(one.cells.iter().map(|at| Slot { t: *t, at: *at }));
            }
        }
        self.rewritten = self.slots.len();
        // A first write makes an empty list longer. With a list that also gets
        // shorter that is a push.
        if self.down == 0 && self.up > 0 {
            for (t, _) in self.moves.iter().filter(|(_, one)| one.grew > 0) {
                let at = machine.length(self.place, from + *t as u32 + 1) - 1;
                self.slots.push(Slot { t: *t, at });
            }
            self.slots.sort_by_key(|slot| slot.t);
        }
    }
}

struct Changed {
    /// The step it ends before.
    to: u32,
    scalars: Vec<u32>,
    /// Those that say which other place they are the same as.
    turning: BTreeSet<u32>,
    items: Vec<(Cell, u32)>,
    lists: BTreeMap<u32, BTreeMap<usize, Move>>,
}

/// Every place with a change after the step `from` and before the step `to`, or an
/// earlier one when there are too many.
fn changed(machine: &Machine, from: u32, to: u32) -> Changed {
    let (mut scalars, mut turning) = (BTreeSet::new(), BTreeSet::new());
    let mut lists: BTreeMap<u32, BTreeMap<usize, Move>> = BTreeMap::new();
    let mut items: BTreeMap<(u32, u64), u32> = BTreeMap::new();
    let mut lengths: Map<u32, (u64, u64)> = Map::default();
    let (mut all, mut end) = (0, to);
    for step in from + 1..to {
        let t = (step - from) as usize - 1;
        if all > MOVES && t >= FEWEST {
            end = step;
            break;
        }
        lengths.clear();
        let mut touched = Vec::new();
        for event in machine.events(step) {
            let (place, first, count) = match machine.event(event) {
                Event::One((place, Part::Itself), value) => {
                    if !machine.is_note(place) {
                        scalars.insert(place);
                    }
                    if value.tag() == Tag::Same {
                        turning.insert(place);
                    }
                    continue;
                }
                Event::One((place, Part::Length), _) => (place, 0, 0),
                Event::One((place, Part::Item(at)), after) => {
                    if machine.is_memory(place)
                        || !is_write(
                            machine,
                            machine.before((place, Part::Item(at)), event),
                            after,
                            step,
                        )
                    {
                        continue;
                    }
                    *items.entry((place, at)).or_default() += 1;
                    (place, at, 1)
                }
                Event::Many(bulk) => (bulk.place, bulk.from, bulk.count),
            };
            if machine.is_memory(place) {
                continue;
            }
            let (before, after) = *lengths
                .entry(place)
                .or_insert_with(|| (machine.length(place, step - 1), machine.length(place, step)));
            let moves = lists.entry(place).or_default();
            if !moves.contains_key(&t) {
                touched.push(place);
            }
            let one = moves.entry(t).or_default();
            one.grew = after as i64 - before as i64;
            let end = (first + count).min(before.min(after));
            if end > first {
                one.count += end - first;
                let room = 3usize.saturating_sub(one.cells.len()) as u64;
                one.cells.extend(first..end.min(first + room));
            }
        }
        all += touched.len();
        for place in touched {
            let (before, after) = lengths[&place];
            let both = before.min(after);
            let moves = lists.get_mut(&place).expect("just made");
            let one = moves.get_mut(&t).expect("just made");
            if is_most(one.count, both) {
                *one = Move {
                    grew: one.grew,
                    swapped: true,
                    ..Move::default()
                };
            }
            // A list that came or went is not one that was written to.
            let own = standing(machine, place);
            let there = |step| machine.at(own, step).holds();
            if one.quiet() || !there(step - 1) || !there(step) {
                moves.remove(&t);
            }
        }
    }
    lists.retain(|_, moves| !moves.is_empty());
    let items = items
        .into_iter()
        .map(|((place, at), count)| ((place, Part::Item(at)), count));
    Changed {
        to: end,
        scalars: scalars.into_iter().collect(),
        turning,
        items: items.collect(),
        lists,
    }
}

/// Whether so many changed items of a list are more than one instruction writes.
fn is_most(count: u64, length: u64) -> bool {
    length >= 4 && count > length / 2 && count > 3
}

/// Whether most of a list became something else at a step.
pub fn is_swap(machine: &Machine, place: u32, step: u32) -> bool {
    let count = machine
        .events(step)
        .map(|event| match machine.event(event) {
            Event::One((one, Part::Item(_)), _) if one == place => 1,
            Event::Many(bulk) if bulk.place == place => bulk.count,
            _ => 0,
        });
    let count: u64 = count.sum();
    let length = |step| machine.length(place, step);
    count > 3 && is_most(count, length(step - 1).min(length(step)))
}

fn track(machine: &Machine, cell: Cell, from: u32, steps: usize) -> Vec<Value> {
    let mut out = vec![machine.at(cell, from); steps];
    let mut last = out[0];
    let mut done = 1;
    for write in machine.writes(cell, from + 1, from + steps as u32 - 1) {
        let t = (write.step - from) as usize;
        out[done..t].fill(last);
        (done, last) = (t, write.value);
    }
    out[done..].fill(last);
    out
}
