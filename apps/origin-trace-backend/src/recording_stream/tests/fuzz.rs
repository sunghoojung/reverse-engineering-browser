//! Random Wasm programs from a fixed seed, run in the reference executor and
//! decoded by the reader. Each program has a few functions that call each
//! other, loops, branches, tables, tries, throws, traps and host imports that
//! re-enter or throw; some run out of fuel or stack.
use super::{
    asm::{Asm, Catch, Op},
    cases::host,
    decode::{decode, dump},
    reference::{Bind, Exc, NO_CALLER, World},
};

pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    pub fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

struct Gen<'a> {
    rng: &'a mut Rng,
    /// Index of the function being written, in the function index space.
    me: u32,
    imports: u32,
    total: u32,
    tags: u32,
    loop_depth: u32,
    budget: i32,
}

impl Gen<'_> {
    fn local(&mut self) -> u32 {
        self.rng.below(3) as u32
    }

    fn cond(&mut self, a: &mut Asm) {
        let l = self.local();
        let mask = 1 + self.rng.below(7) as i32;
        let taken = std::mem::take(a).lget(l).const_(mask).and();
        *a = taken;
    }

    fn statements(&mut self, a: &mut Asm, depth: u32, labels: u32) {
        let n = 1 + self.rng.below(4);
        for _ in 0..n {
            if self.budget <= 0 {
                return;
            }
            self.budget -= 1;
            self.statement(a, depth, labels);
        }
    }

    fn statement(&mut self, a: &mut Asm, depth: u32, labels: u32) {
        let r = self.rng.below(100);
        let mut x = std::mem::take(a);
        match r {
            0..=11 => {
                let (l, c) = (self.local(), self.rng.below(9) as i32);
                x = x.lget(self.local()).const_(c).add().lset(l);
            }
            12..=17 => {
                let (addr, l) = (self.rng.below(16) as i32, self.local());
                x = if self.rng.chance(50) {
                    x.const_(addr).lget(l).store()
                } else {
                    x.const_(addr).load().lset(l)
                };
            }
            18..=33 if depth < 3 => {
                self.cond(&mut x);
                x = x.if_();
                self.statements(&mut x, depth + 1, labels + 1);
                if self.rng.chance(50) {
                    x = x.else_();
                    self.statements(&mut x, depth + 1, labels + 1);
                }
                x = x.end();
            }
            34..=41 if depth < 3 && labels > 0 => {
                // A conditional branch out of the enclosing blocks.
                self.cond(&mut x);
                let d = self.rng.below(labels as u64) as u32;
                x = x.br_if(d);
            }
            42..=47 if depth < 3 => {
                x = x.block();
                self.statements(&mut x, depth + 1, labels + 1);
                if self.rng.chance(40) {
                    x = x.br(0);
                }
                x = x.end();
            }
            48..=53 if depth < 2 && self.loop_depth == 0 => {
                // A loop that counts down local 3 and branches back.
                self.loop_depth += 1;
                let times = 1 + self.rng.below(4) as i32;
                x = x.const_(times).push(Op::LSet(3)).loop_();
                self.statements(&mut x, depth + 1, labels + 1);
                x = x.lget(3).const_(1).sub().push(Op::LSet(3)).lget(3);
                x = if self.rng.chance(50) {
                    x.br_if(0)
                } else {
                    x.if_().br(1).end()
                };
                x = x.end();
                self.loop_depth -= 1;
            }
            54..=59 if depth < 3 => {
                // A table over nested blocks.
                let n = 1 + self.rng.below(3) as u32;
                for _ in 0..=n {
                    x = x.block();
                }
                self.cond(&mut x);
                let targets: Vec<u32> = (0..n)
                    .map(|_| self.rng.below(n as u64 + 1) as u32)
                    .collect();
                x = x.br_table(&targets, self.rng.below(n as u64 + 1) as u32);
                for _ in 0..=n {
                    x = x.end();
                    if self.rng.chance(60) {
                        self.statements(&mut x, depth + 1, labels);
                    }
                }
            }
            60..=71 => {
                let target = if self.rng.chance(85) && self.me + 1 < self.total {
                    self.me + 1 + self.rng.below((self.total - self.me - 1) as u64) as u32
                } else {
                    self.rng.below(self.total as u64) as u32
                };
                x = match self.rng.below(4) {
                    0 => x.const_(target as i32).call_indirect(),
                    1 => x.call_ref(target),
                    _ => x.call(target),
                };
            }
            72..=77 if self.imports > 0 => x = x.call(self.rng.below(self.imports as u64) as u32),
            78..=82 if self.tags > 0 => x = x.throw(self.rng.below(self.tags as u64) as u32),
            83..=89 if depth < 3 && self.tags > 0 => {
                let n = 1 + self.rng.below(2);
                let catches: Vec<Catch> = (0..n)
                    .map(|_| {
                        let label = self.rng.below(labels as u64 + 1) as u32;
                        if self.rng.chance(25) {
                            Catch::All(label)
                        } else {
                            Catch::Tag(self.rng.below(self.tags as u64) as u32, label)
                        }
                    })
                    .collect();
                x = x.try_table(catches);
                self.statements(&mut x, depth + 1, labels + 1);
                x = x.end();
            }
            90..=93 => {
                // Divides by something that is sometimes zero.
                let l = self.local();
                x = x.const_(9).lget(l).const_(3).and().div_s().drop_();
            }
            94..=95 => {
                self.cond(&mut x);
                x = x.if_().return_().end();
            }
            96 => x = x.unreachable(),
            _ => x = x.nop(),
        }
        *a = x;
    }
}

/// One random world: a module of 3 to 5 functions, a second instance whose
/// imports are the first's functions, and a few calls from outside.
pub fn world(seed: u64) -> World {
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    for _ in 0..4 {
        rng.next();
    }
    let imports = rng.below(3) as u32;
    let defined = 3 + rng.below(3) as u32;
    let tags = rng.below(3) as u32;
    let total = imports + defined;
    let bodies: Vec<Asm> = (0..defined)
        .map(|i| {
            let mut a = Asm::new();
            let mut g = Gen {
                rng: &mut rng,
                me: imports + i,
                imports,
                total,
                tags,
                loop_depth: 0,
                budget: 14,
            };
            g.statements(&mut a, 0, 0);
            if g.me + 1 < total && g.rng.chance(15) {
                a = a.return_call(g.me + 1);
            }
            a
        })
        .collect();
    let mut w = World::new();
    w.max_depth = if rng.chance(30) {
        3 + rng.below(8) as u32
    } else {
        40
    };
    w.fuel = if rng.chance(30) {
        20 + rng.below(400)
    } else {
        4000
    };
    let module = w.module(imports, &bodies, tags);
    let binds = |rng: &mut Rng, first: bool| -> Vec<Bind> {
        (0..imports)
            .map(|_| {
                if !first {
                    return Bind::Wasm(1, imports + rng.below(defined as u64) as u32);
                }
                let behaviour = rng.below(5);
                let (tag, func) = (
                    rng.below(tags.max(1) as u64) as u32,
                    imports + rng.below(defined as u64) as u32,
                );
                host(move |w, inst, n| match behaviour {
                    0 | 1 => Ok(()),
                    2 if tags > 0 => Err(Exc::Throw(tag)),
                    3 => {
                        if n <= 2 {
                            w.enter(inst, func, NO_CALLER)?;
                        }
                        Ok(())
                    }
                    _ => {
                        if n == 1 && tags > 0 {
                            return Err(Exc::Throw(tag));
                        }
                        Ok(())
                    }
                })
            })
            .collect()
    };
    let first = binds(&mut rng, true);
    let i1 = w.instance(module, first);
    let second = binds(&mut rng, false);
    let i2 = w.instance(module, second);
    for _ in 0..1 + rng.below(3) {
        let inst = if rng.chance(50) { i1 } else { i2 };
        let func = imports + rng.below(defined as u64) as u32;
        if w.call_export(inst, func).is_err() && w.stopped {
            break;
        }
    }
    w
}

/// How many programs of each kind a run saw, to show the fuzz reaches them.
#[derive(Default, Debug)]
pub struct Reach {
    pub programs: u32,
    pub steps: usize,
    pub stopped: u32,
    /// Records of each kind, by kind.
    pub kinds: std::collections::BTreeMap<u8, u32>,
}

fn count_kinds(words: &[u64], into: &mut std::collections::BTreeMap<u8, u32>) {
    use crate::recording_stream::words::{Word, classify};
    let mut i = 0;
    while i < words.len() {
        if let Word::Header(h) = classify(words[i]) {
            *into.entry(h.kind).or_default() += 1;
            i += h.count as usize;
        }
        i += 1;
    }
}

pub fn run(seeds: std::ops::Range<u64>) -> Reach {
    let mut reach = Reach::default();
    for seed in seeds {
        let w = world(seed);
        let stopped = w.stopped;
        let (words, truth) = w.finish();
        count_kinds(&words, &mut reach.kinds);
        let text = dump(&words);
        let got = decode(words);
        assert!(
            got.is_end(),
            "seed {seed}: the decode ended with {:?}\n{text}",
            got.status
        );
        assert_eq!(got.frames_left, 0, "seed {seed}: frames are left\n{text}");
        if got.steps != truth {
            let first = got.steps.iter().zip(&truth).position(|(a, b)| a != b);
            panic!(
                "seed {seed}: decoded {}, executed {}, first difference {first:?}: {:?} against {:?}\n{text}",
                got.steps.len(),
                truth.len(),
                first.and_then(|i| got.steps.get(i)),
                first.and_then(|i| truth.get(i)),
            );
        }
        reach.programs += 1;
        reach.steps += truth.len();
        reach.stopped += stopped as u32;
    }
    reach
}

#[test]
fn random_programs_decode_to_what_they_executed() {
    let count: u64 = std::env::var("REB_FUZZ_SEEDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(600);
    let reach = run(0..count);
    assert!(reach.steps > count as usize * 10, "{reach:?}");
    assert!(
        reach.stopped > 0,
        "no program ran out of fuel or stack: {reach:?}"
    );
    // Every kind of control record shows up.
    for kind in [0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28] {
        assert!(
            reach.kinds.get(&kind).copied().unwrap_or(0) > 0,
            "no record of kind {kind:#x}: {reach:?}"
        );
    }
}

#[test]
#[ignore]
fn debug_one_seed() {
    let seed: u64 = std::env::var("REB_FUZZ_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap();
    let w = world(seed);
    let (words, truth) = w.finish();
    println!("{}", dump(&words));
    let got = decode(words);
    println!("status {:?}", got.status);
    println!("truth   {truth:?}");
    println!("decoded {:?}", got.steps);
}
