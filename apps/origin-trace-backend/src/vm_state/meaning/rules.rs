//! Tries every rule on the runs of an instruction, from the simple to the long.
use super::{
    chance::{Pool, Run, SURE, by_chance},
    fits::{Fit, pick},
    keep::{Keeps, possible},
    rivals::{Taken, stacked},
    search::key,
    *,
};
use std::{collections::HashSet, hash::BuildHasher};

/// Fits of one kind that are weighed against each other.
const FITS: usize = 64;
/// Rules by which wrong values, at the runs that are looked at, say what is often met.
const HERE_RULES: usize = 1000;
/// Places up to which two sources can hold the same by chance.
const FEW: usize = 3;
/// The two that an instruction works with in nearly every machine are taken on less
/// than others.
const NEAR: f64 = 0.1;

/// One run of an instruction, with what it stored.
struct Goal {
    step: u32,
    place: u64,
    value: Value,
}

/// A source with what it held at each run.
struct Held {
    source: Source,
    values: Vec<Option<Value>>,
}

struct Search<'a, 'r> {
    reader: &'a Reader<'r>,
    goals: Vec<Goal>,
    /// Places of the program they are at.
    places: usize,
    taken: Taken,
    ways: Keeps,
    /// The same as in the pools, at the runs that are looked at.
    here: [Pool; 2],
    tried: f64,
    guess: Option<(f64, Claim<Rule>)>,
}

impl Reader<'_> {
    pub(super) fn find_rule(&self, target: Target, runs: &[u32], long: i64) -> Option<Claim<Rule>> {
        let goal = |step: &u32| {
            let cell = self.target(target, *step)?;
            Some(Goal {
                step: *step,
                place: self.place_key(*step),
                value: self.identity(cell, *step + 1)?,
            })
        };
        let goals: Vec<Goal> = runs.iter().filter_map(goal).collect();
        if goals.is_empty() {
            return None;
        }
        let hold = |source: Source| Held {
            source,
            values: goals
                .iter()
                .map(|goal| self.read(source, goal.step))
                .collect(),
        };
        let table: Vec<Held> = self
            .sources(Some(target), long)
            .into_iter()
            .map(hold)
            .collect();
        let values: Vec<Value> = goals.iter().map(|goal| goal.value).collect();
        let met: Vec<Vec<Value>> = (0..goals.len())
            .map(|nth| table.iter().filter_map(|held| held.values[nth]).collect())
            .collect();
        let mut here = [Pool::default(), self.mixed(&met, HERE_RULES)];
        for value in met.iter().flatten() {
            here[0].add(key(self, *value));
        }
        let mut search = Search {
            reader: self,
            places: goals
                .iter()
                .map(|goal| goal.place)
                .collect::<HashSet<_>>()
                .len(),
            taken: Taken::new(
                self,
                target == Target::Stack,
                goals.iter().map(|goal| goal.step),
            ),
            goals,
            ways: possible(&values),
            here,
            tried: 0.0,
            guess: None,
        };
        let found = search.run(&table, self.takes_two(runs));
        found.or(search.guess.map(|guess| guess.1))
    }

    /// Whether every run took one more off the stack than it put there.
    fn takes_two(&self, runs: &[u32]) -> bool {
        runs.iter().all(|step| self.grew(*step) == Some(-1))
    }
}

/// Which of the ways a rule of this kind can be kept in.
pub(super) fn ways_of(make: Make) -> Keeps {
    let cuts = Keeps::PLAIN
        .or(Keep::Unsigned)
        .or(Keep::Byte)
        .or(Keep::Half);
    match make {
        Make::One(source) if source.is_number() => Keeps::PLAIN.or(Keep::Signed),
        Make::One(_) => cuts.or(Keep::Signed).or(Keep::Truth).or(Keep::Number),
        Make::Turned(Single::Not, _) => Keeps::PLAIN.or(Keep::Number),
        Make::Turned(Single::Negative, _) => cuts.or(Keep::Signed),
        Make::Turned(Single::Flipped, _) => cuts,
        Make::Two(a, operator, b) => {
            use Operator::*;
            let joined = |source| matches!(source, Source::Joined(_));
            match operator {
                Member => Keeps::PLAIN,
                // No program has four bytes for a number of which one is kept.
                _ if joined(a) || joined(b) => Keeps::PLAIN.or(Keep::Signed).or(Keep::Unsigned),
                _ if operator.compares() => Keeps::PLAIN.or(Keep::Number),
                // These give 32 bits with a sign already.
                Multiply32 | Xor | And | Or | Left | RightSigned => cuts.or(Keep::Truth),
                _ => cuts.or(Keep::Signed).or(Keep::Truth),
            }
        }
    }
}

impl<'t> Search<'_, '_> {
    fn run(&mut self, table: &'t [Held], takes_two: bool) -> Option<Claim<Rule>> {
        let numbers = || table.iter().filter(|held| held.source.is_number());
        let others = || table.iter().filter(|held| !held.source.is_number());
        let one = |held: &'t Held| (Make::One(held.source), [Some(held), None]);
        // What the program has, what the machine held, that cut or turned, and what an
        // operator makes of two.
        if let Some(found) = self.kind(numbers().map(one), Keeps::ALL, 1.0) {
            return Some(found);
        }
        if let Some(found) = self.kind(others().map(one), Keeps::PLAIN, 1.0) {
            return Some(found);
        }
        if let Some(found) = self.kind(others().map(one), Keeps::ALL.without(Keeps::PLAIN), 1.0) {
            return Some(found);
        }
        let turned = SINGLES.into_iter().flat_map(|single| {
            others().map(move |held| (Make::Turned(single, held.source), [Some(held), None]))
        });
        if let Some(found) = self.kind(turned, Keeps::ALL, 1.0) {
            return Some(found);
        }
        // Those an instruction works with in nearly every machine come first.
        let pairs = self.pairs(table);
        let near = |pair: &&Pair| pair.is_near(takes_two);
        let far = |pair: &&Pair| !pair.is_near(takes_two);
        let member = |pair: &Pair<'t>| pair.member.then(|| pair.make(Operator::Member));
        let all = |pair: &Pair<'t>| -> Vec<(Make, [Option<&'t Held>; 2])> {
            let fits = |operator: &Operator| {
                (pair.numbers || pair.texts && *operator == Operator::Add)
                    && !(operator.swaps() && pair.swapped)
            };
            OPERATORS
                .into_iter()
                .filter(|operator| fits(operator))
                .map(|operator| pair.make(operator))
                .collect()
        };
        self.kind(pairs.iter().filter(near).flat_map(all), Keeps::ALL, NEAR)
            .or_else(|| self.kind(pairs.iter().filter_map(member), Keeps::ALL, 1.0))
            .or_else(|| self.kind(pairs.iter().filter(far).flat_map(all), Keeps::ALL, 1.0))
    }

    /// Every two sources an operator can work on.
    fn pairs(&self, table: &'t [Held]) -> Vec<Pair<'t>> {
        let every = |held: &Held, fits: &dyn Fn(Value) -> bool| {
            held.values.iter().all(|value| value.is_some_and(fits))
        };
        let number = |held: &Held| every(held, &|value| self.reader.as_number(value).is_some());
        let text = |held: &Held| every(held, &|value| value.tag() == Tag::Text);
        let holder = |held: &Held| {
            every(held, &|value| {
                matches!(
                    value.tag(),
                    Tag::Text | Tag::Same | Tag::Function | Tag::Outside | Tag::Other
                )
            })
        };
        let kinds: Vec<[bool; 3]> = table
            .iter()
            .map(|held| [number(held), text(held), holder(held)])
            .collect();
        let mut out = Vec::new();
        for (nth, a) in table.iter().enumerate() {
            for (other, b) in table.iter().enumerate() {
                if nth == other || a.source.is_number() && b.source.is_number() {
                    continue;
                }
                let pair = Pair {
                    a,
                    b,
                    numbers: kinds[nth][0] && kinds[other][0],
                    texts: kinds[nth][1] && kinds[other][1],
                    member: kinds[nth][2] && (kinds[other][0] || kinds[other][1]),
                    swapped: other < nth,
                };
                if pair.numbers || pair.texts || pair.member {
                    out.push(pair);
                }
            }
        }
        out
    }

    /// Tries all rules of one kind. The first that cannot be chance is taken, and the
    /// likeliest of the others is kept as a guess. `likely` is how much of a try each
    /// of them counts as.
    fn kind(
        &mut self,
        rules: impl Iterator<Item = (Make, [Option<&'t Held>; 2])>,
        ways: Keeps,
        likely: f64,
    ) -> Option<Claim<Rule>> {
        let mut fits: Vec<Fit<Rule, Source>> = Vec::new();
        for (make, held) in rules {
            let ways = ways.and(self.ways).and(ways_of(make));
            self.tried += f64::from(ways.count()) * likely;
            if let Some(keep) = self.keeps(make, held, ways).first()
                && fits.len() < FITS
            {
                fits.push(Fit {
                    rule: Rule { make, keep },
                    sources: held.map(|held| held.map(|held| held.source)),
                    operator: match make {
                        Make::Two(_, operator, _) => Some(operator),
                        _ => None,
                    },
                    // What was tried before it counts, and what is of its kind.
                    chance: self.chance(held),
                });
            }
        }
        let is_read = |fit: &Fit<Rule, Source>| self.taken.is_read(stacked(fit.sources));
        if fits.iter().any(|fit| fit.chance <= SURE && is_read(fit)) {
            fits.retain(is_read);
        }
        let few = self.places < FEW;
        let (chance, claim) = pick(&fits, self.goals.len(), |a, b| {
            few && self.reads_other(a, b)
        })?;
        if chance <= SURE {
            return Some(claim);
        }
        if self.guess.is_none_or(|guess| chance < guess.0) {
            self.guess = Some((chance, claim));
        }
        None
    }

    /// The ways in which a rule gives what was stored on every run.
    fn keeps(&self, make: Make, held: [Option<&Held>; 2], mut ways: Keeps) -> Keeps {
        let reader = self.reader;
        for (nth, goal) in self.goals.iter().enumerate() {
            if ways.is_none() {
                break;
            }
            let value = |side: usize| held[side].and_then(|held| held.values[nth]);
            let got = match make {
                Make::One(Source::Joined(which)) => {
                    reader.joined(which, goal.step).map(Got::Number)
                }
                Make::One(_) => value(0).map(Got::Value),
                Make::Turned(single, _) => value(0).and_then(|value| reader.turned(single, value)),
                Make::Two(_, operator, _) => value(0)
                    .zip(value(1))
                    .and_then(|(a, b)| reader.combine(a, operator, b, goal.step)),
            };
            let Some(got) = got else { return Keeps::NONE };
            let mut fits = reader.fits(got, goal.value);
            if reader.has_moved(make, goal.step, got, goal.value) {
                fits = Keeps::PLAIN;
            }
            ways = ways.and(fits);
        }
        ways
    }

    /// How many of the rules tried so far would fit as one that reads these does,
    /// without having to do with the value.
    fn chance(&self, held: [Option<&Held>; 2]) -> f64 {
        let reader = self.reader;
        let hash = foldhash::fast::FixedState::default();
        let runs: Vec<Run> = self
            .goals
            .iter()
            .enumerate()
            .map(|(nth, goal)| {
                let read = held.map(|held| Some(key(reader, held?.values[nth]?)));
                Run {
                    place: goal.place,
                    read: hash.hash_one(read),
                    gave: key(reader, goal.value),
                }
            })
            .collect();
        let of_two = held[1].is_some();
        let (pool, here) = if of_two {
            (&self.reader.pools.two, &self.here[1])
        } else {
            (&self.reader.pools.one, &self.here[0])
        };
        // What the rule itself read says nothing of others.
        let own = |value: u64| {
            let read = held[0].filter(|_| !of_two).into_iter();
            let same = |held: &&Option<Value>| held.is_some_and(|held| key(reader, held) == value);
            read.flat_map(|held| &held.values).filter(same).count() as u32
        };
        let rate = |value| pool.rate(value).max(here.share(value, own(value)));
        let (zero, one) = (0f64.to_bits(), 1f64.to_bits());
        let (yes, no) = (Value::new(Tag::True, 0), Value::new(Tag::False, 0));
        let truths = [key(reader, yes), key(reader, no)];
        by_chance(&runs, self.tried, |value| {
            if truths.contains(&value) {
                0.5
            } else if value == zero || value == one {
                rate(value).max(0.2)
            } else {
                rate(value)
            }
        })
    }

    /// Whether two sets of sources stand in different cells on some run.
    fn reads_other(&self, a: [Option<Source>; 2], b: [Option<Source>; 2]) -> bool {
        self.goals.iter().any(|goal| {
            let cells = |sources: [Option<Source>; 2]| {
                sources.map(|source| self.reader.cell(source?, goal.step))
            };
            let (a, b) = (cells(a), cells(b));
            a != b && a != [b[1], b[0]]
        })
    }
}

/// Two sources, and what can be made of them.
struct Pair<'t> {
    a: &'t Held,
    b: &'t Held,
    numbers: bool,
    texts: bool,
    member: bool,
    /// The other way round it was there before.
    swapped: bool,
}

impl<'t> Pair<'t> {
    fn make(&self, operator: Operator) -> (Make, [Option<&'t Held>; 2]) {
        // What was put on the stack first is named first.
        let turned = operator.swaps() && self.a.source == Source::Stack(1);
        let (a, b) = if turned {
            (self.b, self.a)
        } else {
            (self.a, self.b)
        };
        (Make::Two(a.source, operator, b.source), [Some(a), Some(b)])
    }

    /// The two that a stack machine takes off, or registers and numbers that the
    /// first operands name.
    fn is_near(&self, takes_two: bool) -> bool {
        let near = |source: Source| match source {
            Source::Stack(_) => takes_two,
            Source::Register(which) | Source::Number(which) => {
                which.cut.is_whole() && which.ahead <= 3
            }
            _ => false,
        };
        near(self.a.source) && near(self.b.source)
    }
}
