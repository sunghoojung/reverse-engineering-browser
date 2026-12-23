//! The steps of a run, one line for each: what the instruction was and what it did.
use super::{Cell, Event, GONE, Holds, Open, Part, Told, WROTE, Way, model, value_words};
use crate::vm_state::value::{Tag, Value};
use serde_json::{Value as Json, json};

/// Steps read for one page when only some are wanted.
const READ: u32 = 2_000_000;

/// Which steps a page has.
pub enum Wanted {
    All,
    /// Those that ran this operation.
    Op(String),
    /// Those at this place of a program: of this one, or of any.
    Place(i64, Option<u32>),
    /// Those whose instruction changed this cell, or something in this list, region or
    /// memory.
    Writes(String),
}

impl Open {
    pub fn steps(&self, from: u32, limit: usize, wanted: &Wanted) -> Result<Json, String> {
        let from = self.check(from)?;
        let steps = self.machine.steps();
        let (mut rows, mut next) = (Vec::new(), None);
        // A list has no last write of its own, so its items are looked for.
        let whole = match wanted {
            Wanted::Writes(id) => self.row(id).map(|row| row.holds),
            _ => None,
        };
        let whole = whole.filter(|holds| !matches!(holds, Holds::Value(_)));
        if whole.is_none()
            && let Wanted::Writes(id) = wanted
        {
            let cell = self.cell(id)?;
            let mut at = from;
            while let Some(write) = self.model.next_write(&self.machine, cell, at) {
                if rows.len() == limit {
                    next = Some(write.step - 1);
                    break;
                }
                rows.push(self.step_answer(write.step - 1));
                at = write.step;
            }
        } else {
            let op: Option<Value> = match wanted {
                Wanted::Op(name) => Some(self.op_named(name)?),
                _ => None,
            };
            let mut at = from;
            while at < steps {
                if rows.len() == limit || at - from >= READ {
                    next = Some(at);
                    break;
                }
                let fits = match wanted {
                    Wanted::Writes(_) => {
                        at < self.last()
                            && whole.is_some_and(|holds| {
                                let mut events = self.machine.events(at + 1);
                                events.any(|event| self.is_inside(self.machine.event(event), holds))
                            })
                    }
                    Wanted::Op(_) => self.model.op(&self.machine, at) == op,
                    Wanted::Place(place, code) => {
                        self.model.place(&self.machine, at) == Some(*place)
                            && code.is_none_or(|code| self.model.code(at) == code)
                    }
                    _ => true,
                };
                if fits {
                    rows.push(self.step_answer(at));
                }
                at += 1;
            }
        }
        Ok(json!({"total_steps": steps, "rows": rows, "next_step": next}))
    }

    /// Whether a change is in a list, a region or a memory. The position can be an item
    /// of the registers and moves at every step, so it does not count.
    fn is_inside(&self, event: Event, holds: Holds) -> bool {
        let (place, part) = match event {
            Event::One(cell, _) if self.model.position() == Some(cell) => return false,
            Event::One(cell, _) => cell,
            Event::Many(bulk) => (bulk.place, Part::Itself),
        };
        let address = match part {
            Part::Item(word) => word as i64 * 4,
            _ => -1,
        };
        match holds {
            Holds::Value(cell) => cell == (place, part),
            Holds::List(list) => place == list,
            Holds::Slots(nth) => {
                let region = &self.model.regions()[nth];
                Some(place) == self.model.memory() && (region.from..region.to).contains(&address)
            }
            Holds::Bytes(memory, from, to) => {
                let inside = (from as i64..to as i64).contains(&address);
                place == memory
                    && (inside || part == Part::Itself)
                    && !self.noise.contains(&(place, part))
            }
        }
    }

    fn op_named(&self, name: &str) -> Result<Value, String> {
        let found = self
            .listing()
            .ops
            .iter()
            .find(|op| self.model.op_words(&self.machine, op.op) == name);
        found
            .map(|op| op.op)
            .ok_or_else(|| format!("No step ran an operation {name}"))
    }

    /// Whether all that a step did is known and was checked at it.
    pub(super) fn is_understood(&self, step: u32) -> bool {
        self.explains(&self.model.told(&self.machine, step), step)
    }

    fn explains(&self, told: &Told, step: u32) -> bool {
        told.is_sure() && !self.leaves_more(step, told.writes)
    }

    /// Whether a step changed something besides what it is known to write. What was
    /// taken off a list does not count, and neither does what a function in
    /// WebAssembly keeps outside the machine's own slots.
    fn leaves_more(&self, step: u32, own: Option<Cell>) -> bool {
        let machine = &self.machine;
        step < self.last() && machine.events(step + 1).any(|event| match machine.event(event) {
            Event::Many(bulk) => {
                let first = (bulk.place, Part::Item(bulk.from));
                (own != Some(first) || bulk.count > 1) && !machine.at(first, step + 1).is_absent()
            }
            Event::One(cell, value) => {
                let inside = |word: u64| self.model.slot_of(word as i64 * 4).is_some();
                let counts = match cell.1 {
                    Part::Length => false,
                    Part::Item(word) if machine.is_memory(cell.0) => inside(word),
                    _ => !machine.site.wasm,
                };
                let own = own.is_some_and(|own| self.model.is_same(machine, own, cell));
                counts && !own && !value.is_absent() && !self.noise.contains(&cell)
            }
        })
    }

    pub fn step_answer(&self, step: u32) -> Json {
        let machine = &self.machine;
        let told = self.model.told(machine, step);
        let (word, bits) = machine.position(step);
        let (wrote, more) = self.wrote(step, told.writes);
        let jumped = (told.condition.is_some() || told.way == Way::Unknown)
            .then_some(told.jump.is_some());
        json!({
            "step": step, "code": self.model.code(step), "at": self.model.place(machine, step),
            "op": self.model.op(machine, step).map(|op| self.model.op_words(machine, op)),
            "does": self.told_words(&told, step, &[]).or_else(|| self.wrote_words(&wrote)),
            "understood": self.explains(&told, step), "checks": told.checked(),
            "wrote": wrote, "wrote_more": more,
            "reads": told.reads.iter().map(|cell| json!({
                "cell": model::id(machine, *cell), "name": self.model.name(machine, *cell, step),
                "value": value_words(self, *cell, step),
            })).collect::<Vec<_>>(),
            "went_to": told.jump, "jumped": jumped,
            "depth": machine.depth(step),
            "stream_word": word, "stream_bits": bits,
        })
    }

    /// What the instruction of a step changed, what it is about first.
    pub(super) fn wrote(&self, step: u32, own: Option<Cell>) -> (Vec<Json>, usize) {
        let machine = &self.machine;
        if step >= self.last() {
            return (Vec::new(), 0);
        }
        let after = step + 1;
        let mut cells: Vec<Cell> = own.into_iter().collect();
        let (mut many, mut more) = (Vec::new(), 0);
        for event in machine.events(after) {
            match machine.event(event) {
                Event::Many(bulk) => many.push(json!({
                    "cell": bulk.place.to_string(),
                    "name": self.model.name(machine, (bulk.place, Part::Itself), step),
                    "value": format!("{} items at once", bulk.count),
                })),
                Event::One(cell, value) => {
                    let dull = self.noise.contains(&cell) || value.tag() == Tag::Same;
                    let local = self.machine.site.wasm && !machine.is_memory(cell.0);
                    // The length of a list changes with its items.
                    let length = cell.1 == Part::Length;
                    if dull || local || length {
                        continue;
                    }
                    if cells
                        .iter()
                        .any(|one| self.model.is_same(machine, *one, cell))
                    {
                        continue;
                    }
                    if cells.len() < WROTE {
                        cells.push(cell);
                    } else {
                        more += 1;
                    }
                }
            }
        }
        let row = |cell: &Cell| {
            let value = machine.at(*cell, after);
            json!({
                "cell": model::id(machine, *cell), "name": self.model.name(machine, *cell, step),
                "value": if value.is_absent() { GONE.into() } else { value_words(self, *cell, after) },
            })
        };
        let mut out: Vec<Json> = cells.iter().map(row).collect();
        out.extend(many);
        (out, more)
    }
}
