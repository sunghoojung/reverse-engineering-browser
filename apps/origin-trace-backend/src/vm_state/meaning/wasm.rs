//! The same for a machine compiled to WebAssembly.
//!
//! There a value is some bytes of the memory, and nothing says of what kind. So
//! each rule is tried on them as a whole number and as a floating one.
use super::{
    Told,
    operator::{OPERATORS, Operator, SINGLES, Single},
};
use crate::vm_state::{
    finder::{Sure, What, code::Cut, window::Map},
    finder_wasm::{Field, Named, Number, Region, WasmFound, WasmReading},
    machine::{Cell, Event, Key, Machine, Part},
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
        matches!(self, Self::Number(_) | Self::Biased(_) | Self::Signed(_) | Self::Always(_))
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
            let Some(op) = reading.op(machine, step) else { continue };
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
        let reader = Reader { machine, reading: &reading, pointers: &pointers, boxed: 0 };
        let mut ops = reader.learn(&runs);
        let more = reader.variables(&runs, &ops);
        let boxed = reader.find_box(&runs, &ops);
        if boxed != 0 || !more.is_empty() {
            reading.regions.extend(more);
            let reader = Reader { machine, reading: &reading, pointers: &pointers, boxed };
            ops = reader.learn(&runs);
        }
        found.reading = Some(reading);
        let ops = runs.iter().zip(ops).map(|((op, _), meaning)| (*op, meaning)).collect();
        Some(Self { pointers, ops, boxed })
    }

    /// What a slot at an address holds.
    pub fn shown(&self, machine: &Machine, reading: &WasmReading, at: i64, size: i64, step: u32) -> String {
        let reader = Reader { machine, reading, pointers: &self.pointers, boxed: self.boxed };
        reader.raw(at, size, step).map_or_else(|| "nothing".into(), |raw| reader.raw_words(raw))
    }

    /// What the instruction at a step did. The last step's effect is not known.
    pub fn at(&self, machine: &Machine, reading: &WasmReading, step: u32) -> Told {
        let mut told = Told::default();
        if step + 1 >= machine.steps() {
            return told;
        }
        let reader = Reader { machine, reading, pointers: &self.pointers, boxed: self.boxed };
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
            if let Some(hidden) = reading.at(machine, step).and_then(|at| meaning.hidden.get(&at)) {
                told.checks = meaning.checks;
                told.right = Some(match hidden {
                    Hidden::Value(value) => {
                        reader.raw_words(Raw(*value, if reading.regions[region].size >= 8 { 8 } else { 4 }))
                    }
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
            let away = if told.left.is_some() && meaning.condition.is_none() {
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
        let at: Option<Vec<i64>> = (found.from..end).map(|step| number.at(machine, step)).collect();
        let Some(at) = at else { continue };
        let changes = at.windows(2).filter(|two| two[0] != two[1]).count();
        let points = at.iter().all(|at| *at == 0 || *at >= 1024 && *at < size) && at.iter().any(|at| *at > 0);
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
            let some: Vec<u32> = all.iter().step_by(all.len().div_ceil(RUNS)).copied().collect();
            let went: Vec<i64> = all.iter().filter_map(|step| self.went(*step)).collect();
            let target = self.find_target(&some);
            let rule = target.and_then(|region| self.find_one(region, &some));
            if let Some((Rule::One(Source::Table(pointer, size, _)), _)) = rule
                && !tables.contains(&(pointer, size))
            {
                tables.push((pointer, size));
            }
            let usual = went.iter().copied().filter(|went| (1..=12).contains(went)).min();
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
                let some = all.iter().step_by(all.len().div_ceil(RUNS)).copied().collect();
                left.push((region, some));
            }
        }
        let floats = |(region, some): &&(usize, Vec<u32>)| {
            self.goals(*region, some).iter().any(|goal| !is_tagged(goal.1))
        };
        if !left.iter().any(|one| floats(&one)) {
            return 0;
        }
        let rules = |boxed: u32| {
            let reader = Reader { boxed, ..*self };
            left.iter().filter(|(region, some)| reader.find_two(*region, some, &[]).is_some()).count()
        };
        // The lowest kind of a value is some way below zero, and this is behind it.
        let best = (0x7ff8_0007..=0x7ff8_0010).map(|boxed| (rules(boxed), boxed)).max_by_key(|one| one.0);
        best.filter(|(count, _)| *count > 0).map_or(0, |best| best.1)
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
        let taken = |pointer: Number| self.reading.regions.iter().any(|region| region.pointer == pointer);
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
            let steps = runs.iter().filter(|(op, _)| region.by_op.contains_key(op)).flat_map(|one| &one.1);
            let slots = steps.filter_map(|step| region.slot(self.machine, self.reading, *step));
            let (from, to) = slots.fold((i64::MAX, 0), |(from, to), at| (from.min(at), to.max(at + size)));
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
        for step in runs.iter().step_by(runs.len().div_ceil(RUNS)) {
            let from = pointer.at(self.machine, *step)?;
            let words = self.machine.events(step + 1).filter_map(|event| match self.machine.event(event) {
                Event::One((place, Part::Item(word)), _) if place == self.reading.memory => {
                    Some((word as i64 * 4 - from).div_euclid(size) * size)
                }
                _ => None,
            });
            let near: HashSet<i64> = words.filter(|gap| gap.abs() <= 64 * size).collect();
            if !near.is_empty() {
                gaps.push((*step, near));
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
                gaps.iter().all(|(step, near)| slot(*step).is_some_and(|slot| near.contains(&(slot * size + add))))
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
        if operator.of_whole(a.0 as i64, b.0 as i64) == Some(goal.0 as i64) || is_tagged(goal) && half() {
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
        let bytes = self.machine.bytes(self.reading.memory, u64::try_from(at).ok()?, width.into(), step)?;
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
                let from = self.pointers[pointer].at(machine, step).filter(|at| *at > 0)?;
                Some((from + size * self.reading.field(machine, step, field)?, size))
            }
            Source::Fixed(pointer, size, add) => {
                let from = self.pointers[pointer].at(machine, step).filter(|at| *at > 0)?;
                Some((from + add, size))
            }
            Source::Stack(region, below) => {
                let region = self.region(region);
                Some((region.top(machine, step)? - below * region.size, region.size))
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
        let bits = |field: Field| if field.cut.is_whole() { field.width * 8 } else { field.cut.width };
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

    /// The stack or the registers that an operation writes to on nearly every run.
    fn find_target(&self, runs: &[u32]) -> Option<usize> {
        let regions = self.reading.regions.iter().enumerate();
        let hits = regions.map(|(nth, region)| {
            let wrote = |step: &&u32| {
                let Some(slot) = region.slot(self.machine, self.reading, **step) else { return false };
                let inside = slot..slot + region.size;
                self.machine.events(**step + 1).any(|event| match self.machine.event(event) {
                    Event::One((place, Part::Item(word)), _) => {
                        place == self.reading.memory && inside.contains(&(word as i64 * 4))
                    }
                    _ => false,
                })
            };
            (runs.iter().filter(wrote).count(), nth)
        });
        // A value can be the one that stood there, so not every run changes it.
        let best = hits.max_by_key(|(hits, nth)| (*hits, std::cmp::Reverse(*nth)))?;
        (best.0 > 0 && best.0 * 10 >= runs.len()).then_some(best.1)
    }

    /// Fields that can hold the number of a slot like the one of a region, and those
    /// that can hold a number.
    fn fields(&self, region: Option<&Region>) -> (Vec<Field>, Vec<Field>) {
        let whole = Field::whole;
        let reading = self.reading;
        if reading.sealed {
            return (reading.scratch.iter().map(|cell| Field::left(*cell)).collect(), Vec::new());
        }
        if reading.width < 4 {
            let mut slots: Vec<Field> = (1..=3).map(|ahead| whole(ahead, reading.width)).collect();
            slots.push(whole(1, reading.width * 2));
            let mut numbers = slots.clone();
            numbers.push(whole(1, 4));
            return (slots, numbers);
        }
        let main = region.and_then(|region| region.field).filter(|field| field.ahead == 0);
        let Some(main) = main else {
            let mut out: Vec<Field> = (1..=3).map(|ahead| whole(ahead, 4)).collect();
            let first = if reading.view.is_whole() { 0 } else { reading.view.shift + reading.view.width };
            let rest = |shift| Field::new(0, 4, Cut { shift, width: 32 - shift });
            out.extend((first..32).filter(|shift| *shift > 0 && shift % 4 == 0).map(rest));
            return (out.clone(), out);
        };
        let first = reading.view.shift + reading.view.width;
        let part = |shift, width| Field::new(0, 4, Cut { shift, width });
        let mut slots: Vec<Field> =
            (first..=32 - main.cut.width).map(|shift| part(shift, main.cut.width)).collect();
        // Those that lie as an instruction would be laid out come first.
        let apart = |field: &Field| {
            (i16::from(field.cut.shift) - i16::from(main.cut.shift)).rem_euclid(main.cut.width.into())
        };
        slots.sort_by_key(|field| (*field == main, apart(field), field.cut.shift));
        let mut numbers = slots.clone();
        let behind = main.cut.shift + main.cut.width;
        for shift in [behind, behind + 1, first] {
            if shift < 32 {
                numbers.push(part(shift, 32 - shift));
            }
        }
        numbers.extend((1..=2).map(|ahead| whole(ahead, 4)));
        (slots, numbers)
    }

    /// Everything a value can be a copy of.
    fn sources(&self, target: Option<usize>, tables: Option<&[(usize, i64)]>) -> Vec<Source> {
        let regions = &self.reading.regions;
        let registers = regions.iter().position(|region| !region.is_stack());
        let named = target.filter(|nth| !regions[*nth].is_stack()).or(registers);
        let (slots, numbers) = self.fields(named.map(|nth| self.region(nth)));
        let mut out = Vec::new();
        // Of an instruction that has no field for it, such as `i++` on a variable.
        out.extend(target.filter(|nth| !regions[*nth].is_stack()).map(Source::Own));
        for (nth, region) in regions.iter().enumerate() {
            if region.is_stack() {
                out.extend([Source::Stack(nth, 0), Source::Stack(nth, 1)]);
            } else if region.field.is_some() || region.what == What::Variables {
                out.extend(slots.iter().map(|field| Source::Slot(nth, *field)));
            }
        }
        for field in &numbers {
            out.extend([Source::Number(*field), Source::Signed(*field), Source::Biased(*field)]);
        }
        let size = target.map_or(8, |nth| self.region(nth).size);
        match tables {
            Some(tables) => {
                let one = |(pointer, size): &(usize, i64)| {
                    let (pointer, size) = (*pointer, *size);
                    slots.iter().map(move |field| Source::Table(pointer, size, *field))
                };
                out.extend(tables.iter().flat_map(one));
            }
            None => {
                for (pointer, number) in self.pointers.iter().enumerate() {
                    let region = regions.iter().find(|region| region.pointer == *number);
                    if *number == Number::Fixed || region.is_some_and(Region::is_stack) {
                        continue;
                    }
                    if region.is_none() {
                        out.extend(numbers.iter().map(|field| Source::Table(pointer, size, *field)));
                    }
                    if self.reading.width == 1 {
                        out.extend((-FIXED..FIXED).map(|nth| Source::Fixed(pointer, size, nth * size)));
                    }
                }
            }
        }
        out
    }

    fn goals(&self, region: usize, runs: &[u32]) -> Vec<(u32, Raw)> {
        let one = |step: &u32| {
            let at = self.region(region).slot(self.machine, self.reading, *step)?;
            Some((*step, self.raw(at, self.region(region).size, step + 1)?))
        };
        runs.iter().filter_map(one).collect()
    }

    fn find_one(&self, region: usize, runs: &[u32]) -> Option<(Rule, usize)> {
        let goals = self.goals(region, runs);
        let distinct = goals.iter().map(|goal| goal.1).collect::<HashSet<_>>().len();
        let first = *goals.first()?;
        let mut ones: Vec<Source> = self
            .sources(Some(region), None)
            .into_iter()
            .filter(|source| goals.iter().all(|(step, goal)| self.gives(Rule::One(*source), *step, *goal)))
            .collect();
        ones.sort_by_key(|source| source.order());
        let varied = |source: &&Source| {
            let read = goals.iter().map(|(step, _)| self.read(**source, *step));
            read.collect::<HashSet<_>>().len() >= 2
        };
        let rule = ones.iter().find(varied);
        if let Some(source) = rule.or(ones.first()).filter(|_| distinct >= 2) {
            return Some((Rule::One(*source), goals.len()));
        }
        // One value stored each time fits too much. A short instruction can have it.
        let small = goals.len() >= 3 && distinct == 1 && self.reading.width == 1;
        let whole = first.1.0 & 0xffff_ffff;
        (small && first.1.0 >> 32 <= 8).then_some((Rule::One(Source::Always(whole)), goals.len()))
    }

    fn find_two(&self, region: usize, runs: &[u32], tables: &[(usize, i64)]) -> Option<(Rule, usize)> {
        let goals = self.goals(region, runs);
        let distinct = goals.iter().map(|goal| goal.1).collect::<HashSet<_>>().len();
        if distinct < 2 || goals.len() < 3 {
            return None;
        }
        let read = || self.sources(Some(region), Some(tables)).into_iter().filter(|one| !one.is_number());
        for single in SINGLES {
            let gives = |source: &Source| {
                goals.iter().all(|(step, goal)| self.gives(Rule::Turned(single, *source), *step, *goal))
            };
            if let Some(source) = read().find(gives) {
                return Some((Rule::Turned(single, source), goals.len()));
            }
        }
        self.find_pair(&goals, Some(region), tables, &OPERATORS, |a, operator, b, goal| {
            self.result(a, operator, b, *goal)
        })
        .map(|rule| (rule, goals.len()))
    }

    /// Two sources and an operator that give what they should at each of the steps.
    fn find_pair<T>(
        &self,
        goals: &[(u32, T)],
        region: Option<usize>,
        tables: &[(usize, i64)],
        operators: &[Operator],
        gives: impl Fn(Raw, Operator, Raw, &T) -> bool,
    ) -> Option<Rule> {
        let table: Vec<(Source, Vec<Raw>)> = self
            .sources(region, Some(tables))
            .into_iter()
            .filter_map(|source| {
                let read: Option<Vec<Raw>> = goals.iter().map(|(step, _)| self.read(source, *step)).collect();
                Some((source, read?))
            })
            .collect();
        // The two on top of a stack first: that is what most operators are for.
        let stacked = |a: Source, b: Source| matches!((a, b), (Source::Stack(..), Source::Stack(..)));
        for (operator, both) in operators.iter().flat_map(|one| [(one, true), (one, false)]) {
            for (nth, (a, left)) in table.iter().enumerate() {
                for (other, (b, right)) in table.iter().enumerate() {
                    if a == b
                        || stacked(*a, *b) != both
                        || a.is_number() && b.is_number()
                        || operator.swaps() && other < nth
                    {
                        continue;
                    }
                    let mut all = left.iter().zip(right).zip(goals);
                    if all.all(|((a, b), (_, goal))| gives(*a, *operator, *b, goal)) {
                        // The one that was put on the stack first is on the left.
                        let turned = operator.swaps() && matches!(a, Source::Stack(_, 0));
                        let (a, b) = if turned { (*b, *a) } else { (*a, *b) };
                        return Some(Rule::Two(a, *operator, b));
                    }
                }
            }
        }
        None
    }

    fn gives(&self, rule: Rule, step: u32, goal: Raw) -> bool {
        match rule {
            Rule::One(source) => {
                let Some(read) = self.read(source, step) else { return false };
                match (read.1, goal.1) {
                    (0, 8) => {
                        read.0 == goal.0
                            || !is_tagged(goal) && self.float(goal) == read.0 as i64 as f64
                            || read.0 as u32 == goal.0 as u32 && is_tagged(goal)
                    }
                    (0, _) => read.0 as u32 == goal.0 as u32,
                    _ => read.0 == goal.0,
                }
            }
            Rule::Turned(single, source) => self.read(source, step).is_some_and(|read| {
                let got = single.of(self.float(read));
                got == self.float(goal) || goal.1 == 4 && got as i64 as u32 == goal.0 as u32
            }),
            Rule::Two(a, operator, b) => self
                .read(a, step)
                .zip(self.read(b, step))
                .is_some_and(|(a, b)| self.result(a, operator, b, goal)),
        }
    }

    /// What each place of a sealed program takes: a slot that held on every run what
    /// was stored, or the same number each time.
    fn find_hidden(&self, region: usize, runs: &[u32]) -> (Map<i64, Hidden>, usize) {
        let mut places: Map<i64, Vec<(u32, Raw)>> = Map::default();
        for goal in self.goals(region, runs) {
            if let Some(at) = self.reading.at(self.machine, goal.0) {
                places.entry(at).or_default().push(goal);
            }
        }
        let slots = self.reading.regions.iter().enumerate().filter(|(_, one)| !one.is_stack());
        let slots: Vec<(usize, i64, i64)> = slots
            .flat_map(|(nth, one)| {
                (one.from..one.to).step_by(one.size as usize).map(move |at| (nth, at, one.size))
            })
            .take(256)
            .collect();
        let mut out: Map<i64, Hidden> = Map::default();
        let mut checks = 0;
        for (place, goals) in &places {
            let still = goals.iter().all(|goal| goal.1 == goals[0].1);
            let slot = slots.iter().find(|(_, at, size)| {
                goals.iter().all(|(step, goal)| self.raw(*at, *size, *step) == Some(*goal))
            });
            let hidden = match slot {
                Some((region, at, _)) if !still => Hidden::Slot(*region, *at),
                _ if still => Hidden::Value(goals[0].1.0),
                _ => return self.find_number(region, &places),
            };
            out.insert(*place, hidden);
            checks += goals.len();
        }
        // Each place seen once says nothing.
        if checks < 2 * places.len() { Default::default() } else { (out, checks) }
    }

    /// A number at each place that with the slot below, by one operator, gives what
    /// was stored: `top = top ^ 1234`.
    fn find_number(&self, region: usize, places: &Map<i64, Vec<(u32, Raw)>>) -> (Map<i64, Hidden>, usize) {
        let source = if self.region(region).is_stack() { Source::Stack(region, 0) } else { Source::Own(region) };
        for operator in NUMBERED {
            let mut out: Map<i64, Hidden> = Map::default();
            let mut checks = 0;
            let all = places.iter().all(|(place, goals)| {
                let read = |(step, goal): &(u32, Raw)| {
                    let whole = goal.1 == 4 || is_tagged(*goal);
                    Some((self.read(source, *step)?.0 as u32, goal.0 as u32)).filter(|_| whole)
                };
                let Some(goals) = goals.iter().map(read).collect::<Option<Vec<_>>>() else { return false };
                let fits = |number: &u32| {
                    goals.iter().all(|(from, to)| operator.of_half(*from, *number) == Some(*to))
                };
                let Some(number) = numbers(operator, goals[0].0, goals[0].1).find(fits) else { return false };
                checks += goals.len();
                out.insert(*place, Hidden::With(source, operator, number));
                true
            });
            if all && checks >= 2 * places.len() {
                return (out, checks);
            }
        }
        Default::default()
    }

    /// Runs that jumped and runs that went on, of an operation that did both at one
    /// place. Of one that always calls the same function from each place nothing is
    /// said to decide it.
    fn both_ways(&self, runs: &[u32], usual: i64) -> Option<Vec<(u32, bool)>> {
        let position = Number::Cell(self.reading.position);
        let mut ways: [Vec<u32>; 2] = Default::default();
        let mut at: Map<i64, [bool; 2]> = Map::default();
        for step in runs {
            let from = position.at(self.machine, *step)?;
            let jumped = position.at(self.machine, step + 1)? - from != usual;
            ways[usize::from(jumped)].push(*step);
            at.entry(from).or_default()[usize::from(jumped)] = true;
        }
        if runs.len() < 4 || !at.values().any(|ways| ways[0] && ways[1]) {
            return None;
        }
        let some = |jumped: bool| {
            let all = &ways[usize::from(jumped)];
            all.iter().step_by(all.len().div_ceil(RUNS / 2)).map(move |step| (*step, jumped))
        };
        Some(some(true).chain(some(false)).collect())
    }

    /// What says whether an instruction jumps: a value that is not zero, or two
    /// values compared.
    fn find_condition(&self, jumped: &[(u32, bool)], tables: &[(usize, i64)]) -> Option<(Rule, bool)> {
        let count = jumped.iter().filter(|one| one.1).count();
        let sources = self.sources(None, Some(tables)).into_iter().filter(|source| !source.is_number());
        for source in sources {
            let truth = |(step, jumped): &(u32, bool)| {
                Some((self.read(source, *step)?.0 as u32 != 0, *jumped))
            };
            let all: Option<Vec<(bool, bool)>> = jumped.iter().map(truth).collect();
            if let Some(all) = all {
                let when = all.iter().all(|(yes, jumped)| yes == jumped);
                if when || all.iter().all(|(yes, jumped)| yes != jumped) {
                    return Some((Rule::One(source), when));
                }
            }
        }
        if jumped.len() < 6 || count < 2 || jumped.len() - count < 2 {
            return None;
        }
        [true, false].into_iter().find_map(|when| {
            let gives = |a: Raw, operator, b: Raw, jumped: &bool| self.compare(a, operator, b) == (*jumped == when);
            let compared = [Operator::Equal, Operator::Less];
            Some((self.find_pair(jumped, None, tables, &compared, gives)?, when))
        })
    }

    fn slot_words(&self, region: usize, at: i64, step: u32, after: u32) -> String {
        let one = self.region(region);
        if one.is_stack() {
            return if one.top(self.machine, after) == Some(at) { "top".into() } else { "next".into() };
        }
        match one.number(self.machine, step, at) {
            Some(number) if one.what == What::Variables => format!("variables[{number}]"),
            Some(number) => format!("registers[{number}]"),
            None => format!("memory[{at}]"),
        }
    }

    fn source_words(&self, source: Source, step: u32) -> String {
        match source {
            Source::Stack(_, 0) => "top".into(),
            Source::Stack(..) => "next".into(),
            Source::Slot(region, _) | Source::Own(region) => match self.place(source, step) {
                Some((at, _)) => self.slot_words(region, at, step, step),
                None => "?".into(),
            },
            Source::Table(_, _, field) => {
                let number = self.reading.field(self.machine, step, field).unwrap_or(0);
                format!("constants[{number}]")
            }
            Source::Fixed(pointer, size, add) => {
                let region = self.reading.regions.iter().position(|region| {
                    !region.is_stack() && region.pointer == self.pointers[pointer] && region.size == size
                });
                match (region, self.place(source, step)) {
                    (Some(region), Some((at, _))) => self.slot_words(region, at, step, step),
                    (None, Some((at, _))) => format!("memory[{at}]"),
                    _ => format!("memory[pointer + {add}]"),
                }
            }
            _ => self.read(source, step).map_or_else(|| "?".into(), |raw| self.raw_words(raw)),
        }
    }

    fn words(&self, rule: Rule, step: u32) -> String {
        match rule {
            Rule::One(source) => self.source_words(source, step),
            Rule::Turned(single, source) => {
                format!("{}{}", single.word(), self.source_words(source, step))
            }
            Rule::Two(a, operator, b) => format!(
                "{} {} {}",
                self.source_words(a, step),
                if operator == Operator::Equal { "==" } else { operator.word() },
                self.source_words(b, step)
            ),
        }
    }

    fn reads(&self, rule: Rule, step: u32) -> Vec<Cell> {
        let sources = match rule {
            Rule::One(source) | Rule::Turned(_, source) => vec![source],
            Rule::Two(a, _, b) => vec![a, b],
        };
        let places = sources.into_iter().filter_map(|source| self.place(source, step));
        places.filter_map(|(at, _)| self.cell(at)).collect()
    }
}

/// Operators whose second number can be told from the first and the result.
const NUMBERED: [Operator; 6] = [
    Operator::Add,
    Operator::Xor,
    Operator::Multiply,
    Operator::Left,
    Operator::Right,
    Operator::RightSigned,
];

/// The numbers that turn one into the other.
fn numbers(operator: Operator, from: u32, to: u32) -> Box<dyn Iterator<Item = u32>> {
    match operator {
        Operator::Add => Box::new(std::iter::once(to.wrapping_sub(from))),
        Operator::Xor => Box::new(std::iter::once(from ^ to)),
        Operator::Multiply if from & 1 == 1 => {
            // The number an odd one is multiplied with to be one, a few bits more each time.
            let mut turned = from;
            for _ in 0..5 {
                turned = turned.wrapping_mul(2u32.wrapping_sub(from.wrapping_mul(turned)));
            }
            Box::new(std::iter::once(to.wrapping_mul(turned)))
        }
        Operator::Multiply => Box::new(0..4096),
        _ => Box::new(1..32),
    }
}

/// Whether the upper half of eight bytes can say what kind of value the lower is.
fn is_tagged(goal: Raw) -> bool {
    (-16..=16).contains(&((goal.0 >> 32) as u32 as i32))
}
