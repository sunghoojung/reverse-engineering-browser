//! What a rule gives, and the ways a page keeps a number: as it is, cut to some of
//! its bits, or as yes or no. A rule says which, as the program that is written from
//! its words would do something else without it.
use super::{Reader, operator::int};
use crate::vm_state::value::{Tag, Value};

/// Bytes of a text that are compared.
pub(super) const TEXT: u64 = 4096;

/// What a rule gives.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Got {
    Value(Value),
    Number(f64),
    Truth(bool),
    /// A text of one letter.
    Letter(u16),
    /// A function of this name.
    Method(Value),
    /// Two texts, one behind the other.
    Joined(Value, Value),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Keep {
    Plain = 1,
    /// `| 0`
    Signed = 2,
    /// `>>> 0`
    Unsigned = 4,
    /// `& 255`
    Byte = 8,
    /// `& 65535`
    Half = 16,
    /// `!!`
    Truth = 32,
    /// A yes or no as 1 or 0.
    Number = 64,
}

/// The plainest first.
const ALL: [Keep; 7] = [
    Keep::Plain,
    Keep::Signed,
    Keep::Unsigned,
    Keep::Byte,
    Keep::Half,
    Keep::Truth,
    Keep::Number,
];

/// Some of the ways, a bit for each.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Keeps(u8);

impl Keeps {
    pub const NONE: Keeps = Keeps(0);
    pub const PLAIN: Keeps = Keeps(Keep::Plain as u8);

    pub const ALL: Keeps = Keeps(127);

    pub fn or(self, keep: Keep) -> Self {
        Self(self.0 | keep as u8)
    }

    pub fn has(self, keep: Keep) -> bool {
        self.0 & keep as u8 != 0
    }

    pub fn and(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    pub fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub fn is_none(self) -> bool {
        self.0 == 0
    }

    pub fn count(self) -> u32 {
        self.0.count_ones()
    }

    pub fn first(self) -> Option<Keep> {
        ALL.into_iter().find(|keep| self.has(*keep))
    }

    fn when(yes: bool, keep: Keep) -> u8 {
        if yes { keep as u8 } else { 0 }
    }
}

/// The ways in which a number is kept as another.
fn cuts(number: f64, stored: f64, whole: bool) -> Keeps {
    let same = stored.to_bits() == number.to_bits() || stored.is_nan() && number.is_nan();
    let mut out = Keeps::when(same, Keep::Plain);
    if whole {
        let bits = int(number);
        out |= Keeps::when(stored == f64::from(bits), Keep::Signed)
            | Keeps::when(stored == f64::from(bits as u32), Keep::Unsigned)
            | Keeps::when(stored == f64::from(bits & 0xff), Keep::Byte)
            | Keeps::when(stored == f64::from(bits & 0xffff), Keep::Half);
    }
    Keeps(out)
}

/// The ways that can have given all of these values: a cut to a byte gives no 300.
pub(super) fn possible(stored: &[Value]) -> Keeps {
    let truths = |value: &Value| matches!(value.tag(), Tag::True | Tag::False);
    if stored.iter().all(truths) {
        return Keeps(Keep::Plain as u8 | Keep::Truth as u8);
    }
    let whole = |from: i64, to: i64| {
        let inside = |value: &Value| {
            let number = value.as_whole();
            number.is_some_and(|number| (from..=to).contains(&number))
        };
        stored.iter().all(inside)
    };
    Keeps(
        Keep::Plain as u8
            | Keeps::when(whole(i32::MIN.into(), i32::MAX.into()), Keep::Signed)
            | Keeps::when(whole(0, u32::MAX.into()), Keep::Unsigned)
            | Keeps::when(whole(0, 0xff), Keep::Byte)
            | Keeps::when(whole(0, 0xffff), Keep::Half)
            | Keeps::when(whole(0, 1), Keep::Number),
    )
}

impl Reader<'_> {
    /// A value as a number, when a page would take it as that.
    pub(super) fn as_number(&self, value: Value) -> Option<f64> {
        match value.tag() {
            Tag::Whole | Tag::Number => self.machine.number(value),
            Tag::True => Some(1.0),
            Tag::False => Some(0.0),
            _ => None,
        }
    }

    /// The ways in which what a rule gives is what was stored.
    pub(super) fn fits(&self, got: Got, stored: Value) -> Keeps {
        let texts = &self.machine.texts;
        let plain = |yes: bool| if yes { Keeps::PLAIN } else { Keeps::NONE };
        let truth = match stored.tag() {
            Tag::True => Some(true),
            Tag::False => Some(false),
            _ => None,
        };
        match got {
            Got::Value(value) => match (value.tag(), truth) {
                (Tag::True | Tag::False, _) => {
                    self.fits(Got::Truth(value.tag() == Tag::True), stored)
                }
                _ if value == stored && self.as_number(value).is_none() => Keeps::PLAIN,
                (_, Some(truth)) => Keeps(Keeps::when(self.truth(value) == truth, Keep::Truth)),
                _ => self
                    .as_number(value)
                    .map_or(Keeps::NONE, |number| self.fits(Got::Number(number), stored)),
            },
            Got::Number(number) => match (stored.tag(), truth) {
                (_, Some(truth)) => {
                    let yes = number != 0.0 && !number.is_nan();
                    Keeps(Keeps::when(yes == truth, Keep::Truth))
                }
                (Tag::Whole | Tag::Number, _) => {
                    let value = self.machine.number(stored).unwrap_or(0.0);
                    cuts(number, value, stored.tag() == Tag::Whole)
                }
                _ => Keeps::NONE,
            },
            Got::Truth(yes) => match truth {
                Some(truth) => plain(yes == truth),
                None => Keeps(Keeps::when(
                    stored.as_whole() == Some(i64::from(yes)),
                    Keep::Number,
                )),
            },
            Got::Letter(unit) => plain(
                stored.tag() == Tag::Text
                    && texts.len(stored.bits()) <= 3
                    && texts.units(stored.bits()) == [unit],
            ),
            Got::Method(name) => plain(
                stored.tag() == Tag::Function
                    && texts.read(stored.bits(), TEXT) == texts.read(name.bits(), TEXT),
            ),
            Got::Joined(a, b) => plain(self.is_joined(stored, a, b)),
        }
    }

    fn is_joined(&self, stored: Value, a: Value, b: Value) -> bool {
        let texts = &self.machine.texts;
        if stored.tag() != Tag::Text {
            return false;
        }
        let (all, first, second) = (
            texts.len(stored.bits()),
            texts.len(a.bits()),
            texts.len(b.bits()),
        );
        all == first + second
            && texts.starts_with(stored.bits(), a.bits())
            && (all > TEXT || {
                let bytes = texts.read(stored.bits(), all);
                bytes[first as usize..] == texts.read(b.bits(), second)
            })
    }

    /// Whether a page takes a value as true.
    pub(super) fn truth(&self, value: Value) -> bool {
        match value.tag() {
            Tag::Absent | Tag::Undefined | Tag::Null | Tag::False | Tag::NotSet => false,
            Tag::Whole => value.as_whole() != Some(0),
            Tag::Number => self
                .machine
                .number(value)
                .is_some_and(|number| number != 0.0 && !number.is_nan()),
            Tag::Text => self.machine.texts.len(value.bits()) > 0,
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_kept_only_in_the_ways_that_give_it() {
        let ways = |number, stored: f64| {
            let keeps = cuts(number, stored, stored.fract() == 0.0);
            ALL.into_iter()
                .filter(|keep| keeps.has(*keep))
                .collect::<Vec<_>>()
        };
        assert_eq!(ways(66_988.056, 66_988.0), [Keep::Signed, Keep::Unsigned]);
        assert_eq!(ways(-467.0, 4_294_966_829.0), [Keep::Unsigned]);
        assert_eq!(ways(300.0, 44.0), [Keep::Byte]);
        assert_eq!(ways(0.5, 0.5), [Keep::Plain]);
        // Only a cut makes NaN a 0, and -0 is not 0.
        assert!(!cuts(f64::NAN, 0.0, true).has(Keep::Plain));
        assert!(!cuts(-0.0, 0.0, true).has(Keep::Plain));
        assert!(cuts(f64::NAN, f64::NAN, false).has(Keep::Plain));
    }
}
