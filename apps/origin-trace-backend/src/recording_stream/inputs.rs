//! Outside input records, kinds `0x30` to `0x3d`
//! ([contract](../../../../protocol/native-recording-stream-v1.md), "Outside
//! inputs").
//!
//! A crossing is a place where page code meets what is not page code: the
//! embedder or the machine. This decoder reads one record at a time and holds
//! only a few numbers between them, so a crossing of any size costs no more
//! memory than one piece (255 words), and the walk can stop and start again at
//! any checkpoint, between the pieces of a record too.
//!
//! What it checks:
//!
//! - each record against its layout: the words it names, the cells in them,
//!   the fields that must be 0;
//! - every number a cell names against what the stream defined before it: the
//!   blob of a string, the entity of an object (inside a group of entity
//!   records a cell may name an entity the group defines later);
//! - the nesting: a `host_return` closes the `host_call` that is open, a
//!   `host_exit` the `host_enter`;
//! - that no value was left out: a `not kept` cell for the reasons 1, 2, 3 and
//!   8 is a defect of the recording, and the inputs are then not held (the
//!   control flow stays whole);
//! - that a record of more than 255 words is joined to its `host_more` records
//!   by the contract's rules (see [`tail`]).
//!
//! A sub-kind this reader does not know (a write kind, a read kind, a
//! callback kind added after it was written) is counted and shown by its
//! number, and decoding goes on: the stream is then "not fully understood",
//! never silently complete.
//!
//! Values never leave this module. The counts and numbers it keeps are not
//! content; what a string or a buffer holds stays in the stream and in the
//! blobs behind the content permission.
use crate::count_text::plural;
use serde::Serialize;

use super::{
    cursor::Record,
    error::{Reason, Result, StreamError},
    registry::Registry,
    walk::Skipped,
    words::{MAX_RECORD_WORDS, blob, kind},
};

mod tail;
mod wasm;
use tail::{Item, Prop, Then};
pub use tail::{More, Tail};

/// A crossing the walker is inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    /// A `host_call` of this callback entity.
    Call(u64),
    /// A `host_enter`.
    Enter,
}

/// The last entity record of a run of entity records: the contract's *group*.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group {
    /// The entity defined last, and its kind.
    pub entity: u64,
    pub kind: u8,
    /// The highest entity number any cell of the group names.
    pub reach: u64,
}

/// What the decoder keeps between two outside input records.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inputs {
    /// Outside input records read.
    pub records: u64,
    /// Entities defined so far; the next is `entities + 1`.
    pub entities: u64,
    /// `host_call` and `host_enter` records read.
    pub crossings: u64,
    /// `not kept` cells that no limit explains (reasons 1, 2, 3 and 8).
    pub lost: u64,
    /// The first of them: the word it stands in and its reason.
    pub first_lost: Option<(u64, u8)>,
    /// Every `not kept` cell and every reason word of a buffer, by reason 1 to
    /// 10 (index 0 to 9).
    pub marks: [u64; 10],
    /// The first mark of any reason: its word and reason.
    pub first_mark: Option<(u64, u8)>,
    /// Entities whose content is of a kind the contract does not describe
    /// (descriptor flag bit 6).
    pub undescribed: u64,
    /// Entities with properties of their own that no record of the stream has
    /// (descriptor flag bit 5).
    pub unread_own: u64,
    /// `host_read` records of kind 7: a shared buffer became visible to a
    /// second agent, whose writes the stream cannot place.
    pub shared_buffers: u64,
    /// Crossings the recorder dropped while it was writing a record
    /// (`host_read` of kind 11, the counts added up), and the first such
    /// record's word.
    pub dropped: u64,
    pub first_dropped: Option<u64>,
    pub group: Option<Group>,
    /// The last record, which a `host_more` may continue.
    pub more: Option<More>,
    /// Places a light stream defined so far; the next is `places + 1`.
    pub places: u64,
    /// The place of the calls that follow, 0 for no code of the page.
    pub place: u64,
    /// The page's asynchronous Wasm call V8 last went on with (`host_read` of
    /// kind 12), and the highest number of a module some object named.
    pub wasm_call: u64,
    pub wasm_named: u64,
    /// Crossings opened and not closed yet, the innermost last.
    pub open: Vec<Open>,
}

/// How many `not kept` marks stand for each reason of the contract.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ByReason {
    pub too_large: u64,
    pub too_deep: u64,
    pub too_many: u64,
    pub accessor: u64,
    pub proxy: u64,
    pub unsupported: u64,
    pub internal: u64,
    pub budget: u64,
    pub unreadable: u64,
    /// Reason 10, which only a `host_buffer` record names.
    pub not_watched: u64,
}

impl ByReason {
    pub fn from_array(n: [u64; 10]) -> Self {
        Self {
            too_large: n[0],
            too_deep: n[1],
            too_many: n[2],
            accessor: n[3],
            proxy: n[4],
            unsupported: n[5],
            internal: n[6],
            budget: n[7],
            unreadable: n[8],
            not_watched: n[9],
        }
    }

    pub fn to_array(self) -> [u64; 10] {
        [
            self.too_large,
            self.too_deep,
            self.too_many,
            self.accessor,
            self.proxy,
            self.unsupported,
            self.internal,
            self.budget,
            self.unreadable,
            self.not_watched,
        ]
    }

    pub fn total(self) -> u64 {
        self.to_array().iter().sum()
    }

    /// The counts of two streams together.
    pub fn plus(self, other: Self) -> Self {
        let (a, b) = (self.to_array(), other.to_array());
        Self::from_array(std::array::from_fn(|i| a[i].saturating_add(b[i])))
    }

    /// The marks that are there, as `3 too_large, 1 budget`.
    pub fn describe(self) -> String {
        const NAMES: [&str; 10] = [
            "too_large",
            "too_deep",
            "too_many",
            "accessor",
            "proxy",
            "unsupported",
            "internal",
            "budget",
            "unreadable",
            "not_watched",
        ];
        self.to_array()
            .iter()
            .zip(NAMES)
            .filter(|(n, _)| **n > 0)
            .map(|(n, name)| format!("{n} {name}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// What the verdict says of the outside inputs, without any value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct InputSummary {
    pub records: u64,
    pub entities: u64,
    /// `host_call` and `host_enter` records.
    pub crossings: u64,
    /// Crossings still open at the end of the words read.
    pub open_crossings: u64,
    /// Values the recording could have kept and did not.
    pub values_lost: u64,
    /// The word of the first of them and its reason.
    pub first_lost: Option<(u64, u8)>,
    /// Marks by reason, and the first of any reason: what `inputs` of the
    /// verdict reports.
    #[serde(skip)]
    pub by_reason: ByReason,
    #[serde(skip)]
    pub first_mark: Option<(u64, u8)>,
    #[serde(skip)]
    pub undescribed: u64,
    #[serde(skip)]
    pub unread_own: u64,
    #[serde(skip)]
    pub shared_buffers: u64,
    #[serde(skip)]
    pub dropped: u64,
    #[serde(skip)]
    pub first_dropped: Option<u64>,
}

impl InputSummary {
    pub fn to_text(self) -> String {
        let (word, reason) = self.first_lost.map_or((-1, 0), |(w, r)| (w as i64, r));
        let (mark_word, mark_reason) = self.first_mark.map_or((-1, 0), |(w, r)| (w as i64, r));
        let marks: Vec<String> = self.by_reason.to_array().map(|n| n.to_string()).to_vec();
        let dropped_word = self.first_dropped.map_or(-1, |w| w as i64);
        format!(
            "{},{},{},{},{},{word},{reason},{mark_word},{mark_reason},{},{},{},{dropped_word},{},{}",
            self.records,
            self.entities,
            self.crossings,
            self.open_crossings,
            self.values_lost,
            self.undescribed,
            self.unread_own,
            self.shared_buffers,
            self.dropped,
            marks.join(",")
        )
    }

    pub fn from_text(text: &str) -> Option<Self> {
        let n: Vec<i64> = text
            .split(',')
            .map(|p| p.parse().ok())
            .collect::<Option<_>>()?;
        let (head, marks) = n.split_at_checked(14)?;
        let head: [i64; 14] = head.try_into().ok()?;
        let marks: [i64; 10] = marks.try_into().ok()?;
        let [
            records,
            entities,
            crossings,
            open,
            lost,
            word,
            reason,
            mark_word,
            mark_reason,
            undescribed,
            unread_own,
            shared,
            dropped_word,
            dropped,
        ] = head;
        Some(Self {
            records: records as u64,
            entities: entities as u64,
            crossings: crossings as u64,
            open_crossings: open as u64,
            values_lost: lost as u64,
            first_lost: (word >= 0).then_some((word as u64, reason as u8)),
            by_reason: ByReason::from_array(marks.map(|n| n as u64)),
            first_mark: (mark_word >= 0).then_some((mark_word as u64, mark_reason as u8)),
            undescribed: undescribed as u64,
            unread_own: unread_own as u64,
            shared_buffers: shared as u64,
            dropped: dropped as u64,
            first_dropped: (dropped_word >= 0).then_some(dropped_word as u64),
        })
    }
}

impl Inputs {
    pub fn summary(&self) -> InputSummary {
        InputSummary {
            records: self.records,
            entities: self.entities,
            crossings: self.crossings,
            open_crossings: self.open.len() as u64,
            values_lost: self.lost,
            first_lost: self.first_lost,
            by_reason: ByReason::from_array(self.marks),
            first_mark: self.first_mark,
            undescribed: self.undescribed,
            unread_own: self.unread_own,
            shared_buffers: self.shared_buffers,
            dropped: self.dropped,
            first_dropped: self.first_dropped,
        }
    }
}

const ENTITY_KINDS: std::ops::RangeInclusive<u8> = 1..=16;
const ENTITY_VIEW: u8 = 7;
const ENTITY_SYMBOL: u8 = 11;
const ENTITY_FUNCTION: u8 = 2;
const ENTITY_ARRAY: u8 = 4;
const ENTITY_ERROR: u8 = 5;
const ENTITY_CALLBACK: u8 = 12;
const ENTITY_OTHER: u8 = 10;
const ENTITY_MAP: u8 = 13;
const ENTITY_SET: u8 = 14;
const ENTITY_REGEXP: u8 = 15;
const ENTITY_BOXED: u8 = 16;
/// Descriptor flag bit 3: the content of the entity is not recorded.
const NO_CONTENT: u8 = 0x08;
/// Descriptor flag bit 6: the content is of a kind the contract does not
/// describe.
const UNDESCRIBED: u8 = 0x40;
const UNREAD_OWN: u8 = 0x20;

/// The reasons a `not kept` cell can name, and which of them mean the
/// recording lost a value it could have kept. Reason 10 stands only in a
/// `host_buffer` record.
const NOT_KEPT_REASONS: std::ops::RangeInclusive<u8> = 1..=9;
const BUFFER_REASONS: std::ops::RangeInclusive<u64> = 1..=10;

pub fn lost_reason(reason: u8) -> bool {
    matches!(reason, 1 | 2 | 3 | 8)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cell {
    Undefined,
    Null,
    Bool,
    Int,
    Double,
    Hole,
    Attributes,
    /// A short string, `string1` or `string2`.
    Str,
    Big,
    Object(u8),
    NotKept(u8),
}

impl Cell {
    fn is_string(self) -> bool {
        self == Cell::Str
    }
    fn is_key(self) -> bool {
        matches!(self, Cell::Str | Cell::Int | Cell::Object(ENTITY_SYMBOL))
    }
    /// A cell that is a value: not a marker of the layout.
    fn is_value(self) -> bool {
        !matches!(self, Cell::Hole | Cell::Attributes)
    }
}

/// One record's words, read as raw words and cells.
struct Reader<'a> {
    rec: &'a Record,
    reg: &'a Registry,
    at: usize,
    /// The highest entity number a cell named.
    reach: u64,
    lost: u64,
    first_lost: Option<(u64, u8)>,
    marks: [u64; 10],
    first_mark: Option<(u64, u8)>,
    /// The last cell read.
    last: Option<Cell>,
    /// What the words after this piece must be, and whether the piece ended
    /// inside a `double`.
    tail: Tail,
    straddle: bool,
    /// `host_read` records of kind 7 and the crossings kind 11 counted.
    shared: u64,
    dropped: u64,
    first_dropped: Option<u64>,
    /// The call a `host_read` of kind 12 named.
    wasm_call: Option<u64>,
}

impl<'a> Reader<'a> {
    fn new(rec: &'a Record, reg: &'a Registry) -> Self {
        Self {
            rec,
            reg,
            at: 0,
            reach: 0,
            lost: 0,
            first_lost: None,
            marks: [0; 10],
            first_mark: None,
            last: None,
            tail: Tail::Done,
            straddle: false,
            shared: 0,
            dropped: 0,
            first_dropped: None,
            wasm_call: None,
        }
    }

    fn bad(&self, message: impl Into<String>) -> StreamError {
        let word = self.rec.index + self.at as u64;
        StreamError::at_word(Reason::BadWord, word, message)
    }

    fn rest(&self) -> usize {
        self.rec.count - self.at
    }

    fn raw(&mut self) -> Result<u64> {
        if self.at >= self.rec.count {
            return Err(self.bad("an outside input record ends before its layout does"));
        }
        let word = self.rec.words[self.at];
        self.at += 1;
        Ok(word)
    }

    fn done(&self) -> Result<()> {
        if self.at == self.rec.count {
            Ok(())
        } else {
            Err(self.bad("an outside input record names words past its layout"))
        }
    }

    /// A blob a cell names: defined before this record, an input value, and
    /// of a length its tag can hold.
    fn blob(&self, number: u64, even: bool, nonempty: bool) -> Result<()> {
        let word = self.rec.index + self.at as u64;
        let Some(info) = self.reg.blob(number).filter(|b| b.begin < self.rec.index) else {
            return Err(StreamError::at_word(
                Reason::Undefined,
                word,
                format!("a cell names blob {number}, which the stream has not defined"),
            ));
        };
        if info.kind != blob::INPUT_VALUE {
            return Err(StreamError::at_word(
                Reason::BadBlob,
                word,
                format!("a cell names blob {number}, which is not an input value"),
            ));
        }
        if (even && info.len % 2 != 0) || (nonempty && info.len == 0) {
            return Err(StreamError::at_word(
                Reason::BadBlob,
                word,
                format!("blob {number} has a length its cell cannot hold"),
            ));
        }
        Ok(())
    }

    fn cell(&mut self) -> Result<Cell> {
        let cell = self.cell_inner()?;
        self.last = Some(cell);
        Ok(cell)
    }

    fn cell_inner(&mut self) -> Result<Cell> {
        let word = self.raw()?;
        let (tag, data) = ((word >> 56) as u8, word & ((1 << 56) - 1));
        let unused = |this: &Self, cell: Cell| -> Result<Cell> {
            if data == 0 {
                Ok(cell)
            } else {
                Err(this.bad("a cell has data its tag does not use"))
            }
        };
        match tag {
            0x00 => unused(self, Cell::Undefined),
            0x01 => unused(self, Cell::Null),
            0x02 | 0x03 => unused(self, Cell::Bool),
            0x04 => Ok(Cell::Int),
            0x05 => {
                unused(self, Cell::Double)?;
                // The IEEE 754 bits, whatever they are. A piece of 255 words
                // may end between the two words of a cell: the bits are then
                // the first word of the next piece.
                if self.rest() == 0 && self.rec.count == MAX_RECORD_WORDS {
                    self.straddle = true;
                } else {
                    self.raw()?;
                }
                Ok(Cell::Double)
            }
            0x06 => {
                // A run of holes, 1 to 2^32 - 1 (an array is no longer); 0
                // is read as 1.
                if data >> 32 != 0 {
                    return Err(self.bad("a hole run is longer than an array can be"));
                }
                Ok(Cell::Hole)
            }
            0x07 if data & !7 == 0 => Ok(Cell::Attributes),
            0x08..=0x0a if data >= 1 => {
                self.blob(data, tag == 0x09, tag == 0x0a)?;
                Ok(if tag == 0x0a { Cell::Big } else { Cell::Str })
            }
            0x0c => {
                let (entity_kind, number) = ((data >> 48) as u8, data & ((1 << 48) - 1));
                if !ENTITY_KINDS.contains(&entity_kind) || number == 0 {
                    return Err(self.bad("an object cell names no entity kind or number"));
                }
                self.reach = self.reach.max(number);
                Ok(Cell::Object(entity_kind))
            }
            0x0d => {
                let reason = (data >> 48) as u8;
                if !NOT_KEPT_REASONS.contains(&reason) {
                    return Err(self.bad("a not kept cell names an unknown reason"));
                }
                self.note_mark(reason);
                Ok(Cell::NotKept(reason))
            }
            0x10..=0x17 => {
                let length = (tag - 0x10) as u32;
                if length < 7 && data >> (8 * length) != 0 {
                    return Err(self.bad("a short string has bytes past its length"));
                }
                Ok(Cell::Str)
            }
            _ => Err(self.bad(format!("a cell has the reserved tag {tag:#04x}"))),
        }
    }

    /// Counts a mark of one reason, and, for the reasons that name a value the
    /// recording could have kept and did not, a loss.
    fn note_mark(&mut self, reason: u8) {
        let word = self.rec.index + self.at as u64;
        self.marks[usize::from(reason) - 1] += 1;
        self.first_mark.get_or_insert((word, reason));
        if lost_reason(reason) {
            self.lost += 1;
            self.first_lost
                .get_or_insert((self.rec.index + self.at as u64, reason));
        }
    }

    /// The data of an embedder's microtask callback, which the embedder alone
    /// gets back. The page can never see that object, so one V8 cannot
    /// describe (reason 6) is nothing the page was given and the stream lost.
    fn embedders_own(&mut self) -> Result<()> {
        const UNSUPPORTED: u64 = 0x0d06;
        if self.rest() > 0 && self.rec.words[self.at] >> 48 == UNSUPPORTED {
            self.raw()?;
        }
        Ok(())
    }

    fn value(&mut self) -> Result<Cell> {
        let cell = self.cell()?;
        if !cell.is_value() {
            return Err(self.bad("a hole or attributes cell stands where a value does"));
        }
        Ok(cell)
    }

    fn expect(&mut self, what: &str, ok: impl Fn(Cell) -> bool) -> Result<Cell> {
        let cell = self.cell()?;
        if !ok(cell) {
            return Err(self.bad(format!("a cell is not {what}")));
        }
        Ok(cell)
    }

    fn string_or_undefined(&mut self) -> Result<Cell> {
        self.expect("a string or undefined", |c| {
            c == Cell::Str || c == Cell::Undefined
        })
    }

    fn string(&mut self) -> Result<Cell> {
        self.expect("a string", Cell::is_string)
    }

    fn object(&mut self) -> Result<Cell> {
        self.expect("an object", |c| matches!(c, Cell::Object(_)))
    }

    fn int(&mut self) -> Result<Cell> {
        self.expect("an integer", |c| c == Cell::Int)
    }

    fn flag(&mut self) -> Result<Cell> {
        self.expect("a flag", |c| matches!(c, Cell::Int | Cell::Bool))
    }

    fn key(&mut self) -> Result<Cell> {
        self.expect("a key", Cell::is_key)
    }

    /// A count word and that many cells, to the end of the record. The count
    /// is the number of cells the record holds, the same whether the record
    /// is one piece or several. A record that ends before its count lost its
    /// words some other way than the contract names, and is counted as a
    /// value left out (see [`Inputs::close`]).
    fn counted(&mut self) -> Result<()> {
        let left = self.raw()?;
        self.tail = Tail::List {
            left,
            item: Item::Value,
            then: Then::Nothing,
        };
        self.run_tail()
    }
}

fn reserved(rec: &Record, mask: u64) -> Result<()> {
    if rec.header.payload & !mask != 0 {
        return Err(StreamError::at_word(
            Reason::BadWord,
            rec.index,
            format!(
                "{} sets bits its layout reserves",
                super::words::kind_name(rec.header.kind)
            ),
        ));
    }
    Ok(())
}

impl Inputs {
    /// Checks that no cell of the last group names an entity the stream never
    /// defined. Called when something other than a group record arrives.
    pub fn close_group(&mut self, at: u64) -> Result<()> {
        if let Some(group) = self.group.take()
            && group.reach > self.entities
        {
            return Err(StreamError::at_word(
                Reason::Undefined,
                at,
                format!(
                    "a cell names entity {}, and the stream defines {}",
                    group.reach,
                    plural(self.entities, "entity", "entities")
                ),
            ));
        }
        Ok(())
    }

    /// Reads one record of kind `0x30` to `0x3e`.
    pub fn apply(&mut self, rec: &Record, reg: &Registry, skipped: &mut Skipped) -> Result<()> {
        let k = rec.header.kind;
        if k == kind::HOST_MORE {
            return self.apply_more(rec, reg);
        }
        // The record before is whole: nothing continues it any more.
        self.interrupt(rec.index)?;
        if !matches!(k, kind::HOST_ENTITY | kind::HOST_SLOTS | kind::HOST_BUFFER) {
            self.close_group(rec.index)?;
        }
        self.records += 1;
        let mut r = Reader::new(rec, reg);
        let unknown = match k {
            kind::HOST_ENTITY => self.entity(&mut r, reg)?,
            kind::HOST_SLOTS => self.slots(&mut r)?,
            kind::HOST_CALL => self.call(&mut r)?,
            kind::HOST_RETURN => self.ret(&mut r)?,
            kind::HOST_ENTER => self.enter(&mut r)?,
            kind::HOST_EXIT => self.exit(&mut r)?,
            kind::HOST_BUFFER => self.buffer(&mut r)?,
            kind::HOST_SETTLE => settle(&mut r)?,
            kind::HOST_CALLBACK => callback(&mut r)?,
            kind::HOST_READ => read(&mut r)?,
            kind::HOST_LABEL => label(&mut r)?,
            kind::HOST_WRITE => write(&mut r)?,
            kind::HOST_GET => get(&mut r)?,
            kind::HOST_PLACE => self.set_place(&mut r)?,
            _ => unreachable!("only kinds 0x30 to 0x3c and 0x3e are read here"),
        };
        if let Some(sub) = unknown {
            // Its words are not read, whatever their number, and a
            // `host_more` after it is stepped over the same way.
            skipped.records += 1;
            skipped.first.get_or_insert((rec.index, k, Some(sub)));
            r.tail = Tail::Skip;
        } else {
            r.done()?;
        }
        self.absorb(&r, rec)?;
        self.open(rec, &r, k, rec.index)
    }

    /// Takes what a piece of a record counted and named.
    fn absorb(&mut self, r: &Reader, rec: &Record) -> Result<()> {
        self.lost += r.lost;
        if let Some(first) = r.first_lost {
            self.first_lost.get_or_insert(first);
        }
        for (all, one) in self.marks.iter_mut().zip(r.marks) {
            *all += one;
        }
        if let Some(first) = r.first_mark {
            self.first_mark.get_or_insert(first);
        }
        self.shared_buffers += r.shared;
        self.dropped = self.dropped.saturating_add(r.dropped);
        if let Some(first) = r.first_dropped {
            self.first_dropped.get_or_insert(first);
        }
        self.wasm_call = r.wasm_call.unwrap_or(self.wasm_call);
        match &mut self.group {
            Some(group) => group.reach = group.reach.max(r.reach),
            None if r.reach > self.entities => {
                return Err(StreamError::at_word(
                    Reason::Undefined,
                    rec.index,
                    format!(
                        "a cell names entity {}, and the stream defines {}",
                        r.reach,
                        plural(self.entities, "entity", "entities")
                    ),
                ));
            }
            None => {}
        }
        Ok(())
    }

    fn entity(&mut self, r: &mut Reader, reg: &Registry) -> Result<Option<u32>> {
        let rec = r.rec;
        let number = rec.header.payload;
        if number != self.entities + 1 {
            return Err(StreamError::at_word(
                Reason::BadWord,
                rec.index,
                format!(
                    "entity {number} follows {}: numbers count up from 1",
                    plural(self.entities, "entity", "entities")
                ),
            ));
        }
        let descriptor = r.raw()?;
        let (entity_kind, flags) = ((descriptor >> 56) as u8, (descriptor >> 48) as u8);
        if !ENTITY_KINDS.contains(&entity_kind) || flags & !0x7f != 0 {
            return Err(r.bad("an entity descriptor names an unknown kind or flag"));
        }
        // Content the contract does not describe and own properties the stream
        // lacks are what a reader cannot hold: the verdict of the inputs
        // counts them.
        self.undescribed += u64::from(flags & UNDESCRIBED != 0);
        self.unread_own += u64::from(flags & UNREAD_OWN != 0);
        r.string_or_undefined()?;
        match entity_kind {
            ENTITY_FUNCTION => {
                r.raw()?;
            }
            ENTITY_VIEW => {
                r.object()?;
                r.int()?;
                r.int()?;
            }
            ENTITY_CALLBACK => {
                r.int()?;
            }
            // What an entity holds is content, and an entity whose content
            // the stream does not record (flag bit 3: the page made it and the
            // page replays it) has none of it after the name. A `Date` has its
            // time value, a number like any other; the other objects of kind 10 have
            // nothing, and those whose content the contract does not describe
            // (flag bit 6) say so in their size.
            ENTITY_OTHER if flags & NO_CONTENT == 0 && flags & UNDESCRIBED == 0 => {
                r.expect("a number", |c| matches!(c, Cell::Int | Cell::Double))?;
            }
            // A Wasm module or instance has no content: the cells say which.
            ENTITY_OTHER
                if flags & NO_CONTENT != 0 && flags & UNDESCRIBED == 0 && r.at < rec.count =>
            {
                self.wasm_object(r, reg)?;
            }
            // A regular expression: its source, its flags and `lastIndex`.
            ENTITY_REGEXP if flags & NO_CONTENT == 0 => {
                r.string()?;
                r.string()?;
                r.value()?;
            }
            // An error: the message it was made with, from V8 patch 0053 on.
            ENTITY_ERROR if flags & NO_CONTENT == 0 && r.at < rec.count => {
                r.expect("a message or undefined", |c| {
                    matches!(c, Cell::Str | Cell::Undefined | Cell::NotKept(_))
                })?;
            }
            // A boxed primitive: the primitive it holds.
            ENTITY_BOXED if flags & NO_CONTENT == 0 => {
                r.value()?;
            }
            _ => {}
        }
        self.entities = number;
        let group = self.group.get_or_insert(Group {
            entity: number,
            kind: entity_kind,
            reach: 0,
        });
        group.entity = number;
        group.kind = entity_kind;
        Ok(None)
    }

    fn slots(&mut self, r: &mut Reader) -> Result<Option<u32>> {
        let rec = r.rec;
        let number = rec.header.payload;
        if number == 0 || number > self.entities {
            return Err(StreamError::at_word(
                Reason::Undefined,
                rec.index,
                format!("host_slots names entity {number}, which the stream has not defined"),
            ));
        }
        r.raw()?;
        // The kind says how to group the items. A piece of an entity that is
        // not the one just defined is checked cell by cell only.
        let kind = self.group.filter(|g| g.entity == number).map(|g| g.kind);
        r.tail = match kind {
            Some(ENTITY_ARRAY) => Tail::Elements,
            Some(ENTITY_MAP) => Tail::Entries { value: false },
            Some(ENTITY_SET) => Tail::Items,
            Some(_) => Tail::Props(Prop::KeyOrAttributes),
            None => Tail::Any,
        };
        r.run_tail()?;
        Ok(None)
    }

    fn buffer(&mut self, r: &mut Reader) -> Result<Option<u32>> {
        let rec = r.rec;
        let (flags, entity) = (
            rec.header.payload >> 42,
            rec.header.payload & ((1 << 42) - 1),
        );
        if entity == 0 || entity > self.entities || flags > 2 {
            return Err(StreamError::at_word(
                Reason::BadWord,
                rec.index,
                "host_buffer names an entity the stream has not defined, or an unknown flag",
            ));
        }
        let _offset = r.raw()?;
        let length = r.raw()?;
        match flags {
            0 => {
                let number = r.raw()?;
                let held = reg_blob(r, number)?;
                if held != length {
                    return Err(r.bad(format!(
                        "host_buffer says {} and blob {number} holds {held}",
                        plural(length, "byte", "bytes")
                    )));
                }
            }
            1 => {
                if length > 64 {
                    return Err(r.bad("host_buffer holds more than 64 bytes inline"));
                }
                let words = length.div_ceil(8) as usize;
                if r.rest() != words {
                    return Err(r.bad("host_buffer's inline bytes do not fill its words"));
                }
                let mut last = 0;
                for _ in 0..words {
                    last = r.raw()?;
                }
                let pad = (8 - length % 8) % 8;
                if pad > 0 && last >> (8 * (8 - pad)) != 0 {
                    return Err(r.bad("host_buffer's padding is not 0"));
                }
            }
            _ => {
                let reason = r.raw()?;
                if !BUFFER_REASONS.contains(&reason) {
                    return Err(r.bad("host_buffer names an unknown reason"));
                }
                r.note_mark(reason as u8);
            }
        }
        Ok(None)
    }

    /// Where the page's code stands for the calls that follow. A place is
    /// numbered and described by the first record that names it, and a record
    /// stands only where the place changes.
    fn set_place(&mut self, r: &mut Reader) -> Result<Option<u32>> {
        let number = r.rec.header.payload;
        let wrong = |message: String| StreamError::at_word(Reason::BadWord, r.rec.index, message);
        if number == self.place || number > self.places + 1 {
            return Err(wrong(format!(
                "host_place names place {number} after place {}, and the stream defines {}",
                self.place, self.places
            )));
        }
        if number == self.places + 1 {
            place(r)?;
            self.places = number;
        }
        self.place = number;
        Ok(None)
    }

    fn call(&mut self, r: &mut Reader) -> Result<Option<u32>> {
        let payload = r.rec.header.payload;
        let (call_kind, callback) = ((payload >> 42) as u32, payload & ((1 << 42) - 1));
        if callback == 0 || callback > self.entities {
            return Err(StreamError::at_word(
                Reason::Undefined,
                r.rec.index,
                "host_call names a callback the stream has not defined",
            ));
        }
        self.crossings += 1;
        self.open.push(Open::Call(callback));
        if !(1..=19).contains(&call_kind) {
            return Ok(Some(call_kind));
        }
        r.value()?;
        r.expect("a key, the new target or undefined", |c| {
            c == Cell::Undefined || matches!(c, Cell::Object(_)) || c.is_key()
        })?;
        r.counted()?;
        Ok(None)
    }

    fn ret(&mut self, r: &mut Reader) -> Result<Option<u32>> {
        let payload = r.rec.header.payload;
        let (flags, callback) = ((payload >> 42) as u32, payload & ((1 << 42) - 1));
        if flags > 0xf {
            return Err(StreamError::at_word(
                Reason::BadWord,
                r.rec.index,
                "host_return sets a flag its layout reserves",
            ));
        }
        match self.open.pop() {
            Some(Open::Call(open)) if open == callback => {}
            other => {
                return Err(StreamError::at_word(
                    Reason::Inconsistent,
                    r.rec.index,
                    format!(
                        "host_return closes callback {callback} and the open crossing is {other:?}"
                    ),
                ));
            }
        }
        if flags & 6 == 0 {
            r.value()?;
        }
        Ok(None)
    }

    fn enter(&mut self, r: &mut Reader) -> Result<Option<u32>> {
        let payload = r.rec.header.payload;
        let (entry, flags) = ((payload & 0xff) as u32, ((payload >> 8) & 0xff) as u32);
        reserved(r.rec, 0xffff)?;
        self.crossings += 1;
        self.open.push(Open::Enter);
        if !(1..=4).contains(&entry) {
            return Ok(Some(entry));
        }
        if flags & !u32::from(entry == 4) != 0 {
            return Err(r.bad("host_enter sets a flag its entry kind does not have"));
        }
        r.value()?;
        r.value()?;
        r.counted()?;
        Ok(None)
    }

    fn exit(&mut self, r: &mut Reader) -> Result<Option<u32>> {
        reserved(r.rec, 0xff)?;
        let flags = r.rec.header.payload;
        if flags > 3 {
            return Err(StreamError::at_word(
                Reason::BadWord,
                r.rec.index,
                "host_exit sets a flag its layout reserves",
            ));
        }
        if self.open.pop() != Some(Open::Enter) {
            return Err(StreamError::at_word(
                Reason::Inconsistent,
                r.rec.index,
                "host_exit closes no host_enter",
            ));
        }
        if flags & 2 == 0 {
            r.value()?;
        }
        Ok(None)
    }
}

/// The length of blob `number`, which a `host_buffer` names.
fn reg_blob(r: &Reader, number: u64) -> Result<u64> {
    r.reg
        .blob(number)
        .filter(|b| b.begin < r.rec.index && b.kind == blob::INPUT_VALUE)
        .map(|b| b.len)
        .ok_or_else(|| {
            StreamError::at_word(
                Reason::Undefined,
                r.rec.index,
                format!("host_buffer names blob {number}, which is not a defined input value"),
            )
        })
}

fn settle(r: &mut Reader) -> Result<Option<u32>> {
    reserved(r.rec, 1)?;
    r.object()?;
    r.value()?;
    Ok(None)
}

fn label(r: &mut Reader) -> Result<Option<u32>> {
    reserved(r.rec, 0xff)?;
    let label = r.rec.header.payload as u32;
    if !(1..=5).contains(&label) {
        return Ok(Some(label));
    }
    r.string()?;
    Ok(None)
}

fn callback(r: &mut Reader) -> Result<Option<u32>> {
    reserved(r.rec, 0xffff)?;
    let which = r.rec.header.payload as u32;
    match which {
        1 => {
            r.value()?;
            r.flag()?;
            r.value()?;
        }
        2 => {
            r.value()?;
            r.flag()?;
        }
        3 => {
            r.string_or_undefined()?;
            r.value()?;
            r.int()?;
            // The attributes as keys and values, then the promise.
            let count = r.raw()?;
            r.tail = Tail::List {
                left: count.saturating_mul(2),
                item: Item::Str,
                then: Then::Promise,
            };
            r.run_tail()?;
        }
        4 | 12 => {
            r.object()?;
        }
        5 | 10 => {
            r.flag()?;
        }
        6 | 7 | 9 | 13 => {
            if which == 6 || which == 7 {
                r.flag()?;
            } else {
                r.object()?;
            }
            r.value()?;
        }
        8 => {
            r.object()?;
            r.int()?;
            r.value()?;
        }
        11 => {
            r.string_or_undefined()?;
            r.string_or_undefined()?;
        }
        14 => {
            // The module that asks, the request in it, the phase, the
            // specifier, the attributes (counted), and the answer.
            r.int()?;
            r.int()?;
            r.int()?;
            r.string()?;
            let count = r.raw()?;
            r.tail = Tail::List {
                left: count,
                item: Item::Value,
                then: Then::Answer,
            };
            r.run_tail()?;
        }
        15 => {
            r.string_or_undefined()?;
            r.expect("an object or undefined", |c| {
                c == Cell::Undefined || matches!(c, Cell::Object(_))
            })?;
        }
        16 => {
            // An access check of an object made from a template: the object
            // and whether the callback allowed it.
            r.object()?;
            r.int()?;
        }
        17 => {
            // Near the heap limit: the limit, the limit the heap started
            // with, and the answer.
            r.int()?;
            r.int()?;
            r.int()?;
        }
        other => return Ok(Some(other)),
    }
    Ok(None)
}

/// The words of a place in the page's code.
fn place(r: &mut Reader) -> Result<()> {
    let script_and_kind = r.raw()?;
    let _function_and_offset = r.raw()?;
    let start = r.raw()?;
    let (script, language) = (script_and_kind as u32, script_and_kind >> 32);
    match language {
        // A full stream names the script where the function enters.
        1 if r.reg.begin.is_some_and(|b| b.light()) && r.reg.script(script).is_none() => {
            Err(StreamError::at_word(
                Reason::Undefined,
                r.rec.index,
                format!("a place names script {script}, whose text the stream lacks"),
            ))
        }
        1 if start >> 32 == 0 => Ok(()),
        2 if start == 0 => Ok(()),
        _ => Err(r.bad("a place names no kind of code or a wrong start")),
    }
}

/// The fewest words that say where the page ran out of stack, from V8 patch
/// 0054 on.
const FULL_STACK_WORDS: usize = 12;

fn full_stack(r: &mut Reader) -> Result<()> {
    // The stack used and its limit, the functions of JavaScript and of
    // WebAssembly on it, and a digest of where they stand.
    for _ in 0..2 {
        r.raw()?;
    }
    let functions = r.raw()?.saturating_add(r.raw()?);
    r.raw()?;
    if functions > 0 {
        place(r)?;
    } else {
        for _ in 0..3 {
            if r.raw()? != 0 {
                return Err(r.bad("a full stack without a function names a place"));
            }
        }
    }
    // The room below that function, how deep V8 was in its own, and a digest of
    // the variables with one bit for each that is in it.
    while r.at < r.rec.count {
        r.raw()?;
    }
    Ok(())
}

fn read(r: &mut Reader) -> Result<Option<u32>> {
    reserved(r.rec, 0xffff)?;
    let payload = r.rec.header.payload;
    let (which, flags) = ((payload & 0xff) as u32, ((payload >> 8) & 0xff) as u32);
    // Flags a kind does not name are reserved.
    let no_flags = |r: &Reader| -> Result<()> {
        if flags != 0 {
            return Err(r.bad("a read sets a flag its kind does not have"));
        }
        Ok(())
    };
    match which {
        1 => {
            if flags & !1 != 0 {
                return Err(r.bad("a clock read sets a flag its layout reserves"));
            }
            if flags == 0 {
                r.raw()?;
            }
        }
        2 | 8 => {
            no_flags(r)?;
            r.raw()?;
        }
        3 => {
            if flags > 2 {
                return Err(r.bad("an Atomics.wait read names an unknown outcome"));
            }
        }
        4 => {
            no_flags(r)?;
            if r.rec.count >= FULL_STACK_WORDS {
                full_stack(r)?;
            } else {
                // Before V8 patch 0054. A light stream said how many functions
                // were on the stack.
                r.raw()?;
                r.raw()?;
                if r.reg.begin.is_some_and(|b| b.light()) {
                    r.raw()?;
                }
            }
        }
        5 => {
            no_flags(r)?;
            let what = r.raw()?;
            if !(1..=5).contains(&what) {
                return Err(r.bad("a memory limit read names an unknown limit"));
            }
            r.raw()?;
            // Which of the page's requests the machine refused, from V8 patch
            // 0054 on. The other limits are V8's own.
            if matches!(what, 1 | 5) && r.at < r.rec.count && r.raw()? == 0 {
                return Err(r.bad("a memory limit read numbers a request 0"));
            }
        }
        6 => {
            if flags & !1 != 0 {
                return Err(r.bad("a configuration read sets a flag its layout reserves"));
            }
            for _ in 0..4 {
                r.string_or_undefined()?;
            }
            r.int()?;
        }
        7 => {
            // A shared buffer became visible to a second agent: from here the
            // page can read bytes the stream cannot place.
            no_flags(r)?;
            r.object()?;
            r.int()?;
            r.shared += 1;
        }
        9 => {
            if !matches!(flags, 0 | 2) {
                return Err(r.bad("an Atomics.waitAsync read names an unknown outcome"));
            }
            r.object()?;
        }
        10 => {
            // The operating system was asked about local time: bits 1..0 say
            // which question, bit 2 whether the time is on the UTC clock.
            let question = flags & 3;
            if question > 2 || flags & !7 != 0 {
                return Err(r.bad("a local time read names an unknown question or flag"));
            }
            r.raw()?;
            if question == 2 {
                r.string()?;
            } else {
                r.raw()?;
            }
        }
        11 => {
            // Crossings the recorder dropped while it was writing a record:
            // how many since the last such record.
            no_flags(r)?;
            let word = r.rec.index;
            let count = r.raw()?;
            r.dropped = r.dropped.saturating_add(count);
            r.first_dropped.get_or_insert(word);
        }
        12 if r.reg.begin.is_some_and(|b| b.names_wasm()) => wasm::call_went_on(r, flags)?,
        other => return Ok(Some(other)),
    }
    Ok(None)
}

fn target_key_values(r: &mut Reader, keyed: bool, values: usize) -> Result<()> {
    r.object()?;
    if keyed {
        r.key()?;
    }
    for _ in 0..values {
        r.value()?;
    }
    Ok(())
}

fn write(r: &mut Reader) -> Result<Option<u32>> {
    reserved(r.rec, 0xff)?;
    let which = r.rec.header.payload as u32;
    // Every cell after the target is a first crossing towards the page.
    match which {
        1 | 2 | 7 | 8 => target_key_values(r, true, 1)?,
        3 => {
            target_key_values(r, true, 3)?;
            r.int()?;
        }
        4 | 9 => target_key_values(r, true, 0)?,
        5 | 11 | 12 => target_key_values(r, false, 1)?,
        6 => {
            r.object()?;
            r.int()?;
        }
        10 | 13 => target_key_values(r, false, 0)?,
        14 => {
            // Any other function of the V8 API that changes the page: its
            // name (`Class::Method`), the target (`undefined` for the two
            // inputs no object of the page receives), then cells that depend
            // on the function.
            r.string()?;
            let target = r.value()?;
            if target == Cell::Undefined && r.rest() > 0 && r.value()? == Cell::Int {
                r.embedders_own()?;
            }
            while r.rest() > 0 {
                r.value()?;
            }
        }
        15 => {
            target_key_values(r, true, 2)?;
            r.int()?;
        }
        16 | 17 => {
            target_key_values(r, true, 0)?;
            r.int()?;
            r.int()?;
            r.int()?;
        }
        18 => {
            // An `ArrayBuffer` was detached: the buffer, and the detach key
            // when the embedder gave one.
            r.object()?;
            if r.rest() > 0 {
                r.key()?;
            }
        }
        other => return Ok(Some(other)),
    }
    Ok(None)
}

fn get(r: &mut Reader) -> Result<Option<u32>> {
    reserved(r.rec, 0xff)?;
    let which = r.rec.header.payload as u32;
    if !(1..=5).contains(&which) {
        return Ok(Some(which));
    }
    if which == 5 {
        // Any other function of the V8 API that returns an object: its name,
        // the holder, the result. The holder is `undefined` where the function
        // belongs to no object of the page: a context's global and a module's
        // namespace (the contract names them).
        r.string()?;
        r.expect("an object or undefined", |c| {
            c == Cell::Undefined || matches!(c, Cell::Object(_))
        })?;
        r.value()?;
        return Ok(None);
    }
    r.object()?;
    // A key is a string, an integer, a symbol, or undefined for the prototype.
    r.expect("a key or undefined", |c| c == Cell::Undefined || c.is_key())?;
    r.value()?;
    Ok(None)
}
