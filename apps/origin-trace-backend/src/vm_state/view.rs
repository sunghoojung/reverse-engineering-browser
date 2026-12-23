//! The answers about a machine: what it is made of, what one instruction did, what
//! it held at a step, and what is behind one value.
mod look;
mod state;
mod steps;

use super::{
    finder::{Sure, Verdict, What},
    listing::{Line, Listing},
    machine::{Cell, Event, Machine, Part},
    meaning::Told,
    model::{self, Kind, Model},
    picture::{self, Span},
    rows::{self, Holds, Row},
    silent::Silent,
    trace,
};
use serde_json::{Value as Json, json};
use std::{collections::HashSet, sync::OnceLock};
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
    listing: OnceLock<Listing>,
    silent: OnceLock<Silent>,
}

impl Open {
    pub fn new(machine: Machine, chosen: super::finder::Chosen) -> Self {
        let model = Model::new(&machine, chosen);
        let rows = rows::rows(&model, &machine);
        let noise = noise(&machine, &model, &rows);
        Self {
            machine,
            model,
            rows,
            noise,
            listing: OnceLock::new(),
            silent: OnceLock::new(),
        }
    }

    pub fn listing(&self) -> &Listing {
        self.listing
            .get_or_init(|| Listing::new(&self.model, &self.machine))
    }

    fn silent(&self) -> &Silent {
        self.silent
            .get_or_init(|| Silent::new(&self.model, &self.machine))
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
            "roles": self.rows.iter().map(|row| self.row_answer(row)).collect::<Vec<_>>(),
            "constants": self.constants(),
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
                json!({"holds": "list", "length": self.machine.length(place, self.model.looked().0)})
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

    /// The instructions of the program in the order they stand, each as it ran first.
    pub fn program(&self, from: Option<i64>, limit: usize) -> Json {
        let lines = &self.listing().lines;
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
        json!({
            "total": lines.len(), "rows": lines[start..end].iter().map(row).collect::<Vec<_>>(),
            "next_at": lines.get(end).map(|line| line.at),
        })
    }

    fn is_known(&self, first: u32, last: u32) -> bool {
        let told = |step| self.model.told(&self.machine, step);
        let known =
            |told: Told| told.right.is_some() || told.jump.is_some() || told.condition.is_some();
        known(told(first)) || first != last && known(told(last))
    }

    /// What an instruction does, in the words of the run that is understood. `next` is
    /// where it went on to in all of its runs.
    fn does(&self, first: u32, last: u32, next: &[i64]) -> Option<String> {
        let mut told = self.model.told(&self.machine, first);
        if told.condition.is_some() && told.jump.is_none() {
            // The first run went on, so the other place is the one it jumps to.
            let on = self.model.place(&self.machine, first + 1);
            told.jump = match next {
                [one, other] if Some(*one) == on => Some(*other),
                [other, one] if Some(*one) == on => Some(*other),
                _ => None,
            };
        }
        if told.right.is_none() && told.jump.is_none() && first != last {
            let other = self.model.told(&self.machine, last);
            if other.right.is_some() || other.jump.is_some() {
                return self.told_words(&other, last);
            }
        }
        self.told_words(&told, first)
            .or_else(|| self.wrote_words(&self.wrote(first, None).0))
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

    /// One instruction as a line of a program.
    fn told_words(&self, told: &Told, step: u32) -> Option<String> {
        let mut parts = Vec::new();
        match (&told.left, &told.right) {
            (Some(left), Some(right)) => parts.push(format!("{left} = {right}")),
            (Some(left), None) => {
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
        match (told.jump, &told.condition) {
            (Some(to), None) => parts.push(format!("go to {to}")),
            (Some(to), Some(when)) => parts.push(format!("go to {to} if {when}")),
            (None, Some(when)) => parts.push(format!("jump if {when}")),
            (None, None) => {}
        }
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    /// Where a value came from, or the instructions that read it.
    pub fn trace(&self, id: &str, step: u32, forward: bool, limit: usize) -> Result<Json, String> {
        let (cell, step) = (self.cell(id)?, self.check(step)?);
        let start = json!({
            "cell": id, "step": step, "name": self.model.name(&self.machine, cell, step),
            "value": self.model.value(&self.machine, cell, step),
        });
        if forward {
            let uses = trace::uses(&self.model, &self.machine, self.silent(), cell, step, limit);
            return Ok(json!({
                "of": start, "direction": "forward",
                "rows": uses.steps.iter().map(|step| self.step_answer(*step)).collect::<Vec<_>>(),
                "written_over_by": uses.until, "next_step": uses.next,
            }));
        }
        let trace = trace::back(&self.model, &self.machine, self.silent(), cell, step, limit);
        let rows = trace.nodes.iter().enumerate().map(|(nth, node)| {
            let told = node.step.map(|step| self.model.told(&self.machine, step));
            json!({
                "node": nth, "depth": node.depth, "step": node.step,
                "at": node.step.and_then(|step| self.model.place(&self.machine, step)),
                "cell": model::id(&self.machine, node.cell),
                "name": self.model.name(&self.machine, node.cell, node.step.unwrap_or(0)),
                "value": node.value,
                "does": told.and_then(|told| self.told_words(&told, node.step?)),
                "from": node.from,
                "end": match node.step {
                    None => Some("start"),
                    _ if !node.followed => Some("not_followed"),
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
        let place = self.model.place(&self.machine, step)?;
        let mut back = (step.saturating_sub(BACK)..step).rev();
        back.find(|one| self.model.place(&self.machine, *one) == Some(place))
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
