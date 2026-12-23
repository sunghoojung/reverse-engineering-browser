//! Which of the rules that fit is taken, and what is said of the others. It is the
//! same for both kinds of interpreters.
use super::{
    CHECKED, Claim, RUNS,
    chance::{MAYBE, SURE},
    operator::Operator,
    rivals::Doubt,
};
use crate::vm_state::spread::some_of;
use std::cmp::Reverse;

/// Times a rule is looked for again with runs it was wrong on, and how many of these.
pub(super) const ROUNDS: usize = 6;
pub(super) const WRONG: usize = 24;

/// A rule that is right on every run that was looked at.
pub(super) struct Fit<R, S> {
    pub rule: R,
    /// What it reads, and the operator when that is two.
    pub sources: [Option<S>; 2],
    pub operator: Option<Operator>,
    pub chance: f64,
}

impl<R, S: Copy + PartialEq> Fit<R, S> {
    fn is_of_same(&self, other: &Self) -> bool {
        let (own, its) = (self.sources, other.sources);
        own == its || own == [its[1], its[0]]
    }
}

/// Two operators that differ only where a product has more than 53 bits.
fn is_twin(a: Operator, b: Operator) -> bool {
    use Operator::{Multiply, Multiply32};
    a == b || matches!((a, b), (Multiply, Multiply32) | (Multiply32, Multiply))
}

/// The rule that is taken, how many as good as it chance would give, and whether that
/// is few enough. It is not when another fits as well that says something else: another
/// operator on the same two values, or another value, which `differ` tells. That is
/// asked only when the instruction was seen at few places.
pub(super) fn pick<R: Copy, S: Copy + PartialEq>(
    fits: &[Fit<R, S>],
    checks: usize,
    differ: impl Fn([Option<S>; 2], [Option<S>; 2]) -> bool,
) -> Option<(f64, Claim<R>)> {
    let sure = fits.iter().find(|fit| fit.chance <= SURE);
    let least = |a, b| {
        let (a, b): (&Fit<R, S>, &Fit<R, S>) = (a, b);
        if b.chance < a.chance { b } else { a }
    };
    let first = sure.or_else(|| fits.iter().reduce(least))?;
    // Of the operators that fit the same two as well, the one that is met most. More was
    // tried before those that stand later.
    let as_well =
        |fit: &&Fit<R, S>| fit.chance <= (first.chance * 4.0).max(SURE) && fit.is_of_same(first);
    let fit = fits
        .iter()
        .filter(as_well)
        .min_by_key(|fit| fit.operator)
        .unwrap_or(first);
    let is_rival = |other: &&Fit<R, S>| {
        if fit.is_of_same(other) {
            return fit
                .operator
                .zip(other.operator)
                .is_some_and(|(a, b)| !is_twin(a, b));
        }
        other.chance <= SURE && differ(fit.sources, other.sources)
    };
    let other = fits.iter().find(is_rival).map(|other| other.rule);
    let claim = Claim {
        rule: fit.rule,
        other,
        checks,
        sure: sure.is_some() && other.is_none(),
        doubted: false,
    };
    (fit.chance <= MAYBE).then_some((fit.chance, claim))
}

/// Finds a rule on some runs and computes it on many more. When it is wrong on some,
/// or the other one that fits as well is, these are looked at too. One that is not
/// right on all is a guess at most, and so is one that `doubt` finds something against,
/// from these runs and from all. `check` says how often a rule is right, and which runs
/// it is wrong on.
pub(super) fn settle<R: Copy>(
    all: &[u32],
    find: impl Fn(&[u32]) -> Option<Claim<R>>,
    check: impl Fn(R, &[u32]) -> (usize, Vec<u32>),
    doubt: impl Fn(R, (&[u32], &[u32])) -> Option<Doubt<R>>,
) -> Option<Claim<R>> {
    let mut runs = some_of(all, RUNS);
    let all = some_of(all, CHECKED);
    let mut last: Option<(Reverse<usize>, Claim<R>)> = None;
    let doubted = |claim: Claim<R>, runs: &[u32]| {
        let doubt = claim
            .sure
            .then(|| doubt(claim.rule, (runs, &all)))
            .flatten();
        let other = match doubt {
            None => return claim,
            Some(Doubt::Rule(other)) => Some(other),
            Some(Doubt::Elsewhere) => None,
        };
        Claim {
            other,
            sure: false,
            doubted: true,
            ..claim
        }
    };
    for _ in 0..ROUNDS {
        let Some(claim) = find(&runs) else { break };
        let (checks, wrong) = check(claim.rule, &all);
        let claim = Claim {
            checks,
            sure: claim.sure && wrong.is_empty(),
            ..claim
        };
        if wrong.is_empty() {
            let other = claim.other.map(|other| check(other, &all).1);
            let Some(wrong) = other.filter(|wrong| !wrong.is_empty()) else {
                return Some(doubted(claim, &runs));
            };
            let claim = Claim {
                other: None,
                ..claim
            };
            last = Some((Reverse(0), claim));
            runs.extend(some_of(&wrong, WRONG));
            continue;
        }
        let few = Reverse(wrong.len());
        if wrong.len() * 10 <= checks && last.as_ref().is_none_or(|last| few > last.0) {
            last = Some((few, claim));
        }
        runs.extend(some_of(&wrong, WRONG));
    }
    last.map(|last| doubted(last.1, &runs))
}
