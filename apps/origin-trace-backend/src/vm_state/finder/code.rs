//! A list that may be a program, and the ways to cut its numbers.
use super::{
    super::{
        machine::{Cell, Key, Machine, NONE, Part},
        value::{Tag, Value},
    },
    codes::{self, Change, Codes},
    window::{List, Map, Window, behind, standing},
};

/// Parts of one instruction that is a list or an object of its own.
pub const PARTS: usize = 8;
/// Items looked at to say what a list holds.
const LOOKED: u64 = 1 << 16;
/// Letters of all the texts of one place that are kept.
const LETTERS: usize = 32 << 20;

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
            (number >> self.shift) % (1 << self.width)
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
    bodies: Vec<Body>,
    /// The first step from which on it is which of them, or none. Empty for a place
    /// that is always the first.
    turns: Vec<(u32, u32)>,
    texts: Map<u64, Vec<u16>>,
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

impl Candidate {
    /// Steps on which something in it was written, without those that put another
    /// program there.
    pub fn writes(&self, codes: &Codes) -> usize {
        let stays = |step| codes.at(step) == codes.at(step - 1);
        let written = |one: &&Change| !one.whole && stays(one.step);
        self.changes.iter().filter(written).count()
    }
}

impl Code {
    /// The list as a program, when it can be one. `longest` is a step at which it was
    /// the longest, and `max` the largest number that was put there.
    fn new(
        machine: &Machine,
        list: &List,
        (longest, length): (u32, u64),
        max: i64,
    ) -> Option<Self> {
        let mut code = Self {
            place: list.place,
            kind: Kind::Text,
            max,
            bodies: Vec::new(),
            turns: Vec::new(),
            texts: Map::default(),
        };
        if length < 8 {
            return None;
        }
        if list.text {
            code.read_texts(machine);
            return Some(code);
        }
        code.read_turns(machine);
        let looked = length.min(LOOKED);
        // Of a very long list, items from all over it.
        let apart = length / looked;
        let body = code.body(longest)?.place;
        let (mut whole, mut held) = (0u64, 0u64);
        for nth in 0..looked {
            let value = machine.at((body, Part::Item(nth * apart)), longest);
            if let Some(number) = value.as_whole() {
                whole += 1;
                code.max = code.max.max(number);
            }
            held += u64::from(value.holds());
        }
        if whole * 10 >= looked * 9 {
            code.kind = Kind::Numbers;
        } else if held * 10 >= looked * 9 {
            code.kind = Kind::Lists;
            for body in &mut code.bodies {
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

    /// The letters of every text that ever stood at the place.
    fn read_texts(&mut self, machine: &Machine) {
        let own = standing(machine, self.place);
        let mut letters = 0;
        for write in machine.writes(own, 0, machine.steps() - 1) {
            let number = write.value.bits();
            if write.value.tag() == Tag::Text
                && letters < LETTERS
                && !self.texts.contains_key(&number)
            {
                let units = machine.texts.units(number);
                letters += units.len();
                self.texts.insert(number, units);
            }
        }
    }

    /// The lists the place is over the run. One that stands nearer somewhere else is
    /// "the same as" there.
    fn read_turns(&mut self, machine: &Machine) {
        let mut turns: Vec<(u32, u32)> = Vec::new();
        for write in machine.writes(standing(machine, self.place), 0, machine.steps() - 1) {
            let (place, value) = behind(machine, self.place, write.step);
            if !matches!(value.tag(), Tag::List | Tag::Object) {
                turns.push((write.step, NONE));
                continue;
            }
            let known = self.bodies.iter().position(|body| body.place == place);
            let nth = known.unwrap_or(self.bodies.len());
            if known.is_none() {
                self.bodies.push(Body {
                    place,
                    below: Map::default(),
                });
            }
            turns.push((write.step, nth as u32));
        }
        turns.dedup_by_key(|turn| turn.1);
        // Mostly it is one list at the place itself.
        if self.bodies.iter().any(|body| body.place != self.place) {
            self.turns = turns;
        }
    }

    fn body(&self, step: u32) -> Option<&Body> {
        let nth = match self.turns.partition_point(|turn| turn.0 <= step) {
            _ if self.turns.is_empty() => 0,
            0 => return None,
            next => self.turns[next - 1].1,
        };
        self.bodies.get(nth as usize)
    }

    /// The lists it was, when the place only says which one it is the same as.
    /// Whether a place is the program, or stands in it.
    pub fn has(&self, machine: &Machine, place: u32) -> bool {
        let of = |place: u32| machine.place(place).parent;
        let is = |one: &u32| *one == self.place || self.bodies().any(|body| body == *one);
        std::iter::successors(Some(place), |one| (*one != NONE).then(|| of(*one)))
            .take(3)
            .take_while(|one| *one != NONE)
            .any(|one| is(&one))
    }

    pub fn bodies(&self) -> impl Iterator<Item = u32> + '_ {
        self.bodies.iter().map(|body| body.place)
    }

    /// The programs that stood at the place over the whole run. `at` is where the
    /// position stands at a step.
    pub fn codes(&self, machine: &Machine, at: impl Fn(u32) -> Option<i64>) -> Codes {
        let run = (0, machine.steps());
        let length = |value: Value, step: u32| match self.kind {
            Kind::Text => self.texts.get(&value.bits()).map_or(0, Vec::len) as u64,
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

/// The lists of a window that can be programs.
pub fn programs(window: &Window) -> Vec<Candidate> {
    let few = window.moves() * 2 / 5;
    let machine = window.machine;
    let steps = (window.from, window.from + window.steps as u32);
    let lists = window.lists.iter().enumerate();
    let quiet: Vec<(usize, &List)> = lists.filter(|(_, list)| list.touched() <= few).collect();
    let own: Vec<u32> = quiet.iter().map(|(_, list)| list.place).collect();
    let all = codes::changes(machine, &own, steps);
    let mut out = Vec::new();
    for ((nth, list), found) in quiet.into_iter().zip(all) {
        let (mut changes, mut length) = (found.all, list.length);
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
        if changes.len() > few {
            continue;
        }
        let longest = changes
            .iter()
            .map(|one| (one.step, one.length))
            .fold((window.from, length), |a, b| if b.1 > a.1 { b } else { a });
        if let Some(code) = Code::new(machine, list, longest, found.max) {
            out.push(Candidate {
                list: nth,
                code,
                changes,
                length,
            });
        }
    }
    out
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
