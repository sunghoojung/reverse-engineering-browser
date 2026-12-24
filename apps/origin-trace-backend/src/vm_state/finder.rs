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
pub mod codes;
mod names;
mod pairs;
mod pieces;
mod rivals;
mod roles;
mod slots;
pub mod tally;
pub mod window;

use super::{
    machine::{Cell, Machine, Part},
    spread::spread,
    value::Value,
};
use code::{Candidate, Code, Cut, Operand};
use codes::Codes;
use foldhash::fast::FixedState;
use names::Family;
pub use names::Names;
use pairs::LeftOut;
pub use pieces::Piece;
pub use roles::{Role, Sure, Top, What};
pub use slots::{Link, Turn};
use std::{
    cell::OnceCell,
    collections::{BTreeSet, HashSet},
    hash::BuildHasher,
    sync::atomic::{AtomicBool, Ordering},
};
use tally::{Told, told_elsewhere};
use window::{List, Map, Window, standing};

/// What the finder is told by someone who knows better.
#[derive(Clone, Copy, Default)]
pub struct Chosen {
    pub position: Option<Cell>,
    pub program: Option<u32>,
    /// Numbers from where the position points to the operation.
    pub offset: Option<i64>,
}

/// Lists that are held against the instructions, those with the most writes. A page that
/// changes more of them on its way through a program would take minutes.
const BUSY: usize = 128;

/// What has to speak for a reading.
const ENOUGH: f64 = 2.0;

/// A number that moves on most steps.
struct Mover {
    cell: Cell,
    at: Vec<i64>,
    /// It goes up and down by one or two, as a number does that points into a stack.
    points: bool,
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
    /// Registers that are variables of their own.
    pub names: Option<Names>,
    /// The programs that stood there, one after the other.
    pub codes: Codes,
    own: bool,
    list: usize,
    /// Steps on which something in the program was written.
    writes: usize,
    /// Steps that went back to another place than its start, as only a jump does.
    pub away: usize,
    mover: usize,
    ops: Vec<Option<Value>>,
    /// Which program stood there at each step of the window.
    numbers: Vec<u32>,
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

/// How far a number went between two steps.
fn went(pair: &[Value]) -> Option<i64> {
    pair[1].as_whole()?.checked_sub(pair[0].as_whole()?)
}

/// Whether a number goes up and down by one or two, as one does that points into a stack.
fn is_pointer(at: &[Value]) -> bool {
    let ways = || at.windows(2).map(went);
    ways().all(|way| way.is_some_and(|way| way.abs() <= 2))
        && [1, -1]
            .iter()
            .all(|way| ways().flatten().any(|went| went.signum() == *way))
}

/// Puts another sentence behind what is said already.
pub fn add_note(note: &mut String, more: &str) {
    if !note.is_empty() {
        note.push(' ');
    }
    note.push_str(more);
}

/// The lists with the most writes that an instruction may have named, by their numbers.
fn busiest(window: &Window, most: usize) -> BTreeSet<usize> {
    let lists = window.lists.iter().enumerate();
    let mut all: Vec<(usize, &List)> = lists
        .filter(|(_, list)| !list.text && !list.slots.is_empty())
        .collect();
    all.sort_by_key(|(_, list)| std::cmp::Reverse(list.slots.len()));
    all.into_iter().take(most).map(|one| one.0).collect()
}

/// How many different ones there are.
fn kinds(at: &[Value]) -> usize {
    at.iter().collect::<HashSet<_, FixedState>>().len()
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
    /// Whether another number can be the operation just as well, and where that is,
    /// counted from the position, when it is one of the same instruction.
    pub doubted: bool,
    pub other_offset: Option<i64>,
    pub roles: Vec<Role>,
    /// Lists that never changed in the whole run and are neither of the above.
    pub constants: Vec<u32>,
    pub weight: f64,
}

/// Looks at the steps of `window`. `None` when `ended` was set before it was done.
pub fn find(window: &Window, chosen: Chosen, ended: &AtomicBool) -> Option<Found> {
    let finder = Finder::new(window, ended);
    let (mut all, left_out) = finder.candidates(chosen);
    for reading in all.iter_mut().take_while(|_| !finder.is_ended()) {
        finder.weigh(reading);
    }
    // Any list looks like a program to a number that comes back to the same few slots.
    let points = |one: &Reading| finder.movers[one.mover].points;
    if all.iter().any(|one| !points(one) && one.weight >= ENOUGH) {
        all.retain(|one| !points(one));
    }
    let mut best: Option<usize> = None;
    for (nth, one) in all.iter().enumerate() {
        if best.is_none_or(|best| one.weight > all[best].weight + 1e-9) {
            best = Some(nth);
        }
    }
    let weight = best.map_or(0.0, |best| all[best].weight);
    // Someone said which two these are, so nothing is refused.
    let forced = chosen.position.is_some() && chosen.program.is_some();
    let taken = forced || chosen.offset.is_some();
    let reading = best
        .filter(|_| taken || weight >= ENOUGH)
        .map(|best| finder.choose(&all, best));
    let (reading, doubt) = reading.map_or((None, None), |(best, doubt)| {
        (Some(all.swap_remove(best)), doubt)
    });
    let (mut verdict, mut note, reading) = finder.verdict(reading, forced);
    let (mut doubted, mut other_offset) = (false, None);
    if let (Some(doubt), Some(reading), Verdict::Vm(sure)) = (doubt, &reading, &mut verdict) {
        *sure = Sure::Unsure;
        doubted = true;
        add_note(&mut note, &doubt.note);
        other_offset = doubt.offset.filter(|offset| *offset != reading.off);
    }
    if reading.is_none() && (chosen.position.is_some() || chosen.program.is_some()) {
        note =
            "With what you chose, no number walks through a list and decides what each step does."
                .into();
    }
    if left_out != LeftOut::default() {
        add_note(&mut note, &left_out.words());
    }
    let (roles, constants) = roles::assign(&finder, reading.as_ref(), &verdict);
    // What an ended search left out is not known here.
    (!finder.is_ended()).then_some(Found {
        from: window.from,
        steps: window.steps as u32,
        verdict,
        note,
        reading,
        doubted,
        other_offset,
        roles,
        constants,
        weight,
    })
}

struct Finder<'a> {
    window: &'a Window<'a>,
    /// Nobody waits for it any more.
    ended: &'a AtomicBool,
    movers: Vec<Mover>,
    /// What each step changed, as a number, and the part of each place in it.
    effects: Vec<u64>,
    /// The same of the lists alone.
    written: Vec<u64>,
    parts: Map<u32, Vec<(usize, u64)>>,
    /// Numbers that can point at a slot, once they were looked for.
    pointers: OnceCell<Vec<roles::Pointer>>,
    /// Different values of each variable.
    kinds: Vec<usize>,
    /// The lists that are written to most, by their numbers in the window.
    busy: BTreeSet<usize>,
    /// Variables of which an instruction can name one.
    families: Vec<Family>,
}

impl<'a> Finder<'a> {
    fn new(window: &'a Window<'a>, ended: &'a AtomicBool) -> Self {
        let moves = window.moves();
        let mut movers = Vec::new();
        let mut mover = |cell: Cell, values: &[Value]| {
            let at: Option<Vec<i64>> = values.iter().map(|value| value.as_whole()).collect();
            let Some(at) = at else { return };
            let moved = at.windows(2).filter(|pair| pair[0] != pair[1]).count();
            if moved * 10 >= moves * 6 && moved > 0 {
                let points = is_pointer(values);
                movers.push(Mover { cell, at, points });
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
            ended,
            movers,
            effects: vec![0; moves],
            written: vec![0; moves],
            parts: Map::default(),
            pointers: OnceCell::new(),
            kinds: window.scalars.iter().map(|one| kinds(&one.at)).collect(),
            busy: busiest(window, BUSY),
            families: names::families(window),
        };
        finder.note_effects();
        finder
    }

    fn moves(&self) -> usize {
        self.window.moves()
    }

    fn is_ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }

    fn note_effects(&mut self) {
        let hash = FixedState::default();
        for list in self.window.lists.iter().filter(|list| !list.text) {
            let part = self.parts.entry(list.place).or_default();
            for (t, one) in &list.moves {
                let kind = if one.swapped { 9 } else { one.count.min(3) };
                part.push((*t, hash.hash_one((list.place, kind, one.grew.clamp(-3, 3)))));
            }
        }
        for (t, one) in self.parts.values().flatten() {
            self.written[*t] = self.written[*t].wrapping_add(*one);
        }
        for scalar in &self.window.scalars {
            let part = self.parts.entry(scalar.place).or_default();
            let points = is_pointer(&scalar.at);
            for (t, pair) in scalar.at.windows(2).enumerate() {
                if pair[0] != pair[1] {
                    // What is pushed and what is popped is told by the way it went.
                    let went = went(pair).filter(|_| points);
                    part.push((t, hash.hash_one((scalar.place, went.unwrap_or(i64::MAX)))));
                }
            }
        }
        for (t, one) in self.parts.values().flatten() {
            self.effects[*t] = self.effects[*t].wrapping_add(*one);
        }
    }

    /// Every number that moves with every list it is likely to be walking through, and
    /// what was not looked at.
    fn candidates(&self, chosen: Chosen) -> (Vec<Reading>, LeftOut) {
        let (lists, pairs, left_out) = self.pairs(chosen);
        let mut out = Vec::new();
        for pair in pairs {
            let one = &lists[pair.list];
            let codes = self.codes(one, pair.mover);
            for off in pair.offs {
                if self.is_ended() {
                    break;
                }
                self.try_reading(one, &codes, pair.mover, off, &mut out);
            }
        }
        (out, left_out)
    }

    /// The programs that stood at a place of the window, and the number of the one at
    /// each step.
    fn codes(&self, one: &Candidate, mover: usize) -> (Codes, Vec<u32>) {
        let from = self.window.from;
        let steps = (from, from + self.window.steps as u32);
        let at = &self.movers[mover].at;
        let codes = Codes::new(&one.changes, steps, one.length, |step| {
            at.get((step - from) as usize).copied()
        });
        let numbers = if codes.is_one() {
            vec![0; self.window.steps]
        } else {
            (steps.0..steps.1).map(|step| codes.at(step)).collect()
        };
        (codes, numbers)
    }

    fn try_reading(
        &self,
        candidate: &Candidate,
        (codes, numbers): &(Codes, Vec<u32>),
        mover: usize,
        off: i64,
        out: &mut Vec<Reading>,
    ) {
        let (code, position) = (&candidate.code, &self.movers[mover]);
        let read = |t: usize, ahead: i64| {
            let step = self.window.from + t as u32;
            code.read(self.window.machine, step, position.at[t] + off + ahead)
        };
        let few = self.moves() / 50;
        let mut raw = Vec::with_capacity(self.moves());
        let mut seen: Map<(u32, i64), Value> = Map::default();
        let mut outside = 0;
        for t in 0..self.moves() {
            let value = read(t, 0);
            raw.push(value);
            match value {
                None => {
                    outside += 1;
                    if outside > few {
                        return; // It left the list.
                    }
                }
                // What stood there was overwritten.
                Some(value)
                    if *seen.entry((numbers[t], position.at[t])).or_insert(value) != value =>
                {
                    return;
                }
                Some(_) => {}
            }
        }
        let spots = self.spots(code, codes, (mover, off));
        let mut all: Vec<Reading> = Vec::new();
        for view in code.cuts() {
            let ops: Vec<Option<Value>> = raw
                .iter()
                .map(|value| value.map(|value| cut(value, view)))
                .collect();
            let kinds = ops
                .iter()
                .flatten()
                .collect::<HashSet<_, FixedState>>()
                .len();
            if !(2..=200).contains(&kinds) {
                continue;
            }
            let mut one = Reading {
                position: position.cell,
                code: code.clone(),
                codes: codes.clone(),
                off,
                view,
                operands: code.operands(view),
                got: Told::default(),
                weight: 0.0,
                pieces: Vec::new(),
                links: Map::default(),
                names: None,
                own: false,
                list: candidate.list,
                writes: codes.writes,
                away: 0,
                mover,
                ops,
                numbers: numbers.clone(),
            };
            one.pieces = self.pieces(&one);
            // The code cuts one of these numbers that way.
            one.own = !view.is_whole()
                && one
                    .pieces
                    .iter()
                    .any(|piece| piece.operand.is_some_and(|which| which.cut == view));
            one.got = self.told(&one, self.effects.clone(), &spots);
            all.push(one);
        }
        if all.is_empty() {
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
        // Where most instructions are one large number, each way to cut it can be the right
        // one, and how the values move does not tell them apart. `choose` does.
        let large = |value: &&Value| {
            value
                .as_whole()
                .is_some_and(|number| !(0..=0xff).contains(&number))
        };
        if owns == 0 && seen.values().filter(large).count() * 2 >= seen.len() {
            out.extend(all);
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

    /// One place of the program for each step, however often it runs. Two programs made
    /// from one pattern have most of their places in common.
    fn spots(&self, code: &Code, codes: &Codes, (mover, off): (usize, i64)) -> Vec<i64> {
        let (at, hash) = (&self.movers[mover].at, FixedState::default());
        if codes.is_one() {
            return at.clone();
        }
        let near = |t: usize| {
            let step = self.window.from + t as u32;
            let read = |ahead| {
                let at = at[t] + off + ahead;
                code.read(self.window.machine, step, at)
            };
            hash.hash_one((at[t], [0, 1, 2, 3].map(read))) as i64
        };
        (0..self.moves()).map(near).collect()
    }

    /// Judges a reading by what each step did, `effects`.
    fn told(&self, one: &Reading, mut effects: Vec<u64>, spots: &[i64]) -> Told {
        let mut skip: BTreeSet<u32> = one.pieces.iter().map(|piece| piece.place).collect();
        if one.position.1 == Part::Itself {
            skip.insert(one.position.0);
        }
        // Another program is no effect of the instruction that brought it.
        for body in one.code.bodies() {
            skip.insert(body);
            skip.extend(self.window.machine.children(body));
        }
        skip.insert(one.code.place);
        for place in &skip {
            for (t, part) in self.parts.get(place).into_iter().flatten() {
                effects[*t] = effects[*t].wrapping_sub(*part);
            }
        }
        let at = &self.movers[one.mover].at;
        told_elsewhere((0..self.moves()).map(|t| {
            let went = at[t + 1] - at[t];
            let went = if (1..=12).contains(&went) { went } else { 0 };
            (spots[t], one.ops[t], (went, effects[t]))
        }))
    }

    /// An operand at a step of the window.
    fn operand(&self, one: &Reading, t: usize, which: Operand) -> Option<i64> {
        let at = self.movers[one.mover].at[t] + one.off;
        one.code
            .operand(self.window.machine, self.window.from + t as u32, at, which)
    }

    /// Adds up three clues that do not depend on each other: what the operation
    /// tells, the slots the operands name, and the variable the instruction is in.
    fn weigh(&self, one: &mut Reading) {
        let mut missed = 0.0f64;
        one.weight = one.got.weight;
        self.name_registers(one);
        for (nth, list) in self.busy.iter().map(|nth| (*nth, &self.window.lists[*nth])) {
            if nth == one.list {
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
            one.weight += if one.own { 5.0 } else { -3.0 };
        }
        if one.writes > 0 {
            one.weight -= 2.0;
        }
        // A position stays inside its program and gets through most of it.
        let mut far = vec![0i64; one.codes.all.len()];
        for (number, at) in one.numbers.iter().zip(&self.movers[one.mover].at) {
            let far = &mut far[*number as usize];
            *far = (*far).max(at + one.off);
        }
        let mut each = far.iter().zip(&one.codes.all);
        let most = each.any(|(far, code)| *far as f64 >= code.length as f64 * 0.6);
        if one.weight > 0.0 && most {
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

    /// One list that was copied into another, and that is the same to the end: both
    /// changed at the same steps, or neither did.
    fn is_twin(&self, a: &List, b: &List) -> bool {
        let still = a.touched() + b.touched() == 0 && !a.turns && !b.turns;
        a.length == b.length
            && a.moves.keys().eq(b.moves.keys())
            && self.is_alike(a, b, 0)
            && (still || self.is_alike(a, b, self.window.steps - 1))
    }

    fn is_alike(&self, a: &List, b: &List, t: usize) -> bool {
        let at = |list: &List, item| self.window.at((list.place, Part::Item(item)), t);
        let length = |list: &List| {
            let step = self.window.from + t as u32;
            self.window.machine.length(list.place, step)
        };
        length(a) == length(b)
            && if a.text || b.text {
                a.text && b.text && {
                    let own =
                        |list: &List| self.window.at(standing(self.window.machine, list.place), t);
                    own(a) == own(b)
                }
            } else {
                // Two lists of objects hold different ones, or say so themselves.
                spread(a.length as usize, 1 << 16).all(|item| {
                    let (x, y) = (at(a, item as u64), at(b, item as u64));
                    x == y && !x.holds()
                })
            }
    }

    fn verdict(
        &self,
        reading: Option<Reading>,
        forced: bool,
    ) -> (Verdict, String, Option<Reading>) {
        let machine = self.window.machine;
        let Some(mut one) = reading else {
            let note =
                "No number was found that walks through a list and decides what each step does.";
            return (Verdict::No, note.into(), None);
        };
        // A program jumps about. Data is read from front to back, however often.
        let at = &self.movers[one.mover].at;
        let mut first: Vec<i64> = vec![i64::MAX; one.codes.all.len()];
        for (number, at) in one.numbers.iter().zip(at) {
            let first = &mut first[*number as usize];
            *first = (*first).min(*at);
        }
        let mut sizes = BTreeSet::new();
        let (mut back, mut away) = (0, 0);
        for (pair, number) in at.windows(2).zip(one.numbers.windows(2)) {
            let went = pair[1] - pair[0];
            let started = pair[1] == first[number[1] as usize];
            if number[0] != number[1] {
                // Into the middle of another program: a call came back.
                away += usize::from(!started);
            } else if went > 0 {
                sizes.insert(went);
            } else if went < 0 {
                back += 1;
                away += usize::from(!started);
            }
        }
        one.away = away;
        let position = machine.path(one.position);
        let program = machine.path((one.code.place, Part::Itself));
        let steps = grouped(self.moves());
        if forced {
            let note =
                format!("You chose {position} and {program}. The rest was worked out from that.");
            (Verdict::Vm(Sure::Unsure), note, Some(one))
        } else if sizes.len() <= 1 && away == 0 {
            let named = one.links.iter().filter(|(_, link)| link.is_clear());
            let named: Vec<String> = named
                .map(|(place, _)| machine.path((*place, Part::Itself)))
                .collect();
            let often = if back > 0 {
                format!(", {} times", grouped(back + 1))
            } else {
                String::new()
            };
            let size = match sizes.first() {
                Some(1) | None => "one place".into(),
                Some(size) => format!("{size} places"),
            };
            let how = format!(
                "{position} reads {program} from front to back{often}, always {size} at a time."
            );
            if named.is_empty() {
                let note = format!("{how} That is how a loop goes over data.");
                return (Verdict::No, note, None);
            }
            let mut named = named;
            named.sort();
            let note = format!(
                "{how} That is how a loop goes over data. But the numbers there name the slots of {} that change, as the instructions of a program without a jump do.",
                named.join(" and ")
            );
            (Verdict::Vm(Sure::Unsure), note, Some(one))
        } else if away == 0 {
            let went = if back == 0 {
                "never jumped back"
            } else {
                "only went on, or back to the start"
            };
            let note = format!("{position} {went}. A parser or a decoder looks just the same.");
            (Verdict::Vm(Sure::Unsure), note, Some(one))
        } else if one.weight < 4.0 {
            let note = format!(
                "Only {steps} steps, from {} places in the program. The best guess fits, but that is too little to be sure.",
                one.got.places
            );
            (Verdict::Vm(Sure::Unsure), note, Some(one))
        } else {
            // The values alone. `Model::new` says more once it knows what they do.
            (Verdict::Vm(Sure::Likely), String::new(), Some(one))
        }
    }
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
