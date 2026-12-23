//! How a row of a machine behaves over many steps, in as few numbers as a picture of
//! it has columns.
use super::{
    finder::What,
    listing::Listing,
    machine::{Cell, Event, Machine, Part},
    model::Model,
    rows::{self, Holds, Row, list_at},
    spread::spread,
    value::Value,
};
use serde_json::{Value as Json, json};

/// Slots of a list in one picture. A list with more of them gets some in one row.
const ROWS: u64 = 64;
/// Changes read for one picture. More of them are sampled, evenly.
const CHANGES: usize = 2_000_000;

/// The steps of a picture and how many of them one column has.
#[derive(Clone, Copy)]
pub struct Span {
    pub from: u32,
    /// The step after the last.
    pub to: u32,
    pub columns: u32,
}

impl Span {
    pub fn new(from: u32, to: u32, columns: u32) -> Self {
        Self {
            from,
            to,
            columns: columns.min(to - from).max(1),
        }
    }

    pub fn column(&self, step: u32) -> usize {
        let at =
            u64::from(step - self.from) * u64::from(self.columns) / u64::from(self.to - self.from);
        at as usize
    }

    fn first(&self, column: u32) -> u32 {
        let long = u64::from(self.to - self.from);
        self.from + (u64::from(column) * long).div_ceil(u64::from(self.columns)) as u32
    }
}

pub fn of(model: &Model, machine: &Machine, listing: &Listing, row: &Row, span: Span) -> Json {
    match row.holds {
        Holds::Slots(nth) => {
            let region = &model.regions()[nth];
            if region.is_stack() {
                let top = |step| {
                    region
                        .top(machine, step)
                        .map(|at| ((at - region.from) / region.size + 1) as f64)
                };
                return line("height", span, top);
            }
            let memory = model.memory().unwrap_or(0);
            let first = region.from;
            let count = ((region.to - region.from) / region.size) as u64;
            dots(machine, &|at, _| at == memory, span, count, |word| {
                let at = word as i64 * 4 - first;
                (at >= 0).then_some((at / region.size) as u64)
            })
        }
        Holds::Bytes(memory, from, to) if row.what == What::Program => {
            cover(listing, from as i64, to as i64).unwrap_or_else(|| {
                dots(
                    machine,
                    &|at, _| at == memory,
                    span,
                    (to - from).div_ceil(4),
                    |word| (word * 4).checked_sub(from).map(|at| at / 4),
                )
            })
        }
        Holds::Bytes(memory, from, to) => {
            dots(
                machine,
                &|at, _| at == memory,
                span,
                (to - from).div_ceil(4),
                |word| (word * 4).checked_sub(from).map(|at| at / 4),
            )
        }
        // Which of several programs ran.
        Holds::List(_) | Holds::Value(_)
            if row.what == What::Program && model.codes().is_some_and(|codes| !codes.is_one()) =>
        {
            line("line", span, |step| Some(f64::from(model.code(step))))
        }
        Holds::Value(cell) => value(machine, cell, span),
        Holds::List(place) => {
            if row.what == What::Program
                && !row.also_memory
                && let Some(cover) = cover(listing, 0, rows::length(machine, place, span.from) as i64)
            {
                return cover;
            }
            let moves = rows::moves(machine, place);
            let grows = moves
                || machine
                    .writes((place, Part::Length), span.from, span.to - 1)
                    .nth(1)
                    .is_some();
            if grows && matches!(row.what, What::Stack | What::Output) {
                return line("height", span, |step| {
                    Some(rows::length(machine, place, step) as f64)
                });
            }
            let long = |step| rows::length(machine, place, step);
            let is_own = |at: u32, event: u32| {
                at == place
                    || moves && Some(at) == list_at(machine, place, machine.step_of(event))
            };
            let slots = long(span.from).max(long(span.to - 1));
            dots(machine, &is_own, span, slots, Some)
        }
    }
}

/// The lowest and the highest of a number in each column.
fn line(kind: &str, span: Span, number: impl Fn(u32) -> Option<f64>) -> Json {
    /// Steps of a column that are read.
    const MOST: usize = 64;
    let mut low = Vec::with_capacity(span.columns as usize);
    let mut high = low.clone();
    for column in 0..span.columns {
        let (from, to) = (span.first(column), span.first(column + 1));
        let steps = spread((to - from) as usize, MOST).map(|nth| from + nth as u32);
        let numbers = steps
            .filter_map(&number)
            .filter(|number| number.is_finite());
        let both = numbers.fold(None, |both: Option<(f64, f64)>, one| {
            Some(both.map_or((one, one), |(low, high)| (low.min(one), high.max(one))))
        });
        low.push(both.map(|both| short(both.0)));
        high.push(both.map(|both| short(both.1)));
    }
    json!({"kind": kind, "low": low, "high": high})
}

/// A number without the `.0` of a whole one.
fn short(number: f64) -> Json {
    if number.fract() == 0.0 && number.abs() < 9e15 {
        json!(number as i64)
    } else {
        json!(number)
    }
}

fn value(machine: &Machine, cell: Cell, span: Span) -> Json {
    let number = |value: Value| machine.number(value);
    let first = machine.at(cell, span.from);
    let mut changes = vec![0u32; span.columns as usize];
    let (mut numbers, mut others, mut kinds) = (0usize, 0usize, Vec::new());
    for write in machine.writes(cell, span.from, span.to - 1) {
        if write.step > span.from {
            changes[span.column(write.step)] += 1;
        }
        match number(write.value) {
            Some(_) => numbers += 1,
            None => others += 1,
        }
        if kinds.len() < 3 && !kinds.contains(&write.value) {
            kinds.push(write.value);
        }
    }
    let is_number = |value| number(value).is_some();
    if is_number(first) && others * 10 <= numbers || !is_number(first) && numbers > others * 10 {
        return line("line", span, |step| number(machine.at(cell, step)));
    }
    json!({"kind": "changes", "columns": changes})
}

/// Which slots changed in which column.
fn dots(
    machine: &Machine,
    is_own: &dyn Fn(u32, u32) -> bool,
    span: Span,
    slots: u64,
    slot: impl Fn(u64) -> Option<u64>,
) -> Json {
    let each = slots.div_ceil(ROWS).max(1);
    let rows = slots.div_ceil(each);
    let mut seen = vec![0u64; span.columns as usize];
    let events = machine.events(span.from).end..machine.events(span.to - 1).end;
    for event in spread(events.len(), CHANGES).map(|nth| events.start + nth as u32) {
        let (at, value) = match machine.event(event) {
            Event::One((one, Part::Item(at)), _) if is_own(one, event) => (at, 1),
            Event::Many(bulk) if is_own(bulk.place, event) => (bulk.from, bulk.count),
            _ => continue,
        };
        let column = span.column(machine.step_of(event));
        for at in (at..at + value).step_by(each.min(value) as usize) {
            if let Some(slot) = slot(at).filter(|slot| *slot < slots) {
                seen[column] |= 1 << (slot / each);
            }
        }
    }
    // Pairs of a column and a row, one behind the other.
    let mut points = Vec::new();
    for (column, bits) in seen.iter().enumerate() {
        for row in 0..rows {
            if bits >> row & 1 != 0 {
                points.push(column as u64);
                points.push(row);
            }
        }
    }
    json!({"kind": "slots", "rows": rows, "slots": slots, "points": points, "sampled": events.len() > CHANGES})
}

/// How often each part of a program ran.
fn cover(listing: &Listing, from: i64, to: i64) -> Option<Json> {
    const PARTS: i64 = 240;
    let long = to - from;
    let inside = || {
        listing
            .lines
            .iter()
            .filter(|line| (from..to).contains(&line.at))
    };
    if long <= 0 || inside().next().is_none() {
        return None;
    }
    let parts = long.min(PARTS);
    let mut runs = vec![0u64; parts as usize];
    for line in inside() {
        let at = &mut runs[((line.at - from) * parts / long) as usize];
        *at = (*at).max(line.runs.into());
    }
    Some(json!({"kind": "cover", "runs": runs, "long": long}))
}
