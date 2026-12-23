//! What the bytes of a slot are: one number, or a kind and a number. Only the rules of
//! the machine tell, so without one that does the bytes are shown as they are.
use super::*;

/// What eight bytes are.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Wide {
    /// Nothing tells, or some rules say this and others that.
    #[default]
    Unsure,
    /// A whole number.
    Whole,
    /// A whole number of four bytes behind which its kind stands, or a floating one.
    Mixed,
}

/// How the values of a machine are read.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) struct View {
    pub wide: Wide,
    /// Whether four bytes are a number that can be negative.
    pub signed: bool,
    /// What the upper half of a floating number is stored less by, so that it cannot
    /// be taken for the kind of another value.
    pub boxed: u32,
}

/// Whether the upper half of eight bytes can say what kind of value the lower is.
fn is_tagged(raw: Raw) -> bool {
    raw.1 == 8 && (-16..=16).contains(&kind(raw))
}

fn kind(raw: Raw) -> i32 {
    (raw.0 >> 32) as u32 as i32
}

/// Operators that give something else for numbers that can be negative.
fn is_signed(operator: Operator) -> bool {
    use Operator::*;
    matches!(operator, Less | AtMost | Divide | Rest | RightSigned)
}

impl Reader<'_> {
    /// Whether eight bytes are a whole number behind which its kind stands.
    pub(super) fn is_tagged(&self, raw: Raw) -> bool {
        self.view.wide != Wide::Whole && is_tagged(raw)
    }

    /// A value as a number: the lower half when the upper one says its kind, else a
    /// floating number.
    pub(super) fn float(&self, raw: Raw) -> f64 {
        match raw.1 {
            0 => raw.0 as i64 as f64,
            4 => f64::from(raw.0 as u32 as i32),
            _ if self.view.wide == Wide::Whole => raw.0 as i64 as f64,
            _ if is_tagged(raw) => f64::from(raw.0 as u32 as i32),
            _ => f64::from_bits(raw.0.wrapping_add(u64::from(self.view.boxed) << 32)),
        }
    }

    pub(super) fn raw_words(&self, raw: Raw) -> String {
        let (low, kind) = (raw.0 as u32 as i32, kind(raw));
        let number = self.float(raw);
        match (raw.1, self.view.wide) {
            (4, _) if self.view.signed => low.to_string(),
            (0 | 4, _) | (_, Wide::Whole) => (raw.0 as i64).to_string(),
            (_, Wide::Unsure) if kind == 0 && low >= 0 => low.to_string(),
            (_, Wide::Mixed) if kind == 0 => low.to_string(),
            (_, Wide::Mixed) if is_tagged(raw) => format!("{low} (kind {kind})"),
            (_, Wide::Mixed) if number == 0.0 || number.is_normal() => model::number_words(number),
            _ => format!("0x{:x}", raw.0),
        }
    }

    /// What the rules that are known to be right say of eight bytes.
    pub(super) fn wide(&self, runs: &[(i64, Vec<u32>)], ops: &[Meaning]) -> Wide {
        let (mut whole, mut mixed) = (false, self.view.boxed != 0);
        for ((_, all), meaning) in runs.iter().zip(ops) {
            let claim = meaning.claim.filter(|claim| claim.sure);
            let Some((region, claim)) = meaning.target.zip(claim) else {
                continue;
            };
            for (step, goal) in self.goals(region, &some_of(all, RUNS)) {
                let sources = claim.rule.sources();
                let read = sources.map(|source| self.read(source?, step));
                match self.told_by(claim.rule, read, goal) {
                    Some(true) => whole = true,
                    Some(false) => mixed = true,
                    None => {}
                }
            }
        }
        match (whole, mixed) {
            (true, false) => Wide::Whole,
            (false, true) => Wide::Mixed,
            _ => Wide::Unsure,
        }
    }

    /// Whether one run of a rule is right for whole numbers of eight bytes alone, or
    /// only for the others.
    fn told_by(&self, rule: Rule, [a, b]: [Option<Raw>; 2], goal: Raw) -> Option<bool> {
        let a = a.filter(|_| goal.1 == 8)?;
        let plain = |number: f64| number == 0.0 || number.is_normal();
        let stored = self.float(goal);
        let (exact, other, sign) = match rule {
            Rule::One(_) if a.1 != 0 => return None,
            Rule::One(_) => {
                let float = !is_tagged(goal) && stored == a.0 as i64 as f64;
                (a.0 == goal.0, float || kind(goal) == 0, true)
            }
            Rule::Turned(single, _) => {
                let exact = single.of_whole(a.0 as i64) == goal.0 as i64;
                (exact, single.of(self.float(a)) == stored, kind(a) != -1)
            }
            Rule::Two(_, operator, _) => {
                let b = b?;
                let exact = operator.of_whole(a.0 as i64, b.0 as i64) == Some(goal.0 as i64);
                let half = is_tagged(goal)
                    && operator.of_half(a.0 as u32, b.0 as u32) == Some(goal.0 as u32);
                let (x, y) = (self.float(a), self.float(b));
                let float = [x, y, stored].into_iter().all(plain) && operator.of(x, y) == stored;
                (exact, half || float, kind(a) != -1 && kind(b) != -1)
            }
        };
        // A negative number has all bits of its upper half set. As a kind that would be
        // another than those it was made of have.
        let negative = sign && kind(goal) == -1 && (goal.0 as i32) < 0;
        match (exact, other) {
            (true, false) => Some(true),
            (true, true) if negative => Some(true),
            (false, true) => Some(false),
            _ => None,
        }
    }

    /// Whether an instruction that is understood takes four bytes as a number that can
    /// be negative.
    pub(super) fn is_signed(&self, runs: &[(i64, Vec<u32>)], ops: &[Meaning]) -> bool {
        let halves = |sources: [Source; 2], step: u32| {
            let mut read = sources.iter().filter_map(|source| self.read(*source, step));
            read.any(|raw| raw.1 == 4)
        };
        runs.iter().zip(ops).any(|((_, all), meaning)| {
            let stored = match meaning.claim {
                Some(Claim {
                    rule: Rule::Two(a, operator, b),
                    sure: true,
                    ..
                }) => Some((a, operator, b)),
                _ => None,
            };
            let ways = [stored, meaning.moves.condition()];
            let mut ways = ways.into_iter().flatten();
            ways.any(|(a, operator, b)| is_signed(operator) && halves([a, b], all[0]))
        })
    }

    /// Whether what an instruction names is only the lower half of what it stores, and
    /// the upper one is another each time. That is no kind.
    pub(super) fn is_half(&self, rule: Rule, region: usize, runs: &[u32]) -> bool {
        let Rule::One(source) = rule else {
            return false;
        };
        if !source.is_number() || self.region(region).size < 8 {
            return false;
        }
        let goals = self.goals(region, &some_of(runs, CHECKED));
        let kinds = goals.iter().filter(|(step, goal)| {
            let named = self.read(source, *step);
            self.is_tagged(*goal) && named.is_some_and(|named| named.0 != goal.0)
        });
        kinds
            .map(|(_, goal)| kind(*goal))
            .collect::<HashSet<_>>()
            .len()
            > 1
    }
}
