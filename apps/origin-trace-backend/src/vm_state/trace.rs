//! Where a value came from, and what was made of it.
//!
//! Each instruction that has a rule says which cells it read. The last write of
//! each of these is another instruction, and so on back to a number the program
//! has or to what was there before the first step.
use super::{
    frames::Frames,
    machine::{Cell, Machine},
    meaning::Told,
    model::Model,
    silent::Silent,
};
use std::collections::{HashMap, VecDeque};

/// Steps looked at for the uses of one value in one answer.
const LOOKED: u32 = 200_000;

pub struct Node {
    /// The step whose instruction wrote the value. `None` for what the cell held
    /// when the replay came to the dispatcher first.
    pub step: Option<u32>,
    pub cell: Cell,
    pub value: String,
    /// The numbers of the nodes it was made of.
    pub from: Vec<usize>,
    /// Whether the instruction has a rule that gives the value, so that `from` is all
    /// of it, and whether that is more than a guess.
    pub known: bool,
    pub sure: bool,
    /// Whether it came with a guest call: what that got, or what it gave.
    pub by_call: bool,
    /// Whether it was gone on from. It was not when the answer was full.
    pub followed: bool,
    pub depth: u32,
}

pub struct Trace {
    pub nodes: Vec<Node>,
    /// Nodes that were reached and not gone on from, as the answer was full.
    pub open: usize,
}

/// How the value a cell holds at a step was made. The nearest instructions come
/// first.
pub fn back(
    model: &Model,
    machine: &Machine,
    (frames, silent): (&Frames, &Silent),
    cell: Cell,
    step: u32,
    most: usize,
) -> Trace {
    let mut nodes: Vec<Node> = Vec::new();
    let mut known: HashMap<(Cell, Option<u32>), usize> = HashMap::new();
    let mut left: VecDeque<usize> = VecDeque::new();
    let mut add =
        |nodes: &mut Vec<Node>, left: &mut VecDeque<usize>, cell: Cell, step: u32, depth: u32| {
            // What a step finds was written by the instruction before it.
            let by = silent.last_writer(model, machine, frames, cell, step);
            let nth = *known.entry((cell, by)).or_insert(nodes.len());
            if nth == nodes.len() {
                let value = model.value(machine, cell, step);
                nodes.push(Node {
                    step: by,
                    cell,
                    value,
                    from: Vec::new(),
                    known: by.is_none(),
                    sure: by.is_none(),
                    by_call: by.is_some_and(|by| frames.at(by) != frames.at(by + 1)),
                    followed: by.is_none(),
                    depth,
                });
                left.push_back(nth);
            }
            nth
        };
    add(&mut nodes, &mut left, cell, step, 0);
    while let Some(nth) = left.pop_front() {
        let Some(by) = nodes[nth].step else { continue };
        if nodes.len() >= most {
            left.push_front(nth);
            break;
        }
        nodes[nth].followed = true;
        let told = model.told(machine, by);
        // Its rule is about the cell it wrote to, and not about others it changed.
        let own = told
            .writes
            .is_some_and(|cell| model.is_same(machine, cell, nodes[nth].cell));
        if told.right.is_none() || !own {
            continue;
        }
        (nodes[nth].known, nodes[nth].sure) = (true, told.sure && !model.is_doubted());
        let depth = nodes[nth].depth + 1;
        for read in told.reads {
            let from = add(&mut nodes, &mut left, read, by, depth);
            if !nodes[nth].from.contains(&from) {
                nodes[nth].from.push(from);
            }
        }
    }
    Trace {
        nodes,
        open: left.len(),
    }
}

pub struct Uses {
    /// The steps whose instruction read the value.
    pub steps: Vec<u32>,
    /// Where the value was written over.
    pub until: Option<u32>,
    /// Where to go on looking, when this answer did not get to the end.
    pub next: Option<u32>,
    /// Steps in between that may have read it: it is not known what they did, or not all
    /// of it.
    pub unread: u32,
    pub first_unread: Option<u32>,
}

/// The instructions that read what a cell holds at a step, until it is written over.
/// `explains` says whether all that a step did is known.
pub fn uses(
    model: &Model,
    machine: &Machine,
    (frames, silent): (&Frames, &Silent),
    explains: impl Fn(&Told, u32) -> bool,
    (cell, step): (Cell, u32),
    most: usize,
) -> Uses {
    let until = silent.next_writer(model, machine, frames, cell, step);
    // The instruction that writes over it can read it first.
    let last = until.unwrap_or(machine.steps().saturating_sub(2));
    let mut uses = Uses {
        steps: Vec::new(),
        until,
        next: None,
        unread: 0,
        first_unread: None,
    };
    let (mut at, mut looked) = (step, 0);
    while at <= last {
        if looked >= LOOKED || uses.steps.len() >= most {
            uses.next = Some(at);
            break;
        }
        looked += 1;
        // Another call has another value under this name.
        if let Some(call) = frames.between(machine, cell, step, at) {
            at = call.to;
            continue;
        }
        let told = model.told(machine, at);
        let is_it = |read: &Cell| model.is_same(machine, *read, cell);
        if told.reads.iter().any(is_it) {
            uses.steps.push(at);
        } else if !explains(&told, at) {
            uses.unread += 1;
            uses.first_unread.get_or_insert(at);
        }
        at += 1;
    }
    uses
}
