//! What an operation takes of a program that cannot be read: at each place of it a slot
//! or a number that does not show anywhere.
use super::{
    super::{
        chance::{Run, SURE, by_chance},
        moves::Look,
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
        let steady = self.reading.sealed
            && values.len() >= APART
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
                sure: sure && other.is_none(),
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

    /// A number at each place that with the slot below, by one operator, gives what
    /// was stored: `top = top ^ 1234`.
    fn find_number(&self, region: usize, places: &Map<i64, Goals>) -> Map<i64, Claim<Hidden>> {
        let source = if self.region(region).is_stack() {
            Source::Stack(region, 0)
        } else {
            Source::Own(region)
        };
        let mut tried = 0.0;
        for operator in NUMBERED {
            let mut out: Map<i64, Claim<Hidden>> = Map::default();
            let mut chance = 1.0;
            let all = places.iter().all(|(place, goals)| {
                let read = |(step, goal): &(u32, Raw)| {
                    let whole = goal.1 == 4 || self.is_tagged(*goal);
                    let number = self.read(source, *step)?.0 as u32;
                    whole.then_some((number, goal.0 as u32))
                };
                let Some(read) = goals.iter().map(read).collect::<Option<Vec<_>>>() else {
                    return false;
                };
                let fits = |number: &u32| {
                    let mut all = read.iter();
                    all.all(|(from, to)| operator.of_half(*from, *number) == Some(*to))
                };
                let (mut numbers, count) = numbers(operator, read[0].0, read[0].1);
                let Some(number) = numbers.find(fits) else {
                    return false;
                };
                // The first run is what the number was worked out from.
                let others = read.iter().filter(|one| **one != read[0]);
                let runs: Vec<Run> = others
                    .map(|(from, to)| Run {
                        place: 0,
                        read: (*from).into(),
                        gave: (*to).into(),
                    })
                    .collect();
                if !runs.is_empty() {
                    chance *= by_chance(&runs, count, |value| self.pools.two.rate(value)).min(1.0);
                }
                let claim = Claim {
                    rule: Hidden::With(source, operator, number),
                    other: None,
                    checks: goals.len(),
                    sure: !runs.is_empty(),
                };
                out.insert(*place, claim);
                true
            });
            tried += 1.0;
            if all {
                let sure = chance * tried <= SURE;
                for claim in out.values_mut() {
                    claim.sure &= sure;
                }
                return out;
            }
        }
        Map::default()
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

/// Operators whose second number can be told from the first and the result.
const NUMBERED: [Operator; 6] = [
    Operator::Add,
    Operator::Xor,
    Operator::Multiply,
    Operator::Left,
    Operator::Right,
    Operator::RightSigned,
];

/// The numbers that turn one into the other, and how many there are to try.
fn numbers(operator: Operator, from: u32, to: u32) -> (Box<dyn Iterator<Item = u32>>, f64) {
    match operator {
        Operator::Add => (Box::new(std::iter::once(to.wrapping_sub(from))), 1.0),
        Operator::Xor => (Box::new(std::iter::once(from ^ to)), 1.0),
        Operator::Multiply if from & 1 == 1 => {
            // The number an odd one is multiplied with to be one, a few bits more each time.
            let mut turned = from;
            for _ in 0..5 {
                turned = turned.wrapping_mul(2u32.wrapping_sub(from.wrapping_mul(turned)));
            }
            (Box::new(std::iter::once(to.wrapping_mul(turned))), 1.0)
        }
        Operator::Multiply => (Box::new(0..4096), 4096.0),
        _ => (Box::new(1..32), 31.0),
    }
}
