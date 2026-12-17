//! Records of more than 255 words, and what has to be remembered between their
//! pieces.
//!
//! A record of kinds `0x30` to `0x3c` that has more than 255 words is
//! *continued*: its first 255 words stand in the record and the rest in
//! `host_more` records of 255 words each, the last holding what is left. A
//! record of any size is read one piece at a time, so the decoder holds no
//! more than 255 words whatever the crossing is: what it keeps between two
//! pieces is a [`More`], a few numbers that say what the next word of the
//! record must be. That also lets a walk stop at a checkpoint that stands
//! between two pieces and start again there.
//!
//! A piece of 255 words may be the whole record, so the decoder cannot tell
//! that a record ended until the next thing arrives: the next record that is
//! not a `host_more`, a decision or an entry, the end of the stream. Until
//! then the record is *open*, and what its layout still wants is checked when
//! it closes.
use super::{Cell, Inputs, Reader};
use crate::recording_stream::{
    cursor::Record,
    error::{Reason, Result, StreamError},
    registry::Registry,
    words::{MAX_RECORD_WORDS, kind, kind_name},
};

/// What a counted list holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Value,
    Str,
}

/// What stands after a counted list, in the same record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Then {
    Nothing,
    /// The answer of the resolution of a module request: a script ID or an
    /// object.
    Answer,
    /// The promise a dynamic import returned: an object or `undefined`.
    Promise,
}

/// Where a property is: an object's properties are pairs of a key and a
/// value, with an `attributes` cell before the key when any is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prop {
    KeyOrAttributes,
    Key,
    Value,
}

/// What the words after the last one read must be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tail {
    /// The layout is complete: no word may follow.
    Done,
    /// The words of a sub-kind this reader does not know, which are not read.
    Skip,
    /// `left` more cells of a counted list, then `then`.
    List { left: u64, item: Item, then: Then },
    /// The elements of an array, to the end of the record.
    Elements,
    /// The items of a `Set`.
    Items,
    /// The entries of a `Map`: a key and a value, `value` when the next cell
    /// is the value.
    Entries { value: bool },
    /// The properties of any other object.
    Props(Prop),
    /// Cells of an entity that is not the one defined last.
    Any,
}

/// Whether a layout that stops here is whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Demand {
    Nothing,
    /// A counted list that holds fewer cells than it counts: a value the
    /// recording could have kept and did not.
    Short,
    /// Words the layout needs and the record does not have.
    Broken,
}

impl Tail {
    fn demand(self) -> Demand {
        match self {
            Tail::List {
                left,
                item: Item::Value,
                then,
            } => {
                if left > 0 {
                    Demand::Short
                } else if then != Then::Nothing {
                    Demand::Broken
                } else {
                    Demand::Nothing
                }
            }
            Tail::List { .. } | Tail::Entries { value: true } => Demand::Broken,
            Tail::Props(Prop::Key | Prop::Value) => Demand::Broken,
            _ => Demand::Nothing,
        }
    }

    /// The tail as three numbers, for a checkpoint.
    pub fn to_parts(self) -> (u8, u64, u64) {
        match self {
            Tail::Done => (0, 0, 0),
            Tail::Skip => (1, 0, 0),
            Tail::List { left, item, then } => {
                let item = match item {
                    Item::Value => 0,
                    Item::Str => 1,
                };
                let then = match then {
                    Then::Nothing => 0,
                    Then::Answer => 1,
                    Then::Promise => 2,
                };
                (2, left, item | then << 8)
            }
            Tail::Elements => (3, 0, 0),
            Tail::Items => (4, 0, 0),
            Tail::Entries { value } => (5, value as u64, 0),
            Tail::Props(prop) => (
                6,
                match prop {
                    Prop::KeyOrAttributes => 0,
                    Prop::Key => 1,
                    Prop::Value => 2,
                },
                0,
            ),
            Tail::Any => (7, 0, 0),
        }
    }

    pub fn from_parts(tag: u8, a: u64, b: u64) -> Option<Self> {
        Some(match tag {
            0 => Tail::Done,
            1 => Tail::Skip,
            2 => Tail::List {
                left: a,
                item: match b & 0xff {
                    0 => Item::Value,
                    1 => Item::Str,
                    _ => return None,
                },
                then: match b >> 8 {
                    0 => Then::Nothing,
                    1 => Then::Answer,
                    2 => Then::Promise,
                    _ => return None,
                },
            },
            3 => Tail::Elements,
            4 => Tail::Items,
            5 => Tail::Entries { value: a != 0 },
            6 => Tail::Props(match a {
                0 => Prop::KeyOrAttributes,
                1 => Prop::Key,
                2 => Prop::Value,
                _ => return None,
            }),
            7 => Tail::Any,
            _ => return None,
        })
    }
}

/// The last outside input record read, which a `host_more` may continue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct More {
    /// Its kind, `0x30` to `0x3c`.
    pub kind: u8,
    /// The index of the header of its first piece.
    pub at: u64,
    /// Whether the piece just read has 255 words. Only then can a `host_more`
    /// follow; any other number of words ends the record.
    pub full: bool,
    /// What its layout wants next.
    pub tail: Tail,
    /// The piece ended inside a `double` cell: the next word holds its bits.
    pub straddle: bool,
    /// The last cell was a `not kept` cell of reason 3, which an older stream
    /// wrote in place of the words a record had no room for.
    pub last3: bool,
}

impl<'a> Reader<'a> {
    /// A reader of one more piece of a record that is open.
    pub(super) fn resume(rec: &'a Record, reg: &'a Registry, more: &More) -> Self {
        let mut r = Self::new(rec, reg);
        r.tail = more.tail;
        r.straddle = more.straddle;
        r
    }

    /// Reads cells to the end of the piece, as the tail says, and leaves in
    /// the tail what the next piece must hold.
    pub(super) fn run_tail(&mut self) -> Result<()> {
        if self.straddle {
            // The bits of a `double` the last piece ended in.
            self.raw()?;
            self.straddle = false;
        }
        while self.rest() > 0 {
            match self.tail {
                Tail::Done => {
                    return Err(self.bad("an outside input record names words past its layout"));
                }
                Tail::Skip => self.at = self.rec.count,
                Tail::List { left: 0, then, .. } => {
                    match then {
                        Then::Nothing => {
                            return Err(self.bad("a record holds more cells than it counts"));
                        }
                        Then::Answer => {
                            self.expect("a script ID or an object", |c| {
                                c == Cell::Int || matches!(c, Cell::Object(_))
                            })?;
                        }
                        Then::Promise => {
                            self.expect("an object or undefined", |c| {
                                c == Cell::Undefined || matches!(c, Cell::Object(_))
                            })?;
                        }
                    }
                    self.tail = Tail::Done;
                }
                Tail::List { left, item, then } => {
                    match item {
                        Item::Value => self.value()?,
                        Item::Str => self.string()?,
                    };
                    self.tail = Tail::List {
                        left: left - 1,
                        item,
                        then,
                    };
                }
                Tail::Elements => {
                    self.expect("an element", |c| c != Cell::Attributes)?;
                }
                Tail::Items => {
                    self.value()?;
                }
                Tail::Entries { value } => {
                    self.value()?;
                    self.tail = Tail::Entries { value: !value };
                }
                Tail::Props(Prop::KeyOrAttributes) => {
                    let cell = self.expect("a key or attributes", |c| {
                        c == Cell::Attributes || c.is_key()
                    })?;
                    self.tail = Tail::Props(if cell == Cell::Attributes {
                        Prop::Key
                    } else {
                        Prop::Value
                    });
                }
                Tail::Props(Prop::Key) => {
                    self.key()?;
                    self.tail = Tail::Props(Prop::Value);
                }
                Tail::Props(Prop::Value) => {
                    self.value()?;
                    self.tail = Tail::Props(Prop::KeyOrAttributes);
                }
                Tail::Any => {
                    self.cell()?;
                }
            }
        }
        Ok(())
    }
}

impl Inputs {
    /// Reads a `host_more` record: the next words of the record before it.
    ///
    /// The rules are the contract's: it continues a record of its kind, whose
    /// words reached 255, and the records between them are of other kinds. A
    /// record that breaks one is refused with the place, never joined by
    /// guess.
    pub(super) fn apply_more(&mut self, rec: &Record, reg: &Registry) -> Result<()> {
        self.records += 1;
        let bad = |message: String| StreamError::at_word(Reason::BadWord, rec.index, message);
        if rec.header.payload >> 8 != 0 {
            return Err(bad("host_more sets bits its layout reserves".into()));
        }
        let continues = rec.header.payload as u8;
        if !(kind::HOST_ENTITY..=kind::HOST_GET).contains(&continues) {
            return Err(bad(format!(
                "host_more continues a record of kind {continues:#04x}, which no outside input record has"
            )));
        }
        if rec.count == 0 {
            return Err(bad("host_more holds no words".into()));
        }
        let name = kind_name(continues);
        let Some(more) = self.more.filter(|m| m.kind == continues) else {
            return Err(bad(format!(
                "host_more continues a {name} record and none stands before it"
            )));
        };
        if !more.full {
            return Err(bad(format!(
                "host_more follows a {name} record whose words did not reach a multiple of {MAX_RECORD_WORDS}"
            )));
        }
        let mut r = Reader::resume(rec, reg, &more);
        r.run_tail()?;
        r.done()?;
        self.absorb(&r, rec)?;
        self.open(rec, &r, continues, more.at)?;
        Ok(())
    }

    /// Notes what the piece just read leaves open: the record goes on in a
    /// `host_more` when it has 255 words, and is whole otherwise.
    pub(super) fn open(&mut self, rec: &Record, r: &Reader, kind: u8, at: u64) -> Result<()> {
        let more = More {
            kind,
            at,
            full: rec.count == MAX_RECORD_WORDS,
            tail: r.tail,
            straddle: r.straddle,
            last3: r.last == Some(Cell::NotKept(3)),
        };
        self.more = Some(more);
        if !more.full {
            self.close(&more, rec.index + rec.count as u64)?;
        }
        Ok(())
    }

    /// What a record that ends here still lacks. `word` is where the lack
    /// shows.
    fn close(&mut self, more: &More, word: u64) -> Result<()> {
        let name = kind_name(more.kind);
        if more.straddle {
            return Err(StreamError::at_word(
                Reason::BadWord,
                word,
                format!("a {name} record ends inside a double cell"),
            ));
        }
        match more.tail.demand() {
            Demand::Nothing => {}
            // A counted list that holds fewer cells than it counts lost its
            // words some other way than an older stream's reason 3 cell, which
            // was noted when it was read.
            Demand::Short => {
                if !more.last3 {
                    self.note(3, word);
                }
            }
            Demand::Broken => {
                return Err(StreamError::at_word(
                    Reason::BadWord,
                    word,
                    format!("a {name} record ends before its layout does"),
                ));
            }
        }
        Ok(())
    }

    /// Something other than a `host_more` stands where one could: the record
    /// before it is whole. A decision, an entry, an outside input record of
    /// another kind and the end of the stream all end it.
    pub fn interrupt(&mut self, word: u64) -> Result<()> {
        if self.more.is_some()
            && let Some(more) = self.more.take()
            && more.full
        {
            self.close(&more, word)?;
        }
        Ok(())
    }

    /// The first word of an open record that needs words the stream does not
    /// hold: the stream ends inside it, whatever its last piece looks like.
    pub fn unfinished(&self) -> Option<u64> {
        self.more
            .filter(|m| m.full && (m.straddle || m.tail.demand() != Demand::Nothing))
            .map(|m| m.at)
    }

    /// Counts a mark of one reason standing at `word`.
    pub(super) fn note(&mut self, reason: u8, word: u64) {
        self.marks[usize::from(reason) - 1] += 1;
        self.first_mark.get_or_insert((word, reason));
        if super::lost_reason(reason) {
            self.lost += 1;
            self.first_lost.get_or_insert((word, reason));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A checkpoint stores a tail as three numbers; every tail comes back as it
    /// went, and numbers that are no tail are refused.
    #[test]
    fn every_tail_survives_a_checkpoint() {
        let mut tails = vec![
            Tail::Done,
            Tail::Skip,
            Tail::Elements,
            Tail::Items,
            Tail::Any,
            Tail::Entries { value: false },
            Tail::Entries { value: true },
            Tail::Props(Prop::KeyOrAttributes),
            Tail::Props(Prop::Key),
            Tail::Props(Prop::Value),
        ];
        for item in [Item::Value, Item::Str] {
            for then in [Then::Nothing, Then::Answer, Then::Promise] {
                for left in [0, 1, 254, u64::MAX] {
                    tails.push(Tail::List { left, item, then });
                }
            }
        }
        for tail in tails {
            let (tag, a, b) = tail.to_parts();
            assert_eq!(Tail::from_parts(tag, a, b), Some(tail), "{tail:?}");
        }
        for (tag, a, b) in [(8, 0, 0), (2, 0, 2), (2, 0, 3 << 8), (6, 3, 0), (255, 0, 0)] {
            assert_eq!(Tail::from_parts(tag, a, b), None, "{tag} {a} {b}");
        }
    }

    /// What a layout that stops here is owed.
    #[test]
    fn a_layout_that_stops_short_says_what_it_lacks() {
        let list = |left, item, then| Tail::List { left, item, then };
        assert_eq!(
            list(0, Item::Value, Then::Nothing).demand(),
            Demand::Nothing
        );
        assert_eq!(list(3, Item::Value, Then::Nothing).demand(), Demand::Short);
        assert_eq!(list(3, Item::Value, Then::Answer).demand(), Demand::Short);
        assert_eq!(list(0, Item::Value, Then::Answer).demand(), Demand::Broken);
        assert_eq!(list(0, Item::Str, Then::Promise).demand(), Demand::Broken);
        assert_eq!(list(2, Item::Str, Then::Promise).demand(), Demand::Broken);
        assert_eq!(Tail::Entries { value: true }.demand(), Demand::Broken);
        assert_eq!(Tail::Entries { value: false }.demand(), Demand::Nothing);
        assert_eq!(Tail::Props(Prop::Value).demand(), Demand::Broken);
        assert_eq!(Tail::Props(Prop::KeyOrAttributes).demand(), Demand::Nothing);
        assert_eq!(Tail::Elements.demand(), Demand::Nothing);
    }
}
