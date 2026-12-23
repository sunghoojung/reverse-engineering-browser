//! A list that may be a program, and the ways to cut its numbers.
use super::{
    super::{
        machine::{Cell, Key, Machine, NONE, Part},
        value::{Tag, Value},
    },
    codes::{self, Change, Codes},
    window::{List, Map, Window, behind, depth, standing},
};
use std::{ops::Range, sync::Arc};

/// Parts of one instruction that is a list or an object of its own.
pub const PARTS: usize = 8;
/// Items looked at to say what a list holds.
const LOOKED: u64 = 1 << 16;
/// Those looked at first, which is enough to leave out most lists that hold no program.
const FIRST: u64 = 64;
/// Letters of the texts of one place that are kept.
const LETTERS: usize = 32 << 20;
/// Lists of a window that are looked into: those that stand nearest to the dispatcher.
const TRIED: usize = 1024;

/// Some bits of a number. One number can hold the operation and its operands side
/// by side.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Cut {
    pub shift: u8,
    pub width: u8,
}

impl Cut {
    pub const WHOLE: Cut = Cut {
        shift: 0,
        width: 32,
    };

    pub fn is_whole(self) -> bool {
        self.width == 32
    }

    pub fn of(self, number: i64) -> i64 {
        if self.is_whole() {
            number
        } else {
            (number >> self.shift) & ((1 << self.width) - 1)
        }
    }

    pub fn words(self) -> String {
        format!("bits {} to {}", self.shift, self.shift + self.width - 1)
    }
}

const fn cut(shift: u8, width: u8) -> Cut {
    Cut { shift, width }
}

/// Where an instruction may name a slot.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Operand {
    /// Numbers behind the operation; or the part, when an instruction is a list.
    pub ahead: u8,
    pub cut: Cut,
    pub part: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Numbers,
    Text,
    Lists,
}

/// A list that holds the program, for as long as the place is that list.
#[derive(Clone)]
struct Body {
    place: u32,
    /// The places of its items that are objects.
    below: Map<u64, u32>,
}

#[derive(Clone)]
pub struct Code {
    pub place: u32,
    pub kind: Kind,
    /// The largest number in it.
    pub max: i64,
    bodies: Arc<Vec<Body>>,
    /// The first step from which on it is which of them, or none. Empty for a place
    /// that is always the first.
    turns: Vec<(u32, u32)>,
    texts: Arc<Texts>,
    flat: Option<Flat>,
}

/// The letters of texts, by their numbers. Many places can have the same.
type Texts = Map<u64, Arc<[u16]>>;

/// The numbers of a program over steps on which nothing in it changed: a reading looks
/// at each of them many times.
#[derive(Clone)]
struct Flat {
    steps: Range<u32>,
    items: Arc<[Value]>,
}

/// A list of a window that can be the program, and what was put there.
pub struct Candidate {
    /// The number of the list in the window.
    pub list: usize,
    pub code: Code,
    pub changes: Vec<Change>,
    /// Its length when the window starts.
    pub length: u64,
}

impl Code {
    /// The list as a program, when it can be one. `longest` is a step at which it was
    /// the longest, and `max` the largest number that was put there.
    fn new(
        machine: &Machine,
        list: &List,
        (longest, length): (u32, u64),
        max: i64,
        (steps, texts): (Range<u32>, &mut Texts),
    ) -> Option<Self> {
        let mut code = Self {
            place: list.place,
            kind: Kind::Text,
            max,
            bodies: Arc::default(),
            turns: Vec::new(),
            texts: Arc::default(),
            flat: None,
        };
        if length < 8 {
            return None;
        }
        if list.text {
            code.read_texts(machine, steps, texts);
            return Some(code);
        }
        code.read_turns(machine);
        let body = code.body(longest)?.place;
        let mut max = max;
        // Of a very long list, items from all over it.
        let mut look = |most: u64| {
            let looked = length.min(most);
            let (mut whole, mut held) = (0u64, 0u64);
            for nth in 0..looked {
                let value = machine.at((body, Part::Item(nth * (length / looked))), longest);
                if let Some(number) = value.as_whole() {
                    whole += 1;
                    max = max.max(codes::size(number));
                }
                held += u64::from(value.holds());
            }
            (looked, whole, held)
        };
        let (first, whole, held) = look(FIRST);
        if whole.max(held) * 2 < first {
            return None;
        }
        let (looked, whole, held) = look(LOOKED);
        let apart = length / looked;
        code.max = max;
        if whole * 10 >= looked * 9 {
            code.kind = Kind::Numbers;
        } else if held * 10 >= looked * 9 {
            code.kind = Kind::Lists;
            for body in Arc::make_mut(&mut code.bodies) {
                for child in machine.children(body.place) {
                    let place = machine.place(*child);
                    if place.kind == Key::Item {
                        body.below.insert(place.key, *child);
                    }
                }
            }
            let parted = (0..looked).filter(|nth| {
                let part = |part| code.part(machine, longest, (nth * apart) as i64, part);
                part(0).is_some_and(|value| !value.holds()) && part(PARTS).is_none()
            });
            if (parted.count() as u64) * 10 < looked * 9 {
                return None;
            }
        } else {
            return None;
        }
        Some(code)
    }

    /// The letters of the texts that stand at the place on these steps.
    fn read_texts(&mut self, machine: &Machine, steps: Range<u32>, known: &mut Texts) {
        let own = standing(machine, self.place);
        let first = machine.at(own, steps.start);
        let later = machine.writes(own, steps.start, steps.end - 1);
        let mut letters = 0;
        let mut texts = Texts::default();
        for value in std::iter::once(first).chain(later.map(|write| write.value)) {
            if value.tag() != Tag::Text || texts.contains_key(&value.bits()) {
                continue;
            }
            letters += machine.texts.len(value.bits()) as usize;
            if letters > LETTERS {
                break;
            }
            let units = known
                .entry(value.bits())
                .or_insert_with(|| machine.texts.units(value.bits()).into());
            texts.insert(value.bits(), Arc::clone(units));
        }
        self.texts = Arc::new(texts);
    }

    /// Gets it ready for every step of the run, not only for those of a window.
    pub fn widen(&mut self, machine: &Machine) {
        if self.kind == Kind::Text {
            self.read_texts(machine, 0..machine.steps(), &mut Texts::default());
        }
    }

    /// Reads the whole program at once, when nothing in it changes on these steps.
    fn read_flat(&mut self, machine: &Machine, steps: Range<u32>, length: u64) {
        let step = steps.start;
        let items = match self.kind {
            Kind::Numbers if length <= LOOKED && self.turns.is_empty() => {
                let read = |at| self.read(machine, step, at as i64).unwrap_or(Value::ABSENT);
                (0..length).map(read).collect()
            }
            Kind::Text => {
                let text = machine.at(standing(machine, self.place), step);
                let units = self
                    .texts
                    .get(&text.bits())
                    .filter(|_| text.tag() == Tag::Text);
                let Some(units) = units else { return };
                units
                    .iter()
                    .map(|unit| Value::whole((*unit).into()))
                    .collect()
            }
            _ => return,
        };
        self.flat = Some(Flat { steps, items });
    }

    /// The lists the place is over the run. One that stands nearer somewhere else is
    /// "the same as" there.
    fn read_turns(&mut self, machine: &Machine) {
        let mut turns: Vec<(u32, u32)> = Vec::new();
        let mut bodies: Vec<Body> = Vec::new();
        let mut known: Map<u32, u32> = Map::default();
        for write in machine.writes(standing(machine, self.place), 0, machine.steps() - 1) {
            let (place, value) = behind(machine, self.place, write.step);
            if !matches!(value.tag(), Tag::List | Tag::Object) {
                turns.push((write.step, NONE));
                continue;
            }
            let nth = *known.entry(place).or_insert(bodies.len() as u32);
            if nth as usize == bodies.len() {
                bodies.push(Body {
                    place,
                    below: Map::default(),
                });
            }
            turns.push((write.step, nth));
        }
        turns.dedup_by_key(|turn| turn.1);
        // Mostly it is one list at the place itself.
        if bodies.iter().any(|body| body.place != self.place) {
            self.turns = turns;
        }
        self.bodies = Arc::new(bodies);
    }

    fn body(&self, step: u32) -> Option<&Body> {
        let nth = match self.turns.partition_point(|turn| turn.0 <= step) {
            _ if self.turns.is_empty() => 0,
            0 => return None,
            next => self.turns[next - 1].1,
        };
        self.bodies.get(nth as usize)
    }

    /// Which items of the program these of a place are, or the one that they stand in.
    pub fn items(&self, machine: &Machine, place: u32, items: Range<u64>) -> Option<Range<u64>> {
        let (mut place, mut items) = (place, items);
        for _ in 0..3 {
            if place == self.place || self.bodies().any(|body| body == place) {
                return Some(items);
            }
            let one = machine.place(place);
            if one.parent == NONE {
                break;
            }
            // What stands in a property of it is in no item.
            items = match one.kind {
                Key::Item => one.key..one.key + 1,
                _ => 0..0,
            };
            place = one.parent;
        }
        None
    }

    /// Whether a place is the program, or stands in it.
    pub fn has(&self, machine: &Machine, place: u32) -> bool {
        self.items(machine, place, 0..0).is_some()
    }

    /// The lists it was, when the place only says which one it is the same as.
    pub fn bodies(&self) -> impl Iterator<Item = u32> + '_ {
        self.bodies.iter().map(|body| body.place)
    }

    /// The programs that stood at the place over the whole run. `at` is where the
    /// position stands at a step.
    pub fn codes(&self, machine: &Machine, at: impl Fn(u32) -> Option<i64>) -> Codes {
        let run = (0, machine.steps());
        let length = |value: Value, step: u32| match self.kind {
            Kind::Text => self.texts.get(&value.bits()).map_or(0, |text| text.len()) as u64,
            _ => length_of(machine, self.place, step),
        };
        let own = standing(machine, self.place);
        let changes = if self.kind == Kind::Text || !self.turns.is_empty() {
            turned(machine, own, run, length)
        } else {
            let all = codes::changes(machine, &[self.place], run);
            all.into_iter().next().unwrap_or_default().all
        };
        Codes::new(&changes, run, length(machine.at(own, 0), 0), at)
    }

    /// What stands at a place of the program: the number, the letter's number, or
    /// the first part of the instruction.
    pub fn read(&self, machine: &Machine, step: u32, at: i64) -> Option<Value> {
        let item = u64::try_from(at).ok()?;
        if let Some(flat) = &self.flat
            && flat.steps.contains(&step)
        {
            let value = *flat.items.get(item as usize)?;
            return (!value.is_absent()).then_some(value);
        }
        match self.kind {
            Kind::Numbers => {
                let value = machine.at((self.body(step)?.place, Part::Item(item)), step);
                (!value.is_absent()).then_some(value)
            }
            Kind::Text => {
                let text = machine.at(standing(machine, self.place), step);
                let units = (text.tag() == Tag::Text).then(|| self.texts.get(&text.bits()))??;
                Some(Value::whole(i64::from(*units.get(item as usize)?)))
            }
            Kind::Lists => self.part(machine, step, at, 0),
        }
    }

    /// A part of an instruction that is a list or an object.
    pub fn part(&self, machine: &Machine, step: u32, at: i64, part: usize) -> Option<Value> {
        let item = u64::try_from(at).ok()?;
        let body = self.body(step)?;
        let mut value = machine.at((body.place, Part::Item(item)), step);
        let mut place = body.below.get(&item).copied().unwrap_or(NONE);
        if value.tag() == Tag::Same {
            (place, value) = behind(machine, value.bits() as u32, step);
        }
        if !value.holds() || place == NONE {
            return None;
        }
        let value = if value.tag() == Tag::List {
            machine.at((place, Part::Item(part as u64)), step)
        } else {
            let named = |child: &&u32| {
                let kind = machine.place(**child).kind;
                matches!(kind, Key::Name | Key::Private | Key::Item)
            };
            let child = *machine.children(place).iter().filter(named).nth(part)?;
            machine.at(standing(machine, child), step)
        };
        (!value.is_absent()).then_some(value)
    }

    /// The place of the instruction itself, when it is a list or an object.
    pub fn instruction(&self, machine: &Machine, step: u32, at: i64) -> Option<u32> {
        let item = u64::try_from(at).ok()?;
        let body = self.body(step)?;
        let value = machine.at((body.place, Part::Item(item)), step);
        match value.tag() {
            Tag::Same => Some(behind(machine, value.bits() as u32, step).0),
            _ => body.below.get(&item).copied().filter(|_| value.holds()),
        }
    }

    /// What an operand of the instruction at `at` says.
    pub fn operand(&self, machine: &Machine, step: u32, at: i64, which: Operand) -> Option<i64> {
        if which.part {
            return self.part(machine, step, at, which.ahead.into())?.as_whole();
        }
        let value = self.read(machine, step, at + i64::from(which.ahead))?;
        Some(which.cut.of(value.as_whole()?))
    }

    /// Ways to cut the operation out of a number: the usual ones.
    pub fn cuts(&self) -> Vec<Cut> {
        let mut out = vec![Cut::WHOLE];
        if self.kind == Kind::Numbers {
            let usual: &[(u8, u8)] = match self.max {
                ..=0xff => &[(4, 4), (0, 4), (0, 5), (0, 6)],
                0x100..=0xffff => &[(12, 4), (8, 8), (0, 8), (0, 4), (0, 6)],
                _ => &[(24, 8), (26, 6), (28, 4), (0, 8), (0, 7), (0, 6), (0, 5)],
            };
            out.extend(usual.iter().map(|(shift, width)| cut(*shift, *width)));
        }
        out
    }

    /// Where the instruction may name a slot, when the operation is this cut.
    pub fn operands(&self, view: Cut) -> Vec<Operand> {
        let whole = |ahead, part| Operand {
            ahead,
            cut: Cut::WHOLE,
            part,
        };
        if self.kind == Kind::Lists {
            return (1..PARTS as u8).map(|part| whole(part, true)).collect();
        }
        let mut out: Vec<Operand> = (1..=6).map(|ahead| whole(ahead, false)).collect();
        if self.kind == Kind::Text {
            return out;
        }
        if self.max <= 0xff {
            for ahead in u8::from(view.is_whole())..=2 {
                for half in [cut(4, 4), cut(0, 4)] {
                    if ahead > 0 || half.shift != view.shift {
                        out.push(Operand {
                            ahead,
                            cut: half,
                            part: false,
                        });
                    }
                }
            }
        } else if !view.is_whole() {
            for width in [8u8, 5, 4] {
                let apart = if width == 5 { 1 } else { 4 };
                for shift in (0..=32 - width).step_by(apart) {
                    if 1i64 << shift <= self.max
                        && (shift >= view.shift + view.width || shift + width <= view.shift)
                    {
                        out.push(Operand {
                            ahead: 0,
                            cut: cut(shift, width),
                            part: false,
                        });
                    }
                }
            }
        }
        out
    }
}

/// The lists of a window that can be programs of so many items at least, and how many of
/// them were not looked into. One that changes at most steps is none, unless `is_opened`
/// says that its next instruction is put there each time.
pub fn programs(
    window: &Window,
    shortest: u64,
    chosen: Option<u32>,
    is_opened: impl Fn(&List) -> bool,
) -> (Vec<Candidate>, usize) {
    let few = window.moves() * 2 / 5;
    let machine = window.machine;
    let steps = (window.from, window.from + window.steps as u32);
    let quiet: Vec<(usize, &List, bool)> = (window.lists.iter().enumerate())
        .filter(|(_, list)| chosen.is_none_or(|one| one == list.place))
        .map(|(nth, list)| (nth, list, list.touched() > few))
        .filter(|(_, list, often)| !often || is_opened(list))
        .collect();
    let own: Vec<u32> = quiet.iter().map(|one| one.1.place).collect();
    let all = codes::changes(machine, &own, steps);
    let mut found = Vec::new();
    for ((nth, list, often), put) in quiet.into_iter().zip(all) {
        let (mut changes, mut length) = (put.all, list.length);
        if list.text || list.turns {
            let long = |value: Value, step: u32| match value.tag() {
                Tag::Text if list.text => machine.texts.len(value.bits()),
                _ if list.text => 0,
                _ => length_of(machine, list.place, step),
            };
            let own = standing(machine, list.place);
            changes = turned(machine, own, steps, long);
            length = long(machine.at(own, window.from), window.from);
        }
        let longest = changes
            .iter()
            .map(|one| (one.step, one.length))
            .fold((window.from, length), |a, b| if b.1 > a.1 { b } else { a });
        if (often || changes.len() <= few) && longest.1 >= shortest {
            found.push((nth, changes, length, longest, put.max));
        }
    }
    let left_out = found.len().saturating_sub(TRIED);
    if left_out > 0 {
        found.sort_by_key(|one| depth(machine, window.lists[one.0].place));
        found.truncate(TRIED);
        found.sort_by_key(|one| one.0);
    }
    let mut texts = Texts::default();
    let mut out = Vec::new();
    for (nth, changes, length, longest, max) in found {
        let (list, texts) = (&window.lists[nth], (steps.0..steps.1, &mut texts));
        if let Some(mut code) = Code::new(machine, list, longest, max, texts) {
            if changes.is_empty() {
                code.read_flat(machine, steps.0..steps.1, length);
            }
            out.push(Candidate {
                list: nth,
                code,
                changes,
                length,
            });
        }
    }
    (out, left_out)
}

/// What was put at a cell between two steps, when that says which text or which list
/// it is. `length` is that of the one it is from a step on.
fn turned(
    machine: &Machine,
    own: Cell,
    (from, to): (u32, u32),
    length: impl Fn(Value, u32) -> u64,
) -> Vec<Change> {
    let writes = machine.writes(own, from, to - 1);
    let turns: Vec<(u32, u64, u64)> = writes
        .map(|write| {
            (
                write.step,
                write.value.raw(),
                length(write.value, write.step),
            )
        })
        .collect();
    codes::turned(&turns, (from, to))
}

/// Items of the list a place is at a step, wherever that stands.
pub fn length_of(machine: &Machine, place: u32, step: u32) -> u64 {
    let (place, value) = behind(machine, place, step);
    if matches!(value.tag(), Tag::List | Tag::Object) {
        machine.length(place, step)
    } else {
        0
    }
}
