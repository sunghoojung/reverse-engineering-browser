//! Constant table matches in data: runs clustered into one match per table,
//! tables split across adjacent segments merged, and matches another match
//! fully explains suppressed, for data and for immediates alike.
use super::{MATCH_PREVIEW_BYTES, MAX_MATCH_SEGMENTS, WHAT, module::Segment};
use crate::{
    error::{Result, check_cancelled},
    wasm_constants::{self, ConstantSet, Encoding, Run, Width},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    sync::atomic::AtomicBool,
};

/// One run of a data match: its module bytes and, when the segment's offset
/// is a constant, its memory address. A clustered match can bridge
/// unrelated bytes between its runs, so containment and load references are
/// read from the runs, never from the span.
#[derive(Clone, Copy)]
pub(super) struct Part {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) address: Option<u64>,
}

/// One reported constant match.
pub(super) struct Match {
    pub(super) set: usize,
    pub(super) location: &'static str,
    /// Element indexes covered; no set has more than 256 elements.
    pub(super) covered: [u64; 4],
    /// Data matches: the lowest element index and one past the last run's
    /// last element, so a following run can be checked for continuation.
    pub(super) first: usize,
    pub(super) end_index: usize,
    pub(super) byte_offset: usize,
    pub(super) byte_end: usize,
    /// The end of the first segment's part, which bounds the hex preview:
    /// the bytes after it in a merged match are another segment's header.
    pub(super) preview_end: usize,
    pub(super) segments: Vec<u32>,
    pub(super) encoding: Option<Encoding>,
    pub(super) runs: usize,
    /// The runs. They cover disjoint, increasing element ranges of one set,
    /// each at least the set's minimum run, so a match holds at most
    /// `total / data_min_run` of them: 32 for the 256-element tables.
    pub(super) parts: Vec<Part>,
    /// The memory address of `byte_offset` and of the match's end, when the
    /// segments' offsets are constants.
    pub(super) address: Option<u64>,
    pub(super) address_end: Option<u64>,
    pub(super) references: Vec<Value>,
    pub(super) reference_count: usize,
    /// Immediate matches.
    pub(super) function: Option<u32>,
    pub(super) sites: Vec<Value>,
    pub(super) site_count: usize,
    /// Values matched, and for a 64-bit set also their 32-bit halves, so an
    /// i32 hit on a half is explained by the 64-bit match.
    pub(super) values: BTreeSet<u64>,
}

impl Match {
    pub(super) fn matched(&self) -> usize {
        self.covered
            .iter()
            .map(|word| word.count_ones() as usize)
            .sum()
    }
    pub(super) fn complete(&self) -> bool {
        self.matched() == wasm_constants::catalog()[self.set].total()
    }
    pub(super) fn cover(&mut self, from: usize, to: usize) {
        for index in from..to {
            self.covered[index / 64] |= 1 << (index % 64);
        }
    }
    pub(super) fn json(&self, bytes: &[u8], references: usize, sites: usize) -> Value {
        let set: &ConstantSet = &wasm_constants::catalog()[self.set];
        let mut value = json!({"id":set.id,"label":set.label,"family":set.family,"location":self.location,
            "match":if self.complete() {"complete"} else {"partial"},"matched":self.matched(),"total":set.total(),
            "byte_offset":self.byte_offset,"byte_end":self.byte_end});
        if self.location == "data" {
            let end = self.preview_end.min(self.byte_offset + MATCH_PREVIEW_BYTES);
            let kept = &self.references[..self.references.len().min(references)];
            value["data_segment"] = json!(self.segments[0]);
            value["data_segments"] = json!(self.segments);
            value["encoding"] = json!(self.encoding.map(Encoding::name));
            value["runs"] = json!(self.runs);
            value["memory_address"] = json!(self.address);
            value["referenced_by"] = json!(kept);
            value["reference_count"] = json!(self.reference_count);
            value["references_truncated"] = json!(self.reference_count > kept.len());
            value["hex"] = json!(hex::encode(&bytes[self.byte_offset..end]));
        } else {
            let kept = &self.sites[..self.sites.len().min(sites)];
            value["function_index"] = json!(self.function);
            value["sites"] = json!(kept);
            value["site_count"] = json!(self.site_count);
            value["sites_truncated"] = json!(self.site_count > kept.len());
        }
        value
    }
}

fn element_width(set: &ConstantSet) -> usize {
    match set.width {
        Width::Byte => 1,
        Width::Word32 => 4,
        Width::Word64 => 8,
    }
}

fn data_match(run: &Run, segment: &Segment<'_>) -> Match {
    let mut entry = Match {
        set: run.set,
        location: "data",
        covered: [0; 4],
        first: run.first,
        end_index: run.end_index,
        byte_offset: segment.data_offset + run.start,
        byte_end: segment.data_offset + run.end,
        preview_end: segment.data_offset + run.end,
        segments: vec![segment.index],
        encoding: Some(run.encoding),
        runs: 1,
        parts: vec![Part {
            start: segment.data_offset + run.start,
            end: segment.data_offset + run.end,
            address: segment
                .address
                .map(|base| base.wrapping_add(run.start as u64)),
        }],
        address: segment
            .address
            .map(|base| base.wrapping_add(run.start as u64)),
        address_end: segment
            .address
            .map(|base| base.wrapping_add(run.end as u64)),
        references: Vec::new(),
        reference_count: 0,
        function: None,
        sites: Vec::new(),
        site_count: 0,
        values: BTreeSet::new(),
    };
    entry.cover(run.first, run.end_index);
    entry
}

/// Every candidate match found so far.
#[derive(Default)]
pub(super) struct Candidates {
    pub(super) kept: Vec<Match>,
}

impl Candidates {
    pub(super) fn push(&mut self, entry: Match) {
        self.kept.push(entry);
    }
}

/// Runs of one set and encoding in one segment become one match when each
/// run continues the table where the previous one stopped. One pass over the
/// runs sorted by position; cancellation is polled every 1024 runs.
pub(super) fn cluster(
    mut runs: Vec<Run>,
    segment: &Segment<'_>,
    cancelled: &AtomicBool,
    out: &mut Candidates,
) -> Result<()> {
    let catalog = wasm_constants::catalog();
    runs.sort_unstable_by_key(|run| (run.set, run.encoding as u8, run.start));
    let mut current: Option<Match> = None;
    for (position, run) in runs.iter().enumerate() {
        if position.is_multiple_of(1024) {
            check_cancelled(cancelled, WHAT)?;
        }
        let set = &catalog[run.set];
        let span = set.total() * element_width(set);
        if let Some(open) = current.as_mut()
            && open.set == run.set
            && open.encoding == Some(run.encoding)
            && segment.data_offset + run.start <= open.byte_end + span
            && run.first >= open.end_index
        {
            open.runs += 1;
            open.byte_end = open.byte_end.max(segment.data_offset + run.end);
            open.preview_end = open.byte_end;
            open.address_end = segment
                .address
                .map(|base| base.wrapping_add(run.end as u64));
            open.end_index = run.end_index;
            open.cover(run.first, run.end_index);
            open.parts.push(Part {
                start: segment.data_offset + run.start,
                end: segment.data_offset + run.end,
                address: segment
                    .address
                    .map(|base| base.wrapping_add(run.start as u64)),
            });
            continue;
        }
        if let Some(done) = current.replace(data_match(run, segment)) {
            out.push(done);
        }
    }
    if let Some(done) = current {
        out.push(done);
    }
    Ok(())
}

/// A table split across segments whose memory addresses touch, as Binaryen's
/// memory packing leaves it, is one match: the next segment in the file
/// continues at the address and the element where the previous part stopped.
/// Only consecutive segments in file order merge, so a merged match never
/// spans an unrelated segment and its byte range runs forward. The second
/// value counts the parts left separate because a match reached
/// `MAX_MATCH_SEGMENTS`.
pub(super) fn merge_segments(mut matches: Vec<Match>) -> (Vec<Match>, usize) {
    matches.sort_unstable_by_key(|entry| {
        (
            entry.set,
            entry.encoding.map(|e| e as u8),
            entry.address.unwrap_or(u64::MAX),
            entry.byte_offset,
        )
    });
    let mut out: Vec<Match> = Vec::with_capacity(matches.len());
    let mut separate = 0usize;
    for entry in matches {
        if let Some(previous) = out.last_mut()
            && previous.set == entry.set
            && previous.encoding == entry.encoding
            && previous.address_end.is_some()
            && previous.address_end == entry.address
            && entry.first >= previous.end_index
            && previous.segments.last().map(|last| last + 1) == entry.segments.first().copied()
            && entry.byte_offset >= previous.byte_end
        {
            if previous.segments.len() >= MAX_MATCH_SEGMENTS {
                separate += 1;
            } else {
                for (word, other) in previous.covered.iter_mut().zip(entry.covered) {
                    *word |= other;
                }
                previous.end_index = entry.end_index;
                previous.byte_end = entry.byte_end;
                previous.address_end = entry.address_end;
                previous.runs += entry.runs;
                previous.segments.extend(entry.segments);
                previous.parts.extend(entry.parts);
                continue;
            }
        }
        out.push(entry);
    }
    (out, separate)
}

/// Whether `container`, whose byte range holds `entry`'s, fully explains it:
/// it is larger, or as large and complete where `entry` is partial.
fn explains(entry_size: usize, entry: &Match, container_size: usize, container: &Match) -> bool {
    container_size > entry_size
        || (container_size == entry_size && container.complete() && !entry.complete())
}

/// Drops a data match another match fully explains: MD5's four words inside
/// a SHA-1 state, the Base62 alphabet inside a Base64 one. A container is one
/// run of another match, never the span a clustered or merged match bridges,
/// so a partial table whose runs sit on both sides of a complete one never
/// hides it. One pass over matches and runs sorted by start: among the runs
/// that start at or before a match, the one reaching furthest (from a
/// different match) is the only container it needs to be compared with. A
/// match with more runs than it kept is no container.
pub(super) fn suppress_data(matches: Vec<Match>, cancelled: &AtomicBool) -> Result<Vec<Match>> {
    let mut order = (0..matches.len()).collect::<Vec<_>>();
    order.sort_unstable_by_key(|index| {
        let entry = &matches[*index];
        (
            entry.byte_offset,
            std::cmp::Reverse(entry.byte_end),
            !entry.complete(),
        )
    });
    let mut runs = matches
        .iter()
        .enumerate()
        .flat_map(|(owner, entry)| {
            entry
                .parts
                .iter()
                .map(move |part| (part.start, part.end, owner))
        })
        .collect::<Vec<_>>();
    runs.sort_unstable();
    // The furthest-reaching run, and the furthest-reaching run of any other
    // match, as (end, size, owner).
    let mut first: Option<(usize, usize, usize)> = None;
    let mut second: Option<(usize, usize, usize)> = None;
    let mut next = 0usize;
    let mut drop = vec![false; matches.len()];
    for (position, index) in order.iter().enumerate() {
        if position.is_multiple_of(1024) {
            check_cancelled(cancelled, WHAT)?;
        }
        let entry = &matches[*index];
        while next < runs.len() && runs[next].0 <= entry.byte_offset {
            let (start, end, owner) = runs[next];
            let offer = (end, end - start, owner);
            match first {
                None => first = Some(offer),
                Some((reach, _, holder)) if holder == owner => {
                    if end > reach {
                        first = Some(offer);
                    }
                }
                Some(best) if end > best.0 => {
                    second = Some(best);
                    first = Some(offer);
                }
                _ => {
                    if second.is_none_or(|(reach, ..)| end > reach) {
                        second = Some(offer);
                    }
                }
            }
            next += 1;
        }
        let container = match first {
            Some(best) if best.2 != *index => Some(best),
            _ => second,
        };
        if let Some((reach, size, owner)) = container
            && owner != *index
            && reach >= entry.byte_end
            && explains(
                entry.byte_end.saturating_sub(entry.byte_offset),
                entry,
                size,
                &matches[owner],
            )
        {
            drop[*index] = true;
        }
    }
    let mut keep = matches
        .into_iter()
        .zip(drop)
        .enumerate()
        .filter_map(|(index, (entry, dropped))| (!dropped).then_some((index, entry)))
        .collect::<Vec<_>>();
    let rank = order
        .iter()
        .enumerate()
        .map(|(rank, index)| (*index, rank))
        .collect::<HashMap<_, _>>();
    keep.sort_unstable_by_key(|(index, _)| rank[index]);
    Ok(keep.into_iter().map(|(_, entry)| entry).collect())
}

/// The same rule for one function's immediate matches, by value sets. A
/// function holds at most one match per set, so this stays small.
pub(super) fn suppress_immediates(matches: Vec<Match>) -> Vec<Match> {
    let keep = (0..matches.len())
        .map(|a| {
            !(0..matches.len()).any(|b| {
                b != a
                    && matches[a].values.is_subset(&matches[b].values)
                    && explains(
                        matches[a].values.len(),
                        &matches[a],
                        matches[b].values.len(),
                        &matches[b],
                    )
            })
        })
        .collect::<Vec<_>>();
    matches
        .into_iter()
        .zip(keep)
        .filter_map(|(entry, keep)| keep.then_some(entry))
        .collect()
}
