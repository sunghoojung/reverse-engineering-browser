//! Outside input records, kinds `0x30` to `0x3c`
//! ([contract](../../../../protocol/native-recording-stream-v1.md), "Outside
//! inputs").
//!
//! A crossing is a place where page code meets what is not page code: the
//! embedder or the machine. This decoder reads one record at a time and holds
//! only a few numbers between them, so a crossing of any size costs no more
//! memory than its largest record (255 words), and the walk can stop and
//! start again at any checkpoint.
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
//!   8 is a defect of the recording, and the stream is then not complete.
//!
//! A sub-kind this reader does not know (a write kind, a read kind, a
//! callback kind added after it was written) is counted and shown by its
//! number, and decoding goes on: the stream is then "not fully understood",
//! never silently complete.
//!
//! Values never leave this module. The counts and numbers it keeps are not
//! content; what a string or a buffer holds stays in the stream and in the
//! blobs behind the content permission.
use serde::Serialize;

use super::{
    cursor::Record,
    error::{Reason, Result, StreamError},
    registry::Registry,
    walk::Skipped,
    words::{blob, kind},
};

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
    /// 9 (index 0 to 8).
    pub marks: [u64; 9],
    /// The first mark of any reason: its word and reason.
    pub first_mark: Option<(u64, u8)>,
    /// Entities whose content is of a kind the contract does not describe
    /// (descriptor flag bit 6).
    pub undescribed: u64,
    /// `ArrayBuffer`s shared with a second agent (kind 6, flag bit 0), whose
    /// writes by that agent the stream cannot see.
    pub shared_buffers: u64,
    pub group: Option<Group>,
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
}

impl ByReason {
    pub fn from_array(n: [u64; 9]) -> Self {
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
        }
    }

    pub fn to_array(self) -> [u64; 9] {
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
        const NAMES: [&str; 9] = [
            "too_large",
            "too_deep",
            "too_many",
            "accessor",
            "proxy",
            "unsupported",
            "internal",
            "budget",
            "unreadable",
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
    pub shared_buffers: u64,
}

impl InputSummary {
    pub fn to_text(self) -> String {
        let (word, reason) = self.first_lost.map_or((-1, 0), |(w, r)| (w as i64, r));
        let (mark_word, mark_reason) = self.first_mark.map_or((-1, 0), |(w, r)| (w as i64, r));
        let marks: Vec<String> = self.by_reason.to_array().map(|n| n.to_string()).to_vec();
        format!(
            "{},{},{},{},{},{word},{reason},{mark_word},{mark_reason},{},{},{}",
            self.records,
            self.entities,
            self.crossings,
            self.open_crossings,
            self.values_lost,
            self.undescribed,
            self.shared_buffers,
            marks.join(",")
        )
    }

    pub fn from_text(text: &str) -> Option<Self> {
        let n: Vec<i64> = text
            .split(',')
            .map(|p| p.parse().ok())
            .collect::<Option<_>>()?;
        let (head, marks) = n.split_at_checked(11)?;
        let head: [i64; 11] = head.try_into().ok()?;
        let marks: [i64; 9] = marks.try_into().ok()?;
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
            shared,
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
            shared_buffers: shared as u64,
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
            shared_buffers: self.shared_buffers,
        }
    }
}

const ENTITY_KINDS: std::ops::RangeInclusive<u8> = 1..=12;
const ENTITY_BUFFER: u8 = 6;
const ENTITY_VIEW: u8 = 7;
const ENTITY_SYMBOL: u8 = 11;
const ENTITY_FUNCTION: u8 = 2;
const ENTITY_ARRAY: u8 = 4;
const ENTITY_CALLBACK: u8 = 12;
const ENTITY_OTHER: u8 = 10;

/// The reasons a `not kept` cell can name, and which of them mean the
/// recording lost a value it could have kept.
const NOT_KEPT_REASONS: std::ops::RangeInclusive<u8> = 1..=9;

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
    marks: [u64; 9],
    first_mark: Option<(u64, u8)>,
    /// The last cell read.
    last: Option<Cell>,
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
            marks: [0; 9],
            first_mark: None,
            last: None,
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
                // The IEEE 754 bits, whatever they are.
                self.raw()?;
                Ok(Cell::Double)
            }
            0x06 => unused(self, Cell::Hole),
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
    /// is the number of cells the record would hold if it had room and is
    /// never changed by a cut: a record that could not hold them all keeps its
    /// first words and ends with one `not kept` cell of reason 3, so it holds
    /// fewer cells than it counts. A record that ends before its count
    /// without that cell lost its words in some other way. Either one is a
    /// defect of the recording, and is counted as a value left out.
    fn counted(&mut self) -> Result<()> {
        let count = self.raw()?;
        let mut n = 0u64;
        while self.rest() > 0 {
            if n == count {
                return Err(self.bad(format!("a record counts {count} cells and holds more")));
            }
            self.value()?;
            n += 1;
        }
        self.short(n, count);
        Ok(())
    }

    /// Notes a record that holds fewer cells than it counts, unless its last
    /// cell is the marker that says why (and was noted when it was read).
    fn short(&mut self, held: u64, count: u64) {
        if held < count && self.last != Some(Cell::NotKept(3)) {
            self.note_mark(3);
        }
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
                    "a cell names entity {}, and the stream defines {} entities",
                    group.reach, self.entities
                ),
            ));
        }
        Ok(())
    }

    /// Reads one record of kind `0x30` to `0x3c`.
    pub fn apply(&mut self, rec: &Record, reg: &Registry, skipped: &mut Skipped) -> Result<()> {
        let k = rec.header.kind;
        if !matches!(k, kind::HOST_ENTITY | kind::HOST_SLOTS | kind::HOST_BUFFER) {
            self.close_group(rec.index)?;
        }
        self.records += 1;
        let mut r = Reader::new(rec, reg);
        let unknown = match k {
            kind::HOST_ENTITY => self.entity(&mut r)?,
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
            _ => unreachable!("only kinds 0x30 to 0x3c are read here"),
        };
        if let Some(sub) = unknown {
            skipped.records += 1;
            skipped.first.get_or_insert((rec.index, k, Some(sub)));
        } else {
            r.done()?;
        }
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
        match &mut self.group {
            Some(group) => group.reach = group.reach.max(r.reach),
            None if r.reach > self.entities => {
                return Err(StreamError::at_word(
                    Reason::Undefined,
                    rec.index,
                    format!(
                        "a cell names entity {}, and the stream defines {} entities",
                        r.reach, self.entities
                    ),
                ));
            }
            None => {}
        }
        Ok(())
    }

    fn entity(&mut self, r: &mut Reader) -> Result<Option<u32>> {
        let rec = r.rec;
        let number = rec.header.payload;
        if number != self.entities + 1 {
            return Err(StreamError::at_word(
                Reason::BadWord,
                rec.index,
                format!(
                    "entity {number} follows {} entities: numbers count up from 1",
                    self.entities
                ),
            ));
        }
        let descriptor = r.raw()?;
        let (entity_kind, flags) = ((descriptor >> 56) as u8, (descriptor >> 48) as u8);
        if !ENTITY_KINDS.contains(&entity_kind) || flags & !0x7f != 0 {
            return Err(r.bad("an entity descriptor names an unknown kind or flag"));
        }
        // Content the contract does not describe, and a buffer another agent
        // writes, are what a reader cannot hold: the verdict of the inputs
        // counts them.
        if flags & 0x40 != 0 {
            self.undescribed += 1;
        }
        if entity_kind == ENTITY_BUFFER && flags & 1 != 0 {
            self.shared_buffers += 1;
        }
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
            // A `Date` has its time value as a double cell; the other
            // objects of kind 10 have nothing after the name.
            ENTITY_OTHER if r.rest() > 0 => {
                r.expect("a double", |c| c == Cell::Double)?;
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
        match kind {
            Some(ENTITY_ARRAY) => {
                while r.rest() > 0 {
                    r.expect("an element", |c| c != Cell::Attributes)?;
                }
            }
            Some(_) => {
                while r.rest() > 0 {
                    if r.expect("a key or attributes", |c| {
                        c == Cell::Attributes || c.is_key()
                    })? == Cell::Attributes
                    {
                        r.key()?;
                    }
                    r.value()?;
                }
            }
            None => {
                while r.rest() > 0 {
                    r.cell()?;
                }
            }
        }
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
                        "host_buffer says {length} bytes and blob {number} holds {held}"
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
                if !(1..=9).contains(&reason) {
                    return Err(r.bad("host_buffer names an unknown reason"));
                }
                r.note_mark(reason as u8);
            }
        }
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
            let count = r.raw()?;
            if count > 127 {
                return Err(r.bad("a dynamic import names more attributes than a record holds"));
            }
            for _ in 0..2 * count {
                r.string()?;
            }
            r.expect("an object or undefined", |c| {
                c == Cell::Undefined || matches!(c, Cell::Object(_))
            })?;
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
            let mut n = 0u64;
            while n < count && r.rest() > 0 {
                r.value()?;
                n += 1;
            }
            if n < count && r.rest() == 0 {
                r.short(n, count);
                return Ok(None);
            }
            r.expect("a script ID or an object", |c| {
                c == Cell::Int || matches!(c, Cell::Object(_))
            })?;
        }
        15 => {
            r.string_or_undefined()?;
            r.expect("an object or undefined", |c| {
                c == Cell::Undefined || matches!(c, Cell::Object(_))
            })?;
        }
        other => return Ok(Some(other)),
    }
    Ok(None)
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
            r.raw()?;
            r.raw()?;
        }
        5 => {
            no_flags(r)?;
            let what = r.raw()?;
            if !(1..=5).contains(&what) {
                return Err(r.bad("a memory limit read names an unknown limit"));
            }
            r.raw()?;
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
            no_flags(r)?;
            r.object()?;
            r.int()?;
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
            r.value()?;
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
        // Any other function of the V8 API that returns an object: its name.
        r.string()?;
        r.object()?;
        r.value()?;
        return Ok(None);
    }
    r.object()?;
    // A key is a string, an integer, a symbol, or undefined for the prototype.
    r.expect("a key or undefined", |c| c == Cell::Undefined || c.is_key())?;
    r.value()?;
    Ok(None)
}
