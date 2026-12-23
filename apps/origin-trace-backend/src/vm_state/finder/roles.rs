//! What each value that changes is for, once the position and the program are known.
use super::{
    Finder, Link, Piece, Reading, Turn, Verdict, grouped,
    code::Kind,
    tally::{Tally, told},
    window::{List, Map, Slot, standing},
};
use crate::vm_state::{
    machine::{Cell, Machine, NONE, Part},
    value::{Tag, Value},
};
use serde::Serialize;
use std::collections::BTreeSet;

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
}

/// Items of a list that are looked at for the numbers in it.
const ITEMS: u64 = 4096;
/// Items that can be a pointer: the busiest of those that changed.
const POINTERS: usize = 4096;
/// Writes for which every number the machine holds is looked at.
const NEAR: usize = 512;

/// A number that can point at a slot.
struct Pointer {
    cell: Cell,
    at: Vec<Option<i64>>,
}

struct Said<'a> {
    machine: &'a Machine,
    roles: Vec<Role>,
    done: BTreeSet<(u32, Option<u64>)>,
}

fn key(cell: Cell) -> (u32, Option<u64>) {
    (cell.0, if let Part::Item(at) = cell.1 { Some(at) } else { None })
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
        self.roles.push(Role { cell, what, sure, why, twin: None, also_memory: false });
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
    let mut said = Said { machine, roles: Vec::new(), done: BTreeSet::new() };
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
    let registers: Vec<u32> =
        said.roles.iter().filter(|role| role.what == What::Registers).map(|role| role.cell.0).collect();
    let pointers = pointers(finder);
    for list in &live {
        if !said.has(whole(list.place)) && slots[&list.place].len() >= 3 {
            let search = Search { finder, reading, pointers: &pointers, registers: &registers };
            said.memory(&search, &live, list, &slots[&list.place], link(list));
        }
    }
    for list in &live {
        let (count, hits) = (slots[&list.place].len(), link(list).map(|link| link.hits == link.total));
        let what = if hits == Some(true) && count > 0 { What::Registers } else { What::Unknown };
        let why = if count > 0 {
            format!("Only {} seen. That is too few to tell.", some(count, "write", "writes"))
        } else {
            format!("It changed on {}, many slots at once.", some(list.touched(), "step", "steps"))
        };
        said.say(whole(list.place), what, Sure::Unsure, why);
    }
    said.second_names(&slots);
    said.scalars(finder, reading);
    let mut constants = Vec::new();
    for list in &finder.window.lists {
        if list.touched() > 0 || list.length == 0 || said.has(whole(list.place)) {
            continue;
        }
        let look = list.length.min(ITEMS);
        let functions = |item: &u64| {
            finder.window.at((list.place, Part::Item(*item)), 0).tag() == Tag::Function
        };
        if !list.text && (0..look).filter(functions).count() as u64 * 2 > look {
            let why = format!("It never changed, and holds {} functions.", grouped(list.length as usize));
            said.say(whole(list.place), What::Handlers, Sure::Likely, why);
        } else {
            constants.push(list.place);
        }
    }
    said.same_as(finder);
    (said.finish(reading.is_some(), verdict), constants)
}

/// Numbers that move, and items that changed.
fn pointers(finder: &Finder) -> Vec<Pointer> {
    let mut out = Vec::new();
    let mut add = |cell: Cell, at: &[Value]| {
        let at: Vec<Option<i64>> = at.iter().map(|value| value.as_whole()).collect();
        if at.iter().any(Option::is_some) {
            out.push(Pointer { cell, at });
        }
    };
    for scalar in &finder.window.scalars {
        add(whole(scalar.place), &scalar.at);
    }
    let mut items = finder.window.items.clone();
    items.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    for (cell, _) in items.iter().take(POINTERS) {
        add(*cell, &finder.window.track(*cell));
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
    fn program(&mut self, finder: &Finder, one: &Reading, sure: Sure) {
        let machine = self.machine;
        let (position, program) =
            (machine.path(one.position), machine.path(whole(one.code.place)));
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
            let what = if finder.picked.is_some() { "which handler runs" } else { "what the step does" };
            format!(
                "{number} at {program}[{spot}] {tells} {what}. Checked between different places in the program, that is right at {}; guessing is right at {}.",
                of(got.hits, got.total),
                grouped(got.base)
            )
        } else {
            format!("It walks through {program}, and the numbers beside it name the slots that change.")
        };
        self.say(one.position, What::Position, sure, why);
        let list = &finder.window.lists[one.list];
        for other in &finder.window.lists {
            if other.place != list.place && finder.is_twin(list, other) {
                let why = format!("It holds the same as {program}.");
                if let Some(role) = self.say(whole(other.place), What::Alias, Sure::Strong, why) {
                    role.twin = Some(whole(list.place));
                }
            }
        }
        let touched = list.touched();
        let changed = if touched > 0 {
            format!(
                "It changed on {}, but never where the program was read, so it is memory too.",
                some(touched, "step", "steps")
            )
        } else {
            "It never changed.".into()
        };
        let why = format!("{position} walks through it. {changed} {} different instructions ran.", got.kinds);
        if let Some(role) = self.say(whole(list.place), What::Program, sure, why) {
            role.also_memory = touched > 0;
        }
        for piece in &one.pieces {
            self.say(whole(piece.place), What::Instruction, Sure::Strong, piece_words(piece, one.code.kind));
        }
    }

    /// A list that is pushed to and popped from, or that only grows.
    fn stack_or_output(&mut self, finder: &Finder, list: &List, link: Option<&Link>) {
        let moves = finder.moves();
        let often = |count: usize| count * 100 >= moves * 3;
        if often(list.down) && often(list.up) {
            let machine = self.machine;
            let deepest = (0..finder.window.steps).step_by(1 + finder.window.steps / 64);
            let frames = deepest
                .filter(|t| machine.length(list.place, finder.window.from + *t as u32) > 0)
                .any(|t| finder.window.at((list.place, Part::Item(0)), t).holds());
            let why = format!(
                "Values are added to and taken off its end: {} made it longer and {} made it shorter.{}{}",
                some(list.up, "step", "steps"),
                grouped(list.down),
                if frames { " Its entries are objects, so this can be the call stack." } else { "" },
                swapped(list)
            );
            let sure = if list.up + list.down >= 30 { Sure::Strong } else { Sure::Likely };
            self.say(whole(list.place), What::Stack, sure, why);
        } else if list.up >= 2 && list.down == 0 && list.rewritten == 0 {
            let named = link.is_some_and(|link| link.hits * 10 >= link.total * 8 && link.places >= 3);
            if !named {
                let why = format!(
                    "It only ever grows, on {}. That is how results or a log are collected.",
                    some(list.up, "step", "steps")
                );
                let sure = if list.up >= 10 { Sure::Likely } else { Sure::Unsure };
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
            // A push moves the pointer and writes in one step. A tape does one or the
            // other.
            let wrote: BTreeSet<usize> = slots.iter().map(|slot| slot.t).collect();
            let (mut ups, mut both) = (0, 0);
            for (t, pair) in pointer.at.windows(2).enumerate() {
                if pair[1] > pair[0] && pair[0].is_some() {
                    ups += 1;
                    both += usize::from(wrote.contains(&t));
                }
            }
            let (name, stack) = (machine.path(pointer.cell), both * 2 >= ups);
            let why = format!(
                "The slot that changes is the one {name} points at, in {} writes, and {name} moves by one or two.{}",
                of(hits, slots.len()),
                if stack { "" } else { " It moves without writing, so this is a tape, not a stack." }
            );
            let sure = if hits >= 30 { Sure::Strong } else { Sure::Likely };
            self.say(whole(list.place), if stack { What::Stack } else { What::Memory }, sure, why);
            let what = if stack { What::StackPointer } else { What::Pointer };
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
        let different = slots.iter().map(|slot| slot.at).collect::<BTreeSet<_>>().len();
        if let Some((registers, named)) = addressed(search, list, slots)
            && named * 10 >= slots.len() * 8
            && different >= 3
        {
            let why = format!(
                "The slot that changes is a number held in {} at that moment, in {} writes. The program computes the address.",
                machine.path(whole(registers)),
                of(named, slots.len())
            );
            let sure = if named >= 10 && named * 100 >= slots.len() * 95 { Sure::Strong } else { Sure::Likely };
            self.say(whole(list.place), What::Memory, sure, why);
            return;
        }
        let known: Vec<u32> = live
            .iter()
            .filter(|other| other.place != list.place && self.has(whole(other.place)))
            .map(|other| other.place)
            .collect();
        let (near, chance, looked) = near(search, list, slots, &known);
        if near * 10 >= looked * 9 && near as f64 - chance >= looked as f64 * 0.3 && different >= 3 {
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
                let why = format!("It is the same list as {}, under another name.", self.machine.path(cell));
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
                a.tag() == Tag::Text && b.tag() == Tag::Text && texts.starts_with(b.bits(), a.bits())
            };
            if moved.iter().all(grows) {
                let why = format!("It is a text that only gets longer, on {on}.");
                let sure = if moved.len() >= 5 { Sure::Likely } else { Sure::Unsure };
                self.say(cell, What::Output, sure, why);
                continue;
            }
            let ones = |t: &usize| {
                at[*t].as_whole().zip(at[t + 1].as_whole()).is_some_and(|(a, b)| b - a == 1)
            };
            if moved.len() * 100 >= moves * 98 && moved.iter().all(ones) {
                let why = "It goes up by one on every step, whatever the instruction is.";
                self.say(cell, What::Counter, Sure::Strong, why.into());
                continue;
            }
            let Some(one) = reading else {
                let why = format!("It changed on {on}.");
                self.say(cell, What::Unknown, Sure::Unsure, why);
                continue;
            };
            self.follows(one, cell, at, &moved, held);
        }
    }

    /// A single variable, judged by the instructions it changes with.
    fn follows(&mut self, one: &Reading, cell: Cell, at: &[Value], moved: &[usize], held: bool) {
        let moves = one.ops.len();
        let pairs: Vec<(i64, i64)> = (0..moves)
            .filter_map(|t| at[t].as_whole().zip(one.ops[t]?.as_whole()))
            .collect();
        if pairs.len() * 100 >= moves * 97 {
            let keys: Tally<i64> =
                pairs.iter().map(|(a, b)| i64::from(*a as i32 ^ *b as i32)).collect();
            if let Some((key, count)) = keys.most()
                && count as usize * 100 >= pairs.len() * 99
            {
                let turn = if key != 0 {
                    format!(", which is the program's number after XOR with {key}")
                } else {
                    String::new()
                };
                let why = format!(
                    "It holds the number of the current instruction{turn}, in {} steps.",
                    of(count as usize, pairs.len())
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
        let yes: Vec<(Option<Value>, bool)> =
            (0..moves).map(|t| (one.ops[t], at[t] != at[t + 1])).collect();
        let plain: Vec<((), bool)> = yes.iter().map(|one| ((), one.1)).collect();
        let (hits, base) = (told(&yes).0, told(&plain).0);
        let gain = (hits as f64 - base as f64) / (moves - base).max(1) as f64;
        let ops = moved.iter().map(|t| one.ops[*t]).collect::<std::collections::HashSet<_>>().len();
        let with = if ops == 1 { "one instruction".into() } else { format!("{ops} of the instructions") };
        let on = some(moved.len(), "step", "steps");
        if gain >= 0.5 && moved.len() >= 5 {
            if held {
                let why = format!(
                    "It changes only with {with}. Between steps it may be left over from the last one."
                );
                self.say(cell, What::Scratch, Sure::Likely, why);
            } else {
                let sure = if moved.len() >= 15 { Sure::Strong } else { Sure::Likely };
                self.say(cell, What::Register, sure, format!("It changes only with {with}, on {on}."));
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
        let near = machine.roots().iter().flat_map(|root| {
            std::iter::once(*root).chain(machine.children(*root).iter().copied())
        });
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
            !outer.iter().any(|(list, all)| (*all || !own) && is_inside(machine, role.cell, *list))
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
        if roles.iter().any(|role| role.what == What::Stack && role.sure == Sure::Strong) {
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

fn swapped(list: &List) -> String {
    if list.swaps == 0 {
        return String::new();
    }
    format!(" On {} the whole set was swapped, as a call or return does.", some(list.swaps, "step", "steps"))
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
    let turn = if piece.key != 0 { format!(" after XOR with {}", piece.key) } else { String::new() };
    let late = if piece.late { ", left over from the step before" } else { "" };
    format!("It holds {what}{turn}{late}.")
}

/// A number that says which slot changes and moves by one or two, as a stack's does.
fn best_pointer<'a>(search: &Search<'a>, list: &List, slots: &[Slot]) -> Option<(&'a Pointer, usize)> {
    let mut best: Option<(&Pointer, usize)> = None;
    let position = search.reading.map(|one| one.position);
    for pointer in search.pointers {
        let own = pointer.cell.0 == list.place && pointer.cell.1 != Part::Itself;
        if own || Some(pointer.cell) == position {
            continue;
        }
        for later in [0, 1] {
            let at = |slot: &Slot| pointer.at[slot.t + later];
            let apart: Tally<i64> =
                slots.iter().filter_map(|slot| Some(slot.at as i64 - at(slot)?)).collect();
            let Some((gap, hits)) = apart.most() else { continue };
            let hits = hits as usize;
            let seen = slots.iter().map(at).collect::<BTreeSet<_>>().len();
            let enough = seen >= 3 || seen == 2 && hits >= 10 && hits == slots.len();
            if enough
                && gap.abs() <= 2
                && hits * 10 >= slots.len() * 9
                && best.is_none_or(|(_, most)| hits > most)
            {
                best = Some((pointer, hits));
            }
        }
    }
    let (pointer, hits) = best?;
    let pairs = || pointer.at.windows(2).filter_map(|pair| pair[0].zip(pair[1]));
    let small = pairs().all(|(a, b)| (b - a).abs() <= 2) && pairs().any(|(a, b)| b < a);
    (small && !search.registers.contains(&pointer.cell.0)).then_some((pointer, hits))
}

/// Each instruction may have its own way: a slot it names, or the slot a pointer is
/// at. The pointer, the writes the instructions named, and those at the pointer.
fn mixed<'a>(
    search: &Search<'a>,
    list: &List,
    slots: &[Slot],
    link: Option<&Link>,
) -> Option<(&'a Pointer, usize, usize)> {
    let one = search.reading?;
    if slots.len() < 10 {
        return None;
    }
    let turn = link.filter(|link| link.hits * 10 >= link.total * 8).map_or(Turn::Same, |link| link.turn);
    let groups = by_op(one, slots);
    let named: Vec<usize> = groups
        .iter()
        .map(|group| {
            let hits = |which| {
                let fits = |slot: &&&Slot| {
                    let value = search.finder.operand(one, slot.t, which);
                    value.is_some_and(|value| turn.of(value) == slot.at as i64)
                };
                group.iter().filter(fits).count()
            };
            one.operands.iter().map(|which| hits(*which)).max().unwrap_or(0)
        })
        .collect();
    let mut best: Option<(&Pointer, usize, usize)> = None;
    for pointer in search.pointers {
        let own = pointer.cell.0 == list.place && pointer.cell.1 != Part::Itself;
        if own || pointer.cell == one.position || pointer.at.windows(2).all(|pair| pair[0] == pair[1]) {
            continue;
        }
        let (mut direct, mut through, mut kinds) = (0, 0, 0);
        for (group, named) in groups.iter().zip(&named) {
            let mut most = 0;
            for later in [0, 1] {
                for gap in [-1, 0, 1] {
                    let fits = |slot: &&&Slot| {
                        pointer.at[slot.t + later].is_some_and(|at| at + gap == slot.at as i64)
                    };
                    most = most.max(group.iter().filter(fits).count());
                }
            }
            if most >= *named {
                through += most;
                kinds += 1;
            } else {
                direct += named;
            }
        }
        let all = (direct + through) * 100 >= slots.len() * 95;
        if all && kinds >= 2 && direct > 0 && through > 0 && best.is_none_or(|(_, _, most)| through > most) {
            best = Some((pointer, direct, through));
        }
    }
    best
}

/// Writes to a slot whose number a register the instruction names holds.
fn addressed(search: &Search, list: &List, slots: &[Slot]) -> Option<(u32, usize)> {
    let one = search.reading?;
    let registers = *search.registers.iter().find(|place| **place != list.place)?;
    let turn = one.links.get(&registers)?.turn;
    let window = search.finder.window;
    let hits = |group: &[&Slot], which| {
        let fits = |slot: &&&Slot| {
            let Some(named) = search.finder.operand(one, slot.t, which) else { return false };
            let Ok(register) = u64::try_from(turn.of(named)) else { return false };
            let value = window.at((registers, Part::Item(register)), slot.t).as_whole();
            let length = window.machine.length(list.place, window.from + slot.t as u32) as i64;
            value.is_some_and(|value| length > 0 && value.rem_euclid(length) == slot.at as i64)
        };
        group.iter().filter(fits).count()
    };
    let named = by_op(one, slots)
        .iter()
        .map(|group| one.operands.iter().map(|which| hits(group, *which)).max().unwrap_or(0))
        .sum();
    Some((registers, named))
}

/// Writes to a slot whose number the machine held anywhere, how many that would be by
/// chance, and how many writes were looked at.
fn near(search: &Search, list: &List, slots: &[Slot], known: &[u32]) -> (usize, f64, usize) {
    let window = search.finder.window;
    let machine = window.machine;
    let (mut near, mut chance, mut looked) = (0, 0.0, 0);
    let mut held = BTreeSet::new();
    for slot in slots.iter().step_by(slots.len().div_ceil(NEAR)) {
        let step = window.from + slot.t as u32;
        let length = machine.length(list.place, step) as i64;
        if length == 0 {
            continue;
        }
        held.clear();
        let pointers = search.pointers.iter().filter(|one| {
            !(one.cell.0 == list.place && one.cell.1 != Part::Itself)
        });
        held.extend(pointers.filter_map(|one| Some(one.at[slot.t]?.rem_euclid(length))));
        for other in known {
            for item in 0..machine.length(*other, step).min(ITEMS) {
                let value = machine.at((*other, Part::Item(item)), step).as_whole();
                held.extend(value.map(|value| value.rem_euclid(length)));
            }
        }
        looked += 1;
        near += usize::from(held.contains(&(slot.at as i64)));
        chance += held.len() as f64 / length as f64;
    }
    (near, chance, looked)
}
