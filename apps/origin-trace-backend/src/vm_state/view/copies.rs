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
    finder_wasm::Number,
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
/// A smaller number is easily the same as another by chance. How often one up to so much
/// is, and how seldom one of about so many sources may have all by chance.
const SMALL: i64 = 0xffff;
const OFTEN: [(i64, f64); 3] = [(3, 0.4), (64, 0.1), (i64::MAX, 0.01)];
const WAYS: f64 = 32.0;
const SELDOM: f64 = 0.001;
/// Of the places an instruction has to do with, those of the program come first, and
/// those that known pointers go to are behind what it reads and writes.
const OF_PROGRAM: usize = 2;
const OF_POINTERS: usize = OF_PROGRAM + READS + 1;
/// Pointers of the machine, and operations that have to leave a second one of them.
const POINTERS: usize = 4;
const SEVERAL: usize = 3;
/// Of so many runs one can be without a rule and says nothing then: a slot that gets
/// the value it had does not show, and what was worked with is not known.
const FEW: usize = 10;

/// The operations that only ever leave a copy, for each variable that was asked for.
#[derive(Default)]
pub struct Copies {
    known: Mutex<HashMap<Cell, Arc<HashSet<Value>>>>,
}

/// Where a variable can have what is left in it from.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Way {
    /// The same as one of the sources, by its number.
    Same(usize),
    /// So far from one of the places.
    Near(usize, i64),
}

/// What one operation left in a variable.
struct Left {
    /// Those that were right every time.
    ways: Vec<Way>,
    /// The numbers of the sources that it had.
    had: HashSet<usize>,
    /// How far each run moved it, while that is the same.
    moved: Option<i64>,
    /// What was left at each place of the program, each once, and whether one of these
    /// is no number that is there by chance.
    seen: HashSet<(Option<i64>, Value)>,
    large: bool,
}

impl Left {
    /// How often one way is right for all of this by chance.
    fn chance(&self, way: Way) -> f64 {
        let often = |(_, value): &(Option<i64>, Value)| {
            let size = value.as_whole().map_or(i64::MAX, i64::abs);
            let mut all = OFTEN.iter();
            all.find(|(most, _)| size <= *most).map_or(0.0, |one| one.1)
        };
        let mut each: Vec<f64> = self.seen.iter().map(often).collect();
        each.sort_by(f64::total_cmp);
        // How far it is was worked out from one of them.
        let known = usize::from(matches!(way, Way::Near(..)));
        each.iter().skip(known).product()
    }

    /// Whether this way is right by no chance, from this operation alone.
    fn is_clear(&self, way: Way) -> bool {
        self.large && matches!(way, Way::Same(_)) || self.chance(way) * WAYS <= SELDOM
    }

    /// Whether what stands there can be left over this way. A pointer of the guest that
    /// the instruction moved stands beside what that read or wrote too.
    fn can_be(&self, way: Way) -> bool {
        match way {
            Way::Near(place, _) if place >= OF_POINTERS => false,
            Way::Near(place, _) => place < OF_PROGRAM || self.moved.is_none(),
            Way::Same(_) => true,
        }
    }
}

/// The ways that several operations have together by no chance. Of those that leave
/// something there and have the source, any can be the ones that have it from there.
fn clear_ways(ops: &HashMap<Value, Left>) -> HashSet<Way> {
    let mut chances: HashMap<Way, Vec<f64>> = HashMap::new();
    for left in ops.values() {
        for way in left.ways.iter().filter(|way| left.can_be(**way)) {
            let chance = if left.is_clear(*way) {
                0.0
            } else {
                left.chance(*way)
            };
            chances.entry(*way).or_default().push(chance);
        }
    }
    let is_clear = |way: &Way, chances: &mut Vec<f64>| {
        let all = match way {
            Way::Same(source) => ops
                .values()
                .filter(|left| left.had.contains(source))
                .count(),
            Way::Near(..) => ops.len(),
        };
        chances.sort_by(f64::total_cmp);
        let mut together = WAYS;
        (1..).zip(chances).any(|(nth, chance)| {
            // Ways to pick so many of all.
            together *= *chance * (all + 1 - nth) as f64 / nth as f64;
            together <= SELDOM
        })
    };
    let clear = chances
        .iter_mut()
        .filter_map(|(way, all)| is_clear(way, all).then_some(*way));
    clear.collect()
}

/// How far a variable is from a pointer of the machine, when it goes along with that in
/// nearly all operations. Two that go with one operation can be two pointers.
fn along(ops: &HashMap<Value, Left>) -> Option<Way> {
    let mut all: HashMap<Way, usize> = HashMap::new();
    for way in ops.values().flat_map(|left| &left.ways) {
        if matches!(way, Way::Near(place, _) if *place >= OF_POINTERS) {
            *all.entry(*way).or_default() += 1;
        }
    }
    let (way, count) = all.into_iter().max_by_key(|one| one.1)?;
    (count >= SEVERAL && count * 4 >= ops.len() * 3).then_some(way)
}

impl Copies {
    /// Whether what a step left in a variable is a copy of what the instruction worked
    /// with.
    pub fn is_copy(&self, open: &Open, cell: Cell, step: u32) -> bool {
        let op = open.model.op(&open.machine, step);
        op.is_some_and(|op| self.of(open, cell).contains(&op))
    }

    /// Whether nothing else is ever left there.
    pub fn is_all(&self, open: &Open, cell: Cell) -> bool {
        let copies = self.of(open, cell);
        let mut writes = open.machine.writes(cell, 1, open.last());
        writes.all(|write| {
            let op = open.model.op(&open.machine, write.step - 1);
            op.is_some_and(|op| copies.contains(&op))
        })
    }

    fn of(&self, open: &Open, cell: Cell) -> Arc<HashSet<Value>> {
        let known = self.known.lock().unwrap().get(&cell).cloned();
        known.unwrap_or_else(|| {
            let copies = Arc::new(copies_in(open, cell));
            let mut known = self.known.lock().unwrap();
            known.insert(cell, copies.clone());
            copies
        })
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
    let (clear, along) = (clear_ways(&ops), along(&ops));
    let is_copy = |left: &Left| {
        if along.is_some_and(|way| left.ways.contains(&way)) {
            return true;
        }
        let is_known = |way: &Way| left.is_clear(*way) || clear.contains(way);
        let mut ways = left.ways.iter().filter(|way| left.can_be(**way));
        ways.any(is_known)
    };
    ops.retain(|_, left| is_copy(left));
    ops.into_keys().collect()
}

fn left_by(open: &Open, cell: Cell, runs: &[(u32, Told)]) -> Option<Left> {
    let mut all: Option<Left> = None;
    for (step, told) in runs {
        let value = held(open, cell, step + 1);
        let (sources, places) = (open.sources(*step, told), open.places(*step, told));
        let far = |place: usize| Some(value?.as_whole()? - places.get(place).copied()??);
        let is_right = |way: &Way| match (value, *way) {
            (None, _) => true, // Nothing is left there.
            (_, Way::Same(source)) => sources.get(source) == Some(&value),
            (_, Way::Near(place, gap)) => far(place) == Some(gap),
        };
        let left = all.get_or_insert_with(|| {
            let near = (0..places.len()).filter_map(|place| Some(Way::Near(place, far(place)?)));
            Left {
                ways: (0..sources.len()).map(Way::Same).chain(near).collect(),
                had: (0..sources.len())
                    .filter(|nth| sources[*nth].is_some())
                    .collect(),
                moved: far_moved(open, cell, *step),
                seen: HashSet::new(),
                large: false,
            }
        });
        left.ways.retain(is_right);
        left.moved = left
            .moved
            .filter(|by| far_moved(open, cell, *step) == Some(*by));
        let place = open.model.place(&open.machine, *step);
        left.seen.extend(value.map(|value| (place, value)));
        left.large |=
            value.is_none_or(|value| value.as_whole().is_none_or(|one| one.abs() > SMALL));
    }
    all
}

/// How far a step moved a number.
fn far_moved(open: &Open, cell: Cell, step: u32) -> Option<i64> {
    let number = |step| held(open, cell, step)?.as_whole();
    Some(number(step + 1)? - number(step)?)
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
        // And so are the locals, which count below 0.
        Tag::Whole if machine.site.wasm => {
            let small = value.as_whole().and_then(|one| i32::try_from(one).ok());
            return Some(small.map_or(value, |one| Value::whole((one as u32).into())));
        }
        _ => return Some(value),
    };
    Some(Value::new(Tag::Same, place.into()))
}

impl Open {
    /// Where an instruction stands and goes on, and where what it works with does, in
    /// WebAssembly, and where the pointers of the machine go then. A handler keeps such an
    /// address or one so far from it, as of the next number of the program or of the slot
    /// below the top.
    fn places(&self, step: u32, told: &Told) -> Vec<Option<i64>> {
        let (model, machine) = (&self.model, &self.machine);
        if !machine.site.wasm {
            return Vec::new();
        }
        let address = |cell: Option<&Cell>| match cell? {
            (place, Part::Item(at)) if machine.is_memory(*place) => Some(*at as i64 * 4),
            _ => None,
        };
        let reads = (0..READS).map(|nth| address(told.reads.get(nth)));
        let regions = model.regions().iter().take(POINTERS);
        let pointers = regions.map(|region| match region.pointer {
            Number::Cell(_) => region.pointer.at(machine, step + 1),
            Number::Fixed => None,
        });
        [model.place(machine, step), model.place(machine, step + 1)]
            .into_iter()
            .chain(reads)
            .chain([address(told.writes.as_ref())])
            .chain(pointers)
            .collect()
    }

    /// What an instruction works with and comes to, always in the same order.
    fn sources(&self, step: u32, told: &Told) -> Vec<Option<Value>> {
        let (model, machine) = (&self.model, &self.machine);
        let Told { reads, writes, .. } = told;
        let place = |step| model.place(machine, step).map(Value::whole);
        let position = |step| model.position().and_then(|cell| held(self, cell, step));
        let mut out = vec![
            model.op(machine, step),
            // Some read the operation of the next step before this one ends.
            model.op(machine, step + 1),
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
