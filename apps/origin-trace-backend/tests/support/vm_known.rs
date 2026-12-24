//! Guests whose every step is known, to compare what is said of a run with what
//! really happened: a recorder of whole states, which writes what changed as a replay
//! does, and register machines whose operations a test makes up.
#![allow(dead_code)]
use super::guests::{File, LOCAL, MEMORY, NAME, REGISTERS};
use serde_json::json;
use std::collections::HashMap;

/// A value of a guest in JavaScript.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Undefined,
    Bool(bool),
    Whole(i64),
    Float(f64),
    Text(String),
    /// A list or an object of its own.
    Object,
    /// The same object as at another place.
    Same(u64),
}

impl Val {
    pub fn number(number: f64) -> Self {
        let whole = number.fract() == 0.0 && number.abs() < 9e15;
        if whole && !(number == 0.0 && number.is_sign_negative()) {
            Self::Whole(number as i64)
        } else {
            Self::Float(number)
        }
    }

    pub fn float(&self) -> f64 {
        match self {
            Self::Whole(number) => *number as f64,
            Self::Float(number) => *number,
            Self::Bool(yes) => f64::from(u8::from(*yes)),
            _ => f64::NAN,
        }
    }

    /// As `| 0` has it.
    pub fn int(&self) -> i32 {
        let number = self.float();
        if number.is_finite() {
            (number.trunc() % 4_294_967_296.0) as i64 as i32
        } else {
            0
        }
    }
}

/// Which kind of thing has items.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Holder {
    List = 14,
    Object = 13,
}

/// Is told the whole state at every step and writes what changed.
#[derive(Default)]
pub struct Recorder {
    file: File,
    site: u64,
    /// Places that the file had before.
    before: u64,
    texts: HashMap<String, u64>,
    places: HashMap<(Option<u64>, u8, u64), u64>,
    values: HashMap<u64, Val>,
    lists: HashMap<u64, Vec<Val>>,
    pub steps: u64,
}

impl Recorder {
    pub fn new() -> Self {
        let mut one = Self {
            file: File::new(),
            ..Self::default()
        };
        one.file.site(0, false);
        one
    }

    /// Writes a second site behind the first, whose guest had so many places, no texts
    /// and so many steps.
    pub fn behind(first: File, places: u64, steps: u64) -> Self {
        let (mut file, mut end) = (first, File::default());
        end.end(steps);
        file.0.truncate(file.0.len() - end.0.len());
        file.site(1, false);
        Self {
            file,
            site: 1,
            before: places,
            steps,
            ..Self::default()
        }
    }

    fn text(&mut self, text: &str) -> u64 {
        let next = self.texts.len() as u64;
        if let Some(known) = self.texts.get(text) {
            return *known;
        }
        self.file.text(text);
        self.texts.insert(text.into(), next);
        next
    }

    pub fn place(&mut self, parent: Option<u64>, kind: u8, key: u64) -> u64 {
        let next = self.before + self.places.len() as u64;
        if let Some(known) = self.places.get(&(parent, kind, key)) {
            return *known;
        }
        self.file.place(parent, self.site, kind, key);
        self.places.insert((parent, kind, key), next);
        next
    }

    pub fn name(&mut self, parent: Option<u64>, name: &str) -> u64 {
        let text = self.text(name);
        self.place(parent, NAME, text)
    }

    pub fn step(&mut self, depth: u64) {
        self.file.0.push(5);
        self.file
            .unsigned(self.site)
            .unsigned(1)
            .unsigned(3)
            .unsigned(depth);
        self.file.0.push(0);
        self.steps += 1;
    }

    fn bytes(&mut self, value: &Val) -> Vec<u8> {
        let mut out = File::default();
        match value {
            Val::Undefined => out.0.push(1),
            Val::Bool(yes) => out.0.push(if *yes { 3 } else { 4 }),
            Val::Whole(number) => {
                out.whole(*number);
            }
            Val::Float(number) => {
                out.0.push(7);
                out.0.extend(number.to_le_bytes());
            }
            Val::Text(text) => {
                let text = self.text(text);
                out.0.push(10);
                out.unsigned(text);
            }
            Val::Object => out.0.push(Holder::Object as u8),
            Val::Same(place) => {
                out.0.push(15);
                out.unsigned(*place);
            }
        }
        out.0
    }

    pub fn set(&mut self, place: u64, value: Val) {
        if self.values.get(&place) != Some(&value) {
            let bytes = self.bytes(&value);
            self.file.0.push(6);
            self.file.unsigned(place).0.extend(bytes);
            self.values.insert(place, value);
        }
    }

    /// What stands in the list or the object at a place.
    pub fn items(&mut self, place: u64, holder: Holder, items: &[Val]) {
        let before = self.lists.get(&place).cloned();
        if before.is_none() || self.values.contains_key(&place) {
            self.values.remove(&place);
            self.file.0.push(6);
            self.file.unsigned(place).0.push(holder as u8);
        }
        let before = before.unwrap_or_default();
        if before == items {
            return;
        }
        // Items that stay as they were are in no run, as in what a replay writes.
        let mut runs: Vec<(usize, Vec<Vec<u8>>)> = Vec::new();
        for (at, item) in items.iter().enumerate() {
            if before.get(at) == Some(item) {
                continue;
            }
            let bytes = self.bytes(item);
            match runs.last_mut().filter(|run| run.0 + run.1.len() == at) {
                Some(run) => run.1.push(bytes),
                None => runs.push((at, vec![bytes])),
            }
        }
        self.file.0.push(7);
        self.file.unsigned(place).unsigned(items.len() as u64);
        self.file.unsigned(runs.len() as u64);
        let mut end = 0;
        for (from, run) in runs {
            self.file
                .unsigned((from - end) as u64)
                .unsigned(run.len() as u64);
            self.file.0.push(0);
            self.file.0.extend(run.concat());
            end = from + run.len();
        }
        self.lists.insert(place, items.to_vec());
    }

    /// Writes one item far behind the others: the list says that it is so long.
    pub fn far_item(&mut self, place: u64, at: u64, value: &Val) {
        let bytes = self.bytes(value);
        self.file.0.push(7);
        self.file.unsigned(place).unsigned(at + 1).unsigned(1);
        self.file.unsigned(at).unsigned(1).0.push(0);
        self.file.0.extend(bytes);
    }

    pub fn end(mut self) -> File {
        self.file.end(self.steps);
        self.file
    }
}

/// Numbers that are the same every time.
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        let mut one = Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        (0..20).for_each(|_| {
            one.below(2);
        });
        one
    }

    pub fn below(&mut self, most: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % most
    }
}

/// An instruction: the operation, and three numbers.
pub type Code = [i64; 4];

/// `r[a] = b`, `if r[a] < r[b] go to c`, call the program at `c` with `r[b]` and put
/// what it gives in `r[a]`, give `r[a]` back, and the end.
pub const LOAD: i64 = 0;
pub const LESS: i64 = 6;
/// Goes to `c` when what a test makes of `r[b]` is not 0.
pub const LEAP: i64 = 96;
pub const CALL: i64 = 97;
pub const GIVE: i64 = 98;
pub const END: i64 = 99;
/// `r[a] = r[b] op r[c]`.
pub const ADD: i64 = 10;
pub const XOR: i64 = 11;
pub const MULTIPLY: i64 = 12;

/// A step as it was: which program, the instruction's number, what was in the
/// registers, and how many calls were open.
#[derive(Clone, Debug)]
pub struct Step {
    pub program: usize,
    pub at: usize,
    pub registers: Vec<Val>,
    pub depth: usize,
}

/// Gives what an operation makes: of its number, how often it ran, and two values.
pub type Other<'a> = dyn FnMut(i64, u64, &Val, &Val) -> Val + 'a;

/// A register machine in JavaScript, `run(code)`, with `code`, `pc`, `regs` and `op`.
pub struct Guest<'a> {
    pub registers: usize,
    pub holder: Holder,
    /// Whether `op` is a variable, which still has the instruction before.
    pub names_operation: bool,
    /// Calls put `regs` into `frames` and do not run the interpreter again.
    pub frames: bool,
    /// The operations from 13 on.
    pub other: Box<Other<'a>>,
}

pub fn no_other(_: i64, _: u64, _: &Val, _: &Val) -> Val {
    unreachable!("this guest has no other operations")
}

impl Guest<'_> {
    /// Runs one program after the other. Cells: 0 is `code`, 1 `pc`, 2 `regs`, 3 `op`.
    pub fn run(mut self, programs: &[&[Code]]) -> (File, Vec<Step>) {
        struct Frame {
            next: usize,
            registers: Vec<Val>,
            to: i64,
        }
        let mut record = Recorder::new();
        let places = ["code", "pc", "regs"].map(|name| record.name(None, name));
        let [code_place, position, registers_place] = places;
        let op_place = self.names_operation.then(|| record.name(None, "op"));
        let frames_place = self.frames.then(|| record.name(None, "frames"));
        let mut runs: HashMap<i64, u64> = HashMap::new();
        let mut steps = Vec::new();
        for (program, code) in programs.iter().enumerate() {
            let flat: Vec<Val> = code.iter().flatten().map(|one| Val::Whole(*one)).collect();
            let mut registers = vec![Val::Whole(0); self.registers];
            let (mut at, mut last) = (0usize, Val::Undefined);
            let mut frames: Vec<Frame> = Vec::new();
            loop {
                record.step(if self.frames { 0 } else { frames.len() as u64 });
                record.items(code_place, Holder::List, &flat);
                record.set(position, Val::Whole(4 * at as i64));
                record.items(registers_place, self.holder, &registers);
                if let Some(op) = op_place {
                    record.set(op, last.clone());
                }
                if let Some(place) = frames_place {
                    let all = vec![Val::Object; frames.len()];
                    record.items(place, Holder::List, &all);
                    for (nth, frame) in frames.iter().enumerate() {
                        let one = record.place(Some(place), 1, nth as u64);
                        let saved = record.name(Some(one), "regs");
                        record.items(saved, self.holder, &frame.registers);
                    }
                }
                steps.push(Step {
                    program,
                    at,
                    registers: registers.clone(),
                    depth: frames.len(),
                });
                let [op, a, b, c] = code[at];
                let run = runs.entry(op).or_default();
                *run += 1;
                last = Val::Whole(op);
                at += 1;
                let held = |at: i64| registers.get(at as usize).cloned();
                let (left, right) = (held(b), held(c));
                let two = || {
                    let known = left.as_ref().zip(right.as_ref());
                    known.expect("an operation names two registers")
                };
                let value = match op {
                    LOAD => Val::Whole(b),
                    ADD => Val::number(two().0.float() + two().1.float()),
                    XOR => Val::Whole((two().0.int() ^ two().1.int()).into()),
                    MULTIPLY => Val::Whole(two().0.int().wrapping_mul(two().1.int()).into()),
                    LESS => {
                        if registers[a as usize].float() < registers[b as usize].float() {
                            at = c as usize;
                        }
                        continue;
                    }
                    LEAP => {
                        let held = &registers[b as usize];
                        if (self.other)(op, *run, held, held).int() != 0 {
                            at = c as usize;
                        }
                        continue;
                    }
                    CALL => {
                        let mut new = vec![Val::Whole(0); self.registers];
                        new[0] = registers[b as usize].clone();
                        let registers = std::mem::replace(&mut registers, new);
                        frames.push(Frame {
                            next: at,
                            registers,
                            to: a,
                        });
                        at = c as usize;
                        continue;
                    }
                    GIVE => {
                        let value = registers[a as usize].clone();
                        let frame = frames.pop().expect("a call is open");
                        (at, registers) = (frame.next, frame.registers);
                        registers[frame.to as usize] = value;
                        continue;
                    }
                    END => break,
                    _ => (self.other)(op, *run, two().0, two().1),
                };
                registers[a as usize] = value;
            }
        }
        (record.end(), steps)
    }
}

/// Runs of such a guest that take turns in one place, as threads of a guest do or as
/// the copies of a script that is loaded twice: `every` gives the steps of a turn.
/// `runs` are what [`Guest::run`] gave for one program each. With `ahead` the
/// dispatcher has taken the whole instruction into variables before it chooses, and
/// counts how long the turn goes on.
pub fn in_turns(
    programs: &[&[Code]],
    runs: &[Vec<Step>],
    ahead: bool,
    mut every: impl FnMut() -> usize,
) -> (File, Vec<Step>) {
    let mut record = Recorder::new();
    let [code, position, registers] = ["code", "pc", "regs"].map(|name| record.name(None, name));
    let mut left: Vec<_> = runs.iter().map(|run| run.iter()).collect();
    let mut steps = Vec::new();
    while left.iter().any(|run| run.len() > 0) {
        for (program, run) in left.iter_mut().enumerate() {
            let turn = every();
            for (nth, step) in run.take(turn).enumerate() {
                let flat = programs[program].iter().flatten();
                let flat: Vec<Val> = flat.map(|one| Val::Whole(*one)).collect();
                record.step(0);
                record.items(code, Holder::List, &flat);
                let next = step.at + usize::from(ahead);
                record.set(position, Val::Whole(4 * next as i64));
                record.items(registers, Holder::List, &step.registers);
                if ahead {
                    let parts = programs[program][step.at];
                    for (name, part) in ["op", "a", "b", "c"].iter().zip(parts) {
                        let place = record.name(None, name);
                        record.set(place, Val::Whole(part));
                    }
                    let left = record.name(None, "left");
                    record.set(left, Val::Whole((turn - nth) as i64));
                }
                steps.push(Step {
                    program,
                    ..step.clone()
                });
            }
        }
    }
    (record.end(), steps)
}

/// A loop of `body` operations out of so many, on random registers, with jumps in it.
/// The last three registers count its `rounds`. A test can put more behind the loop,
/// before the end.
pub fn random_program(
    random: &mut Random,
    (body, rounds): (usize, i64),
    operations: u64,
    registers: i64,
) -> Vec<Code> {
    let mut any = |most: i64| random.below(most as u64) as i64;
    let mut code: Vec<Code> = (0..registers).map(|at| [LOAD, at, any(200), 0]).collect();
    let [one, most, at] = [registers - 3, registers - 2, registers - 1];
    code.extend([[LOAD, at, 0, 0], [LOAD, most, rounds, 0], [LOAD, one, 1, 0]]);
    let top = code.len() as i64;
    for _ in 0..body {
        let mut work = || {
            let op = ADD + any(operations as i64);
            [op, any(registers - 3), any(registers), any(registers)]
        };
        let (first, second) = (work(), work());
        code.push(first);
        if any(6) == 0 {
            code.push([LESS, any(registers), any(registers), code.len() as i64 + 2]);
            code.push(second);
        }
    }
    code.extend([[ADD, at, at, one], [LESS, at, most, top]]);
    code
}

/// What an operation from 13 to 17 gives, as machines have them, and the others turn
/// the bits.
pub fn plain(op: i64, _: u64, left: &Val, right: &Val) -> Val {
    let (left, right) = (left.int(), right.int());
    Val::Whole(i64::from(match op {
        13 => left.wrapping_sub(right),
        14 => left & right,
        15 => left | right,
        16 => left.wrapping_shl(right as u32 & 31),
        17 => (left as u32).wrapping_shr(right as u32 & 31) as i32,
        _ => left.rotate_left(op as u32),
    }))
}

/// A register machine in WebAssembly like `register_machine`, with 16 registers and a
/// program of the test's. The operation is what its dispatcher picks by: 0 loads, 1
/// adds, 2 is XOR, 3 multiplies, 4 jumps when less, 99 ends, and `other` says what
/// any other gives.
pub fn wasm_guest(
    program: &[[u8; 4]],
    other: &mut dyn FnMut(u8, i32, i32) -> i32,
) -> (File, Vec<usize>) {
    const PROGRAM: u64 = 1024;
    let mut file = File::new();
    file.site(0, true)
        .place(None, 0, LOCAL, 0)
        .place(None, 0, MEMORY, 0);
    let (mut registers, mut at) = ([0i32; 16], 0usize);
    let (mut steps, mut wrote) = (Vec::new(), None::<usize>);
    loop {
        let [op, a, b, c] = program[at];
        file.step(0, Some(op.into()))
            .set(0, PROGRAM as i64 + 4 * at as i64);
        if steps.is_empty() {
            let mut memory = program.as_flattened().to_vec();
            memory.resize((REGISTERS - PROGRAM) as usize + 64, 0);
            file.memory(1, 65536, PROGRAM, &memory);
        } else if let Some(register) = wrote.take() {
            let place = REGISTERS + 4 * register as u64;
            file.memory(1, 65536, place, &registers[register].to_le_bytes());
        }
        steps.push(at);
        at += 1;
        let a = usize::from(a);
        let (left, right) = (
            registers[usize::from(b & 15)],
            registers[usize::from(c & 15)],
        );
        let value = match op {
            0 => b.into(),
            1 => left.wrapping_add(right),
            2 => left ^ right,
            3 => left.wrapping_mul(right),
            4 => {
                if registers[a] < left {
                    at = c.into();
                }
                continue;
            }
            99 => {
                file.end(steps.len() as u64);
                return (file, steps);
            }
            _ => other(op, left, right),
        };
        wrote = (value != registers[a]).then_some(a);
        registers[a] = value;
    }
}

/// Some JSON to read.
pub fn json_text() -> String {
    let mut random = Random::new(9);
    let rows: Vec<serde_json::Value> = (0..24)
        .map(|_| {
            let mut any = |most| random.below(most);
            let list: Vec<u64> = (0..1 + any(5)).map(|_| any(10_000)).collect();
            json!({"name": "abcdefghij"[..1 + any(9) as usize], "at": any(500), "list": list})
        })
        .collect();
    json!(rows).to_string()
}

/// A reader of JSON: it walks through a text and chooses by the letter it is at, takes
/// numbers and names whole, and has a stack of the brackets.
pub fn json_reader(mut record: Recorder, text: &str, times: usize) -> File {
    let [place, i, stack_place, out_place, letter] =
        ["text", "i", "stack", "out", "ch"].map(|name| record.name(None, name));
    let mut last = Val::Undefined;
    let bytes = text.as_bytes();
    for _ in 0..times {
        let (mut at, mut stack, mut out) = (0, Vec::new(), Vec::new());
        while at < bytes.len() {
            record.step(0);
            record.set(place, Val::Text(text.into()));
            record.set(i, Val::Whole(at as i64));
            record.items(stack_place, Holder::List, &stack);
            record.items(out_place, Holder::List, &out);
            record.set(letter, last);
            last = Val::Whole(bytes[at].into());
            let rest = &bytes[at..];
            at += match bytes[at] {
                b'[' | b'{' => {
                    stack.push(Val::Whole(bytes[at].into()));
                    1
                }
                b']' | b'}' => {
                    stack.pop();
                    1
                }
                b'"' => {
                    let long = rest[1..].iter().position(|one| *one == b'"').unwrap();
                    out.push(Val::Text(text[at + 1..at + 1 + long].into()));
                    long + 2
                }
                b'0'..=b'9' => {
                    let long = rest.iter().position(|one| !one.is_ascii_digit()).unwrap();
                    out.push(Val::Whole(text[at..at + long].parse().unwrap()));
                    long
                }
                _ => 1,
            };
        }
    }
    record.end()
}
