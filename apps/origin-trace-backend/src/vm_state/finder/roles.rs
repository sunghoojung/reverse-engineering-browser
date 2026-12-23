//! What each value that changes is for, once the position and the program are known.
mod links;
mod top;

use super::{
    Finder, Link, Piece, Reading, Turn, Verdict,
    code::Kind,
    grouped,
    tally::{Tally, told},
    window::{List, Map, Slot, Window, standing},
};
use crate::vm_state::{
    machine::{
        Cell, Machine, NONE, Part,
        still::{ASKED, Around},
    },
    spread::{some_of, spread},
    value::{Tag, Value},
};
use links::*;
use serde::Serialize;
use std::{collections::BTreeSet, ops::Range};
pub use top::Top;
use top::top;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Sure {
    Unsure,
    Likely,
    Strong,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Hash)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Position,
    Program,
    Instruction,
    Registers,
    /// Slots the instruction names, in a machine that has a stack as well.
    Variables,
    Register,
    Stack,
    StackPointer,
    Memory,
    Pointer,
    Output,
    /// It changes with some instructions, and may be left over from them.
    Scratch,
    Counter,
    Flag,
    Handlers,
    Alias,
    Unknown,
}

pub struct Role {
    pub cell: Cell,
    pub what: What,
    pub sure: Sure,
    pub why: String,
    /// What it is a second name of.
    pub twin: Option<Cell>,
    /// A program the machine writes to as well.
    pub also_memory: bool,
    /// Whether it is a stack that a number points into, and where its top is.
    pub is_pointed: bool,
    pub top: Option<Top>,
}

/// Items of a list that are looked at for the numbers in it.
const ITEMS: u64 = 4096;
/// Items that can be a pointer: the busiest of those that changed.
const POINTERS: usize = 2048;
/// Writes for which every number the machine holds is looked at, and how many of those
/// numbers that did not change.
const NEAR: usize = 256;
const STILL: usize = 4096;

/// A number that can point at a slot.
pub(super) struct Pointer {
    cell: Cell,
    /// `NOT_ONE` on a step on which it was no whole number.
    at: Vec<i64>,
    moves: bool,
    /// It goes up and down by one or two.
    steady: bool,
}

const NOT_ONE: i64 = i64::MIN;

impl Pointer {
    fn at(&self, t: usize) -> Option<i64> {
        Some(self.at[t]).filter(|at| *at != NOT_ONE)
    }
}

struct Said<'a> {
    machine: &'a Machine,
    /// The steps that were looked at.
    steps: Range<u32>,
    /// Cells that can still be asked for their changes at other steps.
    left: u64,
    roles: Vec<Role>,
    done: BTreeSet<(u32, Option<u64>)>,
}

fn key(cell: Cell) -> (u32, Option<u64>) {
    (
        cell.0,
        if let Part::Item(at) = cell.1 {
            Some(at)
        } else {
            None
        },
    )
}

fn whole(place: u32) -> Cell {
    (place, Part::Itself)
}

impl Said<'_> {
    fn has(&self, cell: Cell) -> bool {
        self.done.contains(&key(cell))
    }

    fn say(&mut self, cell: Cell, what: What, sure: Sure, why: String) -> Option<&mut Role> {
        if !self.done.insert(key(cell)) {
            return None;
        }
        self.roles.push(Role {
            cell,
            what,
            sure,
            why,
            twin: None,
            also_memory: false,
            is_pointed: false,
            top: None,
        });
        self.roles.last_mut()
    }

    /// Something else about it is now better known.
    fn say_instead(&mut self, cell: Cell, what: What, sure: Sure, why: String) {
        if self.done.remove(&key(cell)) {
            self.roles.retain(|role| role.cell != cell);
        }
        self.say(cell, what, sure, why);
    }
}

fn of(hits: usize, total: usize) -> String {
    format!("{} of {}", grouped(hits), grouped(total))
}

fn some(count: usize, one: &str, more: &str) -> String {
    format!("{} {}", grouped(count), if count == 1 { one } else { more })
}

/// The roles, and the lists that never changed.
pub(super) fn assign(
    finder: &Finder,
    reading: Option<&Reading>,
    verdict: &Verdict,
) -> (Vec<Role>, Vec<u32>) {
    let machine = finder.window.machine;
    let window = finder.window;
    let mut said = Said {
        machine,
        steps: window.from..window.from + window.steps as u32,
        left: ASKED,
        roles: Vec::new(),
        done: BTreeSet::new(),
    };
    if let (Some(one), Verdict::Vm(sure)) = (reading, verdict) {
        said.program(finder, one, *sure);
    }
    let live: Vec<&List> = finder
        .window
        .lists
        .iter()
        .filter(|list| !list.text && list.touched() > 0 && !said.has(whole(list.place)))
        .collect();
    let link = |list: &List| reading.and_then(|one| one.links.get(&list.place));
    let slots: Map<u32, Vec<Slot>> = live
        .iter()
        .map(|list| {
            let position = reading.map_or((NONE, Part::Itself), |one| one.position);
            (list.place, finder.slots(list, position))
        })
        .collect();
    for list in &live {
        said.stack_or_output(finder, list, link(list));
    }
    for list in &live {
        if let Some(link) = link(list) {
            said.registers(list, link, reading);
        }
    }
    let registers: Vec<u32> = said
        .roles
        .iter()
        .filter(|role| role.what == What::Registers)
        .map(|role| role.cell.0)
        .collect();
    let pointers = finder.pointers.get_or_init(|| pointers(finder.window));
    let is_busy = |list: &List| {
        let nths = finder.busy.iter();
        nths.map(|nth| finder.window.lists[*nth].place)
            .any(|place| place == list.place)
    };
    for list in &live {
        if !said.has(whole(list.place)) && slots[&list.place].len() >= 3 && !is_busy(list) {
            let why = format!(
                "It changed on {}. {} lists changed, and this is none of the {} that did most often, which were looked at.",
                some(list.touched(), "step", "steps"),
                grouped(live.len()),
                finder.busy.len()
            );
            said.say(whole(list.place), What::Unknown, Sure::Unsure, why);
        }
    }
    for list in live.iter().take_while(|_| !finder.is_ended()) {
        if !said.has(whole(list.place)) && slots[&list.place].len() >= 3 {
            let search = Search {
                finder,
                reading,
                pointers,
                registers: &registers,
            };
            said.memory(&search, &live, list, &slots[&list.place], link(list));
        }
    }
    for list in &live {
        let (count, hits) = (
            slots[&list.place].len(),
            link(list).map(|link| link.hits == link.total),
        );
        let what = if hits == Some(true) && count > 0 {
            What::Registers
        } else {
            What::Unknown
        };
        let why = if count > 0 {
            format!(
                "Only {} seen. That is too few to tell.",
                some(count, "write", "writes")
            )
        } else {
            format!(
                "It changed on {}, many slots at once.",
                some(list.touched(), "step", "steps")
            )
        };
        said.say(whole(list.place), what, Sure::Unsure, why);
    }
    said.second_names(&slots);
    said.scalars(finder, reading);
    let mut constants = Vec::new();
    for list in &finder.window.lists {
        let quiet = list.touched() == 0 && !list.turns;
        if !quiet || list.length == 0 || said.has(whole(list.place)) {
            continue;
        }
        let look = list.length.min(ITEMS);
        let functions = |item: &u64| {
            finder.window.at((list.place, Part::Item(*item)), 0).tag() == Tag::Function
        };
        let still = said.still(list.place);
        if !list.text && (0..look).filter(functions).count() as u64 * 2 > look {
            let why = format!(
                "{} It holds {}.",
                still.unwrap_or(NEVER.into()),
                some(list.length as usize, "function", "functions")
            );
            said.say(whole(list.place), What::Handlers, Sure::Likely, why);
        } else if let Some(why) = still {
            said.say(whole(list.place), What::Unknown, Sure::Unsure, why);
        } else {
            constants.push(list.place);
        }
    }
    said.same_as(finder);
    (said.finish(reading.is_some(), verdict), constants)
}

const NEVER: &str = "It never changed.";

/// Numbers that move, and items that changed.
pub(super) fn pointers(window: &Window) -> Vec<Pointer> {
    let mut out = Vec::new();
    let mut add = |cell: Cell, at: &[Value]| {
        let at: Vec<i64> = at
            .iter()
            .map(|value| value.as_whole().unwrap_or(NOT_ONE))
            .collect();
        if at.iter().any(|at| *at != NOT_ONE) {
            let ways = || {
                let both = |two: &&[i64]| !two.contains(&NOT_ONE);
                at.windows(2).filter(both).map(|two| two[1] - two[0])
            };
            out.push(Pointer {
                cell,
                moves: at.windows(2).any(|two| two[0] != two[1]),
                steady: ways().all(|way| way.abs() <= 2) && ways().any(|way| way < 0),
                at,
            });
        }
    };
    for scalar in &window.scalars {
        add(whole(scalar.place), &scalar.at);
    }
    let mut items = window.items.clone();
    items.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    for (cell, _) in items.iter().take(POINTERS) {
        add(*cell, &window.track(*cell));
    }
    out
}

struct Search<'a> {
    finder: &'a Finder<'a>,
    reading: Option<&'a Reading>,
    pointers: &'a [Pointer],
    registers: &'a [u32],
}

/// The writes of each operation.
fn by_op<'s>(reading: &Reading, slots: &'s [Slot]) -> Vec<Vec<&'s Slot>> {
    let mut index: Map<Option<Value>, usize> = Map::default();
    let mut out: Vec<Vec<&Slot>> = Vec::new();
    for slot in slots {
        let at = *index.entry(reading.ops[slot.t]).or_insert(out.len());
        if at == out.len() {
            out.push(Vec::new());
        }
        out[at].push(slot);
    }
    out
}

impl Said<'_> {
    /// Says when a list changed in which nothing did at the steps that were looked at.
    /// `None` when nothing ever changed it.
    fn still(&mut self, list: u32) -> Option<String> {
        let (from, to) = (self.steps.start, self.steps.end);
        if from == 0 && to == self.machine.steps() {
            return None;
        }
        let looked = format!(
            "It did not change at the steps that were looked at, {} to {}",
            grouped(from as usize),
            grouped(to as usize - 2)
        );
        match self.machine.around(list, from..to, &mut self.left) {
            None => Some(format!("{looked}.")),
            Some(Around {
                after: Some(step), ..
            }) => Some(format!(
                "{looked}, but it did at step {}.",
                grouped(step as usize - 1)
            )),
            Some(Around { before: 0, .. }) => None,
            Some(Around { before, .. }) => Some(format!(
                "Step {} was the last that changed it.",
                grouped(before as usize - 1)
            )),
        }
    }

    /// The next change of a list after the steps that were looked at.
    fn after(&mut self, list: u32) -> Option<Option<u32>> {
        let around = self
            .machine
            .around(list, self.steps.clone(), &mut self.left);
        around.map(|around| around.after)
    }

    fn program(&mut self, finder: &Finder, one: &Reading, sure: Sure) {
        let machine = self.machine;
        let (position, program) = (
            machine.path(one.position),
            machine.path(whole(one.code.place)),
        );
        let spot = match one.off {
            0 => position.clone(),
            off if off > 0 => format!("{position} + {off}"),
            off => format!("{position} - {}", -off),
        };
        let number = match (one.view.is_whole(), one.code.kind) {
            (false, _) => {
                let words = one.view.words();
                format!("B{} of the number", &words[1..])
            }
            (true, Kind::Lists) => "The first part".into(),
            (true, Kind::Text) => "The character".into(),
            (true, Kind::Numbers) => "The number".into(),
        };
        let (got, tells) = (one.got, if one.view.is_whole() { "tells" } else { "tell" });
        let why = if got.total >= 4 && got.weight > 0.0 {
            format!(
                "{number} at {program}[{spot}] {tells} what the step does. Checked between different places in the program, that is right at {}; guessing is right at {}.",
                of(got.hits, got.total),
                grouped(got.base)
            )
        } else {
            format!(
                "It walks through {program}, and the numbers beside it name the slots that change."
            )
        };
        self.say(one.position, What::Position, sure, why);
        let list = &finder.window.lists[one.list];
        for other in &finder.window.lists {
            if other.place != list.place && !finder.is_ended() && finder.is_twin(list, other) {
                let (one, two) = (self.after(list.place), self.after(other.place));
                if one.is_none() || one != two {
                    continue;
                }
                let why = format!("It holds the same as {program}.");
                if let Some(role) = self.say(whole(other.place), What::Alias, Sure::Strong, why) {
                    role.twin = Some(whole(list.place));
                }
            }
        }
        let mut changed = String::new();
        if !one.codes.is_one() {
            changed = format!(
                " {} programs stood there, one after the other, and another one was put there on {}.",
                grouped(one.codes.all.len()),
                some(one.codes.turns(), "step", "steps")
            );
        }
        if one.writes > 0 {
            changed += &format!(
                " Something in it changed on {}, but never where the program was read, so it is memory too.",
                some(one.writes, "step", "steps")
            );
        } else if one.codes.is_one() {
            let still = self.still(list.place);
            changed = format!(" {}", still.unwrap_or(NEVER.into()));
        }
        let why = format!(
            "{position} walks through it.{changed} {} different instructions ran.",
            got.kinds
        );
        if let Some(role) = self.say(whole(list.place), What::Program, sure, why) {
            role.also_memory = one.writes > 0;
        }
        for body in one.code.bodies().filter(|body| *body != list.place) {
            let why = format!("It is a program that {program} was at some steps.");
            if let Some(role) = self.say(whole(body), What::Alias, Sure::Strong, why) {
                role.twin = Some(whole(list.place));
            }
        }
        for piece in &one.pieces {
            self.say(
                whole(piece.place),
                What::Instruction,
                Sure::Strong,
                piece_words(piece, one.code.kind),
            );
        }
    }

    /// A list that is pushed to and popped from, or that only grows.
    fn stack_or_output(&mut self, finder: &Finder, list: &List, link: Option<&Link>) {
        let moves = finder.moves();
        let often = |count: usize| count * 100 >= moves * 3;
        if often(list.down) && often(list.up) {
            let machine = self.machine;
            let deepest = spread(finder.window.steps, 64);
            let frames = deepest
                .filter(|t| machine.length(list.place, finder.window.from + *t as u32) > 0)
                .any(|t| finder.window.at((list.place, Part::Item(0)), t).holds());
            let why = format!(
                "Values are added to and taken off its end: {} made it longer and {} made it shorter.{}{}",
                some(list.up, "step", "steps"),
                grouped(list.down),
                if frames {
                    " Its entries are objects, so this can be the call stack."
                } else {
                    ""
                },
                swapped(list)
            );
            let sure = if list.up + list.down >= 30 {
                Sure::Strong
            } else {
                Sure::Likely
            };
            self.say(whole(list.place), What::Stack, sure, why);
        } else if list.up >= 2 && list.down == 0 && list.rewritten == 0 {
            let named =
                link.is_some_and(|link| link.hits * 10 >= link.total * 8 && link.places >= 3);
            if !named {
                let why = format!(
                    "It only ever grows, on {}. That is how results or a log are collected.",
                    some(list.up, "step", "steps")
                );
                let sure = if list.up >= 10 {
                    Sure::Likely
                } else {
                    Sure::Unsure
                };
                self.say(whole(list.place), What::Output, sure, why);
            }
        }
    }

    /// Slots chosen by the instruction.
    fn registers(&mut self, list: &List, link: &Link, reading: Option<&Reading>) {
        let rate = link.hits as f64 / link.total as f64;
        let enough = if link.turn == Turn::Same { 0.8 } else { 0.95 };
        if rate < enough || link.slots < 2 || link.places < 3 {
            return;
        }
        let turn = match link.turn {
            Turn::Same => String::new(),
            Turn::Xor(key) => format!("after XOR with {key}, "),
            Turn::Add(key) => format!("after adding {key}, "),
        };
        let own = match reading.map(|one| one.position) {
            Some((place, Part::Item(at))) if place == list.place => {
                format!(" The position is kept in slot {at}.")
            }
            _ => String::new(),
        };
        let why = format!(
            "The instruction names the slot that changes, {turn}in {} writes, from {} different places in the program.{own}{}",
            of(link.hits, link.total),
            grouped(link.places),
            swapped(list)
        );
        let strong = rate >= 0.95 && link.places >= 5 && link.slots >= 3;
        let sure = if strong { Sure::Strong } else { Sure::Likely };
        self.say(whole(list.place), What::Registers, sure, why);
    }

    /// Slots chosen by a moving number, or by a value the program computed.
    fn memory(
        &mut self,
        search: &Search,
        live: &[&List],
        list: &List,
        slots: &[Slot],
        link: Option<&Link>,
    ) {
        let machine = self.machine;
        let path = machine.path(whole(list.place));
        if let Some((pointer, hits)) = best_pointer(search, list, slots) {
            // A push moves the pointer and writes in one step, up in some machines and
            // down in others. A tape does one or the other.
            let wrote: BTreeSet<usize> = slots.iter().map(|slot| slot.t).collect();
            let (mut moves, mut both) = ([0, 0], [0, 0]);
            for (t, pair) in pointer.at.windows(2).enumerate() {
                if pair[1] != pair[0] && !pair.contains(&NOT_ONE) {
                    let up = usize::from(pair[1] > pair[0]);
                    moves[up] += 1;
                    both[up] += usize::from(wrote.contains(&t));
                }
            }
            let stack = (0..2).any(|way| moves[way] > 0 && both[way] * 2 >= moves[way]);
            let name = machine.path(pointer.cell);
            let why = format!(
                "The slot that changes is the one {name} points at, in {} writes, and {name} moves by one or two.{}",
                of(hits, slots.len()),
                if stack {
                    ""
                } else {
                    " It moves without writing, so this is a tape, not a stack."
                }
            );
            let sure = if hits >= 30 {
                Sure::Strong
            } else {
                Sure::Likely
            };
            let what = if stack { What::Stack } else { What::Memory };
            if let Some(role) = self.say(whole(list.place), what, sure, why) {
                role.is_pointed = stack;
                role.top = stack.then(|| top(search, slots, pointer)).flatten();
            }
            let what = if stack {
                What::StackPointer
            } else {
                What::Pointer
            };
            let why = format!("It points at the slot of {path} that changes.");
            self.say_instead(pointer.cell, what, Sure::Likely, why);
            return;
        }
        if let Some((pointer, direct, through)) = mixed(search, list, slots, link) {
            let name = machine.path(pointer.cell);
            let why = format!(
                "{} writes go to the slot {name} points at, and in the other {} the instruction names the slot. So it holds a stack and variables together.",
                of(through, slots.len()),
                grouped(direct)
            );
            self.say(whole(list.place), What::Memory, Sure::Likely, why);
            let why = format!("It points at the slot of {path} that changes.");
            self.say_instead(pointer.cell, What::StackPointer, Sure::Likely, why);
            return;
        }
        let different = slots
            .iter()
            .map(|slot| slot.at)
            .collect::<BTreeSet<_>>()
            .len();
        if let Some((registers, named)) = addressed(search, list, slots)
            && named * 10 >= slots.len() * 8
            && different >= 3
        {
            let why = format!(
                "The slot that changes is a number held in {} at that moment, in {} writes. The program computes the address.",
                machine.path(whole(registers)),
                of(named, slots.len())
            );
            let sure = if named >= 10 && named * 100 >= slots.len() * 95 {
                Sure::Strong
            } else {
                Sure::Likely
            };
            self.say(whole(list.place), What::Memory, sure, why);
            return;
        }
        let known: Vec<u32> = live
            .iter()
            .filter(|other| other.place != list.place && self.has(whole(other.place)))
            .map(|other| other.place)
            .collect();
        if different >= 3
            && let Some((near, looked)) = near(search, list, slots, &known)
        {
            let why = format!(
                "The slot that changes is a number the program had computed just before, in {} writes.",
                of(near, looked)
            );
            self.say(whole(list.place), What::Memory, Sure::Likely, why);
            return;
        }
        match link {
            Some(link) if link.hits * 10 >= slots.len() * 8 => {
                let why = format!(
                    "The instruction names the slot that changes in {} writes, but only from {} in the program.",
                    of(link.hits, link.total),
                    some(link.places, "place", "places")
                );
                self.say(whole(list.place), What::Registers, Sure::Unsure, why);
            }
            _ => {
                let why = format!(
                    "It changed on {}, and nothing seen so far explains which slot is picked.",
                    some(list.touched(), "step", "steps")
                );
                self.say(whole(list.place), What::Unknown, Sure::Unsure, why);
            }
        }
    }

    /// The same list under a second name, kept as a copy.
    fn second_names(&mut self, slots: &Map<u32, Vec<Slot>>) {
        let sets: Vec<(usize, BTreeSet<(usize, u64)>)> = self
            .roles
            .iter()
            .enumerate()
            .filter(|(_, role)| role.what == What::Registers)
            .map(|(nth, role)| {
                let own = slots.get(&role.cell.0).into_iter().flatten();
                (nth, own.map(|slot| (slot.t, slot.at)).collect())
            })
            .collect();
        for (nth, own) in &sets {
            let twin = sets.iter().find(|(other, all)| {
                all.len() > own.len()
                    && self.roles[*other].twin.is_none()
                    && own.intersection(all).count() * 10 >= own.len() * 9
            });
            if let Some((other, _)) = twin {
                let cell = self.roles[*other].cell;
                let why = format!(
                    "It is the same list as {}, under another name.",
                    self.machine.path(cell)
                );
                let role = &mut self.roles[*nth];
                (role.what, role.twin, role.why) = (What::Alias, Some(cell), why);
            }
        }
    }

    fn scalars(&mut self, finder: &Finder, reading: Option<&Reading>) {
        let moves = finder.moves();
        let held = self.roles.iter().any(|role| {
            matches!(role.what, What::Registers | What::Stack) && role.sure != Sure::Unsure
        });
        for scalar in &finder.window.scalars {
            let cell = whole(scalar.place);
            if self.has(cell) {
                continue;
            }
            let at = &scalar.at;
            let moved: Vec<usize> = (0..moves).filter(|t| at[*t] != at[t + 1]).collect();
            if moved.is_empty() {
                continue;
            }
            let on = some(moved.len(), "step", "steps");
            let texts = &self.machine.texts;
            let grows = |t: &usize| {
                let (a, b) = (at[*t], at[t + 1]);
                a.tag() == Tag::Text
                    && b.tag() == Tag::Text
                    && texts.starts_with(b.bits(), a.bits())
            };
            if moved.iter().all(grows) {
                let why = format!("It is a text that only gets longer, on {on}.");
                let sure = if moved.len() >= 5 {
                    Sure::Likely
                } else {
                    Sure::Unsure
                };
                self.say(cell, What::Output, sure, why);
                continue;
            }
            if moved.len() * 100 >= moves * 98
                && let Some((sure, why)) = counts(at, &moved)
            {
                self.say(cell, What::Counter, sure, why);
                continue;
            }
            let Some(one) = reading else {
                let why = format!("It changed on {on}.");
                self.say(cell, What::Unknown, Sure::Unsure, why);
                continue;
            };
            self.follows(one, cell, (finder.window.from, at), &moved, held);
        }
    }

    /// Whether another frame of the dispatcher runs after a step.
    fn is_call(&self, step: u32) -> bool {
        self.machine.depth(step) != self.machine.depth(step + 1)
    }

    /// A single variable, judged by the instructions it changes with.
    fn follows(
        &mut self,
        one: &Reading,
        cell: Cell,
        (from, at): (u32, &[Value]),
        moved: &[usize],
        held: bool,
    ) {
        let moves = one.ops.len();
        // Where V8 pauses it has read this instruction, or still has the one before. A
        // call of the interpreter to itself has a variable of its own.
        for later in [false, true] {
            let steps = (0..moves).filter(|t| !later || !self.is_call(from + *t as u32));
            let of = |t: usize| at[t + usize::from(later)];
            let mut all = 0;
            let pairs: Vec<(i64, i64)> = steps
                .inspect(|_| all += 1)
                .filter_map(|t| of(t).as_whole().zip(one.ops[t]?.as_whole()))
                .collect();
            if pairs.len() * 100 < all * 97 {
                continue;
            }
            let keys: Tally<i64> = pairs
                .iter()
                .map(|(a, b)| i64::from(*a as i32 ^ *b as i32))
                .collect();
            if let Some((key, count)) = keys.most()
                && count as usize * 100 >= pairs.len() * 99
            {
                let turn = if key != 0 {
                    format!(", which is the program's number after XOR with {key}")
                } else {
                    String::new()
                };
                let which = if later {
                    "instruction that ran last"
                } else {
                    "current instruction"
                };
                let why = format!(
                    "It holds the number of the {which}{turn}, in {} steps.",
                    self::of(count as usize, pairs.len())
                );
                self.say(cell, What::Instruction, Sure::Strong, why);
                return;
            }
        }
        let first = at[0];
        let idle = matches!(first.tag(), Tag::True | Tag::False | Tag::Null)
            || first.as_whole() == Some(0);
        if moved.len() == 1 && moved[0] * 10 >= moves * 8 && idle {
            let why = "It changed once, near the end. That is how a machine is told to stop.";
            self.say(cell, What::Flag, Sure::Likely, why.into());
            return;
        }
        let yes: Vec<(Option<Value>, bool)> = (0..moves)
            .map(|t| (one.ops[t], at[t] != at[t + 1]))
            .collect();
        let plain: Vec<((), bool)> = yes.iter().map(|one| ((), one.1)).collect();
        let (hits, base) = (told(&yes).0, told(&plain).0);
        let gain = (hits as f64 - base as f64) / (moves - base).max(1) as f64;
        let ops = moved
            .iter()
            .map(|t| one.ops[*t])
            .collect::<std::collections::HashSet<_>>()
            .len();
        let with = if ops == 1 {
            "one instruction".into()
        } else {
            format!("{ops} of the instructions")
        };
        let on = some(moved.len(), "step", "steps");
        if gain >= 0.5 && moved.len() >= 5 {
            if held {
                let why = format!(
                    "It changes only with {with}. Between steps it may be left over from the last one."
                );
                self.say(cell, What::Scratch, Sure::Likely, why);
            } else {
                let sure = if moved.len() >= 15 {
                    Sure::Strong
                } else {
                    Sure::Likely
                };
                self.say(
                    cell,
                    What::Register,
                    sure,
                    format!("It changes only with {with}, on {on}."),
                );
            }
        } else if !held && moved.len() >= 3 && ops <= (one.got.kinds / 2).max(1) {
            let why = format!("It changes only with {with}, on {on}.");
            self.say(cell, What::Register, Sure::Likely, why);
        } else {
            let why = format!("It changed on {on} and does not follow the instructions.");
            self.say(cell, What::Unknown, Sure::Unsure, why);
        }
    }

    /// Variables that hold the very list or object that has a role.
    fn same_as(&mut self, finder: &Finder) {
        let machine = self.machine;
        let near = machine
            .roots()
            .iter()
            .flat_map(|root| std::iter::once(*root).chain(machine.children(*root).iter().copied()));
        for place in near.collect::<Vec<_>>() {
            let value = finder.window.at(standing(machine, place), 0);
            let twin = whole(value.bits() as u32);
            if value.tag() == Tag::Same && self.has(twin) && !self.has(whole(place)) {
                let why = format!("It is {} under another name.", machine.path(twin));
                if let Some(role) = self.say(whole(place), What::Alias, Sure::Strong, why) {
                    role.twin = Some(twin);
                }
            }
        }
    }

    fn finish(self, found: bool, verdict: &Verdict) -> Vec<Role> {
        let machine = self.machine;
        let mut roles = self.roles;
        // What stands inside a list that only grows, or in the program, says nothing
        // more.
        let outer: Vec<(u32, bool)> = roles
            .iter()
            .filter_map(|role| match role.what {
                What::Output | What::Handlers | What::Stack | What::Program => {
                    Some((role.cell.0, true))
                }
                What::Registers if role.sure != Sure::Unsure => Some((role.cell.0, false)),
                _ => None,
            })
            .collect();
        roles.retain(|role| {
            let own = matches!(role.what, What::Position | What::StackPointer);
            !outer
                .iter()
                .any(|(list, all)| (*all || !own) && is_inside(machine, role.cell, *list))
        });
        // Nothing is surer than the program it was read against.
        let doubt = matches!(verdict, Verdict::Vm(Sure::Unsure));
        for role in &mut roles {
            if role.what == What::Handlers {
                continue;
            }
            if !found {
                (role.what, role.sure) = (What::Unknown, Sure::Unsure);
            } else if doubt {
                role.sure = Sure::Unsure;
            }
        }
        if roles
            .iter()
            .any(|role| role.what == What::Stack && role.sure == Sure::Strong)
        {
            for role in roles.iter_mut().filter(|role| role.what == What::Registers) {
                role.what = What::Variables;
            }
        }
        roles
    }
}

/// Whether a cell is an item of a list, or below one.
fn is_inside(machine: &Machine, cell: Cell, list: u32) -> bool {
    if cell.0 == list {
        return cell.1 != Part::Itself;
    }
    let mut place = cell.0;
    while place != NONE {
        let one = machine.place(place);
        if one.parent == list && standing(machine, place).0 == list {
            return true;
        }
        place = one.parent;
    }
    false
}

/// Whether a variable that changes on every step counts them: up or down, and from
/// another number now and then, as one does that says how long a guest may run.
fn counts(at: &[Value], moved: &[usize]) -> Option<(Sure, String)> {
    let went = |t: &usize| Some(at[t + 1].as_whole()? - at[*t].as_whole()?);
    let by = went(moved.get(moved.len() / 2)?)?;
    let same = moved.iter().filter(|t| went(t) == Some(by)).count();
    let way = match by {
        1 => "goes up by one".into(),
        -1 => "goes down by one".into(),
        by => format!("changes by {by}"),
    };
    if same == moved.len() {
        let why = format!("It {way} on every step, whatever the instruction is.");
        return Some((Sure::Strong, why));
    }
    (same * 4 >= moved.len() * 3).then(|| {
        let (same, all) = (grouped(same), grouped(moved.len()));
        let why = format!("It {way} on {same} of {all} steps, whatever the instruction is.");
        (Sure::Likely, why)
    })
}

fn swapped(list: &List) -> String {
    if list.swaps == 0 {
        return String::new();
    }
    format!(
        " On {} the whole set was swapped, as a call or return does.",
        some(list.swaps, "step", "steps")
    )
}

fn piece_words(piece: &Piece, kind: Kind) -> String {
    if piece.whole {
        return "It is the instruction being run.".into();
    }
    let what = match (piece.joined, piece.operand) {
        (Some(words), _) => words.to_owned(),
        (None, Some(which)) if !which.cut.is_whole() => {
            format!("{} of the instruction", which.cut.words())
        }
        (None, Some(_)) => "an operand of the instruction".into(),
        (None, None) => match kind {
            Kind::Lists => "the first part of the instruction".into(),
            Kind::Text => "the character of the instruction".into(),
            Kind::Numbers => "the number of the instruction".into(),
        },
    };
    let turn = if piece.key != 0 {
        format!(" after XOR with {}", piece.key)
    } else {
        String::new()
    };
    let late = if piece.late {
        ", left over from the step before"
    } else {
        ""
    };
    format!("It holds {what}{turn}{late}.")
}
