//! The same for a machine compiled to WebAssembly.
//!
//! There a value is some bytes of the memory, and nothing says of what kind. So
//! each rule is tried on them as a whole number and as a floating one.
mod hidden;
mod rivals;
mod rules;
mod search;
mod view;
mod words;

use super::{
    CHECKED, Claim, RUNS, Told,
    chance::{Pool, Pools},
    fits::settle,
    moves::{self, Moves},
    operator::{OPERATORS, Operator, SINGLES, Single},
};
use crate::vm_state::{
    finder::{Sure, What, code::Cut, window::Map},
    finder_wasm::{Field, Named, Number, Region, WasmFound, WasmReading},
    machine::{Cell, Event, Key, Machine, Part},
    model,
    spread::{some_of, spread},
};
use hidden::Hidden;
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicBool, Ordering},
};
use view::{View, Wide};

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
    /// The top of a stack, or with 1 the slot below it.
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

impl Rule {
    fn sources(self) -> [Option<Source>; 2] {
        match self {
            Self::One(source) | Self::Turned(_, source) => [Some(source), None],
            Self::Two(a, _, b) => [Some(a), Some(b)],
        }
    }
}

/// What one instruction does.
#[derive(Debug)]
struct Meaning {
    target: Option<usize>,
    claim: Option<Claim<Rule>>,
    /// What it takes at each place of the program, where no rule was found.
    hidden: Map<i64, Claim<Hidden>>,
    moves: Moves<Source>,
}

pub struct WasmMeanings {
    pointers: Vec<Number>,
    ops: HashMap<i64, Meaning>,
    view: View,
    pools: Pools,
}

#[derive(Clone, Copy)]
struct Reader<'a> {
    machine: &'a Machine,
    reading: &'a WasmReading,
    /// Cells that change and have no use that is known.
    loose: &'a [Cell],
    pointers: &'a [Number],
    view: View,
    pools: &'a Pools,
}

/// Some bytes of the memory, and how many: 4 or 8.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Raw(u64, u8);

impl WasmMeanings {
    /// Learns what each operation does. Slots that only show by being read, such as
    /// the variables of a stack machine, are added to the regions.
    /// `None` when `ended` was set before it was done.
    pub fn new(machine: &Machine, found: &mut WasmFound, ended: &AtomicBool) -> Option<Self> {
        let mut reading = found.reading.take()?;
        let loose = std::mem::take(&mut found.loose);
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
        let mut view = View::default();
        let mut reader = Reader {
            machine,
            reading: &reading,
            loose: &loose,
            pointers: &pointers,
            view,
            pools: &Pools::default(),
        };
        let mut pools = reader.pools();
        reader.pools = &pools;
        let mut ops = reader.learn(&runs, ended)?;
        let more = reader.variables(&runs, &ops);
        view.wide = reader.wide(&runs, &ops);
        if view.wide != Wide::Whole {
            view.boxed = reader.find_box(&runs, &ops);
        }
        if view.boxed != 0 || view.wide == Wide::Whole || !more.is_empty() {
            reading.regions.extend(more);
            let mut reader = Reader {
                machine,
                reading: &reading,
                loose: &loose,
                pointers: &pointers,
                view,
                pools: &Pools::default(),
            };
            pools = reader.pools();
            reader.pools = &pools;
            ops = reader.learn(&runs, ended)?;
            if view.wide != Wide::Whole {
                view.wide = reader.wide(&runs, &ops);
            }
        }
        let mut reader = Reader {
            machine,
            reading: &reading,
            loose: &loose,
            pointers: &pointers,
            view,
            pools: &pools,
        };
        view.signed = reader.is_signed(&runs, &ops);
        reader.view = view;
        for (region, (from, to)) in reader.reach(&runs, &ops) {
            let region = &mut reading.regions[region];
            (region.from, region.to) = (region.from.min(from), region.to.max(to));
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
            view,
            pools,
        })
    }

    fn reader<'a>(&'a self, machine: &'a Machine, reading: &'a WasmReading) -> Reader<'a> {
        Reader {
            machine,
            reading,
            loose: &[],
            pointers: &self.pointers,
            view: self.view,
            pools: &self.pools,
        }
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
        let reader = self.reader(machine, reading);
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
        let reader = self.reader(machine, reading);
        let Some(meaning) = reading.op(machine, step).and_then(|op| self.ops.get(&op)) else {
            return told;
        };
        reader.tell_value(meaning, step, &mut told);
        moves::tell(
            &reader,
            &meaning.moves,
            meaning.target.is_some(),
            step,
            &mut told,
        );
        let puts = |nth: usize| reading.regions[nth].is_stack();
        moves::tell_top(&reader, meaning.target.is_some_and(puts), step, &mut told);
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

    /// The addresses that rules which are known to be right read in each region, where
    /// that is more than was seen of it.
    fn reach(&self, runs: &[(i64, Vec<u32>)], ops: &[Meaning]) -> Map<usize, (i64, i64)> {
        let mut out: Map<usize, (i64, i64)> = Map::default();
        for ((_, all), meaning) in runs.iter().zip(ops) {
            let Some(claim) = meaning.claim.filter(|claim| claim.sure) else {
                continue;
            };
            for source in claim.rule.sources().into_iter().flatten() {
                let Source::Slot(region, _) = source else {
                    continue;
                };
                for step in some_of(all, CHECKED) {
                    if let Some((at, size)) = self.place(source, step) {
                        let known = out.entry(region).or_insert((at, at + size));
                        *known = (known.0.min(at), known.1.max(at + size));
                    }
                }
            }
        }
        out
    }

    fn learn(&self, runs: &[(i64, Vec<u32>)], ended: &AtomicBool) -> Option<Vec<Meaning>> {
        // First what only moves a value, which shows where the tables are.
        let mut tables: Vec<(usize, i64)> = Vec::new();
        let mut ops: Vec<Meaning> = Vec::new();
        let find = |region: usize, all: &[u32], long: i64, tables: Option<&[(usize, i64)]>| {
            let mut claim = settle(
                all,
                |runs| self.find_rule(region, runs, tables),
                |rule, runs| self.check(region, rule, runs),
                |rule, runs| self.doubt(region, rule, runs, long),
            )?;
            claim.sure &= !self.is_half(claim.rule, region, all);
            Some(claim)
        };
        for (_, all) in runs {
            if ended.load(Ordering::Relaxed) {
                return None;
            }
            let target = self.find_target(&some_of(all, RUNS));
            let moves = moves::learn(self, all, target.is_some());
            let claim = target.and_then(|region| find(region, all, moves.long, None));
            if let Some(Claim {
                rule: Rule::One(Source::Table(pointer, size, _)),
                ..
            }) = claim
                && !tables.contains(&(pointer, size))
            {
                tables.push((pointer, size));
            }
            ops.push(Meaning {
                target,
                claim,
                hidden: Map::default(),
                moves,
            });
        }
        let is_sure = |claim: Option<Claim<Rule>>| claim.is_some_and(|claim| claim.sure);
        for (meaning, (_, all)) in ops.iter_mut().zip(runs) {
            if ended.load(Ordering::Relaxed) {
                return None;
            }
            let Some(region) = meaning.target.filter(|_| !is_sure(meaning.claim)) else {
                continue;
            };
            let two = find(region, all, meaning.moves.long, Some(&tables));
            // One that only another rule speaks against names that one too, which is mostly
            // the one that was found first.
            let is_doubted = |claim: Option<Claim<Rule>>| claim.is_some_and(|one| one.doubted);
            if is_sure(two)
                || meaning.claim.is_none()
                || is_doubted(two) && !is_doubted(meaning.claim)
            {
                meaning.claim = two;
            }
            if !is_sure(meaning.claim) {
                meaning.hidden = self.find_hidden(region, all);
            }
        }
        Some(ops)
    }

    /// By how much the upper half of a floating number is stored less: what makes
    /// rules of the most operations that have none.
    fn find_box(&self, runs: &[(i64, Vec<u32>)], ops: &[Meaning]) -> u32 {
        let mut left: Vec<(usize, Vec<u32>)> = Vec::new();
        for ((_, all), meaning) in runs.iter().zip(ops) {
            if let Some(region) = meaning.target
                && meaning.claim.is_none_or(|claim| !claim.sure)
                && self.region(region).size == 8
            {
                left.push((region, some_of(all, RUNS)));
            }
        }
        let floats = |(region, some): &&(usize, Vec<u32>)| {
            self.goals(*region, some)
                .iter()
                .any(|goal| !self.is_tagged(goal.1))
        };
        if !left.iter().any(|one| floats(&one)) {
            return 0;
        }
        let rules = |boxed: u32| {
            let view = View { boxed, ..self.view };
            let reader = Reader { view, ..*self };
            left.iter()
                .filter(|(region, some)| {
                    let claim = reader.find_rule(*region, some, Some(&[]));
                    claim.is_some_and(|claim| claim.sure)
                })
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
            // Several that read near one pointer speak for each other.
            let (way, add) = match meaning.claim.map(|claim| claim.rule) {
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
                way: 0,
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

    /// Whether two values and an operator give what was stored.
    fn result(&self, a: Raw, operator: Operator, b: Raw, goal: Raw) -> bool {
        let half = || operator.of_half(a.0 as u32, b.0 as u32) == Some(goal.0 as u32);
        if goal.1 == 4 {
            return half();
        }
        if operator.of_whole(a.0 as i64, b.0 as i64) == Some(goal.0 as i64)
            || self.is_tagged(goal) && half()
        {
            return true;
        }
        if self.view.wide == Wide::Whole {
            return false;
        }
        let (x, y, stored) = (self.float(a), self.float(b), self.float(goal));
        let plain = |number: f64| number == 0.0 || number.is_normal();
        plain(x) && plain(y) && plain(stored) && operator.of(x, y) == stored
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
                let top = region.top(machine, step)?;
                let at = if below == 0 { top } else { region.below(top)? };
                Some((at, region.size))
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
