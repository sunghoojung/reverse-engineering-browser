//! What one place of a guest VM holds at one step, in eight bytes: a small whole
//! number itself, and for anything longer the number of an entry in a table.
//! Two values are the same exactly when these bytes are.
use serde_json::{Value as Json, json};

/// The kinds of protocol/vm-states-v1.md, and `Word`, four bytes of a memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Tag {
    Absent = 0,
    Undefined = 1,
    Null = 2,
    True = 3,
    False = 4,
    NotSet = 5,
    Whole = 6,
    Number = 7,
    BigInt = 8,
    Int64 = 9,
    Text = 10,
    Symbol = 11,
    Function = 12,
    Object = 13,
    List = 14,
    Same = 15,
    Accessor = 16,
    Outside = 17,
    LeftOut = 18,
    Other = 19,
    Word = 20,
}

impl Tag {
    /// A tag as the file has it.
    pub fn read(byte: u8) -> Option<Self> {
        Some(match byte {
            0 => Self::Absent,
            1 => Self::Undefined,
            2 => Self::Null,
            3 => Self::True,
            4 => Self::False,
            5 => Self::NotSet,
            6 => Self::Whole,
            7 => Self::Number,
            8 => Self::BigInt,
            9 => Self::Int64,
            10 => Self::Text,
            11 => Self::Symbol,
            12 => Self::Function,
            13 => Self::Object,
            14 => Self::List,
            15 => Self::Same,
            16 => Self::Accessor,
            17 => Self::Outside,
            18 => Self::LeftOut,
            19 => Self::Other,
            _ => return None,
        })
    }
}

/// The tag in the lowest byte, and 56 bits behind it.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Value(u64);

impl Value {
    pub const ABSENT: Value = Value(0);

    pub fn new(tag: Tag, bits: u64) -> Self {
        debug_assert!(bits < 1 << 56);
        Self(bits << 8 | tag as u64)
    }

    pub fn whole(number: i64) -> Self {
        debug_assert!((-(1i64 << 55)..1 << 55).contains(&number));
        Self((number as u64) << 8 | Tag::Whole as u64)
    }

    pub fn word(bytes: u32) -> Self {
        Self::new(Tag::Word, bytes.into())
    }

    /// All 64 bits, for storing.
    pub fn raw(self) -> u64 {
        self.0
    }

    pub const fn raw_from(bits: u64) -> Self {
        Self(bits)
    }

    pub fn tag(self) -> Tag {
        match self.0 as u8 {
            20 => Tag::Word,
            byte => Tag::read(byte).unwrap_or(Tag::Other),
        }
    }

    /// The number of an entry, or the bytes of a word.
    pub fn bits(self) -> u64 {
        self.0 >> 8
    }

    /// The number, when it is a small whole one. A word counts from zero.
    pub fn as_whole(self) -> Option<i64> {
        match self.tag() {
            Tag::Whole => Some(self.0 as i64 >> 8),
            Tag::Word => Some(self.bits() as i64),
            _ => None,
        }
    }

    pub fn is_absent(self) -> bool {
        self == Self::ABSENT
    }

    /// Something with places of its own below it.
    pub fn holds(self) -> bool {
        matches!(self.tag(), Tag::Object | Tag::List | Tag::Same)
    }
}

impl std::fmt::Debug for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.as_whole() {
            Some(number) => write!(f, "{number}"),
            None => write!(f, "{:?}:{}", self.tag(), self.bits()),
        }
    }
}

/// How an answer names a value that JSON has no word for.
pub fn kind(tag: Tag) -> Json {
    json!({"kind": match tag {
        Tag::Absent => "absent",
        Tag::Undefined => "undefined",
        Tag::NotSet => "not_set",
        Tag::Accessor => "getter",
        Tag::Outside => "browser_object",
        Tag::LeftOut => "left_out",
        _ => "other",
    }})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_number_keeps_its_sign() {
        for number in [0i64, 1, -1, 1 << 53, -(1 << 53), i32::MIN.into()] {
            assert_eq!(Value::whole(number).as_whole(), Some(number));
        }
        assert_eq!(Value::word(u32::MAX).as_whole(), Some(u32::MAX.into()));
        assert_ne!(Value::word(7), Value::whole(7));
        assert!(Value::ABSENT.is_absent() && Value::default().is_absent());
    }
}
