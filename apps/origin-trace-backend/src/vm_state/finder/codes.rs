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
use std::{collections::HashSet, hash::BuildHasher};

/// Items up to which a list is hashed whole when many of them change at once. In a
/// longer one each such change is a program of its own.
const WHOLE: u64 = 1 << 24;
/// Items of all changes together that are looked at for it, and then the rest are
/// programs of their own too. A list says how long it is, and may hold little.
const LOOKED: u64 = 1 << 25;
/// Items that one instruction may write. More of them are another list.
const FEW: u64 = 3;
/// Or they are the instruction that runs next, decrypted where it stands. With the one
/// before it, which can be put back, that is the most that changes at once.
const NEAR: usize = 24;
/// How far those items stand from the position.
pub const REACH: i64 = 12;
/// Different places at which that is seen before it is believed.
pub const PLACES: usize = 3;

/// What one step did to a list that can be a program.
#[derive(Clone, Debug)]
pub struct Change {
    /// The step that shows it.
    pub step: u32,
    /// The same for the same items, whatever came before.
    content: u64,
    pub length: u64,
    /// Another list was put there.
    pub whole: bool,
    /// The items that changed, when they can be one or two instructions of the same one.
    items: Box<[u64]>,
}

impl Change {
    /// Whether all that changed stands where the position is at this step, or where it
    /// was at the one before.
    fn is_near(&self, at: impl Fn(u32) -> Option<i64>) -> bool {
        let ways = [at(self.step), at(self.step - 1)];
        !self.items.is_empty() && self.items.iter().all(|item| is_near(*item, ways))
    }
}

/// Whether an item of a program stands where the position is, or where it was.
pub fn is_near(item: u64, ways: [Option<i64>; 2]) -> bool {
    let mut ways = ways.iter().flatten();
    ways.any(|at| (item as i64).abs_diff(*at) <= REACH as u64)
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
    /// Steps on which the next instruction was put into its place just before it ran.
    pub opened: usize,
    /// Steps on which something else in a program was written, without those that put
    /// another one there.
    pub writes: usize,
}

/// Whether instructions are decrypted where they stand, just before they run: again and
/// again the item so far from the position is a new one, at one place after the other. A
/// short program that is put there is new only where it starts, and data that stands in a
/// program does not go along with the position.
fn is_opened(changes: &[Change], at: &impl Fn(u32) -> Option<i64>) -> bool {
    let mut known: HashSet<u64, FixedState> = HashSet::default();
    let new = changes.iter().filter(|one| known.insert(one.content));
    let (mut all, mut places) = (0, HashSet::<i64, FixedState>::default());
    let mut there = [0; 2 * REACH as usize + 1];
    for one in new {
        all += 1;
        let Some(position) = at(one.step).filter(|_| one.is_near(at)) else {
            continue;
        };
        places.insert(position);
        for item in &one.items {
            let nth = usize::try_from(*item as i64 - position + REACH);
            if let Some(count) = nth.ok().and_then(|nth| there.get_mut(nth)) {
                *count += 1;
            }
        }
    }
    let most = there.into_iter().max().unwrap_or(0);
    places.len() >= PLACES && most * 10 >= all * 9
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
        let is_opened = is_opened(changes, &at);
        let mut writes = Vec::new();
        for one in changes {
            if is_opened && one.is_near(&at) {
                out.opened += 1;
                open.2 = one.content;
                continue;
            }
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
                writes.push(one.step);
                open.2 = one.content;
                open.3 = one.length;
            }
        }
        out.close(&mut known, open, to);
        let stays = |step: &&u32| out.at(**step) == out.at(**step - 1);
        out.writes = writes.iter().filter(stays).count();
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

/// Hashes of the items of a list, 0 for those that are not there.
#[derive(Default)]
struct Marks(Map<u64, Box<[u64; MARKS]>>);

/// Items of a part of them.
const MARKS: usize = 256;

impl Marks {
    /// Takes the place of what is there for an item, and says what that was.
    fn put(&mut self, at: u64, mark: u64) -> u64 {
        let (part, inside) = (at / MARKS as u64, at as usize % MARKS);
        if mark == 0 && !self.0.contains_key(&part) {
            return 0;
        }
        let part = self.0.entry(part);
        let part = part.or_insert_with(|| Box::new([0; MARKS]));
        std::mem::replace(&mut part[inside], mark)
    }
}

/// A list while its changes are read.
struct Now {
    list: u32,
    content: u64,
    /// Hashes of the items, once many of them changed at once.
    items: Option<Marks>,
    /// The step it changed at last, how many items did there, and the last of them.
    step: u32,
    count: u64,
    last: u64,
    /// The first of them.
    near: Vec<u64>,
    changes: Changes,
}

/// How large a number of a program is. One that has its highest bit set can be negative.
pub fn size(number: i64) -> i64 {
    if number < -0xffff {
        number & 0xffff_ffff
    } else {
        number
    }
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
        near: Vec::new(),
        changes: Changes::default(),
    };
    let mut all: Vec<Now> = lists.iter().map(new).collect();
    let (mut touched, mut looked): (Vec<u32>, u64) = (Vec::new(), 0);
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
                        one.near.clear();
                        touched.push(nth);
                    }
                    let item = item.map(|item| (item, way));
                    one.take(machine, &hash, event, item, &mut looked);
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
        looked: &mut u64,
    ) {
        let max = &mut self.changes.max;
        match (machine.event(event), inside) {
            (Event::One(cell, after), Some((item, way))) => {
                let before = machine.before(cell, event);
                *max = after
                    .as_whole()
                    .map_or(*max, |number| size(number).max(*max));
                self.change(hash, (item, way), before, after);
            }
            (Event::Many(_), Some((item, _))) => {
                self.content = hash.hash_one((self.content, event));
                self.count_item(item);
            }
            (Event::One((_, Part::Item(at)), after), None) => {
                let before = machine.before((self.list, Part::Item(at)), event);
                *max = after
                    .as_whole()
                    .map_or(*max, |number| size(number).max(*max));
                self.change(hash, (at, 0), before, after);
                if let Some(items) = &mut self.items {
                    items.put(at, mark(hash, (at, 0), after));
                }
            }
            (Event::One(..), None) => {}
            (Event::Many(bulk), None) => {
                self.count += bulk.count;
                *looked = looked.saturating_add(bulk.count);
                if bulk.from + bulk.count > WHOLE || *looked > LOOKED {
                    self.content = hash.hash_one((self.content, event));
                    self.near.resize(NEAR + 1, u64::MAX);
                    return;
                }
                if self.items.is_none() {
                    let mut items = Marks::default();
                    for step in [self.step - 1, self.step] {
                        let (there, _) = machine.items(self.list, step, 0, WHOLE as usize);
                        for at in there {
                            let value = machine.before((self.list, Part::Item(at)), event);
                            items.put(at, mark(hash, (at, 0), value));
                        }
                    }
                    self.items = Some(items);
                }
                let items = self.items.as_mut().expect("just made");
                for at in bulk.from..bulk.from + bulk.count {
                    let value = machine.bulk_value(bulk, at);
                    *max = value
                        .as_whole()
                        .map_or(*max, |number| size(number).max(*max));
                    let new = mark(hash, (at, 0), value);
                    let old = items.put(at, new);
                    self.content = self.content.wrapping_add(new).wrapping_sub(old);
                    if old != new && self.near.len() <= NEAR {
                        self.near.push(at);
                    }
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
            if self.near.len() <= NEAR {
                self.near.push(item);
            }
        }
    }

    /// Notes what a step did, once all its events were taken.
    fn note(&mut self, machine: &Machine, step: u32) {
        let length = |step| machine.length(self.list, step);
        let (before, after) = (length(step - 1), length(step));
        if self.count == 0 && before == after {
            return;
        }
        let called = machine.depth(step) != machine.depth(step - 1);
        let whole = self.count > FEW
            || before.abs_diff(after) > FEW
            || self.count > 0 && (before != after || called);
        let can_be_near = before == after && !called && self.near.len() <= NEAR;
        self.changes.all.push(Change {
            step,
            content: self.content,
            length: after,
            whole,
            items: self.near.iter().copied().filter(|_| can_be_near).collect(),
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
        items: Box::default(),
    };
    inside.map(one).collect()
}
