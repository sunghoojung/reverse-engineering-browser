//! Which rule in WebAssembly gives what an operation wrote, tried from the simple to the long.
use super::*;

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
                out.extend([Source::Stack(nth, 0), Source::Stack(nth, 1)]);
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

    pub(super) fn find_one(&self, region: usize, runs: &[u32]) -> Option<(Rule, usize)> {
        let goals = self.goals(region, runs);
        let distinct = goals
            .iter()
            .map(|goal| goal.1)
            .collect::<HashSet<_>>()
            .len();
        let first = *goals.first()?;
        let mut ones: Vec<Source> = self
            .sources(Some(region), None)
            .into_iter()
            .filter(|source| {
                goals
                    .iter()
                    .all(|(step, goal)| self.gives(Rule::One(*source), *step, *goal))
            })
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

    pub(super) fn find_two(
        &self,
        region: usize,
        runs: &[u32],
        tables: &[(usize, i64)],
    ) -> Option<(Rule, usize)> {
        let goals = self.goals(region, runs);
        let distinct = goals
            .iter()
            .map(|goal| goal.1)
            .collect::<HashSet<_>>()
            .len();
        if distinct < 2 || goals.len() < 3 {
            return None;
        }
        let read = || {
            self.sources(Some(region), Some(tables))
                .into_iter()
                .filter(|one| !one.is_number())
        };
        for single in SINGLES {
            let gives = |source: &Source| {
                goals
                    .iter()
                    .all(|(step, goal)| self.gives(Rule::Turned(single, *source), *step, *goal))
            };
            if let Some(source) = read().find(gives) {
                return Some((Rule::Turned(single, source), goals.len()));
            }
        }
        self.find_pair(
            &goals,
            Some(region),
            tables,
            &OPERATORS,
            |a, operator, b, goal| self.result(a, operator, b, *goal),
        )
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
                let read: Option<Vec<Raw>> = goals
                    .iter()
                    .map(|(step, _)| self.read(source, *step))
                    .collect();
                Some((source, read?))
            })
            .collect();
        // The two on top of a stack first: that is what most operators are for.
        let stacked =
            |a: Source, b: Source| matches!((a, b), (Source::Stack(..), Source::Stack(..)));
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

    pub(super) fn gives(&self, rule: Rule, step: u32, goal: Raw) -> bool {
        match rule {
            Rule::One(source) => {
                let Some(read) = self.read(source, step) else {
                    return false;
                };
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
    pub(super) fn find_hidden(&self, region: usize, runs: &[u32]) -> (Map<i64, Hidden>, usize) {
        let mut places: Map<i64, Vec<(u32, Raw)>> = Map::default();
        for goal in self.goals(region, runs) {
            if let Some(at) = self.reading.at(self.machine, goal.0) {
                places.entry(at).or_default().push(goal);
            }
        }
        let slots = self
            .reading
            .regions
            .iter()
            .enumerate()
            .filter(|(_, one)| !one.is_stack());
        let slots: Vec<(usize, i64, i64)> = slots
            .flat_map(|(nth, one)| {
                (one.from..one.to)
                    .step_by(one.size as usize)
                    .map(move |at| (nth, at, one.size))
            })
            .take(256)
            .collect();
        let mut out: Map<i64, Hidden> = Map::default();
        let mut checks = 0;
        for (place, goals) in &places {
            let still = goals.iter().all(|goal| goal.1 == goals[0].1);
            let slot = slots.iter().find(|(_, at, size)| {
                goals
                    .iter()
                    .all(|(step, goal)| self.raw(*at, *size, *step) == Some(*goal))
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
        if checks < 2 * places.len() {
            Default::default()
        } else {
            (out, checks)
        }
    }

    /// A number at each place that with the slot below, by one operator, gives what
    /// was stored: `top = top ^ 1234`.
    fn find_number(
        &self,
        region: usize,
        places: &Map<i64, Vec<(u32, Raw)>>,
    ) -> (Map<i64, Hidden>, usize) {
        let source = if self.region(region).is_stack() {
            Source::Stack(region, 0)
        } else {
            Source::Own(region)
        };
        for operator in NUMBERED {
            let mut out: Map<i64, Hidden> = Map::default();
            let mut checks = 0;
            let all = places.iter().all(|(place, goals)| {
                let read = |(step, goal): &(u32, Raw)| {
                    let whole = goal.1 == 4 || is_tagged(*goal);
                    let number = self.read(source, *step)?.0 as u32;
                    whole.then_some((number, goal.0 as u32))
                };
                let Some(goals) = goals.iter().map(read).collect::<Option<Vec<_>>>() else {
                    return false;
                };
                let fits = |number: &u32| {
                    goals
                        .iter()
                        .all(|(from, to)| operator.of_half(*from, *number) == Some(*to))
                };
                let Some(number) = numbers(operator, goals[0].0, goals[0].1).find(fits) else {
                    return false;
                };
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
    pub(super) fn both_ways(&self, runs: &[u32], usual: i64) -> Option<Vec<(u32, bool)>> {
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
            some_of(&ways[usize::from(jumped)], RUNS / 2)
                .into_iter()
                .map(move |step| (step, jumped))
        };
        Some(some(true).chain(some(false)).collect())
    }

    /// What says whether an instruction jumps: a value that is not zero, or two
    /// values compared.
    pub(super) fn find_condition(
        &self,
        jumped: &[(u32, bool)],
        tables: &[(usize, i64)],
    ) -> Option<(Rule, bool)> {
        let count = jumped.iter().filter(|one| one.1).count();
        let sources = self
            .sources(None, Some(tables))
            .into_iter()
            .filter(|source| !source.is_number());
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
            let gives = |a: Raw, operator, b: Raw, jumped: &bool| {
                self.compare(a, operator, b) == (*jumped == when)
            };
            let compared = [Operator::Equal, Operator::Less];
            Some((
                self.find_pair(jumped, None, tables, &compared, gives)?,
                when,
            ))
        })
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
