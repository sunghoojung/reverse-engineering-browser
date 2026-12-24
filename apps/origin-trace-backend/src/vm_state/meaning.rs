//! Says what each instruction did, by finding the one rule that gives the value it
//! stored on every run of it that was looked at.
//!
//! A rule is a source, or two sources and an operator: `regs[3] = regs[1] ^ 77`. It
//! is not a guess at the handler's code. It is taken only when it gives the value
//! that was stored every time, and at each step it is computed again and left out
//! where it does not. When so few or such small values were stored that a wrong rule
//! would give them as well, or when two rules do, it is told as a guess.
mod chance;
mod fits;
mod keep;
mod moves;
mod operator;
mod read;
mod rivals;
mod rules;
mod search;
pub mod wasm;
mod words;

use super::{
    finder::{
        Found, Link, Names, Reading, Top, Turn, What,
        code::{Kind, Operand},
        window::{Map, behind, is_swap, standing},
    },
    machine::{Cell, Event, Key, Machine, Part},
    spread::{some_of, spread},
    value::{Tag, Value},
};
use chance::Pools;
use keep::{Got, Keep};
use moves::{Look, Moves};
use operator::{OPERATORS, Operator, SINGLES, Single, int};
use std::sync::atomic::{AtomicBool, Ordering};

/// Runs of one instruction a rule is tried on, and those the one that is taken is
/// checked on.
const RUNS: usize = 60;
const CHECKED: usize = 1000;
/// Lists that never change and can be a table the program reads.
const TABLES: usize = 8;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Source {
    /// The register an operand names.
    Register(Operand),
    /// The operand itself, as it stands or as it names a register.
    Number(Operand),
    Turned(Operand),
    /// Some numbers behind the operation as the bytes of one.
    Joined(Joined),
    /// An item of a list that never changes.
    Table(u32, Operand),
    TableAtTop(u32),
    /// The place of the memory a register points at.
    Memory(Operand),
    /// The last item of the stack, or the one before it.
    Stack(u64),
    Single(u32),
    /// A number the handler has itself: 0, which a value is compared with, or the bits
    /// it keeps of one.
    Always(u32),
}

/// Two, four or eight bytes of a program: a whole number, or with eight one of
/// JavaScript's.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Joined {
    ahead: u8,
    count: u8,
    big: bool,
}

impl Source {
    /// Whether the program has it, and not the machine.
    fn is_number(self) -> bool {
        matches!(
            self,
            Self::Number(_) | Self::Turned(_) | Self::Joined(_) | Self::Always(_)
        )
    }
}

/// How a value is made.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Make {
    One(Source),
    Turned(Single, Source),
    Two(Source, Operator, Source),
}

impl Make {
    fn sources(self) -> [Option<Source>; 2] {
        match self {
            Self::One(source) | Self::Turned(_, source) => [Some(source), None],
            Self::Two(a, _, b) => [Some(a), Some(b)],
        }
    }
}

/// How a value is made and kept.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Rule {
    make: Make,
    keep: Keep,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    Register(Operand),
    /// Whichever place of the memory changed.
    Memory,
    Stack,
    Single(u32),
}

/// A rule with what speaks for it.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Claim<R> {
    rule: R,
    /// Another one that fits as well.
    other: Option<R>,
    /// Runs it was right on.
    checks: usize,
    /// Whether it is more than a guess.
    sure: bool,
    /// Whether it is not sure only as another rule would have given the same.
    doubted: bool,
}

/// What one instruction does.
#[derive(Debug)]
pub struct Meaning {
    target: Option<Target>,
    claim: Option<Claim<Rule>>,
    moves: Moves<Source>,
}

/// A stack: a list whose last item is its top, or one in which a number says where that
/// is.
#[derive(Clone, Copy)]
struct Pile {
    list: u32,
    top: Option<Top>,
}

/// The lists and variables the rules speak of.
#[derive(Default)]
struct Parts {
    registers: Option<u32>,
    /// Or those that are variables of their own.
    names: Option<Names>,
    link: Option<Link>,
    stack: Option<Pile>,
    memory: Option<u32>,
    tables: Vec<u32>,
    /// Whether it is only maybe state.
    singles: Vec<(u32, bool)>,
    /// Cells that change and have no use that is known.
    loose: Vec<Cell>,
}

pub struct Meanings {
    parts: Parts,
    pools: Pools,
    pub ops: Vec<(Value, Meaning)>,
    index: Map<Value, usize>,
}

/// Where an instruction went on.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Way {
    /// At the one behind it, as it always does.
    On,
    /// Where it is known to, and when.
    Known,
    /// Where it is known to, each time that was seen, and it can have a condition.
    Always,
    /// Where it seems to.
    Guess,
    /// It went to another place, and nothing found says why.
    Seen,
    /// It goes to different places from here, and nothing found says why.
    #[default]
    Unknown,
}

/// One step in words.
#[derive(Default, Debug)]
pub struct Told {
    pub left: Option<String>,
    /// What its rule says, when that gives what was stored at this step.
    pub right: Option<String>,
    pub writes: Option<Cell>,
    pub reads: Vec<Cell>,
    /// The number of its rule that shows nowhere, as the program cannot be read.
    pub number: Option<u32>,
    /// Another rule that fits every run as well.
    pub other: Option<String>,
    /// Runs that what is said was right on, and whether it is more than a guess.
    pub checks: usize,
    pub sure: bool,
    /// Whether it is not sure only as another rule would have given the same.
    pub doubted: bool,
    /// Whether it writes something of which its rule, if any, does not say what.
    pub blank: bool,
    /// Values it took off the stack that nothing said here has read.
    pub dropped: u64,
    /// Whether what is said here is all that the pointer of the stack did: the value it
    /// writes is one more, or it took off some.
    pub tells_top: bool,
    /// Where it went, when that is not the next instruction, and the number of the
    /// program when that is another.
    pub jump: Option<i64>,
    pub code: Option<u32>,
    pub way: Way,
    /// Whether it jumped, for one that does so only sometimes. `None` when nothing is
    /// known of it.
    pub jumped: Option<bool>,
    /// Where it goes when it jumps, for one that does so only sometimes.
    pub goal: Option<i64>,
    /// When it jumps, and another condition that fits as well.
    pub condition: Option<String>,
    pub or: Option<String>,
    /// Runs that this was right on.
    pub way_checks: usize,
}

impl Told {
    /// Whether all of it is known and was checked at this step.
    pub fn is_sure(&self) -> bool {
        let value = !self.blank && self.dropped == 0 && (self.right.is_none() || self.sure);
        let says = self.right.is_some() || self.way == Way::Known;
        value && says && matches!(self.way, Way::On | Way::Known)
    }

    /// Whether this is no work of chance, though it can be another rule that did it. That
    /// is enough to say that a machine runs here.
    pub fn is_worked_out(&self) -> bool {
        let value = !self.blank && self.dropped == 0 && (self.sure || self.doubted);
        self.is_sure() || value && matches!(self.way, Way::On | Way::Known | Way::Always)
    }

    /// The fewest runs that anything it says was right on.
    pub fn checked(&self) -> usize {
        let all = [self.checks, self.way_checks];
        all.into_iter().filter(|runs| *runs > 0).min().unwrap_or(0)
    }
}

fn whole(place: u32) -> Cell {
    (place, Part::Itself)
}

struct Reader<'a> {
    machine: &'a Machine,
    reading: &'a Reading,
    parts: &'a Parts,
    pools: &'a Pools,
}

/// The steps of one instruction, wherever it stands.
struct Steps {
    op: Value,
    all: Vec<u32>,
}

impl Meanings {
    /// What is learned once `ended` was set is not all there is.
    pub fn new(machine: &Machine, found: &Found, reading: &Reading, ended: &AtomicBool) -> Self {
        Self::of_steps(machine, found, reading, (0, machine.steps()), ended)
    }

    /// From the steps between two alone.
    pub fn of_steps(
        machine: &Machine,
        found: &Found,
        reading: &Reading,
        (from, to): (u32, u32),
        ended: &AtomicBool,
    ) -> Self {
        let parts = Parts::new(machine, found, reading);
        let last = to.min(machine.steps()) - 1;
        let mut ops: Vec<Steps> = Vec::new();
        let mut index: Map<Value, usize> = Map::default();
        for step in from..last {
            let Some(op) = reading.op(machine, step) else {
                continue;
            };
            let nth = *index.entry(op).or_insert(ops.len());
            if nth == ops.len() {
                ops.push(Steps {
                    op,
                    all: Vec::new(),
                });
            }
            ops[nth].all.push(step);
        }
        for steps in &mut ops {
            parts.leave_turns(machine, reading, &mut steps.all);
        }
        let mut reader = Reader {
            machine,
            reading,
            parts: &parts,
            pools: &Pools::default(),
        };
        let pools = reader.pools(from, last);
        reader.pools = &pools;
        let ops = ops
            .into_iter()
            .take_while(|_| !ended.load(Ordering::Relaxed))
            .map(|steps| (steps.op, reader.learn(&steps)))
            .collect();
        Self {
            parts,
            pools,
            ops,
            index,
        }
    }

    pub fn of(&self, op: Value) -> Option<&Meaning> {
        Some(&self.ops[*self.index.get(&op)?].1)
    }

    fn reader<'a>(&'a self, machine: &'a Machine, reading: &'a Reading) -> Reader<'a> {
        Reader {
            machine,
            reading,
            parts: &self.parts,
            pools: &self.pools,
        }
    }

    /// The cell a step is known to have written, and whether its rule gives what is
    /// there.
    pub fn wrote(&self, machine: &Machine, reading: &Reading, step: u32) -> Option<Cell> {
        if step + 1 >= machine.steps() {
            return None;
        }
        let reader = self.reader(machine, reading);
        let meaning = self.of(reading.op(machine, step)?)?;
        let claim = meaning.claim.filter(|claim| claim.sure)?;
        let cell = reader.target(meaning.target?, step)?;
        let goal = reader.identity(cell, step + 1)?;
        reader.gives(claim.rule, step, goal).then_some(cell)
    }

    /// The number that says where the top of the stack is.
    pub fn top_pointer(&self) -> Option<Cell> {
        Some(self.parts.stack?.top?.pointer)
    }

    /// Whether a cell is a slot of the stack behind its top.
    pub fn is_off(&self, machine: &Machine, reading: &Reading, cell: Cell, step: u32) -> bool {
        let of_stack = self
            .parts
            .stack
            .is_some_and(|stack| stack.top.is_some() && stack.list == cell.0);
        match cell.1 {
            Part::Item(at) if of_stack => self.reader(machine, reading).is_off(at, step),
            _ => false,
        }
    }

    /// What the instruction at a step did. The last step's effect is not known.
    pub fn at(&self, machine: &Machine, reading: &Reading, step: u32) -> Told {
        let mut told = Told::default();
        if step + 1 >= machine.steps() {
            return told;
        }
        let reader = self.reader(machine, reading);
        let Some(meaning) = reading.op(machine, step).and_then(|op| self.of(op)) else {
            return told;
        };
        reader.tell_value(meaning, step, &mut told);
        moves::tell(
            &reader,
            &meaning.moves,
            meaning.target.is_some(),
            step,
            &mut told,
        );
        let puts = meaning.target == Some(Target::Stack);
        moves::tell_top(&reader, puts, step, &mut told);
        told
    }
}

impl Parts {
    fn new(machine: &Machine, found: &Found, reading: &Reading) -> Self {
        let first = |what: &[What]| {
            found
                .roles
                .iter()
                .find(|role| what.contains(&role.what))
                .map(|role| role.cell.0)
        };
        let registers = first(&[What::Registers, What::Variables]);
        let memory = first(&[What::Memory]).or_else(|| {
            found
                .roles
                .iter()
                .find(|role| role.also_memory)
                .map(|role| role.cell.0)
        });
        let mut tables = found.constants.clone();
        // Those that are near the dispatcher are read by it.
        tables.sort_by_key(|place| depth(machine, *place));
        tables.truncate(TABLES);
        let singles = [
            What::Register,
            What::Pointer,
            What::StackPointer,
            What::Scratch,
        ];
        let stack = found.roles.iter().find(|role| role.what == What::Stack);
        // One that keeps its length and has no top is not known well enough.
        let stack = stack.filter(|role| role.top.is_some() || !role.is_pointed);
        let stack = stack.map(|role| Pile {
            list: role.cell.0,
            top: role.top,
        });
        let pointer = stack.and_then(|stack| Some(stack.top?.pointer));
        let names = reading.names.clone().filter(|_| registers.is_none());
        let is_named = |place: u32| {
            let mut places = names.iter().flat_map(|names| names.places.values());
            places.any(|one| *one == place)
        };
        let singles = found.roles.iter().filter(|role| {
            singles.contains(&role.what) && Some(role.cell) != pointer && !is_named(role.cell.0)
        });
        let loose = found.roles.iter().filter(|role| role.what == What::Unknown);
        let link = match registers {
            Some(place) => reading.links.get(&place),
            None => names.as_ref().map(|names| &names.link),
        };
        Self {
            registers,
            link: link.cloned(),
            stack,
            memory,
            tables,
            singles: singles
                .filter(|role| role.cell.1 == Part::Itself)
                .map(|role| (role.cell.0, role.what == What::Scratch))
                .collect(),
            names,
            loose: loose.map(|role| role.cell).collect(),
        }
    }

    /// Takes out the steps after which another run went on in this place, as when a
    /// script is loaded twice or two threads of a guest take turns: what is there then
    /// is not what the instruction left. An instruction after which it is so most of
    /// the time is one that calls or returns, and keeps them.
    fn leave_turns(&self, machine: &Machine, reading: &Reading, steps: &mut Vec<u32>) {
        let lists = [self.registers, self.stack.map(|stack| stack.list)];
        let is_turn = |step: u32| {
            let lists = lists.iter().flatten();
            reading.codes.at(step) != reading.codes.at(step + 1)
                || lists
                    .into_iter()
                    .any(|list| is_swap(machine, *list, step + 1))
        };
        let own: Vec<u32> = steps
            .iter()
            .copied()
            .filter(|step| !is_turn(*step))
            .collect();
        if own.len() * 2 > steps.len() {
            *steps = own;
        }
    }

    fn has_registers(&self) -> bool {
        self.registers.is_some() || self.names.is_some()
    }

    fn turn(&self) -> Turn {
        let link = self
            .link
            .as_ref()
            .filter(|link| link.hits * 10 >= link.total * 8);
        link.map_or(Turn::Same, |link| link.turn)
    }
}

fn depth(machine: &Machine, place: u32) -> usize {
    let mut place = place;
    let mut depth = 0;
    while machine.place(place).parent != super::machine::NONE {
        place = machine.place(place).parent;
        depth += 1;
    }
    depth
}
