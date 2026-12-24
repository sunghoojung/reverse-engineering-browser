//! Which runs of an instruction, or steps of a run, are looked at when there are too
//! many for all.

/// Numbers below `count`, `most` at most, spread over all of them. The program is a
/// loop, and every nth step would meet only some places of it, always the same. So
/// each share of the run gives one, and which one varies.
pub fn spread(count: usize, most: usize) -> impl Iterator<Item = usize> + Clone {
    let shares = count.min(most);
    (0..shares).map(move |nth| {
        let start = |nth: usize| (nth as u128 * count as u128 / shares as u128) as usize;
        let from = start(nth);
        // The golden ratio's digits never fall in step with a loop.
        let turn = (nth as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32;
        from + turn as usize % (start(nth + 1) - from)
    })
}

/// The same as a list of what is there.
pub fn some_of<T: Copy>(all: &[T], most: usize) -> Vec<T> {
    spread(all.len(), most).map(|at| all[at]).collect()
}

#[cfg(test)]
mod tests {
    use super::{some_of, spread};
    use std::collections::BTreeSet;

    #[test]
    fn a_loop_of_any_length_is_seen_at_every_place() {
        for places in 2..=12 {
            let runs: Vec<usize> = (0..6000).map(|step| step % places).collect();
            let seen: BTreeSet<usize> = some_of(&runs, 60).into_iter().collect();
            assert_eq!(seen.len(), places);
        }
    }

    #[test]
    fn they_are_in_order_and_all_when_there_are_few() {
        assert_eq!(spread(0, 5).count(), 0);
        assert_eq!(spread(5, 9).collect::<Vec<_>>(), [0, 1, 2, 3, 4]);
        let some: Vec<usize> = spread(1000, 64).collect();
        assert!(some.len() == 64 && some.is_sorted_by(|a, b| a < b) && some[63] < 1000);
    }
}
