//! What an operation takes of a program that cannot be read: at each place of it a slot
//! or a number that does not show anywhere.
use super::{
    super::{
        chance::{Run, SURE, by_chance},
        moves::Look,
        rivals::{SAME_VALUES, made_up},
    },
    search::key,
    *,
};

/// Slots that are looked at.
const SLOTS: usize = 256;
/// Places with values of their own, from which on it is no chance that each always
/// had the same.
const APART: usize = 4;

/// What an instruction that cannot be read takes each time.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Hidden {
    Value(u64),
    /// The slot of a region at an address.
    Slot(usize, i64),
    /// What a source held, and a number it does not show.
    With(Source, Operator, u32),
}

impl Hidden {
    /// The number that is worked with and does not show.
    pub(super) fn number(self) -> Option<u32> {
        match self {
            Self::With(_, _, number) => Some(number),
            Self::Value(_) | Self::Slot(..) => None,
        }
    }
}

/// Runs of one place, with what each stored.
type Goals = Vec<(u32, Raw)>;
/// The same as what each read and stored.
type Pairs = Vec<(u32, u32)>;
/// The number of each place, and a second one that would do as well.
type Numbers = Vec<[Option<u32>; 2]>;

impl Reader<'_> {
    /// What each place of a program takes: a slot that held on every run what was
    /// stored, or the same number each time.
    pub(super) fn find_hidden(&self, region: usize, runs: &[u32]) -> Map<i64, Claim<Hidden>> {
        let mut places: Map<i64, Goals> = Map::default();
        for goal in self.goals(region, runs) {
            if let Some(at) = self.reading.at(self.machine, goal.0) {
                places.entry(at).or_default().push(goal);
            }
        }
        // Each place seen once says nothing.
        if runs.len() < 2 * places.len() {
            return Map::default();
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
            .take(SLOTS)
            .collect();
        let is_still = |goals: &Goals| goals.iter().all(|goal| goal.1 == goals[0].1);
        let values: HashSet<Raw> = places.values().map(|goals| goals[0].1).collect();
        // One that works on what was there can have had the same there each time.
        let pushes = || runs.iter().all(|step| self.grew(*step) == Some(1));
        let steady = values.len() >= APART
            && self.region(region).is_stack()
            && pushes()
            && places
                .values()
                .all(|goals| goals.len() > 1 && is_still(goals));
        let mut out: Map<i64, Claim<Hidden>> = Map::default();
        for (place, goals) in &places {
            let still = is_still(goals);
            let held = slots.iter().filter(|(_, at, size)| {
                let mut all = goals.iter();
                all.all(|(step, goal)| self.raw(*at, *size, *step) == Some(*goal))
            });
            let mut held = held.map(|(region, at, _)| Hidden::Slot(*region, *at));
            let (slot, other) = (held.next(), held.next());
            let claim = |rule, other: Option<Hidden>, sure| Claim {
                rule,
                other,
                checks: goals.len(),
                // In a program that can be read, what is taken shows in the instruction.
                sure: sure && other.is_none() && self.reading.sealed,
                doubted: false,
            };
            let claim = match slot {
                _ if still => claim(Hidden::Value(goals[0].1.0), slot, steady),
                Some(slot) => {
                    let chance = self.slot_chance(goals, slots.len());
                    claim(slot, other, chance <= SURE)
                }
                None => return self.find_number(region, &places),
            };
            out.insert(*place, claim);
        }
        out
    }

    fn slot_chance(&self, goals: &Goals, slots: usize) -> f64 {
        let run = |(_, goal): &(u32, Raw)| Run {
            place: 0,
            read: key(*goal),
            gave: key(*goal),
        };
        let runs: Vec<Run> = goals.iter().map(run).collect();
        by_chance(&runs, slots as f64, |value| self.pools.one.rate(value))
    }

    /// A number at each place that with the value that was there before, by one operator,
    /// gives what was stored: `top = top ^ 1234`. When another operator does so at every
    /// place as well, nothing says which it is.
    fn find_number(&self, region: usize, places: &Map<i64, Goals>) -> Map<i64, Claim<Hidden>> {
        let source = if self.region(region).is_stack() {
            Source::Stack(region, 0)
        } else {
            Source::Own(region)
        };
        // What each place read and stored, as whole numbers.
        let mut read: Vec<(i64, Pairs)> = Vec::new();
        for (place, goals) in places {
            let one = |(step, goal): &(u32, Raw)| {
                let whole = goal.1 == 4 || self.is_tagged(*goal);
                let number = self.read(source, *step)?.0 as u32;
                whole.then_some((number, goal.0 as u32))
            };
            let Some(pairs) = goals.iter().map(one).collect::<Option<Vec<_>>>() else {
                return Map::default();
            };
            read.push((*place, pairs));
        }
        let mut fits: Vec<(Operator, Numbers, bool)> = Vec::new();
        for (tried, operator) in (1..).zip(NUMBERED) {
            let numbers = read.iter().map(|(_, pairs)| numbers(operator, pairs));
            let Some(numbers) = numbers.collect::<Option<Numbers>>() else {
                continue;
            };
            let chance: f64 = read
                .iter()
                .map(|(_, pairs)| self.number_chance(operator, pairs))
                .product();
            fits.push((operator, numbers, chance * f64::from(tried) <= SURE));
        }
        // Those behind the first are looked at for whether they fit too, but say little
        // when they are alone.
        let first = fits.iter().find(|fit| fit.2).or(fits.first());
        let Some((operator, numbers, sure)) = first.filter(|fit| !is_loose(fit.0)) else {
            return Map::default();
        };
        let is_same = |other: &[[Option<u32>; 2]], its: Operator| {
            numbers.iter().zip(other).all(|(own, other)| {
                (0..SAME_VALUES).all(|nth| {
                    let value = made_up((region as u32, Part::Itself), nth) as u32;
                    let give = |operator: Operator, number: Option<u32>| {
                        operator.of_half(value, number.unwrap_or(0))
                    };
                    give(*operator, own[0]) == give(its, other[0])
                })
            })
        };
        let rival = fits.iter().find(|fit| !is_same(&fit.1, fit.0));
        let with =
            |operator, number: Option<u32>| Hidden::With(source, operator, number.unwrap_or(0));
        let mut out = Map::default();
        for (nth, (place, pairs)) in read.iter().enumerate() {
            let [number, second] = numbers[nth];
            let rival = rival.map(|(operator, numbers, _)| with(*operator, numbers[nth][0]));
            let other = second.map(|second| with(*operator, Some(second))).or(rival);
            let claim = Claim {
                rule: with(*operator, number),
                other,
                checks: pairs.len(),
                // The first run is what the number was worked out from.
                sure: *sure
                    && self.reading.sealed
                    && other.is_none()
                    && pairs.iter().any(|pair| *pair != pairs[0]),
                doubted: false,
            };
            out.insert(*place, claim);
        }
        out
    }

    /// How likely it is that a wrong operator gives what one place stored.
    fn number_chance(&self, operator: Operator, pairs: &Pairs) -> f64 {
        let others = pairs.iter().filter(|one| **one != pairs[0]);
        let run = |(from, to): &(u32, u32)| Run {
            place: 0,
            read: (*from).into(),
            gave: (*to).into(),
        };
        let runs: Vec<Run> = others.map(run).collect();
        if runs.is_empty() {
            return 1.0;
        }
        let count = match operator {
            Operator::Multiply if pairs[0].0 & 1 == 0 => f64::from(FACTORS),
            Operator::Left | Operator::Right | Operator::RightSigned => 31.0,
            _ => 1.0,
        };
        by_chance(&runs, count, |value| self.pools.two.rate(value)).min(1.0)
    }

    pub(super) fn hidden_gives(&self, rule: Hidden, step: u32, goal: Raw) -> bool {
        match rule {
            Hidden::Value(value) => value == goal.0,
            Hidden::Slot(region, at) => self.raw(at, self.region(region).size, step) == Some(goal),
            Hidden::With(source, operator, number) if goal.1 == 4 || self.is_tagged(goal) => {
                let from = self.read(source, step).map(|from| from.0 as u32);
                from.and_then(|from| operator.of_half(from, number)) == Some(goal.0 as u32)
            }
            Hidden::With(..) => false,
        }
    }

    pub(super) fn hidden_words(&self, rule: Hidden, region: usize, step: u32) -> String {
        match rule {
            Hidden::Value(value) => {
                let width = if self.region(region).size >= 8 { 8 } else { 4 };
                self.raw_words(Raw(value, width))
            }
            Hidden::With(source, operator, number) => {
                let source = self.source_words(source, step);
                format!("{source} {} {}", operator.word(), number as i32)
            }
            Hidden::Slot(region, at) => self.slot_words(region, at, step, step),
        }
    }

    pub(super) fn hidden_reads(&self, rule: Hidden, step: u32) -> Vec<Cell> {
        let cell = match rule {
            Hidden::Value(_) => None,
            Hidden::With(source, ..) => self.stands(source, step),
            Hidden::Slot(_, at) => self.cell(at),
        };
        cell.into_iter().collect()
    }
}

/// Operators whose second number can be told from the first and the result, those that
/// are named first. Of the last two only some bits of the number can be told.
const NUMBERED: [Operator; 8] = [
    Operator::Add,
    Operator::Xor,
    Operator::Multiply,
    Operator::Left,
    Operator::Right,
    Operator::RightSigned,
    Operator::And,
    Operator::Or,
];

/// Whether an operator leaves bits of its number open.
fn is_loose(operator: Operator) -> bool {
    matches!(operator, Operator::And | Operator::Or)
}

/// Numbers that an even value is tried to be multiplied with.
const FACTORS: u32 = 4096;

/// The number that turns the first of each pair into the second, and another one that
/// does so as well.
fn numbers(operator: Operator, pairs: &Pairs) -> Option<[Option<u32>; 2]> {
    let (from, to) = pairs[0];
    let all: Box<dyn Iterator<Item = u32>> = match operator {
        Operator::Add => Box::new(std::iter::once(to.wrapping_sub(from))),
        Operator::Xor => Box::new(std::iter::once(from ^ to)),
        Operator::And => Box::new(std::iter::once(
            !pairs.iter().fold(0, |bits, (from, to)| bits | from & !to),
        )),
        Operator::Or => Box::new(std::iter::once(
            pairs.iter().fold(0, |bits, (from, to)| bits | to & !from),
        )),
        Operator::Multiply if from & 1 == 1 => {
            // The number an odd one is multiplied with to be one, a few bits more each time.
            let mut turned = from;
            for _ in 0..5 {
                turned = turned.wrapping_mul(2u32.wrapping_sub(from.wrapping_mul(turned)));
            }
            Box::new(std::iter::once(to.wrapping_mul(turned)))
        }
        Operator::Multiply => Box::new(0..FACTORS),
        _ => Box::new(1..32),
    };
    let mut fits = all.filter(|number| {
        let mut all = pairs.iter();
        all.all(|(from, to)| operator.of_half(*from, *number) == Some(*to))
    });
    let first = fits.next()?;
    Some([Some(first), fits.next()])
}
