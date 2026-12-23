//! Says what each instruction did, by finding the one rule that gives the value it
//! stored on every run of it that was looked at.
//!
//! A rule is a source, or two sources and an operator: `regs[3] = regs[1] ^ 77`. It
//! is not a guess at the handler's code. It is taken only when it gives the value
//! that was stored every time, and at each step it is computed again and left out
//! where it does not.
mod operator;
pub mod wasm;

use operator::{OPERATORS, Operator, SINGLES, Single, int};
use super::{
    finder::{
        Found, Link, Reading, Turn, What,
        code::{Kind, Operand},
        window::{Map, behind, standing},
    },
    machine::{Cell, Event, Key, Machine, Part},
    spread::{some_of, spread},
    value::{Tag, Value},
};
use std::collections::HashSet;

/// Runs of one instruction a rule is tried on.
const RUNS: usize = 60;
/// Lists that never change and can be a table the program reads.
const TABLES: usize = 8;
/// Bytes of a text that are compared.
const TEXT: u64 = 4096;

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
    /// The plainest first.
    fn order(self) -> u8 {
        match self {
            Self::Number(_) | Self::Turned(_) | Self::Joined(_) => 0,
            Self::Register(_) | Self::Stack(_) | Self::Single(_) => 1,
            Self::Table(..) | Self::TableAtTop(_) => 2,
            Self::Memory(_) => 3,
        }
    }

    fn is_number(self) -> bool {
        self.order() == 0
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Rule {
    One(Source),
    Turned(Single, Source),
    Two(Source, Operator, Source),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    Register(Operand),
    /// Whichever place of the memory changed.
    Memory,
    Stack,
    Single(u32),
}

/// What one instruction does.
#[derive(Debug)]
pub struct Meaning {
    target: Option<Target>,
    rule: Option<Rule>,
    /// Values are kept to eight bits where it writes.
    byte: bool,
    /// Runs the rule was right on.
    pub checks: usize,
    /// How far the position goes on when it does not jump.
    usual: Option<i64>,
    /// It goes to different places, or nothing else is known of it.
    jumps: bool,
    /// What it jumps by, and whether it does when that is true.
    condition: Option<(Source, bool)>,
}

/// The lists and variables the rules speak of.
#[derive(Default)]
struct Parts {
    registers: Option<u32>,
    link: Option<Link>,
    stack: Option<u32>,
    memory: Option<u32>,
    tables: Vec<u32>,
    /// Whether it is only maybe state.
    singles: Vec<(u32, bool)>,
}

pub struct Meanings {
    parts: Parts,
    pub ops: Vec<(Value, Meaning)>,
    index: Map<Value, usize>,
}

/// One step in words.
#[derive(Default, Debug)]
pub struct Told {
    pub left: Option<String>,
    pub right: Option<String>,
    pub writes: Option<Cell>,
    pub reads: Vec<Cell>,
    pub checks: usize,
    /// Where it went, when that is not the next instruction.
    pub jump: Option<i64>,
    /// When it jumps, for an instruction that does so only sometimes.
    pub condition: Option<String>,
}

fn whole(place: u32) -> Cell {
    (place, Part::Itself)
}

struct Reader<'a> {
    machine: &'a Machine,
    reading: &'a Reading,
    parts: &'a Parts,
}

impl Meanings {
    pub fn new(machine: &Machine, found: &Found, reading: &Reading) -> Self {
        let parts = Parts::new(machine, found, reading);
        let last = machine.steps() - 1;
        let mut ops: Vec<(Value, Vec<u32>)> = Vec::new();
        let mut index: Map<Value, usize> = Map::default();
        let mut at = Vec::with_capacity(machine.steps() as usize);
        for step in 0..=last {
            at.push(machine.at(reading.position, step).as_whole());
            if step == last {
                break;
            }
            let Some(op) = reading.op(machine, step) else { continue };
            let nth = *index.entry(op).or_insert(ops.len());
            if nth == ops.len() {
                ops.push((op, Vec::new()));
            }
            ops[nth].1.push(step);
        }
        let reader = Reader { machine, reading, parts: &parts };
        let went = |step: &u32| Some(at[*step as usize + 1]? - at[*step as usize]?);
        let ops = ops
            .into_iter()
            .map(|(op, all)| {
                let went: Vec<i64> = all.iter().filter_map(went).collect();
                (op, reader.learn(op, &all, &went))
            })
            .collect();
        Self { parts, ops, index }
    }

    pub fn of(&self, op: Value) -> Option<&Meaning> {
        Some(&self.ops[*self.index.get(&op)?].1)
    }

    /// What the instruction at a step did. The last step's effect is not known.
    pub fn at(&self, machine: &Machine, reading: &Reading, step: u32) -> Told {
        let mut told = Told::default();
        if step + 1 >= machine.steps() {
            return told;
        }
        let reader = Reader { machine, reading, parts: &self.parts };
        let Some(meaning) = reading.op(machine, step).and_then(|op| self.of(op)) else {
            return told;
        };
        if let Some(target) = meaning.target
            && let Some(cell) = reader.target(target, step)
        {
            told.left = Some(match target {
                Target::Stack => "top".into(),
                Target::Memory => reader.item(cell),
                Target::Register(_) => reader.item(cell),
                Target::Single(place) => reader.name(place),
            });
            told.writes = Some(cell);
            if let Some(rule) = meaning.rule
                && let Some(goal) = reader.identity(cell, step + 1)
            {
                if reader.gives(rule, step, goal, meaning.byte) {
                    told.right = Some(reader.words(rule, step));
                    told.reads = reader.reads(rule, step);
                    told.checks = meaning.checks;
                }
            }
        }
        let place = |step| machine.at(reading.position, step).as_whole();
        if let (Some(from), Some(to)) = (place(step), place(step + 1)) {
            let went = to - from;
            let usual = meaning.usual.is_none_or(|usual| went == usual);
            // One that stores a value and goes on by more than usual can be a longer
            // one, with a text in the program.
            let away = if meaning.condition.is_some() {
                !usual
            } else if told.left.is_some() {
                went <= 0
            } else {
                !(1..=12).contains(&went) || !usual || meaning.jumps
            };
            if away {
                told.jump = Some(to + reading.off);
            }
            if let Some((source, when)) = meaning.condition {
                let not = if when { "" } else { "not " };
                told.condition = Some(format!("{not}{}", reader.source_words(source, step)));
                told.reads.extend(reader.cell(source, step));
            }
        }
        told
    }
}

impl Parts {
    fn new(machine: &Machine, found: &Found, reading: &Reading) -> Self {
        let first = |what: &[What]| {
            found.roles.iter().find(|role| what.contains(&role.what)).map(|role| role.cell.0)
        };
        let registers = first(&[What::Registers, What::Variables]);
        let memory = first(&[What::Memory])
            .or_else(|| found.roles.iter().find(|role| role.also_memory).map(|role| role.cell.0));
        let mut tables = found.constants.clone();
        // Those that are near the dispatcher are read by it.
        tables.sort_by_key(|place| depth(machine, *place));
        tables.truncate(TABLES);
        let singles = [What::Register, What::Pointer, What::StackPointer, What::Scratch];
        let singles = found.roles.iter().filter(|role| singles.contains(&role.what));
        Self {
            registers,
            link: registers.and_then(|place| reading.links.get(&place)).cloned(),
            stack: first(&[What::Stack]),
            memory,
            tables,
            singles: singles
                .filter(|role| role.cell.1 == Part::Itself)
                .map(|role| (role.cell.0, role.what == What::Scratch))
                .collect(),
        }
    }

    fn turn(&self) -> Turn {
        let link = self.link.as_ref().filter(|link| link.hits * 10 >= link.total * 8);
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

/// What a rule gives.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Got {
    Value(Value),
    Number(f64),
    /// A text of one letter.
    Letter(u16),
    /// A function of this name.
    Method(Value),
    /// Two texts, one behind the other.
    Joined(Value, Value),
}

impl Reader<'_> {
    fn operand(&self, which: Operand, step: u32) -> Option<i64> {
        self.reading.operand(self.machine, step, which)
    }

    fn register(&self, which: Operand, step: u32) -> Option<Cell> {
        let slot = u64::try_from(self.parts.turn().of(self.operand(which, step)?)).ok()?;
        Some((self.parts.registers?, Part::Item(slot)))
    }

    fn value(&self, cell: Cell, step: u32) -> Option<Value> {
        let value = self.machine.at(cell, step);
        (!value.is_absent()).then_some(value)
    }

    /// The cell a source reads.
    fn cell(&self, source: Source, step: u32) -> Option<Cell> {
        match source {
            Source::Number(_) | Source::Turned(_) | Source::Joined(_) => None,
            Source::Register(which) => self.register(which, step),
            Source::Table(list, which) => {
                Some((list, Part::Item(u64::try_from(self.operand(which, step)?).ok()?)))
            }
            Source::TableAtTop(list) => {
                let top = self.value(self.cell(Source::Stack(1), step)?, step)?.as_whole()?;
                Some((list, Part::Item(u64::try_from(top).ok()?)))
            }
            Source::Memory(which) => {
                let memory = self.parts.memory?;
                let at = self.value(self.register(which, step)?, step)?.as_whole()?;
                let length = self.machine.length(memory, step) as i64;
                (length > 0).then(|| (memory, Part::Item(at.rem_euclid(length) as u64)))
            }
            Source::Stack(from) => {
                let stack = self.parts.stack?;
                let length = self.machine.length(stack, step);
                Some((stack, Part::Item(length.checked_sub(from)?)))
            }
            Source::Single(place) => Some(whole(place)),
        }
    }

    /// What a cell holds, and for an object the place it stands at, by which two
    /// cells that hold one object can be told.
    fn identity(&self, cell: Cell, step: u32) -> Option<Value> {
        let value = self.value(cell, step)?;
        let place = match (value.tag(), cell.1) {
            (Tag::Same, _) => behind(self.machine, value.bits() as u32, step).0,
            (Tag::Object | Tag::List, Part::Item(at)) => {
                self.machine.child(cell.0, Key::Item, at)?
            }
            (Tag::Object | Tag::List, _) => cell.0,
            _ => return Some(value),
        };
        Some(Value::new(Tag::Same, place.into()))
    }

    fn joined(&self, which: Joined, step: u32) -> Option<f64> {
        let at = self.reading.at(self.machine, step)? + i64::from(which.ahead);
        let mut number = 0u64;
        for nth in 0..i64::from(which.count) {
            let nth = if which.big { nth } else { i64::from(which.count) - 1 - nth };
            let byte = self.reading.code.read(self.machine, step, at + nth)?.as_whole()?;
            number = number << 8 | u64::try_from(byte).ok().filter(|byte| *byte <= 0xff)?;
        }
        Some(if which.count == 8 { f64::from_bits(number) } else { number as f64 })
    }

    fn read(&self, source: Source, step: u32) -> Option<Value> {
        match source {
            Source::Joined(which) => {
                let number = self.joined(which, step)?;
                (number.trunc() == number && number.abs() <= 9e15)
                    .then(|| Value::whole(number as i64))
            }
            Source::Number(which) => self.operand(which, step).map(Value::whole),
            Source::Turned(which) => {
                Some(Value::whole(self.parts.turn().of(self.operand(which, step)?)))
            }
            Source::Table(list, _) | Source::TableAtTop(list) => {
                let (_, Part::Item(at)) = self.cell(source, step)? else { return None };
                // A text is a table of letters.
                let text = self.machine.at(standing(self.machine, list), step);
                if text.tag() == Tag::Text {
                    let unit = self.machine.texts.unit(text.bits(), at)?;
                    return Some(Value::whole(unit.into()));
                }
                self.identity((list, Part::Item(at)), step)
            }
            _ => self.identity(self.cell(source, step)?, step),
        }
    }

    /// What `a[b]` is, when `a` is a text or something that was followed.
    fn member(&self, a: Value, b: Value, step: u32) -> Option<Got> {
        let machine = self.machine;
        let key = (b.tag() == Tag::Text).then(|| machine.texts.read(b.bits(), 64));
        let length = key.as_deref() == Some(b"length");
        match (a.tag(), b.as_whole()) {
            (Tag::Text, Some(at)) => {
                Some(Got::Letter(machine.texts.unit(a.bits(), u64::try_from(at).ok()?)?))
            }
            (Tag::Text, None) if length => Some(Got::Number(machine.texts.unit_count(a.bits())? as f64)),
            (Tag::Same, Some(at)) => {
                let cell = (a.bits() as u32, Part::Item(u64::try_from(at).ok()?));
                self.identity(cell, step).map(Got::Value)
            }
            (Tag::Same, None) => {
                let place = a.bits() as u32;
                let own = machine.children(place).iter().find(|child| {
                    let one = machine.place(**child);
                    one.kind == Key::Name && one.key == b.bits() && b.tag() == Tag::Text
                });
                let own = own.and_then(|child| self.identity(whole(*child), step)).map(Got::Value);
                let count = length.then(|| Got::Number(machine.length(place, step) as f64));
                own.or(count).or(Some(Got::Method(b)))
            }
            // What a text, a function or an object of the browser has is not kept. A
            // function it gives has the name it was asked for by.
            _ if key.is_some() => Some(Got::Method(b)),
            _ => None,
        }
    }

    fn combine(&self, a: Value, operator: Operator, b: Value, step: u32) -> Option<Got> {
        if operator == Operator::Member {
            return self.member(a, b, step);
        }
        if operator == Operator::Add && a.tag() == Tag::Text && b.tag() == Tag::Text {
            return Some(Got::Joined(a, b));
        }
        let number = |value: Value| match value.tag() {
            Tag::Whole | Tag::Number => self.machine.number(value),
            _ => None,
        };
        Some(Got::Number(operator.of(number(a)?, number(b)?)))
    }

    fn turned(&self, single: Single, value: Value) -> Option<Got> {
        match (single, value.tag()) {
            (Single::Not, Tag::LeftOut | Tag::Other) => None,
            (Single::Not, _) => Some(Got::Number(f64::from(u8::from(!self.truth(value))))),
            (_, Tag::Whole | Tag::Number) => Some(Got::Number(single.of(self.machine.number(value)?))),
            _ => None,
        }
    }

    /// Whether a rule gives what was stored behind a step.
    fn gives(&self, rule: Rule, step: u32, goal: Value, byte: bool) -> bool {
        match rule {
            Rule::One(Source::Joined(which)) => self
                .joined(which, step)
                .is_some_and(|number| self.same(goal, Got::Number(number), byte)),
            Rule::One(source) => {
                self.read(source, step)
                    .is_some_and(|value| self.is_kept(source, step, value, goal, byte))
            }
            Rule::Turned(single, source) => self
                .read(source, step)
                .and_then(|value| self.turned(single, value))
                .is_some_and(|got| self.same(goal, got, byte)),
            Rule::Two(a, operator, b) => self
                .read(a, step)
                .zip(self.read(b, step))
                .and_then(|(a, b)| self.combine(a, operator, b, step))
                .is_some_and(|got| self.same(goal, got, byte)),
        }
    }

    /// Whether what a source held is what was stored. An object can stand at the new
    /// place from then on.
    fn is_kept(&self, source: Source, step: u32, value: Value, goal: Value, byte: bool) -> bool {
        self.same(goal, Got::Value(value), byte)
            || goal.holds() && value.holds() && self.read(source, step + 1) == Some(goal)
    }

    /// Whether a stored value is what was worked out, in the ways a page keeps
    /// numbers.
    fn same(&self, stored: Value, got: Got, byte: bool) -> bool {
        let number = match got {
            Got::Value(value) if value == stored => return true,
            Got::Joined(a, b) => return self.is_joined(stored, a, b),
            Got::Letter(unit) => {
                let texts = &self.machine.texts;
                return stored.tag() == Tag::Text
                    && texts.len(stored.bits()) <= 3
                    && texts.units(stored.bits()) == [unit];
            }
            Got::Method(name) => {
                return stored.tag() == Tag::Function && {
                    let texts = &self.machine.texts;
                    texts.read(stored.bits(), TEXT) == texts.read(name.bits(), TEXT)
                };
            }
            Got::Value(value) => match value.tag() {
                Tag::Whole | Tag::Number => self.machine.number(value),
                _ => None,
            },
            Got::Number(number) => Some(number),
        };
        let Some(number) = number else { return false };
        match stored.tag() {
            Tag::True => number == 1.0,
            Tag::False => number == 0.0,
            Tag::Whole => {
                let stored = stored.as_whole().unwrap_or(0) as f64;
                let bits = int(number);
                stored == number
                    || stored == f64::from(bits)
                    || stored == f64::from(bits as u32)
                    || byte && stored == f64::from(bits & 0xff)
            }
            Tag::Number => {
                let stored = self.machine.number(stored).unwrap_or(0.0);
                stored == number || stored.is_nan() && number.is_nan()
            }
            _ => false,
        }
    }

    fn is_joined(&self, stored: Value, a: Value, b: Value) -> bool {
        let texts = &self.machine.texts;
        if stored.tag() != Tag::Text {
            return false;
        }
        let (all, first, second) =
            (texts.len(stored.bits()), texts.len(a.bits()), texts.len(b.bits()));
        all == first + second
            && texts.starts_with(stored.bits(), a.bits())
            && (all > TEXT || {
                let bytes = texts.read(stored.bits(), all);
                bytes[first as usize..] == texts.read(b.bits(), second)
            })
    }

    /// The items of a list that a step changed, but for the position.
    fn changed(&self, list: u32, step: u32) -> impl Iterator<Item = u64> + '_ {
        let events = self.machine.events(step + 1);
        events.filter_map(move |event| match self.machine.event(event) {
            Event::One((place, Part::Item(at)), _)
                if place == list && (place, Part::Item(at)) != self.reading.position =>
            {
                Some(at)
            }
            Event::Many(bulk) if bulk.place == list => Some(bulk.from),
            _ => None,
        })
    }

    /// Where a step put its value.
    fn target(&self, target: Target, step: u32) -> Option<Cell> {
        match target {
            Target::Register(which) => self.register(which, step),
            Target::Memory => {
                let memory = self.parts.memory?;
                let at = self.changed(memory, step).next()?;
                Some((memory, Part::Item(at)))
            }
            Target::Stack => self.cell(Source::Stack(1), step + 1),
            Target::Single(place) => Some(whole(place)),
        }
    }

    fn length(&self, list: u32, step: u32) -> i64 {
        self.machine.length(list, step) as i64
    }

    /// Where an instruction puts its value: a register it names, a place of the
    /// memory, the top of the stack, or a single variable.
    fn find_target(&self, op: Value, runs: &[u32], leaps: bool) -> Option<Target> {
        if let (Some(registers), Some(link)) = (self.parts.registers, &self.parts.link)
            && let Some(nth) = link.by_op.get(&op)
            && runs.iter().any(|step| {
                self.changed(registers, *step).next().is_some()
                    || self.length(registers, *step + 1) > self.length(registers, *step)
            })
        {
            return Some(Target::Register(self.reading.operands[*nth]));
        }
        if let Some(memory) = self.parts.memory
            && runs.iter().any(|step| self.changed(memory, *step).next().is_some())
        {
            return Some(Target::Memory);
        }
        if let Some(stack) = self.parts.stack {
            let grew = |step: &u32| self.length(stack, *step + 1) - self.length(stack, *step);
            let first = runs.first().map_or(-2, grew);
            let steady = first >= -1
                && runs.iter().all(|step| self.length(stack, *step + 1) > 0 && grew(step) == first);
            // Taking something off and leaving the rest alone puts nothing there.
            let only_off = first < 0 && runs.iter().all(|step| self.changed(stack, *step).all(|at| {
                at as i64 >= self.length(stack, *step + 1)
            }));
            let idle = first == 0 && runs.iter().all(|step| self.changed(stack, *step).next().is_none());
            if steady && !only_off && !idle {
                return Some(Target::Stack);
            }
        }
        let alone = self.parts.registers.is_none() && self.parts.stack.is_none();
        let single = self.parts.singles.iter().find(|(place, loose)| {
            (!leaps || !loose || alone)
                && runs.iter().any(|step| {
                    self.machine.at(whole(*place), *step) != self.machine.at(whole(*place), *step + 1)
                })
        });
        single.map(|(place, _)| Target::Single(*place))
    }

    /// Everything an instruction can have made its value of.
    fn sources(&self, target: Target, long: i64) -> Vec<Source> {
        let mut out = Vec::new();
        if self.parts.stack.is_some() {
            out.push(Source::Stack(1));
            out.extend(self.parts.tables.iter().map(|list| Source::TableAtTop(*list)));
            out.push(Source::Stack(2));
        }
        let own = if let Target::Register(which) = target { Some(which) } else { None };
        let used = self.reading.operands.iter().filter(|which| {
            (which.cut.is_whole() || which.ahead <= 1) && (which.part || i64::from(which.ahead) < long)
        });
        for which in used.copied().filter(|which| Some(*which) != own) {
            if self.parts.registers.is_some() {
                out.push(Source::Register(which));
            }
            out.push(Source::Number(which));
            if self.parts.turn() != Turn::Same {
                out.push(Source::Turned(which));
            }
            out.extend(self.parts.tables.iter().map(|list| Source::Table(*list, which)));
            if self.parts.memory.is_some() && self.parts.registers.is_some() {
                out.push(Source::Memory(which));
            }
        }
        if self.reading.code.kind == Kind::Numbers && self.reading.code.max <= 0xff {
            for count in [2, 4, 8] {
                for ahead in (1..=6).filter(|ahead| i64::from(*ahead) < long) {
                    let both = [false, true].map(|big| Source::Joined(Joined { ahead, count, big }));
                    out.extend(both);
                }
            }
        }
        out.extend(own.map(Source::Register));
        out.extend(self.parts.singles.iter().map(|(place, _)| Source::Single(*place)));
        out
    }

    /// Whether a list only ever held bytes.
    fn is_small(&self, target: Target) -> bool {
        let list = match target {
            Target::Register(_) if self.parts.turn() == Turn::Same => self.parts.registers,
            Target::Memory => self.parts.memory,
            _ => None,
        };
        let Some(list) = list else { return false };
        let steps = self.machine.steps();
        spread(steps as usize, 64).all(|step| {
            let step = step as u32;
            (0..self.machine.length(list, step).min(4096)).all(|at| {
                let value = self.machine.at((list, Part::Item(at)), step);
                value.as_whole().is_none_or(|value| value <= 0xff)
            })
        })
    }

    fn learn(&self, op: Value, all: &[u32], went: &[i64]) -> Meaning {
        let mut sizes: Vec<i64> = went.iter().copied().filter(|went| (1..=12).contains(went)).collect();
        sizes.sort_unstable();
        let leaps = went.iter().collect::<HashSet<_>>().len() > 1;
        let runs = some_of(all, RUNS);
        let target = self.find_target(op, &runs, leaps);
        // Numbers from there on are of the next instruction.
        let long = sizes.first().copied().unwrap_or(i64::MAX);
        let byte = target.is_some_and(|target| self.is_small(target));
        let found = target.and_then(|target| self.find_rule(target, &runs, byte, long));
        Meaning {
            target,
            rule: found.map(|found| found.0),
            byte,
            checks: found.map_or(0, |found| found.1),
            usual: sizes.first().copied(),
            jumps: target.is_none() && leaps,
            condition: if self.goes_both_ways(all, long) { self.find_condition(&runs, long) } else { None },
        }
    }

    fn find_rule(&self, target: Target, runs: &[u32], byte: bool, long: i64) -> Option<(Rule, usize)> {
        let goals: Vec<(u32, Value)> = runs
            .iter()
            .filter_map(|step| {
                Some((*step, self.identity(self.target(target, *step)?, *step + 1)?))
            })
            .collect();
        if goals.is_empty() {
            return None;
        }
        let distinct = goals.iter().map(|goal| goal.1).collect::<HashSet<_>>().len();
        let table: Vec<(Source, Vec<Option<Value>>)> = self
            .sources(target, long)
            .into_iter()
            .map(|source| (source, goals.iter().map(|(step, _)| self.read(source, *step)).collect()))
            .collect();
        let mut ones: Vec<_> = table
            .iter()
            .filter(|(source, _)| {
                goals.iter().all(|(step, goal)| self.gives(Rule::One(*source), *step, *goal, byte))
            })
            .collect();
        ones.sort_by_key(|(source, _)| source.order());
        let varied = |values: &Vec<Option<Value>>| values.iter().collect::<HashSet<_>>().len() >= 2;
        let telling = ones.iter().find(|(source, values)| source.is_number() || varied(values));
        // One value stored each time fits too much, unless the program has it.
        if let Some((source, _)) = telling.or(ones.first())
            && (distinct >= 2 || goals.len() < 3 || source.is_number())
        {
            return Some((Rule::One(*source), goals.len()));
        }
        for single in SINGLES.into_iter().filter(|_| distinct >= 2) {
            let gives = |source: Source| {
                goals.iter().all(|(step, goal)| self.gives(Rule::Turned(single, source), *step, *goal, byte))
            };
            let read = table.iter().filter(|(source, _)| !source.is_number());
            if let Some((source, _)) = read.into_iter().find(|(source, _)| gives(*source)) {
                return Some((Rule::Turned(single, *source), goals.len()));
            }
        }
        // Which sources can stand on which side of an operator.
        let all = |values: &[Option<Value>], tags: &[Tag]| {
            values.iter().all(|value| value.is_some_and(|value| tags.contains(&value.tag())))
        };
        let numbers = |values: &[Option<Value>]| all(values, &[Tag::Whole, Tag::Number]);
        let texts = |values: &[Option<Value>]| all(values, &[Tag::Text]);
        let holders = [Tag::Text, Tag::Same, Tag::Function, Tag::Outside, Tag::Other];
        for operator in OPERATORS {
            // One value stored each time says too little, but a member has the name it
            // was asked for by.
            if distinct < 2 && operator != Operator::Member {
                break;
            }
            for (nth, (a, left)) in table.iter().enumerate() {
                let (count, text) = (numbers(left), texts(left));
                let ready = match operator {
                    Operator::Member => all(left, &holders),
                    Operator::Add => count || text,
                    _ => count,
                };
                if !ready {
                    continue;
                }
                for (other, (b, right)) in table.iter().enumerate() {
                    let fits = match operator {
                        Operator::Member => numbers(right) || texts(right),
                        Operator::Add if text => texts(right),
                        _ => numbers(right) && !(operator.swaps() && other < nth),
                    };
                    if a == b || a.is_number() && b.is_number() || !fits {
                        continue;
                    }
                    let gives = left.iter().zip(right).zip(&goals).all(|((a, b), (step, goal))| {
                        a.zip(*b)
                            .and_then(|(a, b)| self.combine(a, operator, b, *step))
                            .is_some_and(|got| self.same(*goal, got, byte))
                    });
                    if gives {
                        let turned = count && operator.swaps() && *a == Source::Stack(1);
                        let (a, b) = if turned { (*b, *a) } else { (*a, *b) };
                        return Some((Rule::Two(a, operator, b), goals.len()));
                    }
                }
            }
        }
        None
    }

    /// Whether an operation went on and jumped from one place. Of one that is only
    /// longer at some places nothing is said to decide it.
    fn goes_both_ways(&self, runs: &[u32], usual: i64) -> bool {
        let at = |step| self.machine.at(self.reading.position, step).as_whole();
        let mut ways: Map<i64, [bool; 2]> = Map::default();
        runs.iter().any(|step| {
            let (Some(from), Some(to)) = (at(*step), at(step + 1)) else { return false };
            let ways = ways.entry(from).or_default();
            ways[usize::from(to - from != usual)] = true;
            ways[0] && ways[1]
        })
    }

    /// What says whether an instruction jumps.
    fn find_condition(&self, runs: &[u32], long: i64) -> Option<(Source, bool)> {
        let at = |step| self.machine.at(self.reading.position, step).as_whole();
        let went: Vec<(u32, i64)> =
            runs.iter().filter_map(|step| Some((*step, at(step + 1)? - at(*step)?))).collect();
        let next = went.iter().map(|one| one.1).filter(|went| (1..=12).contains(went)).min()?;
        let jumps = went.iter().filter(|one| one.1 != next).count();
        if jumps == 0 || went.len() < 4 {
            return None;
        }
        let sources = self.sources(Target::Stack, long).into_iter().filter(|source| !source.is_number());
        sources.map(|source| {
            let truth = |(step, went): &(u32, i64)| {
                Some((self.truth(self.read(source, *step)?), *went != next))
            };
            let all: Option<Vec<(bool, bool)>> = went.iter().map(truth).collect();
            all.and_then(|all| {
                let when = all.iter().all(|(yes, jumped)| yes == jumped);
                let not = all.iter().all(|(yes, jumped)| yes != jumped);
                (when || not).then_some((source, when))
            })
        })
        .find_map(|found| found)
    }

    /// Whether a page takes a value as true.
    fn truth(&self, value: Value) -> bool {
        match value.tag() {
            Tag::Absent | Tag::Undefined | Tag::Null | Tag::False | Tag::NotSet => false,
            Tag::Whole => value.as_whole() != Some(0),
            Tag::Number => self.machine.number(value).is_some_and(|number| number != 0.0 && !number.is_nan()),
            Tag::Text => self.machine.texts.len(value.bits()) > 0,
            _ => true,
        }
    }

    fn name(&self, place: u32) -> String {
        self.machine.short(place)
    }

    fn item(&self, cell: Cell) -> String {
        match cell.1 {
            Part::Item(at) => format!("{}[{at}]", self.name(cell.0)),
            _ => self.name(cell.0),
        }
    }

    fn source_words(&self, source: Source, step: u32) -> String {
        match source {
            Source::Stack(1) => "top".into(),
            Source::Stack(_) => "next".into(),
            Source::TableAtTop(list) => format!("{}[top]", self.name(list)),
            Source::Joined(which) => {
                let number = self.joined(which, step).unwrap_or(f64::NAN);
                // As a page has it that joins four bytes with its operators on bits.
                if which.count == 4 { int(number).to_string() } else { number.to_string() }
            }
            Source::Number(_) | Source::Turned(_) => {
                let number = self.read(source, step).and_then(Value::as_whole);
                number.map_or_else(|| "?".into(), |number| number.to_string())
            }
            Source::Single(place) => self.name(place),
            _ => self.cell(source, step).map_or_else(|| "?".into(), |cell| self.item(cell)),
        }
    }

    fn words(&self, rule: Rule, step: u32) -> String {
        match rule {
            Rule::One(source) => self.source_words(source, step),
            Rule::Turned(single, source) => {
                format!("{}{}", single.word(), self.source_words(source, step))
            }
            Rule::Two(a, Operator::Member, b) => {
                format!("{}[{}]", self.source_words(a, step), self.source_words(b, step))
            }
            Rule::Two(a, operator, b) => format!(
                "{} {} {}",
                self.source_words(a, step),
                operator.word(),
                self.source_words(b, step)
            ),
        }
    }

    fn reads(&self, rule: Rule, step: u32) -> Vec<Cell> {
        let sources = match rule {
            Rule::One(source) | Rule::Turned(_, source) => vec![source],
            Rule::Two(a, _, b) => vec![a, b],
        };
        let mut out = Vec::new();
        for source in sources {
            out.extend(self.cell(source, step));
            // What said which place of the memory it is.
            if let Source::Memory(which) = source {
                out.extend(self.register(which, step));
            }
        }
        out.dedup();
        out
    }
}
