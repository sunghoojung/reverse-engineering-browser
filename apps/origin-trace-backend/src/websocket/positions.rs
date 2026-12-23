//! Places in a log that a filter matched.

/// The places of messages, each once and in order, kept as runs of ones that
/// follow each other: `(from, end)`. What a record says is missing is one run
/// however many messages it names, so the memory follows the segments.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Positions {
    runs: Vec<(u64, u64)>,
    count: u64,
}

impl Positions {
    /// Adds the places `from..end`, none of which it has.
    pub(super) fn add(&mut self, from: u64, end: u64) {
        if from >= end {
            return;
        }
        self.count += end - from;
        // A long message ends after shorter ones that started later.
        let at = self.runs.partition_point(|run| run.0 < from);
        let joins = |run: Option<&(u64, u64)>| run.is_some_and(|run| run.0 == end);
        let after = joins(self.runs.get(at));
        if at > 0 && self.runs[at - 1].1 == from {
            self.runs[at - 1].1 = if after { self.runs.remove(at).1 } else { end };
        } else if after {
            self.runs[at].0 = from;
        } else {
            self.runs.insert(at, (from, end));
        }
    }

    pub(crate) fn len(&self) -> u64 {
        self.count
    }

    /// How many of them stand before `place`.
    pub(crate) fn before(&self, place: u64) -> u64 {
        let runs = self.runs.iter().take_while(|run| run.0 < place);
        runs.map(|run| run.1.min(place) - run.0).sum()
    }

    /// The runs from the place that stands `skip` places after the first on.
    pub(crate) fn from(&self, mut skip: u64) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.runs.iter().filter_map(move |&(from, end)| {
            let first = from + skip.min(end - from);
            skip -= first - from;
            (first < end).then_some((first, end))
        })
    }
}
