//! The same for a machine compiled to WebAssembly.
//!
//! There a value is some bytes of the memory, and nothing says of what kind. So
//! each rule is tried on them as a whole number and as a floating one.
mod search;
mod words;

use super::{
    Told,
    operator::{OPERATORS, Operator, SINGLES, Single},
};
use crate::vm_state::{
    finder::{Sure, What, code::Cut, window::Map},
    finder_wasm::{Field, Named, Number, Region, WasmFound, WasmReading},
    machine::{Cell, Event, Key, Machine, Part},
    spread::some_of,
};
use std::collections::{HashMap, HashSet};

/// Runs of one instruction a rule is tried on.
const RUNS: usize = 60;
/// Pointers that can be the start of a table or of a frame.
const POINTERS: usize = 24;
/// Slots before and behind a pointer that an operation of their own can read.
const FIXED: i64 = 12;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Source {
    /// The slot of a region that a field names.
    Slot(usize, Field),
    Number(Field),
    /// Counted from the middle, or with a sign.
    Biased(Field),
    Signed(Field),
    /// An item of a table that a pointer points at: its number among the pointers,
    /// and the bytes of an item.
    Table(usize, i64, Field),
    /// Always the same slot, so many bytes from a pointer.
    Fixed(usize, i64, i64),
    /// The top of a stack, or the slot below it.
    Stack(usize, i64),
    /// The slot of a region that the instruction writes to.
    Own(usize),
    /// The same number each time.
    Always(u64),
}

impl Source {
    /// The plainest first.
    fn order(self) -> u8 {
        match self {
            Self::Number(_) | Self::Biased(_) | Self::Signed(_) => 0,
            Self::Slot(..) | Self::Stack(..) | Self::Own(_) => 1,
            Self::Fixed(..) => 2,
            Self::Table(..) => 3,
            Self::Always(_) => 4,
        }
    }

    fn is_number(self) -> bool {
        matches!(
            self,
            Self::Number(_) | Self::Biased(_) | Self::Signed(_) | Self::Always(_)
        )
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Rule {
    One(Source),
    Turned(Single, Source),
    Two(Source, Operator, Source),
}

/// What an instruction that cannot be read takes each time.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Hidden {
    Value(u64),
    /// The slot of a region at an address.
    Slot(usize, i64),
    /// What a source held, and a number it does not show.
    With(Source, Operator, u32),
}

/// What one instruction does.
#[derive(Debug)]
struct Meaning {
    target: Option<usize>,
    rule: Option<Rule>,
    /// What it takes at each place of the program, where no rule was found.
    hidden: Map<i64, Hidden>,
    checks: usize,
    usual: Option<i64>,
    jumps: bool,
    condition: Option<(Rule, bool)>,
}

pub struct WasmMeanings {
    pointers: Vec<Number>,
    ops: HashMap<i64, Meaning>,
    boxed: u32,
}

#[derive(Clone, Copy)]
struct Reader<'a> {
    machine: &'a Machine,
    reading: &'a WasmReading,
    pointers: &'a [Number],
    /// What the upper half of a floating number is stored less by, so that it cannot
    /// be taken for the kind of another value.
    boxed: u32,
}

/// Some bytes of the memory, and how many: 4 or 8.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Raw(u64, u8);

impl WasmMeanings {
    /// Learns what each operation does. Slots that only show by being read, such as
    /// the variables of a stack machine, are added to the regions.
    pub fn new(machine: &Machine, found: &mut WasmFound) -> Option<Self> {
        let mut reading = found.reading.take()?;
        let mut runs: Vec<(i64, Vec<u32>)> = Vec::new();
        let mut index: Map<i64, usize> = Map::default();
        for step in 0..machine.steps() - 1 {
            let Some(op) = reading.op(machine, step) else {
                continue;
            };
            let nth = *index.entry(op).or_insert(runs.len());
            if nth == runs.len() {
                runs.push((op, Vec::new()));
            }
            runs[nth].1.push(step);
        }
        let mut pointers: Vec<Number> = Vec::new();
        for number in reading
            .regions
            .iter()
            .map(|region| region.pointer)
            .chain(still_pointers(machine, found, &reading))
        {
            if !pointers.contains(&number) {
                pointers.push(number);
            }
        }
        let reader = Reader {
            machine,
            reading: &reading,
            pointers: &pointers,
            boxed: 0,
        };
        let mut ops = reader.learn(&runs);
        let more = reader.variables(&runs, &ops);
        let boxed = reader.find_box(&runs, &ops);
        if boxed != 0 || !more.is_empty() {
            reading.regions.extend(more);
            let reader = Reader {
                machine,
                reading: &reading,
                pointers: &pointers,
                boxed,
            };
            ops = reader.learn(&runs);
        }
        found.reading = Some(reading);
        let ops = runs
            .iter()
            .zip(ops)
            .map(|((op, _), meaning)| (*op, meaning))
            .collect();
        Some(Self {
            pointers,
            ops,
            boxed,
        })
    }

    /// What a slot at an address holds.
    pub fn shown(
        &self,
        machine: &Machine,
        reading: &WasmReading,
        at: i64,
        size: i64,
        step: u32,
    ) -> String {
        let reader = Reader {
            machine,
            reading,
            pointers: &self.pointers,
            boxed: self.boxed,
        };
        reader
            .raw(at, size, step)
            .map_or_else(|| "nothing".into(), |raw| reader.raw_words(raw))
    }

    /// What the instruction at a step did. The last step's effect is not known.
    pub fn at(&self, machine: &Machine, reading: &WasmReading, step: u32) -> Told {
        let mut told = Told::default();
        if step + 1 >= machine.steps() {
            return told;
        }
        let reader = Reader {
            machine,
            reading,
            pointers: &self.pointers,
            boxed: self.boxed,
        };
        let Some(meaning) = reading.op(machine, step).and_then(|op| self.ops.get(&op)) else {
            return told;
        };
        if let Some(region) = meaning.target
            && let Some(at) = reading.regions[region].slot(machine, reading, step)
        {
            told.left = Some(reader.slot_words(region, at, step, step + 1));
            told.writes = reader.cell(at);
            if let Some(rule) = meaning.rule
                && let Some(goal) = reader.raw(at, reading.regions[region].size, step + 1)
                && reader.gives(rule, step, goal)
            {
                told.right = Some(reader.words(rule, step));
                told.reads = reader.reads(rule, step);
                told.checks = meaning.checks;
            }
            if let Some(hidden) = reading
                .at(machine, step)
                .and_then(|at| meaning.hidden.get(&at))
            {
                told.checks = meaning.checks;
                told.right = Some(match hidden {
                    Hidden::Value(value) => reader.raw_words(Raw(
                        *value,
                        if reading.regions[region].size >= 8 {
                            8
                        } else {
                            4
                        },
                    )),
                    Hidden::With(source, operator, number) => {
                        told.reads.extend(reader.reads(Rule::One(*source), step));
                        let source = reader.source_words(*source, step);
                        format!("{source} {} {}", operator.word(), *number as i32)
                    }
                    Hidden::Slot(region, at) => {
                        told.reads.extend(reader.cell(*at));
                        reader.slot_words(*region, *at, step, step)
                    }
                });
            }
        }
        let place = |step| Number::Cell(reading.position).at(machine, step);
        if let (Some(from), Some(to)) = (place(step), place(step + 1)) {
            let went = to - from;
            let usual = meaning.usual.is_none_or(|usual| went == usual);
            let away = if meaning.condition.is_some() {
                !usual
            } else if told.left.is_some() {
                went <= 0
            } else {
                !(1..=12).contains(&went) || !usual || meaning.jumps
            };
            if away {
                told.jump = reading.at(machine, step + 1);
            }
            if let Some((rule, when)) = meaning.condition {
                let words = reader.words(rule, step);
                told.condition = Some(match (when, rule) {
                    (true, _) => words,
                    (false, Rule::One(_)) => format!("not {words}"),
                    (false, _) => format!("not ({words})"),
                });
                told.reads.extend(reader.reads(rule, step));
            }
        }
        told
    }
}

/// Locals, globals and pointers in the memory that seldom change.
fn still_pointers(machine: &Machine, found: &WasmFound, reading: &WasmReading) -> Vec<Number> {
    let size = machine.length(reading.memory, found.from) as i64;
    let end = found.from + found.steps;
    let mut out: Vec<(usize, Number)> = Vec::new();
    let mut known = HashSet::new();
    for place in machine.roots() {
        if !matches!(machine.place(*place).kind, Key::Local | Key::Global) {
            continue;
        }
        let number = Number::Cell((*place, Part::Itself));
        let at: Option<Vec<i64>> = (found.from..end)
            .map(|step| number.at(machine, step))
            .collect();
        let Some(at) = at else { continue };
        let changes = at.windows(2).filter(|two| two[0] != two[1]).count();
        let points = at.iter().all(|at| *at == 0 || *at >= 1024 && *at < size)
            && at.iter().any(|at| *at > 0);
        if points && changes * 10 < at.len() && known.insert(at) {
            out.push((changes, number));
        }
    }
    out.sort_by_key(|(changes, _)| *changes);
    out.truncate(POINTERS);
    out.into_iter().map(|one| one.1).collect()
}

impl Reader<'_> {
    fn region(&self, nth: usize) -> &Region {
        &self.reading.regions[nth]
    }

    fn went(&self, step: u32) -> Option<i64> {
        let position = Number::Cell(self.reading.position);
        Some(position.at(self.machine, step + 1)? - position.at(self.machine, step)?)
    }

    fn learn(&self, runs: &[(i64, Vec<u32>)]) -> Vec<Meaning> {
        // First what only moves a value, which shows where the tables are.
        let mut tables: Vec<(usize, i64)> = Vec::new();
        let mut ops: Vec<(Meaning, Vec<u32>)> = Vec::new();
        for (_, all) in runs {
            let some = some_of(all, RUNS);
            let went: Vec<i64> = all.iter().filter_map(|step| self.went(*step)).collect();
            let target = self.find_target(&some);
            let rule = target.and_then(|region| self.find_one(region, &some));
            if let Some((Rule::One(Source::Table(pointer, size, _)), _)) = rule
                && !tables.contains(&(pointer, size))
            {
                tables.push((pointer, size));
            }
            let usual = went
                .iter()
                .copied()
                .filter(|went| (1..=12).contains(went))
                .min();
            let leaps = went.iter().collect::<HashSet<_>>().len() > 1;
            let meaning = Meaning {
                target,
                rule: rule.map(|rule| rule.0),
                hidden: Map::default(),
                checks: rule.map_or(0, |rule| rule.1),
                usual,
                jumps: target.is_none() && leaps,
                condition: None,
            };
            ops.push((meaning, some));
        }
        for ((meaning, some), (_, all)) in ops.iter_mut().zip(runs) {
            if meaning.rule.is_none()
                && let Some(region) = meaning.target
                && let Some((rule, checks)) = self.find_two(region, some, &tables)
            {
                (meaning.rule, meaning.checks) = (Some(rule), checks);
            }
            if meaning.rule.is_none()
                && let Some(region) = meaning.target
            {
                (meaning.hidden, meaning.checks) = self.find_hidden(region, all);
            }
            if meaning.target.is_none() || meaning.rule.is_some() {
                let both = meaning.usual.and_then(|usual| self.both_ways(all, usual));
                meaning.condition = both.and_then(|both| self.find_condition(&both, &tables));
            }
        }
        ops.into_iter().map(|one| one.0).collect()
    }

    /// By how much the upper half of a floating number is stored less: what makes
    /// rules of the most operations that have none.
    fn find_box(&self, runs: &[(i64, Vec<u32>)], ops: &[Meaning]) -> u32 {
        let mut left: Vec<(usize, Vec<u32>)> = Vec::new();
        for ((_, all), meaning) in runs.iter().zip(ops) {
            if let (Some(region), None) = (meaning.target, meaning.rule)
                && self.region(region).size == 8
            {
                left.push((region, some_of(all, RUNS)));
            }
        }
        let floats = |(region, some): &&(usize, Vec<u32>)| {
            self.goals(*region, some)
                .iter()
                .any(|goal| !is_tagged(goal.1))
        };
        if !left.iter().any(|one| floats(&one)) {
            return 0;
        }
        let rules = |boxed: u32| {
            let reader = Reader { boxed, ..*self };
            left.iter()
                .filter(|(region, some)| reader.find_two(*region, some, &[]).is_some())
                .count()
        };
        // The lowest kind of a value is some way below zero, and this is behind it.
        let best = (0x7ff8_0007..=0x7ff8_0010)
            .map(|boxed| (rules(boxed), boxed))
            .max_by_key(|one| one.0);
        best.filter(|(count, _)| *count > 0)
            .map_or(0, |best| best.1)
    }

    /// Slots near a pointer that several operations read, each its own, as the first
    /// variables of a function are read, and that others write to.
    fn variables(&self, runs: &[(i64, Vec<u32>)], ops: &[Meaning]) -> Vec<Region> {
        let mut reads: Vec<((usize, i64), Vec<i64>)> = Vec::new();
        for meaning in ops {
            let (way, add) = match meaning.rule {
                Some(Rule::One(Source::Fixed(pointer, size, add))) => ((pointer, size), add),
                Some(Rule::One(Source::Table(pointer, size, _))) => ((pointer, size), 0),
                _ => continue,
            };
            match reads.iter_mut().find(|one| one.0 == way) {
                Some(one) => one.1.push(add),
                None => reads.push((way, vec![add])),
            }
        }
        let taken = |pointer: Number| {
            self.reading
                .regions
                .iter()
                .any(|region| region.pointer == pointer)
        };
        let mut out = Vec::new();
        for ((pointer, size), adds) in reads.into_iter().filter(|one| one.1.len() >= 2) {
            let number = self.pointers[pointer];
            if taken(number) {
                continue;
            }
            let add = adds.iter().copied().min().unwrap_or(0).min(0);
            let mut region = Region {
                what: What::Variables,
                sure: Sure::Likely,
                why: String::new(),
                pointer: number,
                add,
                size,
                scale: size,
                field: None,
                by_op: Map::default(),
                by_place: Map::default(),
                from: i64::MAX,
                to: i64::MIN,
            };
            for ((op, all), meaning) in runs.iter().zip(ops) {
                if meaning.target.is_none()
                    && let Some(named) = self.written(number, size, all)
                {
                    region.by_op.insert(*op, named);
                }
            }
            let steps = runs
                .iter()
                .filter(|(op, _)| region.by_op.contains_key(op))
                .flat_map(|one| &one.1);
            let slots = steps.filter_map(|step| region.slot(self.machine, self.reading, *step));
            let (from, to) = slots.fold((i64::MAX, 0), |(from, to), at| {
                (from.min(at), to.max(at + size))
            });
            (region.from, region.to) = (from, to);
            if region.by_op.is_empty() {
                continue; // Nothing writes there: a table.
            }
            region.why = format!(
                "{} operations read slots at the same distance from a pointer each time, and {} write there.",
                adds.len(),
                region.by_op.len()
            );
            out.push(region);
        }
        out
    }

    /// Where an operation writes near a pointer: always in the same slot, or in one
    /// that a number of the instruction names.
    fn written(&self, pointer: Number, size: i64, runs: &[u32]) -> Option<Named> {
        let mut gaps: Vec<(u32, HashSet<i64>)> = Vec::new();
        for step in some_of(runs, RUNS) {
            let from = pointer.at(self.machine, step)?;
            let words =
                self.machine
                    .events(step + 1)
                    .filter_map(|event| match self.machine.event(event) {
                        Event::One((place, Part::Item(word)), _)
                            if place == self.reading.memory =>
                        {
                            Some((word as i64 * 4 - from).div_euclid(size) * size)
                        }
                        _ => None,
                    });
            let near: HashSet<i64> = words.filter(|gap| gap.abs() <= 64 * size).collect();
            if !near.is_empty() {
                gaps.push((step, near));
            }
        }
        if gaps.len() < 2 {
            return None;
        }
        let same = |slot: &dyn Fn(u32) -> Option<i64>| {
            let (step, near) = &gaps[0];
            let first = slot(*step)? * size;
            let mut adds: Vec<i64> = near.iter().map(|gap| gap - first).collect();
            adds.sort_unstable();
            adds.into_iter().find(|add| {
                gaps.iter().all(|(step, near)| {
                    slot(*step).is_some_and(|slot| near.contains(&(slot * size + add)))
                })
            })
        };
        if let Some(add) = same(&|_| Some(0)) {
            return Some(Named::Fixed(add));
        }
        let (slots, _) = self.fields(None);
        slots.into_iter().find_map(|field| {
            let add = same(&|step| self.reading.field(self.machine, step, field))?;
            Some(Named::Field(field, add))
        })
    }

    /// A value as a number: the lower half when the upper one says its kind, else a
    /// floating number.
    fn float(&self, raw: Raw) -> f64 {
        match raw.1 {
            0 => raw.0 as i64 as f64,
            4 => f64::from(raw.0 as u32 as i32),
            _ if is_tagged(raw) => f64::from(raw.0 as u32 as i32),
            _ => f64::from_bits(raw.0.wrapping_add(u64::from(self.boxed) << 32)),
        }
    }

    fn raw_words(&self, raw: Raw) -> String {
        let (low, kind) = (raw.0 as u32 as i32, (raw.0 >> 32) as u32 as i32);
        let number = self.float(raw);
        match raw.1 {
            0 | 4 => (raw.0 as i64).to_string(),
            _ if kind == 0 => low.to_string(),
            _ if is_tagged(raw) => format!("{low} (kind {kind})"),
            _ if number == 0.0 || number.is_normal() => number.to_string(),
            _ => format!("0x{:x}", raw.0),
        }
    }

    /// Whether two values and an operator give what was stored.
    fn result(&self, a: Raw, operator: Operator, b: Raw, goal: Raw) -> bool {
        let half = || operator.of_half(a.0 as u32, b.0 as u32) == Some(goal.0 as u32);
        if goal.1 == 4 {
            return half();
        }
        if operator.of_whole(a.0 as i64, b.0 as i64) == Some(goal.0 as i64)
            || is_tagged(goal) && half()
        {
            return true;
        }
        let (x, y, stored) = (self.float(a), self.float(b), self.float(goal));
        let plain = |number: f64| number == 0.0 || number.is_normal();
        plain(x) && plain(y) && plain(stored) && operator.of(x, y) == stored
    }

    fn compare(&self, a: Raw, operator: Operator, b: Raw) -> bool {
        operator.of(self.float(a), self.float(b)) != 0.0
    }

    fn raw(&self, at: i64, size: i64, step: u32) -> Option<Raw> {
        let width = if size >= 8 { 8 } else { 4 };
        let bytes = self.machine.bytes(
            self.reading.memory,
            u64::try_from(at).ok()?,
            width.into(),
            step,
        )?;
        Some(Raw(bytes, width))
    }

    fn cell(&self, at: i64) -> Option<Cell> {
        Some((self.reading.memory, Part::Item(u64::try_from(at).ok()? / 4)))
    }

    /// The address a source reads, and the bytes of a slot there.
    fn place(&self, source: Source, step: u32) -> Option<(i64, i64)> {
        let machine = self.machine;
        match source {
            Source::Slot(region, field) => {
                let region = self.region(region);
                let at = region.named(machine, self.reading, step, field, region.add)?;
                let room = 16 * region.size;
                let far = !(region.from - room..region.to + room).contains(&at);
                (region.what != What::Variables || !far).then_some((at, region.size))
            }
            Source::Table(pointer, size, field) => {
                let from = self.pointers[pointer]
                    .at(machine, step)
                    .filter(|at| *at > 0)?;
                Some((
                    from + size * self.reading.field(machine, step, field)?,
                    size,
                ))
            }
            Source::Fixed(pointer, size, add) => {
                let from = self.pointers[pointer]
                    .at(machine, step)
                    .filter(|at| *at > 0)?;
                Some((from + add, size))
            }
            Source::Stack(region, below) => {
                let region = self.region(region);
                Some((
                    region.top(machine, step)? - below * region.size,
                    region.size,
                ))
            }
            Source::Own(region) => {
                let region = self.region(region);
                Some((region.slot(machine, self.reading, step)?, region.size))
            }
            _ => None,
        }
    }

    fn read(&self, source: Source, step: u32) -> Option<Raw> {
        let field = |field: Field| self.reading.field(self.machine, step, field);
        let bits = |field: Field| {
            if field.cut.is_whole() {
                field.width * 8
            } else {
                field.cut.width
            }
        };
        let number = match source {
            Source::Number(one) => field(one)?,
            Source::Biased(one) => field(one)? - ((1 << (bits(one) - 1)) - 1),
            Source::Signed(one) => {
                let up = 64 - u32::from(bits(one));
                field(one)? << up >> up
            }
            Source::Always(number) => number as i64,
            _ => {
                let (at, size) = self.place(source, step)?;
                return self.raw(at, size, step);
            }
        };
        Some(Raw(number as u64, 0))
    }
}

/// Whether the upper half of eight bytes can say what kind of value the lower is.
fn is_tagged(goal: Raw) -> bool {
    (-16..=16).contains(&((goal.0 >> 32) as u32 as i32))
}
