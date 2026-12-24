//! Whether a list changed outside the steps that were looked at. The index knows
//! every change of the run, so nothing has to be read twice for it.
use super::{Machine, NEAR, PAGE, Part};
use std::ops::Range;

/// Cells that are asked for all lists of one search together.
pub const ASKED: u64 = 1 << 24;
/// Places a list, one of its instructions and an operand of that are.
const DEEP: u32 = 3;

/// The steps nearest to some others at which something in a list changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Around {
    /// 0 for a list that is as it was when the replay came to the dispatcher first.
    pub before: u32,
    pub after: Option<u32>,
}

impl Machine {
    /// What changed the list, or something in it, nearest to `steps`, in which nothing
    /// did. `None` when that is more to look at than is left of `most`.
    pub fn around(&self, list: u32, steps: Range<u32>, most: &mut u64) -> Option<Around> {
        let (from, to) = (
            self.first[steps.start as usize + 1],
            self.first[steps.end as usize],
        );
        let (mut before, mut after) = (None, None);
        let mut note = |events: &[u32]| {
            let split = events.partition_point(|event| *event < from);
            before = before.max(split.checked_sub(1).map(|last| events[last]));
            let next = events[split..].iter().find(|event| **event >= to);
            after = match (after, next.copied()) {
                (Some(one), Some(other)) => Some(u32::min(one, other)),
                (one, other) => one.or(other),
            };
        };
        let mut left = vec![(list, 1)];
        while let Some((place, deep)) = left.pop() {
            *most = most.checked_sub(3)?;
            for part in [Part::Itself, Part::Length] {
                if let Some(cell) = self.cell((place, part)) {
                    note(self.writes_of(cell));
                }
            }
            let bulks = self.bulks_of.get(&place).into_iter().flatten();
            let bulks: Vec<u32> = bulks.map(|bulk| self.bulks[*bulk as usize].event).collect();
            note(&bulks);
            // An item further on was not there at these steps, and one that comes makes
            // the list longer.
            let long = self.length(place, steps.start);
            let pages: Vec<u64> = if long <= NEAR {
                (0..long.div_ceil(PAGE)).collect()
            } else {
                *most = most.checked_sub(self.pages.len() as u64)?;
                let pages = self.pages.keys().filter(|page| page.0 == place);
                pages.map(|page| page.1).collect()
            };
            *most = most.checked_sub(pages.len() as u64 * PAGE)?;
            for cells in pages
                .iter()
                .filter_map(|page| self.pages.get(&(place, *page)))
            {
                for cell in cells.iter().filter(|cell| **cell != super::NONE) {
                    note(self.writes_of(*cell));
                }
            }
            if deep < DEEP {
                let inside = self.children(place).iter();
                left.extend(inside.map(|place| (*place, deep + 1)));
            }
        }
        Some(Around {
            before: before.map_or(0, |event| self.step_of(event)),
            after: after.map(|event| self.step_of(event)),
        })
    }
}
