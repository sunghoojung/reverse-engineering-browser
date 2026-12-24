//! Whether another rule would have given the same on every run of an operation in
//! WebAssembly and says something else.
use super::{
    super::{
        moves::Look,
        rivals::{Doubt, MASKS, SAME_RUNS, SAME_VALUES, Taken, enough, is_used, made_up},
    },
    *,
};

impl Reader<'_> {
    /// Which values of the stack some sources are, counted from the top. What is written
    /// there stands where the last one was that is taken off.
    pub(super) fn stacked(&self, sources: [Option<Source>; 2], taken: Taken) -> [Option<u64>; 2] {
        sources.map(|source| match source? {
            Source::Stack(region, below) if self.region(region).has_top() => {
                u64::try_from(below + 1).ok()
            }
            Source::Own(region) if self.region(region).has_top() => Some(taken.0),
            _ => None,
        })
    }

    /// Looks for one that fits these runs, and then all of them.
    pub(super) fn doubt(
        &self,
        region: usize,
        rule: Rule,
        (runs, all): (&[u32], &[u32]),
        long: i64,
    ) -> Option<Doubt<Rule>> {
        let goals = self.goals(region, runs);
        if goals.is_empty() {
            return None;
        }
        let puts = self.region(region).is_stack();
        let is_left = |source: Source| {
            matches!(source, Source::Stack(_, below)
                if !is_used(self, puts, below as u64 + 1, runs))
        };
        let gave = || {
            let gave = self.goals(region, all).into_iter();
            gave.map(|(_, raw)| Some(i64::from(raw.0 as i32)))
        };
        if matches!(rule, Rule::Two(a, operator, b)
            if is_left(a) || is_left(b) || enough(operator, gave()).is_some())
        {
            return Some(Doubt::Elsewhere);
        }
        let fits = |other: &Rule| {
            let mut goals = goals.iter();
            goals.all(|(step, goal)| self.gives(*other, *step, *goal))
        };
        let taken = Taken::new(self, puts, runs.iter().copied());
        let is_worse = |other: Rule| {
            taken.is_read(self.stacked(rule.sources(), taken))
                && !taken.is_read(self.stacked(other.sources(), taken))
        };
        let is_rival = |other: &Rule| {
            !is_worse(*other)
                && fits(other)
                && !self.is_same(rule, *other, &goals)
                && self.check(region, *other, all).1.is_empty()
        };
        let mut others = self
            .cut(rule, region, runs)
            .into_iter()
            .flatten()
            .chain(self.others(rule, (region, runs), long));
        if let Some(other) = others.find(is_rival) {
            return Some(Doubt::Rule(other));
        }
        self.stands_elsewhere(rule, all).then_some(Doubt::Elsewhere)
    }

    /// Whether what a rule read stood in a variable of no known use as well at each run,
    /// when only a number that is always 0 names it. Such a number can be one that the
    /// instruction does not use.
    fn stands_elsewhere(&self, rule: Rule, runs: &[u32]) -> bool {
        rule.sources().into_iter().flatten().any(|source| {
            let Source::Slot(_, field) = source else {
                return false;
            };
            let holds = |step: u32| Some(f64::from(self.read(source, step)?.0 as i32));
            self.is_idle(Source::Number(field), runs)
                && self.loose.iter().any(|cell| {
                    let is_same = |step: &u32| {
                        holds(*step)
                            .is_some_and(|value| self.number_in(*cell, *step) == Some(value))
                    };
                    runs.iter().all(is_same)
                })
        })
    }

    /// Whether a rule puts a value on the stack as it is, or takes one off.
    fn is_put(&self, rule: Rule, region: usize, runs: &[u32]) -> bool {
        let Rule::One(source) = rule else {
            return false;
        };
        let puts = |step: &u32| self.region(region).is_stack() && self.grew(*step) == Some(1);
        runs.iter().all(puts) || self.is_taken(source, runs)
    }

    /// The same with only some bits of it kept, for a rule that copies a value.
    fn cut(&self, rule: Rule, region: usize, runs: &[u32]) -> Option<[Rule; 2]> {
        let Rule::One(source) = rule else { return None };
        let is_cut = !source.is_number() && !self.is_put(rule, region, runs);
        is_cut.then(|| {
            [255, 65535].map(|bits| Rule::Two(source, Operator::And, Source::Always(bits)))
        })
    }

    /// Whether this is a number that is 0 at each run, so that nothing uses it.
    fn is_idle(&self, source: Source, runs: &[u32]) -> bool {
        let is_zero = |step: &u32| self.read(source, *step).is_some_and(|raw| raw.0 == 0);
        source.is_number() && runs.iter().all(is_zero)
    }

    /// What an instruction of this shape can do.
    fn others(
        &self,
        rule: Rule,
        (region, runs): (usize, &[u32]),
        long: i64,
    ) -> impl Iterator<Item = Rule> {
        let mut all = self.sources(Some(region), Some(&[]));
        let regions = self.reading.regions.iter();
        let registers = regions.filter(|region| !region.is_stack());
        let main = registers.filter_map(|region| region.field).next();
        let is_there = |source| !runs.iter().any(|step| self.is_outside(source, *step));
        all.retain(|source| self.is_own_number(*source, main, long) && is_there(*source));
        let puts = self.region(region).is_stack();
        let near: Vec<Source> = all
            .iter()
            .copied()
            .filter(|source| self.is_near(*source) || matches!(source, Source::Own(_)))
            .filter(|source| match source {
                Source::Stack(_, below) => is_used(self, puts, *below as u64 + 1, runs),
                _ => !self.is_idle(*source, runs),
            })
            .collect();
        let is_put = self.is_put(rule, region, runs);
        let operators = OPERATORS.into_iter().filter(move |operator| {
            !is_put || matches!(operator, Operator::Add | Operator::Subtract)
        });
        let ones = all.into_iter().flat_map(|source| {
            let turned = SINGLES.map(|single| Rule::Turned(single, source));
            let turned = turned.into_iter().filter(move |_| !source.is_number());
            std::iter::once(Rule::One(source)).chain(turned)
        });
        let masked = match rule {
            Rule::Two(source, Operator::And | Operator::Rest, _) => Some(source),
            _ => None,
        };
        let masks = masked.into_iter().flat_map(|source| {
            MASKS.map(|mask| Rule::Two(source, Operator::And, Source::Always(mask.into())))
        });
        let pairs = near.clone().into_iter().flat_map(move |a| {
            let (others, operators) = (near.clone().into_iter(), operators.clone());
            others
                .filter(move |b| *b != a && !(a.is_number() && b.is_number()))
                .flat_map(move |b| {
                    let operators = operators.clone();
                    operators.map(move |operator| Rule::Two(a, operator, b))
                })
        });
        ones.chain(masks).chain(pairs)
    }

    /// Whether the numbers that a source reads are all of the instruction, which is so
    /// many places long, and lie as the one that names a register does: next to it, or
    /// so many times its width away.
    fn is_own_number(&self, source: Source, main: Option<Field>, long: i64) -> bool {
        let (Source::Slot(_, field)
        | Source::Number(field)
        | Source::Biased(field)
        | Source::Signed(field)) = source
        else {
            return true;
        };
        let end = i64::from(field.ahead) * i64::from(self.reading.width) + i64::from(field.width);
        let is_apart = |main: Field| {
            let far = i16::from(field.cut.shift) - i16::from(main.cut.shift);
            field.cut.width == main.cut.width && far.rem_euclid(main.cut.width.into()) != 0
        };
        field.left.is_some()
            || end <= long.saturating_mul(self.reading.scale) && !main.is_some_and(is_apart)
    }

    /// Whether two rules say the same, whatever the memory holds.
    fn is_same(&self, a: Rule, b: Rule, goals: &[(u32, Raw)]) -> bool {
        spread(goals.len(), SAME_RUNS).all(|nth| {
            let step = goals[nth].0;
            (0..SAME_VALUES).all(|nth| {
                let (a, b) = (self.imagine(a, step, nth), self.imagine(b, step, nth));
                a.is_some() && a == b
            })
        })
    }

    /// What a rule would give if the memory held something else.
    fn imagine(&self, rule: Rule, step: u32, nth: u64) -> Option<u32> {
        let value = |source: Source| match self.place(source, step) {
            Some((at, _)) => Some(made_up(self.cell(at)?, nth) as u32),
            None => Some(self.read(source, step)?.0 as u32),
        };
        match rule {
            Rule::One(source) => value(source),
            Rule::Turned(single, source) => {
                let number = i64::from(value(source)? as i32);
                Some(single.of_whole(number) as u32)
            }
            Rule::Two(a, operator, b) => operator.of_half(value(a)?, value(b)?),
        }
    }
}
