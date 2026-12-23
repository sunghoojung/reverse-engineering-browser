//! One value in full: a text, the items of a list, the names of an object, or bytes
//! of a memory.
use super::{Cell, Holds, Open, Part, model, value_words};
use crate::vm_state::{
    finder::window::{behind, standing},
    model::place_of,
    value::Tag,
};
use serde_json::{Value as Json, json};

impl Open {
    /// `from` and `limit` count the characters, items, names or bytes.
    pub fn look(&self, id: &str, step: u32, from: u64, limit: u64) -> Result<Json, String> {
        let step = self.check(step)?;
        let holds = self.row(id).map(|row| row.holds);
        let mut answer = match holds {
            Some(Holds::Slots(nth)) => {
                let region = &self.model.regions()[nth];
                let memory = self.model.memory().unwrap_or(0);
                let all = ((region.to - region.from) / region.size) as u64;
                let items = (from..all.min(from.saturating_add(limit))).map(|nth| {
                    let at = region.from + nth as i64 * region.size;
                    self.item(at, (memory, Part::Item(at as u64 / 4)), step)
                });
                page("slots", "items", items.collect(), from, all)
            }
            Some(Holds::Bytes(memory, start, end)) if id.contains('@') => self.memory(
                memory,
                start.saturating_add(from),
                limit.min((end - start).saturating_sub(from)),
                end,
                step,
            ),
            _ => self.look_at(self.cell(id)?, step, from, limit),
        };
        let into = answer.as_object_mut().expect("an object");
        into.insert("cell".into(), json!(id));
        into.insert("step".into(), json!(step));
        Ok(answer)
    }

    fn look_at(&self, cell: Cell, step: u32, from: u64, limit: u64) -> Json {
        let machine = &self.machine;
        if machine.is_memory(cell.0) {
            // `4@1024` starts at that byte, and `4` at the first.
            let start = if let Part::Item(word) = cell.1 {
                word * 4
            } else {
                0
            };
            let mut answer = self.memory(
                cell.0,
                start.saturating_add(from),
                limit,
                machine.length(cell.0, step),
                step,
            );
            answer["name"] = json!(self.model.name(machine, cell, step));
            if matches!(cell.1, Part::Item(_)) {
                answer["value"] = json!(value_words(self, cell, step));
            }
            return answer;
        }
        // What is the same as something else stands there, at the shorter way.
        let mut place = place_of(machine, cell);
        let mut value = machine.at(cell, step);
        if value.tag() == Tag::Same {
            let (there, held) = behind(machine, value.bits() as u32, step);
            (place, value) = (Some(there), held);
        }
        let mut answer = match (value.tag(), place) {
            (Tag::Text, _) => {
                let bytes = machine.texts.read(value.bits(), u64::MAX);
                let text = String::from_utf8_lossy(&bytes);
                let shown: String = text
                    .chars()
                    .skip(from as usize)
                    .take(limit as usize)
                    .collect();
                let (all, count) = (text.chars().count() as u64, shown.chars().count() as u64);
                let next = from.checked_add(count).filter(|next| *next < all);
                json!({"kind": "text", "text": shown, "from": from, "total": all, "next": next})
            }
            (Tag::List | Tag::Object, Some(place)) => {
                let mut answer = self.inside(place, step, from, limit);
                let list = value.tag() == Tag::List;
                answer["kind"] = json!(if list { "list" } else { "object" });
                answer["is"] = json!(model::kind(machine, place, step));
                if machine.at(cell, step).tag() == Tag::Same {
                    let there = standing(machine, place);
                    answer["stands_at"] =
                        json!({"cell": model::id(machine, there), "name": machine.path(there)});
                }
                answer
            }
            _ => json!({"kind": "value"}),
        };
        answer["name"] = json!(machine.path(cell));
        answer["value"] = json!(value_words(self, cell, step));
        answer
    }

    /// The items that are there, by their numbers, and behind them what has a name.
    fn inside(&self, place: u32, step: u32, from: u64, limit: u64) -> Json {
        let machine = &self.machine;
        let long = machine.length(place, step);
        let names: Vec<u32> = model::names(machine, place, step).collect();
        let (items, more) = machine.items(place, step, from, limit as usize);
        let mut rows: Vec<Json> = items
            .iter()
            .map(|at| self.item(*at as i64, (place, Part::Item(*at)), step))
            .collect();
        let first = from.saturating_sub(long) as usize;
        let room = if more.is_some() {
            0
        } else {
            limit as usize - rows.len()
        };
        let shown = names.iter().enumerate().skip(first).take(room);
        rows.extend(shown.map(|(nth, child)| {
            let cell = (*child, Part::Itself);
            json!({
                "at": long + nth as u64, "cell": model::id(machine, cell),
                "name": machine.own_name(*child), "value": value_words(self, cell, step),
            })
        }));
        let end = long.saturating_add(first.saturating_add(room) as u64);
        let total = long + names.len() as u64;
        let next = more.or((end < total).then_some(end));
        json!({"items": rows, "from": from, "total": total, "next": next})
    }

    fn item(&self, at: i64, cell: Cell, step: u32) -> Json {
        json!({
            "at": at, "cell": model::id(&self.machine, cell),
            "name": self.model.name(&self.machine, cell, step), "value": value_words(self, cell, step),
        })
    }

    fn memory(&self, memory: u32, from: u64, count: u64, end: u64, step: u32) -> Json {
        let count = count.min(end.saturating_sub(from));
        let hex = self.hex(memory, from, count, step);
        let next = from.checked_add(count).filter(|next| *next < end);
        json!({"kind": "bytes", "from": from, "bytes": hex, "total": end, "next": next})
    }
}

fn page(kind: &str, name: &str, rows: Vec<Json>, from: u64, all: u64) -> Json {
    let end = from.saturating_add(rows.len() as u64);
    json!({"kind": kind, name: rows, "from": from, "total": all, "next": (end < all).then_some(end)})
}
