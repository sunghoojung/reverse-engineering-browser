//! Where an instruction goes on: at the one behind it or elsewhere, and what says so.
//! It is the same for both kinds of interpreters, which differ in what a source is.
//!
//! One that went both ways has a condition, whether it is found or not. Nothing is
//! said to jump always because it was not looked at closer.
use super::{
    CHECKED, Claim, RUNS, Told, Way,
    chance::{MAYBE, Run, SURE, by_chance},
    fits::{ROUNDS, WRONG},
    operator::{COMPARISONS, Operator},
};
use crate::vm_state::{finder::window::Map, machine::Cell, spread::some_of};
use std::{fmt::Debug, hash::BuildHasher};

/// Numbers behind an instruction where the next one can stand.
const LONGEST: i64 = 12;
/// Runs of each way a condition is looked for on.
const WAYS: usize = 120;
/// Values on a stack that are looked at for whether an instruction read them.
const DEEP: i64 = 16;
/// Nearly every jump has the place it goes to in the program, so that one is taken on
/// less than others.
const GIVEN: f64 = 0.02;
/// The same for a condition on what an instruction names, and on what it takes off the
/// stack.
const NEAR: f64 = 0.1;
const TAKEN: f64 = 0.02;

/// How near a source of a place to go to is to what most programs have.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Holder {
    /// A number of the instruction as it is.
    Number,
    /// Another way the program can have it, such as a table.
    Program,
    /// What the machine held.
    Machine,
}

/// An interpreter whose steps are looked at.
pub(super) trait Look {
    type Source: Copy + PartialEq + Debug;
    type Value: Copy;
    /// Whether the program can stand anywhere, so that places are counted from a start
    /// that is not known.
    const ANYWHERE: bool;

    fn position(&self, step: u32) -> Option<i64>;
    /// The number of the program, or 0 when all stand in one memory.
    fn code(&self, step: u32) -> u32;
    /// Numbers up to the next place that ran.
    fn room(&self, code: u32, at: i64) -> i64;
    /// What the answers call a place.
    fn shown(&self, at: i64) -> i64;
    /// Sources of a place to go to, and the widths a number of it can have a sign in.
    fn goals(&self, long: i64) -> Vec<(Self::Source, Holder, Vec<u8>)>;
    /// Bytes or numbers that a jump can count in.
    fn units(&self) -> i64;
    /// Sources of what decides.
    fn deciders(&self, long: i64) -> Vec<Self::Source>;
    fn is_number(&self, source: Self::Source) -> bool;
    /// Whether nearly every instruction that uses it has it there.
    fn is_near(&self, source: Self::Source) -> bool;
    /// Whether it is the top of a stack that these steps took something off.
    fn is_taken(&self, source: Self::Source, steps: &[u32]) -> bool;
    fn value(&self, source: Self::Source, step: u32) -> Option<Self::Value>;
    fn whole(&self, value: Self::Value) -> Option<i64>;
    fn truth_of(&self, value: Self::Value) -> Option<bool>;
    fn is(&self, a: Self::Value, operator: Operator, b: Self::Value) -> Option<bool>;
    /// A value as one number, the same for the same.
    fn key_of(&self, value: Self::Value) -> u64;
    /// How often a value is met by chance in a source of this kind.
    fn rate(&self, holder: Holder, value: u64) -> f64;
    fn word(&self, source: Self::Source, step: u32) -> String;
    fn operator_word(&self, operator: Operator) -> &'static str {
        operator.word()
    }
    fn stands(&self, source: Self::Source, step: u32) -> Option<Cell>;
    /// How many more values the stack has after a step.
    fn grew(&self, step: u32) -> Option<i64>;
    /// The cell of the stack so far below its top.
    fn deep(&self, below: i64, step: u32) -> Option<Cell>;
}

/// What a jump makes its place of.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Goal<S> {
    source: S,
    /// Bits of a number that has a sign, or 0.
    bits: u8,
    times: i64,
    /// Whether it counts from where the instruction stands.
    here: bool,
    plus: i64,
}

/// What an instruction jumps by.
#[derive(Clone, Copy, PartialEq, Debug)]
enum When<S> {
    Is(S, bool),
    Two(S, Operator, S),
}

#[derive(Debug)]
pub(super) struct Moves<S> {
    /// Numbers from there on are of another instruction.
    pub long: i64,
    /// How far the next one is.
    size: Option<i64>,
    goal: Option<Claim<Goal<S>>>,
    /// Whether it went on at some runs and elsewhere at others, for one reason.
    splits: bool,
    when: Option<Claim<When<S>>>,
}

/// One run of an instruction that stayed in its program.
#[derive(Clone, Copy)]
struct Went {
    step: u32,
    place: u64,
    from: i64,
    to: i64,
}

impl<S: Copy> Moves<S> {
    /// The two that are compared to decide, when it is known how.
    pub fn condition(&self) -> Option<(S, Operator, S)> {
        let is_known = |claim: &Claim<When<S>>| {
            let own = claim.rule.operator();
            claim.sure && claim.other.is_none_or(|other| other.operator() == own)
        };
        match self.when.filter(is_known)?.rule {
            When::Two(a, operator, b) => Some((a, operator, b)),
            When::Is(..) => None,
        }
    }
}

impl Went {
    fn by(self) -> i64 {
        self.to - self.from
    }
}

/// A source with what it held at each run.
struct Held<S, V> {
    source: S,
    values: Vec<Option<V>>,
}

fn with_sign(value: i64, bits: u8) -> Option<i64> {
    match bits {
        0 => Some(value),
        _ => (0..1 << bits)
            .contains(&value)
            .then(|| value << (64 - bits) >> (64 - bits)),
    }
}

/// Where in all programs a place is, as one number.
pub(super) fn place_key(code: u32, at: i64) -> u64 {
    at as u64 ^ u64::from(code) << 40
}

/// Whether an instruction ever went on by different numbers.
pub(super) fn leaps<L: Look>(look: &L, steps: &[u32]) -> bool {
    let mut went = steps.iter().filter_map(|step| went(look, *step));
    let first = went.next().map(Went::by);
    went.any(|one| Some(one.by()) != first)
}

fn went<L: Look>(look: &L, step: u32) -> Option<Went> {
    let code = look.code(step);
    (code == look.code(step + 1)).then_some(())?;
    let from = look.position(step)?;
    Some(Went {
        step,
        place: place_key(code, from),
        from,
        to: look.position(step + 1)?,
    })
}

/// Where a jump goes to by its rule.
fn goes<L: Look>(look: &L, goal: Goal<L::Source>, step: u32) -> Option<i64> {
    let value = look.whole(look.value(goal.source, step)?)?;
    let from = if goal.here { look.position(step)? } else { 0 };
    from.checked_add(with_sign(value, goal.bits)?.checked_mul(goal.times)?)?
        .checked_add(goal.plus)
}

/// Learns from all steps of an instruction where it goes. `stores` says whether it puts
/// a value somewhere: such a one can be longer at some places, with a text in the
/// program.
pub(super) fn learn<L: Look>(look: &L, steps: &[u32], stores: bool) -> Moves<L::Source> {
    let went: Vec<Went> = steps.iter().filter_map(|step| went(look, *step)).collect();
    let size = went
        .iter()
        .map(|one| one.by())
        .filter(|by| (1..=LONGEST).contains(by))
        .min();
    let mut ways: Map<u64, i64> = Map::default();
    let mut both = false;
    let mut long = size.unwrap_or(i64::MAX);
    for one in &went {
        let known = *ways.entry(one.place).or_insert_with(|| {
            long = long.min(look.room(look.code(one.step), one.from));
            one.to
        });
        both |= known != one.to;
    }
    let mut moves = Moves {
        long,
        size,
        goal: None,
        splits: both,
        when: None,
    };
    let on = |one: &Went| {
        let by = one.by();
        let next = || look.room(look.code(one.step), one.from) == by;
        by > 0 && (Some(by) == size || stores && next())
    };
    let mut away: Vec<Went> = went.iter().copied().filter(|one| !on(one)).collect();
    // A short jump looks like going on, but for the number that says where to.
    let short = away.is_empty();
    if short && !stores {
        away.clone_from(&went);
    }
    moves.goal = find_goal(look, &away, &moves, if short { 1.0 } else { GIVEN })
        .filter(|goal| goal.sure || !short);
    if let Some(goal) = moves.goal {
        let some = some_of(&went, CHECKED);
        moves.splits |= some
            .iter()
            .any(|one| goes(look, goal.rule, one.step) != Some(one.to));
    }
    if moves.splits {
        moves.when = find_when(look, &went, &moves);
    }
    moves
}

/// `likely` is how much is taken off from what chance does for a place that the
/// program has as it is.
fn find_goal<L: Look>(
    look: &L,
    away: &[Went],
    moves: &Moves<L::Source>,
    likely: f64,
) -> Option<Claim<Goal<L::Source>>> {
    let runs = some_of(away, RUNS);
    let first = *runs.first()?;
    let (mut tried, mut guess) = (0.0, None::<(f64, Goal<L::Source>)>);
    let sources = look.goals(moves.long);
    let size = moves.size.unwrap_or(1);
    let mut units = vec![look.units(), size, -1, -look.units()];
    units.retain(|unit| *unit != 1);
    units.sort_unstable();
    units.dedup();
    for (near, holder) in [
        (true, Holder::Number),
        (false, Holder::Number),
        (false, Holder::Program),
        (false, Holder::Machine),
    ] {
        for (source, _, signs) in sources.iter().filter(|one| one.1 == holder) {
            let signs = std::iter::once(0).chain(signs.iter().copied());
            let times = std::iter::once(1).chain(units.iter().copied().filter(|_| !near));
            let ways = signs.flat_map(|bits| times.clone().map(move |times| (bits, times)));
            for ((bits, times), here) in ways.flat_map(|way| [(way, false), (way, true)]) {
                if times < 0 && !here {
                    continue;
                }
                let mut goal = Goal {
                    source: *source,
                    bits,
                    times,
                    here,
                    plus: 0,
                };
                let reach = if here { LONGEST } else { 2 };
                let anywhere = L::ANYWHERE && !here && !near;
                tried += match (near, here) {
                    (true, false) => likely,
                    (true, true) => 2.0 * likely,
                    _ if anywhere => 1.0,
                    _ => (2 * reach + 1) as f64,
                };
                let Some(to) = goes(look, goal, first.step) else {
                    continue;
                };
                goal.plus = first.to - to;
                let fits = if near {
                    goal.plus == 0 || here && goal.plus == size
                } else {
                    goal.plus.abs() <= reach || anywhere
                };
                if !fits
                    || !runs
                        .iter()
                        .all(|one| goes(look, goal, one.step) == Some(one.to))
                {
                    continue;
                }
                let read = |one: &Went| {
                    let value = look.key_of(look.value(*source, one.step)?);
                    Some(Run {
                        place: one.place,
                        read: value,
                        gave: value,
                    })
                };
                // One place is what the start was worked out from.
                let told = |one: &&Went| !anywhere || one.place != first.place;
                let read: Vec<Run> = runs.iter().filter(told).filter_map(read).collect();
                if read.is_empty() {
                    continue;
                }
                let chance = by_chance(&read, tried, |value| look.rate(holder, value));
                if guess.is_none_or(|guess| chance < guess.0) {
                    guess = Some((chance, goal));
                }
            }
        }
        if guess.is_some_and(|guess| guess.0 <= SURE) {
            break;
        }
    }
    let (chance, rule) = guess.filter(|guess| guess.0 <= MAYBE)?;
    let some = some_of(away, CHECKED);
    let right = some
        .iter()
        .filter(|one| goes(look, rule, one.step) == Some(one.to))
        .count();
    let wrong = some.len() - right;
    (wrong * 10 <= right).then_some(Claim {
        rule,
        other: None,
        checks: right,
        sure: chance <= SURE && wrong == 0,
    })
}

/// Whether a run jumped, when that can be told from going on.
fn jumped<L: Look>(look: &L, went: Went, moves: &Moves<L::Source>) -> Option<bool> {
    let on = moves.size.map(|size| went.from + size);
    match moves.goal {
        Some(goal) => {
            let to = goes(look, goal.rule, went.step)?;
            (Some(to) != on).then_some(to == went.to)
        }
        None => on.map(|on| on != went.to),
    }
}

fn find_when<L: Look>(
    look: &L,
    went: &[Went],
    moves: &Moves<L::Source>,
) -> Option<Claim<When<L::Source>>> {
    let mut sides: [Vec<Went>; 2] = [Vec::new(), Vec::new()];
    for one in went {
        if let Some(jumped) = jumped(look, *one, moves) {
            sides[usize::from(jumped)].push(*one);
        }
    }
    if sides.iter().any(Vec::is_empty) {
        return None;
    }
    let side = |jumped: usize, most| {
        let some = some_of(&sides[jumped], most);
        some.into_iter().map(move |one| (one, jumped == 1))
    };
    let mut runs: Vec<(Went, bool)> = side(0, WAYS).chain(side(1, WAYS)).collect();
    let all: Vec<(Went, bool)> = side(0, CHECKED).chain(side(1, CHECKED)).collect();
    let mut last = None;
    for _ in 0..ROUNDS {
        let Some(claim) = search_when(look, &runs, moves.long) else {
            break;
        };
        let wrong = |rule: When<L::Source>| -> Vec<(Went, bool)> {
            let is_wrong = |run: &&(Went, bool)| holds(look, rule, run.0.step) != Some(run.1);
            all.iter().filter(is_wrong).copied().collect()
        };
        let other = claim.other.map(wrong).filter(|wrong| !wrong.is_empty());
        let wrong = wrong(claim.rule);
        let claim = Claim {
            checks: all.len() - wrong.len(),
            sure: claim.sure && wrong.is_empty(),
            ..claim
        };
        if wrong.is_empty() {
            let Some(other) = other else {
                return Some(claim);
            };
            last = Some(Claim {
                other: None,
                ..claim
            });
            runs.extend(some_of(&other, WRONG));
            continue;
        }
        if wrong.len() * 10 <= claim.checks && last.is_none() {
            last = Some(claim);
        }
        runs.extend(some_of(&wrong, WRONG));
    }
    last
}

type Rules<'t, S, V> = Vec<(When<S>, [&'t Held<S, V>; 2])>;

fn search_when<L: Look>(
    look: &L,
    runs: &[(Went, bool)],
    long: i64,
) -> Option<Claim<When<L::Source>>> {
    let hold = |source: L::Source| Held {
        source,
        values: runs
            .iter()
            .map(|(one, _)| look.value(source, one.step))
            .collect(),
    };
    let table: Vec<Held<L::Source, L::Value>> = look.deciders(long).into_iter().map(hold).collect();
    let steps: Vec<u32> = runs.iter().map(|run| run.0.step).collect();
    let mut rules: [Rules<L::Source, L::Value>; 5] = Default::default();
    for held in table.iter().filter(|held| !look.is_number(held.source)) {
        let class = match held.source {
            source if look.is_taken(source, &steps) => 0,
            source if look.is_near(source) => 1,
            _ => 3,
        };
        for yes in [true, false] {
            rules[class].push((When::Is(held.source, yes), [held, held]));
        }
    }
    for (nth, a) in table.iter().enumerate() {
        for (other, b) in table.iter().enumerate() {
            if nth == other || look.is_number(a.source) && look.is_number(b.source) {
                continue;
            }
            let near = look.is_near(a.source) && look.is_near(b.source);
            for operator in COMPARISONS {
                if !(operator.swaps() && other < nth) {
                    let when = When::Two(a.source, operator, b.source);
                    rules[if near { 2 } else { 4 }].push((when, [a, b]));
                }
            }
        }
    }
    let (mut tried, mut guess) = (0.0, None::<(f64, Claim<When<L::Source>>)>);
    // Most ask whether the value they take off the stack is true.
    for (rules, likely) in rules.into_iter().zip([TAKEN, NEAR, NEAR, 1.0, 1.0]) {
        tried += rules.len() as f64 * likely;
        let fits = rules.into_iter().filter(|(when, held)| {
            runs.iter().enumerate().all(|(nth, (_, jumped))| {
                let values = held.map(|held| held.values[nth]);
                decides(look, *when, values) == Some(*jumped)
            })
        });
        let mut fits: Vec<(f64, When<L::Source>)> = fits
            .map(|(when, held)| (when_chance(look, runs, held, tried), when))
            .collect();
        // The first of those that are as likely, which is the one met most.
        fits.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then(a.1.operator().cmp(&b.1.operator()))
        });
        let Some((chance, rule)) = fits.first().copied() else {
            continue;
        };
        let other = fits[1..]
            .iter()
            .find(|(its, when)| *its <= SURE.max(chance) || when.sources() == rule.sources());
        let claim = Claim {
            rule,
            other: other.map(|other| other.1),
            checks: runs.len(),
            sure: chance <= SURE,
        };
        if chance <= SURE {
            return Some(claim);
        }
        if chance <= MAYBE && guess.is_none_or(|guess| chance < guess.0) {
            guess = Some((chance, claim));
        }
    }
    guess.map(|guess| guess.1)
}

fn when_chance<L: Look>(
    look: &L,
    runs: &[(Went, bool)],
    held: [&Held<L::Source, L::Value>; 2],
    tried: f64,
) -> f64 {
    let hash = foldhash::fast::FixedState::default();
    let run = |(nth, (one, jumped)): (usize, &(Went, bool))| {
        let read = held.map(|held| held.values[nth].map(|value| look.key_of(value)));
        Run {
            place: one.place,
            read: hash.hash_one(read),
            gave: u64::from(*jumped),
        }
    };
    let runs: Vec<Run> = runs.iter().enumerate().map(run).collect();
    by_chance(&runs, tried, |_| 0.5)
}

fn decides<L: Look>(
    look: &L,
    when: When<L::Source>,
    [a, b]: [Option<L::Value>; 2],
) -> Option<bool> {
    match when {
        When::Is(_, yes) => Some(look.truth_of(a?)? == yes),
        When::Two(_, operator, _) => look.is(a?, operator, b?),
    }
}

fn holds<L: Look>(look: &L, when: When<L::Source>, step: u32) -> Option<bool> {
    let values = when.sources().map(|source| look.value(source, step));
    decides(look, when, values)
}

fn when_words<L: Look>(look: &L, when: When<L::Source>, step: u32) -> String {
    let word = |source| look.word(source, step);
    match when {
        When::Is(source, true) => word(source),
        When::Is(source, false) => format!("!{}", word(source)),
        // The number stands last, as a page has it.
        When::Two(a, operator, b) if look.is_number(a) => {
            let turned = match operator {
                Operator::Less => ">",
                Operator::AtMost => ">=",
                _ => look.operator_word(operator),
            };
            format!("{} {turned} {}", word(b), word(a))
        }
        When::Two(a, operator, b) => {
            format!("{} {} {}", word(a), look.operator_word(operator), word(b))
        }
    }
}

/// How many values a step took off the stack that nothing it is known to do has read.
/// `puts` says whether it left its own on the stack, in the place of one of them.
pub(super) fn dropped<L: Look>(look: &L, puts: bool, step: u32, reads: &[Cell]) -> u64 {
    let gone = look.grew(step).map_or(0, |grew| -grew).max(0);
    let all = (gone + i64::from(puts && gone > 0)).min(DEEP);
    let cells = (0..all).filter_map(|below| look.deep(below, step));
    let read = cells.filter(|cell| reads.contains(cell)).count();
    (gone as u64).saturating_sub(read as u64)
}

/// Says where the instruction of a step went on, and why.
pub(super) fn tell<L: Look>(
    look: &L,
    moves: &Moves<L::Source>,
    stores: bool,
    step: u32,
    told: &mut Told,
) {
    let (Some(from), Some(to)) = (look.position(step), look.position(step + 1)) else {
        return;
    };
    told.way = Way::Seen;
    let Some(went) = went(look, step) else {
        told.jump = Some(look.shown(to));
        told.code = Some(look.code(step + 1));
        return;
    };
    let goal = moves
        .goal
        .and_then(|goal| Some((goal, goes(look, goal.rule, step)?)));
    if !moves.splits {
        match goal {
            Some((goal, goes)) if goes == to => {
                told.jump = Some(look.shown(to));
                told.way = if goal.sure { Way::Known } else { Way::Guess };
                told.way_checks = goal.checks;
                told.reads.extend(look.stands(goal.rule.source, step));
            }
            None if went.by() > 0 && (Some(went.by()) == moves.size || stores) => {
                told.way = Way::On;
            }
            _ => told.jump = Some(look.shown(to)),
        }
        return;
    }
    told.way = Way::Unknown;
    told.goal = goal.map(|goal| look.shown(goal.1));
    let jumped = jumped(look, went, moves);
    let on = moves.size.is_some_and(|size| from + size == to);
    if jumped != Some(false) || !on {
        told.jump = Some(look.shown(to));
    }
    told.jumped = jumped.filter(|jumped| *jumped || on);
    let when = moves
        .when
        .filter(|when| jumped.is_some() && holds(look, when.rule, step) == jumped);
    // One that went where neither way goes is not explained by it.
    let Some(when) = when.filter(|_| on || jumped == Some(true)) else {
        return;
    };
    let words = when_words(look, when.rule, step);
    let is_right = |other: &When<L::Source>| holds(look, *other, step) == jumped;
    let other = (when.other.filter(is_right)).map(|other| when_words(look, other, step));
    // Two that are right here and that say the same are one.
    let is_alone = when.other.is_none() || other.as_ref() == Some(&words);
    told.or = other.filter(|_| !is_alone);
    told.condition = Some(words);
    told.way_checks = when.checks;
    for source in when.rule.sources() {
        told.reads.extend(look.stands(source, step));
    }
    // Where one goes that jumped was seen. For one that went on it is worked out.
    let is_sure = jumped == Some(true) || moves.goal.is_some_and(|goal| goal.sure);
    told.way = if when.sure && is_alone && is_sure {
        Way::Known
    } else {
        Way::Guess
    };
}

impl<S: Copy> When<S> {
    fn sources(self) -> [S; 2] {
        match self {
            Self::Is(source, _) => [source, source],
            Self::Two(a, _, b) => [a, b],
        }
    }

    fn operator(self) -> Option<Operator> {
        match self {
            Self::Is(..) => None,
            Self::Two(_, own, _) => Some(own),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::with_sign;

    #[test]
    fn a_number_of_few_bits_can_have_a_sign() {
        assert_eq!(with_sign(250, 8), Some(-6));
        assert_eq!(with_sign(5, 8), Some(5));
        assert_eq!(with_sign(0xffff_fff0, 32), Some(-16));
        assert_eq!(with_sign(300, 8), None);
        assert_eq!(with_sign(-3, 0), Some(-3));
    }
}
