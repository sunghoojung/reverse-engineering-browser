//! The program as it ran: every place of it with its instruction, how often it
//! ran and where it went on, and every operation with how often it ran.
use super::{finder::window::Map, machine::Machine, model::Model, value::Value};

/// Places an instruction went on to that are kept.
const NEXT: usize = 8;
/// Threads that read the steps, and the fewest steps worth one.
const THREADS: u32 = 6;
const SHARE: u32 = 20_000;

/// One instruction of the program. A program that changes itself can have more than
/// one at a place.
pub struct Line {
    /// Which of the programs it stands in.
    pub code: u32,
    pub at: i64,
    pub op: Value,
    pub runs: u32,
    pub first: u32,
    pub last: u32,
    /// Where the program went on, in the order it did, and whether there are more.
    pub next: Vec<i64>,
    pub more: bool,
}

pub struct Op {
    pub op: Value,
    pub runs: u32,
    pub first: u32,
    pub last: u32,
    /// Places of the program that have it.
    pub places: u32,
}

#[derive(Default)]
pub struct Listing {
    /// By program and place.
    pub lines: Vec<Line>,
    /// What runs most, first.
    pub ops: Vec<Op>,
    /// Steps at which no instruction could be read.
    pub unread: u32,
}

type Lines = Map<(u32, i64, Value), Line>;

impl Listing {
    pub fn new(model: &Model, machine: &Machine) -> Self {
        let steps = machine.steps();
        let share = steps.div_ceil(THREADS).max(SHARE);
        let parts: Vec<(Lines, u32)> = std::thread::scope(|scope| {
            let starts = (0..steps).step_by(share as usize);
            let work: Vec<_> = starts
                .map(|from| {
                    scope.spawn(move || read(model, machine, from, steps.min(from + share)))
                })
                .collect();
            work.into_iter()
                .map(|one| one.join().expect("reading steps does not fail"))
                .collect()
        });
        let mut all: Lines = Map::default();
        let mut unread = 0;
        for (lines, missed) in parts {
            unread += missed;
            for (key, line) in lines {
                match all.get_mut(&key) {
                    None => {
                        all.insert(key, line);
                    }
                    Some(one) => {
                        one.runs += line.runs;
                        one.last = line.last;
                        one.more |= line.more;
                        line.next.into_iter().for_each(|next| one.go(next));
                    }
                }
            }
        }
        let mut lines: Vec<Line> = all.into_values().collect();
        lines.sort_unstable_by_key(|line| (line.code, line.at, line.first));
        let mut ops: Map<Value, Op> = Map::default();
        for line in &lines {
            let one = ops.entry(line.op).or_insert(Op {
                op: line.op,
                runs: 0,
                first: line.first,
                last: line.last,
                places: 0,
            });
            one.runs += line.runs;
            one.first = one.first.min(line.first);
            one.last = one.last.max(line.last);
            one.places += 1;
        }
        let mut ops: Vec<Op> = ops.into_values().collect();
        ops.sort_unstable_by_key(|one| (std::cmp::Reverse(one.runs), one.first));
        Self { lines, ops, unread }
    }
}

impl Listing {
    /// The lines of one of the programs.
    pub fn of(&self, code: u32) -> &[Line] {
        let from = self.lines.partition_point(|line| line.code < code);
        let to = self.lines.partition_point(|line| line.code <= code);
        &self.lines[from..to]
    }
}

impl Line {
    fn go(&mut self, to: i64) {
        if self.next.contains(&to) {
            return;
        }
        if self.next.len() < NEXT {
            self.next.push(to);
        } else {
            self.more = true;
        }
    }
}

fn read(model: &Model, machine: &Machine, from: u32, to: u32) -> (Lines, u32) {
    let mut lines: Lines = Map::default();
    let mut unread = 0;
    let mut place = model.place(machine, from);
    for step in from..to {
        let next = (step + 1 < machine.steps())
            .then(|| model.place(machine, step + 1))
            .flatten();
        match (place, model.op(machine, step)) {
            (Some(at), Some(op)) => {
                let code = model.code(step);
                let line = lines.entry((code, at, op)).or_insert_with(|| Line {
                    code,
                    at,
                    op,
                    runs: 0,
                    first: step,
                    last: step,
                    next: Vec::new(),
                    more: false,
                });
                line.runs += 1;
                line.last = step;
                // Where another program stands is no place of this one.
                if let Some(next) = next.filter(|_| model.code(step + 1) == code) {
                    line.go(next);
                }
            }
            _ => unread += 1,
        }
        place = next;
    }
    (lines, unread)
}
