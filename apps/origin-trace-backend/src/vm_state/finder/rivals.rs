//! Which number of an instruction is its operation, when more than one fits.
//!
//! How the values move often tells that as badly as this: in a program with few
//! registers and many operations, the register that the instruction before wrote says
//! more of what changes than the operation does. What decides is by which of them the
//! instructions can be understood.
use super::{Finder, Found, Reading, Sure, Verdict, code::Cut, roles, window::Map};
use crate::vm_state::{machine::Part, meaning::Meanings, value::Value};

/// Others that are looked at, and how far behind the best they can be.
const OTHERS: usize = 5;
const BEHIND: f64 = 0.2;
/// The share of the steps that a rule has to be worked out for by one to decide, and how
/// many times that of any other.
const ENOUGH: f64 = 0.2;
/// The same is asked of what speaks for a reading of another number or another list.
const AHEAD: f64 = 1.5;

/// That another number can be the operation just as well.
pub(super) struct Doubt {
    pub note: String,
    /// How far from the position that one is, when it is one of the same instruction.
    pub offset: Option<i64>,
}

/// Which steps have the same operation, whatever that is.
fn parted(ops: &[Option<Value>]) -> Vec<u32> {
    let mut known: Map<Option<Value>, u32> = Map::default();
    ops.iter()
        .map(|op| {
            let next = known.len() as u32;
            *known.entry(*op).or_insert(next)
        })
        .collect()
}

impl Finder<'_> {
    /// The one that is taken of those for which about as much speaks, and what to say when
    /// nothing tells which is right.
    pub(super) fn choose(&self, all: &[Reading], best: usize) -> (usize, Option<Doubt>) {
        let first = &all[best];
        let at_one = |a: &Reading, b: &Reading| (a.mover, a.list) == (b.mover, b.list);
        let mut others: Vec<usize> = (0..all.len())
            .filter(|nth| {
                let one = &all[*nth];
                let close = if at_one(one, first) {
                    one.weight >= first.weight * BEHIND
                } else {
                    one.weight * AHEAD > first.weight && !self.is_same(one, first)
                };
                *nth != best && close
            })
            .collect();
        others.sort_by(|a, b| all[*b].weight.total_cmp(&all[*a].weight));
        // Two that tell the same instructions apart are one reading.
        let own = |one: &Reading| (one.mover, one.list, parted(&one.ops));
        let mut known = vec![own(first)];
        others.retain(|nth| {
            let own = own(&all[*nth]);
            // Of another number or another list the best is enough.
            let new = !known.contains(&own)
                && (at_one(&all[*nth], first)
                    || !known.iter().any(|one| (one.0, one.1) == (own.0, own.1)));
            known.extend(new.then_some(own));
            new
        });
        others.truncate(OTHERS);
        if others.is_empty() {
            return (best, None);
        }
        let nths = std::iter::once(best).chain(others);
        let mut shares: Vec<(f64, usize)> = nths.map(|nth| (self.share(&all[nth]), nth)).collect();
        // The best by weight stays in front of those that explain as much.
        shares.sort_by(|a, b| b.0.total_cmp(&a.0));
        let (most, next) = (shares[0], shares[1]);
        if most.0 >= ENOUGH && most.0 >= next.0 * AHEAD {
            return (most.1, None);
        }
        let other = if most.1 == best { next.1 } else { most.1 };
        let note = format!(
            "The operation can be {} or {}. By neither of them can clearly more of the instructions be understood.",
            self.words(first),
            self.words(&all[other]),
        );
        let offset = at_one(&all[other], first).then_some(all[other].off);
        (best, Some(Doubt { note, offset }))
    }

    /// The share of the steps of the window that a rule is worked out for by a reading.
    fn share(&self, one: &Reading) -> f64 {
        if self.is_ended() {
            return 0.0;
        }
        let window = self.window;
        let verdict = Verdict::Vm(Sure::Likely);
        let (roles, constants) = roles::assign(self, Some(one), &verdict);
        let found = Found {
            from: window.from,
            steps: window.steps as u32,
            verdict,
            note: String::new(),
            reading: None,
            doubted: false,
            other_offset: None,
            roles,
            constants,
            weight: one.weight,
        };
        let steps = window.from..window.from + self.moves() as u32;
        let (machine, end) = (window.machine, steps.end + 1);
        let meanings = Meanings::of_steps(machine, &found, one, (steps.start, end), self.ended);
        let sure = |step: &u32| meanings.at(machine, one, *step).is_worked_out();
        steps.clone().filter(sure).count() as f64 / steps.len().max(1) as f64
    }

    /// The number a reading takes for the operation.
    fn words(&self, one: &Reading) -> String {
        let machine = self.window.machine;
        let (code, position) = (
            machine.path((one.code.place, Part::Itself)),
            machine.path(one.position),
        );
        let at = match one.off {
            0 => position,
            off if off > 0 => format!("{position} + {off}"),
            off => format!("{position} - {}", -off),
        };
        let cut = if one.view == Cut::WHOLE {
            String::new()
        } else {
            format!("{} of ", one.view.words())
        };
        format!("{cut}{code}[{at}]")
    }
}
