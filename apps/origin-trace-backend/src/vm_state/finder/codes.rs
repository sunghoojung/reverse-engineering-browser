//! Which program stood at a place at which step. An interpreter that runs one
//! program after the other, or that calls from one into another, has them all behind
//! one name.
//!
//! The states hold changes, so a program that was put there shows as many items that
//! changed at once. One that differs from the last in a few items alone is told by
//! the position, which goes to its start with it.
use super::{
    super::{
        machine::{Event, Key, Machine, NONE, Part},
        value::Value,
    },
    window::Map,
};
use foldhash::fast::FixedState;
use std::hash::BuildHasher;

/// Items up to which a list is hashed whole when many of them change at once. In a
/// longer one each such change is a program of its own.
const WHOLE: u64 = 1 << 24;
/// Items that one instruction may write. More of them are another list.
const FEW: u64 = 3;

/// What one step did to a list that can be a program.
#[derive(Clone, Copy, Debug)]
pub struct Change {
    /// The step that shows it.
    pub step: u32,
    /// The same for the same items, whatever came before.
    content: u64,
    pub length: u64,
    /// Another list was put there.
    pub whole: bool,
}

/// What a list did between two steps.
#[derive(Clone, Default, Debug)]
pub struct Changes {
    pub all: Vec<Change>,
    /// The largest number that was put there.
    pub max: i64,
}

/// One program, however often it ran.
#[derive(Clone, Debug, PartialEq)]
pub struct One {
    pub first: u32,
    pub steps: u32,
    pub length: u64,
}

/// The programs of a run, by the steps they stood there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Codes {
    /// The first step of each stretch, and the number of its program.
    starts: Vec<(u32, u32)>,
    pub all: Vec<One>,
}

impl Codes {
    /// `changes` are those between two steps, and `at` is where the position stands
    /// at a step.
    pub fn new(
        changes: &[Change],
        (from, to): (u32, u32),
        length: u64,
        at: impl Fn(u32) -> Option<i64>,
    ) -> Self {
        let mut out = Self::default();
        let mut known: Map<u64, u32> = Map::default();
        let mut open = (from, 0, 0, length);
        for one in changes {
            let start = || at(open.0).is_some_and(|start| at(one.step) == Some(start));
            let back = || at(one.step - 1) != at(one.step);
            // A program that is much like the last, and that takes turns with it.
            let other = || {
                let number = known.get(&one.content);
                number.is_some_and(|number| known.get(&open.1) != Some(number))
            };
            if one.whole || back() && start() || other() {
                out.close(&mut known, open, one.step);
                open = (one.step, one.content, one.content, one.length);
            } else {
                open.2 = one.content;
                open.3 = one.length;
            }
        }
        out.close(&mut known, open, to);
        out
    }

    /// Ends the stretch that `open` began, before the step `next`.
    fn close(
        &mut self,
        known: &mut Map<u64, u32>,
        (first, begins, ends, length): (u32, u64, u64, u64),
        next: u32,
    ) {
        let new = self.all.len() as u32;
        // Its data can stand in it, so it is the same one as before when it began or
        // ended as that did.
        let begun = known.get(&begins).or(known.get(&ends)).copied();
        let number = begun.unwrap_or(new);
        known.entry(begins).or_insert(number);
        known.entry(ends).or_insert(number);
        if number == new {
            self.all.push(One {
                first,
                steps: 0,
                length,
            });
        }
        self.all[number as usize].steps += next - first;
        if self.starts.last().is_none_or(|last| last.1 != number) {
            self.starts.push((first, number));
        }
    }

    /// The number of the program at a step.
    pub fn at(&self, step: u32) -> u32 {
        match self.starts.partition_point(|start| start.0 <= step) {
            0 => 0,
            next => self.starts[next - 1].1,
        }
    }

    pub fn is_one(&self) -> bool {
        self.all.len() <= 1
    }

    /// How often another one was put there.
    pub fn turns(&self) -> usize {
        self.starts.len().saturating_sub(1)
    }
}

/// A list while its changes are read.
struct Now {
    list: u32,
    content: u64,
    /// Hashes of the items, once many of them changed at once.
    items: Option<Vec<u64>>,
    /// The step it changed at last, how many items did there, and the last of them.
    step: u32,
    count: u64,
    last: u64,
    changes: Changes,
}

/// What a value says of the program. An object can stand at another place and be the
/// same, so that is told by what it holds alone.
fn mark(hash: &FixedState, at: (u64, u64), value: Value) -> u64 {
    match value {
        value if value.is_absent() => 0,
        value if value.holds() => hash.hash_one((at, u64::MAX)),
        value => hash.hash_one((at, value.raw())),
    }
}

/// Every change of these lists behind the step `from` and before the step `to`, those
/// of the lists and objects in them included.
pub fn changes(machine: &Machine, lists: &[u32], (from, to): (u32, u32)) -> Vec<Changes> {
    let hash = FixedState::default();
    let mut index = vec![NONE; machine.places() as usize];
    for (nth, list) in (0..).zip(lists) {
        index[*list as usize] = nth;
    }
    let new = |list: &u32| Now {
        list: *list,
        content: 0,
        items: None,
        step: from,
        count: 0,
        last: u64::MAX,
        changes: Changes::default(),
    };
    let mut all: Vec<Now> = lists.iter().map(new).collect();
    let mut touched: Vec<u32> = Vec::new();
    for step in from + 1..to {
        for event in machine.events(step) {
            let (place, part) = match machine.event(event) {
                Event::One((place, Part::Item(at)), _) => (place, at + 2),
                Event::One((place, part), _) => (place, u64::from(part == Part::Length)),
                Event::Many(bulk) => (bulk.place, bulk.from + 2),
            };
            // The list itself, one that is an instruction of it, or an operand of that.
            // `way` is that from the item to what changed.
            let (mut up, mut way, mut path, mut item) = (place, part, part, None);
            for level in 0..3 {
                let nth = index[up as usize];
                if nth != NONE && (level == 0 || item.is_some()) {
                    let one = &mut all[nth as usize];
                    if one.step != step {
                        (one.step, one.count, one.last) = (step, 0, u64::MAX);
                        touched.push(nth);
                    }
                    one.take(machine, &hash, event, item.map(|item| (item, way)));
                }
                let of = machine.place(up);
                if of.parent == NONE {
                    break;
                }
                item = (of.kind == Key::Item).then_some(of.key);
                way = path;
                path = hash.hash_one((way, of.kind, of.key));
                up = of.parent;
            }
        }
        for nth in touched.drain(..) {
            all[nth as usize].note(machine, step);
        }
    }
    all.into_iter().map(|one| one.changes).collect()
}

impl Now {
    /// Takes one event into account: a change of the list itself, or of something in
    /// one of its items.
    fn take(
        &mut self,
        machine: &Machine,
        hash: &FixedState,
        event: u32,
        inside: Option<(u64, u64)>,
    ) {
        let max = &mut self.changes.max;
        match (machine.event(event), inside) {
            (Event::One(cell, after), Some((item, way))) => {
                let before = machine.before(cell, event);
                *max = after.as_whole().map_or(*max, |number| number.max(*max));
                self.change(hash, (item, way), before, after);
            }
            (Event::Many(_), Some((item, _))) => {
                self.content = hash.hash_one((self.content, event));
                self.count_item(item);
            }
            (Event::One((_, Part::Item(at)), after), None) => {
                let before = machine.before((self.list, Part::Item(at)), event);
                *max = after.as_whole().map_or(*max, |number| number.max(*max));
                self.change(hash, (at, 0), before, after);
                if let Some(items) = &mut self.items {
                    let long = items.len().max(at as usize + 1);
                    items.resize(long, 0);
                    items[at as usize] = mark(hash, (at, 0), after);
                }
            }
            (Event::One(..), None) => {}
            (Event::Many(bulk), None) => {
                self.count += bulk.count;
                let end = bulk.from + bulk.count;
                if end > WHOLE {
                    self.content = hash.hash_one((self.content, event));
                    return;
                }
                if self.items.is_none() {
                    let long = machine.length(self.list, self.step - 1).min(WHOLE);
                    let at = |at| machine.before((self.list, Part::Item(at)), event);
                    let items = (0..long).map(|item| mark(hash, (item, 0), at(item)));
                    self.items = Some(items.collect());
                }
                let items = self.items.as_mut().expect("just made");
                items.resize(items.len().max(end as usize), 0);
                for at in bulk.from..end {
                    let value = machine.bulk_value(bulk, at);
                    *max = value.as_whole().map_or(*max, |number| number.max(*max));
                    let new = mark(hash, (at, 0), value);
                    let old = std::mem::replace(&mut items[at as usize], new);
                    self.content = self.content.wrapping_add(new).wrapping_sub(old);
                }
            }
        }
    }

    fn change(&mut self, hash: &FixedState, at: (u64, u64), before: Value, after: Value) {
        let (old, new) = (mark(hash, at, before), mark(hash, at, after));
        self.content = self.content.wrapping_add(new).wrapping_sub(old);
        if old != new {
            self.count_item(at.0);
        }
    }

    /// Counts an item once, however much in it changed.
    fn count_item(&mut self, item: u64) {
        if self.last != item {
            self.last = item;
            self.count += 1;
        }
    }

    /// Notes what a step did, once all its events were taken.
    fn note(&mut self, machine: &Machine, step: u32) {
        let length = |step| machine.length(self.list, step);
        let (before, after) = (length(step - 1), length(step));
        if self.count == 0 && before == after {
            return;
        }
        let called = || machine.depth(step) != machine.depth(step - 1);
        let whole = self.count > FEW
            || before.abs_diff(after) > FEW
            || self.count > 0 && (before != after || called());
        self.changes.all.push(Change {
            step,
            content: self.content,
            length: after,
            whole,
        });
    }
}

/// The changes of a place that says at each step which list or which text it is:
/// `turns` has the step, the number of the one it is from there on, and its length.
pub fn turned(turns: &[(u32, u64, u64)], (from, to): (u32, u32)) -> Vec<Change> {
    let hash = FixedState::default();
    let inside = turns.iter().filter(|turn| turn.0 > from && turn.0 < to);
    let one = |(step, number, length): &(u32, u64, u64)| Change {
        step: *step,
        content: hash.hash_one(number),
        length: *length,
        whole: true,
    };
    inside.map(one).collect()
}
