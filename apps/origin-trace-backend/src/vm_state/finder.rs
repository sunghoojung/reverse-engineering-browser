//! Works out which values of a JavaScript interpreter are its position in the
//! program, its program, its registers, its stack and its memory.
//!
//! It never looks at names. It looks at some thousand steps and asks how values
//! change. A program is a list that a moving number walks through, and what the
//! number lands on tells which handler runs. Registers are the list whose changing
//! slot the instruction names. A stack gets longer and shorter at its end. Memory is
//! where a register or a pointer says which slot changes.
//!
//! Every answer has what was counted for it, and how sure that makes it.
pub mod code;
mod roles;
pub mod tally;
pub mod window;

use super::{
    machine::{Cell, Machine, Part},
    value::{Tag, Value},
};
use code::{Code, Cut, Kind, Operand};
pub use roles::{Role, Sure, What};
use std::{collections::BTreeSet, hash::BuildHasher};
use tally::{Tally, Told, told_elsewhere};
use window::{List, Map, Slot, Window, standing};

/// What the finder is told by someone who knows better.
#[derive(Clone, Copy, Default)]
pub struct Chosen {
    pub position: Option<Cell>,
    pub program: Option<u32>,
}

/// How an instruction names the slot it writes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Turn {
    Same,
    Xor(i64),
    Add(i64),
}

impl Turn {
    pub fn of(self, number: i64) -> i64 {
        match self {
            Self::Same => number,
            // As a page does it, in 32 bits.
            Self::Xor(key) => i64::from(number as i32 ^ key as i32),
            Self::Add(key) => number + key,
        }
    }
}

/// How well the operands of the instructions name the slots of a list.
#[derive(Clone, Debug)]
pub struct Link {
    pub hits: usize,
    pub total: usize,
    pub places: usize,
    pub slots: usize,
    pub turn: Turn,
    /// Which operand it is, by operation.
    pub by_op: Map<Value, usize>,
    gain: f64,
}

/// Names that only hold a piece of the instruction.
pub struct Piece {
    pub place: u32,
    pub key: i64,
    kinds: usize,
    /// It is left over from the step before.
    pub late: bool,
    pub operand: Option<Operand>,
    /// It holds the operation itself, or more of the instruction than that.
    pub main: bool,
    /// The whole instruction, when that is a list or an object.
    pub whole: bool,
    joined: Option<&'static str>,
}

/// A number that moves on most steps.
struct Mover {
    cell: Cell,
    at: Vec<i64>,
}

/// A position, a program, and how the one reads the other.
pub struct Reading {
    pub position: Cell,
    pub code: Code,
    /// What is added to the position.
    pub off: i64,
    pub view: Cut,
    pub operands: Vec<Operand>,
    pub got: Told,
    pub weight: f64,
    pub pieces: Vec<Piece>,
    /// By the place of the list.
    pub links: Map<u32, Link>,
    own: bool,
    list: usize,
    mover: usize,
    ops: Vec<Option<Value>>,
}

impl Reading {
    pub fn at(&self, machine: &Machine, step: u32) -> Option<i64> {
        Some(machine.at(self.position, step).as_whole()? + self.off)
    }

    /// The operation a step runs.
    pub fn op(&self, machine: &Machine, step: u32) -> Option<Value> {
        let value = self.code.read(machine, step, self.at(machine, step)?)?;
        Some(cut(value, self.view))
    }

    pub fn operand(&self, machine: &Machine, step: u32, which: Operand) -> Option<i64> {
        self.code
            .operand(machine, step, self.at(machine, step)?, which)
    }
}

fn cut(value: Value, view: Cut) -> Value {
    match value.as_whole() {
        Some(number) if !view.is_whole() => Value::whole(view.of(number)),
        _ => value,
    }
}

pub enum Verdict {
    Vm(Sure),
    /// No interpreter, or none that shows.
    No,
}

pub struct Found {
    pub from: u32,
    pub steps: u32,
    pub verdict: Verdict,
    pub note: String,
    pub reading: Option<Reading>,
    pub roles: Vec<Role>,
    /// Lists that never changed and are neither of the above.
    pub constants: Vec<u32>,
    pub weight: f64,
}

/// Looks at the steps of `window`. `picked` has what the dispatcher chose at each
/// of them, any number for each handler.
pub fn find(window: &Window, picked: Option<&[u32]>, chosen: Chosen) -> Found {
    let finder = Finder::new(window, picked);
    let mut all = finder.candidates(chosen);
    for reading in &mut all {
        finder.weigh(reading);
    }
    let mut best: Option<usize> = None;
    for (nth, one) in all.iter().enumerate() {
        if best.is_none_or(|best| one.weight > all[best].weight + 1e-9) {
            best = Some(nth);
        }
    }
    let mut second = 0.0f64;
    for (nth, one) in all.iter().enumerate() {
        if best.is_some_and(|best| best != nth && !finder.is_same(one, &all[best])) {
            second = second.max(one.weight);
        }
    }
    let weight = best.map_or(0.0, |best| all[best].weight);
    // Someone said which two these are, so nothing is refused.
    let forced = chosen.position.is_some() && chosen.program.is_some();
    let reading = best
        .filter(|_| forced || weight >= 2.0 && weight >= second * 1.5)
        .map(|best| all.swap_remove(best));
    let (verdict, mut note, reading) = finder.verdict(reading, forced, second);
    if reading.is_none() && (chosen.position.is_some() || chosen.program.is_some()) {
        note =
            "With what you chose, no number walks through a list and decides what each step does."
                .into();
    }
    let (roles, constants) = roles::assign(&finder, reading.as_ref(), &verdict);
    Found {
        from: window.from,
        steps: window.steps as u32,
        verdict,
        note,
        reading,
        roles,
        constants,
        weight,
    }
}

struct Finder<'a> {
    window: &'a Window<'a>,
    picked: Option<&'a [u32]>,
    movers: Vec<Mover>,
    /// What each step changed, as a number, and the part of each place in it.
    effects: Vec<u64>,
    parts: Map<u32, Vec<(usize, u64)>>,
}

impl<'a> Finder<'a> {
    fn new(window: &'a Window<'a>, picked: Option<&'a [u32]>) -> Self {
        let moves = window.moves();
        let mut movers = Vec::new();
        let mut mover = |cell: Cell, at: &[Value]| {
            let at: Option<Vec<i64>> = at.iter().map(|value| value.as_whole()).collect();
            let Some(at) = at else { return };
            let moved = at.windows(2).filter(|pair| pair[0] != pair[1]).count();
            if moved * 10 >= moves * 6 && moved > 0 {
                movers.push(Mover { cell, at });
            }
        };
        for scalar in &window.scalars {
            mover((scalar.place, Part::Itself), &scalar.at);
        }
        for (cell, count) in &window.items {
            if *count as usize * 10 >= moves * 6 {
                mover(*cell, &window.track(*cell));
            }
        }
        let mut finder = Self {
            window,
            picked,
            movers,
            effects: vec![0; moves],
            parts: Map::default(),
        };
        if picked.is_none() {
            finder.note_effects();
        }
        finder
    }

    fn moves(&self) -> usize {
        self.window.moves()
    }

    fn note_effects(&mut self) {
        let hash = foldhash::fast::FixedState::default();
        for list in self.window.lists.iter().filter(|list| !list.text) {
            let part = self.parts.entry(list.place).or_default();
            for (t, one) in &list.moves {
                let kind = if one.swapped { 9 } else { one.count.min(3) };
                part.push((*t, hash.hash_one((list.place, kind, one.grew.clamp(-3, 3)))));
            }
        }
        for scalar in &self.window.scalars {
            let part = self.parts.entry(scalar.place).or_default();
            for (t, pair) in scalar.at.windows(2).enumerate() {
                if pair[0] != pair[1] {
                    part.push((t, hash.hash_one((scalar.place, u64::MAX))));
                }
            }
        }
        for (t, one) in self.parts.values().flatten() {
            self.effects[*t] = self.effects[*t].wrapping_add(*one);
        }
    }

    /// Every number that moves with every list it could be walking through.
    fn candidates(&self, chosen: Chosen) -> Vec<Reading> {
        let mut out = Vec::new();
        for (list, code) in code::programs(self.window) {
            if chosen.program.is_some_and(|place| place != code.place) {
                continue;
            }
            for (mover, one) in self.movers.iter().enumerate() {
                if chosen.position.is_some_and(|cell| cell != one.cell) {
                    continue;
                }
                for off in [0, -1, -2, -3, 1, 2] {
                    self.try_reading(list, &code, mover, off, &mut out);
                }
            }
        }
        out
    }

    fn try_reading(
        &self,
        list: usize,
        code: &Code,
        mover: usize,
        off: i64,
        out: &mut Vec<Reading>,
    ) {
        let position = &self.movers[mover];
        let few = self.moves() / 50;
        let mut raw = Vec::with_capacity(self.moves());
        let mut seen: Map<i64, Value> = Map::default();
        let mut outside = 0;
        for (t, &at) in position.at.iter().enumerate().take(self.moves()) {
            let value = code.read(self.window.machine, self.window.from + t as u32, at + off);
            raw.push(value);
            match value {
                None => {
                    outside += 1;
                    if outside > few {
                        return; // It left the list.
                    }
                }
                // What stood there was overwritten.
                Some(value) if *seen.entry(at).or_insert(value) != value => return,
                Some(_) => {}
            }
        }
        let mut all: Vec<Reading> = Vec::new();
        for view in code.cuts(self.picked.is_some()) {
            let ops: Vec<Option<Value>> = raw
                .iter()
                .map(|value| value.map(|value| cut(value, view)))
                .collect();
            let kinds = ops.iter().collect::<std::collections::HashSet<_>>().len();
            if !(2..=200).contains(&kinds) {
                continue;
            }
            let mut one = Reading {
                position: position.cell,
                code: code.clone(),
                off,
                view,
                operands: code.operands(view),
                got: Told::default(),
                weight: 0.0,
                pieces: Vec::new(),
                links: Map::default(),
                own: false,
                list,
                mover,
                ops,
            };
            if let Some(picked) = self.picked
                && !self.judge(&mut one, picked)
            {
                continue;
            }
            one.pieces = self.pieces(&one);
            // The code cuts one of these numbers that way.
            one.own = !view.is_whole()
                && one
                    .pieces
                    .iter()
                    .any(|piece| piece.operand.is_some_and(|which| which.cut == view));
            if self.picked.is_none() {
                self.judge_by_effect(&mut one);
            }
            all.push(one);
        }
        if all.is_empty() {
            return;
        }
        if self.picked.is_some() {
            // The right cut always names the same handler for the same number.
            let score = |one: &Reading| one.got.weight + if one.own { 1.0 } else { 0.0 };
            let fits = all
                .into_iter()
                .filter(|one| one.got.hits * 100 >= one.got.total * 99);
            out.extend(fits.reduce(|a, b| if score(&b) > score(&a) + 1e-9 { b } else { a }));
            return;
        }
        // Which part of the number is the operation: the part the code itself cuts
        // out, else the whole number, unless a part clearly tells more.
        let owns = all.iter().filter(|one| one.own).count();
        if owns > 1 {
            // It cuts out several: the slots decide which one it is.
            out.extend(all.into_iter().filter(|one| one.own));
            return;
        }
        let top = |a: usize, b: usize| {
            let better = (all[b].own, all[b].got.weight) > (all[a].own, all[a].got.weight);
            if better { b } else { a }
        };
        let mut pick = (0..all.len()).reduce(top).expect("not empty");
        if owns == 0 && all[0].view.is_whole() {
            let read = all[0]
                .pieces
                .iter()
                .any(|piece| piece.main && piece.operand.is_none());
            if read || all[0].got.weight >= all[pick].got.weight - 3.0 {
                pick = 0;
            }
        }
        out.push(all.swap_remove(pick));
    }

    /// Judges a reading by the handlers that ran. False when one number of the
    /// program ran several.
    fn judge(&self, one: &mut Reading, picked: &[u32]) -> bool {
        let mut goes: Map<Option<Value>, u32> = Map::default();
        let few = self.moves() / 100;
        let mut bad = 0;
        for (op, handler) in one.ops.iter().zip(picked) {
            if goes.entry(*op).or_insert(*handler) != handler {
                bad += 1;
                if bad > few {
                    return false;
                }
            }
        }
        let at = &self.movers[one.mover].at;
        let steps = (0..self.moves()).map(|t| (at[t], one.ops[t], picked[t]));
        one.got = told_elsewhere(steps);
        // As many numbers as handlers is what an interpreter has.
        let kinds = picked[..self.moves()].iter().collect::<BTreeSet<_>>().len();
        one.got.weight += if one.got.kinds == kinds { 1.0 } else { 0.0 };
        true
    }

    /// Judges a reading by what each step did, when no handlers are known.
    fn judge_by_effect(&self, one: &mut Reading) {
        let mut skip: BTreeSet<u32> = one.pieces.iter().map(|piece| piece.place).collect();
        if one.position.1 == Part::Itself {
            skip.insert(one.position.0);
        }
        let mut effects = self.effects.clone();
        for place in &skip {
            for (t, part) in self.parts.get(place).into_iter().flatten() {
                effects[*t] = effects[*t].wrapping_sub(*part);
            }
        }
        let at = &self.movers[one.mover].at;
        one.got = told_elsewhere((0..self.moves()).map(|t| {
            let went = at[t + 1] - at[t];
            let went = if (1..=12).contains(&went) { went } else { 0 };
            (at[t], one.ops[t], (went, effects[t]))
        }));
    }

    /// An operand at a step of the window.
    fn operand(&self, one: &Reading, t: usize, which: Operand) -> Option<i64> {
        let at = self.movers[one.mover].at[t] + one.off;
        one.code
            .operand(self.window.machine, self.window.from + t as u32, at, which)
    }

    /// Variables that only hold pieces of the instruction, now or left over from the
    /// step before.
    fn pieces(&self, one: &Reading) -> Vec<Piece> {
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

    /// The writes of a list that an instruction may have named, without the slot
    /// the position itself is in.
    fn slots(&self, list: &List, position: Cell) -> Vec<Slot> {
        let own = |slot: &&Slot| (list.place, Part::Item(slot.at)) != position;
        list.slots.iter().filter(own).copied().collect()
    }

    /// Whether the instruction names the slot of a list that changes: directly, or
    /// after one fixed XOR or addition.
    fn link(&self, one: &Reading, list: &List) -> Option<Link> {
        let slots = self.slots(list, one.position);
        if slots.is_empty() {
            return None;
        }
        let values: Vec<Vec<Option<i64>>> = one
            .operands
            .iter()
            .map(|which| {
                slots
                    .iter()
                    .map(|slot| self.operand(one, slot.t, *which))
                    .collect()
            })
            .collect();
        let mut turns = vec![Turn::Same];
        for (which, values) in one.operands.iter().zip(&values) {
            if which.part || !which.cut.is_whole() {
                continue;
            }
            let pairs = || {
                values
                    .iter()
                    .zip(&slots)
                    .filter_map(|(v, s)| Some(((*v)?, s.at as i64)))
            };
            let xor: Tally<i64> = pairs()
                .map(|(v, at)| i64::from(v as i32 ^ at as i32))
                .collect();
            let add: Tally<i64> = pairs().map(|(v, at)| at - v).collect();
            for (most, turn) in [
                (xor.most(), Turn::Xor as fn(i64) -> Turn),
                (add.most(), Turn::Add),
            ] {
                if let Some((key, count)) = most
                    && key != 0
                    && count as usize * 100 >= slots.len() * 15
                    && !turns.contains(&turn(key))
                {
                    turns.push(turn(key));
                }
            }
        }
        let mut by_op: Vec<(Option<Value>, Vec<usize>)> = Vec::new();
        let mut index: Map<Option<Value>, usize> = Map::default();
        for (nth, slot) in slots.iter().enumerate() {
            let op = one.ops[slot.t];
            let at = *index.entry(op).or_insert(by_op.len());
            if at == by_op.len() {
                by_op.push((op, Vec::new()));
            }
            by_op[at].1.push(nth);
        }
        let different = slots
            .iter()
            .map(|slot| slot.at)
            .collect::<BTreeSet<_>>()
            .len();
        let each = (different.clamp(2, 64) as f64).ln();
        let mut top: Option<Link> = None;
        for turn in turns {
            let fits = |which: usize, nth: &usize| {
                values[which][*nth].is_some_and(|value| turn.of(value) == slots[*nth].at as i64)
            };
            let mut link = Link {
                hits: 0,
                total: slots.len(),
                places: 0,
                slots: different,
                turn,
                by_op: Map::default(),
                gain: if turn == Turn::Same { 0.0 } else { -4.0 },
            };
            let mut places = BTreeSet::new();
            for (op, list) in &by_op {
                let counts = (0..one.operands.len())
                    .map(|which| list.iter().filter(|nth| fits(which, nth)).count());
                let win = counts
                    .enumerate()
                    .fold((0, 0), |a, b| if b.1 > a.1 { b } else { a });
                if win.1 == 0 {
                    continue;
                }
                link.hits += win.1;
                if let Some(op) = op {
                    link.by_op.insert(*op, win.0);
                }
                let here: BTreeSet<i64> = list
                    .iter()
                    .filter(|nth| fits(win.0, nth))
                    .map(|nth| self.movers[one.mover].at[slots[*nth].t])
                    .collect();
                // The first place only picks the operand.
                let tells = (here.len() - 1) as f64 * each - (one.operands.len() as f64).ln() / 2.0;
                link.gain += tells.max(0.0);
                places.extend(here);
            }
            link.places = places.len();
            link.gain *= link.hits as f64 / link.total as f64;
            let clearly =
                |top: &Link| link.hits as f64 > top.hits as f64 + slots.len() as f64 * 0.03;
            if top.as_ref().is_none_or(clearly) {
                top = Some(link);
            }
        }
        top
    }

    /// Adds up three clues that do not depend on each other: what the operation
    /// tells, the slots the operands name, and the variable the instruction is in.
    fn weigh(&self, one: &mut Reading) {
        let mut missed = 0.0f64;
        one.weight = one.got.weight;
        for (nth, list) in self.window.lists.iter().enumerate() {
            if nth == one.list || list.text || list.slots.is_empty() {
                continue;
            }
            let Some(link) = self.link(one, list) else {
                continue;
            };
            if link.hits * 10 >= link.total * 8 && link.slots >= 2 {
                one.weight += link.gain.max(0.0);
                missed = missed.max(((link.total - link.hits) as f64).min(2.0));
            }
            one.links.insert(list.place, link);
        }
        one.weight -= missed;
        // Any loop that reads its data into a variable has such a one, so it can
        // only back up the other two.
        let main = one.pieces.iter().filter(|piece| piece.main);
        if let Some(piece) = main.min_by_key(|piece| (piece.late, usize::MAX - piece.kinds)) {
            let clue = one.got.places as f64 * (piece.kinds.min(16) as f64).ln() / 2.0;
            one.weight += one.weight.min(clue);
        }
        if !one.view.is_whole() {
            one.weight += match (one.own, self.picked.is_some()) {
                (true, _) => 5.0,
                (false, true) => -1.0,
                (false, false) => -3.0,
            };
        }
        if self.window.lists[one.list].touched() > 0 {
            one.weight -= 2.0;
        }
        // A position stays inside its program and gets through most of it.
        let far = self.movers[one.mover]
            .at
            .iter()
            .max()
            .map_or(0, |at| at + one.off);
        if one.weight > 0.0 && far as f64 >= one.code.length as f64 * 0.6 {
            one.weight += 2.0;
        }
    }

    /// Two readings that only name one thing twice.
    fn is_same(&self, a: &Reading, b: &Reading) -> bool {
        let (p, q) = (&self.movers[a.mover].at, &self.movers[b.mover].at);
        let along = p.iter().zip(q).all(|(x, y)| x - y == p[0] - q[0]);
        along
            && (a.list == b.list
                || self.is_twin(&self.window.lists[a.list], &self.window.lists[b.list]))
    }

    /// One list that was copied into another.
    fn is_twin(&self, a: &List, b: &List) -> bool {
        let at = |list: &List, item| self.window.at((list.place, Part::Item(item)), 0);
        a.length == b.length
            && if a.text || b.text {
                a.text && b.text && {
                    let own =
                        |list: &List| self.window.at(standing(self.window.machine, list.place), 0);
                    own(a) == own(b)
                }
            } else {
                // Two lists of objects hold different ones, or say so themselves.
                (0..a.length.min(1 << 16)).all(|item| {
                    let (x, y) = (at(a, item), at(b, item));
                    x == y && !x.holds()
                })
            }
    }

    fn verdict(
        &self,
        reading: Option<Reading>,
        forced: bool,
        second: f64,
    ) -> (Verdict, String, Option<Reading>) {
        let machine = self.window.machine;
        let Some(one) = reading else {
            let note = "No number walks through a list and decides what each step does.";
            return (Verdict::No, note.into(), None);
        };
        // A program jumps about. Data is read from front to back, however often.
        let at = &self.movers[one.mover].at;
        let first = at.iter().min().copied().unwrap_or(0);
        let mut sizes = BTreeSet::new();
        let (mut back, mut away) = (0, 0);
        for pair in at.windows(2) {
            let went = pair[1] - pair[0];
            if went > 0 {
                sizes.insert(went);
            } else if went < 0 {
                back += 1;
                away += usize::from(pair[1] != first);
            }
        }
        let position = machine.path(one.position);
        let program = machine.path((one.code.place, Part::Itself));
        let steps = grouped(self.moves());
        if forced {
            let note =
                format!("You chose {position} and {program}. The rest was worked out from that.");
            (Verdict::Vm(Sure::Unsure), note, Some(one))
        } else if sizes.len() <= 1 && away == 0 {
            let often = if back > 0 {
                format!(", {} times", grouped(back + 1))
            } else {
                String::new()
            };
            let size = match sizes.first() {
                Some(1) | None => "one place".into(),
                Some(size) => format!("{size} places"),
            };
            let note = format!(
                "{position} reads {program} from front to back{often}, always {size} at a time. That is a loop over data, not a program."
            );
            (Verdict::No, note, None)
        } else if back == 0 {
            let note =
                format!("{position} never jumped back. A parser or a decoder looks just the same.");
            (Verdict::Vm(Sure::Unsure), note, Some(one))
        } else if one.weight < 4.0 {
            let note = format!(
                "Only {steps} steps, from {} places in the program. The best guess fits, but that is too little to be sure.",
                one.got.places
            );
            (Verdict::Vm(Sure::Unsure), note, Some(one))
        } else if self.picked.is_some() {
            let strong = one.weight >= 15.0 && one.weight >= second * 3.0;
            let sure = if strong { Sure::Strong } else { Sure::Likely };
            (Verdict::Vm(sure), String::new(), Some(one))
        } else {
            // The values alone. `Model::new` says more once it knows what they do.
            (Verdict::Vm(Sure::Likely), String::new(), Some(one))
        }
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

/// 12,345 for 12345.
pub fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (nth, digit) in digits.chars().enumerate() {
        if nth > 0 && (digits.len() - nth).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}
