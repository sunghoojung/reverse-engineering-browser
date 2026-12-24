//! Every state of one followed dispatcher, readable at any step.
//!
//! `states.bin` holds changes, so a state means reading all that came before it.
//! This index is made in one pass and answers from there: what a place held at a
//! step, which step wrote it, which step writes it next. Each takes a few
//! comparisons, however long the run was.
//!
//! A *cell* is one thing that can change: what stands at a place, the length of
//! its list, one item of it, or four bytes of a memory. An *event* is one change
//! of a cell. Events stand in the order of the run, and for each cell there is
//! the list of its events. A long run of items that came at once, such as the
//! first sight of a memory, is kept as a *bulk*: its values one behind the other,
//! without a cell for each.
mod build;
pub mod still;
#[cfg(test)]
mod tests;
mod texts;

use super::{
    column::Column,
    value::{Tag, Value},
};
use foldhash::fast::FixedState;
use std::{collections::HashMap, ops::Range};
pub use texts::Texts;

type Map<K, V> = HashMap<K, V, FixedState>;

/// No place, no cell: the number after the last one there can be.
pub const NONE: u32 = u32::MAX;
/// Items of one entry of the table that finds an item's cell.
const PAGE: u64 = 64;
/// Items of a bulk that are stored with one width.
const BLOCK: u64 = 4096;

/// Items that are looked at one by one, however few of them are there.
const NEAR: u64 = 1 << 16;
/// Items that one read looks at.
const LOOKED: u32 = 1 << 22;

/// What a key is, as protocol/vm-states-v1.md numbers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Key {
    Name = 0,
    Item = 1,
    This = 2,
    Closure = 3,
    Local = 4,
    Global = 5,
    Memory = 6,
    Private = 7,
    Prototype = 8,
    Entry = 9,
    /// What the engine keeps of an object where no property shows it.
    Inner = 10,
    Symbol = 11,
    /// One that a later version of the file has. Nothing at such a place or below it
    /// is kept.
    Unknown = 255,
}

impl Key {
    fn read(byte: u8) -> Self {
        match byte {
            0 => Self::Name,
            1 => Self::Item,
            2 => Self::This,
            3 => Self::Closure,
            4 => Self::Local,
            5 => Self::Global,
            6 => Self::Memory,
            7 => Self::Private,
            8 => Self::Prototype,
            9 => Self::Entry,
            10 => Self::Inner,
            11 => Self::Symbol,
            _ => Self::Unknown,
        }
    }

    /// Whether its number is that of a text.
    fn is_text(self) -> bool {
        matches!(
            self,
            Self::Name | Self::Private | Self::Inner | Self::Symbol
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Place {
    /// `NONE` for one the dispatcher sees itself.
    pub parent: u32,
    pub kind: Key,
    pub key: u64,
    whose: Whose,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Whose {
    Mine,
    /// Of another dispatcher of the same replay.
    Other,
    /// At a key of a kind that is not known here, or below one.
    PassedOver,
}

/// What the file has and this reader does not know.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PassedOver {
    pub places: u32,
    pub changes: u64,
}

/// Which cell of a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Itself,
    /// Of its list, or its memory in bytes.
    Length,
    /// An item of its list, or four bytes of its memory: those from four times
    /// this number on.
    Item(u64),
}

impl Part {
    fn packed(self) -> u64 {
        match self {
            Self::Itself => 0,
            Self::Length => 1,
            Self::Item(at) => at + 2,
        }
    }

    fn unpacked(bits: u64) -> Self {
        match bits {
            0 => Self::Itself,
            1 => Self::Length,
            at => Self::Item(at - 2),
        }
    }
}

pub type Cell = (u32, Part);

pub struct Site {
    pub wasm: bool,
    pub sha256: String,
    /// Where V8 pauses.
    pub paused: u64,
}

/// Many items set at once. It is one event, whose cell is `NONE` and whose value
/// is its number.
#[derive(Debug)]
pub struct Bulk {
    pub place: u32,
    event: u32,
    pub from: u64,
    pub count: u64,
    data: Data,
}

#[derive(Debug)]
enum Data {
    /// One value at each of them.
    Same(Value),
    /// The first of its blocks.
    Blocks(u32),
    /// Where the bytes of a memory start.
    Bytes(u64),
}

#[derive(Clone, Copy, Debug)]
struct Block {
    at: u64,
    /// Bytes of each item: 1 without a sign, 2 and 4 with one, 8 a whole `Value`.
    width: u8,
}

/// One change of a cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Write {
    pub step: u32,
    pub value: Value,
    /// It came with many others.
    pub bulk: bool,
}

pub struct Machine {
    pub site: Site,
    places: Vec<Place>,
    /// The places below each place, in the order they were found, and at the end
    /// those the dispatcher sees itself.
    child_first: Vec<u32>,
    child_list: Vec<u32>,
    pub texts: Texts,
    numbers: Vec<f64>,
    integers: Vec<i64>,
    /// The word of the replay's stream, and in the lowest six bits the bits.
    position: Column<u64>,
    depth: Column<u32>,
    pick: Option<Column<i64>>,
    /// The first event of each step, and at the end the number of events.
    first: Column<u32>,
    event_cell: Column<u32>,
    event_value: Column<Value>,
    cell_place: Column<u32>,
    cell_part: Column<u64>,
    itself: Vec<u32>,
    length: Vec<u32>,
    pages: Map<(u32, u64), Box<[u32; PAGE as usize]>>,
    /// The events of each cell, one cell after the other.
    of_first: Column<u32>,
    of_list: Column<u32>,
    bulks: Vec<Bulk>,
    bulks_of: Map<u32, Vec<u32>>,
    blocks: Vec<Block>,
    packed: Column<u8>,
    /// Values the replay left out, when the file has its end.
    pub ended: Option<u64>,
    pub passed_over: PassedOver,
}

pub use build::read;

impl Machine {
    pub fn steps(&self) -> u32 {
        self.position.len() as u32
    }

    /// The word of the stream and how many of its bits were taken.
    pub fn position(&self, step: u32) -> (u64, u32) {
        let at = self.position[step as usize];
        (at >> 6, (at & 63) as u32)
    }

    /// Frames of the dispatcher below this one.
    pub fn depth(&self, step: u32) -> u32 {
        self.depth[step as usize]
    }

    pub fn pick(&self, step: u32) -> Option<i64> {
        self.pick.as_ref().map(|picks| picks[step as usize])
    }

    pub fn place(&self, place: u32) -> Place {
        self.places[place as usize]
    }

    /// False for a place of another dispatcher of the same replay, and for one that
    /// was passed over.
    pub fn is_mine(&self, place: u32) -> bool {
        self.place(place).whose == Whose::Mine
    }

    /// Whether a place only says what the object above it is: its kind, the name of
    /// what made it, or the text of a pattern. The program does not work with these.
    pub fn is_note(&self, place: u32) -> bool {
        let one = self.place(place);
        one.kind == Key::Inner
            && matches!(
                self.texts.read(one.key, 16).as_slice(),
                b"kind" | b"class" | b"source" | b"flags"
            )
    }

    /// What the engine keeps of an object under this name, such as its `kind`.
    pub fn inner(&self, place: u32, name: &str) -> Option<u32> {
        self.children(place).iter().copied().find(|child| {
            let one = self.place(*child);
            one.kind == Key::Inner && self.texts.read(one.key, 16) == name.as_bytes()
        })
    }

    pub fn places(&self) -> u32 {
        self.places.len() as u32
    }

    /// The places the dispatcher sees itself, the inner variables first.
    pub fn roots(&self) -> &[u32] {
        self.children(self.places())
    }

    pub fn children(&self, place: u32) -> &[u32] {
        let at = place as usize;
        &self.child_list[self.child_first[at] as usize..self.child_first[at + 1] as usize]
    }

    pub fn child(&self, place: u32, kind: Key, key: u64) -> Option<u32> {
        self.children(place).iter().copied().find(|child| {
            let one = self.place(*child);
            one.kind == kind && one.key == key
        })
    }

    pub fn is_memory(&self, place: u32) -> bool {
        self.place(place).kind == Key::Memory
    }

    pub fn number(&self, value: Value) -> Option<f64> {
        match value.tag() {
            Tag::Number => Some(self.numbers[value.bits() as usize]),
            Tag::Int64 => Some(self.integers[value.bits() as usize] as f64),
            _ => value.as_whole().map(|number| number as f64),
        }
    }

    pub fn integer(&self, value: Value) -> Option<i64> {
        match value.tag() {
            Tag::Int64 => Some(self.integers[value.bits() as usize]),
            _ => value.as_whole(),
        }
    }

    fn cell(&self, (place, part): Cell) -> Option<u32> {
        let cell = match part {
            Part::Itself => self.itself[place as usize],
            Part::Length => self.length[place as usize],
            Part::Item(at) => self.pages.get(&(place, at / PAGE))?[(at % PAGE) as usize],
        };
        (cell != NONE).then_some(cell)
    }

    /// The events of a cell, in the order of the run.
    fn writes_of(&self, cell: u32) -> &[u32] {
        let at = cell as usize;
        &self.of_list[self.of_first[at] as usize..self.of_first[at + 1] as usize]
    }

    /// The step an event leads to.
    pub fn step_of(&self, event: u32) -> u32 {
        (self.first.partition_point(|first| *first <= event) - 1) as u32
    }

    pub fn bulk_value(&self, bulk: &Bulk, at: u64) -> Value {
        let nth = at - bulk.from;
        match bulk.data {
            Data::Same(value) => value,
            Data::Bytes(start) => {
                let start = (start + nth * 4) as usize;
                Value::word(u32::from_le_bytes(
                    self.packed[start..start + 4]
                        .try_into()
                        .expect("four bytes"),
                ))
            }
            Data::Blocks(first) => {
                let block = self.blocks[first as usize + (nth / BLOCK) as usize];
                let width = usize::from(block.width);
                let start = block.at as usize + (nth % BLOCK) as usize * width;
                build::unpack(&self.packed[start..start + width])
            }
        }
    }

    /// The last bulk over an item among the events before one, or the first among
    /// those from it on.
    fn bulk_near(&self, cell: Cell, event: u32, after: bool) -> Option<&Bulk> {
        let (place, Part::Item(at)) = cell else {
            return None;
        };
        let bulks = self.bulks_of.get(&place)?;
        let split = bulks.partition_point(|bulk| self.bulks[*bulk as usize].event < event);
        let over = |bulk: &&Bulk| at.wrapping_sub(bulk.from) < bulk.count;
        let one = |bulk: &u32| &self.bulks[*bulk as usize];
        if after {
            bulks[split..].iter().map(one).find(over)
        } else {
            bulks[..split].iter().rev().map(one).find(over)
        }
    }

    fn write(
        &self,
        cell: Cell,
        single: Option<u32>,
        bulk: Option<&Bulk>,
        last: bool,
    ) -> Option<Write> {
        let bulk = bulk.filter(|bulk| single.is_none_or(|one| (bulk.event > one) == last));
        let (event, value) = match (bulk, cell.1) {
            (Some(bulk), Part::Item(at)) => (bulk.event, self.bulk_value(bulk, at)),
            _ => (single?, self.event_value[single? as usize]),
        };
        Some(Write {
            step: self.step_of(event),
            value,
            bulk: bulk.is_some(),
        })
    }

    fn write_before(&self, cell: Cell, event: u32) -> Option<Write> {
        let single = self.cell(cell).and_then(|number| {
            let writes = self.writes_of(number);
            writes[..writes.partition_point(|one| *one < event)]
                .last()
                .copied()
        });
        self.write(cell, single, self.bulk_near(cell, event, false), true)
    }

    /// The last write of a cell up to and with a step.
    pub fn last_write(&self, cell: Cell, step: u32) -> Option<Write> {
        self.write_before(cell, self.first[step as usize + 1])
    }

    /// The first write of a cell after a step.
    pub fn next_write(&self, cell: Cell, step: u32) -> Option<Write> {
        let event = self.first[step as usize + 1];
        let single = self.cell(cell).and_then(|number| {
            let writes = self.writes_of(number);
            writes
                .get(writes.partition_point(|one| *one < event))
                .copied()
        });
        self.write(cell, single, self.bulk_near(cell, event, true), false)
    }

    /// Every write of a cell from one step up to and with another. Those that came
    /// in a bulk are left out when the cell has none of its own.
    pub fn writes(&self, cell: Cell, from: u32, to: u32) -> impl Iterator<Item = Write> + '_ {
        let (from, to) = (self.first[from as usize], self.first[to as usize + 1]);
        let writes = self
            .cell(cell)
            .map_or(&[][..], |number| self.writes_of(number));
        let range =
            writes.partition_point(|one| *one < from)..writes.partition_point(|one| *one < to);
        writes[range].iter().map(|event| Write {
            step: self.step_of(*event),
            value: self.event_value[*event as usize],
            bulk: false,
        })
    }

    /// What a cell held at a step, as the file has it: an item past the end of its
    /// list is absent, and a word of a memory that nothing wrote is zero.
    pub fn at(&self, cell: Cell, step: u32) -> Value {
        self.before(cell, self.first[step as usize + 1])
    }

    /// What a cell held just before an event.
    pub fn before(&self, cell: Cell, event: u32) -> Value {
        let written = || self.write_before(cell, event).map(|write| write.value);
        match cell {
            (place, Part::Item(at)) if self.is_memory(place) => {
                let size = self.before((place, Part::Length), event).as_whole();
                if size.is_some_and(|size| at < (size as u64).div_ceil(4)) {
                    written().unwrap_or(Value::word(0))
                } else {
                    Value::ABSENT
                }
            }
            _ => written().unwrap_or(Value::ABSENT),
        }
    }

    /// Items of a list, or bytes of a memory.
    pub fn length(&self, place: u32, step: u32) -> u64 {
        self.at((place, Part::Length), step).as_whole().unwrap_or(0) as u64
    }

    /// The items that are there at a step, from a number on, and the number to go on
    /// from when more can follow. The keys of a `Map` can be far apart, so only the
    /// places that ever had an item are looked at.
    pub fn items(&self, place: u32, step: u32, from: u64, most: usize) -> (Vec<u64>, Option<u64>) {
        let long = self.length(place, step);
        let ranges = if long <= NEAR {
            vec![(0, long)]
        } else {
            let pages = self.pages.keys().filter(|page| page.0 == place);
            let pages = pages.map(|page| (page.1 * PAGE, (page.1 + 1) * PAGE));
            let bulks = self.bulks_of.get(&place).into_iter().flatten();
            let bulks = bulks.map(|bulk| &self.bulks[*bulk as usize]);
            let bulks = bulks
                .filter(|bulk| !matches!(bulk.data, Data::Same(value) if value.is_absent()))
                .map(|bulk| (bulk.from, bulk.from + bulk.count));
            let mut ranges: Vec<(u64, u64)> = pages.chain(bulks).collect();
            ranges.sort_unstable();
            ranges
        };
        let (mut found, mut at, mut looked) = (Vec::new(), from, 0);
        for (start, end) in ranges {
            at = at.max(start);
            while at < end.min(long) {
                let there = !self.at((place, Part::Item(at)), step).is_absent();
                if looked == LOOKED || there && found.len() == most {
                    return (found, Some(at));
                }
                looked += 1;
                if there {
                    found.push(at);
                }
                at += 1;
            }
        }
        (found, None)
    }

    /// A number of at most eight bytes at any place of a memory, the lowest byte
    /// first.
    pub fn bytes(&self, memory: u32, from: u64, width: u32, step: u32) -> Option<u64> {
        debug_assert!((1..=8).contains(&width));
        let mut number = 0u128;
        let first = from / 4;
        for (nth, word) in (first..=(from + u64::from(width) - 1) / 4).enumerate() {
            let value = self.at((memory, Part::Item(word)), step).as_whole()?;
            number |= (value as u128) << (32 * nth);
        }
        let number = (number >> (8 * (from - first * 4))) as u64;
        Some(if width == 8 {
            number
        } else {
            number & ((1 << (8 * width)) - 1)
        })
    }

    /// The events that lead to a step: what the instruction before it changed.
    pub fn events(&self, step: u32) -> Range<u32> {
        self.first[step as usize]..self.first[step as usize + 1]
    }

    pub fn event(&self, event: u32) -> Event<'_> {
        let (cell, value) = (
            self.event_cell[event as usize],
            self.event_value[event as usize],
        );
        if cell == NONE {
            return Event::Many(&self.bulks[value.bits() as usize]);
        }
        let cell = cell as usize;
        Event::One(
            (self.cell_place[cell], Part::unpacked(self.cell_part[cell])),
            value,
        )
    }
}

impl Machine {
    /// How people write a cell: `vm.regs[3]`.
    pub fn path(&self, (place, part): Cell) -> String {
        let mut out = String::new();
        self.write_path(place, &mut out);
        match part {
            Part::Item(at) if self.is_memory(place) => out.push_str(&format!("[{}]", at * 4)),
            Part::Item(at) => out.push_str(&format!("[{at}]")),
            Part::Length => out.push_str(".length"),
            Part::Itself => {}
        }
        out
    }

    /// The last name of a path, with what follows it: `regs[3]` of `vm.regs[3]`.
    pub fn short(&self, place: u32) -> String {
        let mut names = vec![place];
        let mut one = self.place(place);
        while one.kind == Key::Item && one.parent != NONE {
            names.push(one.parent);
            one = self.place(one.parent);
        }
        let mut out = String::new();
        for place in names.iter().rev() {
            self.write_key(*place, &mut out);
        }
        out
    }

    /// The key of a place alone.
    pub fn own_name(&self, place: u32) -> String {
        let mut out = String::new();
        self.write_key(place, &mut out);
        out
    }

    fn write_path(&self, place: u32, out: &mut String) {
        let one = self.place(place);
        if one.parent != NONE {
            self.write_path(one.parent, out);
        }
        self.write_key(place, out);
    }

    fn write_key(&self, place: u32, out: &mut String) {
        let one = self.place(place);
        let dot = if out.is_empty() { "" } else { "." };
        match one.kind {
            Key::Name | Key::Private => {
                let name = self.texts.shown(one.key, 200);
                let plain = |letter: char| letter.is_alphanumeric() || "_$#".contains(letter);
                if !name.is_empty()
                    && name.chars().all(plain)
                    && !name.starts_with(|c: char| c.is_ascii_digit())
                {
                    out.push_str(&format!("{dot}{name}"));
                } else {
                    out.push_str(&format!("[{}]", serde_json::Value::from(name)));
                }
                // Two variables of one function can have one name. The first is the
                // inner one, which the code sees.
                let up = if one.parent == NONE {
                    self.places()
                } else {
                    one.parent
                };
                let before = self
                    .children(up)
                    .iter()
                    .take_while(|child| **child != place);
                let same = before.filter(|child| {
                    let other = self.place(**child);
                    other.kind == one.kind && other.key == one.key
                });
                if let count @ 1.. = same.count() {
                    out.push_str(&format!("'{}", count + 1));
                }
            }
            Key::Item => out.push_str(&format!("[{}]", one.key)),
            Key::This => out.push_str("this"),
            Key::Closure => out.push_str(&format!("{dot}(closure {})", one.key)),
            Key::Local => out.push_str(&format!("local {}", one.key)),
            Key::Global => out.push_str(&format!("global {}", one.key)),
            Key::Memory => out.push_str(&format!("memory {}", one.key)),
            Key::Prototype => out.push_str(&format!("{dot}(prototype)")),
            Key::Inner => {
                let name = self.texts.shown(one.key, 200);
                out.push_str(&format!("{dot}({name})"));
            }
            Key::Symbol => {
                let name = self.texts.shown(one.key, 200);
                out.push_str(&format!("[Symbol({name})]"));
            }
            Key::Unknown => out.push_str(&format!("{dot}(not known)")),
            Key::Entry => out.push_str(&format!("{dot}(entry {})", one.key)),
        }
    }
}

pub enum Event<'a> {
    One(Cell, Value),
    Many(&'a Bulk),
}
