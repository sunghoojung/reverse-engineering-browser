//! Where an operation in WebAssembly puts its value, what it can have made it of, and
//! what is often met there.
use super::{
    super::moves::{Holder, Look},
    words::operator_word,
    *,
};
use std::hash::BuildHasher;

/// Steps whose values, and rules by which wrong values, say what is often met.
const POOL_STEPS: usize = 200;
const POOL_RULES: usize = 4000;

impl Reader<'_> {
    /// The stack or the registers that an operation writes to on nearly every run.
    pub(super) fn find_target(&self, runs: &[u32]) -> Option<usize> {
        let regions = self.reading.regions.iter().enumerate();
        let hits = regions.map(|(nth, region)| {
            let wrote = |step: &&u32| {
                let Some(slot) = region.slot(self.machine, self.reading, **step) else {
                    return false;
                };
                let inside = slot..slot + region.size;
                self.machine
                    .events(**step + 1)
                    .any(|event| match self.machine.event(event) {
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
    pub(super) fn fields(&self, region: Option<&Region>) -> (Vec<Field>, Vec<Field>) {
        let whole = Field::whole;
        let reading = self.reading;
        if reading.sealed {
            return (
                reading
                    .scratch
                    .iter()
                    .map(|cell| Field::left(*cell))
                    .collect(),
                Vec::new(),
            );
        }
        if reading.width < 4 {
            let mut slots: Vec<Field> = (1..=3).map(|ahead| whole(ahead, reading.width)).collect();
            slots.push(whole(1, reading.width * 2));
            let mut numbers = slots.clone();
            numbers.push(whole(1, 4));
            return (slots, numbers);
        }
        let main = region
            .and_then(|region| region.field)
            .filter(|field| field.ahead == 0);
        let Some(main) = main else {
            let mut out: Vec<Field> = (1..=3).map(|ahead| whole(ahead, 4)).collect();
            let first = if reading.view.is_whole() {
                0
            } else {
                reading.view.shift + reading.view.width
            };
            let rest = |shift| {
                Field::new(
                    0,
                    4,
                    Cut {
                        shift,
                        width: 32 - shift,
                    },
                )
            };
            out.extend(
                (first..32)
                    .filter(|shift| *shift > 0 && shift % 4 == 0)
                    .map(rest),
            );
            return (out.clone(), out);
        };
        let first = reading.view.shift + reading.view.width;
        let part = |shift, width| Field::new(0, 4, Cut { shift, width });
        let mut slots: Vec<Field> = (first..=32 - main.cut.width)
            .map(|shift| part(shift, main.cut.width))
            .collect();
        // Those that lie as an instruction would be laid out come first.
        let apart = |field: &Field| {
            (i16::from(field.cut.shift) - i16::from(main.cut.shift))
                .rem_euclid(main.cut.width.into())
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
    pub(super) fn sources(
        &self,
        target: Option<usize>,
        tables: Option<&[(usize, i64)]>,
    ) -> Vec<Source> {
        let regions = &self.reading.regions;
        let registers = regions.iter().position(|region| !region.is_stack());
        let named = target.filter(|nth| !regions[*nth].is_stack()).or(registers);
        let (slots, numbers) = self.fields(named.map(|nth| self.region(nth)));
        let mut out = Vec::new();
        // Of an instruction that has no field for it, such as `i++` on a variable.
        out.extend(
            target
                .filter(|nth| !regions[*nth].is_stack())
                .map(Source::Own),
        );
        for (nth, region) in regions.iter().enumerate() {
            if region.is_stack() {
                out.push(Source::Stack(nth, 0));
                out.extend((region.way != 0).then_some(Source::Stack(nth, 1)));
            } else if region.field.is_some() || region.what == What::Variables {
                out.extend(slots.iter().map(|field| Source::Slot(nth, *field)));
            }
        }
        for field in &numbers {
            out.extend([
                Source::Number(*field),
                Source::Signed(*field),
                Source::Biased(*field),
            ]);
        }
        let size = target.map_or(8, |nth| self.region(nth).size);
        match tables {
            Some(tables) => {
                let one = |(pointer, size): &(usize, i64)| {
                    let (pointer, size) = (*pointer, *size);
                    slots
                        .iter()
                        .map(move |field| Source::Table(pointer, size, *field))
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
                        out.extend(
                            numbers
                                .iter()
                                .map(|field| Source::Table(pointer, size, *field)),
                        );
                    }
                    if self.reading.width == 1 {
                        out.extend(
                            (-FIXED..FIXED).map(|nth| Source::Fixed(pointer, size, nth * size)),
                        );
                    }
                }
            }
        }
        out
    }

    pub(super) fn goals(&self, region: usize, runs: &[u32]) -> Vec<(u32, Raw)> {
        let one = |step: &u32| {
            let at = self
                .region(region)
                .slot(self.machine, self.reading, *step)?;
            Some((*step, self.raw(at, self.region(region).size, step + 1)?))
        };
        runs.iter().filter_map(one).collect()
    }

    /// What the sources hold, and what operators make of them, over the whole run.
    pub(super) fn pools(&self) -> Pools {
        let last = self.machine.steps() - 1;
        let sources = self.sources(None, None);
        let read = |step: usize| {
            let one = |source: &Source| self.read(*source, step as u32);
            sources.iter().filter_map(one).collect()
        };
        let table: Vec<Vec<Raw>> = spread(last as usize, POOL_STEPS).map(read).collect();
        let place = |step| Some((0, self.position(step)?, step));
        let mut places: Vec<(u32, i64, u32)> = (0..last).filter_map(place).collect();
        places.sort_unstable();
        places.dedup_by_key(|place| place.1);
        let mut numbers = Pool::default();
        for at in spread(places.len(), POOL_RULES) {
            for source in sources.iter().filter(|source| source.is_number()) {
                if let Some(raw) = self.read(*source, places[at].2) {
                    numbers.add(key(raw));
                }
            }
        }
        Pools {
            one: met(&table),
            two: self.mixed(&table, POOL_RULES),
            numbers,
            places: places.into_iter().map(|place| (place.0, place.1)).collect(),
        }
    }

    /// What operators give that work on any two values of a step.
    pub(super) fn mixed(&self, steps: &[Vec<Raw>], rules: usize) -> Pool {
        let hash = foldhash::fast::FixedState::default();
        let mut out = Pool::default();
        for nth in 0..rules {
            let random = hash.hash_one(nth);
            let nth = |below: usize, bits: u32| (random >> bits) as usize % below.max(1);
            let Some(values) = steps.get(nth(steps.len(), 0)).filter(|one| !one.is_empty()) else {
                continue;
            };
            let (a, b) = (values[nth(values.len(), 16)], values[nth(values.len(), 32)]);
            let operator = OPERATORS[nth(OPERATORS.len(), 48)];
            let is_float = |raw: Raw| raw.1 == 8 && !self.is_tagged(raw);
            if is_float(a) || is_float(b) {
                let number = operator.of(self.float(a), self.float(b));
                out.add(
                    number
                        .to_bits()
                        .wrapping_sub(u64::from(self.view.boxed) << 32),
                );
            } else if let Some(number) = operator.of_half(a.0 as u32, b.0 as u32) {
                out.add(number.into());
            }
        }
        out
    }
}

/// A value as one number, the same for the same.
pub(super) fn key(raw: Raw) -> u64 {
    let small = (-16..=16).contains(&((raw.0 >> 32) as u32 as i32));
    if raw.1 == 8 && !small {
        raw.0
    } else {
        raw.0 & 0xffff_ffff
    }
}

/// How often each value is among those of some steps.
pub(super) fn met(steps: &[Vec<Raw>]) -> Pool {
    let mut out = Pool::default();
    for raw in steps.iter().flatten() {
        out.add(key(*raw));
    }
    out
}

impl Look for Reader<'_> {
    type Source = Source;
    type Value = Raw;
    const ANYWHERE: bool = true;

    fn position(&self, step: u32) -> Option<i64> {
        Number::Cell(self.reading.position).at(self.machine, step)
    }

    fn code(&self, _: u32) -> u32 {
        0
    }

    fn room(&self, code: u32, at: i64) -> i64 {
        self.pools.room(code, at)
    }

    fn shown(&self, at: i64) -> i64 {
        self.reading.address(at)
    }

    fn goals(&self, _: i64) -> Vec<(Source, Holder, Vec<u8>)> {
        let goal = |source: Source| match source {
            Source::Number(field) => {
                let bits = if field.cut.is_whole() {
                    field.width * 8
                } else {
                    field.cut.width
                };
                Some((source, Holder::Number, vec![bits]))
            }
            Source::Slot(..) | Source::Stack(..) => Some((source, Holder::Machine, Vec::new())),
            _ => None,
        };
        let sources = self.sources(None, Some(&[]));
        sources.into_iter().filter_map(goal).collect()
    }

    fn units(&self) -> i64 {
        if self.reading.scale == 1 {
            self.reading.width.into()
        } else {
            1
        }
    }

    fn deciders(&self, _: i64) -> Vec<Source> {
        let mut out = self.sources(None, Some(&[]));
        out.push(Source::Always(0));
        out
    }

    fn loose(&self) -> &[Cell] {
        self.loose
    }

    fn number_in(&self, cell: Cell, step: u32) -> Option<f64> {
        let number = Number::Cell(cell).at(self.machine, step)?;
        Some(f64::from(number as i32))
    }

    fn is_number(&self, source: Source) -> bool {
        source.is_number()
    }

    fn is_given(&self, source: Source) -> bool {
        source.is_number()
    }

    fn names_more(&self, goal: Source, steps: &[u32]) -> bool {
        let Source::Number(goal) = goal else {
            return false;
        };
        let reading = self.reading;
        let bits = |cut: Cut, width: u8| match cut.is_whole() {
            true => u64::MAX >> (64 - 8 * width),
            false => ((1 << cut.width) - 1) << cut.shift,
        };
        (0..=goal.ahead).any(|ahead| {
            // The numbers before the one with the place, and the rest of that.
            let mut own = 0;
            if ahead == 0 {
                own |= bits(reading.view, reading.width);
            }
            if ahead == goal.ahead {
                own |= bits(goal.cut, goal.width);
            }
            let number =
                |step: &u32| reading.number(self.machine, *step, ahead.into(), reading.width);
            let mut numbers = steps.iter().filter_map(number);
            numbers.any(|number| number & !own != 0)
        })
    }

    fn is_near(&self, source: Source) -> bool {
        match source {
            Source::Stack(..) | Source::Always(_) => true,
            Source::Slot(_, field) | Source::Number(field) => field.ahead <= 3,
            _ => false,
        }
    }

    fn is_taken(&self, source: Source, steps: &[u32]) -> bool {
        let Source::Stack(region, 0) = source else {
            return false;
        };
        let region = self.region(region);
        let top = |step| region.top(self.machine, step);
        let less = |step: &u32| {
            let both = top(*step).zip(top(*step + 1));
            both.is_some_and(|(before, after)| (after - before) * region.way < 0)
        };
        steps.iter().all(less)
    }

    fn value(&self, source: Source, step: u32) -> Option<Raw> {
        self.read(source, step)
    }

    fn whole(&self, value: Raw) -> Option<i64> {
        Some(match value.1 {
            0 => value.0 as i64,
            4 => i64::from(value.0 as u32),
            _ => value.0 as i64,
        })
    }

    fn truth_of(&self, value: Raw) -> Option<bool> {
        if value.1 == 8 && !self.is_tagged(value) {
            let number = self.float(value);
            return Some(number != 0.0 && !number.is_nan());
        }
        Some(value.0 as u32 != 0)
    }

    fn is(&self, a: Raw, operator: Operator, b: Raw) -> Option<bool> {
        if self.view.wide == Wide::Whole && a.1 != 4 && b.1 != 4 {
            return Some(operator.of_whole(a.0 as i64, b.0 as i64)? != 0);
        }
        Some(operator.of(self.float(a), self.float(b)) != 0.0)
    }

    fn key_of(&self, value: Raw) -> u64 {
        key(value)
    }

    fn rate(&self, holder: Holder, value: u64) -> f64 {
        match holder {
            Holder::Machine => self.pools.one.rate(value),
            _ => self.pools.numbers.rate(value),
        }
    }

    fn word(&self, source: Source, step: u32) -> String {
        self.source_words(source, step)
    }

    fn operator_word(&self, operator: Operator) -> &'static str {
        operator_word(operator)
    }

    fn stands(&self, source: Source, step: u32) -> Option<Cell> {
        self.cell(self.place(source, step)?.0)
    }

    fn grew(&self, step: u32) -> Option<i64> {
        let depth = |step| self.depth(step);
        Some(depth(step + 1)? - depth(step)?)
    }

    fn deep(&self, below: i64, step: u32) -> Option<Cell> {
        let stack = self.stack()?;
        self.cell(stack.top(self.machine, step)? - below * stack.way * stack.size)
    }
}

impl Reader<'_> {
    /// The stack whose direction is known.
    fn stack(&self) -> Option<&Region> {
        let mut all = self.reading.regions.iter();
        all.find(|region| region.has_top())
    }

    fn depth(&self, step: u32) -> Option<i64> {
        let stack = self.stack()?;
        Some(stack.depth(stack.top(self.machine, step)?))
    }
}
