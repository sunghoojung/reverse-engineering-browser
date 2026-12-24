//! Counting, in the order things were first seen, so that two runs over the same
//! states always say the same.
use super::window::Map;
use std::hash::Hash;

pub struct Tally<K> {
    index: Map<K, usize>,
    pub seen: Vec<(K, u32)>,
}

impl<K> Default for Tally<K> {
    fn default() -> Self {
        Self {
            index: Map::default(),
            seen: Vec::new(),
        }
    }
}

impl<K: Hash + Eq + Copy> Tally<K> {
    pub fn add(&mut self, key: K) -> u32 {
        let at = *self.index.entry(key).or_insert(self.seen.len());
        if at == self.seen.len() {
            self.seen.push((key, 0));
        }
        self.seen[at].1 += 1;
        self.seen[at].1
    }

    pub fn get(&self, key: K) -> u32 {
        self.index.get(&key).map_or(0, |at| self.seen[*at].1)
    }

    pub fn len(&self) -> usize {
        self.seen.len()
    }

    /// The most frequent, the first seen of several.
    pub fn most(&self) -> Option<(K, u32)> {
        self.seen
            .iter()
            .copied()
            .reduce(|a, b| if b.1 > a.1 { b } else { a })
    }
}

impl<K: Hash + Eq + Copy> FromIterator<K> for Tally<K> {
    fn from_iter<I: IntoIterator<Item = K>>(all: I) -> Self {
        let mut tally = Self::default();
        for key in all {
            tally.add(key);
        }
        tally
    }
}

/// How well knowing a group tells the outcome, when each is judged by the others
/// alone: the outcomes told right, and how many there were.
pub fn told<G: Hash + Eq + Copy, O: Hash + Eq + Copy>(all: &[(G, O)]) -> (usize, usize) {
    let mut by: Map<G, Tally<O>> = Map::default();
    for (group, outcome) in all {
        by.entry(*group).or_default().add(*outcome);
    }
    // The two highest counts of a group say which of its outcomes can be told.
    let best: Map<G, (O, u32, u32)> = by
        .iter()
        .map(|(group, tally)| {
            let (first, most) = tally.most().expect("counted");
            let next = tally
                .seen
                .iter()
                .filter(|one| one.0 != first)
                .map(|one| one.1)
                .max();
            (*group, (first, most, next.unwrap_or(0)))
        })
        .collect();
    let hits = all.iter().filter(|(group, outcome)| {
        let (first, most, next) = best[group];
        let mine = by[group].get(*outcome);
        let other = if *outcome == first { next } else { most };
        mine >= 2 && mine > other
    });
    (hits.count(), all.len())
}

/// What `told_elsewhere` found.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Told {
    pub hits: usize,
    pub total: usize,
    /// Different groups.
    pub kinds: usize,
    pub places: usize,
    /// What guessing the usual outcome would have told.
    pub base: usize,
    /// How much better than guessing, as the logarithm of a likelihood ratio.
    pub weight: f64,
}

/// The same between different places of the program: a loop comes back to one place
/// again and again, and any table read there would seem to explain it.
pub fn told_elsewhere<G: Hash + Eq + Copy, O: Hash + Eq + Copy>(
    steps: impl Iterator<Item = (i64, Option<G>, O)>,
) -> Told {
    let mut index: Map<i64, usize> = Map::default();
    let mut places: Vec<(G, Tally<O>)> = Vec::new();
    for (at, group, outcome) in steps {
        let Some(group) = group else { continue };
        let nth = *index.entry(at).or_insert(places.len());
        if nth == places.len() {
            places.push((group, Tally::default()));
        }
        places[nth].1.add(outcome);
    }
    let list: Vec<(G, O)> = places
        .iter()
        .map(|(group, outcomes)| (*group, outcomes.most().expect("counted").0))
        .collect();
    let seen: Tally<G> = list.iter().map(|one| one.0).collect();
    let fair: Vec<(G, O)> = list
        .iter()
        .copied()
        .filter(|one| seen.get(one.0) > 1)
        .collect();
    let (hits, total) = told(&fair);
    let all: Vec<((), O)> = list.iter().map(|one| ((), one.1)).collect();
    let count = list.len().max(1) as f64;
    // Never all of them right or wrong, as if there were one more to come.
    let guess = (told(&all).0 as f64 / count).clamp(0.05, 1.0 - 0.5 / (count + 1.0));
    let rate = if total > 0 {
        hits as f64 / total as f64
    } else {
        0.0
    };
    let part = |n: usize, a: f64, b: f64| if n > 0 { n as f64 * (a / b).ln() } else { 0.0 };
    let weight = if rate > guess {
        part(hits, rate, guess) + part(total - hits, 1.0 - rate, 1.0 - guess)
    } else {
        0.0
    };
    Told {
        hits,
        total,
        kinds: seen.len(),
        places: list.len(),
        base: (guess * total as f64).round() as usize,
        weight,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_tells_only_what_the_others_of_it_did() {
        assert_eq!(told(&[(1, 'a'), (1, 'a'), (2, 'b')]), (2, 3));
        assert_eq!(told(&[(1, 'a'), (1, 'b')]), (0, 2));
        assert_eq!(told(&[(1, 'a'), (1, 'a'), (1, 'b'), (1, 'b')]), (0, 4));
    }

    #[test]
    fn one_place_that_runs_often_counts_once() {
        let steps = (0..90).map(|t| (t % 3, Some(t % 3), t % 3));
        let told = told_elsewhere(steps);
        assert_eq!(
            (told.places, told.kinds, told.total, told.weight),
            (3, 3, 0, 0.0)
        );
        let steps = (0..90).map(|t| (t % 30, Some(t % 3), t % 3));
        let told = told_elsewhere(steps);
        assert_eq!(
            (told.places, told.hits, told.total, told.base),
            (30, 30, 30, 2)
        );
        assert!(told.weight > 30.0);
    }
}
