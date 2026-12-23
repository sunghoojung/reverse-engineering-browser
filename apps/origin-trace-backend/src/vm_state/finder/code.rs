//! A list that may be a program, and the ways to cut its numbers.
use super::{
    super::{
        machine::{Key, Machine, Part},
        value::{Tag, Value},
    },
    window::{List, Map, Window, behind},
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

#[derive(Clone)]
pub struct Code {
    pub place: u32,
    pub kind: Kind,
    /// The largest number in it.
    pub max: i64,
    /// Items when the window starts, or letters.
    pub length: u64,
    /// The places of its items that are objects.
    below: Map<u64, u32>,
    texts: Map<u64, Vec<u16>>,
}

impl Code {
    /// The list as a program, when it can be one at the step `from`.
    pub fn new(machine: &Machine, list: &List, from: u32) -> Option<Self> {
        let mut code = Self {
            place: list.place,
            kind: Kind::Text,
            max: 0,
            length: list.length,
            below: Map::default(),
            texts: Map::default(),
        };
        if list.length < 8 {
            return None;
        }
        if list.text {
            code.read_texts(machine);
            return Some(code);
        }
        let looked = list.length.min(LOOKED);
        // Of a very long list, items from all over it.
        let apart = list.length / looked;
        let (mut whole, mut held) = (0u64, 0u64);
        for nth in 0..looked {
            let value = machine.at((list.place, Part::Item(nth * apart)), from);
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
            for child in machine.children(list.place) {
                let place = machine.place(*child);
                if place.kind == Key::Item {
                    code.below.insert(place.key, *child);
                }
            }
            let parted = (0..looked).filter(|nth| {
                let first = code.part(machine, from, (nth * apart) as i64, 0);
                first.is_some_and(|value| !value.holds())
                    && code
                        .part(machine, from, (nth * apart) as i64, PARTS)
                        .is_none()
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
        let own = super::window::standing(machine, self.place);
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

    /// What stands at a place of the program: the number, the letter's number, or
    /// the first part of the instruction.
    pub fn read(&self, machine: &Machine, step: u32, at: i64) -> Option<Value> {
        let item = u64::try_from(at).ok()?;
        match self.kind {
            Kind::Numbers => {
                let value = machine.at((self.place, Part::Item(item)), step);
                (!value.is_absent()).then_some(value)
            }
            Kind::Text => {
                let text = machine.at(super::window::standing(machine, self.place), step);
                let units = (text.tag() == Tag::Text).then(|| self.texts.get(&text.bits()))??;
                Some(Value::whole(i64::from(*units.get(item as usize)?)))
            }
            Kind::Lists => self.part(machine, step, at, 0),
        }
    }

    /// A part of an instruction that is a list or an object.
    pub fn part(&self, machine: &Machine, step: u32, at: i64, part: usize) -> Option<Value> {
        let item = u64::try_from(at).ok()?;
        let mut value = machine.at((self.place, Part::Item(item)), step);
        let mut place = *self.below.get(&item).unwrap_or(&u32::MAX);
        if value.tag() == Tag::Same {
            (place, value) = behind(machine, value.bits() as u32, step);
        }
        if !value.holds() || place == u32::MAX {
            return None;
        }
        let value = if value.tag() == Tag::List {
            machine.at((place, Part::Item(part as u64)), step)
        } else {
            let child = *machine.children(place).get(part)?;
            machine.at(super::window::standing(machine, child), step)
        };
        (!value.is_absent()).then_some(value)
    }

    /// The place of the instruction itself, when it is a list or an object.
    pub fn instruction(&self, machine: &Machine, step: u32, at: i64) -> Option<u32> {
        let item = u64::try_from(at).ok()?;
        let value = machine.at((self.place, Part::Item(item)), step);
        match value.tag() {
            Tag::Same => Some(behind(machine, value.bits() as u32, step).0),
            _ => self.below.get(&item).copied().filter(|_| value.holds()),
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

    /// Ways to cut the operation out of a number. With the handlers known every way
    /// can be judged, without them only the usual ones are tried.
    pub fn cuts(&self, picked: bool) -> Vec<Cut> {
        let mut out = vec![Cut::WHOLE];
        if self.kind != Kind::Numbers {
            return out;
        }
        if !picked {
            let usual: &[(u8, u8)] = match self.max {
                ..=0xff => &[(4, 4), (0, 4), (0, 5), (0, 6)],
                0x100..=0xffff => &[(12, 4), (8, 8), (0, 8), (0, 4), (0, 6)],
                _ => &[(24, 8), (26, 6), (28, 4), (0, 8), (0, 7), (0, 6), (0, 5)],
            };
            out.extend(usual.iter().map(|(shift, width)| cut(*shift, *width)));
            return out;
        }
        for shift in (0..30).take_while(|shift| 1i64 << shift <= self.max) {
            for width in (3..=8).rev() {
                let inside = 1i64 << (shift + width) <= self.max.saturating_mul(4);
                if inside || shift == 0 || width == 8 && shift % 8 == 0 {
                    out.push(cut(shift, width));
                }
            }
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
pub fn programs(window: &Window) -> Vec<(usize, Code)> {
    let few = window.moves() * 2 / 5;
    let lists = window.lists.iter().enumerate();
    lists
        .filter(|(_, list)| list.touched() <= few)
        .filter_map(|(nth, list)| Some((nth, Code::new(window.machine, list, window.from)?)))
        .collect()
}
