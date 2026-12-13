//! Find over inspection rows: the folded query, case-insensitive occurrences
//! with UTF-16 columns, and the per-segment match tally counted on every core.
use super::{Inspection, POLL_ROWS, WHAT, decode::decode};
use crate::error::{Error, Result, check_cancelled};
use std::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    thread,
};

/// Unicode simple lowercase of one character. Folding never changes a text's
/// character count, so a match maps back to the original one to one.
fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(single), None) => single,
        _ => c,
    }
}

/// The folded form of a Find query: a nonempty single-line literal.
pub fn needle(query: &str) -> Result<String> {
    if query.is_empty() {
        return Err(Error::bad("q is required"));
    }
    if query.contains(['\r', '\n', '\u{2028}', '\u{2029}']) {
        return Err(Error::bad(
            "Find uses a single-line literal; line separators are not supported",
        ));
    }
    Ok(query.chars().map(fold).collect())
}

/// Calls `found` with the UTF-16 column and length of each nonoverlapping
/// case-insensitive occurrence of `needle` in `text`, left to right, as a
/// JavaScript `giu` search finds them. Returns false once `found` does.
/// `scratch` holds the folded text, so a caller searching many rows reuses
/// one buffer.
pub(super) fn occurrences(
    text: &str,
    needle: &str,
    scratch: &mut String,
    found: &mut dyn FnMut(usize, usize) -> Result<bool>,
) -> Result<bool> {
    if text.is_ascii() {
        // An ASCII character folds to an ASCII one, so a needle that is not
        // ASCII once folded cannot occur here.
        if !needle.is_ascii() {
            return Ok(true);
        }
        scratch.clear();
        scratch.push_str(text);
        scratch.make_ascii_lowercase();
        for (at, _) in scratch.match_indices(needle) {
            if !found(at, needle.len())? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    let mut folded = String::with_capacity(text.len());
    // The UTF-16 column of the original character behind each folded byte,
    // and one past the end.
    let mut columns = Vec::with_capacity(text.len() + 1);
    let mut column = 0;
    for c in text.chars() {
        let f = fold(c);
        folded.push(f);
        columns.extend(std::iter::repeat_n(column, f.len_utf8()));
        column += c.len_utf16();
    }
    columns.push(column);
    for (at, matched) in folded.match_indices(needle) {
        let start = columns[at];
        if !found(start, columns[at + matched.len()] - start)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Matches per segment, so a page of matches decodes only its segments.
pub(super) struct Tally {
    /// Matches before each segment.
    pub(super) starts: Vec<u64>,
    pub(super) total: u64,
}

/// Segments one counting worker takes at a time.
pub(super) const TALLY_RUN: usize = 64;

/// Counts every segment's matches on every core. Each worker takes the next
/// run of segments until none is left, so a module of a few huge bodies and
/// one of many small ones both spread across workers. The first error, a
/// cancelled request among them, stops every worker.
pub(super) fn tally(
    inspection: &Inspection,
    bytes: &[u8],
    needle: &str,
    cancelled: &AtomicBool,
) -> Result<Tally> {
    let segments = &inspection.segments;
    let runs = segments.len().div_ceil(TALLY_RUN);
    let workers = thread::available_parallelism()
        .map_or(1, usize::from)
        .clamp(1, runs.max(1));
    let next = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let count_runs = || -> Result<Vec<(usize, Vec<u64>)>> {
        let mut counted = Vec::new();
        let mut scratch = String::new();
        let mut seen = 0u64;
        loop {
            let run = next.fetch_add(1, Ordering::Relaxed);
            if run >= runs || failed.load(Ordering::Relaxed) {
                return Ok(counted);
            }
            let mut counts = Vec::with_capacity(TALLY_RUN);
            for segment in &segments[run * TALLY_RUN..segments.len().min((run + 1) * TALLY_RUN)] {
                let mut count = 0u64;
                let decoded = decode(bytes, &segment.unit, &mut |_, text| {
                    if seen.is_multiple_of(POLL_ROWS) {
                        check_cancelled(cancelled, WHAT)?;
                    }
                    seen += 1;
                    occurrences(&text(), needle, &mut scratch, &mut |_, _| {
                        count += 1;
                        Ok(true)
                    })
                });
                if let Err(error) = decoded {
                    failed.store(true, Ordering::Relaxed);
                    return Err(error);
                }
                counts.push(count);
            }
            counted.push((run, counts));
        }
    };
    let mut counted = thread::scope(|scope| {
        let others: Vec<_> = (1..workers).map(|_| scope.spawn(count_runs)).collect();
        let mut counted = vec![count_runs()];
        counted.extend(others.into_iter().map(|worker| {
            worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        }));
        counted
    })
    .into_iter()
    .collect::<Result<Vec<_>>>()?
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    counted.sort_unstable_by_key(|(run, _)| *run);
    let mut starts = Vec::with_capacity(segments.len());
    let mut total = 0u64;
    for count in counted.into_iter().flat_map(|(_, counts)| counts) {
        starts.push(total);
        total += count;
    }
    Ok(Tally { starts, total })
}
