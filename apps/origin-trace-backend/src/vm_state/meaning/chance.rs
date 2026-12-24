//! Whether a rule can have fitted by chance.
//!
//! Thousands of rules are tried, so some fit a few small numbers whatever the
//! instruction did. How many would is estimated here, from how often wrong rules give
//! each of the stored values. A run that says nothing new does not count: the same
//! place that reads and stores the same again, or one more time the same value.
use crate::vm_state::finder::window::Map;

/// Wrong rules expected to fit up to which a rule is told as what happened, and up to
/// which it is worth telling as a guess.
pub const SURE: f64 = 0.001;
pub const MAYBE: f64 = 0.5;

/// How often each value is met among those that wrong rules give.
#[derive(Default)]
pub struct Pool {
    seen: Map<u64, u32>,
    total: u32,
}

impl Pool {
    pub fn add(&mut self, value: u64) {
        *self.seen.entry(value).or_default() += 1;
        self.total += 1;
    }

    /// The share of a value without so many of them that are not counted.
    pub fn share(&self, value: u64, without: u32) -> f64 {
        let seen = self.seen.get(&value).copied().unwrap_or(0);
        f64::from(seen.saturating_sub(without)) / f64::from(self.total.max(1))
    }

    pub fn rate(&self, value: u64) -> f64 {
        let seen = self.seen.get(&value).copied().unwrap_or(0);
        (f64::from(seen) + 0.5) / (f64::from(self.total) + 1.0)
    }
}

/// What wrong rules give, and where the program was seen.
#[derive(Default)]
pub struct Pools {
    /// What the sources hold.
    pub one: Pool,
    /// What two of them give.
    pub two: Pool,
    /// The numbers of the instructions, those of each place once.
    pub numbers: Pool,
    /// Every place that ran, with the number of its program.
    pub places: Vec<(u32, i64)>,
}

impl Pools {
    /// The numbers up to the next place that ran are those an instruction can have.
    pub fn room(&self, code: u32, at: i64) -> i64 {
        let next = self.places.partition_point(|place| *place <= (code, at));
        match self.places.get(next) {
            Some((of, place)) if *of == code => place - at,
            _ => i64::MAX,
        }
    }
}

/// A run on which a rule was right.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Run {
    /// Where in the program the instruction stands.
    pub place: u64,
    /// What the rule read, as one number.
    pub read: u64,
    /// What it gave.
    pub gave: u64,
}

fn factorial(number: usize) -> f64 {
    (2..=number).map(|one| (one as f64).ln()).sum()
}

/// How likely it is that values come in the order they did, given how often each did.
fn order(counts: impl Iterator<Item = usize>) -> f64 {
    let (mut all, mut kinds, mut sum) = (0, 0, 0.0);
    for count in counts {
        all += count;
        kinds += 1;
        sum += factorial(count);
    }
    (sum + factorial(kinds) - factorial(all)).min(0.0)
}

/// How many of `tried` rules would fit all of these runs if none had to do with what
/// was stored. `rate` says how often a wrong rule gives a value.
pub fn by_chance(runs: &[Run], tried: f64, rate: impl Fn(u64) -> f64) -> f64 {
    let mut kinds: Map<u64, usize> = Map::default();
    let mut places: Map<u64, Map<u64, usize>> = Map::default();
    let mut known: std::collections::HashSet<Run> = Default::default();
    for run in runs {
        *kinds.entry(run.gave).or_default() += usize::from(known.insert(*run));
        *places
            .entry(run.place)
            .or_default()
            .entry(run.gave)
            .or_default() += 1;
    }
    let values: f64 = kinds.keys().map(|value| rate(*value).ln()).sum();
    // Told by what differs between the runs, or by when it changed at one place.
    let apart = order(kinds.values().copied());
    let turns: f64 = places
        .values()
        .map(|place| order(place.values().copied()))
        .sum();
    tried * (values + apart.min(turns)).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(all: impl Iterator<Item = (u64, u64, u64)>) -> Vec<Run> {
        all.map(|(place, read, gave)| Run { place, read, gave })
            .collect()
    }

    #[test]
    fn the_same_again_proves_nothing() {
        let same = runs((0..60).map(|_| (4, 13, 13)));
        assert!((by_chance(&same, 10.0, |_| 0.01) - 0.1).abs() < 1e-9);
        // Whatever it read, it always gave 1.
        let always = runs((0..60).map(|nth| (4, nth, 1)));
        assert!((by_chance(&always, 10.0, |_| 0.1) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn many_values_or_many_turns_are_no_chance() {
        let values = runs((0..4).map(|nth| (nth, nth, nth * 7)));
        assert!(by_chance(&values, 5000.0, |_| 0.01) < SURE);
        let random = [1, 0, 0, 1, 1, 0, 1, 0, 0, 1, 0, 1, 1, 0, 0, 1u64];
        let few = runs((0..).zip(random).take(8).map(|(nth, bit)| (4, nth, bit)));
        assert!(by_chance(&few, 5000.0, |_| 0.2) > MAYBE);
        let bits = runs((0..64).map(|nth| (4, nth, random[nth as usize % 16])));
        assert!(by_chance(&bits, 5000.0, |_| 0.2) < SURE);
    }

    #[test]
    fn a_loop_that_ended_once_is_told_by_when_it_did() {
        // One value for all turns but the last.
        let turns = |count: u64| {
            runs((0..=count).map(move |nth| (4, u64::from(nth == count), u64::from(nth == count))))
        };
        let chance = |count| by_chance(&turns(count), 0.05, |_| 0.5);
        assert!(chance(40) < SURE && chance(5) > SURE);
    }
}
