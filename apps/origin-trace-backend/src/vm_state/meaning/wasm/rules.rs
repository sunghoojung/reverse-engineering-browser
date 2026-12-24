//! Tries every rule on the runs of an operation in WebAssembly, from the simple to the
//! long.
use super::{
    super::{
        chance::{Run, SURE, by_chance},
        fits::{Fit, pick},
        moves::Look,
        rivals::Taken,
    },
    search::{key, met},
    *,
};
use std::hash::BuildHasher;

/// Fits of one kind that are weighed against each other.
const FITS: usize = 64;
/// Rules by which wrong values, at the runs that are looked at, say what is often met.
const HERE_RULES: usize = 1000;
/// Places up to which two sources can hold the same by chance.
const FEW: usize = 3;
/// How much less than others a rule may be chance that reads a slot where none was seen.
const OUTSIDE: f64 = 0.01;
/// The two that an operation works with in nearly every machine are taken on less than
/// others.
const NEAR: f64 = 0.1;

/// A source with what it held at each run.
struct Held {
    source: Source,
    values: Vec<Option<Raw>>,
}

type Read<'t> = [Option<&'t Held>; 2];

struct Search<'a, 'r> {
    reader: &'a Reader<'r>,
    goals: &'a [(u32, Raw)],
    /// The place of the program at each of them, and how many there are.
    at: Vec<u64>,
    places: usize,
    taken: Taken,
    here: [Pool; 2],
    tried: f64,
    guess: Option<(f64, Claim<Rule>)>,
}

impl Reader<'_> {
    /// Without tables, a rule that only moves a value. With those that such rules read,
    /// one that makes a new value.
    pub(super) fn find_rule(
        &self,
        region: usize,
        runs: &[u32],
        tables: Option<&[(usize, i64)]>,
    ) -> Option<Claim<Rule>> {
        let goals = self.goals(region, runs);
        if goals.is_empty() {
            return None;
        }
        let hold = |source: Source| Held {
            source,
            values: goals
                .iter()
                .map(|(step, _)| self.read(source, *step))
                .collect(),
        };
        let table: Vec<Held> = self
            .sources(Some(region), tables)
            .into_iter()
            .map(hold)
            .collect();
        let values: Vec<Vec<Raw>> = (0..goals.len())
            .map(|nth| table.iter().filter_map(|held| held.values[nth]).collect())
            .collect();
        let at: Vec<u64> = goals
            .iter()
            .map(|goal| self.position(goal.0).unwrap_or(-1) as u64)
            .collect();
        let mut search = Search {
            reader: self,
            goals: &goals,
            places: at.iter().collect::<HashSet<_>>().len(),
            at,
            taken: Taken::new(
                self,
                self.region(region).is_stack(),
                goals.iter().map(|goal| goal.0),
            ),
            here: [met(&values), self.mixed(&values, HERE_RULES)],
            tried: 0.0,
            guess: None,
        };
        let found = if tables.is_none() {
            search.moved(&table)
        } else {
            // What only moves a value was tried before.
            search.tried = table.len() as f64;
            search.made(&table, runs)
        };
        found.or(search.guess.map(|guess| guess.1))
    }

    /// How often a rule is right, and the runs it is wrong on.
    pub(super) fn check(&self, region: usize, rule: Rule, runs: &[u32]) -> (usize, Vec<u32>) {
        let goals = self.goals(region, runs);
        let count = goals.len();
        let wrong: Vec<u32> = goals
            .into_iter()
            .filter(|(step, goal)| !self.gives(rule, *step, *goal))
            .map(|goal| goal.0)
            .collect();
        (count - wrong.len(), wrong)
    }

    pub(super) fn gives(&self, rule: Rule, step: u32, goal: Raw) -> bool {
        let read = rule
            .sources()
            .map(|source| source.and_then(|source| self.read(source, step)));
        self.makes(rule, read, goal)
    }

    /// Whether a rule makes what was stored of what it read.
    fn makes(&self, rule: Rule, [a, b]: [Option<Raw>; 2], goal: Raw) -> bool {
        let Some(a) = a else { return false };
        match rule {
            Rule::One(_) => match (a.1, goal.1) {
                (0, 8) => {
                    a.0 == goal.0
                        || !self.is_tagged(goal) && self.float(goal) == a.0 as i64 as f64
                        || a.0 as u32 == goal.0 as u32 && self.is_tagged(goal)
                }
                (0, _) => a.0 as u32 == goal.0 as u32,
                _ => a.0 == goal.0,
            },
            Rule::Turned(single, _) if self.view.wide == Wide::Whole && goal.1 == 8 => {
                single.of_whole(a.0 as i64) == goal.0 as i64
            }
            Rule::Turned(single, _) => {
                let got = single.of(self.float(a));
                got == self.float(goal) || goal.1 == 4 && got as i64 as u32 == goal.0 as u32
            }
            Rule::Two(_, operator, _) => b.is_some_and(|b| self.result(a, operator, b, goal)),
        }
    }

    /// Whether a source is a slot that lies outside of what was seen of its region.
    pub(super) fn is_outside(&self, source: Source, step: u32) -> bool {
        let Source::Slot(region, _) = source else {
            return false;
        };
        let region = self.region(region);
        self.place(source, step).is_none_or(|(at, _)| {
            !(region.from..region.to).contains(&at) || (at - region.from) % region.size != 0
        })
    }

    /// Says what the operation of a step wrote, and what of.
    pub(super) fn tell_value(&self, meaning: &Meaning, step: u32, told: &mut Told) {
        let slot = meaning.target.and_then(|region| {
            let at = self.region(region).slot(self.machine, self.reading, step)?;
            Some((region, at))
        });
        let Some((region, at)) = slot else { return };
        let size = self.region(region).size;
        let goal = self.raw(at, size, step + 1);
        let claim = meaning
            .claim
            .filter(|claim| goal.is_some_and(|goal| self.gives(claim.rule, step, goal)));
        let hidden = self
            .reading
            .at(self.machine, step)
            .and_then(|at| meaning.hidden.get(&at))
            .filter(|claim| goal.is_some_and(|goal| self.hidden_gives(claim.rule, step, goal)));
        let is_told = |claim: &Claim<Rule>| claim.sure || hidden.is_none() || !self.reading.sealed;
        if let Some(claim) = claim.filter(is_told) {
            let other = claim
                .other
                .filter(|other| goal.is_some_and(|goal| self.gives(*other, step, goal)));
            told.right = Some(self.words(claim.rule, step));
            told.other = other.map(|other| self.words(other, step));
            told.reads = self.reads(claim.rule, step);
            (told.checks, told.sure) = (claim.checks, claim.sure);
            told.doubted = claim.doubted;
        } else if let Some(claim) = hidden {
            told.right = Some(self.hidden_words(claim.rule, region, step));
            told.other = claim
                .other
                .map(|other| self.hidden_words(other, region, step));
            told.reads = self.hidden_reads(claim.rule, step);
            told.number = claim.rule.number();
            (told.checks, told.sure) = (claim.checks, claim.sure);
        } else {
            told.blank = true;
            // Nothing says that it wrote there at all.
            if self.raw(at, size, step) == goal {
                return;
            }
        }
        told.left = Some(self.slot_words(region, at, step, step + 1));
        told.writes = self.cell(at);
    }
}

impl<'t> Search<'_, '_> {
    fn moved(&mut self, table: &'t [Held]) -> Option<Claim<Rule>> {
        for order in 0..=3 {
            let of_kind = table.iter().filter(|held| held.source.order() == order);
            let rules = of_kind.map(|held| (Rule::One(held.source), [Some(held), None]));
            if let Some(found) = self.kind(rules, 1.0) {
                return Some(found);
            }
        }
        // One value stored each time, which an operation of one byte can have.
        let first = self.goals[0].1;
        let same = self.goals.iter().all(|goal| goal.1 == first);
        if same && self.reader.reading.width == 1 && first.0 >> 32 <= 8 {
            let chance = self.rate(0, key(first), 0).powi(self.places as i32 - 1);
            if chance <= super::super::chance::MAYBE {
                let claim = Claim {
                    rule: Rule::One(Source::Always(first.0 & 0xffff_ffff)),
                    other: None,
                    checks: self.goals.len(),
                    sure: chance <= SURE,
                    doubted: false,
                };
                if claim.sure {
                    return Some(claim);
                }
                if self.guess.is_none_or(|guess| chance < guess.0) {
                    self.guess = Some((chance, claim));
                }
            }
        }
        None
    }

    fn made(&mut self, table: &'t [Held], runs: &[u32]) -> Option<Claim<Rule>> {
        let read = || table.iter().filter(|held| !held.source.is_number());
        let turned = SINGLES.into_iter().flat_map(|single| {
            read().map(move |held| (Rule::Turned(single, held.source), [Some(held), None]))
        });
        if let Some(found) = self.kind(turned, 1.0) {
            return Some(found);
        }
        let reader = self.reader;
        let takes = |source: Source| reader.is_taken(source, runs);
        let stacked = table.iter().any(|held| takes(held.source));
        // The two on top of a stack are what most operators are for, or else what the
        // first fields name.
        let is_near = |a: Source, b: Source| {
            let on = |source| matches!(source, Source::Stack(..));
            if stacked {
                on(a) && on(b)
            } else {
                reader.is_near(a) && reader.is_near(b)
            }
        };
        for near in [true, false] {
            let pairs = table.iter().enumerate().flat_map(|(nth, a)| {
                let others = table.iter().enumerate();
                others.map(move |(other, b)| (nth, a, other, b))
            });
            let rules = pairs
                .filter(|(nth, a, other, b)| {
                    nth != other
                        && !(a.source.is_number() && b.source.is_number())
                        && is_near(a.source, b.source) == near
                })
                .flat_map(|(nth, a, other, b)| {
                    let plain = OPERATORS
                        .into_iter()
                        .filter(|operator| *operator != Operator::Multiply32);
                    plain
                        .filter(move |operator| !(operator.swaps() && other < nth))
                        .map(move |operator| {
                            // The one that was put on the stack first is on the left.
                            let turned =
                                operator.swaps() && matches!(a.source, Source::Stack(_, 0));
                            let (a, b) = if turned { (b, a) } else { (a, b) };
                            let rule = Rule::Two(a.source, operator, b.source);
                            (rule, [Some(a), Some(b)])
                        })
                });
            if let Some(found) = self.kind(rules, if near { NEAR } else { 1.0 }) {
                return Some(found);
            }
        }
        None
    }

    fn kind(
        &mut self,
        rules: impl Iterator<Item = (Rule, Read<'t>)>,
        likely: f64,
    ) -> Option<Claim<Rule>> {
        let mut fits: Vec<Fit<Rule, Source>> = Vec::new();
        for (rule, held) in rules {
            self.tried += likely;
            let read = |nth: usize| held.map(|held| held.and_then(|held| held.values[nth]));
            let mut goals = self.goals.iter().enumerate();
            if fits.len() == FITS
                || !goals.all(|(nth, (_, goal))| self.reader.makes(rule, read(nth), *goal))
            {
                continue;
            }
            let chance = self.chance(held);
            // A slot where none was seen is taken only when nothing else is possible.
            let outside = |source: Source| {
                let mut steps = self.goals.iter().map(|goal| goal.0);
                steps.any(|step| self.reader.is_outside(source, step))
            };
            if chance > SURE * OUTSIDE && rule.sources().into_iter().flatten().any(outside) {
                continue;
            }
            fits.push(Fit {
                rule,
                sources: rule.sources(),
                operator: match rule {
                    Rule::Two(_, operator, _) => Some(operator),
                    _ => None,
                },
                chance,
            });
        }
        let is_read = |fit: &Fit<Rule, Source>| {
            let stacked = self.reader.stacked(fit.sources, self.taken);
            self.taken.is_read(stacked)
        };
        if fits.iter().any(|fit| fit.chance <= SURE && is_read(fit)) {
            fits.retain(is_read);
        }
        let few = self.places < FEW;
        let differ = |a: [Option<Source>; 2], b: [Option<Source>; 2]| {
            few && self.goals.iter().any(|(step, _)| {
                let places = |sources: [Option<Source>; 2]| {
                    sources.map(|source| self.reader.place(source?, *step))
                };
                let (a, b) = (places(a), places(b));
                a != b && a != [b[1], b[0]]
            })
        };
        let (chance, claim) = pick(&fits, self.goals.len(), differ)?;
        if chance <= SURE {
            return Some(claim);
        }
        if self.guess.is_none_or(|guess| chance < guess.0) {
            self.guess = Some((chance, claim));
        }
        None
    }

    /// How often a wrong rule gives a value: one that reads a source, or one that has
    /// an operator. `own` of those that were met here do not count.
    fn rate(&self, two: usize, value: u64, own: u32) -> f64 {
        let pools = self.reader.pools;
        let pool = if two == 1 { &pools.two } else { &pools.one };
        let rate = pool.rate(value).max(self.here[two].share(value, own));
        if value <= 1 { rate.max(0.2) } else { rate }
    }

    fn chance(&self, held: Read) -> f64 {
        let hash = foldhash::fast::FixedState::default();
        let run = |(nth, goal): (usize, &(u32, Raw))| {
            let read = held.map(|held| held.and_then(|held| held.values[nth]).map(key));
            Run {
                place: self.at[nth],
                read: hash.hash_one(read),
                gave: key(goal.1),
            }
        };
        let runs: Vec<Run> = self.goals.iter().enumerate().map(run).collect();
        let two = usize::from(held[1].is_some());
        by_chance(&runs, self.tried, |value| {
            let own = held[0].filter(|_| two == 0).map_or(0, |held| {
                let same = |held: &&Option<Raw>| held.is_some_and(|held| key(held) == value);
                held.values.iter().filter(same).count() as u32
            });
            self.rate(two, value, own)
        })
    }
}
