//! A structured interval index answering innermost-enclosing queries in a
//! bounded number of probes.
use super::{Memory, Meter};

/// Structured interval index. A sweep records the active innermost interval
/// at every boundary. Binary lifting finds the first enclosing interval
/// satisfying a monotone predicate in at most 32 probes, independent of
/// nesting depth. Offsets and interval identities are bounded by u32.
pub(crate) struct Intervals {
    pub ranges: Vec<(usize, usize)>,
    jumps: Vec<[u32; 32]>,
    roots: Vec<u32>,
    points: Vec<(usize, u32)>,
    _memory: Memory,
}

impl Intervals {
    pub fn new(ranges: impl IntoIterator<Item = (usize, usize)>, meter: &Meter) -> Self {
        let memory = Memory::new(meter);
        let mut this = Self {
            ranges: Vec::new(),
            jumps: Vec::new(),
            roots: Vec::new(),
            points: Vec::new(),
            _memory: memory,
        };
        // Collect under the reservation, rather than accepting an unchecked
        // allocation from a regex iterator or a cloned Wasm loop vector.
        let mut collected = Vec::new();
        for range in ranges {
            if !meter.charge(1) || !this._memory.push(&mut collected, range) {
                return this;
            }
        }
        let mut ranges = collected;
        // Covers capacity, sorting and sweep temporaries as well as the index.
        if !meter.charge(ranges.len() as u64 * 64)
            || !this._memory.keep(ranges.len() as u64 * 256)
            || ranges.len() >= u32::MAX as usize
        {
            return this;
        }
        ranges.sort_unstable_by_key(|(start, end)| (*start, std::cmp::Reverse(*end)));
        ranges.dedup();
        this.jumps = Vec::with_capacity(ranges.len());
        this.roots = Vec::with_capacity(ranges.len());
        this.points = Vec::with_capacity(ranges.len() * 2);
        let mut open = Vec::<usize>::with_capacity(ranges.len());
        for (index, &(start, end)) in ranges.iter().enumerate() {
            while let Some(&top) = open.last() {
                if ranges[top].1 > start && ranges[top].1 >= end {
                    break;
                }
                let closing = ranges[open.pop().unwrap()].1.min(start);
                this.points
                    .push((closing, open.last().map_or(u32::MAX, |s| *s as u32)));
            }
            let mut jump = [u32::MAX; 32];
            jump[0] = open.last().map_or(u32::MAX, |s| *s as u32);
            for level in 1..32 {
                if jump[level - 1] != u32::MAX {
                    jump[level] = this.jumps[jump[level - 1] as usize][level - 1];
                }
            }
            this.roots
                .push(open.last().map_or(index as u32, |s| this.roots[*s]));
            this.jumps.push(jump);
            this.points.push((start, index as u32));
            open.push(index);
        }
        while let Some(top) = open.pop() {
            this.points
                .push((ranges[top].1, open.last().map_or(u32::MAX, |s| *s as u32)));
        }
        this.ranges = ranges;
        this
    }

    pub fn at(&self, at: usize) -> Option<usize> {
        let i = self
            .points
            .partition_point(|(offset, _)| *offset <= at)
            .checked_sub(1)?;
        let index = self.points[i].1;
        (index != u32::MAX).then_some(index as usize)
    }

    pub fn innermost(&self, at: usize) -> Option<(usize, usize)> {
        self.at(at).map(|i| self.ranges[i])
    }

    pub fn matching(
        &self,
        mut index: usize,
        mut matches: impl FnMut((usize, usize)) -> bool,
    ) -> Option<(usize, usize)> {
        let root = self.roots[index] as usize;
        if !matches(self.ranges[root]) {
            return None;
        }
        if matches(self.ranges[index]) {
            return Some(self.ranges[index]);
        }
        for level in (0..32).rev() {
            let parent = self.jumps[index][level];
            if parent != u32::MAX && !matches(self.ranges[parent as usize]) {
                index = parent as usize;
            }
        }
        let parent = self.jumps[index][0];
        (parent != u32::MAX).then(|| self.ranges[parent as usize])
    }
}
