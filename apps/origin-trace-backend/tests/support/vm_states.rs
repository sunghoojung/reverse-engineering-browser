//! Files of states (protocol/vm-states-v1.md) for tests: a plain writer, and small
//! guest VMs that run here and write what they hold at every step, the way a replay
//! that follows them does.
#![allow(dead_code)]
use serde_json::{Value, json};
use std::path::Path;

/// Kinds of a place's key.
pub const NAME: u8 = 0;
pub const LOCAL: u8 = 4;
pub const MEMORY: u8 = 6;

/// Writes a file of states, the plain way.
#[derive(Default)]
pub struct File(pub Vec<u8>);

impl File {
    pub fn new() -> Self {
        Self(b"REBSTAT1".to_vec())
    }

    pub fn unsigned(&mut self, mut value: u64) -> &mut Self {
        while value >= 0x80 {
            self.0.push(value as u8 | 0x80);
            value >>= 7;
        }
        self.0.push(value as u8);
        self
    }

    pub fn signed(&mut self, value: i64) -> &mut Self {
        self.unsigned(((value << 1) ^ (value >> 63)) as u64)
    }

    pub fn site(&mut self, number: u64, wasm: bool) -> &mut Self {
        self.0.push(1);
        self.unsigned(number);
        self.0.push(wasm.into());
        self.unsigned(2);
        self.0.extend(b"ab");
        self.unsigned(5).unsigned(7)
    }

    pub fn text(&mut self, text: &str) -> &mut Self {
        self.0.push(2);
        self.unsigned(text.len() as u64);
        self.0.extend(text.as_bytes());
        self
    }

    pub fn place(&mut self, parent: Option<u64>, site: u64, kind: u8, key: u64) -> &mut Self {
        self.0.push(4);
        match parent {
            Some(place) => self.unsigned(place + 1),
            None => self.unsigned(0).unsigned(site),
        };
        self.0.push(kind);
        self.unsigned(key)
    }

    pub fn step(&mut self, site: u64, pick: Option<i64>) -> &mut Self {
        self.0.push(5);
        self.unsigned(site).unsigned(1).unsigned(3).unsigned(0);
        self.0.push(pick.is_some().into());
        if let Some(pick) = pick {
            self.signed(pick);
        }
        self
    }

    pub fn whole(&mut self, value: i64) -> &mut Self {
        self.0.push(6);
        self.signed(value)
    }

    pub fn set(&mut self, place: u64, value: i64) -> &mut Self {
        self.0.push(6);
        self.unsigned(place).whole(value)
    }

    /// Says that a place holds a list, whose items come with `items`.
    pub fn list(&mut self, place: u64) -> &mut Self {
        self.0.push(6);
        self.unsigned(place).0.push(14);
        self
    }

    /// The list's new length, and one run of whole numbers from `at`.
    pub fn items(&mut self, place: u64, length: usize, at: usize, values: &[i64]) -> &mut Self {
        self.0.push(7);
        self.unsigned(place)
            .unsigned(length as u64)
            .unsigned(u64::from(!values.is_empty()));
        if !values.is_empty() {
            self.unsigned(at as u64)
                .unsigned(values.len() as u64)
                .0
                .push(1);
            for value in values {
                self.signed(*value);
            }
        }
        self
    }

    /// The memory's size, and one run of bytes from `at`.
    pub fn memory(&mut self, place: u64, size: u64, at: u64, bytes: &[u8]) -> &mut Self {
        self.0.push(8);
        self.unsigned(place)
            .unsigned(size)
            .unsigned(1)
            .unsigned(at)
            .unsigned(bytes.len() as u64);
        self.0.extend(bytes);
        self
    }

    pub fn end(&mut self, steps: u64) -> &mut Self {
        self.0.push(9);
        self.unsigned(steps).unsigned(0)
    }
}

/// A stack machine written in JavaScript: `code`, `pc`, `stack`, `vars` and a
/// counter of its steps. It hashes the numbers below `rounds`. Gives the file, how
/// many steps it has, and what the machine came to.
///
/// Cells: 0 is `code`, 1 is `pc`, 2 is `stack`, 3 is `vars`, 4 is `ticks`.
pub fn stack_machine(rounds: i64) -> (File, u32, i64) {
    #[rustfmt::skip]
    let code = [
        0, 7, 1, 0,                    // vars[0] = 7
        0, 0, 1, 1,                    // vars[1] = 0
        2, 1, 0, rounds, 5, 7, 34,     // go to 34 if not vars[1] < rounds
        2, 0, 2, 1, 8, 0, 31, 4, 1, 0, // vars[0] = (vars[0] ^ vars[1]) * 31
        2, 1, 0, 1, 3, 1, 1,           // vars[1] = vars[1] + 1
        6, 8,                          // go to 8
        2, 0, 9,
    ];
    stack_program(&code)
}

/// The same machine with another program. It ends at 9, and 10 pushes the top again.
pub fn stack_program(code: &[i64]) -> (File, u32, i64) {
    let mut file = File::new();
    file.site(0, false);
    for (at, name) in (0..).zip(["code", "pc", "stack", "vars", "ticks"]) {
        file.text(name).place(None, 0, NAME, at);
    }
    let (mut pc, mut stack, mut vars, mut steps) = (0usize, Vec::<i64>::new(), [0i64; 2], 0u32);
    let mut wrote_stack = 0; // from this item on it is another than at the last step
    let mut wrote_var = None;
    loop {
        file.step(0, None);
        if steps == 0 {
            file.list(0).items(0, code.len(), 0, code);
            file.list(2).items(2, 0, 0, &[]);
            file.list(3).items(3, 2, 0, &vars);
        } else {
            let from = wrote_stack.min(stack.len());
            file.items(2, stack.len(), from, &stack[from..]);
            if let Some(at) = wrote_var.take() {
                file.items(3, 2, at, &vars[at..=at]);
            }
        }
        file.set(1, pc as i64).set(4, steps.into());
        steps += 1;
        let op = code[pc];
        let operand = code.get(pc + 1).copied().unwrap_or(0);
        wrote_stack = stack.len();
        let mut two = |stack: &mut Vec<i64>| {
            let (b, a) = (stack.pop().unwrap(), stack.pop().unwrap());
            wrote_stack = stack.len();
            (a, b)
        };
        pc += if matches!(op, 0 | 1 | 2 | 6 | 7) {
            2
        } else {
            1
        };
        match op {
            0 => stack.push(operand),
            1 => {
                vars[operand as usize] = stack.pop().unwrap();
                wrote_stack = stack.len();
                wrote_var = Some(operand as usize);
            }
            2 => stack.push(vars[operand as usize]),
            3 => {
                let (a, b) = two(&mut stack);
                stack.push(i64::from((a + b) as i32));
            }
            4 => {
                let (a, b) = two(&mut stack);
                stack.push(i64::from((a as i32).wrapping_mul(b as i32)));
            }
            5 => {
                let (a, b) = two(&mut stack);
                stack.push(i64::from(a < b));
            }
            8 => {
                let (a, b) = two(&mut stack);
                stack.push(i64::from(a as i32 ^ b as i32));
            }
            10 => stack.push(*stack.last().unwrap()),
            6 => pc = operand as usize,
            7 => {
                wrote_stack = stack.len() - 1;
                if stack.pop().unwrap() == 0 {
                    pc = operand as usize;
                }
            }
            _ => {
                file.end(steps.into());
                return (file, steps, vars[0]);
            }
        }
    }
}

/// Where the registers of [`register_machine`] stand, and where its program does.
pub const REGISTERS: u64 = 4096;
pub const PROGRAM: u64 = 1024;

/// A register machine compiled to WebAssembly: instructions of four bytes, eight
/// registers of four bytes at a fixed place of a memory, the position in local 0.
/// Gives the file, its steps, and register 1 at the end.
pub fn register_machine(rounds: u8) -> (File, u32, i32) {
    #[rustfmt::skip]
    let program: [[u8; 4]; 20] = [
        [0, 1, 7, 0],       // r1 = 7
        [0, 2, 0, 0],       // r2 = 0
        [0, 3, rounds, 0],  // r3 = rounds
        [0, 4, 31, 0],      // r4 = 31
        [2, 1, 1, 2],       // 4: r1 = r1 ^ r2
        [3, 1, 1, 4],       // r1 = r1 * r4
        [0, 6, 13, 0],      // r6 = 13
        [1, 7, 1, 6],       // r7 = r1 + r6
        [2, 6, 7, 2],       // r6 = r7 ^ r2
        [3, 7, 6, 4],       // r7 = r6 * r4
        [1, 1, 7, 2],       // r1 = r7 + r2
        [4, 6, 1, 14],      // if r6 < r1, go to 14
        [2, 1, 1, 6],       // r1 = r1 ^ r6
        [1, 1, 1, 4],       // r1 = r1 + r4
        [2, 6, 6, 1],       // 14: r6 = r6 ^ r1
        [1, 0, 0, 6],       // r0 = r0 + r6
        [1, 2, 2, 5],       // r2 = r2 + r5, which is 1
        [4, 2, 3, 4],       // if r2 < r3, go to 4
        [2, 1, 1, 0],       // r1 = r1 ^ r0
        [5, 0, 0, 0],
    ];
    let mut memory = vec![0u8; 65536];
    memory[PROGRAM as usize..PROGRAM as usize + 80].copy_from_slice(program.as_flattened());
    let mut registers = [0i32, 0, 0, 0, 0, 1, 0, 0];
    let at = |register: usize| REGISTERS + 4 * register as u64;
    memory[at(5) as usize] = 1;

    let mut file = File::new();
    file.site(0, true)
        .place(None, 0, LOCAL, 0)
        .place(None, 0, MEMORY, 0);
    let (mut pc, mut steps, mut wrote) = (0usize, 0u32, None::<usize>);
    loop {
        let [op, a, b, c] = program[pc];
        file.step(0, Some(op.into()))
            .set(0, (PROGRAM + 4 * pc as u64) as i64);
        if steps == 0 {
            file.memory(
                1,
                memory.len() as u64,
                PROGRAM,
                &memory[PROGRAM as usize..at(8) as usize],
            );
        } else if let Some(register) = wrote.take() {
            file.memory(
                1,
                memory.len() as u64,
                at(register),
                &registers[register].to_le_bytes(),
            );
        }
        steps += 1;
        pc += 1;
        let (left, right) = (registers[usize::from(b & 7)], registers[usize::from(c & 7)]);
        let value = match op {
            0 => b.into(),
            1 => left.wrapping_add(right),
            2 => left ^ right,
            3 => left.wrapping_mul(right),
            4 => {
                if registers[usize::from(a)] < left {
                    pc = c.into();
                }
                continue;
            }
            _ => {
                file.end(steps.into());
                return (file, steps, registers[1]);
            }
        };
        registers[usize::from(a)] = value;
        wrote = Some(a.into());
    }
}

/// A loop over the letters of a text that chooses by each: not a machine.
pub fn reader_loop(times: usize) -> File {
    let text: Vec<i64> = b"let a = 1; let b = a + 2; f(a, b);"
        .iter()
        .map(|byte| i64::from(*byte))
        .collect();
    let mut file = File::new();
    file.site(0, false);
    for (at, name) in (0..).zip(["text", "i", "words"]) {
        file.text(name).place(None, 0, NAME, at);
    }
    let (mut words, mut steps) = (0, 0);
    for _ in 0..times {
        for at in 0..text.len() {
            file.step(0, None);
            if steps == 0 {
                file.list(0).items(0, text.len(), 0, &text);
            }
            file.set(1, at as i64).set(2, words);
            words += i64::from(text[at] == 32);
            steps += 1;
        }
    }
    file.end(steps);
    file
}

/// The folder a replay leaves in a session: it followed two dispatchers and came to
/// the first of them.
pub fn write_replay(session: &Path, states: &File) {
    write_replay_as(session, 1, states);
}

/// The same with its number.
pub fn write_replay_as(session: &Path, number: u64, states: &File) {
    let folder = session.join(format!("recording-replays/{number}"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("states.bin"), &states.0).unwrap();
    let file = |name: &str, value: Value| {
        std::fs::write(folder.join(name), value.to_string()).unwrap();
    };
    file(
        "run.json",
        json!({"schema": "reb-recording-replay-run-v1", "derived": true, "verdict": "matched", "stream": 1, "word": 7}),
    );
    let follow = json!({"site": {"source_sha256": "ab", "anchor_offset": 5}, "follow": true});
    let mut short = follow.clone();
    short["follow"] = json!({"most_steps": 4096});
    file(
        "input-values.json",
        json!({"schema": "reb-replay-values-v1", "javascript": [follow, short]}),
    );
    file(
        "replay.json",
        json!({"values": {"sites": [
            {"found": true, "offset": 7, "states": 610, "followed": 610, "left_out": 0, "problem": ""},
            {"found": false, "offset": -1, "states": 0, "followed": 0, "left_out": 0, "problem": "the script never ran"},
        ]}}),
    );
}
