//! What the interpreter keeps of an instruction for itself, and what the instruction
//! did besides.
//!
//! Between two steps the variables of a dispatcher have what is left of the last
//! instruction: its numbers, what it read, what it came to. A second variable of the
//! guest looks the same from afar. So a value counts as left over only when it is the
//! same one of these on every run of the instruction that changed it.
use super::{Cell, Open, Part, Told};
use crate::vm_state::{
    finder::window::behind,
    model::place_of,
    spread::some_of,
    value::{Tag, Value},
};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

/// Changes of one variable that are looked at.
const LOOKED: usize = 1000;
/// Numbers of the program from the operation on, and values an instruction reads.
const NUMBERS: i64 = 8;
const READS: usize = 4;
/// A smaller number is easily the same as another by chance.
const SMALL: i64 = 0xffff;
/// Of so many runs one can be without a rule and says nothing then: a slot that gets
/// the value it had does not show, and what was worked with is not known.
const FEW: usize = 10;

/// The operations that only ever leave a copy, for each variable that was asked for.
#[derive(Default)]
pub struct Copies {
    known: Mutex<HashMap<Cell, Arc<HashSet<Value>>>>,
}

/// What one operation left in a variable.
struct Left {
    /// The numbers of the sources that had it every time.
    ways: Vec<usize>,
    first: Value,
    /// Whether it was not the same each time, or is no number that is there by chance.
    clear: bool,
}

impl Copies {
    /// Whether what a step left in a variable is a copy of what the instruction worked
    /// with.
    pub fn is_copy(&self, open: &Open, cell: Cell, step: u32) -> bool {
        let known = self.known.lock().unwrap().get(&cell).cloned();
        let copies = known.unwrap_or_else(|| {
            let copies = Arc::new(copies_in(open, cell));
            let mut known = self.known.lock().unwrap();
            known.insert(cell, copies.clone());
            copies
        });
        let op = open.model.op(&open.machine, step);
        op.is_some_and(|op| copies.contains(&op))
    }
}

fn copies_in(open: &Open, cell: Cell) -> HashSet<Value> {
    let machine = &open.machine;
    let writes = machine.writes(cell, 1, open.last());
    let steps: Vec<u32> = writes.map(|write| write.step - 1).collect();
    let mut runs: HashMap<Value, Vec<(u32, Told)>> = HashMap::new();
    for step in some_of(&steps, LOOKED) {
        if let Some(op) = open.model.op(machine, step) {
            let told = open.model.told(machine, step);
            runs.entry(op).or_default().push((step, told));
        }
    }
    let mut ops: HashMap<Value, Left> = HashMap::new();
    for (op, mut runs) in runs {
        let has_rule = |(_, told): &(u32, Told)| told.right.is_some();
        let without = runs.iter().filter(|run| !has_rule(run)).count();
        if without * FEW <= runs.len() {
            runs.retain(has_rule);
        }
        ops.extend(left_by(open, cell, &runs).map(|left| (op, left)));
    }
    // One that is always the same small number is a copy when others have it from
    // there too.
    let clear: HashSet<usize> = ops
        .values()
        .filter(|left| left.clear)
        .flat_map(|left| left.ways.iter().copied())
        .collect();
    let is_copy = |left: &Left| {
        !left.ways.is_empty() && (left.clear || left.ways.iter().any(|way| clear.contains(way)))
    };
    ops.retain(|_, left| is_copy(left));
    ops.into_keys().collect()
}

fn left_by(open: &Open, cell: Cell, runs: &[(u32, Told)]) -> Option<Left> {
    let mut all: Option<Left> = None;
    for (step, told) in runs {
        let value = held(open, cell, step + 1);
        let sources = open.sources(*step, told);
        let is_it = |way: &usize| match value {
            Some(_) => sources.get(*way) == Some(&value),
            None => true, // Nothing is left there.
        };
        let left = all.get_or_insert_with(|| Left {
            ways: (0..sources.len()).collect(),
            first: value.unwrap_or_default(),
            clear: value.is_none_or(|value| value.as_whole().is_none_or(|one| one.abs() > SMALL)),
        });
        left.ways.retain(is_it);
        left.clear |= value.is_some_and(|value| value != left.first);
    }
    all
}

/// What a cell holds, with an object as the place it stands at. `None` when it holds
/// nothing.
fn held(open: &Open, cell: Cell, step: u32) -> Option<Value> {
    let machine = &open.machine;
    let value = machine.at(cell, step);
    let place = match value.tag() {
        Tag::Same => behind(machine, value.bits() as u32, step).0,
        Tag::Object | Tag::List => place_of(machine, cell)?,
        Tag::Absent | Tag::Undefined => return None,
        // The words of a memory are whole numbers like any other.
        Tag::Word => return value.as_whole().map(Value::whole),
        _ => return Some(value),
    };
    Some(Value::new(Tag::Same, place.into()))
}

impl Open {
    /// What an instruction works with and comes to, always in the same order.
    fn sources(&self, step: u32, told: &Told) -> Vec<Option<Value>> {
        let (model, machine) = (&self.model, &self.machine);
        let Told { reads, writes, .. } = told;
        let place = |step| model.place(machine, step).map(Value::whole);
        let position = |step| model.position().and_then(|cell| held(self, cell, step));
        let mut out = vec![
            model.op(machine, step),
            place(step),
            place(step + 1),
            position(step),
            position(step + 1),
        ];
        let number = |cell: Option<&Cell>| match cell?.1 {
            Part::Item(at) => i64::try_from(at).ok().map(Value::whole),
            _ => None,
        };
        // A slot of a memory can be two words.
        let next = |cell: Option<&Cell>| match cell? {
            (place, Part::Item(at)) if machine.is_memory(*place) => {
                Some((*place, Part::Item(at + 1)))
            }
            _ => None,
        };
        for nth in 0..READS {
            let cell = reads.get(nth);
            out.extend([
                cell.and_then(|cell| held(self, *cell, step)),
                next(cell).and_then(|cell| held(self, cell, step)),
                number(cell),
            ]);
        }
        let own = writes.as_ref();
        out.extend([
            own.and_then(|cell| held(self, *cell, step + 1)),
            next(own).and_then(|cell| held(self, cell, step + 1)),
            own.and_then(|cell| held(self, *cell, step)),
            number(own),
            told.number.map(|number| Value::whole(number.into())),
        ]);
        out.extend(model.numbers(machine, step, NUMBERS));
        out
    }
}
