//! Guest calls: the steps at which the names of a machine stand for the values of
//! another call.
//!
//! An interpreter written in JavaScript that calls itself for a guest call, or that
//! puts its registers away and takes new ones, has another list under the same name
//! until the call returns. A value is followed inside its own call: what `regs[3]` of
//! the caller held does not come from what the function it called put into its own.
use super::{
    finder::{What, window::Map},
    machine::{Cell, Event, Machine, Part},
    model::Model,
    rows::{Holds, Row},
    spread::spread,
};
use std::sync::{Arc, Mutex};

/// Calls, and items of a list, by which it is told whether each call has its own.
const CALLS: usize = 64;
const ITEMS: u64 = 256;
/// Items that change at once when a list is put away for another, and that can be
/// new when it comes back: what the call gave.
const MANY: u64 = 3;
const NEW: usize = 2;
/// Open calls that a returning list is compared with.
const OPEN: usize = 8;

const NONE: u32 = u32::MAX;

/// The steps of one call: its first, and the first of the caller when it returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Call {
    pub from: u32,
    pub to: u32,
    /// The call it was made in.
    parent: u32,
}

impl Call {
    pub fn has(&self, step: u32) -> bool {
        (self.from..self.to).contains(&step)
    }
}

pub enum Turn {
    Call,
    Return(Call),
}

pub struct Frames {
    calls: Arc<[Call]>,
    /// For each place that was asked for, whether every call has its own.
    own: Mutex<Map<u32, bool>>,
}

impl Frames {
    pub fn new(machine: &Machine, rows: &[Row]) -> Self {
        let mut calls = Vec::new();
        if !machine.site.wasm {
            calls = by_depth(machine);
            let lists = rows.iter().filter_map(|row| match (row.what, row.holds) {
                (What::Registers | What::Variables, Holds::List(place)) => Some(place),
                _ => None,
            });
            for place in lists {
                if !calls.is_empty() {
                    break;
                }
                calls = by_swaps(machine, place);
            }
        }
        Self {
            calls: calls.into(),
            own: Mutex::default(),
        }
    }

    /// The call a step is in, when it is not in the first one.
    pub fn at(&self, step: u32) -> Option<Call> {
        let mut nth = self
            .calls
            .partition_point(|call| call.from <= step)
            .checked_sub(1)?;
        while self.calls[nth].to <= step {
            if self.calls[nth].parent == NONE {
                return None;
            }
            nth = self.calls[nth].parent as usize;
        }
        Some(self.calls[nth])
    }

    /// The call that the instruction of a step made, or the outermost it returned from.
    pub fn turn(&self, step: u32) -> Option<Turn> {
        let call = self.around(step + 1, |call| call.from == step + 1);
        let back = || self.around(step + 1, |call| call.to == step + 1);
        call.map(|_| Turn::Call)
            .or_else(|| back().map(Turn::Return))
    }

    /// The outermost call that `is` right, of those that a step is in or that returned
    /// at it.
    fn around(&self, step: u32, is: impl Fn(&Call) -> bool) -> Option<Call> {
        let last = self.calls.partition_point(|call| call.from <= step);
        let mut nth = last.checked_sub(1)? as u32;
        let mut found = None;
        while nth != NONE {
            let call = self.calls[nth as usize];
            if step <= call.to && is(&call) {
                found = Some(call);
            }
            nth = call.parent;
        }
        found
    }

    /// The step whose instruction gave a cell what it holds at a step, by the changes.
    pub fn last_set(&self, model: &Model, machine: &Machine, cell: Cell, step: u32) -> Option<u32> {
        let mut at = step;
        loop {
            let write = model.last_write(machine, cell, at)?;
            if !self.is_own(machine, cell.0) {
                return write.step.checked_sub(1);
            }
            if let Some(own) = self.at(at)
                && write.step <= own.from
            {
                // The call came with it.
                return own.from.checked_sub(1);
            }
            let Some(call) = self.around(write.step, |call| call.to <= at) else {
                return write.step.checked_sub(1);
            };
            let before = call.from.checked_sub(1)?;
            if machine.at(cell, before) != machine.at(cell, call.to) {
                // What the call gave.
                return Some(call.to - 1);
            }
            at = before;
        }
    }

    /// The first step from one on whose instruction changed a cell, or that ended the
    /// call it is of.
    pub fn next_set(&self, model: &Model, machine: &Machine, cell: Cell, step: u32) -> Option<u32> {
        let own = self.is_own(machine, cell.0);
        let end = own.then(|| self.at(step)).flatten().map(|call| call.to);
        let end = end.filter(|end| *end < machine.steps());
        let mut at = step;
        loop {
            let write = model.next_write(machine, cell, at).map(|write| write.step);
            if let Some(end) = end
                && write.is_none_or(|write| write >= end)
            {
                return Some(end - 1);
            }
            let write = write?;
            let call = own.then(|| self.around(write, |call| call.from > at));
            let Some(call) = call.flatten() else {
                return Some(write - 1);
            };
            if call.to >= machine.steps() {
                return None;
            }
            if machine.at(cell, call.from - 1) != machine.at(cell, call.to) {
                return Some(call.to - 1);
            }
            at = call.to;
        }
    }

    /// Whether a cell that changed as a call returned is as it was before the call.
    pub fn is_back(&self, machine: &Machine, cell: Cell, call: Call) -> bool {
        self.is_own(machine, cell.0)
            && call.from > 0
            && machine.at(cell, call.from - 1) == machine.at(cell, call.to)
    }

    /// When the cell of a step stands for something else at another step: the call that
    /// one of them is in and the other is not.
    pub fn between(&self, machine: &Machine, cell: Cell, step: u32, other: u32) -> Option<Call> {
        if self.calls.is_empty() || !self.is_own(machine, cell.0) {
            return None;
        }
        self.around(other, |call| call.has(other) && !call.has(step))
            .or_else(|| self.around(step, |call| call.has(step) && !call.has(other)))
    }

    /// Whether every call has its own of what stands at a place, or of what it is in.
    fn is_own(&self, machine: &Machine, place: u32) -> bool {
        if self.calls.is_empty() {
            return false;
        }
        let mut one = place;
        loop {
            let known = self.own.lock().unwrap().get(&one).copied();
            let own = known.unwrap_or_else(|| {
                let own = self.comes_back(machine, one);
                self.own.lock().unwrap().insert(one, own);
                own
            });
            if own {
                return true;
            }
            one = machine.place(one).parent;
            if one == super::machine::NONE {
                return false;
            }
        }
    }

    /// Whether what calls did to a place is undone when they return.
    fn comes_back(&self, machine: &Machine, place: u32) -> bool {
        let (mut back, mut kept) = (0, 0);
        for nth in spread(self.calls.len(), CALLS) {
            let call = self.calls[nth];
            if call.from == 0 || call.to >= machine.steps() {
                continue;
            }
            let long = machine.length(place, call.from - 1).min(ITEMS);
            let cells = (0..long).map(Part::Item).chain([Part::Itself]);
            for part in cells {
                let at = |step| machine.at((place, part), step);
                let (before, last, after) = (at(call.from - 1), at(call.to - 1), at(call.to));
                back += u32::from(before == after && last != after);
                kept += u32::from(last == after && before != after);
            }
        }
        back > 4 * kept
    }
}

/// Calls of the interpreter to itself. Those at the first step began before it.
fn by_depth(machine: &Machine) -> Vec<Call> {
    let steps = 0..machine.steps();
    let lowest = steps.clone().map(|step| machine.depth(step)).min();
    let mut calls = Calls::default();
    for step in steps {
        let depth = (machine.depth(step) - lowest.unwrap_or(0)) as usize;
        calls.end(depth, step);
        while calls.open.len() < depth {
            calls.begin(step);
        }
    }
    calls.all
}

#[derive(Default)]
struct Calls {
    all: Vec<Call>,
    /// Those that did not return yet, the innermost last.
    open: Vec<u32>,
}

impl Calls {
    fn begin(&mut self, step: u32) {
        let parent = self.open.last().copied().unwrap_or(NONE);
        self.open.push(self.all.len() as u32);
        self.all.push(Call {
            from: step,
            to: NONE,
            parent,
        });
    }

    /// Returns from all but so many of the open ones.
    fn end(&mut self, left: usize, step: u32) {
        while self.open.len() > left {
            let nth = self.open.pop().expect("it is not empty");
            self.all[nth as usize].to = step;
        }
    }
}

/// Calls at which a list was put away and came back: at its first step another place
/// has just what the list held before.
fn by_swaps(machine: &Machine, place: u32) -> Vec<Call> {
    let mut calls = Calls::default();
    for step in 1..machine.steps() {
        let mut changed = 0;
        for event in machine.events(step) {
            changed += match machine.event(event) {
                Event::One((one, Part::Item(_)), _) if one == place => 1,
                Event::Many(bulk) if bulk.place == place => bulk.count,
                _ => 0,
            };
        }
        if changed < MANY {
            continue;
        }
        let back = calls.open.iter().rev().take(OPEN).position(|nth| {
            let before = calls.all[*nth as usize].from - 1;
            differ(machine, (place, before), (place, step), NEW) <= NEW
        });
        if let Some(back) = back {
            calls.end(calls.open.len() - 1 - back, step);
        } else if is_put_away(machine, place, step) {
            calls.begin(step);
        }
    }
    // One that did not come back may have been no call.
    let mut sure = Calls::default();
    for call in calls.all.into_iter().filter(|call| call.to != NONE) {
        let inside = |nth: &u32| call.from < sure.all[*nth as usize].to;
        let left = sure.open.iter().filter(|nth| inside(nth)).count();
        sure.open.truncate(left);
        sure.begin(call.from);
        sure.all.last_mut().expect("it was put there").to = call.to;
    }
    sure.all
}

/// Whether what a list held before a step came to stand at another place with it.
fn is_put_away(machine: &Machine, place: u32, step: u32) -> bool {
    let long = machine.length(place, step - 1);
    let mut others: Vec<u32> = Vec::new();
    for event in machine.events(step) {
        let other = match machine.event(event) {
            Event::One((one, Part::Item(_)), _) => one,
            Event::Many(bulk) => bulk.place,
            Event::One(..) => continue,
        };
        if other != place && !others.contains(&other) {
            others.push(other);
        }
    }
    long >= MANY
        && others.into_iter().any(|other| {
            machine.length(other, step) == long
                && differ(machine, (place, step - 1), (other, step), 0) == 0
        })
}

/// Items by which two lists differ, counted up to one more than `most`.
fn differ(machine: &Machine, one: (u32, u32), other: (u32, u32), most: usize) -> usize {
    let long = machine
        .length(one.0, one.1)
        .max(machine.length(other.0, other.1));
    let item = |(place, step): (u32, u32), at| machine.at((place, Part::Item(at)), step);
    let same = |at: &u64| {
        let (one, other) = (item(one, *at), item(other, *at));
        // An object that stands in both lists is the same as itself in one of them.
        one == other || one.holds() && other.holds()
    };
    (0..long).filter(|at| !same(at)).take(most + 1).count()
}
