//! The answers about a machine: what it is made of, what one instruction did, what
//! it held at a step, and what is behind one value.
mod copies;
mod look;
mod state;
mod steps;

use super::{
    finder::{Chosen, Sure, Verdict, What, codes::One, grouped},
    frames::{Frames, Turn},
    listing::{Line, Listing},
    machine::{Cell, Event, Machine, Part},
    meaning::{Told, Way},
    model::{self, Kind, Model},
    picture::{self, Span},
    rows::{self, Holds, Row},
    silent::Silent,
    trace,
};
use copies::Copies;
use serde_json::{Value as Json, json};
use std::{
    collections::HashSet,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};
pub use steps::Wanted;

/// Changes of one instruction that a row of the steps names.
const WROTE: usize = 4;
/// What an answer says of something that is no longer there.
const GONE: &str = "gone";
/// Steps back that are searched for the last time the machine was at a place.
const BACK: u32 = 500_000;

/// A dispatcher that was followed, with everything found out about it.
pub struct Open {
    pub machine: Machine,
    pub model: Model,
    pub rows: Vec<Row>,
    /// Cells that say nothing about the program: its position, and what the
    /// dispatcher itself works with.
    noise: HashSet<Cell>,
    /// Those of them that say where in a list or a memory something is.
    pointers: HashSet<Cell>,
    /// Those of them that a second variable of the program looks like.
    scratch: HashSet<Cell>,
    /// Locals of a function in WebAssembly that can be the values of the program, as
    /// nothing in the memory was found to be.
    locals: HashSet<Cell>,
    copies: Copies,
    listing: OnceLock<Listing>,
    silent: OnceLock<Silent>,
    frames: OnceLock<Frames>,
}

impl Open {
    /// The same for the tests, where nobody ends it.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(machine: Machine, chosen: Chosen) -> Self {
        Self::search(machine, chosen, &AtomicBool::new(false)).expect("nobody ends it")
    }

    /// Finds out what the machine is. `None` when `ended` was set before it was done.
    pub fn search(machine: Machine, chosen: Chosen, ended: &AtomicBool) -> Option<Self> {
        let model = Model::new(&machine, chosen, ended)?;
        let rows = rows::rows(&model, &machine);
        let noise = noise(&machine, &model, &rows);
        let values = |what: What| {
            let rows = rows.iter().filter(move |row| row.what == what);
            rows.filter_map(|row| match row.holds {
                Holds::Value(cell) => Some(cell),
                _ => None,
            })
        };
        let mut open = Self {
            pointers: values(What::StackPointer)
                .chain(values(What::Pointer))
                .collect(),
            scratch: values(What::Scratch).collect(),
            locals: values(What::Unknown)
                .filter(|cell| {
                    let is_local = machine.site.wasm && !machine.is_memory(cell.0);
                    is_local && model.regions().is_empty()
                })
                .collect(),
            machine,
            model,
            copies: Copies::default(),
            rows,
            noise,
            listing: OnceLock::new(),
            silent: OnceLock::new(),
            frames: OnceLock::new(),
        };
        open.name_left_over(ended);
        // Every answer about the program needs it.
        open.listing();
        Some(open)
    }

    /// Says of the locals of a function in WebAssembly which ones only ever have copies of
    /// what the instructions worked with.
    fn name_left_over(&mut self, ended: &AtomicBool) {
        let left: Vec<usize> = (0..self.rows.len())
            .take_while(|_| !ended.load(Ordering::Relaxed))
            .filter(|nth| {
                let row = &self.rows[*nth];
                matches!(row.holds, Holds::Value(cell) if row.what == What::Unknown
                    && self.is_local(cell)
                    && self.copies.is_all(self, cell))
            })
            .collect();
        for nth in left {
            let row = &mut self.rows[nth];
            (row.what, row.sure) = (What::Scratch, Sure::Likely);
            row.why = "What is left there is each time a copy of what the instruction worked with, so the handlers keep it for themselves.".into();
        }
        rows::sort(&mut self.rows);
    }

    /// Whether a cell is a local or a global of a function in WebAssembly without a use
    /// that is known, where the values of the program are in the memory.
    fn is_local(&self, cell: Cell) -> bool {
        self.machine.site.wasm
            && !self.machine.is_memory(cell.0)
            && !self.locals.contains(&cell)
            && !self.noise.contains(&cell)
    }

    pub fn listing(&self) -> &Listing {
        self.listing
            .get_or_init(|| Listing::new(&self.model, &self.machine))
    }

    fn silent(&self) -> &Silent {
        self.silent
            .get_or_init(|| Silent::new(&self.model, &self.machine))
    }

    fn frames(&self) -> &Frames {
        self.frames
            .get_or_init(|| Frames::new(&self.machine, &self.rows))
    }

    fn last(&self) -> u32 {
        self.machine.steps() - 1
    }

    fn check(&self, step: u32) -> Result<u32, String> {
        if step <= self.last() {
            Ok(step)
        } else {
            Err(format!(
                "The dispatcher ran {} times, so its last step is {}",
                self.machine.steps(),
                self.last()
            ))
        }
    }

    fn cell(&self, id: &str) -> Result<Cell, String> {
        model::parse_id(&self.machine, id).ok_or_else(|| format!("This machine has no cell {id}"))
    }

    fn row(&self, id: &str) -> Option<&Row> {
        self.rows.iter().find(|row| row.id == id)
    }

    /// What was found: whether it is a machine, what each value of it is for, and
    /// its operations.
    pub fn overview(&self, ops: usize) -> Json {
        let (verdict, note) = self.model.verdict();
        let (verdict, sure) = match verdict {
            Verdict::Vm(sure) => ("vm", Some(sure)),
            Verdict::No => ("none", None::<&Sure>),
        };
        let (from, steps) = self.model.looked();
        let [offset, other] = self.model.operation_offsets();
        let listing = self.listing();
        let known = listing
            .ops
            .iter()
            .filter(|op| self.is_known(op.first, op.last))
            .count();
        json!({
            "language": if self.machine.site.wasm { "webassembly" } else { "javascript" },
            "steps": self.machine.steps(),
            "dispatcher": {"sha256": self.machine.site.sha256, "paused_at": self.machine.site.paused},
            "whole": self.machine.ended.is_some(), "left_out": self.machine.ended,
            "verdict": verdict, "sure": sure, "note": (!note.is_empty()).then_some(note),
            "looked_at": {"from": from, "steps": steps},
            "sealed": self.model.is_sealed(),
            "position": self.model.position().map(|cell| model::id(&self.machine, cell)),
            "operation_offset": offset, "other_offset": other,
            "roles": self.rows.iter().map(|row| self.row_answer(row)).collect::<Vec<_>>(),
            "constants": self.constants(),
            "codes": self.codes(),
            "passed_over": (self.machine.passed_over.places > 0).then(|| json!({
                "places": self.machine.passed_over.places, "changes": self.machine.passed_over.changes,
            })),
            "operations": {
                "total": listing.ops.len(), "known": known,
                "places": listing.lines.len(), "steps_unread": listing.unread,
                "rows": listing.ops.iter().take(ops).map(|op| json!({
                    "op": self.model.op_words(&self.machine, op.op),
                    "runs": op.runs, "places": op.places, "first_step": op.first,
                    "does": self.does(op.first, op.last, &[]),
                })).collect::<Vec<_>>(),
            },
        })
    }

    fn row_answer(&self, row: &Row) -> Json {
        let mut answer = json!({
            "id": row.id, "name": row.name, "role": row.what, "sure": row.sure, "why": row.why,
        });
        let more = match row.holds {
            Holds::Value(_) => json!({"holds": "value"}),
            Holds::List(place) => {
                json!({"holds": "list", "length": rows::length(&self.machine, place, self.model.looked().0)})
            }
            Holds::Slots(nth) => {
                let region = &self.model.regions()[nth];
                json!({
                    "holds": "slots", "from": region.from, "slot_bytes": region.size,
                    "length": (region.to - region.from) / region.size,
                })
            }
            Holds::Bytes(_, from, to) => {
                json!({"holds": "bytes", "from": from, "length": to - from})
            }
        };
        let into = answer.as_object_mut().expect("an object");
        into.extend(more.as_object().expect("an object").clone());
        if let Some(twin) = &row.twin {
            into.insert("same_as".into(), json!(twin));
        }
        if row.also_memory {
            into.insert("also_memory".into(), json!(true));
        }
        answer
    }

    /// Lists that never changed and that nothing is said of: tables of constants.
    fn constants(&self) -> Vec<Json> {
        let Kind::JavaScript { found, .. } = &self.model.kind else {
            return Vec::new();
        };
        let from = found.from;
        let row = |place: &u32| {
            json!({
                "id": place.to_string(), "name": self.machine.path((*place, Part::Itself)),
                "length": self.machine.length(*place, from),
            })
        };
        found.constants.iter().map(row).collect()
    }

    /// The programs the interpreter ran, each with a number.
    fn codes(&self) -> Vec<Json> {
        let row = |(nth, one): (usize, &One)| {
            json!({
                "code": nth, "first_step": one.first, "steps": one.steps, "length": one.length,
                "places": self.listing().of(nth as u32).len(),
            })
        };
        let all = self.model.codes().map_or(&[][..], |codes| &codes.all);
        all.iter().enumerate().map(row).collect()
    }

    /// The instructions of a program in the order they stand, each as it ran first.
    pub fn program(&self, code: u32, from: Option<i64>, limit: usize) -> Result<Json, String> {
        let count = self.model.codes().map_or(1, |codes| codes.all.len());
        if code as usize >= count {
            return Err(match count {
                0 | 1 => "The interpreter ran one program: it is code 0".into(),
                _ => format!(
                    "The interpreter ran {count} programs, so the last is code {}",
                    count - 1
                ),
            });
        }
        let lines = self.listing().of(code);
        let start = from.map_or(0, |from| lines.partition_point(|line| line.at < from));
        // Those at one place stay together, so that the next page can start at a place.
        let mut end = lines.len().min(start + limit);
        while end < lines.len() && end > start && lines[end].at == lines[end - 1].at {
            end += 1;
        }
        let row = |line: &Line| {
            json!({
                "at": line.at, "op": self.model.op_words(&self.machine, line.op),
                "runs": line.runs, "first_step": line.first,
                "does": self.does(line.first, line.last, &line.next),
                "next": line.next, "more_next": line.more,
            })
        };
        Ok(json!({
            "code": code, "codes": count,
            "total": lines.len(), "rows": lines[start..end].iter().map(row).collect::<Vec<_>>(),
            "next_at": lines.get(end).map(|line| line.at),
        }))
    }

    fn is_known(&self, first: u32, last: u32) -> bool {
        self.is_understood(first) || first != last && self.is_understood(last)
    }

    /// What an instruction does, in the words of the run that says most. `next` is
    /// where it went on to in all of its runs.
    fn does(&self, first: u32, last: u32, next: &[i64]) -> Option<String> {
        let mut told = self.model.told(&self.machine, first);
        let mut step = first;
        if !told.is_sure() && first != last {
            let other = self.model.told(&self.machine, last);
            let says = |told: &Told| {
                (
                    told.is_sure(),
                    told.right.is_some(),
                    told.condition.is_some(),
                )
            };
            if says(&other) > says(&told) {
                (told, step) = (other, last);
            }
        }
        if told.condition.is_some() && told.goal.is_none() && told.jump.is_none() {
            // This run went on, so the other place is the one it jumps to.
            let on = self.model.place(&self.machine, step + 1);
            told.goal = match next {
                [one, other] if Some(*one) == on => Some(*other),
                [other, one] if Some(*one) == on => Some(*other),
                _ => None,
            };
        }
        self.told_words(&told, step, next)
            .or_else(|| self.wrote_words(&self.wrote(step, &told).rows))
    }

    /// What an instruction left behind, when it is not known how it came to it.
    fn wrote_words(&self, wrote: &[Json]) -> Option<String> {
        let one = wrote.iter().find(|one| one["value"] != GONE)?;
        Some(format!(
            "{} gets {}",
            one["name"].as_str()?,
            one["value"].as_str()?
        ))
    }

    /// One instruction as a line of a program. What is only a guess says so.
    fn told_words(&self, told: &Told, step: u32, next: &[i64]) -> Option<String> {
        let mut parts = Vec::new();
        match (&told.left, &told.right) {
            (Some(left), Some(right)) => {
                let left = self.apart(left, right, told, step);
                let maybe = if told.sure { "" } else { "maybe " };
                let or = told.other.iter().map(|other| format!(", or {other}"));
                parts.push(format!("{maybe}{left} = {right}{}", or.collect::<String>()));
            }
            // What a call or a return changed is what the other call has there.
            (Some(left), None) if self.frames().turn(step).is_none() => {
                let value = told
                    .writes
                    .map(|cell| self.model.value(&self.machine, cell, step + 1));
                parts.push(format!(
                    "{left} gets {}",
                    value.unwrap_or_else(|| "a value".into())
                ));
            }
            _ => {}
        }
        parts.extend(
            self.call_words(told, step)
                .or_else(|| way_words(told, next)),
        );
        // Of a value that nothing explains it is not known what was read for it, and a
        // return takes the call off.
        if told.dropped > 0 && !told.blank && self.frames().turn(step).is_none() {
            let more = if told.reads.is_empty() { "" } else { " more" };
            let count = grouped(told.dropped as usize);
            parts.push(format!("takes {count}{more} off the stack"));
        }
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    /// What was written, by its own place when it is called like what was read: an
    /// instruction that pushes the top again, or one that takes it off into the slot
    /// below, would be `top = top`.
    fn apart(&self, left: &str, right: &str, told: &Told, step: u32) -> String {
        match told.writes {
            Some(cell) if left == right && !told.reads.contains(&cell) => {
                self.model.name(&self.machine, cell, step + 1)
            }
            _ => left.into(),
        }
    }

    fn call_words(&self, told: &Told, step: u32) -> Option<String> {
        let word = match self.frames().turn(step)? {
            Turn::Call => "call",
            Turn::Return(_) => "return to",
        };
        let to = told
            .jump
            .or_else(|| self.model.place(&self.machine, step + 1))?;
        let of = told.code.map(|code| format!(" of program {code}"));
        Some(format!("{word} {to}{}", of.unwrap_or_default()))
    }

    /// Where a value came from, or the instructions that read it.
    pub fn trace(&self, id: &str, step: u32, forward: bool, limit: usize) -> Result<Json, String> {
        let step = self.check(step)?;
        let cell = self.cell(id).map_err(|why| match self.row(id) {
            // Each of its items has a history of its own.
            Some(_) => format!(
                "{id} is many values: follow one of its items, by the id that get_vm_state gives it"
            ),
            None => why,
        })?;
        let start = json!({
            "cell": id, "step": step, "name": self.model.name(&self.machine, cell, step),
            "value": self.model.value(&self.machine, cell, step),
        });
        let known = (self.frames(), self.silent());
        if forward {
            let explains = |told: &Told, step| self.explains(told, step);
            let of = (cell, step);
            let uses = trace::uses(&self.model, &self.machine, known, explains, of, limit);
            return Ok(json!({
                "of": start, "direction": "forward",
                "rows": uses.steps.iter().map(|step| self.step_answer(*step)).collect::<Vec<_>>(),
                "written_over_by": uses.until, "next_step": uses.next,
                "steps_unread": uses.unread, "first_unread": uses.first_unread,
            }));
        }
        let trace = trace::back(&self.model, &self.machine, known, cell, step, limit);
        let rows = trace.nodes.iter().enumerate().map(|(nth, node)| {
            let told = node.step.map(|step| self.model.told(&self.machine, step));
            json!({
                "node": nth, "depth": node.depth, "step": node.step,
                "code": node.step.map(|step| self.model.code(step)),
                "at": node.step.and_then(|step| self.model.place(&self.machine, step)),
                "cell": model::id(&self.machine, node.cell),
                "name": self.model.name(&self.machine, node.cell, node.step.unwrap_or(0)),
                "value": node.value,
                "sure": node.sure,
                "does": told.and_then(|told| self.told_words(&told, node.step?, &[])),
                "from": node.from,
                "end": match node.step {
                    None => Some("start"),
                    _ if !node.followed => Some("not_followed"),
                    _ if !node.known && node.by_call => Some("call"),
                    _ if !node.known => Some("unknown"),
                    _ => node.from.is_empty().then_some("constant"),
                },
            })
        });
        Ok(
            json!({"of": start, "direction": "back", "rows": rows.collect::<Vec<_>>(), "unfinished": trace.open}),
        )
    }

    /// How rows, or single cells, behave over many steps.
    pub fn pictures(&self, ids: &[&str], from: u32, to: u32, columns: u32) -> Result<Json, String> {
        let (from, to) = (self.check(from)?, self.check(to)?);
        if to < from {
            return Err("The last step is before the first".into());
        }
        let span = Span::new(from, to + 1, columns);
        let mut out = Vec::new();
        for id in ids {
            let of = |row: &Row| picture::of(&self.model, &self.machine, self.listing(), row, span);
            let mut one = match self.row(id) {
                Some(row) => of(row),
                None => of(&Row {
                    id: String::new(),
                    name: String::new(),
                    what: What::Unknown,
                    sure: Sure::Unsure,
                    why: String::new(),
                    holds: Holds::Value(self.cell(id)?),
                    twin: None,
                    also_memory: false,
                }),
            };
            one["id"] = json!(id);
            out.push(one);
        }
        Ok(json!({"from": from, "to": to, "columns": span.columns, "rows": out}))
    }

    /// The step before that was at the same place, among the steps that are searched.
    fn last_here(&self, step: u32) -> Option<u32> {
        let here = |step| (self.model.code(step), self.model.place(&self.machine, step));
        let place = here(step);
        place.1?;
        let mut back = (step.saturating_sub(BACK)..step).rev();
        back.find(|one| here(*one) == place)
    }
}

/// Where an instruction goes on, when that is not only the next one. `next` is where
/// it went in all of its runs.
fn way_words(told: &Told, next: &[i64]) -> Option<String> {
    let to = told.goal.or(told.jump);
    let maybe = if told.way == Way::Guess { "maybe " } else { "" };
    if let Some(when) = &told.condition {
        let or = told
            .or
            .as_ref()
            .map_or(String::new(), |or| format!(" or {or}"));
        let goes = to.map_or_else(|| "jump".into(), |to| format!("go to {to}"));
        return Some(format!("{goes} {maybe}if {when}{or}"));
    }
    match (told.way, told.jump, told.code) {
        (_, Some(to), Some(code)) => Some(format!("goes to {to} of program {code}")),
        (Way::Known, Some(to), _) => Some(format!("go to {to}")),
        (Way::Always, Some(to), _) => Some(format!("goes to {to}, as each time it ran")),
        (Way::Unknown, ..) if next.len() > 1 => {
            let all: Vec<String> = next.iter().map(i64::to_string).collect();
            Some(format!("goes to {}, it is not known why", all.join(" or ")))
        }
        (Way::Unknown, Some(to), _) => Some(format!("goes to {to}, it is not known why")),
        (_, Some(to), _) => Some(format!("goes to {to}")),
        _ => None,
    }
}

/// Words of a memory that change this often, in a hundredth of the steps, belong to
/// the interpreter and not to the program.
const BUSY: u32 = 40;

fn noise(machine: &Machine, model: &Model, rows: &[Row]) -> HashSet<Cell> {
    let mut noise: HashSet<Cell> = HashSet::new();
    for row in rows {
        let own = matches!(
            row.what,
            What::Position
                | What::Instruction
                | What::StackPointer
                | What::Pointer
                | What::Alias
                | What::Scratch
                | What::Counter
        );
        if let Holds::Value(cell) = row.holds
            && own
        {
            noise.insert(cell);
        }
    }
    if let Some(memory) = model.memory() {
        let (from, steps) = model.looked();
        let mut often: super::finder::window::Map<u64, u32> = Default::default();
        for event in machine.events(from).end..machine.events(from + steps - 1).end {
            if let Event::One((place, Part::Item(word)), _) = machine.event(event)
                && place == memory
                && model.slot_of(word as i64 * 4).is_none()
            {
                *often.entry(word).or_default() += 1;
            }
        }
        let busy = often
            .into_iter()
            .filter(|(_, times)| times * 100 >= steps * BUSY);
        noise.extend(busy.map(|(word, _)| (memory, Part::Item(word))));
    }
    noise
}

fn value_words(open: &Open, cell: Cell, step: u32) -> String {
    open.model.value(&open.machine, cell, step)
}
