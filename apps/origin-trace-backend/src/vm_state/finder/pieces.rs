//! Variables that hold the instruction, or a part of it.
use super::{
    Finder, Reading,
    code::{self, Code, Cut, Kind, Operand},
    cut,
    tally::Tally,
    window::{List, Map},
};
use crate::vm_state::{
    machine::Part,
    spread::spread,
    value::{Tag, Value},
};

/// Places of an instruction behind and in front of the position that are looked at
/// only when a variable has what stands there. A dispatcher that takes the operation
/// and all operands before it chooses is that far on.
const FAR: [i64; 12] = [-4, -5, -6, -7, -8, -9, -10, -11, -12, -13, 3, 4];
/// Steps by which that is told. What is taken is held against all of them.
const PROBES: usize = 48;

/// Names that only hold a piece of the instruction.
pub struct Piece {
    pub place: u32,
    pub key: i64,
    pub(super) kinds: usize,
    /// It is left over from the step before.
    pub late: bool,
    pub operand: Option<Operand>,
    /// It holds the operation itself, or more of the instruction than that.
    pub main: bool,
    /// The whole instruction, when that is a list or an object.
    pub whole: bool,
    pub(super) joined: Option<&'static str>,
}

impl Finder<'_> {
    /// Those of the far places that a variable has what stands there of at every step.
    pub(super) fn far_offsets(&self, code: &Code, mover: usize) -> Vec<i64> {
        let at = &self.movers[mover].at;
        let steps: Vec<usize> = spread(self.moves(), PROBES).collect();
        let held: Vec<_> = self
            .window
            .scalars
            .iter()
            .filter(|scalar| (scalar.place, Part::Itself) != self.movers[mover].cell)
            .map(|scalar| (&scalar.at, self.letters(&scalar.at, code.kind)))
            .collect();
        let is_held = |off: &i64| {
            let read = |t: usize| {
                let step = self.window.from + t as u32;
                code.read(self.window.machine, step, at[t] + off)
            };
            let there: Vec<_> = steps.iter().map(|t| read(*t)).collect();
            let kinds: std::collections::HashSet<_> = there.iter().collect();
            kinds.len() > 2
                && held.iter().any(|(own, letters)| {
                    let own = letters.as_ref().unwrap_or(own);
                    let other = |(t, value): &(&usize, &Option<Value>)| **value != Some(own[**t]);
                    steps.iter().zip(&there).filter(other).count() <= 1
                })
        };
        FAR.into_iter().filter(is_held).collect()
    }

    /// Variables that only hold pieces of the instruction, now or left over from the
    /// step before.
    pub(super) fn pieces(&self, one: &Reading) -> Vec<Piece> {
        let (machine, moves) = (self.window.machine, self.moves());
        let at = &self.movers[one.mover].at;
        let step = |t: usize| self.window.from + t as u32;
        let raw = |ahead: i64| -> Vec<Option<Value>> {
            let read = |t| one.code.read(machine, step(t), at[t] + one.off + ahead);
            (0..moves).map(read).collect()
        };
        let main = raw(0);
        let cuts = |values: &[Option<Value>], view: Cut| -> Vec<Option<Value>> {
            values
                .iter()
                .map(|value| value.map(|value| cut(value, view)))
                .collect()
        };
        // What a variable is compared with, and how it is called.
        let mut fields = vec![(main.clone(), None, true, None)];
        if !one.view.is_whole() {
            let which = Operand {
                ahead: 0,
                cut: one.view,
                part: false,
            };
            fields.push((one.ops.clone(), Some(which), true, None));
        }
        for which in &one.operands {
            let values = if which.part {
                let part = |t| self.operand(one, t, *which).map(Value::whole);
                (0..moves).map(part).collect()
            } else {
                cuts(&raw(which.ahead.into()), which.cut)
            };
            fields.push((values, Some(*which), which.ahead == 0 && !which.part, None));
        }
        if one.code.kind == Kind::Numbers && one.code.max <= 0xff {
            let next = raw(1);
            let joined = |most: i64| -> Vec<Option<Value>> {
                let pair = main.iter().zip(&next).map(|(a, b)| {
                    Some(Value::whole(
                        (a.as_ref()?.as_whole()? * 256 + b.as_ref()?.as_whole()?) & most,
                    ))
                });
                pair.collect()
            };
            fields.push((joined(0xffff), None, false, Some("two numbers joined")));
            fields.push((
                joined(0xfff),
                None,
                false,
                Some("bits 0 to 11 of two numbers joined"),
            ));
        }
        let mut out = Vec::new();
        for scalar in &self.window.scalars {
            if (scalar.place, Part::Itself) == one.position {
                continue;
            }
            let kinds = scalar
                .at
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len();
            if kinds < 3 {
                continue;
            }
            let own = self.letters(&scalar.at, one.code.kind);
            let own = own.as_deref().unwrap_or(&scalar.at);
            let held = fields.iter().find_map(|(values, which, main, joined)| {
                let plain = which.is_none_or(|which| which.cut.is_whole() && !which.part);
                (0..2).find_map(|lag| {
                    let key = holds(values, own, lag, plain && joined.is_none())?;
                    Some(Piece {
                        place: scalar.place,
                        key,
                        kinds,
                        late: lag == 1,
                        operand: *which,
                        main: *main,
                        whole: false,
                        joined: *joined,
                    })
                })
            });
            out.extend(held);
        }
        if one.code.kind == Kind::Lists {
            // The object a variable holds stands at the variable, which is nearer
            // than the program.
            let mut held: Tally<u32> = Tally::default();
            for (t, at) in at.iter().enumerate().take(moves) {
                if let Some(place) = one.code.instruction(machine, step(t), at + one.off) {
                    held.add(place);
                }
            }
            let copies = self.window.lists.iter().filter(|list| {
                list.length <= code::PARTS as u64
                    && list.touched() > 0
                    && held.get(list.place) == 0
                    && self.is_copy(one, list)
            });
            let copies: Vec<(u32, u32)> = copies.map(|list| (list.place, moves as u32)).collect();
            for (place, count) in held.seen.into_iter().chain(copies) {
                if count as usize * 100 >= moves * 99 {
                    out.push(Piece {
                        place,
                        key: 0,
                        kinds: 99,
                        late: false,
                        operand: None,
                        main: true,
                        whole: true,
                        joined: None,
                    });
                }
            }
        }
        out
    }

    /// A list that holds a copy of the instruction at every step.
    fn is_copy(&self, one: &Reading, list: &List) -> bool {
        let (machine, at) = (self.window.machine, &self.movers[one.mover].at);
        let mut few = self.moves() / 100;
        (0..self.moves()).all(|t| {
            let step = self.window.from + t as u32;
            let length = machine.length(list.place, step);
            let part = |part| one.code.part(machine, step, at[t] + one.off, part);
            let same = (1..=code::PARTS as u64).contains(&length)
                && part(length as usize).is_none()
                && (0..length).all(|item| {
                    part(item as usize) == Some(machine.at((list.place, Part::Item(item)), step))
                });
            let fine = same || few > 0;
            few = few.saturating_sub(usize::from(!same));
            fine
        })
    }

    /// Letters as the numbers a program of text has for them.
    fn letters(&self, at: &[Value], kind: Kind) -> Option<Vec<Value>> {
        if kind != Kind::Text || !at.iter().any(|value| value.tag() == Tag::Text) {
            return None;
        }
        let mut known: Map<Value, Value> = Map::default();
        let turned = at.iter().map(|value| {
            *known.entry(*value).or_insert_with(|| {
                if value.tag() != Tag::Text || self.window.machine.texts.len(value.bits()) > 4 {
                    return *value;
                }
                match self.window.machine.texts.units(value.bits())[..] {
                    [unit] => Value::whole(unit.into()),
                    _ => *value,
                }
            })
        });
        Some(turned.collect())
    }
}

/// The fixed XOR after which `own` is always `values`, zero when it is them.
/// `None` when it is not.
fn holds(values: &[Option<Value>], own: &[Value], lag: usize, keyed: bool) -> Option<i64> {
    let steps = values.len();
    let few = steps / 100;
    let (mut seen, mut right, mut miss, mut key) = (0usize, 0usize, 0usize, None);
    for t in lag + 1..steps {
        let Some(value) = values[t - lag] else {
            continue;
        };
        seen += 1;
        if own[t] == value {
            right += 1;
            continue;
        }
        let fits = keyed && {
            match (own[t].as_whole(), value.as_whole()) {
                (Some(a), Some(b)) => {
                    let turn = i64::from(a as i32 ^ b as i32);
                    *key.get_or_insert(turn) == turn
                }
                _ => false,
            }
        };
        if fits {
            right += 1;
        } else {
            miss += 1;
            if miss > few {
                return None;
            }
        }
    }
    (seen * 10 >= steps * 9 && right * 100 >= seen * 99 && miss * 100 <= seen)
        .then(|| key.unwrap_or(0))
}
