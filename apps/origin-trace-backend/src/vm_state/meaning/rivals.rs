//! Whether another rule would have given the same on every run and says something else.
//!
//! A register that was 0 all the time does not show in a sum, and `& 255` does not
//! show on small numbers. The rule that was taken is then right on every run and need
//! not be what the instruction does. So those that an instruction of this shape can
//! have are tried too, however likely each of them is.
use super::{keep::Keeps, moves::Look, *};
use crate::vm_state::spread::spread;
use std::hash::BuildHasher;

/// What the handler can keep of a number without saying so in the program.
pub(super) const MASKS: [u32; 9] = [1, 3, 7, 15, 31, 63, 127, 255, 65535];
/// And of a sum or a product, in a machine of numbers with 8 or 16 bits.
const KEPT: [(i64, Keep); 2] = [(255, Keep::Byte), (65535, Keep::Half)];
/// Runs, and values made up for each of them, that show whether two rules say the same.
pub(super) const SAME_RUNS: usize = 6;
pub(super) const SAME_VALUES: u64 = 12;
/// Registers that are looked at for one that held the same.
const SLOTS: u64 = 256;
/// Places at which a number of an instruction is 0 when it is probably not used.
const PLACES: usize = 3;

/// The bits of what an operator gave that a handler can keep and that were always enough
/// for it. That it keeps no more shows only where there are more.
pub(super) fn enough(
    operator: Operator,
    mut gave: impl Iterator<Item = Option<i64>>,
) -> Option<Keep> {
    use Operator::{Add, Left, Multiply, Multiply32, Subtract};
    let grows = matches!(operator, Add | Subtract | Multiply | Multiply32 | Left);
    let most = || gave.try_fold(0, |most, one| Some(one.filter(|one| *one >= 0)?.max(most)));
    let most = grows.then(most).flatten()?;
    let mut kept = KEPT.into_iter();
    kept.find(|(mask, _)| most <= *mask).map(|one| one.1)
}

/// Something a cell could hold, always the same for one cell and one try: small, large
/// or in between, so that rules that differ show it.
pub(super) fn made_up(cell: Cell, nth: u64) -> i64 {
    let at = match cell.1 {
        Part::Item(at) => at,
        Part::Itself => u64::MAX,
        Part::Length => u64::MAX - 1,
    };
    let random = foldhash::fast::FixedState::default().hash_one((cell.0, at, nth));
    let number = (random >> 8) as i64;
    match random % 10 {
        0..3 => number % 300 - 20,
        3..6 => i64::from(number as i32),
        _ => number % 70_000 - 1000,
    }
}

/// What speaks against a rule that is right on every run.
pub(super) enum Doubt<R> {
    /// This one is as well.
    Rule(R),
    /// What it read stood at another place too, and nothing says which was meant; or it
    /// is on a stack and stays there, and an instruction takes off what it works on; or a
    /// sum was never more than fits into a few bits, and only those can be kept.
    Elsewhere,
}

/// How many values an instruction takes off the stack, or 0 when that is not the same
/// each time.
#[derive(Clone, Copy)]
pub(super) struct Taken(pub u64);

impl Taken {
    pub fn new<L: Look>(look: &L, puts: bool, mut runs: impl Iterator<Item = u32>) -> Self {
        let mut takes = |step: u32| look.grew(step).map(|grew| i64::from(puts) - grew);
        let first = runs.next().and_then(&mut takes);
        let same = runs.all(|step| takes(step) == first);
        Self(first.filter(|_| same).unwrap_or(0).try_into().unwrap_or(0))
    }

    /// Whether a rule reads all of these, counted from the top, and nothing below them.
    /// That is what an instruction takes them off for. Another rule that fits as well, as
    /// what it took off had just been put there, says less.
    pub fn is_read(self, reads: [Option<u64>; 2]) -> bool {
        self.0 > 0
            && (1..=self.0).all(|nth| reads.contains(&Some(nth)))
            && reads.iter().flatten().all(|nth| *nth <= self.0)
    }
}

/// Whether an instruction takes so many values off the stack. One that works on a value
/// takes it off. What stands there for others is of an earlier instruction or of none,
/// and often 0. `puts` says whether it leaves its own there.
pub(super) fn is_used<L: Look>(look: &L, puts: bool, nth: u64, runs: &[u32]) -> bool {
    let takes = |step: &u32| look.grew(*step).map(|grew| i64::from(puts) - grew);
    runs.iter().all(|step| takes(step) >= Some(nth as i64))
}

/// Which values of the stack some sources are, counted from the top.
pub(super) fn stacked(sources: [Option<Source>; 2]) -> [Option<u64>; 2] {
    sources.map(|source| match source? {
        Source::Stack(nth) => Some(nth),
        Source::TableAtTop(_) => Some(1),
        _ => None,
    })
}

impl Reader<'_> {
    /// Looks for one that fits these runs, and then all of them.
    pub(super) fn doubt(
        &self,
        rule: Rule,
        target: Target,
        (runs, all): (&[u32], &[u32]),
        long: i64,
    ) -> Option<Doubt<Rule>> {
        let goal = |step: &u32| {
            let cell = self.target(target, *step)?;
            Some((*step, self.identity(cell, *step + 1)?))
        };
        let goals: Vec<(u32, Value)> = runs.iter().filter_map(goal).collect();
        let fits = |make: Make| {
            let first = self.keeps_of(make, goals[0].0, goals[0].1);
            let all = goals[1..].iter().try_fold(first, |keeps, (step, goal)| {
                Some(keeps.and(self.keeps_of(make, *step, *goal))).filter(|keeps| !keeps.is_none())
            });
            Some(Rule {
                make,
                keep: all?.first()?,
            })
        };
        let taken = Taken::new(self, target == Target::Stack, runs.iter().copied());
        let is_worse = |other: Rule| {
            taken.is_read(stacked(rule.make.sources()))
                && !taken.is_read(stacked(other.make.sources()))
        };
        let is_rival = |other: &Rule| {
            !is_worse(*other)
                && !self.is_same(rule, *other, &goals)
                && self.is_right(*other, target, all)
        };
        let is_left = |source: Source| {
            matches!(source, Source::Stack(nth)
                if !is_used(self, target == Target::Stack, nth, runs))
        };
        let gave = |step: &u32| goal(step)?.1.as_whole();
        if goals.is_empty() {
            return None;
        }
        if let Make::Two(a, operator, b) = rule.make {
            if is_left(a) || is_left(b) {
                return Some(Doubt::Elsewhere);
            }
            // A number that counts on its own is no sum of the program.
            let is_sum = !matches!(target, Target::Single(_))
                && matches!(rule.keep, Keep::Plain | Keep::Signed | Keep::Unsigned);
            let keep = is_sum.then(|| enough(operator, all.iter().map(gave)));
            if let Some(keep) = keep.flatten() {
                return Some(Doubt::Rule(Rule { keep, ..rule }));
            }
        }
        let cut = self.cut(rule, target, runs).into_iter().flatten();
        let mut others = cut.chain(self.others(rule, (target, runs), long).filter_map(fits));
        if let Some(other) = others.find(is_rival) {
            return Some(Doubt::Rule(other));
        }
        self.stands_elsewhere(rule, all).then_some(Doubt::Elsewhere)
    }

    /// Whether a rule puts a value on the stack as it is, or takes one off. Every machine
    /// with a stack has instructions for that, and these keep all of it.
    fn is_put(&self, rule: Rule, target: Target, runs: &[u32]) -> bool {
        let Make::One(source) = rule.make else {
            return false;
        };
        let puts = |step: &u32| target == Target::Stack && self.grown(*step) == Some(1);
        rule.keep == Keep::Plain && (runs.iter().all(puts) || self.is_taken(source, runs))
    }

    /// The same with only some bits of it kept, for a rule that copies a value.
    fn cut(&self, rule: Rule, target: Target, runs: &[u32]) -> Option<[Rule; 2]> {
        let is_copy = matches!(rule.make, Make::One(source) if !source.is_number());
        let is_cut = is_copy && rule.keep == Keep::Plain && !self.is_put(rule, target, runs);
        is_cut.then(|| KEPT.map(|(_, keep)| Rule { keep, ..rule }))
    }

    /// Whether a number of an instruction has no part in what it works out: one that is
    /// always 0 is not used, and one that names the register it writes is used for that.
    fn is_idle(&self, source: Source, target: Target, runs: &[u32]) -> bool {
        let Source::Number(which) = source else {
            return false;
        };
        target == Target::Register(which)
            || runs
                .iter()
                .all(|step| self.operand(which, *step) == Some(0))
    }

    /// What an instruction of this shape can do.
    fn others(
        &self,
        rule: Rule,
        (target, runs): (Target, &[u32]),
        long: i64,
    ) -> impl Iterator<Item = Make> {
        let mut all = self.sources(Some(target), long);
        // One that is only maybe state has what is left of other instructions.
        let is_loose = |place: u32| self.parts.singles.contains(&(place, true));
        all.retain(|source| !matches!(source, Source::Single(place) if is_loose(*place)));
        let is_own = |source: Source| matches!((source, target), (Source::Register(a), Target::Register(b)) if a == b);
        let near: Vec<Source> = all
            .iter()
            .copied()
            .filter(|source| {
                self.is_near(*source) || is_own(*source) || matches!(source, Source::Single(_))
            })
            .filter(|source| match source {
                Source::Stack(nth) => is_used(self, target == Target::Stack, *nth, runs),
                _ => !self.is_idle(*source, target, runs),
            })
            .collect();
        let is_put = self.is_put(rule, target, runs);
        let operators = OPERATORS.into_iter().filter(move |operator| {
            !is_put || matches!(operator, Operator::Add | Operator::Subtract)
        });
        let ones = all.into_iter().flat_map(|source| {
            let turned = SINGLES.map(|single| Make::Turned(single, source));
            let turned = turned.into_iter().filter(move |_| !source.is_number());
            std::iter::once(Make::One(source)).chain(turned)
        });
        let masked = match rule.make {
            Make::Two(source, Operator::And | Operator::Rest, _) => Some(source),
            _ => None,
        };
        let masks = masked.into_iter().flat_map(|source| {
            MASKS.map(|mask| Make::Two(source, Operator::And, Source::Always(mask)))
        });
        let pairs = near.clone().into_iter().flat_map(move |a| {
            let (others, operators) = (near.clone().into_iter(), operators.clone());
            others
                .filter(move |b| *b != a && !(a.is_number() && b.is_number()))
                .flat_map(move |b| {
                    let operators = operators.clone();
                    operators.map(move |operator| Make::Two(a, operator, b))
                })
        });
        ones.chain(masks).chain(pairs)
    }

    fn keeps_of(&self, make: Make, step: u32, goal: Value) -> Keeps {
        let Some(got) = self.make(make, step) else {
            return Keeps::NONE;
        };
        if self.has_moved(make, step, got, goal) {
            return Keeps::PLAIN;
        }
        self.fits(got, goal).and(rules::ways_of(make))
    }

    fn is_right(&self, rule: Rule, target: Target, runs: &[u32]) -> bool {
        runs.iter().all(|step| {
            let goal = self
                .target(target, *step)
                .and_then(|cell| self.identity(cell, *step + 1));
            goal.is_none_or(|goal| goal.holds() || self.gives(rule, *step, goal))
        })
    }

    /// Whether two rules say the same, whatever the machine holds.
    fn is_same(&self, a: Rule, b: Rule, goals: &[(u32, Value)]) -> bool {
        spread(goals.len(), SAME_RUNS).all(|nth| {
            let step = goals[nth].0;
            (0..SAME_VALUES).all(|nth| {
                let (a, b) = (self.imagine(a, step, nth), self.imagine(b, step, nth));
                a.is_some() && a == b
            })
        })
    }

    /// What a rule would give if the machine held something else, and whether that is a
    /// yes or no.
    fn imagine(&self, rule: Rule, step: u32, nth: u64) -> Option<(bool, u64)> {
        let value = |source: Source| match self.cell(source, step) {
            Some(cell) if !matches!(source, Source::Table(..)) => Some(made_up(cell, nth) as f64),
            _ => match source {
                Source::Joined(which) => self.joined(which, step),
                _ => self.as_number(self.read(source, step)?),
            },
        };
        let (truth, number) = match rule.make {
            Make::One(source) => (false, value(source)?),
            Make::Turned(single, source) => (single == Single::Not, single.of(value(source)?)),
            Make::Two(a, Operator::Member, b) => {
                let hash = foldhash::fast::FixedState::default();
                let both = [value(a)?.to_bits(), value(b)?.to_bits()];
                (false, f64::from(hash.hash_one(both) as u32))
            }
            // The two differ only where a product has more than 53 bits.
            Make::Two(a, Operator::Multiply, b) => {
                (false, Operator::Multiply32.of(value(a)?, value(b)?))
            }
            Make::Two(a, operator, b) => (operator.compares(), operator.of(value(a)?, value(b)?)),
        };
        let bits = int(number);
        let yes = number != 0.0 && !number.is_nan();
        let (truth, number) = match rule.keep {
            Keep::Plain => (truth, number),
            Keep::Signed => (false, f64::from(bits)),
            Keep::Unsigned => (false, f64::from(bits as u32)),
            Keep::Byte => (false, f64::from(bits & 0xff)),
            Keep::Half => (false, f64::from(bits & 0xffff)),
            Keep::Truth => (true, f64::from(u8::from(yes))),
            Keep::Number => (false, f64::from(u8::from(yes))),
        };
        // 0 and -0 are one here.
        Some((truth, (number + 0.0).to_bits()))
    }

    /// Whether what a rule read stood in another cell as well at each run, when only a
    /// number that is always 0 names it. Such a number can be one that the instruction
    /// does not use.
    fn stands_elsewhere(&self, rule: Rule, runs: &[u32]) -> bool {
        rule.make.sources().into_iter().flatten().any(|source| {
            let Source::Register(which) = source else {
                return false;
            };
            if !runs
                .iter()
                .all(|step| self.operand(which, *step) == Some(0))
            {
                return false;
            }
            let own = |step: u32| Some((self.cell(source, step)?, self.read(source, step)?));
            let named = self
                .parts
                .names
                .iter()
                .flat_map(|names| names.places.values());
            let singles = self.parts.singles.iter().map(|one| &one.0);
            let items = self.parts.registers.into_iter().flat_map(|list| {
                let slots = runs
                    .iter()
                    .map(|step| self.machine.length(list, *step))
                    .max();
                (0..slots.unwrap_or(0).min(SLOTS)).map(move |at| (list, Part::Item(at)))
            });
            let cells: Vec<Cell> = named
                .chain(singles)
                .map(|place| whole(*place))
                .chain(items)
                .chain(self.parts.loose.iter().copied())
                .collect();
            let is_twin = |runs: &[u32]| {
                cells.iter().any(|cell| {
                    runs.iter().all(|step| {
                        own(*step).is_some_and(|(its, value)| {
                            its != *cell && self.identity(*cell, *step) == Some(value)
                        })
                    })
                })
            };
            // One that names a register is not 0 at many places, and which one it was can
            // show at some of them.
            let mut places: Map<(u32, Option<i64>), Vec<u32>> = Map::default();
            for step in runs {
                let place = (self.code(*step), self.position(*step));
                places.entry(place).or_default().push(*step);
            }
            is_twin(runs) || places.len() >= PLACES && places.values().any(|runs| is_twin(runs))
        })
    }
}
