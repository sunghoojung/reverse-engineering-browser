//! Where in its memory a machine keeps its registers and its stack.
//!
//! A write is explained by a pointer, and for a register by the slot number an
//! instruction names, times the size of a slot. What explains the most writes is
//! taken, and then for each operation the way it names its slot.
use super::{Field, Mover, Number, WasmReading, Window, field_words};
use crate::vm_state::{
    finder::{Sure, What, code::Cut, grouped, tally::Tally, window::Map},
    machine::{Cell, Machine},
    spread::some_of,
};
use std::collections::{BTreeSet, HashSet};

/// How far a slot can be from where a pointer points.
const NEAR: i64 = 256;
/// Writes an address has to explain to count.
const FEWEST: usize = 12;
/// Writes that are looked at first, to leave out what explains nothing.
const FIRST: usize = 1024;
/// Places of the slot 0 that are tried when it can be anywhere.
const WAYS: usize = 6;
/// Threads that look at the pointers.
const THREADS: usize = 6;
/// How seldom so many places have the right number by chance.
const CHANCE: f64 = 1e-5;
/// The highest number a slot can have.
const SLOTS: i64 = 0xffff;

/// How the instructions with one operation name their slot.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Named {
    /// With a field, and the bytes from the pointer to the slot 0.
    Field(Field, i64),
    /// Always the same slot, so many bytes from the pointer.
    Fixed(i64),
}

/// Slots that lie side by side.
pub struct Region {
    pub what: What,
    pub sure: Sure,
    pub why: String,
    pub pointer: Number,
    /// Bytes from where the pointer points to the slot 0, or to the top of a stack.
    pub add: i64,
    /// Bytes of a slot.
    pub size: i64,
    /// Which way a stack grows: 1 or -1, or 0 when nothing says which.
    pub way: i64,
    /// Bytes from one number of a field to the next: those of a slot, or one when
    /// the instruction has the number of the byte.
    pub scale: i64,
    /// What names the slot of most instructions. `None` for a stack: there it is
    /// the slot the pointer points at after the step, as a push leaves it.
    pub field: Option<Field>,
    pub by_op: Map<i64, Named>,
    /// Of a sealed program, the slot that each place of it always writes to.
    pub by_place: Map<i64, i64>,
    /// The slots seen, by address.
    pub from: i64,
    pub to: i64,
}

impl Region {
    pub fn is_stack(&self) -> bool {
        self.what == What::Stack
    }

    /// Whether it is a stack of which it is known where the top is.
    pub fn has_top(&self) -> bool {
        self.is_stack() && self.way != 0
    }

    /// The address of the slot the instruction of a step writes to.
    pub fn slot(&self, machine: &Machine, reading: &WasmReading, step: u32) -> Option<i64> {
        if self.is_stack() {
            return self.top(machine, step + 1);
        }
        if !self.by_place.is_empty() {
            return self.by_place.get(&reading.at(machine, step)?).copied();
        }
        let named = reading
            .op(machine, step)
            .and_then(|op| self.by_op.get(&op))
            .copied();
        match named.or(self.field.map(|field| Named::Field(field, self.add)))? {
            Named::Field(field, add) => self.named(machine, reading, step, field, add),
            Named::Fixed(add) => Some(self.pointer.at(machine, step)? + add),
        }
    }

    /// The address of the slot a field names.
    pub fn named(
        &self,
        machine: &Machine,
        reading: &WasmReading,
        step: u32,
        field: Field,
        add: i64,
    ) -> Option<i64> {
        let slot = reading.field(machine, step, field)?;
        Some(self.pointer.at(machine, step)? + self.scale * slot + add)
    }

    /// Where the pointer of a stack points.
    pub fn top(&self, machine: &Machine, step: u32) -> Option<i64> {
        Some(self.pointer.at(machine, step)? + self.add)
    }

    /// The address of the slot below the one a stack has at another.
    pub fn below(&self, at: i64) -> Option<i64> {
        (self.way != 0).then_some(at - self.way * self.size)
    }

    /// Slots of a stack from the one that is filled first to an address.
    pub fn depth(&self, at: i64) -> i64 {
        let far = if self.way < 0 {
            self.to - self.size - at
        } else {
            at - self.from
        };
        far / self.size
    }

    /// The number of the slot at an address, as a frame counts it at a step.
    pub fn number(&self, machine: &Machine, step: u32, at: i64) -> Option<i64> {
        let first = self.pointer.at(machine, step)? + self.add;
        ((at - first) % self.size == 0).then_some((at - first) / self.size)
    }
}

/// One write of a word: the step and the address.
type Hit = (u32, i64);

struct Claim {
    pointer: usize,
    /// Its number among the fields.
    field: Option<usize>,
    add: i64,
    size: i64,
    scale: i64,
    hits: Vec<Hit>,
    from: i64,
    to: i64,
    slots: usize,
    kinds: usize,
}

struct Slots {
    field: Field,
    /// The number it says at each step that wrote something.
    at: Vec<Option<i64>>,
}

/// Writes to explain.
struct Writes {
    all: Vec<Hit>,
    /// Some of them, from all over the window.
    first: Vec<Hit>,
}

impl Writes {
    fn new(all: Vec<Hit>) -> Self {
        let first = some_of(&all, FIRST);
        Self { all, first }
    }
}

pub struct Regions<'a> {
    window: &'a Window<'a>,
    reading: &'a WasmReading,
    writes: Writes,
    pointers: Vec<&'a Mover>,
    fields: Vec<Slots>,
}

impl<'a> Regions<'a> {
    pub fn new(
        window: &'a Window<'a>,
        fixed: &'a Mover,
        position: usize,
        reading: &'a WasmReading,
    ) -> Self {
        let writes: Vec<Hit> = window
            .wrote
            .iter()
            .enumerate()
            .flat_map(|(t, wrote)| wrote.iter().map(move |at| (t as u32, *at)))
            .collect();
        let is_pointer = |one: &Mover| {
            one.kinds * 10 < window.steps.max(4) * 6
                && one
                    .at
                    .iter()
                    .all(|at| *at == 0 || *at > 64 && *at < window.size)
        };
        // Of locals that always hold the same number one is enough, and so of the
        // parts of an instruction.
        let mut known = HashSet::new();
        let movers = window.movers.iter().enumerate();
        let movers = movers.filter(|(nth, one)| *nth != position && is_pointer(one));
        let mut pointers = vec![fixed];
        pointers.extend(
            movers
                .map(|(_, one)| one)
                .filter(|one| known.insert(&one.at)),
        );
        let mut out = Self {
            window,
            reading,
            writes: Writes::new(writes),
            pointers,
            fields: Vec::new(),
        };
        out.fields = out.fields();
        out
    }

    /// The parts of an instruction that can be the number of a slot.
    fn fields(&self) -> Vec<Slots> {
        let reading = self.reading;
        let mut numbers: Map<(u8, u8, Option<Cell>), Vec<Option<i64>>> = Map::default();
        let mut known: HashSet<Vec<Option<i64>>> = HashSet::new();
        let mut out = Vec::new();
        for field in super::fields(reading) {
            let whole = Field {
                cut: Cut::WHOLE,
                ..field
            };
            let numbers = numbers
                .entry((field.ahead, field.width, field.left))
                .or_insert_with(|| {
                    let one = |(t, wrote): (usize, &Vec<i64>)| {
                        let step = self.window.from + t as u32;
                        let read = || reading.field(self.window.machine, step, whole);
                        if wrote.is_empty() { None } else { read() }
                    };
                    self.window.wrote.iter().enumerate().map(one).collect()
                });
            let slot = |number: &Option<i64>| {
                number
                    .map(|number| field.cut.of(number))
                    .filter(|slot| *slot <= SLOTS)
            };
            let at: Vec<Option<i64>> = numbers.iter().map(slot).collect();
            if at.iter().flatten().collect::<HashSet<_>>().len() >= 2 && known.insert(at.clone()) {
                out.push(Slots { field, at });
            }
        }
        out
    }

    /// Where the slot 0 would be for a step.
    fn base(&self, pointer: usize, field: Option<usize>, scale: i64, t: u32) -> Option<i64> {
        let slot = match field {
            Some(field) => self.fields[field].at[t as usize]?,
            None => 0,
        };
        // The pointer of a stack is taken as the step leaves it.
        let at = self.pointers[pointer].at[t as usize + usize::from(field.is_none())];
        (pointer == 0 || at != 0).then_some(at + scale * slot)
    }

    /// How often writes are each way from the slot 0.
    fn gaps(&self, writes: &[Hit], pointer: usize, field: Option<usize>, scale: i64) -> Gaps {
        let mut gaps = if pointer == 0 {
            Gaps::Far(Map::default())
        } else {
            Gaps::Near(Box::new([(0, 0); (2 * NEAR + 1) as usize]))
        };
        for (t, at) in writes {
            let Some(base) = self.base(pointer, field, scale, *t) else {
                continue;
            };
            let slot = field.map_or(base, |field| {
                self.fields[field].at[*t as usize].unwrap_or(0)
            });
            gaps.add(at - base, slot);
        }
        gaps
    }

    /// The writes that are always as far from a pointer and a slot number.
    fn claims(
        &self,
        writes: &Writes,
        pointer: usize,
        field: Option<usize>,
        scale: i64,
    ) -> Vec<Claim> {
        if writes.all.len() > 2 * FIRST {
            // What explains one write in fifty is seen often enough in these.
            let most = self.gaps(&writes.first, pointer, field, scale).most(1);
            if most
                .first()
                .is_none_or(|most| most.1 as usize * 75 < writes.first.len())
            {
                return Vec::new();
            }
        }
        let gaps = self.gaps(&writes.all, pointer, field, scale);
        // Words the handlers keep their own numbers in can be written more often than
        // the slots, so of all the memory several ways are followed.
        let most = gaps.most(if pointer == 0 { WAYS } else { 1 });
        most.into_iter()
            .filter_map(|most| self.claim(&writes.all, (pointer, field, scale), &gaps, most))
            .collect()
    }

    fn claim(
        &self,
        writes: &[Hit],
        (pointer, field, scale): (usize, Option<usize>, i64),
        gaps: &Gaps,
        (mut add, most): (i64, u32),
    ) -> Option<Claim> {
        if (most as usize) < FEWEST {
            return None;
        }
        // One value can take several words. Those of a numbered slot are all its own,
        // and the first of them is the first that is ever written. A stack has the
        // words that are written nearly as often.
        let (room, times) = if scale < 4 {
            (16, (5, 2))
        } else {
            (scale, (50, 1))
        };
        let too = |gap: i64| {
            let count = gaps.get(gap);
            count as usize >= FEWEST && count * times.0 >= most * times.1
        };
        let mut size = 4;
        while size < room && too(add - 4) {
            add -= 4;
            size += 4;
        }
        while size < room && too(add + size) {
            size += 4;
        }
        let size = if scale < 4 { size } else { scale };
        let mut hits = Vec::new();
        let (mut slots, mut kinds) = (BTreeSet::new(), HashSet::new());
        for (t, at) in writes {
            let Some(slot) = self.base(pointer, field, scale, *t).map(|base| base + add) else {
                continue;
            };
            if (slot..slot + size).contains(at) {
                hits.push((*t, *at));
                slots.insert(slot);
                kinds.insert(field.map_or(Some(slot), |field| self.fields[field].at[*t as usize]));
            }
        }
        let (from, to) = (*slots.first()?, slots.last()? + size);
        let count = slots.len();
        // A number of its own in the instruction is less often a chance hit than bits
        // of one.
        let own = field.is_none_or(|field| {
            let field = self.fields[field].field;
            field.cut.is_whole() && field.left.is_none()
        });
        let two = own && count == 2 && hits.len() >= 50;
        // Slots lie side by side. What is far apart is a place of each frame, such as
        // the one that keeps the position while another function runs.
        let near = (to - from) / size <= 16 * count as i64;
        (near && (count >= 3 && kinds.len() >= 3 || two)).then_some(Claim {
            pointer,
            field,
            add,
            size,
            scale,
            hits,
            from,
            to,
            slots: count,
            kinds: kinds.len(),
        })
    }

    /// All that a pointer explains of some writes.
    fn claims_of(&self, writes: &Writes, pointer: usize) -> Vec<Claim> {
        let moves = self.pointers[pointer].kinds > 1;
        let stack = moves
            .then(|| self.claims(writes, pointer, None, 0))
            .into_iter()
            .flatten();
        let fields =
            (0..self.fields.len()).flat_map(|field| [1, 4, 8, 16].map(|scale| (field, scale)));
        // Bits of a number as the number of a byte are the bits above them as that of a
        // slot.
        let fields =
            fields.filter(|(field, scale)| *scale > 1 || self.fields[*field].field.cut.is_whole());
        let slots =
            fields.flat_map(|(field, scale)| self.claims(writes, pointer, Some(field), scale));
        stack.chain(slots).collect()
    }

    /// The regions, and how many writes they explain.
    pub fn find(&self) -> (Vec<Region>, usize) {
        // The pointers have nothing to do with each other.
        let each = self.pointers.len().div_ceil(THREADS);
        let pointers: Vec<usize> = (0..self.pointers.len()).collect();
        let claims = std::thread::scope(|scope| {
            let parts = pointers.chunks(each).map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .take_while(|_| !self.window.is_ended())
                        .flat_map(|pointer| self.claims_of(&self.writes, *pointer))
                        .collect::<Vec<_>>()
                })
            });
            let parts: Vec<_> = parts.collect();
            let done = parts
                .into_iter()
                .map(|part| part.join().expect("a claim does not panic"));
            done.flatten().collect()
        });
        self.choose(claims)
    }

    /// Keeps the claims that explain the most writes, each write once.
    fn choose(&self, mut left: Vec<Claim>) -> (Vec<Region>, usize) {
        let mut done: HashSet<Hit> = HashSet::new();
        let mut by_place: Vec<(i64, u32)> =
            self.writes.all.iter().map(|(t, at)| (*at, *t)).collect();
        by_place.sort_unstable();
        let fewest = (self.window.steps as f64 * 0.02).max(FEWEST as f64);
        let mut out: Vec<Region> = Vec::new();
        let mut told = 0;
        for _ in (0..4).take_while(|_| !self.window.is_ended()) {
            // The one that explains the most first: the rest can only score less.
            let mut own: Vec<(usize, usize)> = left
                .iter()
                .map(|claim| claim.hits.iter().filter(|hit| !done.contains(*hit)).count())
                .enumerate()
                .map(|(nth, own)| (own, nth))
                .filter(|(own, _)| *own as f64 >= fewest)
                .collect();
            // A number with the one behind it says as much as that alone, where the other
            // is always the same.
            let long = |nth: usize| {
                let field = left[nth].field.map(|field| self.fields[field].field);
                field.map(|field| field.width)
            };
            own.sort_by_key(|(own, nth)| (std::cmp::Reverse(*own), long(*nth), *nth));
            let mut best: Option<(f64, usize)> = None;
            for (own, nth) in own {
                if best.is_some_and(|best| best.0 >= own as f64) {
                    break;
                }
                let claim = &left[nth];
                let near = self.steps_near(&by_place, claim.from, claim.to, &done);
                let mut hits: Vec<u32> = claim.hits.iter().map(|hit| hit.0).collect();
                hits.dedup();
                let hits = hits.iter().filter(|step| near.contains(step)).count();
                let rate = hits as f64 / near.len().max(1) as f64;
                if rate < if claim.slots == 2 { 0.95 } else { 0.5 } {
                    continue;
                }
                // Of two that explain the same, the one with the smaller slots.
                let small = 1.0 - claim.size as f64 / 1000.0;
                // Few numbers of a slot fit by chance. The pointer of a stack does not
                // move with each write by chance, however few slots it has.
                let kinds = if claim.kinds >= 4 || self.is_pushed(claim) {
                    1.0
                } else {
                    0.7
                };
                let score = own as f64 * rate * rate * kinds * small;
                if best.is_none_or(|best| score > best.0 + 1e-9) {
                    best = Some((score, nth));
                }
            }
            let Some((_, nth)) = best else { break };
            let claim = left.swap_remove(nth);
            let near = self.steps_near(&by_place, claim.from, claim.to, &done);
            let (mut region, hits) = self.region(&claim, &near, &done);
            // One instruction names one kind of slot with bits of itself. A few more
            // places that fit too are those of the frames, by chance.
            let bits = |region: &Region| region.field.is_some_and(|field| !field.cut.is_whole());
            if bits(&region) && claim.slots < 8 && out.iter().any(bits) {
                region.sure = Sure::Unsure;
            }
            left.retain(|other| other.to <= claim.from - 16 || other.from >= claim.to + 16);
            if region.sure != Sure::Unsure {
                told += hits.len();
                out.push(region);
            }
            if hits.is_empty() {
                continue;
            }
            done.extend(hits);
            // Of all the memory only what is written most is followed, so what is left
            // now shows more.
            let rest = self.writes.all.iter().filter(|hit| !done.contains(*hit));
            let rest = Writes::new(rest.copied().collect());
            let apart = |one: &Claim| {
                let mut all = out.iter();
                all.all(|region| one.to <= region.from - 16 || one.from >= region.to + 16)
            };
            left.extend(self.claims_of(&rest, 0).into_iter().filter(apart));
        }
        if self.reading.sealed
            && let Some((region, hits)) = self.hidden(&done)
        {
            told += hits;
            out.push(region);
        }
        (out, told)
    }

    /// The steps that wrote between two addresses. An instruction can write other
    /// slots besides its own, so steps are counted and not writes.
    fn steps_near(
        &self,
        by_place: &[(i64, u32)],
        from: i64,
        to: i64,
        done: &HashSet<Hit>,
    ) -> HashSet<u32> {
        by_place[by_place.partition_point(|one| one.0 < from)..]
            .iter()
            .take_while(|one| one.0 < to)
            .filter(|one| !done.contains(&(one.1, one.0)))
            .map(|one| one.1)
            .collect()
    }

    fn region(
        &self,
        claim: &Claim,
        near: &HashSet<u32>,
        done: &HashSet<Hit>,
    ) -> (Region, Vec<Hit>) {
        let pointer = self.pointers[claim.pointer].number;
        let mut region = Region {
            what: if claim.field.is_none() {
                What::Stack
            } else {
                What::Registers
            },
            sure: Sure::Unsure,
            why: String::new(),
            pointer,
            add: claim.add,
            size: claim.size,
            way: if claim.field.is_none() {
                self.way(claim)
            } else {
                0
            },
            scale: claim.scale,
            field: claim.field.map(|field| self.fields[field].field),
            by_op: Map::default(),
            by_place: Map::default(),
            from: claim.from,
            to: claim.to,
        };
        if claim.field.is_some() {
            self.name_by_op(claim, &mut region, done);
        }
        let (machine, from) = (self.window.machine, self.window.from);
        let mut hits = Vec::new();
        let (mut steps, mut slots) = (HashSet::new(), HashSet::new());
        let mut last = None;
        for hit in self.writes.all.iter().filter(|hit| !done.contains(*hit)) {
            let slot = match last {
                Some((t, slot)) if t == hit.0 => slot,
                _ => region.slot(machine, self.reading, from + hit.0),
            };
            last = Some((hit.0, slot));
            if slot.is_some_and(|slot| (slot..slot + region.size).contains(&hit.1)) {
                hits.push(*hit);
                steps.insert(hit.0);
                slots.insert(slot);
            }
        }
        let told = steps.iter().filter(|step| near.contains(step)).count();
        let rate = told as f64 / near.len().max(1) as f64;
        // Of a sealed program only the number says that it is one.
        let sealed = self.reading.sealed && (region.field.is_none() || slots.len() < 3);
        let loose =
            sealed || !self.is_told_by_number(claim, &hits) || self.is_chance(&region, &hits);
        region.sure = if slots.len() < 2
            || loose && !region.is_stack()
            || region.is_stack() && !self.is_steady(claim.pointer)
        {
            Sure::Unsure
        } else if rate > 0.9 && (slots.len() >= 4 || rate > 0.98) {
            Sure::Strong
        } else if rate > 0.7 {
            Sure::Likely
        } else {
            Sure::Unsure
        };
        let how = match region.field {
            Some(field) => format!("the number of the slot is {}", field_words(field)),
            None if region.is_stack() => "the pointer moves with it".into(),
            None => "each operation has a slot of its own".into(),
        };
        region.why = format!(
            "Of the {} steps that wrote there, {} wrote where that says. {} slots were written; {how}.",
            grouped(near.len()),
            grouped(told),
            grouped(slots.len())
        );
        (region, hits)
    }

    /// The slots of a program that cannot be read. An instruction that names a slot
    /// writes to the same one each time it runs, and the same operation at another
    /// place writes to another.
    fn hidden(&self, done: &HashSet<Hit>) -> Option<(Region, usize)> {
        let (machine, from) = (self.window.machine, self.window.from);
        // Words the handlers keep their own numbers in are written by most of them.
        let handlers = self.window.picked.iter().collect::<HashSet<_>>().len();
        let mut by: Map<i64, HashSet<i64>> = Map::default();
        for (t, at) in &self.writes.all {
            by.entry(*at)
                .or_default()
                .insert(self.window.picked[*t as usize]);
        }
        let own = |at: i64| by[&at].len() * 4 <= handlers;
        let mut places: Map<i64, Map<i64, BTreeSet<i64>>> = Map::default();
        for (t, at) in self
            .writes
            .all
            .iter()
            .filter(|hit| !done.contains(*hit) && own(hit.1))
        {
            let place = self.reading.at(machine, from + t)?;
            let op = self.window.picked[*t as usize];
            places
                .entry(op)
                .or_default()
                .entry(place)
                .or_default()
                .insert(*at);
        }
        let mut by_place: Map<i64, i64> = Map::default();
        for places in places.values_mut() {
            // Of several words, the one that it writes wherever it stands is where the
            // handler keeps what it worked with.
            if places.values().any(|slots| slots.len() > 1) {
                let mut seen: Map<i64, usize> = Map::default();
                for at in places.values().flatten() {
                    *seen.entry(*at).or_default() += 1;
                }
                let count = places.len();
                places.retain(|_, slots| {
                    slots.retain(|at| seen[at] * 2 <= count);
                    !slots.is_empty()
                });
            }
            let slots: HashSet<&BTreeSet<i64>> = places.values().collect();
            if slots.len() >= 2 && slots.iter().all(|slot| slot.len() == 1) {
                by_place.extend(
                    places
                        .iter()
                        .filter_map(|(place, slot)| Some((*place, *slot.first()?))),
                );
            }
        }
        let slots: BTreeSet<i64> = by_place.values().copied().collect();
        let (first, last) = (*slots.first()?, *slots.last()?);
        let size = slots
            .iter()
            .zip(slots.iter().skip(1))
            .map(|(a, b)| b - a)
            .min()?
            .min(16);
        let hits = self.writes.all.iter().filter(|(t, at)| {
            let place = self.reading.at(machine, from + t);
            !done.contains(&(*t, *at)) && place.and_then(|place| by_place.get(&place)) == Some(at)
        });
        let hits = hits.count();
        let near = (last - first) / size <= 64 * slots.len() as i64;
        (near && hits >= 2 * FEWEST).then(|| {
            let why = format!(
                "{} writes: each place of the program always wrote to the same one of {} slots, and the same operation at another place to another.",
                grouped(hits),
                grouped(slots.len())
            );
            let region = Region {
                what: What::Registers,
                sure: if slots.len() >= 3 { Sure::Likely } else { Sure::Unsure },
                why,
                pointer: Number::Fixed,
                add: first,
                size,
                way: 0,
                scale: size,
                field: None,
                by_op: Map::default(),
                by_place,
                from: first,
                to: last + size,
            };
            (region, hits)
        })
    }

    /// Whether some operation wrote to different slots as its number said. When each
    /// has the same number every time, the number explains nothing.
    fn is_told_by_number(&self, claim: &Claim, hits: &[Hit]) -> bool {
        let Some(slots) = claim.field.map(|field| &self.fields[field]) else {
            return true;
        };
        if self.reading.width == 1 && slots.field.ahead == 0 && slots.field.left.is_none() {
            return true;
        }
        let mut first: Map<i64, Option<i64>> = Map::default();
        hits.iter().any(|(t, _)| {
            let slot = slots.at[*t as usize];
            *first.entry(self.window.picked[*t as usize]).or_insert(slot) != slot
        })
    }

    /// Which way a stack grows. What only takes something off writes nothing there, and
    /// a stack starts empty, so its pointer does not get behind where it started.
    fn way(&self, claim: &Claim) -> i64 {
        let pointer = self.pointers[claim.pointer];
        let wrote: HashSet<u32> = claim.hits.iter().map(|hit| hit.0).collect();
        let mut taken = [0; 2];
        for (t, two) in (0..).zip(pointer.at.windows(2)) {
            if two[0] != two[1] && !wrote.contains(&t) {
                taken[usize::from(two[1] > two[0])] += 1;
            }
        }
        let popped = match taken {
            [down, up] if down >= FEWEST && down > 4 * up => 1,
            [down, up] if up >= FEWEST && up > 4 * down => -1,
            _ => 0,
        };
        let started = pointer
            .number
            .at(self.window.machine, 0)
            .map_or(0, |first| {
                let is = |fits: &dyn Fn(i64) -> bool| pointer.at.iter().all(|at| fits(*at));
                match (is(&|at| at >= first), is(&|at| at <= first)) {
                    (true, false) => 1,
                    (false, true) => -1,
                    _ => 0,
                }
            });
        match (started, popped) {
            (0, way) | (way, 0) => way,
            (a, b) if a == b => a,
            _ => 0,
        }
    }

    /// Whether the pointer of a stack moves with nearly all that is written there.
    fn is_pushed(&self, claim: &Claim) -> bool {
        let at = &self.pointers[claim.pointer].at;
        let moved = |hit: &&Hit| at[hit.0 as usize] != at[hit.0 as usize + 1];
        claim.field.is_none()
            && claim.hits.iter().filter(moved).count() * 10 >= claim.hits.len() * 9
            && self.is_steady(claim.pointer)
    }

    /// Whether the bytes of the instructions can be the numbers of the slots by chance.
    /// At each place of the program the number is the same each time, and mostly the
    /// slot too, so the places count and not the steps.
    fn is_chance(&self, region: &Region, hits: &[Hit]) -> bool {
        if region.is_stack() || self.reading.width >= 4 {
            return false;
        }
        let (machine, from) = (self.window.machine, self.window.from);
        let mut places: Map<i64, i64> = Map::default();
        for (t, _) in hits {
            let named = self.reading.op(machine, from + t);
            let named = named.and_then(|op| region.by_op.get(&op));
            if matches!(named, Some(Named::Field(..)))
                && let Some(place) = self.reading.at(machine, from + t)
                && let Some(slot) = region.slot(machine, self.reading, from + t)
            {
                places.insert(place, slot);
            }
        }
        let mut slots: Tally<i64> = Tally::default();
        for slot in places.values() {
            slots.add(*slot);
        }
        let all = places.len() as f64;
        let rates = slots.seen.iter().map(|(_, count)| {
            let count = f64::from(*count);
            count * (count / all).ln()
        });
        // Where the first of them is was worked out from one of the places.
        let one = slots
            .most()
            .map_or(0.0, |most| (f64::from(most.1) / all).ln());
        rates.sum::<f64>() - one > CHANCE.ln()
    }

    /// Whether a pointer moves as far each time the same handler runs, but for calls.
    /// The stack of the C code that parses something moves with its functions.
    fn is_steady(&self, pointer: usize) -> bool {
        let mut went: Map<i64, Tally<i64>> = Map::default();
        for (two, handler) in self.pointers[pointer]
            .at
            .windows(2)
            .zip(&self.window.picked)
        {
            went.entry(*handler).or_default().add(two[1] - two[0]);
        }
        let (mut same, mut all, mut ways) = (0, 0, HashSet::new());
        for went in went.values() {
            let count: u32 = went.seen.iter().map(|one| one.1).sum();
            if let Some((way, most)) = went.most().filter(|_| count > 2) {
                (same, all) = (same + most, all + count);
                ways.insert(way);
            }
        }
        same * 10 >= all * 8 && ways.len() >= 2
    }

    /// Finds for each operation what names its slot. An interpreter has short
    /// instructions for the first slots, whose operation is the slot, beside those
    /// that have the number behind them.
    fn name_by_op(&self, claim: &Claim, region: &mut Region, done: &HashSet<Hit>) {
        let (machine, from) = (self.window.machine, self.window.from);
        let room = 16 * claim.size;
        let mut writes: Map<i64, Vec<(u32, BTreeSet<i64>)>> = Map::default();
        let mut last = None;
        for (t, at) in &self.writes.all {
            if !(claim.from - room..claim.to + room).contains(at) || done.contains(&(*t, *at)) {
                continue;
            }
            let (Some(op), Some(pointer)) = (
                self.reading.op(machine, from + t),
                self.pointers[claim.pointer].at.get(*t as usize),
            ) else {
                continue;
            };
            let slot = (at - pointer - claim.add).div_euclid(claim.size) * claim.size + claim.add;
            let steps = writes.entry(op).or_default();
            if last != Some(*t) {
                steps.push((*t, BTreeSet::new()));
                last = Some(*t);
            }
            if let Some(step) = steps.last_mut() {
                step.1.insert(slot);
            }
        }
        // Where the slot 0 has to be for nearly all steps of an operation, when a
        // field names the slot.
        let adds = |steps: &[(u32, BTreeSet<i64>)], field: Option<usize>| {
            let slot = |t: u32| match field {
                Some(field) => self.fields[field].at[t as usize],
                None => Some(0),
            };
            let mut adds: Tally<i64> = Tally::default();
            for (t, places) in steps {
                let Some(slot) = slot(*t) else { continue };
                for place in places {
                    adds.add(place - claim.scale * slot);
                }
            }
            let kinds = steps
                .iter()
                .map(|step| slot(step.0))
                .collect::<HashSet<_>>()
                .len();
            adds.seen.retain(|(add, count)| {
                (add - claim.add).abs() <= NEAR && *count as usize * 10 >= steps.len() * 9
            });
            (adds.seen, kinds)
        };
        // The operation itself is no number of a slot. It only has some bits like it
        // when each of the first slots has an operation of its own.
        let short = self.reading.width == 1;
        let main = claim.field.map(|field| (field, claim.add));
        let main = main.filter(|(field, _)| !short || self.fields[*field].field.ahead > 0);
        let mut votes: Vec<((usize, i64), usize)> = Vec::new();
        if short {
            for steps in writes.values() {
                for (field, slots) in self.fields.iter().enumerate() {
                    if slots.field.ahead == 0 {
                        continue;
                    }
                    let (adds, kinds) = adds(steps, Some(field));
                    for (add, _) in adds.into_iter().filter(|_| kinds >= 2) {
                        match votes.iter_mut().find(|vote| vote.0 == (field, add)) {
                            Some(vote) => vote.1 += kinds,
                            None => votes.push(((field, add), kinds)),
                        }
                    }
                }
            }
            votes.sort_by_key(|(way, count)| (Some(*way) != main, std::cmp::Reverse(*count), *way));
        }
        let mut ways: Vec<(usize, i64)> = votes.iter().map(|vote| vote.0).collect();
        ways.extend(main.filter(|_| !short));
        for (op, steps) in &writes {
            let field = ways
                .iter()
                .find(|(field, add)| adds(steps, Some(*field)).0.iter().any(|one| one.0 == *add));
            let named = match field {
                Some((field, add)) => Some(Named::Field(self.fields[*field].field, *add)),
                None if short && steps.len() >= 2 => {
                    adds(steps, None).0.first().map(|one| Named::Fixed(one.0))
                }
                None => None,
            };
            region.by_op.extend(named.map(|named| (*op, named)));
        }
        match ways.first() {
            Some((field, add)) => {
                region.field = Some(self.fields[*field].field);
                region.add = *add;
            }
            // Slots without a number are counted from the first that was seen.
            None => {
                region.field = None;
                let fixed = |named: &Named| {
                    if let Named::Fixed(add) = named {
                        Some(*add)
                    } else {
                        None
                    }
                };
                region.add = region
                    .by_op
                    .values()
                    .filter_map(fixed)
                    .min()
                    .unwrap_or(claim.add);
            }
        }
    }
}

/// How often writes are each way from the slot 0, and in which slots: 64 bits, of
/// which each slot sets one.
enum Gaps {
    Near(Box<[(u32, u64); (2 * NEAR + 1) as usize]>),
    Far(Map<i64, (u32, u64)>),
}

impl Gaps {
    fn add(&mut self, gap: i64, slot: i64) {
        let one = match self {
            Self::Near(near) if gap.abs() <= NEAR => &mut near[(gap + NEAR) as usize],
            Self::Near(_) => return,
            Self::Far(far) => far.entry(gap).or_default(),
        };
        one.0 += 1;
        one.1 |= 1 << ((slot as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 58);
    }

    fn get(&self, gap: i64) -> u32 {
        match self {
            Self::Near(near) if gap.abs() <= NEAR => near[(gap + NEAR) as usize].0,
            Self::Near(_) => 0,
            Self::Far(far) => far.get(&gap).map_or(0, |one| one.0),
        }
    }

    /// The most frequent one that is seen in several slots. A word that is written
    /// all the time is as far from any slot 0 just as often as the same number says.
    fn most(&self, ways: usize) -> Vec<(i64, u32)> {
        let several = |one: &(i64, (u32, u64))| one.1.1.count_ones() >= 2;
        let more = |one: &(i64, u32)| (one.1, std::cmp::Reverse(one.0));
        let count = |(gap, one): (i64, (u32, u64))| (gap, one.0);
        match self {
            Self::Near(near) => {
                let all = near
                    .iter()
                    .enumerate()
                    .map(|(nth, one)| (nth as i64 - NEAR, *one));
                all.filter(several)
                    .map(count)
                    .max_by_key(more)
                    .into_iter()
                    .collect()
            }
            Self::Far(far) => {
                let all = far.iter().map(|(gap, one)| (*gap, *one)).filter(several);
                let mut all: Vec<(i64, u32)> = all.map(count).collect();
                all.sort_unstable_by_key(|one| std::cmp::Reverse(more(one)));
                all.truncate(ways);
                all
            }
        }
    }
}
