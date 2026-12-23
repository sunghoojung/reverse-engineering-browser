//! Writes that left a cell as it was. The states of a run hold changes alone, so an
//! instruction such as `a = a ^ b` leaves nothing behind when `b` is 0. It is where
//! the value came from all the same.
use super::{
    finder::window::Map,
    frames::Frames,
    machine::{Cell, Machine},
    model::Model,
};

/// Threads that read the steps, and the fewest steps worth one.
const THREADS: u32 = 6;
const SHARE: u32 = 5_000;

/// The steps whose instruction wrote what was there already, by the cell.
pub struct Silent(Map<Cell, Vec<u32>>);

impl Silent {
    pub fn new(model: &Model, machine: &Machine) -> Self {
        let steps = machine.steps();
        let share = steps.div_ceil(THREADS).max(SHARE);
        let read = |from: u32| {
            let mut found = Vec::new();
            for step in from..steps.min(from + share) {
                // Only what its rule is known to write.
                let Some(cell) = model.wrote(machine, step) else {
                    continue;
                };
                if model
                    .next_write(machine, cell, step)
                    .is_none_or(|write| write.step != step + 1)
                {
                    found.push((model.slot_cell(machine, cell), step));
                }
            }
            found
        };
        let parts: Vec<Vec<(Cell, u32)>> = std::thread::scope(|scope| {
            let starts = (0..steps).step_by(share as usize);
            let work: Vec<_> = starts.map(|from| scope.spawn(move || read(from))).collect();
            work.into_iter()
                .map(|one| one.join().expect("reading steps does not fail"))
                .collect()
        });
        let mut all: Map<Cell, Vec<u32>> = Map::default();
        for (cell, step) in parts.into_iter().flatten() {
            all.entry(cell).or_default().push(step);
        }
        Self(all)
    }

    /// The last step before another whose instruction wrote the cell, whether it
    /// changed or not.
    pub fn last_writer(
        &self,
        model: &Model,
        machine: &Machine,
        frames: &Frames,
        cell: Cell,
        before: u32,
    ) -> Option<u32> {
        let changed = frames.last_set(model, machine, cell, before);
        let steps = self.of(model, machine, cell);
        let mut end = before;
        let silent = loop {
            let nth = steps.partition_point(|step| *step < end).checked_sub(1);
            let Some(step) = nth.map(|nth| steps[nth]) else {
                break None;
            };
            match frames.between(machine, cell, before, step) {
                None => break Some(step),
                // Written in a call that has returned.
                Some(call) if call.has(step) => end = call.from,
                Some(_) => break None,
            }
        };
        changed.max(silent)
    }

    /// The first step from one on whose instruction wrote the cell.
    pub fn next_writer(
        &self,
        model: &Model,
        machine: &Machine,
        frames: &Frames,
        cell: Cell,
        from: u32,
    ) -> Option<u32> {
        let changed = frames.next_set(model, machine, cell, from);
        let steps = self.of(model, machine, cell);
        let mut start = from;
        let silent = loop {
            let Some(step) = steps.get(steps.partition_point(|step| *step < start)) else {
                break None;
            };
            match frames.between(machine, cell, from, *step) {
                None => break Some(*step),
                Some(call) if call.has(*step) => start = call.to,
                Some(_) => break None,
            }
        };
        changed.into_iter().chain(silent).min()
    }

    fn of(&self, model: &Model, machine: &Machine, cell: Cell) -> &[u32] {
        self.0
            .get(&model.slot_cell(machine, cell))
            .map_or(&[], Vec::as_slice)
    }
}
