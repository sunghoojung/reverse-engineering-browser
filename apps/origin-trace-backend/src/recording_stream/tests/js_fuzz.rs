//! Random JavaScript programs from a fixed seed, run in the JavaScript
//! reference executor (`js_ref`, which writes the stream as the contract says
//! V8 does) and decoded by the reader. A program is a few functions that call
//! each other directly, through a builtin and through the host, in loops and
//! in a row with no decision between the calls; that throw right after a call
//! and that catch; that switch; and generators, which return at a
//! `SuspendGenerator` and come back as another entry that jumps by
//! `js_switch`. The two sides share nothing but the bytecode table, so a
//! reader that took a return for a call, or the wrong frame for the caller of
//! an entry, disagrees with the executor's list of instructions.
use super::{
    cases::agrees,
    fuzz::Rng,
    js_ref::{Ins, JI, JI::*, JsFn, extra, func, i, wide},
    reference::{NO_CALLER, World},
};

/// How a function calls another.
#[derive(Clone, Copy)]
enum Via {
    Direct,
    Builtin,
    Host,
}

struct Body {
    ins: Vec<Ins>,
    handlers: Vec<(usize, usize, usize)>,
    next_label: usize,
}

impl Body {
    fn label(&mut self) -> usize {
        self.next_label += 1;
        self.next_label
    }

    fn push(&mut self, ins: Ins) {
        self.ins.push(ins);
    }

    fn call(&mut self, via: Via, callee: u32) {
        self.push(i(match via {
            Via::Direct => CallFn(callee),
            Via::Builtin => CallVia(callee),
            Via::Host => CallHost(callee),
        }));
    }
}

struct Plan<'a> {
    rng: &'a mut Rng,
    /// Functions after `me` that `me` may call; each calls only later ones, so
    /// every program ends.
    first_callee: u32,
    total: u32,
    /// The generator function, when the program has one.
    generator: Option<u32>,
    budget: i32,
}

impl Plan<'_> {
    fn via(&mut self) -> Via {
        match self.rng.below(3) {
            0 => Via::Direct,
            1 => Via::Builtin,
            _ => Via::Host,
        }
    }

    fn callee(&mut self) -> Option<u32> {
        (self.first_callee < self.total).then(|| {
            self.first_callee + self.rng.below((self.total - self.first_callee) as u64) as u32
        })
    }

    /// Wide forms of the bytecodes that have them, now and then.
    fn scaled(&mut self, ins: Ins) -> Ins {
        match self.rng.below(8) {
            0 => wide(ins.op),
            1 => extra(ins.op),
            _ => ins,
        }
    }

    fn statements(&mut self, b: &mut Body, depth: u32) {
        let n = 1 + self.rng.below(4);
        for _ in 0..n {
            if self.budget <= 0 {
                return;
            }
            self.budget -= 1;
            self.statement(b, depth);
        }
    }

    fn statement(&mut self, b: &mut Body, depth: u32) {
        match self.rng.below(12) {
            0 | 1 => {
                // Arithmetic on what the function holds.
                b.push(i(Ldar(1)));
                b.push(i(Add(2)));
                b.push(i(Star(3)));
            }
            2 | 3 | 4 => {
                // A call, its argument what the function was given.
                if let Some(g) = self.callee() {
                    let via = self.via();
                    b.push(i(Ldar(0)));
                    b.call(via, g);
                    b.push(i(Star(3)));
                }
            }
            5 => {
                // Several calls in a row, no decision between them.
                for _ in 0..2 + self.rng.below(2) {
                    if let Some(g) = self.callee() {
                        let via = self.via();
                        b.call(via, g);
                    }
                }
            }
            6 => {
                // A condition over a block.
                let skip = b.label();
                b.push(i(Ldar(0)));
                let jump = self.scaled(i(JumpIfFalse(skip)));
                b.push(jump);
                if depth < 3 {
                    self.statements(b, depth + 1);
                }
                b.push(i(Label(skip)));
            }
            7 => {
                // A call and a throw right after it, no decision between.
                if let Some(g) = self.callee() {
                    let skip = b.label();
                    b.push(i(Ldar(0)));
                    b.push(i(JumpIfFalse(skip)));
                    let via = self.via();
                    b.call(via, g);
                    b.push(i(Throw));
                    b.push(i(Label(skip)));
                }
            }
            8 => {
                // A throw when the argument is not 0.
                let skip = b.label();
                b.push(i(Ldar(0)));
                b.push(i(JumpIfFalse(skip)));
                b.push(i(Throw));
                b.push(i(Label(skip)));
            }
            9 if depth < 2 => {
                // A block that catches, and a handler that goes on.
                let (start, end, handler, done) = (b.label(), b.label(), b.label(), b.label());
                b.push(i(Label(start)));
                self.statements(b, depth + 1);
                b.push(i(Label(end)));
                b.push(i(Jump(done)));
                b.push(i(Label(handler)));
                b.push(i(Smi(9)));
                b.push(i(Label(done)));
                b.handlers.push((start, end, handler));
            }
            10 if depth == 0 => {
                // A count down, calling inside. Only at the top of a function:
                // the counter is one register, and a loop inside a loop would
                // reset it.
                let (top, out) = (b.label(), b.label());
                b.push(i(Ldar(0)));
                b.push(i(Star(2)));
                b.push(i(Label(top)));
                b.push(i(Ldar(2)));
                b.push(i(JumpIfFalse(out)));
                self.statements(b, depth + 1);
                b.push(i(Smi(-1)));
                b.push(i(Add(2)));
                b.push(i(Star(2)));
                b.push(i(JumpLoop(top)));
                b.push(i(Label(out)));
            }
            _ => {
                // The generator: started, suspended, resumed.
                if let Some(g) = self.generator {
                    let via = self.via();
                    b.push(i(Smi(0)));
                    b.call(via, g);
                    let via = self.via();
                    b.push(i(Smi(1)));
                    b.call(via, g);
                } else {
                    let (one, two, end) = (b.label(), b.label(), b.label());
                    b.push(i(Ldar(0)));
                    b.push(i(Switch(vec![one, two], 0)));
                    b.push(i(Smi(5)));
                    b.push(i(Jump(end)));
                    b.push(i(Label(one)));
                    b.push(i(Smi(6)));
                    b.push(i(Jump(end)));
                    b.push(i(Label(two)));
                    b.push(i(Smi(7)));
                    b.push(i(Label(end)));
                }
            }
        }
    }
}

/// A generator function: entered with 0 it runs to its suspend; entered with
/// 1 it switches to where it left off, and returns.
fn generator() -> JsFn {
    func(vec![
        i(Ldar(0)),
        i(Switch(vec![10, 11], 0)),
        i(Label(10)),
        i(Smi(1)),
        i(Suspend),
        i(Label(11)),
        i(Smi(2)),
        i(Return),
    ])
}

fn program(seed: u64) -> (Vec<JsFn>, Vec<(u32, u8, i64)>) {
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let count = 2 + rng.below(4) as u32;
    let with_generator = rng.chance(60);
    // The generator, when there is one, is the last function.
    let total = count + u32::from(with_generator);
    let mut fns = Vec::new();
    for me in 0..count {
        let mut plan = Plan {
            rng: &mut rng,
            first_callee: me + 1,
            total: count,
            generator: with_generator.then_some(count),
            budget: 14,
        };
        let mut body = Body {
            ins: Vec::new(),
            handlers: Vec::new(),
            next_label: 100,
        };
        // Registers: 0 the argument, 1 and 2 scratch, 3 a result.
        body.push(i(Ldar(0)));
        body.push(i(Star(1)));
        plan.statements(&mut body, 0);
        body.push(i(Ldar(3)));
        body.push(i(Return));
        let mut f = func(body.ins);
        f.handlers = body.handlers;
        fns.push(f);
    }
    if with_generator {
        fns.push(generator());
    }
    let _ = total;
    // The entries: the host runs function 0 a few times, directly from the
    // event loop (route 2) or through a builtin (route 1), and the generator
    // from the loop as a reaction job would.
    let mut entries = Vec::new();
    for _ in 0..1 + rng.below(3) {
        let route = if rng.chance(50) { 1 } else { 2 };
        entries.push((0, route, rng.below(3) as i64));
    }
    (fns, entries)
}

fn world(seed: u64) -> World {
    let (fns, entries) = program(seed);
    let mut w = World::new();
    // A program that does not end is a failure of the test, not a hang.
    w.fuel = 100_000;
    let numbers = w.define_js(fns);
    for (f, route, arg) in entries {
        let _ = w.js_call(numbers[f as usize], route, NO_CALLER, arg);
    }
    w
}

#[test]
fn random_javascript_programs_decode_to_what_the_executor_ran() {
    for seed in 1..=400u64 {
        agrees(&format!("JavaScript program {seed}"), world(seed));
    }
}

#[test]
fn the_programs_use_what_they_are_meant_to_test() {
    // A check on the generator: over the seeds, every shape was made.
    let (mut generators, mut handlers, mut calls) = (0, 0, 0);
    for seed in 1..=400u64 {
        let (fns, _) = program(seed);
        generators += fns
            .iter()
            .filter(|f| f.ins.iter().any(|x| matches!(x.op, Suspend)))
            .count();
        handlers += fns.iter().map(|f| f.handlers.len()).sum::<usize>();
        calls += fns
            .iter()
            .flat_map(|f| f.ins.iter())
            .filter(|x| matches!(x.op, JI::CallFn(_) | JI::CallVia(_) | JI::CallHost(_)))
            .count();
    }
    assert!(
        generators > 100 && handlers > 100 && calls > 1000,
        "{generators} {handlers} {calls}"
    );
}
