//! Everything a machine held at one step, and what is new since another.
use super::{Cell, Holds, Open, Part, Row, What, model, value_words};
use crate::vm_state::{
    finder::window::standing, finder_wasm::Region, machine::Event, model::slot_name, rows::list_at,
    value::Tag,
};
use serde_json::{Value as Json, json};
use std::collections::BTreeSet;

/// Changes back in the run that are read for the items of a long list that changed
/// last.
const EVENTS: u32 = 300_000;
/// Items of a program shown before the position and behind it.
const AROUND: u64 = 4;
const BEHIND: u64 = 16;

struct At {
    step: u32,
    /// The step it is compared with.
    against: u32,
    items: usize,
}

impl Open {
    /// `against` is the step before, when nothing else is asked for. `items` is how
    /// many items of each list are shown.
    pub fn state(&self, step: u32, against: Option<u32>, items: usize) -> Result<Json, String> {
        let step = self.check(step)?;
        let against = against
            .map(|step| self.check(step))
            .transpose()?
            .unwrap_or(step.saturating_sub(1));
        let at = At {
            step,
            against,
            items,
        };
        Ok(json!({
            "step": step, "steps": self.machine.steps(), "compared_with": against,
            "instruction": self.step_answer(step),
            "before": (step > 0).then(|| self.step_answer(step - 1)),
            "last_here": self.last_here(step),
            "call": self.frames().at(step).map(|call| json!({
                "from": call.from, "to": (call.to < self.machine.steps()).then_some(call.to),
            })),
            "rows": self.rows.iter().filter(|row| !is_whole_memory(self, row)).map(|row| self.row_at(row, &at)).collect::<Vec<_>>(),
        }))
    }

    fn row_at(&self, row: &Row, at: &At) -> Json {
        let mut answer = match row.holds {
            Holds::Value(cell) => self.cell_at(cell, at),
            Holds::List(place) => match list_at(&self.machine, place, at.step) {
                Some(place) => self.list_state(row, place, at),
                // It holds something else at this step.
                None => self.cell_at(standing(&self.machine, place), at),
            },
            Holds::Slots(nth) => self.slots_at(&self.model.regions()[nth], at),
            Holds::Bytes(memory, from, to) => {
                let place = self
                    .model
                    .place(&self.machine, at.step)
                    .and_then(|at| u64::try_from(at).ok());
                let from = place.map_or(from, |place| place.saturating_sub(AROUND).max(from));
                let to = to.min(from + BEHIND);
                json!({"from": from, "bytes": self.hex(memory, from, to - from, at.step)})
            }
        };
        let into = answer.as_object_mut().expect("an object");
        into.insert("id".into(), json!(row.id));
        into.insert("name".into(), json!(row.name));
        into.insert("role".into(), json!(row.what));
        answer
    }

    fn list_state(&self, row: &Row, place: u32, at: &At) -> Json {
        let machine = &self.machine;
        let long = machine.length(place, at.step);
        let shown = self.items_at(row, place, long, at);
        let there = if self.is_list(place, at.step) {
            long
        } else {
            machine.items(place, at.step, 0, usize::MAX).0.len() as u64
        };
        let items = shown
            .iter()
            .map(|item| self.cell_at((place, Part::Item(*item)), at));
        json!({
            "length": long, "items": items.collect::<Vec<_>>(),
            "items_left": there - shown.len() as u64,
        })
    }

    /// Whether every number below its length is an item. An object has some of them.
    fn is_list(&self, place: u32, step: u32) -> bool {
        let machine = &self.machine;
        machine.at(standing(machine, place), step).tag() == Tag::List
    }

    /// Which items of a list are shown: all of a short one, of a program those around
    /// the position, and of a long one those that changed last.
    fn items_at(&self, row: &Row, place: u32, long: u64, at: &At) -> Vec<u64> {
        if row.what == What::Program
            && !row.also_memory
            && let Some(position) = self
                .model
                .place(&self.machine, at.step)
                .and_then(|at| u64::try_from(at).ok())
        {
            let from = position.saturating_sub(AROUND);
            return (from..long.min(from + (at.items as u64).min(AROUND + BEHIND))).collect();
        }
        let (machine, list) = (&self.machine, self.is_list(place, at.step));
        let first = |most: usize| {
            if list {
                (0..long.min(most as u64)).collect()
            } else {
                machine.items(place, at.step, 0, most).0
            }
        };
        let all = first(at.items + 1);
        if all.len() <= at.items {
            return all;
        }
        let there = |item| list || !machine.at((place, Part::Item(item)), at.step).is_absent();
        let mut shown = BTreeSet::new();
        let end = self.machine.events(at.step).end;
        for event in (end.saturating_sub(EVENTS)..end).rev() {
            if shown.len() >= at.items {
                break;
            }
            if let Event::One((one, Part::Item(item)), _) = self.machine.event(event)
                && one == place
                && item < long
                && there(item)
            {
                shown.insert(item);
            }
        }
        for item in all {
            if shown.len() >= at.items {
                break;
            }
            shown.insert(item);
        }
        shown.into_iter().collect()
    }

    fn slots_at(&self, region: &Region, at: &At) -> Json {
        let machine = &self.machine;
        let (mut from, mut to) = (region.from, region.to);
        let mut top = None;
        if region.is_stack() {
            // An empty one points at the slot before its first.
            top = region
                .top(machine, at.step)
                .filter(|top| (from - region.size..=to).contains(top) && region.depth(*top) >= -1);
            // What is above the top is left over. The slot just taken off still shows.
            match (region.way, top) {
                (1, Some(top)) => (from, to) = (from, (top + region.size).min(to)),
                (-1, Some(top)) => (from, to) = (top.max(from), to),
                _ => {}
            }
        } else if let Some(first) = region
            .pointer
            .at(machine, at.step)
            .map(|pointer| pointer + region.add)
            && (from..to).contains(&first)
        {
            from = first;
        }
        let all = (to - from) / region.size;
        let shown = all.min(at.items as i64);
        if region.is_stack() {
            // Those at the top.
            match region.way {
                -1 => to = from + shown * region.size,
                _ => from = to - shown * region.size,
            }
        }
        let slots = (0..shown).map(|nth| {
            // The one that is filled first stands first.
            let slot = if region.way < 0 {
                to - (nth + 1) * region.size
            } else {
                from + nth * region.size
            };
            let cell = (
                self.model.memory().unwrap_or(0),
                Part::Item(slot as u64 / 4),
            );
            let mut one = self.cell_at(cell, at);
            one["name"] = json!(slot_name(machine, region, slot, at.step));
            one
        });
        json!({
            "length": (region.to - region.from) / region.size, "items": slots.collect::<Vec<_>>(),
            "items_left": all - shown, "top": top,
        })
    }

    /// One value, since when it is there, and what it was at the step it is compared
    /// with.
    fn cell_at(&self, cell: Cell, at: &At) -> Json {
        let machine = &self.machine;
        let now = value_words(self, cell, at.step);
        let was = value_words(self, cell, at.against);
        let (model, frames) = (&self.model, self.frames());
        let (low, high) = (at.step.min(at.against), at.step.max(at.against));
        let wrote = self
            .model
            .next_write(machine, cell, low)
            .is_some_and(|write| write.step <= high);
        json!({
            "id": model::id(machine, cell), "name": self.model.name(machine, cell, at.step), "value": now,
            "changed": wrote, "was": (wrote && was != now).then_some(was),
            "set_by": frames.last_set(model, machine, cell, at.step),
            "next_change": frames.next_set(model, machine, cell, at.step),
        })
    }

    pub fn hex(&self, memory: u32, from: u64, count: u64, step: u32) -> String {
        let mut out = String::with_capacity(count as usize * 2);
        for at in from..from + count {
            match self.machine.bytes(memory, at, 1, step) {
                Some(byte) => out.push_str(&format!("{byte:02x}")),
                None => break,
            }
        }
        out
    }
}

/// The memory of an instance is asked for by address, and stands in no state.
fn is_whole_memory(open: &Open, row: &Row) -> bool {
    row.what == What::Memory && open.model.memory().is_some()
}
