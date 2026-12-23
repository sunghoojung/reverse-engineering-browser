//! Finds the same in an interpreter compiled to WebAssembly.
//!
//! Nothing has a name there. There are locals, one memory of megabytes, and what the
//! dispatcher picked. A number that lands on a place of the memory whose bytes tell
//! which handler runs is the position. Where the machine writes is explained by
//! addresses: a pointer, and for registers a slot number from the instruction times
//! the size of a slot.
mod regions;

use super::{
    finder::{Sure, Verdict, code::Cut, grouped, tally::Tally, window::Map},
    machine::{Cell, Event, Key, Machine, Part},
};
use regions::Regions;
pub use regions::{Named, Region};
use std::collections::{BTreeMap, HashSet};

/// Steps of a window.
pub const STEPS: u32 = 4096;
/// Words of a memory that can be a number of the machine, the busiest first.
const NUMBERS: usize = 64;

/// A number at each step: a local, a global, a word of the memory, or nothing but a
/// fixed address.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Number {
    Cell(Cell),
    Fixed,
}

impl Number {
    pub fn at(self, machine: &Machine, step: u32) -> Option<i64> {
        match self {
            Self::Fixed => Some(0),
            Self::Cell(cell) => machine
                .at(cell, step)
                .as_whole()
                .map(|number| number & 0xffff_ffff),
        }
    }
}

/// Bits of a number of the instruction.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Field {
    /// Numbers behind the first.
    pub ahead: u8,
    /// Bytes it is read from, the lowest first.
    pub width: u8,
    pub cut: Cut,
    /// Where the handler leaves it, when the program itself cannot be read.
    pub left: Option<Cell>,
}

impl Field {
    pub fn new(ahead: u8, width: u8, cut: Cut) -> Self {
        Self {
            ahead,
            width,
            cut,
            left: None,
        }
    }

    /// A whole number behind the first.
    pub fn whole(ahead: u8, width: u8) -> Self {
        Self::new(ahead, width, Cut::WHOLE)
    }

    /// What a handler has worked out by the end of its step.
    pub fn left(cell: Cell) -> Self {
        Self {
            left: Some(cell),
            ..Self::whole(0, 4)
        }
    }
}

/// How a dispatcher reads its program.
pub struct WasmReading {
    pub memory: u32,
    pub position: Cell,
    /// Address of the place 0, and bytes from one place to the next.
    pub base: i64,
    pub scale: i64,
    /// Bytes of one number of the program.
    pub width: u8,
    /// Numbers from where the position points to the operation.
    pub off: i64,
    pub view: Cut,
    pub places: usize,
    pub kinds: usize,
    pub hits: usize,
    pub seen: usize,
    /// The bytes there do not tell the handler, so the program is not in the clear.
    pub sealed: bool,
    /// Of a sealed program, the numbers its handlers work with.
    pub scratch: Vec<Cell>,
    pub regions: Vec<Region>,
}

impl WasmReading {
    /// The address of the instruction of a step.
    pub fn at(&self, machine: &Machine, step: u32) -> Option<i64> {
        let place = Number::Cell(self.position).at(machine, step)?;
        Some(self.address(place))
    }

    /// The address of the instruction when the position holds this.
    pub fn address(&self, place: i64) -> i64 {
        self.base + place * self.scale + self.off * i64::from(self.width)
    }

    pub fn number(&self, machine: &Machine, step: u32, ahead: i64, width: u8) -> Option<u64> {
        let at = self.at(machine, step)? + ahead * i64::from(self.width);
        machine.bytes(self.memory, u64::try_from(at).ok()?, width.into(), step)
    }

    /// The operation of a step. Of a sealed program, what the dispatcher picked.
    pub fn op(&self, machine: &Machine, step: u32) -> Option<i64> {
        if self.sealed {
            return machine.pick(step);
        }
        Some(
            self.view
                .of(self.number(machine, step, 0, self.width)? as i64),
        )
    }

    pub fn field(&self, machine: &Machine, step: u32, field: Field) -> Option<i64> {
        if let Some(cell) = field.left {
            return Number::Cell(cell).at(machine, step + 1);
        }
        let number = self.number(machine, step, field.ahead.into(), field.width)?;
        Some(field.cut.of(number as i64))
    }
}

pub struct WasmFound {
    pub from: u32,
    pub steps: u32,
    pub verdict: Verdict,
    pub note: String,
    pub reading: Option<WasmReading>,
    /// Words of the memory that were written where a region says, and all that were,
    /// but for the position and the pointers.
    pub told: usize,
    pub written: usize,
    pub weight: f64,
}

struct Mover {
    number: Number,
    at: Vec<i64>,
    kinds: usize,
}

struct Window<'a> {
    machine: &'a Machine,
    from: u32,
    steps: usize,
    memory: u32,
    size: i64,
    picked: Vec<i64>,
    /// Addresses of the words each step wrote, by the step before.
    wrote: Vec<Vec<i64>>,
    movers: Vec<Mover>,
    /// The only one that is tried as the position, when it was chosen.
    chosen: Option<Cell>,
}

fn wide(shift: u8, width: u8) -> Cut {
    Cut { shift, width }
}

/// Looks at up to `most` steps from one on. `None` when nothing says what the
/// dispatcher picked, or the instance has no memory.
/// `position` is the cell someone who knows better says it is.
pub fn find(machine: &Machine, from: u32, most: u32, position: Option<Cell>) -> Option<WasmFound> {
    let memory = machine
        .roots()
        .iter()
        .copied()
        .find(|place| machine.place(*place).kind == Key::Memory)?;
    let steps = most.min(machine.steps() - from) as usize;
    let picked: Option<Vec<i64>> = (0..steps as u32).map(|t| machine.pick(from + t)).collect();
    let mut window = Window::new(machine, from, steps, memory, picked?, position);
    let mut found = window.find();
    if position.is_some() && found.reading.is_none() {
        found.note =
            "What stands where the value you chose points does not say which handler runs.".into();
    }
    Some(found)
}

impl<'a> Window<'a> {
    fn new(
        machine: &'a Machine,
        from: u32,
        steps: usize,
        memory: u32,
        picked: Vec<i64>,
        chosen: Option<Cell>,
    ) -> Self {
        let size = machine.length(memory, from) as i64;
        let mut wrote = vec![Vec::new(); steps - 1];
        let mut count: BTreeMap<u64, u32> = BTreeMap::new();
        for (t, wrote) in wrote.iter_mut().enumerate() {
            for event in machine.events(from + t as u32 + 1) {
                match machine.event(event) {
                    Event::One((place, Part::Item(word)), _) if place == memory => {
                        wrote.push(word as i64 * 4);
                        *count.entry(word).or_default() += 1;
                    }
                    _ => {}
                }
            }
        }
        let mut movers = Vec::new();
        let mut add = |number: Number| {
            let at: Option<Vec<i64>> = (0..steps as u32)
                .map(|t| number.at(machine, from + t))
                .collect();
            if let Some(at) = at {
                let kinds = at.iter().collect::<HashSet<_>>().len();
                movers.push(Mover { number, at, kinds });
            }
        };
        for place in machine.roots() {
            if matches!(machine.place(*place).kind, Key::Local | Key::Global) {
                add(Number::Cell((*place, Part::Itself)));
            }
        }
        let mut busy: Vec<(u64, u32)> = count
            .into_iter()
            .filter(|(_, count)| *count as usize * 10 > steps)
            .collect();
        busy.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        let mut words: Vec<Cell> = busy
            .into_iter()
            .take(NUMBERS)
            .map(|(word, _)| (memory, Part::Item(word)))
            .collect();
        words.extend(chosen.filter(|cell| cell.0 == memory && !words.contains(cell)));
        for cell in words {
            add(Number::Cell(cell));
        }
        Self {
            machine,
            from,
            steps,
            memory,
            size,
            picked,
            wrote,
            movers,
            chosen,
        }
    }

    /// The numbers that can be the position, which stands at so many places.
    fn positions(&self, places: usize) -> impl Iterator<Item = (usize, &Mover)> {
        self.movers.iter().enumerate().filter(move |(_, one)| {
            one.kinds >= places
                && self
                    .chosen
                    .is_none_or(|cell| one.number == Number::Cell(cell))
        })
    }

    fn read(&self, at: i64, width: u8, t: usize) -> Option<i64> {
        let at = u64::try_from(at).ok()?;
        let number = self
            .machine
            .bytes(self.memory, at, width.into(), self.from + t as u32)?;
        Some(number as i64)
    }

    /// Whether what stands where a number lands tells the handler, checked between
    /// different places.
    fn try_program(
        &self,
        mover: usize,
        base: i64,
        scale: i64,
        width: u8,
        off: i64,
    ) -> Option<(f64, WasmReading)> {
        let one = &self.movers[mover];
        let mut places: Map<i64, (Option<i64>, i64, bool)> = Map::default();
        for (t, place) in one.at.iter().enumerate() {
            let entry = places.entry(*place).or_insert_with(|| {
                let at = base + place * scale + off * i64::from(width);
                (self.read(at, width, t), self.picked[t], true)
            });
            entry.2 &= entry.1 == self.picked[t];
        }
        let good: Vec<(i64, i64)> = places
            .values()
            .filter_map(|(number, handler, same)| Some((number.filter(|_| *same)?, *handler)))
            .collect();
        if good.len() < 8 || good.len() * 10 < places.len() * 9 {
            return None;
        }
        let handlers = self.picked.iter().collect::<HashSet<_>>().len();
        let usual = good.iter().map(|one| one.1).collect::<Tally<_>>().most()?.1;
        let guess = f64::from(usual) / good.len() as f64;
        const CUTS: [(u8, u8); 10] = [
            (0, 32),
            (0, 8),
            (0, 7),
            (0, 6),
            (0, 5),
            (8, 8),
            (16, 8),
            (24, 8),
            (26, 6),
            (25, 7),
        ];
        let mut best: Option<(f64, WasmReading)> = None;
        for (shift, bits) in CUTS {
            let view = if (shift, bits) == (0, 32) {
                Cut::WHOLE
            } else {
                wide(shift, bits)
            };
            if !view.is_whole() && shift + bits > width * 8 {
                continue;
            }
            let mut groups: Map<i64, Tally<i64>> = Map::default();
            for (number, handler) in &good {
                groups.entry(view.of(*number)).or_default().add(*handler);
            }
            let (mut hits, mut seen) = (0, 0);
            for group in groups.values() {
                let all: u32 = group.seen.iter().map(|one| one.1).sum();
                if all > 1 {
                    seen += all as usize;
                    let most = group.most().map_or(0, |one| one.1);
                    hits += if most > 1 { most as usize } else { 0 };
                }
            }
            let rate = hits as f64 / seen.max(1) as f64;
            if seen < 6 || rate < 0.9 || rate < guess + 0.2 {
                continue;
            }
            let apart = groups.len() as f64 / handlers as f64;
            let score = rate * (seen as f64 / good.len() as f64 + 0.1).min(1.0) * apart.min(1.0);
            if best.as_ref().is_none_or(|best| score > best.0 + 1e-9) {
                let Number::Cell(position) = one.number else {
                    return None;
                };
                let reading = WasmReading {
                    memory: self.memory,
                    position,
                    base,
                    scale,
                    width,
                    off,
                    view,
                    places: places.len(),
                    kinds: groups.len(),
                    hits,
                    seen,
                    sealed: false,
                    scratch: Vec::new(),
                    regions: Vec::new(),
                };
                best = Some((score, reading));
            }
        }
        best
    }

    fn position(&self) -> Option<(usize, f64, WasmReading)> {
        type Best = Option<(usize, f64, WasmReading)>;
        let mut best: Best = None;
        let better = |best: &mut Best, mover: usize, found: Option<(f64, WasmReading)>| {
            if let Some((score, reading)) = found
                && best.as_ref().is_none_or(|best| score > best.1 + 1e-9)
            {
                *best = Some((mover, score, reading));
            }
        };
        for (nth, one) in self.positions(8) {
            let (low, high) = bounds(&one.at);
            if low <= 64 || high >= self.size {
                continue;
            }
            // Instructions lie as far apart as they are long, or a multiple of it.
            let apart = one.at.iter().fold(0, |apart, at| common(apart, at - low));
            for width in [4u8, 2, 1] {
                if apart % i64::from(width) == 0 {
                    for off in -2..=1 {
                        better(&mut best, nth, self.try_program(nth, 0, 1, width, off));
                    }
                }
            }
        }
        if best.is_none() && self.size <= 1 << 20 {
            // The position can be a number of instructions from an unknown start.
            let starts = Starts::new(
                (0..self.size as u64 / 4)
                    .flat_map(|word| {
                        let value = self.machine.at((self.memory, Part::Item(word)), self.from);
                        (value.bits() as u32).to_le_bytes()
                    })
                    .collect(),
            );
            for (nth, one) in self.positions(8) {
                let (_, high) = bounds(&one.at);
                let on = one
                    .at
                    .windows(2)
                    .filter(|two| (1..=16).contains(&(two[1] - two[0])))
                    .count();
                if high > 1 << 16 || on * 10 < self.steps * 3 {
                    continue;
                }
                let places = self.places(nth);
                for width in [4u8, 2, 1] {
                    let bytes = i64::from(width);
                    for base in (0..self.size - high * bytes).step_by(width.into()) {
                        if starts.can_be(&places, base, width) {
                            better(&mut best, nth, self.try_program(nth, base, bytes, width, 0));
                        }
                    }
                }
            }
        }
        best
    }

    fn places(&self, mover: usize) -> Places {
        let mut first: Map<i64, i64> = Map::default();
        let mut places = Places::default();
        for (place, handler) in self.movers[mover].at.iter().zip(&self.picked) {
            match first.get(handler) {
                None if places.apart.len() < 8 => {
                    first.insert(*handler, *place);
                    places.apart.push(*place);
                }
                Some(other) if other != place && places.alike.len() < 8 => {
                    let two = (*other, *place);
                    if !places.alike.contains(&two) {
                        places.alike.push(two);
                    }
                }
                _ => {}
            }
        }
        places
    }

    /// A number that always runs the same handler at the same place, although the
    /// bytes there do not say which.
    fn sealed(&self) -> Option<(usize, usize, WasmReading)> {
        let mut best: Option<(usize, usize, usize, usize)> = None;
        for (nth, one) in self.positions(24) {
            let mut runs: Map<i64, i64> = Map::default();
            let (mut bad, mut again, mut small, mut back) = (0, 0, 0, 0);
            for (t, place) in one.at.iter().enumerate() {
                match runs.get(place) {
                    Some(handler) => {
                        again += 1;
                        bad += usize::from(*handler != self.picked[t]);
                    }
                    None => {
                        runs.insert(*place, self.picked[t]);
                    }
                }
                if t > 0 {
                    let went = place - one.at[t - 1];
                    small += usize::from((1..=32).contains(&went));
                    back += usize::from(went < 0);
                }
            }
            let fits = again * 10 >= self.steps * 3
                && bad * 50 <= again
                && small * 10 >= self.steps * 6
                && back > 0;
            if fits && best.is_none_or(|best| small > best.1) {
                best = Some((nth, small, again, runs.len()));
            }
        }
        let (nth, _, again, places) = best?;
        let Number::Cell(position) = self.movers[nth].number else {
            return None;
        };
        let kinds = self.picked.iter().collect::<HashSet<_>>().len();
        let reading = WasmReading {
            memory: self.memory,
            position,
            base: 0,
            scale: 1,
            width: 1,
            off: 0,
            view: Cut::WHOLE,
            places,
            kinds,
            hits: again,
            seen: again,
            sealed: true,
            scratch: self
                .movers
                .iter()
                .enumerate()
                .filter_map(|(other, one)| match one.number {
                    Number::Cell(cell) if other != nth => Some(cell),
                    _ => None,
                })
                .collect(),
            regions: Vec::new(),
        };
        Some((nth, again, reading))
    }

    /// Writes of the position and of a pointer need no other explanation.
    fn leave_out(&mut self, number: Number) {
        if let Number::Cell((_, Part::Item(word))) = number {
            for wrote in &mut self.wrote {
                wrote.retain(|at| *at != word as i64 * 4);
            }
        }
    }

    fn find(&mut self) -> WasmFound {
        let mut found = WasmFound {
            from: self.from,
            steps: self.steps as u32,
            verdict: Verdict::No,
            note: "No number lands on places of the memory that say which handler runs.".into(),
            reading: None,
            told: 0,
            written: 0,
            weight: 0.0,
        };
        let (mover, mut reading) = if let Some((mover, score, reading)) = self.position() {
            found.verdict = Verdict::Vm(Sure::Strong);
            found.note = String::new();
            found.weight = score * reading.seen as f64;
            (mover, reading)
        } else if let Some((mover, again, reading)) = self.sealed() {
            found.verdict = Verdict::Vm(Sure::Likely);
            found.note = format!(
                "The bytes of the program do not say which handler runs, so it is probably decrypted as it runs. The same place ran the same handler {} times.",
                grouped(again)
            );
            found.weight = again as f64 / 100.0;
            (mover, reading)
        } else {
            return found;
        };
        self.leave_out(Number::Cell(reading.position));
        let fixed = Mover {
            number: Number::Fixed,
            at: vec![0; self.steps],
            kinds: 1,
        };
        (reading.regions, found.told) = Regions::new(self, &fixed, mover, &reading).find();
        let mut seen = HashSet::new();
        let steps = self.movers[mover].at.windows(2);
        let again = steps
            .filter(|two| two[0] != two[1] && !seen.insert(two[0]))
            .count();
        let named = reading
            .regions
            .iter()
            .any(|one| !one.is_stack() && one.sure == Sure::Strong);
        if again * 50 < self.steps && !named {
            found.verdict = Verdict::No;
            found.note = "It hardly ever returns to a place it has read, and nothing it writes is named by what it reads. That is how a parser or a decoder works, not a program with loops.".into();
            found.weight = 0.0;
            found.told = 0;
            return found;
        }
        if reading.regions.is_empty() {
            found.verdict = Verdict::Vm(Sure::Unsure);
            found.note = "Nothing it writes to the memory is named by what it reads. It can keep its values in locals, or be a parser that reads its text more than once.".into();
            found.weight /= 10.0;
        }
        for region in &reading.regions {
            self.leave_out(region.pointer);
        }
        found.written = self.wrote.iter().map(Vec::len).sum();
        found.reading = Some(reading);
        found
    }
}

/// Which parts of an instruction can be the number of a slot.
fn fields(reading: &WasmReading) -> Vec<Field> {
    if reading.sealed {
        return reading
            .scratch
            .iter()
            .map(|cell| Field::left(*cell))
            .collect();
    }
    let mut out = Vec::new();
    let whole = Field::whole;
    if reading.width == 4 {
        let first = if reading.view.is_whole() {
            0
        } else {
            reading.view.shift + reading.view.width.min(8)
        };
        for bits in [8u8, 5, 6, 7, 9, 12, 16] {
            for shift in first..=32 - bits {
                out.push(Field::new(0, 4, wide(shift, bits)));
            }
        }
    }
    if reading.width < 4 || reading.view.is_whole() {
        out.extend((1..=3).map(|ahead| whole(ahead, reading.width)));
    }
    if reading.width == 1 {
        // Two bytes of a program of bytes, and the operation itself where each
        // slot has an operation of its own.
        out.extend((1..=3).map(|ahead| whole(ahead, 2)));
        out.extend([2u8, 3].map(|bits| Field::new(0, 1, wide(0, bits))));
    }
    out
}

/// Places of a number that ran different handlers, and pairs that ran the same.
#[derive(Default)]
struct Places {
    apart: Vec<i64>,
    alike: Vec<(i64, i64)>,
}

/// The memory as the window starts, to look for the start of a program in.
struct Starts(Vec<u8>);

impl Starts {
    fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    fn read(&self, at: i64, width: u8) -> Option<u32> {
        let mut number = [0; 4];
        let bytes = self.0.get(at as usize..at as usize + usize::from(width))?;
        number[..usize::from(width)].copy_from_slice(bytes);
        Some(u32::from_le_bytes(number))
    }

    /// A quick no: places that ran different handlers hold different numbers, and
    /// those that ran the same one have most often some bits in common.
    fn can_be(&self, places: &Places, base: i64, width: u8) -> bool {
        let number = |place: i64| self.read(base + place * i64::from(width), width);
        let mut seen = [0u32; 8];
        for (nth, place) in places.apart.iter().enumerate() {
            let Some(number) = number(*place) else {
                return false;
            };
            if seen[..nth].contains(&number) {
                return false;
            }
            seen[nth] = number;
        }
        let differ = |(a, b): &(i64, i64)| Some(number(*a)? ^ number(*b)?);
        let differ: Vec<u32> = places.alike.iter().filter_map(differ).collect();
        [0x1f, 0x1f << 8, 0x1f << 16, 0x1f << 26]
            .iter()
            .any(|bits| {
                differ.iter().filter(|differ| *differ & bits == 0).count() * 4 >= differ.len() * 3
            })
    }
}

pub fn field_words(field: Field) -> String {
    if field.left.is_some() {
        return "a number the handler works out".into();
    }
    let number = match (field.ahead, field.width) {
        (0, _) => "the instruction".into(),
        (ahead, 1) => format!("byte {ahead} of the instruction"),
        (ahead, 2) => format!("the two bytes from byte {ahead} of the instruction on"),
        (ahead, _) => format!("operand {ahead}"),
    };
    if field.cut.is_whole() {
        number
    } else {
        format!("{} of {number}", field.cut.words())
    }
}

fn bounds(at: &[i64]) -> (i64, i64) {
    at.iter().fold((i64::MAX, i64::MIN), |(low, high), at| {
        (low.min(*at), high.max(*at))
    })
}

fn common(a: i64, b: i64) -> i64 {
    if b == 0 { a } else { common(b, a % b) }
}
