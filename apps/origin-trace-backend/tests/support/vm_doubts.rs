//! Guests of which something can be told that is not so: an instruction does more than
//! it says, or a second rule fits every run as well. Each says what every step did, and
//! has no wording for a step that no wording of its instruction covers.
#![allow(dead_code)]
use super::{
    guests::File,
    known::{Code, Holder, Random, Recorder, Val},
    shapes::Truth,
    shapes_wasm::{PROGRAM, Run, SLOTS, STACK},
};

/// The operations that all guests in JavaScript have. The others are from [`OWN`] on.
const SET: i64 = 1;
const ADD: i64 = 2;
const SUBTRACT: i64 = 3;
const XOR: i64 = 4;
pub const COPY: i64 = 5;
pub const LESS: i64 = 6;
const END: i64 = 7;
pub const OWN: i64 = 20;

/// Registers, of which the last three count the rounds.
const REGISTERS: usize = 12;
const WORK: u64 = 9;
/// What most guests start with, so that their sums have more than 16 bits now and then.
const LARGE: u64 = 90_000;

/// What a guest in JavaScript has beside its program and its position.
pub struct Held {
    pub registers: Vec<i64>,
    pub lists: Vec<(&'static str, Vec<i64>)>,
    pub numbers: Vec<(&'static str, i64)>,
    /// The instruction that is next.
    pub at: usize,
}

impl Held {
    fn new(lists: &[(&'static str, Vec<i64>)], numbers: &[(&'static str, i64)]) -> Self {
        Self {
            registers: vec![0; REGISTERS],
            lists: lists.to_vec(),
            numbers: numbers.to_vec(),
            at: 0,
        }
    }

    fn list(&mut self, name: &str) -> &mut Vec<i64> {
        let mut lists = self.lists.iter_mut();
        &mut lists.find(|one| one.0 == name).expect("a list").1
    }

    fn number(&mut self, name: &str) -> &mut i64 {
        let mut numbers = self.numbers.iter_mut();
        &mut numbers.find(|one| one.0 == name).expect("a number").1
    }
}

/// Runs a program for at most so many steps. `own` does what an operation of the guest's
/// own does and gives the wordings of it.
fn run(
    code: &[Code],
    mut held: Held,
    most: usize,
    mut own: impl FnMut(&mut Held, Code) -> Vec<String>,
) -> (File, Vec<Truth>) {
    let whole =
        |numbers: &[i64]| -> Vec<Val> { numbers.iter().map(|one| Val::Whole(*one)).collect() };
    let mut record = Recorder::new();
    let mut steps = Vec::new();
    loop {
        let here = 4 * held.at as i64;
        record.step(0);
        let mut list = |name: &str, items: &[i64]| {
            let place = record.name(None, name);
            record.items(place, Holder::List, &whole(items));
        };
        list("code", code.as_flattened());
        list("regs", &held.registers);
        for (name, items) in &held.lists {
            list(name, items);
        }
        for (name, number) in held.numbers.iter().chain([&("pc", here)]) {
            let place = record.name(None, name);
            record.set(place, Val::Whole(*number));
        }
        let [op, a, b, c] = code[held.at];
        held.at += 1;
        let name = |at: i64| format!("regs[{at}]");
        let (to, left, right) = (name(a), name(b), name(c));
        let words = if op >= OWN {
            own(&mut held, [op, a, b, c])
        } else {
            let registers = &mut held.registers;
            let value = |at: i64| registers.get(at as usize).copied().unwrap_or(0);
            let (own, x, y) = (value(a), value(b), value(c));
            let two = |operator: &str| {
                vec![
                    format!("{to} = {left} {operator} {right}"),
                    format!("{to} = {right} {operator} {left}"),
                ]
            };
            let (value, words) = match op {
                SET => (b, vec![format!("{to} = {b}")]),
                ADD => (x + y, two("+")),
                SUBTRACT => (x - y, two("-")[..1].to_vec()),
                XOR => (x ^ y, two("^")),
                COPY => (x, vec![format!("{to} = {left}")]),
                LESS => {
                    if own < x {
                        held.at = c as usize / 4;
                    }
                    let when = [format!("{to} < {left}"), format!("{left} > {to}")];
                    (
                        own,
                        when.map(|when| format!("go to {c} if {when}")).to_vec(),
                    )
                }
                _ => (own, Vec::new()),
            };
            // So that no sum has to be cut.
            registers[a as usize] = value % 100_000_000;
            if value == value % 100_000_000 {
                words
            } else {
                Vec::new()
            }
        };
        steps.push(Truth {
            at: here,
            op,
            words,
        });
        if op == END || steps.len() == most {
            return (record.end(), steps);
        }
    }
}

/// So many instructions on random registers. What they read changes in each round now
/// and then.
fn work(random: &mut Random, count: usize) -> Vec<Code> {
    let mut one = || {
        let mut any = |most: u64| random.below(most) as i64;
        [
            ADD + any(4),
            any(WORK),
            any(WORK),
            [any(WORK), 11][any(2) as usize],
        ]
    };
    (0..count).map(|_| one()).collect()
}

/// Constants, and a loop over `body`.
fn looped(random: &mut Random, (rounds, most): (i64, u64), body: &[Code]) -> Vec<Code> {
    let mut code: Vec<Code> = (0..REGISTERS as i64)
        .map(|at| [SET, at, random.below(most) as i64 + 1, 0])
        .collect();
    code.extend([[SET, 11, 0, 0], [SET, 10, rounds, 0], [SET, 9, 1, 0]]);
    let top = 4 * code.len() as i64;
    code.extend_from_slice(body);
    code.extend([[ADD, 11, 11, 9], [LESS, 11, 10, top], [END, 0, 0, 0]]);
    code
}

/// Registers beside a tape. `PUT` is `tape[p++] = r`, `MOVE` moves the pointer alone.
pub const PUT: i64 = OWN;
pub const MOVE: i64 = OWN + 1;
const WRITE: i64 = OWN + 2;
const READ: i64 = OWN + 3;

pub fn tape(seed: u64) -> (File, Vec<Truth>) {
    let mut random = Random::new(seed);
    let mut body = Vec::new();
    for _ in 0..4 {
        body.extend(work(&mut random, 1));
        body.extend([
            [MOVE, 1, 0, 0],
            [MOVE, 2, 0, 0],
            [WRITE, random.below(WORK) as i64, 0, 0],
        ]);
        body.extend([
            [MOVE, -1, 0, 0],
            [READ, random.below(WORK) as i64, 0, 0],
            [MOVE, -2, 0, 0],
        ]);
    }
    body.push([PUT, random.below(WORK) as i64, 0, 0]);
    body.extend(work(&mut random, 1));
    body.push([MOVE, -1, 0, 0]);
    let code = looped(&mut random, (30, LARGE), &body);
    let first: Vec<i64> = (0..40).map(|at| at * 7919 % 97).collect();
    run(
        &code,
        Held::new(&[("tape", first)], &[("p", 5)]),
        usize::MAX,
        |held, [op, a, ..]| {
            let at = *held.number("p");
            match op {
                MOVE => {
                    *held.number("p") += a;
                    let less = format!("p = p - {}", -a);
                    vec![format!("p = p + {a}"), format!("p = {a} + p"), less]
                }
                READ => {
                    held.registers[a as usize] = held.list("tape")[at as usize];
                    vec![format!("regs[{a}] = tape[{at}]")]
                }
                _ => {
                    held.list("tape")[at as usize] = held.registers[a as usize];
                    *held.number("p") += i64::from(op == PUT);
                    let words = format!("tape[{at}] = regs[{a}]");
                    if op == PUT { Vec::new() } else { vec![words] }
                }
            }
        },
    )
}

/// A list whose values are added at its front, and taken off there or off its end.
pub const ADD_FIRST: i64 = OWN;
pub const TAKE: i64 = OWN + 1;

pub fn front(off_the_end: bool, seed: u64) -> (File, Vec<Truth>) {
    let mut random = Random::new(seed);
    let mut body = work(&mut random, 5);
    for _ in 0..3 {
        let mut any = || random.below(WORK) as i64;
        body.extend([[ADD_FIRST, any(), 0, 0], [ADD_FIRST, any(), 0, 0]]);
        body.extend([[TAKE, any(), 0, 0], [ADD_FIRST, any(), 0, 0]]);
        body.extend([[TAKE, any(), 0, 0], [TAKE, any(), 0, 0]]);
        body.extend(work(&mut random, 2));
    }
    let code = looped(&mut random, (30, LARGE), &body);
    run(
        &code,
        Held::new(&[("line", Vec::new())], &[]),
        usize::MAX,
        |held, [op, a, ..]| {
            let own = held.registers[a as usize];
            let line = held.list("line");
            if op == ADD_FIRST {
                line.insert(0, own);
            } else {
                let one = if off_the_end {
                    line.pop().expect("one")
                } else {
                    line.remove(0)
                };
                held.registers[a as usize] = one;
            }
            Vec::new()
        },
    )
}

/// A stack with a pointer, on which often is pushed what stands there from before.
pub const PUSH: i64 = OWN;
const SUM: i64 = OWN + 1;
const POP: i64 = OWN + 2;

pub fn same_again(seed: u64) -> (File, Vec<Truth>) {
    let mut random = Random::new(seed);
    let mut body = Vec::new();
    for _ in 0..4 {
        let mut any = |from: i64, most: u64| from + random.below(most) as i64;
        let again = any(4, 4);
        for _ in 0..4 {
            body.extend([[PUSH, again, 0, 0], [POP, any(0, 4), 0, 0]]);
        }
        body.extend([
            [PUSH, any(0, 4), 0, 0],
            [PUSH, 8, 0, 0],
            [SUM, 0, 0, 0],
            [POP, any(0, 4), 0, 0],
        ]);
    }
    let code = looped(&mut random, (20, LARGE), &body);
    let held = Held::new(&[("stack", vec![0; 24])], &[("sp", 0)]);
    run(&code, held, usize::MAX, |held, [op, a, ..]| {
        let top = *held.number("sp") as usize;
        let own = held.registers[a as usize];
        let stack = held.list("stack");
        let (grew, words) = match op {
            PUSH => {
                stack[top] = own;
                (1, vec![format!("top = regs[{a}]")])
            }
            POP => {
                let value = stack[top - 1];
                held.registers[a as usize] = value;
                (-1, vec![format!("regs[{a}] = top")])
            }
            _ => {
                stack[top - 2] += stack[top - 1];
                (
                    -1,
                    vec!["top = next + top".into(), "top = top + next".into()],
                )
            }
        };
        *held.number("sp") += grew;
        words
    })
}

/// A stack on which one instruction adds 7 to the top, always above another 7, which it
/// does not take off.
pub const BUMP: i64 = OWN + 1;

pub fn above_the_same(seed: u64) -> (File, Vec<Truth>) {
    let mut random = Random::new(seed);
    let mut body = Vec::new();
    for _ in 0..6 {
        let mut any = || random.below(8) as i64;
        body.extend([[SET, 8, 7, 0], [PUSH, 8, 0, 0], [PUSH, any(), 0, 0]]);
        body.extend([[BUMP, 0, 0, 0], [POP, any(), 0, 0], [POP, 8, 0, 0]]);
        body.extend([[ADD, any(), any(), any()], [XOR, any(), any(), 11]]);
    }
    let code = looped(&mut random, (20, LARGE), &body);
    let held = Held::new(&[("stack", Vec::new())], &[]);
    run(&code, held, usize::MAX, |held, [op, a, ..]| {
        let own = held.registers[a as usize];
        let stack = held.list("stack");
        match op {
            PUSH => {
                stack.push(own);
                vec![format!("top = regs[{a}]")]
            }
            BUMP => {
                *stack.last_mut().expect("a value") += 7;
                vec!["top = top + 7".into()]
            }
            _ => {
                let value = stack.pop().expect("a value");
                held.registers[a as usize] = value;
                vec![format!("regs[{a}] = top")]
            }
        }
    })
}

/// Its copies have a number behind them that nothing uses, and that is more than what
/// they copy: always one of three values.
pub fn idle_number(seed: u64) -> (File, Vec<Truth>) {
    let mut random = Random::new(seed);
    let mut body = work(&mut random, 8);
    for one in &mut body {
        one[0] = one[0].min(XOR);
    }
    for _ in 0..6 {
        let mut any = |most: u64| random.below(most) as i64;
        body.push([COPY, any(6), 6 + any(3), 125 + any(100)]);
    }
    for one in &mut body {
        one[1] %= 6;
    }
    let code = looped(&mut random, (12, 120), &body);
    run(&code, Held::new(&[], &[]), usize::MAX, |_, _| Vec::new())
}

/// Jumps with a condition that is true each time, over some instructions each. Of the
/// program only so many steps are there, in which the loop goes on each time as well.
/// `names` says whether the jumps name what they compare: others look at a register that
/// is always the same.
pub const JUMP: i64 = OWN;

pub fn always_jumps(names: bool, most: usize, seed: u64) -> (File, Vec<Truth>) {
    let mut random = Random::new(seed);
    let mut body = Vec::new();
    for _ in 0..4 {
        body.extend(work(&mut random, 2));
        let behind = 4 * (REGISTERS + 3 + body.len() + 4) as i64;
        let jump = if names {
            [LESS, 9, 10, behind]
        } else {
            [JUMP, behind, 0, 0]
        };
        body.push(jump);
        body.extend(work(&mut random, 3));
    }
    let code = looped(&mut random, (30, LARGE), &body);
    run(&code, Held::new(&[], &[]), most, |held, [_, a, ..]| {
        held.at = a as usize / 4;
        vec![format!("go to {a} if regs[9]")]
    })
}

/// Loops that end when their count is a number, which it never is above.
const UNLIKE: i64 = OWN;

pub fn ends_at(seed: u64) -> (File, Vec<Truth>) {
    let mut random = Random::new(seed);
    let body = work(&mut random, 12);
    let mut code = looped(&mut random, (30, LARGE), &body);
    let last = code.len() - 2;
    code[last][0] = UNLIKE;
    run(
        &code,
        Held::new(&[], &[]),
        usize::MAX,
        |held, [_, a, b, c]| {
            if held.registers[a as usize] != held.registers[b as usize] {
                held.at = c as usize / 4;
            }
            let (a, b) = (format!("regs[{a}]"), format!("regs[{b}]"));
            [(&a, &b), (&b, &a)]
                .map(|(a, b)| format!("go to {c} if {a} !== {b}"))
                .to_vec()
        },
    )
}

/// Sums and copies of which only a byte is kept, and that are never more than fit one.
pub const BYTE_SUM: i64 = OWN;
pub const BYTE_COPY: i64 = OWN + 1;

pub fn byte_sums(seed: u64) -> (File, Vec<Truth>) {
    let mut random = Random::new(seed);
    let mut any = |from: i64, most: u64| from + random.below(most) as i64;
    let body: Vec<Code> = (0..16)
        .map(|nth| {
            [
                BYTE_SUM + nth / 12,
                any(0, 3),
                any(3, 6),
                [any(3, 6), 11][any(0, 2) as usize],
            ]
        })
        .collect();
    let code = looped(&mut random, (30, 100), &body);
    run(
        &code,
        Held::new(&[], &[]),
        usize::MAX,
        |held, [op, a, b, c]| {
            let (x, y) = (held.registers[b as usize], held.registers[c as usize]);
            held.registers[a as usize] = if op == BYTE_SUM { x + y } else { x } & 255;
            let (b, c) = (format!("regs[{b}]"), format!("regs[{c}]"));
            if op == BYTE_COPY {
                return vec![format!("regs[{a}] = {b} & 255")];
            }
            [(&b, &c), (&c, &b)]
                .map(|(b, c)| format!("regs[{a}] = ({b} + {c}) & 255"))
                .to_vec()
        },
    )
}

/// A machine that has its last result in a variable as well. One instruction copies it
/// from there, and one jumps when it is below 0. The result was always put into register
/// 0 just before, and both have a 0 that nothing uses.
pub const COPY_LAST: i64 = OWN;
pub const JUMP_BELOW: i64 = OWN + 1;
const TAKE_AWAY: i64 = OWN + 2;
const BOTH: i64 = OWN + 3;

pub fn last_result(seed: u64) -> (File, Vec<Truth>) {
    let mut random = Random::new(seed);
    let mut body = Vec::new();
    for _ in 0..4 {
        let mut any = |from: i64, most: u64| from + random.below(most) as i64;
        body.extend([
            [BOTH, any(1, 8), any(1, 8), 11],
            [TAKE_AWAY, 0, any(1, 8), any(1, 8)],
        ]);
        body.push([COPY_LAST, any(1, 8), 0, 0]);
        body.extend([
            [BOTH, any(1, 8), any(1, 8), any(1, 8)],
            [TAKE_AWAY, 0, any(1, 8), any(1, 8)],
        ]);
        let behind = 4 * (REGISTERS + 3 + body.len() + 5) as i64;
        body.push([JUMP_BELOW, 0, behind, 0]);
        body.extend((0..4).map(|_| [BOTH, any(1, 8), any(1, 8), any(1, 8)]));
    }
    let code = looped(&mut random, (30, LARGE), &body);
    run(
        &code,
        Held::new(&[], &[("last", 0)]),
        usize::MAX,
        |held, [op, a, b, c]| {
            let (x, y) = (
                held.registers[b as usize % REGISTERS],
                held.registers[c as usize],
            );
            let last = *held.number("last");
            let value = match op {
                COPY_LAST => last,
                JUMP_BELOW => {
                    if last < 0 {
                        held.at = b as usize / 4;
                    }
                    return vec![format!("go to {b} if last < 0")];
                }
                BOTH => (x ^ y) % 100_000_000,
                _ => x - y,
            };
            held.registers[a as usize] = value;
            *held.number("last") = value;
            match op {
                COPY_LAST => vec![format!("regs[{a}] = last")],
                BOTH => vec![
                    format!("regs[{a}] = regs[{b}] ^ regs[{c}]"),
                    format!("regs[{a}] = regs[{c}] ^ regs[{b}]"),
                ],
                _ => vec![format!("regs[{a}] = regs[{b}] - regs[{c}]")],
            }
        },
    )
}

/// An instruction that also says how the machine goes on, in a variable: the same small
/// number that stands in the instruction for something else.
pub const MODE: i64 = OWN;

pub fn mode(seed: u64) -> (File, Vec<Truth>) {
    let mut random = Random::new(seed);
    let mut body = Vec::new();
    for mode in [1, 0, 1, 2, 0] {
        body.extend(work(&mut random, 3));
        body.push([MODE + mode, 1 + mode, 2, 11]);
    }
    let code = looped(&mut random, (30, LARGE), &body);
    run(
        &code,
        Held::new(&[], &[("mode", 0)]),
        usize::MAX,
        |held, [op, a, b, c]| {
            held.registers[a as usize] = held.registers[b as usize] + held.registers[c as usize];
            let (before, own) = (*held.number("mode"), op - MODE);
            *held.number("mode") = own;
            let words = vec![
                format!("regs[{a}] = regs[{b}] + regs[{c}]"),
                format!("regs[{a}] = regs[{c}] + regs[{b}]"),
            ];
            if own == before { words } else { Vec::new() }
        },
    )
}

/// An instruction in WebAssembly guests that jumps when what was worked out last was below 0.
const BELOW: u8 = 12;
pub const TAKE_OVER: u8 = 5;

/// Copies what was worked out last from the local that has it.
pub const TAKE_LAST: u8 = 6;
/// Copies a byte.
pub const BYTE_OVER: u8 = 7;
/// Copies a number without its sign.
pub const NO_SIGN: u8 = 10;
/// Keeps a byte of a sum.
pub const BYTE_PLUS: u8 = 11;

/// What a register machine in WebAssembly has in a local of its own.
#[derive(Clone, Copy)]
enum Own {
    Nothing,
    /// The sign of what was worked out last and whether it is 0, as processors have them.
    Flags,
    Last,
}

/// Runs a register machine in WebAssembly.
fn run_wasm(code: &[[u8; 4]], own: Own) -> (File, Vec<Truth>) {
    let mut run = Run::new(2, code.as_flattened());
    let (mut registers, mut local) = ([0i32; 8], 0);
    let (mut at, mut steps) = (0usize, Vec::new());
    loop {
        let [op, a, b, c] = code[at];
        let here = (PROGRAM + 4 * at) as i64;
        for (nth, value) in registers.iter().enumerate() {
            run.put(SLOTS + 4 * nth, &value.to_le_bytes());
        }
        run.step(op, &[here, local]);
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
        let (value, mut words) = match op {
            1 => (i32::from(b), vec![format!("{to} = {b}")]),
            2 => (x.wrapping_add(y), two("+")),
            3 => (x ^ y, two("^")),
            4 => (x.wrapping_sub(y), two("-")[..1].to_vec()),
            TAKE_OVER => (x, vec![format!("{to} = {left}")]),
            TAKE_LAST => (local as i32, vec![format!("{to} = local 1")]),
            BYTE_OVER => (x & 255, vec![format!("{to} = {left} & 255")]),
            NO_SIGN => (x.abs(), Vec::new()),
            BYTE_PLUS => ((x + y) & 255, Vec::new()),
            8 => {
                let when = [to.clone(), format!("{to} > 0")];
                (
                    held(a),
                    when.map(|when| format!("go to {} if {when}", goes(b)))
                        .to_vec(),
                )
            }
            _ => (held(a), Vec::new()),
        };
        if op <= BYTE_OVER || [NO_SIGN, BYTE_PLUS].contains(&op) {
            registers[usize::from(a)] = value;
        }
        if (2..=4).contains(&op) {
            let flags = i64::from(value < 0) * 128 + i64::from(value == 0) * 64;
            match own {
                Own::Nothing => {}
                Own::Flags if flags == local => {}
                Own::Flags => {
                    local = flags;
                    words.clear();
                }
                // The words say what it is a copy of.
                Own::Last => local = value.into(),
            }
        }
        match op {
            8 if value != 0 => at = b.into(),
            BELOW if local >= 128 => at = a.into(),
            _ => {}
        }
        steps.push(Truth {
            at: here,
            op: op.into(),
            words,
        });
        if op == 9 {
            return (run.end(), steps);
        }
    }
}

/// Constants, and a loop over `body` that register 7 counts.
fn looped_wasm(mut code: Vec<[u8; 4]>, rounds: u8, body: &[[u8; 4]]) -> Vec<[u8; 4]> {
    code.extend([[1, 7, rounds, 0], [1, 6, 1, 0]]);
    let top = code.len() as u8;
    code.extend_from_slice(body);
    code.extend([[4, 7, 7, 6], [8, 7, top, 0], [9, 0, 0, 0]]);
    code
}

/// One that keeps the sign and more of each result in a local, which some of its jumps
/// ask for.
pub fn local_flags(seed: u64) -> (File, Vec<Truth>) {
    let mut random = Random::new(seed);
    let mut any = |most: u64| random.below(most) as u8;
    let first: Vec<[u8; 4]> = (0..8).map(|at| [1, at, 3 + any(60), 0]).collect();
    let mut body = Vec::new();
    for nth in 0..18 {
        let from = any(6);
        let other = if nth % 4 == 1 {
            7
        } else {
            (from + 1 + any(5)) % 6
        };
        body.push([2 + any(3), any(6), from, other]);
        if nth % 6 == 5 {
            body.push([BELOW, (first.len() + 2 + body.len()) as u8 + 2, 0, 0]);
            body.push([2, any(6), any(6), any(6)]);
        }
    }
    run_wasm(&looped_wasm(first, 25, &body), Own::Flags)
}

/// The same as [`idle_number`] in WebAssembly.
pub fn idle_number_wasm(seed: u64) -> (File, Vec<Truth>) {
    let mut random = Random::new(seed);
    let mut any = |most: u64| random.below(most) as u8;
    let first: Vec<[u8; 4]> = (0..8).map(|at| [1, at, 3 + any(110), 0]).collect();
    let mut body = Vec::new();
    for _ in 0..6 {
        body.push([2 + any(3), any(3), any(6), [any(6), 7][usize::from(any(2))]]);
        body.push([TAKE_OVER, any(3), 3 + any(3), 125 + any(100)]);
    }
    run_wasm(&looped_wasm(first, 12, &body), Own::Nothing)
}

/// The same as [`byte_sums`] in WebAssembly.
pub fn byte_sums_wasm(seed: u64) -> (File, Vec<Truth>) {
    let mut random = Random::new(seed);
    let mut any = |most: u64| random.below(most) as u8;
    let first: Vec<[u8; 4]> = (0..8).map(|at| [1, at, 3 + any(110), 0]).collect();
    let mut body = Vec::new();
    for _ in 0..6 {
        body.push([2 + any(3), any(3), any(6), [any(6), 7][usize::from(any(2))]]);
        body.push([BYTE_OVER, any(3), [3 + any(3), 7][usize::from(any(2))], 0]);
        body.push([BYTE_PLUS, any(3), 3 + any(3), 7]);
    }
    run_wasm(&looped_wasm(first, 12, &body), Own::Nothing)
}

/// Numbers without their sign: at one place of one that is never below 0, and at another
/// of one that always is.
pub fn without_sign(seed: u64) -> (File, Vec<Truth>) {
    let mut random = Random::new(seed);
    let mut any = |most: u64| random.below(most) as u8;
    let first: Vec<[u8; 4]> = (0..8).map(|at| [1, at, 3 + any(110), 0]).collect();
    let mut body = Vec::new();
    for _ in 0..4 {
        body.push([2 + any(3), any(4), any(6), any(6)]);
        body.extend([[4, 5, 6, 7], [4, 5, 5, 6]]);
        body.extend([[NO_SIGN, any(4), 7, 0], [NO_SIGN, any(4), 5, 0]]);
    }
    run_wasm(&looped_wasm(first, 25, &body), Own::Nothing)
}

/// The same as [`last_result`] in WebAssembly.
pub fn last_result_wasm(seed: u64) -> (File, Vec<Truth>) {
    let mut random = Random::new(seed);
    let mut any = |from: u8, most: u64| from + random.below(most) as u8;
    let first: Vec<[u8; 4]> = (0..8).map(|at| [1, at, 3 + any(0, 110), 0]).collect();
    let mut body = Vec::new();
    for _ in 0..5 {
        body.push([2 + any(0, 2), any(1, 5), any(1, 5), any(1, 7)]);
        body.push([2 + any(0, 3), 0, any(1, 5), any(1, 7)]);
        body.push([TAKE_LAST, any(1, 5), 0, 0]);
    }
    run_wasm(&looped_wasm(first, 25, &body), Own::Last)
}

/// What is met now and then in a program that is decrypted a byte at a time and shows
/// nowhere.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Odd {
    /// [`NUMBER_XOR`] on multiples of 16, so that nothing says how so small a number gets
    /// into them.
    Low,
    /// The same on what is at each place the same each time.
    Same,
    /// [`TIMES`] always above another one of its number.
    Above,
    /// [`ASIDE`] and [`BACK`], with a second stack whose pointer is in a local.
    Aside,
}

/// `top = top ^ number`.
pub const NUMBER_XOR: u8 = 10;
/// `top = top * number`, and nothing is taken off.
pub const TIMES: u8 = 11;
/// Takes the top off and puts it on the second stack, and the other way round.
pub const ASIDE: u8 = 12;
pub const BACK: u8 = 13;
const SECOND: usize = STACK + 4096;

pub fn sealed(odd: Odd, seed: u64) -> (File, Vec<Truth>) {
    let mut random = Random::new(seed);
    let mut any = |most: u64| random.below(most);
    let mut code: Vec<u8> = Vec::new();
    let number = |code: &mut Vec<u8>, op: u8, value: u64| {
        code.push(op);
        code.extend((value as i32).to_le_bytes());
    };
    // 0 to 4 are worked with, 5 and 6 only ever written, and 7 counts.
    for variable in 0..5 {
        number(&mut code, 1, 16 * (any(300) + 3));
        code.extend([3, variable]);
    }
    number(&mut code, 1, 25);
    code.extend([3, 7]);
    let top = code.len();
    for _ in 0..8 {
        code.extend([
            2,
            any(3) as u8,
            2,
            any(5) as u8,
            4 + any(2) as u8,
            3,
            any(3) as u8,
        ]);
        let (from, most) = match odd {
            Odd::Same => (3 + any(2) as u8, 9000),
            _ => (any(3) as u8, 14),
        };
        match odd {
            Odd::Above => {
                let own = any(7) + 2;
                number(&mut code, 1, own);
                code.extend([2, from]);
                number(&mut code, TIMES, own);
                code.extend([3, 5 + any(2) as u8]);
            }
            Odd::Aside => code.extend([2, from, ASIDE, 2, any(3) as u8, 2, any(5) as u8, 4, BACK]),
            _ => {
                code.extend([2, from]);
                number(&mut code, NUMBER_XOR, any(most) + 1);
            }
        }
        code.extend([3, 5 + any(2) as u8]);
        if odd == Odd::Aside {
            code.extend([3, 5 + any(2) as u8]);
        }
    }
    code.extend([2, 7]);
    number(&mut code, 1, 1);
    code.extend([5, 3, 7, 2, 7, 8]);
    code.extend((top as u16).to_le_bytes());
    code.push(9);

    let key = |at: usize| (at * 37 + 91) as u8;
    let shown: Vec<u8> = (0..).zip(&code).map(|(at, one)| one ^ key(at)).collect();
    let mut run = Run::new(if odd == Odd::Aside { 3 } else { 2 }, &shown);
    let (mut at, mut stack, mut variables) = (0usize, Vec::<i32>::new(), [0i32; 8]);
    let mut second = Vec::<i32>::new();
    let mut steps = Vec::new();
    loop {
        let (here, op) = ((PROGRAM + at) as i64, code[at]);
        for (nth, value) in stack.iter().enumerate() {
            run.put(STACK + 4 * nth, &value.to_le_bytes());
        }
        for (nth, value) in variables.iter().enumerate() {
            run.put(SLOTS + 4 * nth, &value.to_le_bytes());
        }
        for (nth, value) in second.iter().enumerate() {
            run.put(SECOND + 4 * nth, &value.to_le_bytes());
        }
        let pointers = [STACK + 4 * stack.len(), SECOND + 4 * second.len()].map(|at| at as i64);
        let locals = [here, pointers[0], pointers[1]];
        run.step(op, &locals[..if odd == Odd::Aside { 3 } else { 2 }]);
        let whole = || i32::from_le_bytes(code[at + 1..at + 5].try_into().unwrap());
        let mut pop = || stack.pop().expect("a value");
        let (long, words) = match op {
            1 => {
                stack.push(whole());
                (5, vec![format!("top = {}", whole())])
            }
            2 => {
                let variable = code[at + 1];
                stack.push(variables[usize::from(variable)]);
                (
                    2,
                    ["registers", "variables"]
                        .map(|name| format!("top = {name}[{variable}]"))
                        .to_vec(),
                )
            }
            3 => {
                let variable = code[at + 1];
                variables[usize::from(variable)] = pop();
                (
                    2,
                    ["registers", "variables"]
                        .map(|name| format!("{name}[{variable}] = top"))
                        .to_vec(),
                )
            }
            4 | 5 => {
                let (b, a) = (pop(), pop());
                let (operator, value) = if op == 4 {
                    ("+", a.wrapping_add(b))
                } else {
                    ("-", a.wrapping_sub(b))
                };
                stack.push(value);
                let mut words = vec![format!("top = next {operator} top")];
                words.extend((op == 4).then(|| "top = top + next".to_owned()));
                (1, words)
            }
            TIMES => {
                let value = pop().wrapping_mul(whole());
                stack.push(value);
                (5, vec![format!("top = top * {}", whole())])
            }
            ASIDE => {
                second.push(pop());
                (1, Vec::new())
            }
            BACK => {
                stack.extend(second.pop());
                (1, Vec::new())
            }
            NUMBER_XOR => {
                let value = pop() ^ whole();
                stack.push(value);
                (5, vec![format!("top = top ^ {}", whole())])
            }
            8 => {
                let to = usize::from(u16::from_le_bytes([code[at + 1], code[at + 2]]));
                let words =
                    ["top", "top > 0"].map(|when| format!("go to {} if {when}", PROGRAM + to));
                let jumps = pop() != 0;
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
