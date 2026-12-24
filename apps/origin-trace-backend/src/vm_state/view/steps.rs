//! The steps of a run, one line for each: what the instruction was and what it did.
use super::{Cell, Event, GONE, Holds, Open, Part, Told, Turn, WROTE, model, value_words};
use crate::vm_state::{
    finder::window::is_write,
    rows::{list_at, moves},
    value::Value,
};
use serde_json::{Value as Json, json};

/// Steps read for one page when only some are wanted.
const READ: u32 = 2_000_000;

/// Items that came at once and are still looked at one by one.
const ONE_BY_ONE: u64 = 4096;

enum Change {
    One(Cell),
    /// So many items of a place from one on.
    Many(u32, u64, u64),
    /// Of a pointer, by more than the words of the step have it go.
    Pointer(Cell),
    /// Of the position, or of what else the interpreter keeps for itself.
    Interpreter,
    /// Of a variable the interpreter keeps for itself, to what it had not worked with.
    Another(Cell),
}

/// What a row says that an instruction changed.
#[derive(Default)]
pub(super) struct Wrote {
    pub rows: Vec<Json>,
    /// Others that are not named, and those of the interpreter's own values.
    pub more: usize,
    pub interpreter: usize,
}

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
        let moves = matches!(whole, Some(Holds::List(place)) if moves(&self.machine, place));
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
                                let holds = match holds {
                                    Holds::List(place) if moves => Holds::List(
                                        list_at(&self.machine, place, at + 1).unwrap_or(place),
                                    ),
                                    _ => holds,
                                };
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

    /// Whether all that a step did is known and was checked at it. Of a machine whose
    /// operation can be another number just as well no step is.
    pub(super) fn is_understood(&self, step: u32) -> bool {
        self.explains(&self.model.told(&self.machine, step), step)
    }

    pub(super) fn explains(&self, told: &Told, step: u32) -> bool {
        told.is_sure() && !self.model.is_doubted() && !self.leaves_more(step, told)
    }

    /// Whether a step changed something besides what it is known to write. What was
    /// taken off a list or cleared behind the top of a stack does not count, and neither
    /// do copies of what the instruction worked with. The locals of a function in
    /// WebAssembly are looked at only when the values of the program can be in them.
    fn leaves_more(&self, step: u32, told: &Told) -> bool {
        if step >= self.last() {
            return false;
        }
        let (machine, own) = (&self.machine, told.writes);
        let mut more = false;
        self.changes(step, told, |change| {
            let cell = match change {
                Change::Many(place, from, count) => {
                    let first = (place, Part::Item(from));
                    more |= (own != Some(first) || count > 1)
                        && !machine.at(first, step + 1).is_absent();
                    return;
                }
                Change::One(cell) => cell,
                Change::Pointer(cell) => {
                    more |= own != Some(cell);
                    return;
                }
                Change::Another(_) => {
                    more = true;
                    return;
                }
                Change::Interpreter => return,
            };
            let outside = matches!(cell.1, Part::Item(word)
                if machine.is_memory(cell.0) && self.model.slot_of(word as i64 * 4).is_none());
            let own = own.is_some_and(|own| self.model.is_same(machine, own, cell));
            more |= !own
                && !machine.at(cell, step + 1).is_absent()
                && !self.model.is_off(machine, cell, step + 1)
                && !((outside || self.locals.contains(&cell))
                    && self.copies.is_copy(self, cell, step));
        });
        more
    }

    /// What a step changed, without what only looks like it.
    fn changes(&self, step: u32, told: &Told, mut see: impl FnMut(Change)) {
        let (machine, after) = (&self.machine, step + 1);
        let turn = self.frames().turn(step);
        // A call or a return has pointers of its own.
        let is_told =
            |cell: Cell| turn.is_some() || told.tells_top && self.model.top_pointer() == Some(cell);
        let back = match &turn {
            Some(Turn::Return(call)) => Some(*call),
            _ => None,
        };
        // The caller has its own back.
        let is_back =
            |cell: Cell| back.is_some_and(|call| self.frames().is_back(machine, cell, call));
        let (mut lengths, mut filled) = (Vec::new(), Vec::new());
        for event in machine.events(after) {
            let (cell, value) = match machine.event(event) {
                Event::Many(bulk) if self.model.is_other_program(machine, bulk.place, step) => {
                    continue;
                }
                Event::One(cell, _) if self.model.is_other_program(machine, cell.0, step) => {
                    continue;
                }
                Event::Many(bulk) => {
                    let (place, from, count) = (bulk.place, bulk.from, bulk.count);
                    filled.push(place);
                    if back.is_some() && count <= ONE_BY_ONE {
                        let cells = (from..from + count).map(|at| (place, Part::Item(at)));
                        cells
                            .filter(|cell| !is_back(*cell))
                            .for_each(|cell| see(Change::One(cell)));
                    } else {
                        see(Change::Many(place, from, count));
                    }
                    continue;
                }
                Event::One(cell, value) => (cell, value),
            };
            if let Part::Item(at) = cell.1
                && self.model.is_opened(machine, (cell.0, at), step)
            {
                see(Change::Interpreter);
                continue;
            }
            // A local without a use that is known has what the dispatcher left there, or
            // something of the guest's.
            let local = self.is_local(cell);
            if (local || self.scratch.contains(&cell)) && !self.copies.is_copy(self, cell, step) {
                see(Change::Another(cell));
            } else if self.pointers.contains(&cell) && !is_told(cell) {
                see(Change::Pointer(cell));
            } else if local || self.noise.contains(&cell) {
                see(Change::Interpreter);
            } else if cell.1 == Part::Length {
                lengths.push(cell);
            } else {
                if filled.last() != Some(&cell.0) {
                    filled.push(cell.0);
                }
                // An object that is now nearer elsewhere was not written.
                if is_write(machine, machine.at(cell, step), value, after) && !is_back(cell) {
                    see(Change::One(cell));
                }
            }
        }
        // The length of a list changes with its items, and seldom alone.
        for cell in lengths {
            if !filled.contains(&cell.0) && !is_back(cell) {
                see(Change::One(cell));
            }
        }
    }

    pub fn step_answer(&self, step: u32) -> Json {
        let machine = &self.machine;
        let told = self.model.told(machine, step);
        let (word, bits) = machine.position(step);
        let wrote = self.wrote(step, &told);
        json!({
            "step": step, "code": self.model.code(step), "at": self.model.place(machine, step),
            "op": self.model.op(machine, step).map(|op| self.model.op_words(machine, op)),
            "does": self.told_words(&told, step, &[]).or_else(|| self.wrote_words(&wrote.rows)),
            "understood": self.explains(&told, step), "checks": told.checked(),
            "wrote": wrote.rows, "wrote_more": wrote.more, "interpreter_changes": wrote.interpreter,
            "reads": told.reads.iter().map(|cell| json!({
                "cell": model::id(machine, *cell), "name": self.model.name(machine, *cell, step),
                "value": value_words(self, *cell, step),
            })).collect::<Vec<_>>(),
            "went_to": told.jump, "jumped": told.jumped,
            "depth": machine.depth(step),
            "stream_word": word, "stream_bits": bits,
        })
    }

    /// What the instruction of a step changed, what it is about first.
    pub(super) fn wrote(&self, step: u32, told: &Told) -> Wrote {
        let machine = &self.machine;
        let mut wrote = Wrote::default();
        if step >= self.last() {
            return wrote;
        }
        let after = step + 1;
        let mut cells: Vec<Cell> = told.writes.into_iter().collect();
        let (mut many, mut others) = (Vec::new(), Vec::new());
        self.changes(step, told, |change| match change {
            Change::Many(place, _, count) => many.push(json!({
                "cell": place.to_string(),
                "name": self.model.name(machine, (place, Part::Itself), step),
                "value": format!("{count} items at once"),
            })),
            Change::Interpreter => wrote.interpreter += 1,
            Change::Another(cell) => others.push(cell),
            Change::Pointer(cell) if told.writes == Some(cell) => {}
            Change::Pointer(cell) => others.push(cell),
            Change::One(cell) => {
                let is_there = |one: &Cell| self.model.is_same(machine, *one, cell);
                if cells.iter().any(is_there) {
                } else if cells.len() < WROTE {
                    cells.push(cell);
                } else {
                    wrote.more += 1;
                }
            }
        });
        // What the program is known to have comes first.
        let room = WROTE.saturating_sub(cells.len()).min(others.len());
        wrote.more += others.len() - room;
        cells.extend(others.drain(..room));
        let row = |cell: &Cell| {
            let value = machine.at(*cell, after);
            json!({
                "cell": model::id(machine, *cell), "name": self.model.name(machine, *cell, step),
                "value": if value.is_absent() { GONE.into() } else { value_words(self, *cell, after) },
            })
        };
        wrote.rows = cells.iter().map(row).chain(many).collect();
        wrote
    }
}
