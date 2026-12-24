//! Guests compiled to WebAssembly of the shapes that machines come in: what their
//! registers are, and which way their stack grows. Each says what every step did.
#![allow(dead_code)]
use super::{
    guests::{File, LOCAL, MEMORY},
    known::Random,
    shapes::Truth,
};

const SIZE: usize = 65536;
/// Where the program stands, and the registers or the variables behind it.
pub const PROGRAM: usize = 1024;
pub const SLOTS: usize = 4096;
/// Where the interpreter keeps numbers of its own.
const OWN: usize = 512;
/// The other end of the stack.
pub const STACK: usize = 8192;

/// Is told all locals and the memory at each step, and writes what changed.
pub struct Run {
    file: File,
    memory: Vec<u8>,
    before: Vec<u8>,
    locals: Vec<Option<i64>>,
    steps: u64,
}

impl Run {
    pub fn new(locals: usize, program: &[u8]) -> Self {
        let mut file = File::new();
        file.site(0, true);
        for local in 0..locals {
            file.place(None, 0, LOCAL, local as u64);
        }
        file.place(None, 0, MEMORY, 0);
        let mut memory = vec![0; SIZE];
        memory[PROGRAM..PROGRAM + program.len()].copy_from_slice(program);
        Self {
            file,
            memory,
            before: Vec::new(),
            locals: vec![None; locals],
            steps: 0,
        }
    }

    pub fn put(&mut self, at: usize, bytes: &[u8]) {
        self.memory[at..at + bytes.len()].copy_from_slice(bytes);
    }

    pub fn step(&mut self, op: u8, locals: &[i64]) {
        self.file.step(0, Some(op.into()));
        for (nth, value) in locals.iter().enumerate() {
            if self.locals[nth].replace(*value) != Some(*value) {
                self.file.set(nth as u64, *value);
            }
        }
        let place = locals.len() as u64;
        if self.before.is_empty() {
            let end = self.memory.iter().rposition(|byte| *byte != 0).unwrap() + 1;
            self.file.memory(place, SIZE as u64, 0, &self.memory[..end]);
        } else {
            let mut at = 0;
            let is_new = |at: &usize| self.memory[*at] != self.before[*at];
            while let Some(from) = (at..SIZE).find(is_new) {
                let to = (from..SIZE).find(|at| !is_new(at)).unwrap_or(SIZE);
                self.file
                    .memory(place, SIZE as u64, from as u64, &self.memory[from..to]);
                at = to;
            }
        }
        self.before.clone_from(&self.memory);
        self.steps += 1;
    }

    pub fn end(mut self) -> File {
        self.file.end(self.steps);
        self.file
    }
}

/// What the registers of a machine are.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Registers {
    /// Numbers of 32 bits in the memory.
    Narrow,
    /// Of 64, and whether the program starts from large ones.
    Wide { large: bool },
    /// Locals of the function that runs the program, behind the position.
    Locals,
}

/// A register machine with instructions of four bytes, whose jump compares numbers with
/// their sign. Gives what was in the registers before each step as well.
pub fn register_machine(kind: Registers, seed: u64) -> (File, Vec<Truth>, Vec<[i64; 8]>) {
    let is_wide = matches!(kind, Registers::Wide { .. });
    let is_large = kind == Registers::Wide { large: true };
    let mut random = Random::new(seed);
    let mut any = |most: u64| random.below(most) as u8;
    let mut code: Vec<[u8; 4]> = (0..8).map(|at| [1, at, 3 + any(60), 0]).collect();
    code.extend([[1, 7, 25, 0], [1, 6, 1, 0]]);
    let top = code.len() as u8;
    for nth in 0..16 {
        // The counter now and then, as the registers would all come to 0 without it.
        let from = any(6);
        let other = if nth % 4 == 1 {
            7
        } else {
            (from + 1 + any(5)) % 6
        };
        code.push([2 + any(5), any(6), from, other]);
        if any(5) == 0 {
            code.push([7, any(6), any(6), code.len() as u8 + 2]);
            code.push([2, any(6), any(6), any(6)]);
        }
    }
    code.extend([[4, 7, 7, 6], [8, 7, top, 0], [9, 0, 0, 0]]);
    let locals = if kind == Registers::Locals { 9 } else { 1 };
    let mut run = Run::new(locals, code.as_flattened());
    let mut registers = [0i64; 8];
    if is_large {
        registers = std::array::from_fn(|at| (at as i64 + 1) * 0x1234_5678_9abc);
    }
    let (mut at, mut steps, mut all) = (0usize, Vec::new(), Vec::new());
    loop {
        let [op, a, b, c] = code[at];
        let here = (PROGRAM + 4 * at) as i64;
        all.push(registers);
        for (nth, value) in registers.iter().enumerate() {
            match kind {
                Registers::Narrow => run.put(SLOTS + 4 * nth, &(*value as i32).to_le_bytes()),
                Registers::Wide { .. } => run.put(SLOTS + 8 * nth, &value.to_le_bytes()),
                Registers::Locals => {}
            }
        }
        match kind {
            Registers::Locals => run.step(op, &[&[here], &registers[..]].concat()),
            _ => run.step(op, &[here]),
        }
        at += 1;
        let name = |register: u8| format!("registers[{register}]");
        let (to, left, right) = (name(a), name(b), name(c));
        let held = |register: u8| registers[usize::from(register) % 8];
        let (x, y) = (held(b), held(c));
        let two = |operator: &str| {
            vec![
                format!("{to} = {left} {operator} {right}"),
                format!("{to} = {right} {operator} {left}"),
            ]
        };
        let goes = |to: u8| PROGRAM + 4 * usize::from(to);
        let (value, words) = match op {
            1 => {
                let wide = i64::from(b) * 0x1_0000_0001;
                let value = if is_large { wide } else { b.into() };
                (value, vec![format!("{to} = {value}")])
            }
            2 => (x.wrapping_add(y), two("+")),
            3 => (x ^ y, two("^")),
            4 => (x.wrapping_sub(y), two("-")[..1].to_vec()),
            5 => (x.wrapping_mul(y), two("*")),
            6 => (x, vec![format!("{to} = {left}")]),
            7 | 8 => {
                let (jumps, when) = match op {
                    7 => (
                        held(a) < held(b),
                        vec![format!("{to} < {left}"), format!("{left} > {to}")],
                    ),
                    _ => (held(a) != 0, vec![to.clone(), format!("{to} > 0")]),
                };
                let goes = goes(if op == 7 { c } else { b });
                if jumps {
                    at = (goes - PROGRAM) / 4;
                }
                let words = when.iter().map(|when| format!("go to {goes} if {when}"));
                steps.push(Truth {
                    at: here,
                    op: op.into(),
                    words: words.collect(),
                });
                continue;
            }
            _ => {
                steps.push(Truth {
                    at: here,
                    op: op.into(),
                    words: Vec::new(),
                });
                return (run.end(), steps, all);
            }
        };
        registers[usize::from(a)] = if is_wide {
            value
        } else {
            (value as i32).into()
        };
        steps.push(Truth {
            at: here,
            op: op.into(),
            words,
        });
    }
}

/// Which way the stack of a machine grows, and where its position and the pointer of the
/// stack are kept.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pile {
    Up,
    Down,
    /// Up, and both are in the memory, where they are written more often than anything.
    Kept,
    /// Up, with a program that is decrypted a byte at a time and shows nowhere. The
    /// handlers leave in the memory what they took off the stack and what stood behind
    /// their operation.
    Sealed,
}

/// A stack machine whose operations are bytes, with four bytes behind the one that
/// pushes a number, and its variables at a fixed address. Works out `flat` statements of
/// two values and a few more, and `deep` ones that have up to six on the stack.
pub fn stack_machine(pile: Pile, (flat, deep): (usize, usize), seed: u64) -> (File, Vec<Truth>) {
    let is_down = pile == Pile::Down;
    let is_sealed = pile == Pile::Sealed;
    let mut random = Random::new(seed);
    let mut any = |most: u64| random.below(most);
    let mut code: Vec<u8> = Vec::new();
    let number = |code: &mut Vec<u8>, value: u64| {
        code.push(1);
        code.extend((value as i32).to_le_bytes());
    };
    for variable in 0..6 {
        number(&mut code, any(5000) + 3);
        code.extend([3, variable]);
    }
    if is_sealed {
        // It had this value before, so that nothing shows of it.
        number(&mut code, 0);
        code.extend([3, 6]);
    }
    number(&mut code, 25);
    code.extend([3, 7]);
    let top = code.len();
    for _ in 0..deep {
        let values = 1 + any(5);
        (0..values).for_each(|_| code.extend([2, any(6) as u8]));
        (0..values).for_each(|_| code.extend([2, any(6) as u8, 4 + any(4) as u8]));
        (1..values).for_each(|_| code.push(4 + any(4) as u8));
        code.extend([3, any(6) as u8]);
    }
    for _ in 0..flat {
        code.extend([2, any(6) as u8]);
        match any(3) {
            0 => number(&mut code, any(9000)),
            _ => code.extend([2, any(6) as u8]),
        }
        for _ in 0..any(3) {
            code.extend([2, any(6) as u8, 4 + any(4) as u8]);
        }
        if is_sealed {
            code.push(10 + any(2) as u8);
            code.extend((any(9000) as i32 + 1).to_le_bytes());
        }
        code.extend([4 + any(4) as u8, 3, any(6) as u8]);
    }
    code.extend([2, 7]);
    number(&mut code, 1);
    code.extend([5, 3, 7, 2, 7, 8]);
    code.extend((top as u16).to_le_bytes());
    code.push(9);

    let is_kept = pile == Pile::Kept;
    let key = |at: usize| if is_sealed { (at * 37 + 91) as u8 } else { 0 };
    let shown: Vec<u8> = (0..).zip(&code).map(|(at, one)| one ^ key(at)).collect();
    let mut run = Run::new(if is_kept { 1 } else { 2 }, &shown);
    let slot = |nth: usize| {
        if is_down {
            STACK - 4 * (nth + 1)
        } else {
            STACK + 4 * nth
        }
    };
    let (mut at, mut stack, mut variables) = (0usize, Vec::<i32>::new(), [0i32; 8]);
    let mut steps = Vec::new();
    loop {
        let (here, op) = ((PROGRAM + at) as i64, code[at]);
        for (nth, value) in stack.iter().enumerate() {
            run.put(slot(nth), &value.to_le_bytes());
        }
        for (nth, value) in variables.iter().enumerate() {
            run.put(SLOTS + 4 * nth, &value.to_le_bytes());
        }
        let filled = 4 * stack.len() as i64;
        let pointer = STACK as i64 + if is_down { -filled } else { filled };
        if is_kept {
            run.put(OWN, &(here as i32).to_le_bytes());
            run.put(OWN + 4, &(pointer as i32).to_le_bytes());
            run.step(op, &[OWN as i64]);
        } else {
            run.step(op, &[here, pointer]);
        }
        let operand = || code[at + 1];
        let whole = || i32::from_le_bytes(code[at + 1..at + 5].try_into().unwrap());
        let mut leave = |nth: usize, value: i32| {
            if is_sealed {
                run.put(OWN + 16 + 4 * nth, &value.to_le_bytes());
            }
        };
        let mut two = |operator: &str, of: fn(i32, i32) -> i32| {
            let (b, a) = (stack.pop().unwrap(), stack.pop().unwrap());
            leave(0, b);
            stack.push(of(a, b));
            let mut words = vec![format!("top = next {operator} top")];
            if operator != "-" {
                words.push(format!("top = top {operator} next"));
            }
            (1, words)
        };
        let (long, words) = match op {
            1 => {
                let value = whole();
                stack.push(value);
                (5, vec![format!("top = {value}")])
            }
            2 => {
                let variable = operand();
                stack.push(variables[usize::from(variable)]);
                let words = ["registers", "variables"];
                let words = words.map(|name| format!("top = {name}[{variable}]"));
                (2, words.to_vec())
            }
            3 => {
                let variable = operand();
                let value = stack.pop().unwrap();
                variables[usize::from(variable)] = value;
                leave(1, value);
                let words = ["registers", "variables"];
                let words = words.map(|name| format!("{name}[{variable}] = top"));
                (2, words.to_vec())
            }
            4 => two("+", i32::wrapping_add),
            5 => two("-", i32::wrapping_sub),
            6 => two("^", |a, b| a ^ b),
            7 => two("*", i32::wrapping_mul),
            10 | 11 => {
                let (number, value) = (whole(), stack.pop().unwrap());
                let (operator, value) = match op {
                    10 => ("^", value ^ number),
                    _ => ("+", value.wrapping_add(number)),
                };
                stack.push(value);
                leave(0, number);
                (5, vec![format!("top = top {operator} {number}")])
            }
            8 => {
                let to = usize::from(u16::from_le_bytes([code[at + 1], code[at + 2]]));
                let words =
                    ["top", "top > 0"].map(|when| format!("go to {} if {when}", PROGRAM + to));
                let jumps = stack.pop() != Some(0);
                (
                    if jumps { to as i64 - at as i64 } else { 3 },
                    words.to_vec(),
                )
            }
            _ => (0, Vec::new()),
        };
        steps.push(Truth {
            at: here,
            op: op.into(),
            words,
        });
        if op == 9 {
            return (run.end(), steps);
        }
        at = at.checked_add_signed(long as isize).expect("inside");
    }
}
