//! Guests in JavaScript of the shapes that machines come in: how they keep their
//! registers, their stack, their operations and their program. Each says itself what
//! every step did, to compare what is said of it with what is true.
#![allow(dead_code)]
use super::{
    guests::File,
    known::{Code, Holder, Random, Recorder, Val},
};

/// What a step truly did: the place, the operation, and every wording of it that is
/// right. There is none for what no rule can say.
#[derive(Clone, Debug)]
pub struct Truth {
    pub at: i64,
    pub op: i64,
    pub words: Vec<String>,
}

/// No machine: lists that never change and numbers that go over them in ways nothing
/// explains, so that any number may be the position and any list its program.
pub fn many_lists((lists, items): (u64, u64), movers: u64, steps: u64) -> File {
    let mut record = Recorder::new();
    let named = |record: &mut Recorder, letter: &str, count: u64| -> Vec<u64> {
        let name = |at| record.name(None, &format!("{letter}{at}"));
        (0..count).map(name).collect()
    };
    let list_places = named(&mut record, "list", lists);
    let mover_places = named(&mut record, "at", movers);
    for t in 0..steps {
        record.step(0);
        for (nth, place) in (0..).zip(&list_places) {
            if t == 0 {
                let item = |at: u64| Val::Whole(((at * 7919 + nth * 31) % 97) as i64);
                record.items(
                    *place,
                    Holder::List,
                    &(0..items).map(item).collect::<Vec<_>>(),
                );
            }
        }
        for (nth, place) in (0..).zip(&mover_places) {
            let at = (t * (2 * nth + 3) + t / 7 * (nth + 1)) % items;
            record.set(*place, Val::Whole(at as i64));
        }
    }
    record.end()
}

/// How a register machine differs from the plain one, which has `code`, `pc` and `regs`
/// and four numbers for each instruction.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shape {
    Plain,
    /// The registers are properties of `regs`, each with a name of its own.
    Named,
    /// A variable holds where the position was.
    LastPosition,
    /// It never jumps.
    Line,
    /// One number holds a whole instruction, with the operation in its highest byte or in
    /// its lowest. The highest bit of such a number can be a sign.
    Packed {
        high: bool,
        signed: bool,
    },
    /// Each instruction is decrypted where it stands before it runs the first time.
    Opened,
    /// Or each time, and put back behind that.
    PutBack,
    /// The program stays as it is, and the operation is made of it and a key that goes
    /// along with the position.
    Rolling,
    /// Some instructions change a variable beside the register they name.
    TwoVariables,
    /// One compares, and the next jumps by what came out.
    Flag,
    /// A list whose values are taken off its front.
    Queue,
    /// One takes two values off a stack and uses one of them.
    PopTwo,
    /// The memory starts as a copy of the program.
    Copied,
    /// Data that stands in the program is written, after all steps that are looked at.
    LateWrite,
    /// One of them only ever multiplies by 1.
    ByOne,
}

const SET: i64 = 1;
const ADD: i64 = 2;
const SUBTRACT: i64 = 3;
const XOR: i64 = 4;
const MULTIPLY: i64 = 5;
const LESS: i64 = 6;
const ADD_BOTH: i64 = 7;
const COMPARE: i64 = 8;
const NEGATIVE: i64 = 9;
const PUT: i64 = 10;
const TAKE: i64 = 11;
const PUSH: i64 = 12;
const POP_TWO: i64 = 13;
const STORE: i64 = 14;
const LOAD: i64 = 15;
const WRITE: i64 = 16;
const END: i64 = 17;

const REGISTERS: i64 = 12;
const NAMES: [&str; REGISTERS as usize] = [
    "eax", "ebx", "ecx", "edx", "esi", "edi", "ebp", "r8", "r9", "r10", "r11", "r12",
];

/// Constants, and a loop around work on random registers with what the shape is about in
/// its middle. The last three registers count the rounds, and of them the work reads the
/// one that changes: a product with one that is always 1 looks like a copy.
fn program(shape: Shape, random: &mut Random) -> Vec<Code> {
    let mut any = |most: u64| random.below(most) as i64;
    let mut code: Vec<Code> = (0..REGISTERS)
        .map(|at| [SET, at, any(120) + 1, 0])
        .collect();
    let (rounds, around) = match shape {
        Shape::LateWrite => (250, 8),
        // So long that what is put back far behind the jump is no short write.
        Shape::PutBack => (12, 40),
        _ => (30, 8),
    };
    code.extend([[SET, 11, 0, 0], [SET, 10, rounds, 0], [SET, 9, 1, 0]]);
    let top = code.len() as i64;
    let mut work = |count: usize| -> Vec<Code> {
        // Every other shape has products all over its program.
        let kinds = if shape == Shape::ByOne { 3 } else { 4 };
        let mut one = || {
            [
                ADD + any(kinds),
                any(9),
                any(9),
                [any(9), 11][any(2) as usize],
            ]
        };
        (0..count).map(|_| one()).collect()
    };
    if shape == Shape::Line {
        code.extend(work(280));
        code.push([END, 0, 0, 0]);
        return code;
    }
    code.extend(work(around));
    let next = code.len() as i64;
    code.extend(match shape {
        Shape::TwoVariables => vec![[ADD_BOTH, 1, 2, 11], [ADD_BOTH, 3, 1, 2]],
        Shape::Flag => vec![
            [COMPARE, 1, 2, 0],
            [NEGATIVE, 0, 0, next + 3],
            [ADD, 3, 4, 5],
            [COMPARE, 3, 1, 0],
            [NEGATIVE, 0, 0, next + 6],
            [SUBTRACT, 2, 1, 11],
        ],
        Shape::Queue => vec![
            [PUT, 1, 0, 0],
            [PUT, 2, 0, 0],
            [ADD, 2, 11, 3],
            [TAKE, 4, 0, 0],
            [TAKE, 5, 0, 0],
        ],
        Shape::PopTwo => vec![
            [PUSH, 1, 0, 0],
            [PUSH, 2, 0, 0],
            [POP_TWO, 4, 0, 0],
            [PUSH, 3, 0, 0],
            [PUSH, 11, 0, 0],
            [POP_TWO, 5, 0, 0],
        ],
        Shape::Copied => vec![
            [ADD, 1, 11, 2],
            [STORE, 1, 3, 0],
            [LOAD, 4, 1, 0],
            [XOR, 2, 4, 3],
            [STORE, 4, 2, 0],
        ],
        Shape::LateWrite => vec![[WRITE, 11, 0, 0]],
        Shape::ByOne => vec![[ADD, 6, 11, 5], [MULTIPLY, 2, 9, 6]],
        _ => Vec::new(),
    });
    code.extend(work(around));
    code.extend([[ADD, 11, 11, 9], [LESS, 11, 10, top], [END, 0, 0, 0]]);
    code
}

/// Both ways to write a sum, and the same made a number of 32 bits.
fn both(to: &str, left: &str, operator: &str, right: &str) -> Vec<String> {
    let one = |left: &str, right: &str| {
        let made = format!("{left} {operator} {right}");
        [format!("{to} = {made}"), format!("{to} = ({made}) | 0")]
    };
    let mut out = one(left, right).to_vec();
    if operator != "-" {
        out.extend(one(right, left));
    }
    out
}

fn product(to: &str, left: &str, right: &str) -> Vec<String> {
    vec![
        format!("{to} = Math.imul({left}, {right})"),
        format!("{to} = Math.imul({right}, {left})"),
        format!("{to} = {left} * {right}"),
        format!("{to} = {right} * {left}"),
    ]
}

fn wholes(numbers: &[i64]) -> Vec<Val> {
    numbers.iter().map(|one| Val::Whole(*one)).collect()
}

/// A register machine of a shape, with a program that `seed` makes.
pub fn register_machine(shape: Shape, seed: u64) -> (File, Vec<Truth>) {
    let code = program(shape, &mut Random::new(seed));
    let is_packed = matches!(shape, Shape::Packed { .. });
    let key = |at: usize| (at as i64 * 73 + 41) & 255;
    let plain: Vec<i64> = match shape {
        Shape::Packed { high, signed } => {
            let pack = |[op, a, b, c]: &Code| {
                let op = if signed { op | 0x80 } else { *op };
                let one = if high {
                    op << 24 | a << 16 | b << 8 | c
                } else {
                    op | a << 8 | b << 16 | c << 24
                };
                if signed { i64::from(one as i32) } else { one }
            };
            code.iter().map(pack).collect()
        }
        Shape::LateWrite => {
            let mut all = code.as_flattened().to_vec();
            all.extend([0; 4]);
            all
        }
        _ => code.as_flattened().to_vec(),
    };
    let hidden: Vec<i64> = (0..).zip(&plain).map(|(at, one)| one ^ key(at)).collect();
    let is_hidden = matches!(shape, Shape::Opened | Shape::PutBack | Shape::Rolling);
    let mut live = if is_hidden { &hidden } else { &plain }.clone();

    let mut record = Recorder::new();
    let [code_place, position, registers_place] =
        ["code", "pc", "regs"].map(|name| record.name(None, name));
    let mut registers = [0i64; REGISTERS as usize];
    let mut memory = plain.clone();
    let (mut stack, mut queue) = (Vec::new(), Vec::new());
    let (mut flag, mut second, mut last) = (0, 0, 0);
    let (mut at, mut steps) = (0usize, Vec::new());
    loop {
        let here = 4 * at..4 * at + 4;
        if shape == Shape::PutBack {
            live.clone_from(&hidden);
        }
        if matches!(shape, Shape::Opened | Shape::PutBack) {
            live[here.clone()].copy_from_slice(&plain[here]);
        }
        let shown = if is_packed { at } else { 4 * at } as i64;
        record.step(0);
        record.items(code_place, Holder::List, &wholes(&live));
        record.set(position, Val::Whole(shown));
        if shape == Shape::Named {
            record.set(registers_place, Val::Object);
            for (name, value) in NAMES.iter().zip(registers) {
                let place = record.name(Some(registers_place), name);
                record.set(place, Val::Whole(value));
            }
        } else {
            record.items(registers_place, Holder::List, &wholes(&registers));
        }
        let mut variable = |name: &str, value: i64| {
            let place = record.name(None, name);
            record.set(place, Val::Whole(value));
        };
        match shape {
            Shape::LastPosition => variable("before", last),
            Shape::Rolling => variable("key", key(4 * at)),
            Shape::TwoVariables => variable("second", second),
            Shape::Flag => variable("flag", flag),
            _ => {}
        }
        let mut list = |name: &str, items: &[i64]| {
            let place = record.name(None, name);
            record.items(place, Holder::List, &wholes(items));
        };
        match shape {
            Shape::Queue => list("queue", &queue),
            Shape::PopTwo => list("stack", &stack),
            Shape::Copied => list("memory", &memory),
            _ => {}
        }
        last = shown;

        let [op, a, b, c] = code[at];
        let name = |register: i64| match shape {
            Shape::Named => NAMES[register as usize % NAMES.len()].to_owned(),
            _ => format!("regs[{register}]"),
        };
        let (to, left, right) = (name(a), name(b), name(c));
        let held = |register: i64| registers[(register % REGISTERS) as usize];
        let (x, y) = (held(b), held(c));
        at += 1;
        let place = |at: i64| if is_packed { at } else { 4 * at };
        let inside = |at: i64| at.rem_euclid(plain.len() as i64);
        let mut put = None;
        let words = match op {
            SET => {
                put = Some(b);
                vec![format!("{to} = {b}")]
            }
            ADD => {
                put = Some(x + y);
                both(&to, &left, "+", &right)
            }
            SUBTRACT => {
                put = Some(x - y);
                both(&to, &left, "-", &right)
            }
            XOR => {
                put = Some(x ^ y);
                both(&to, &left, "^", &right)
            }
            MULTIPLY => {
                put = Some((x as i32).wrapping_mul(y as i32).into());
                product(&to, &left, &right)
            }
            ADD_BOTH => {
                put = Some(x + y);
                second = i64::from((second ^ x) as i32);
                let is_all = x == 0;
                is_all
                    .then(|| both(&to, &left, "+", &right))
                    .unwrap_or_default()
            }
            LESS => {
                if held(a) < x {
                    at = c as usize;
                }
                let goes = place(c);
                vec![
                    format!("go to {goes} if {to} < {left}"),
                    format!("go to {goes} if {left} > {to}"),
                ]
            }
            COMPARE => {
                flag = held(a) - x;
                vec![format!("flag = {to} - {left}")]
            }
            NEGATIVE => {
                if flag < 0 {
                    at = c as usize;
                }
                vec![format!("go to {} if flag < 0", place(c))]
            }
            PUT => {
                queue.push(held(a));
                Vec::new()
            }
            TAKE => {
                put = Some(queue.remove(0));
                Vec::new()
            }
            PUSH => {
                stack.push(held(a));
                vec![format!("top = {to}")]
            }
            POP_TWO => {
                put = stack.pop();
                stack.pop();
                Vec::new()
            }
            STORE => {
                let at = inside(held(a));
                memory[at as usize] = x;
                vec![format!("memory[{at}] = {left}")]
            }
            LOAD => {
                let at = inside(x);
                put = Some(memory[at as usize]);
                vec![format!("{to} = memory[{at}]")]
            }
            WRITE => {
                if steps.len() > 4200 {
                    let end = live.len() - 1;
                    live[end] = steps.len() as i64;
                }
                Vec::new()
            }
            _ => Vec::new(),
        };
        if let Some(value) = put {
            registers[a as usize] = i64::from(value as i32);
        }
        let signed = matches!(shape, Shape::Packed { signed: true, .. });
        let op = if signed { op | 0x80 } else { op };
        let (at, is_end) = (shown, op & 0x7f == END);
        steps.push(Truth { at, op, words });
        if is_end {
            return (record.end(), steps);
        }
    }
}

/// How a stack machine keeps its stack.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pile {
    /// `stack.push(x)` and `stack.pop()`.
    Pushed,
    /// `stack[sp++] = x`, in a list that stays as long as it is.
    Up,
    /// `stack[--sp] = x`.
    Down,
}

const ROOM: usize = 32;

/// A stack machine that works out statements of so many values each, in a loop.
/// `more` puts in instructions that push the top again and that swap the two.
pub fn stack_machine(
    pile: Pile,
    (statements, deep): (usize, usize),
    more: bool,
    seed: u64,
) -> (File, Vec<Truth>) {
    const NUMBER: i64 = 1;
    const GET: i64 = 2;
    const KEEP: i64 = 3;
    const SUM: i64 = 4;
    const AGAIN: i64 = 8;
    const SWAP: i64 = 9;
    const JUMP: i64 = 10;
    const STOP: i64 = 11;
    let mut random = Random::new(seed);
    let mut any = |most: u64| random.below(most) as i64;
    let mut code: Vec<i64> = Vec::new();
    for variable in 0..6 {
        code.extend([NUMBER, any(900) + 3, KEEP, variable]);
    }
    code.extend([NUMBER, 25, KEEP, 7]);
    let top = code.len() as i64;
    for _ in 0..statements {
        let values = 2 + any(deep as u64 - 1);
        for nth in 0..values {
            code.extend(match any(4) {
                0 => [NUMBER, any(5000)],
                _ => [GET, any(6)],
            });
            if more && nth == 1 {
                code.extend([AGAIN, KEEP, any(6), SWAP]);
            }
        }
        code.extend((1..values).map(|_| SUM + any(4)));
        code.extend([KEEP, any(6)]);
    }
    code.extend([GET, 7, NUMBER, 1, SUM + 1, KEEP, 7, GET, 7, JUMP, top, STOP]);

    let mut record = Recorder::new();
    let [code_place, position, vars_place, stack_place] =
        ["code", "pc", "vars", "stack"].map(|name| record.name(None, name));
    let slot = |nth: usize| match pile {
        Pile::Down => ROOM - 1 - nth,
        _ => nth,
    };
    let (mut at, mut vars, mut stack) = (0usize, [0i64; 8], Vec::<i64>::new());
    let (mut room, mut steps) = ([0i64; ROOM], Vec::new());
    loop {
        record.step(0);
        record.items(code_place, Holder::List, &wholes(&code));
        record.set(position, Val::Whole(at as i64));
        record.items(vars_place, Holder::List, &wholes(&vars));
        for (nth, value) in stack.iter().enumerate() {
            room[slot(nth)] = *value;
        }
        if pile == Pile::Pushed {
            record.items(stack_place, Holder::List, &wholes(&stack));
        } else {
            record.items(stack_place, Holder::List, &wholes(&room));
            let place = record.name(None, "sp");
            let filled = stack.len() as i64;
            record.set(
                place,
                Val::Whole(match pile {
                    Pile::Down => ROOM as i64 - filled,
                    _ => filled,
                }),
            );
        }
        let (here, op) = (at as i64, code[at]);
        let operand = code.get(at + 1).copied().unwrap_or(0);
        let long = matches!(op, NUMBER | GET | KEEP | JUMP);
        at += if long { 2 } else { 1 };
        let words = match op {
            NUMBER => {
                stack.push(operand);
                vec![format!("top = {operand}")]
            }
            GET => {
                stack.push(vars[operand as usize]);
                vec![format!("top = vars[{operand}]")]
            }
            KEEP => {
                vars[operand as usize] = stack.pop().expect("a value is there");
                vec![format!("vars[{operand}] = top")]
            }
            AGAIN => {
                stack.push(stack[stack.len() - 1]);
                vec![format!("stack[{}] = top", slot(stack.len() - 1))]
            }
            SWAP => {
                let last = stack.len() - 1;
                let is_all = stack[last] == stack[last - 1];
                stack.swap(last, last - 1);
                is_all.then(|| "top = next".into()).into_iter().collect()
            }
            JUMP => {
                if stack.pop() != Some(0) {
                    at = operand as usize;
                }
                let when = ["top", "top > 0", "top !== 0"];
                when.map(|when| format!("go to {operand} if {when}"))
                    .to_vec()
            }
            STOP => Vec::new(),
            _ => {
                let (b, a) = (stack.pop().unwrap(), stack.pop().unwrap());
                let (value, words) = match op - SUM {
                    0 => (a + b, both("top", "next", "+", "top")),
                    1 => (a - b, both("top", "next", "-", "top")),
                    2 => (a ^ b, both("top", "next", "^", "top")),
                    _ => (
                        (a as i32).wrapping_mul(b as i32).into(),
                        product("top", "next", "top"),
                    ),
                };
                stack.push(i64::from(value as i32));
                words
            }
        };
        steps.push(Truth {
            at: here,
            op,
            words,
        });
        if op == STOP {
            return (record.end(), steps);
        }
    }
}
