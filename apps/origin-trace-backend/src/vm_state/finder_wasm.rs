//! Finds the same in an interpreter compiled to WebAssembly.
//!
//! Nothing has a name there. There are locals, one memory of megabytes, and what the
//! dispatcher picked. A number that lands on a place of the memory whose bytes tell
//! which handler runs is the position. Where the machine writes is explained by
//! addresses: a pointer, and for registers a slot number from the instruction times
//! the size of a slot.
mod position;
mod regions;

use super::{
    finder::{Sure, Verdict, add_note, code::Cut, grouped},
    machine::{Cell, Event, Key, Machine, Part},
};
use regions::Regions;
pub use regions::{Named, Region};
use std::{
    collections::{BTreeMap, HashSet},
    sync::atomic::{AtomicBool, Ordering},
};

/// Steps of a window.
pub const STEPS: u32 = 4096;
/// Locals and globals that can be a number of the machine, those that changed most
/// often first.
const LOCALS: usize = 1024;
/// Words of a memory that can be a number of the machine, the busiest first.
const NUMBERS: usize = 64;
/// Locals and globals that are named when nothing says where the machine keeps its
/// values, those that changed most often first.
const NAMED: usize = 64;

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
    /// Locals and globals that changed and have no use that is known, and on how many
    /// steps each did.
    pub locals: Vec<(Cell, usize)>,
    /// The same with the words of the memory outside of all regions that change often.
    pub loose: Vec<Cell>,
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
    /// How many different ones ran.
    handlers: usize,
    /// Whether some numbers or some places of the program were not tried.
    left_out: bool,
    ended: &'a AtomicBool,
    /// The only one that is tried as the position, when it was chosen.
    chosen: Option<Cell>,
}

fn wide(shift: u8, width: u8) -> Cut {
    Cut { shift, width }
}

/// Looks at up to `most` steps from one on. `None` when nothing says what the
/// dispatcher picked, or the instance has no memory.
/// `position` is the cell someone who knows better says it is. What is found once
/// `ended` was set is not all there is.
pub fn find(
    machine: &Machine,
    (from, most): (u32, u32),
    position: Option<Cell>,
    ended: &AtomicBool,
) -> Option<WasmFound> {
    let memory = machine
        .roots()
        .iter()
        .copied()
        .find(|place| machine.place(*place).kind == Key::Memory)?;
    let steps = most.min(machine.steps() - from) as usize;
    let picked: Option<Vec<i64>> = (0..steps as u32).map(|t| machine.pick(from + t)).collect();
    let mut window = Window::new(machine, (from, steps), memory, picked?, position, ended);
    let mut found = window.find();
    if position.is_some() && found.reading.is_none() {
        found.note =
            "What stands where the value you chose points does not say which handler runs.".into();
    }
    if window.left_out {
        add_note(
            &mut found.note,
            "The memory is large or much in it changes, so not every number and not every start of a program was tried.",
        );
    }
    Some(found)
}

impl<'a> Window<'a> {
    fn new(
        machine: &'a Machine,
        (from, steps): (u32, usize),
        memory: u32,
        picked: Vec<i64>,
        chosen: Option<Cell>,
        ended: &'a AtomicBool,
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
        let (locals, left_out) = locals(machine, (from, steps), chosen);
        for place in locals {
            add(Number::Cell((place, Part::Itself)));
        }
        let mut busy: Vec<(u64, u32)> = count
            .into_iter()
            .filter(|(_, count)| *count as usize * 10 > steps)
            .collect();
        busy.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        let left_out = left_out || busy.len() > NUMBERS;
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
            handlers: picked.iter().collect::<HashSet<_>>().len(),
            picked,
            wrote,
            movers,
            left_out,
            ended,
            chosen,
        }
    }

    fn is_ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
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
            locals: Vec::new(),
            loose: Vec::new(),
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
            found.note = "It hardly ever returns to a place it has read, and what says where it writes was not found. That is how a parser or a decoder works, and a program without loops looks the same.".into();
            found.weight = 0.0;
            found.told = 0;
            return found;
        }
        if reading.regions.is_empty() {
            found.verdict = Verdict::Vm(Sure::Unsure);
            found.note = "What says where it writes in the memory was not found. It can keep its values in locals, or be a parser that reads its text more than once.".into();
            found.weight /= 10.0;
        }
        let mut loose = self.without_use(mover, &reading);
        found.loose = loose.iter().map(|one| one.0).collect();
        loose.retain(|(cell, _)| cell.0 != self.memory);
        found.locals = loose;
        let more = found.locals.len().saturating_sub(NAMED);
        found.locals.truncate(NAMED);
        if more > 0 {
            let more = format!(
                "{} more of its locals and globals changed than are listed here.",
                grouped(more)
            );
            add_note(&mut found.note, &more);
        }
        for region in &reading.regions {
            self.leave_out(region.pointer);
        }
        found.written = self.wrote.iter().map(Vec::len).sum();
        found.reading = Some(reading);
        found
    }
}

impl Window<'_> {
    /// The locals, the globals and the busy words of the memory that changed, but for
    /// the position, the pointers, the slots and the numbers a sealed program is worked
    /// out to, with the number of steps they did on.
    fn without_use(&self, position: usize, reading: &WasmReading) -> Vec<(Cell, usize)> {
        let is_known = |number: Number| {
            let mut pointers = reading.regions.iter().map(|region| region.pointer);
            let mut scratch = reading.scratch.iter().map(|cell| Number::Cell(*cell));
            pointers.any(|one| one == number) || scratch.any(|one| one == number)
        };
        let is_slot = |cell: Cell| {
            let mut regions = reading.regions.iter();
            matches!(cell.1, Part::Item(word) if cell.0 == self.memory
                && regions.any(|region| (region.from..region.to).contains(&(word as i64 * 4))))
        };
        let movers = self.movers.iter().enumerate();
        let movers =
            movers.filter(|(nth, one)| *nth != position && one.kinds > 1 && !is_known(one.number));
        let mut out: Vec<(Cell, usize)> = movers
            .filter_map(|(_, one)| match one.number {
                Number::Cell(cell) if !is_slot(cell) => {
                    let changed = one.at.windows(2).filter(|two| two[0] != two[1]).count();
                    Some((cell, changed))
                }
                _ => None,
            })
            .collect();
        out.sort_by_key(|(cell, count)| (std::cmp::Reverse(*count), cell.0));
        out
    }
}

/// The locals and the globals that can be a number of the machine, and whether there
/// are more of them.
fn locals(
    machine: &Machine,
    (from, steps): (u32, usize),
    chosen: Option<Cell>,
) -> (Vec<u32>, bool) {
    let is_one = |place: &&u32| matches!(machine.place(**place).kind, Key::Local | Key::Global);
    let mut all: Vec<u32> = machine.roots().iter().filter(is_one).copied().collect();
    let left_out = all.len() > LOCALS;
    if left_out {
        let to = from + steps as u32 - 1;
        let wrote = |place: u32| machine.writes((place, Part::Itself), from + 1, to).count();
        let is_chosen = |place: u32| chosen.is_some_and(|cell| cell.0 == place);
        let first = |place: &u32| (!is_chosen(*place), std::cmp::Reverse(wrote(*place)));
        all.sort_by_cached_key(first);
        all.truncate(LOCALS);
        all.sort_unstable();
    }
    (all, left_out)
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
