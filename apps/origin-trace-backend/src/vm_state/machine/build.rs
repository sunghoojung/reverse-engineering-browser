//! Makes the index of one dispatcher in one pass over the file.
use super::{
    super::{
        column::{Column, Writer},
        file::{MAGIC, Result, Source, Unread},
        value::{Tag, Value},
    },
    BLOCK, Block, Bulk, Data, Key, Machine, Map, NONE, PAGE, Part, PassedOver, Place, Site, Whose,
    texts,
};
use std::{collections::hash_map::Entry, io::Read};

/// Items from which on a run is kept as a bulk. A shorter one is a cell for each
/// item, which is what a push, a call or a small copy does.
const BULK: u64 = 256;
/// Words of a memory from which on.
const BULK_WORDS: u64 = 1024;

const SITE: u8 = 1;
const TEXT: u8 = 2;
const TEXT_AFTER: u8 = 3;
const PLACE: u8 = 4;
const STEP: u8 = 5;
const SET: u8 = 6;
const ITEMS: u8 = 7;
const MEMORY: u8 = 8;
const END: u8 = 9;

/// What a place holds now, while the file is read.
#[derive(Default)]
struct Now {
    length: u64,
    /// The bytes of a memory.
    image: Image,
}

/// The bytes of a memory that were written. A page says how large its memory is, so
/// that alone takes no room.
#[derive(Default)]
struct Image(Map<u64, Box<[u8; IMAGE as usize]>>);

/// Bytes of a part of it.
const IMAGE: u64 = 1 << 16;

impl Image {
    fn write(&mut self, mut at: u64, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            let inside = (at % IMAGE) as usize;
            let count = bytes.len().min(IMAGE as usize - inside);
            let part = self.0.entry(at / IMAGE);
            let part = part.or_insert_with(|| Box::new([0; IMAGE as usize]));
            part[inside..inside + count].copy_from_slice(&bytes[..count]);
            (at, bytes) = (at + count as u64, &bytes[count..]);
        }
    }

    /// Four bytes from a multiple of four on.
    fn word(&self, at: u64) -> [u8; 4] {
        let inside = (at % IMAGE) as usize;
        let part = self.0.get(&(at / IMAGE));
        part.map_or([0; 4], |part| {
            part[inside..inside + 4].try_into().expect("four bytes")
        })
    }

    /// Forgets what is behind the end: when the memory grows again it is zero.
    fn cut(&mut self, size: u64) {
        self.0.retain(|part, _| part * IMAGE < size);
        if let Some(last) = self.0.get_mut(&(size / IMAGE)) {
            last[(size % IMAGE) as usize..].fill(0);
        }
    }
}

struct Build<R> {
    source: Source<R>,
    wanted: u64,
    site: Option<Site>,
    places: Vec<Place>,
    now: Map<u32, Now>,
    texts: texts::Making,
    numbers: Vec<f64>,
    number_of: Map<u64, u32>,
    integers: Vec<i64>,
    integer_of: Map<i64, u32>,
    word: u64,
    position: Writer<u64>,
    depth: Writer<u32>,
    pick: Writer<i64>,
    picks: bool,
    first: Writer<u32>,
    event_cell: Writer<u32>,
    event_value: Writer<Value>,
    cell_place: Writer<u32>,
    cell_part: Writer<u64>,
    /// What each cell holds, `None` when it is not known from its own events.
    current: Vec<Value>,
    itself: Vec<u32>,
    length: Vec<u32>,
    pages: Map<(u32, u64), Box<[u32; PAGE as usize]>>,
    bulks: Vec<Bulk>,
    bulks_of: Map<u32, Vec<u32>>,
    blocks: Vec<Block>,
    packed: Writer<u8>,
    run: Vec<Value>,
    passed_over: PassedOver,
}

/// Reads the states of one site of a recipe, by its number there. `None` when the
/// file has no such site.
pub fn read(from: impl Read, site: u64) -> Result<Option<Machine>> {
    let mut build = Build {
        source: Source::new(from),
        wanted: site,
        site: None,
        places: Vec::new(),
        now: Map::default(),
        texts: texts::Making::default(),
        numbers: Vec::new(),
        number_of: Map::default(),
        integers: Vec::new(),
        integer_of: Map::default(),
        word: 0,
        position: Writer::default(),
        depth: Writer::default(),
        pick: Writer::default(),
        picks: false,
        first: Writer::default(),
        event_cell: Writer::default(),
        event_value: Writer::default(),
        cell_place: Writer::default(),
        cell_part: Writer::default(),
        current: Vec::new(),
        itself: Vec::new(),
        length: Vec::new(),
        pages: Map::default(),
        bulks: Vec::new(),
        bulks_of: Map::default(),
        blocks: Vec::new(),
        packed: Writer::default(),
        run: Vec::with_capacity(BLOCK as usize),
        passed_over: PassedOver::default(),
    };
    build.starts()?;
    let ended = match build.records() {
        // A replay that was stopped or ended by the system leaves such a file. Its
        // steps are whole, but for the last.
        Err(Unread::Cut { .. }) => None,
        other => other?,
    };
    build.finish(ended)
}

impl<R: Read> Build<R> {
    fn starts(&mut self) -> Result<()> {
        for want in MAGIC {
            if self.source.next()? != Some(*want) {
                return self
                    .source
                    .damaged("it does not start as a file of states does");
            }
        }
        Ok(())
    }

    fn records(&mut self) -> Result<Option<u64>> {
        let mut steps = 0u64;
        while let Some(kind) = self.source.next()? {
            match kind {
                SITE => self.site()?,
                TEXT => self.text(None)?,
                TEXT_AFTER => {
                    let before = self.source.unsigned()?;
                    self.text(Some(before))?;
                }
                PLACE => self.place()?,
                STEP => {
                    steps += 1;
                    self.step()?;
                }
                SET => {
                    let place = self.known_place()?;
                    let value = self.value()?;
                    if self.mine(place) {
                        self.set(place, Part::Itself, value)?;
                    }
                }
                ITEMS => self.items()?,
                MEMORY => self.memory()?,
                END => {
                    let (said, left) = (self.source.unsigned()?, self.source.unsigned()?);
                    if said != steps || self.source.next()?.is_some() {
                        return self.source.damaged("its end is not where it says");
                    }
                    return Ok(Some(left));
                }
                _ => return self.source.damaged("no record is of this kind"),
            }
        }
        Ok(None)
    }

    fn site(&mut self) -> Result<()> {
        let number = self.source.unsigned()?;
        let wasm = self.source.byte()? != 0;
        let count = self.source.unsigned()?;
        if count > 64 {
            return self.source.damaged("a digest is longer than 64 letters");
        }
        let mut sha256 = Vec::new();
        self.source.bytes(count, |part| {
            sha256.extend_from_slice(part);
            Ok(())
        })?;
        let _asked = self.source.unsigned()?;
        let paused = self.source.unsigned()?;
        if number == self.wanted {
            let sha256 = String::from_utf8_lossy(&sha256).into_owned();
            self.site = Some(Site {
                wasm,
                sha256,
                paused,
            });
        }
        Ok(())
    }

    fn text(&mut self, before: Option<u64>) -> Result<()> {
        if self.texts.len() >= NONE as usize {
            return Err(Unread::TooMany("texts"));
        }
        let before = match before {
            Some(number) if number < self.texts.len() as u64 => Some(number as u32),
            Some(_) => return self.source.damaged("it names a text that did not come yet"),
            None => None,
        };
        let count = self.source.unsigned()?;
        if self.texts.start(before, count).is_none() {
            return self.source.damaged("a text is too long");
        }
        let texts = &mut self.texts;
        self.source.bytes(count, |part| texts.add(part))
    }

    fn place(&mut self) -> Result<()> {
        if self.places.len() >= NONE as usize {
            return Err(Unread::TooMany("places"));
        }
        let (parent, mut whose) = match self.source.unsigned()? {
            0 if self.source.unsigned()? == self.wanted => (NONE, Whose::Mine),
            0 => (NONE, Whose::Other),
            up if up <= self.places.len() as u64 => {
                (up as u32 - 1, self.places[up as usize - 1].whose)
            }
            _ => {
                return self
                    .source
                    .damaged("it names a place that did not come yet");
            }
        };
        let kind = Key::read(self.source.byte()?);
        if kind == Key::Item && parent == NONE {
            return self.source.damaged("an item is in no list");
        }
        let key = self.source.unsigned()?;
        if kind.is_text() && key >= self.texts.len() as u64 {
            return self.source.damaged("it names a text that did not come yet");
        }
        if kind == Key::Unknown && whose == Whose::Mine {
            whose = Whose::PassedOver;
        }
        self.passed_over.places += u32::from(whose == Whose::PassedOver);
        self.places.push(Place {
            parent,
            kind,
            key,
            whose,
        });
        self.itself.push(NONE);
        self.length.push(NONE);
        Ok(())
    }

    fn step(&mut self) -> Result<()> {
        let site = self.source.unsigned()?;
        self.word = self.word.wrapping_add(self.source.unsigned()?);
        let bits = self.source.unsigned()?;
        let depth = self.source.unsigned()?;
        let pick = match self.source.byte()? {
            0 => None,
            _ => Some(self.source.signed()?),
        };
        if site != self.wanted {
            return Ok(());
        }
        if self.site.is_none() || bits > 63 || self.word >> 58 != 0 {
            return self.source.damaged("a step is not one of a site");
        }
        if self.position.len() >= NONE as usize - 1 {
            return Err(Unread::TooMany("steps"));
        }
        self.first.push(self.event_cell.len() as u32)?;
        self.position.push(self.word << 6 | bits)?;
        self.depth.push(u32::try_from(depth).unwrap_or(u32::MAX))?;
        self.pick.push(pick.unwrap_or(0))?;
        self.picks |= pick.is_some();
        Ok(())
    }

    fn known_place(&mut self) -> Result<u32> {
        let place = self.source.unsigned()?;
        if place >= self.places.len() as u64 {
            return self
                .source
                .damaged("it names a place that did not come yet");
        }
        let whose = self.places[place as usize].whose;
        if whose != Whose::Other && self.position.len() == 0 {
            return self.source.damaged("a change comes before the first step");
        }
        self.passed_over.changes += u64::from(whose == Whose::PassedOver);
        Ok(place as u32)
    }

    fn mine(&self, place: u32) -> bool {
        self.places[place as usize].whose == Whose::Mine
    }

    fn value(&mut self) -> Result<Value> {
        let Some(tag) = Tag::read(self.source.byte()?) else {
            return self.source.damaged("no value is of this kind");
        };
        self.tagged(tag)
    }

    fn tagged(&mut self, tag: Tag) -> Result<Value> {
        Ok(match tag {
            Tag::Whole => self.whole()?,
            Tag::Int64 => {
                let number = self.source.signed()?;
                let at = numbered(&mut self.integer_of, &mut self.integers, number, number)?;
                Value::new(tag, at)
            }
            Tag::Number => {
                let bits = u64::from_le_bytes(self.source.eight()?);
                let number = f64::from_bits(bits);
                // Every NaN is one value to a page.
                let same = if number.is_nan() {
                    f64::NAN.to_bits()
                } else {
                    bits
                };
                Value::new(
                    tag,
                    numbered(&mut self.number_of, &mut self.numbers, same, number)?,
                )
            }
            Tag::BigInt | Tag::Text | Tag::Symbol | Tag::Function => {
                let text = self.source.unsigned()?;
                if text >= self.texts.len() as u64 {
                    return self.source.damaged("it names a text that did not come yet");
                }
                Value::new(tag, text)
            }
            Tag::Same => {
                let place = self.source.unsigned()?;
                if place >= self.places.len() as u64 {
                    return self
                        .source
                        .damaged("it names a place that did not come yet");
                }
                Value::new(tag, place)
            }
            _ => Value::new(tag, 0),
        })
    }

    fn whole(&mut self) -> Result<Value> {
        let number = self.source.signed()?;
        if !(-(1 << 53)..=1 << 53).contains(&number) {
            return self.source.damaged("a whole number has more than 53 bits");
        }
        Ok(Value::whole(number))
    }

    fn cell(&mut self, place: u32, part: Part) -> Result<u32> {
        let number = match part {
            Part::Itself => &mut self.itself[place as usize],
            Part::Length => &mut self.length[place as usize],
            Part::Item(at) => {
                let page = self
                    .pages
                    .entry((place, at / PAGE))
                    .or_insert_with(|| Box::new([NONE; PAGE as usize]));
                &mut page[(at % PAGE) as usize]
            }
        };
        if *number == NONE {
            if self.current.len() >= NONE as usize {
                return Err(Unread::TooMany("cells"));
            }
            *number = self.current.len() as u32;
            // No event has this value, so the first one is always kept.
            self.current.push(UNKNOWN);
            self.cell_place.push(place)?;
            self.cell_part.push(part.packed())?;
        }
        Ok(*number)
    }

    fn event(&mut self, cell: u32, value: Value) -> Result<()> {
        if self.event_cell.len() >= NONE as usize {
            return Err(Unread::TooMany("changes"));
        }
        self.event_cell.push(cell)?;
        self.event_value.push(value)?;
        Ok(())
    }

    fn set(&mut self, place: u32, part: Part, value: Value) -> Result<()> {
        let cell = self.cell(place, part)?;
        let now = &mut self.current[cell as usize];
        if *now != value {
            *now = value;
            self.event(cell, value)?;
        }
        Ok(())
    }

    /// Sets the length of a list or a memory, and says what it was.
    fn resize(&mut self, place: u32, length: u64) -> Result<u64> {
        if length > 1 << 34 {
            return self.source.damaged("a list is longer than any can be");
        }
        let before = std::mem::replace(&mut self.now.entry(place).or_default().length, length);
        self.set(place, Part::Length, Value::whole(length as i64))?;
        Ok(before)
    }

    /// The items a shorter list no longer has.
    fn drop_items(&mut self, place: u32, from: u64, to: u64) -> Result<()> {
        if to.saturating_sub(from) >= BULK {
            return self.bulk(place, from, to - from, Data::Same(Value::ABSENT));
        }
        let covered = self.bulks_of.contains_key(&place);
        for at in from..to {
            let page = self.pages.get(&(place, at / PAGE));
            let known = page.map_or(NONE, |page| page[(at % PAGE) as usize]);
            if covered || known != NONE && !self.current[known as usize].is_absent() {
                self.set(place, Part::Item(at), Value::ABSENT)?;
            }
        }
        Ok(())
    }

    /// Notes a bulk, and what the cells under it hold from here on.
    fn bulk(&mut self, place: u32, from: u64, count: u64, data: Data) -> Result<()> {
        let same = match data {
            Data::Same(value) => value,
            _ => UNKNOWN,
        };
        let current = &mut self.current;
        let mut over = |page: u64, cells: &[u32; PAGE as usize]| {
            for (nth, cell) in cells.iter().enumerate() {
                let at = page * PAGE + nth as u64;
                if *cell != NONE && at >= from && at < from + count {
                    current[*cell as usize] = same;
                }
            }
        };
        let range = from / PAGE..=(from + count - 1) / PAGE;
        // A list can be billions of items long and hold ten.
        if range.end() - range.start() > self.pages.len() as u64 {
            for ((_, page), cells) in self.pages.iter().filter(|((of, _), _)| *of == place) {
                over(*page, cells);
            }
        } else {
            for page in range {
                if let Some(cells) = self.pages.get(&(place, page)) {
                    over(page, cells);
                }
            }
        }
        let number = self.bulks.len() as u32;
        let event = self.event_cell.len() as u32;
        self.event(NONE, Value::new(Tag::Other, number.into()))?;
        self.bulks.push(Bulk {
            place,
            event,
            from,
            count,
            data,
        });
        self.bulks_of.entry(place).or_default().push(number);
        Ok(())
    }

    fn items(&mut self) -> Result<()> {
        let place = self.known_place()?;
        let mine = self.mine(place);
        let length = self.source.unsigned()?;
        if mine {
            let before = self.resize(place, length)?;
            self.drop_items(place, length, before)?;
        }
        let mut at = 0u64;
        for _ in 0..self.source.unsigned()? {
            at = at.saturating_add(self.source.unsigned()?);
            let count = self.source.unsigned()?;
            let form = self.source.byte()?;
            if form > 2 || at.checked_add(count).is_none_or(|end| end > length) {
                return self.source.damaged("a run of items is not inside its list");
            }
            if form == 2 {
                let value = self.value()?;
                if mine && count >= BULK {
                    self.bulk(place, at, count, Data::Same(value))?;
                } else if mine {
                    for item in at..at + count {
                        self.set(place, Part::Item(item), value)?;
                    }
                }
            } else if mine && count >= BULK {
                let first = self.pack_run(count, form == 1)?;
                self.bulk(place, at, count, Data::Blocks(first))?;
            } else {
                for item in at..at + count {
                    let value = if form == 1 {
                        self.whole()?
                    } else {
                        self.value()?
                    };
                    if mine {
                        self.set(place, Part::Item(item), value)?;
                    }
                }
            }
            at += count;
        }
        Ok(())
    }

    fn pack_run(&mut self, count: u64, whole: bool) -> Result<u32> {
        let first = u32::try_from(self.blocks.len()).map_err(|_| Unread::TooMany("blocks"))?;
        let mut left = count;
        while left > 0 {
            self.run.clear();
            for _ in 0..left.min(BLOCK) {
                let value = if whole { self.whole()? } else { self.value()? };
                self.run.push(value);
            }
            left -= self.run.len() as u64;
            let width = self
                .run
                .iter()
                .map(|value| width_of(*value))
                .max()
                .unwrap_or(1);
            self.blocks.push(Block {
                at: self.packed.len() as u64,
                width,
            });
            for value in &self.run {
                match width {
                    8 => self.packed.extend(&value.raw().to_le_bytes())?,
                    width => {
                        let number = value.as_whole().unwrap_or(0) as i32;
                        self.packed.extend(&number.to_le_bytes()[..width.into()])?;
                    }
                }
            }
        }
        Ok(first)
    }

    fn memory(&mut self) -> Result<()> {
        let place = self.known_place()?;
        let mine = self.mine(place);
        let size = self.source.unsigned()?;
        if size > 1 << 34 {
            return self.source.damaged("a memory is larger than any can be");
        }
        let mut image = Image::default();
        if mine {
            let before = self.resize(place, size)?;
            image = std::mem::take(&mut self.now.entry(place).or_default().image);
            if size < before {
                // It can grow again, and what comes back is zero.
                image.cut(size);
                let from = size.div_ceil(4);
                if from * 4 < before {
                    let count = before.div_ceil(4) - from;
                    self.bulk(place, from, count, Data::Same(Value::word(0)))?;
                }
            }
        }
        let mut at = 0u64;
        for _ in 0..self.source.unsigned()? {
            at = at.saturating_add(self.source.unsigned()?);
            let count = self.source.unsigned()?;
            if at.checked_add(count).is_none_or(|end| end > size) {
                return self
                    .source
                    .damaged("a run of bytes is not inside its memory");
            }
            let mut to = at;
            self.source.bytes(count, |part| {
                if mine {
                    image.write(to, part);
                    to += part.len() as u64;
                }
                Ok(())
            })?;
            if mine && count > 0 {
                self.words(place, &image, at / 4, (at + count).div_ceil(4))?;
            }
            at += count;
        }
        if mine {
            self.now.entry(place).or_default().image = image;
        }
        Ok(())
    }

    /// Notes the words from one up to another as the memory now has them.
    fn words(&mut self, place: u32, image: &Image, from: u64, to: u64) -> Result<()> {
        if to - from >= BULK_WORDS {
            let start = self.packed.len() as u64;
            for at in from..to {
                self.packed.extend(&image.word(at * 4))?;
            }
            return self.bulk(place, from, to - from, Data::Bytes(start));
        }
        for at in from..to {
            let word = u32::from_le_bytes(image.word(at * 4));
            self.set(place, Part::Item(at), Value::word(word))?;
        }
        Ok(())
    }

    fn finish(mut self, ended: Option<u64>) -> Result<Option<Machine>> {
        let Some(site) = self.site else {
            return Ok(None);
        };
        self.first.push(self.event_cell.len() as u32)?;
        drop(self.now);
        drop(self.current);
        let event_cell = self.event_cell.finish()?;
        let (of_first, of_list) = by_cell(&event_cell, self.cell_place.len())?;
        let mut child_first = vec![0u32; self.places.len() + 2];
        let mine = || {
            self.places
                .iter()
                .enumerate()
                .filter(|(_, place)| place.whose == Whose::Mine)
        };
        let up = |place: &Place| {
            if place.parent == NONE {
                self.places.len()
            } else {
                place.parent as usize
            }
        };
        for (_, place) in mine() {
            child_first[up(place) + 1] += 1;
        }
        for at in 1..child_first.len() {
            child_first[at] += child_first[at - 1];
        }
        let mut next = child_first.clone();
        let mut child_list = vec![0u32; *child_first.last().expect("two or more") as usize];
        for (number, place) in mine() {
            let to = &mut next[up(place)];
            child_list[*to as usize] = number as u32;
            *to += 1;
        }
        Ok(Some(Machine {
            site,
            child_first,
            child_list,
            texts: self.texts.finish()?,
            numbers: self.numbers,
            integers: self.integers,
            position: self.position.finish()?,
            depth: self.depth.finish()?,
            pick: if self.picks {
                Some(self.pick.finish()?)
            } else {
                None
            },
            first: self.first.finish()?,
            event_cell,
            event_value: self.event_value.finish()?,
            cell_place: self.cell_place.finish()?,
            cell_part: self.cell_part.finish()?,
            itself: self.itself,
            length: self.length,
            pages: self.pages,
            of_first,
            of_list,
            bulks: self.bulks,
            bulks_of: self.bulks_of,
            blocks: self.blocks,
            packed: self.packed.finish()?,
            places: self.places,
            ended,
            passed_over: self.passed_over,
        }))
    }
}

/// A value no event has: no place holds the number of a whole memory's word with
/// more than 32 bits.
const UNKNOWN: Value = Value::raw_from(0xffff_ffff_ffff_ff00 | Tag::Word as u64);

fn numbered<K: std::hash::Hash + Eq, V>(
    known: &mut Map<K, u32>,
    all: &mut Vec<V>,
    key: K,
    value: V,
) -> Result<u64> {
    match known.entry(key) {
        Entry::Occupied(entry) => Ok((*entry.get()).into()),
        Entry::Vacant(entry) => {
            let number = u32::try_from(all.len()).map_err(|_| Unread::TooMany("numbers"))?;
            all.push(value);
            entry.insert(number);
            Ok(number.into())
        }
    }
}

fn width_of(value: Value) -> u8 {
    match value.tag() {
        Tag::Whole => match value.as_whole().unwrap_or(0) {
            0..=0xff => 1,
            -0x8000..=0x7fff => 2,
            -0x8000_0000..=0x7fff_ffff => 4,
            _ => 8,
        },
        _ => 8,
    }
}

/// An item as `pack_run` stored it.
pub(super) fn unpack(bytes: &[u8]) -> Value {
    match *bytes {
        [one] => Value::whole(one.into()),
        [a, b] => Value::whole(i16::from_le_bytes([a, b]).into()),
        [a, b, c, d] => Value::whole(i32::from_le_bytes([a, b, c, d]).into()),
        _ => Value::raw_from(u64::from_le_bytes(bytes.try_into().expect("eight bytes"))),
    }
}

/// The events of each cell, by counting them first.
fn by_cell(cells: &[u32], count: usize) -> Result<(Column<u32>, Column<u32>)> {
    let mut first = Column::<u32>::zeroed(count + 2)?;
    for cell in cells.iter().filter(|cell| **cell != NONE) {
        first[*cell as usize + 2] += 1;
    }
    for at in 1..first.len() {
        first[at] += first[at - 1];
    }
    let mut list = Column::<u32>::zeroed(first[count + 1] as usize)?;
    for (event, cell) in cells.iter().enumerate().filter(|(_, cell)| **cell != NONE) {
        let to = &mut first[*cell as usize + 1];
        list[*to as usize] = event as u32;
        *to += 1;
    }
    Ok((first, list))
}
