//! The walk over every function body: constant immediates against the
//! immediate tables, and integer immediates and load offsets against where the
//! data matches sit in memory.
use super::{
    MAX_REFERENCES, MAX_SITES, WHAT, bad,
    matches::{Candidates, Match, suppress_immediates},
};
use crate::{
    error::{Result, check_cancelled},
    wasm_constants::{self, Width},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::atomic::AtomicBool,
};
use wasmparser::{Operator, Parser, Payload};

#[derive(Default)]
struct Hit {
    indexes: BTreeSet<u32>,
    first: usize,
    sites: Vec<Value>,
    site_count: usize,
}

fn memarg_offset(op: &Operator<'_>) -> Option<u64> {
    use Operator::*;
    match op {
        I32Load { memarg }
        | I64Load { memarg }
        | F32Load { memarg }
        | F64Load { memarg }
        | I32Load8S { memarg }
        | I32Load8U { memarg }
        | I32Load16S { memarg }
        | I32Load16U { memarg }
        | I64Load8S { memarg }
        | I64Load8U { memarg }
        | I64Load16S { memarg }
        | I64Load16U { memarg }
        | I64Load32S { memarg }
        | I64Load32U { memarg }
        | V128Load { memarg } => Some(memarg.offset),
        _ => None,
    }
}

pub(super) struct Scan {
    pub(super) functions_scanned: usize,
    pub(super) immediates: usize,
}

/// Where data matches sit in memory: an exact start address, which a
/// function's `i32.const` or `i64.const` names when it takes the table's
/// address, and the whole range, which a load's constant offset falls into
/// when it reads the table at a fixed index. Any other immediate inside a
/// range is not a reference: Emscripten's data starts at 1024, so loop
/// bounds and sizes land inside tables all the time.
struct Targets {
    starts: HashMap<u64, Vec<usize>>,
    ranges: Vec<(u64, u64, usize)>,
}

impl Targets {
    fn new(matches: &[Match]) -> Self {
        let mut starts: HashMap<u64, Vec<usize>> = HashMap::new();
        let mut ranges = Vec::new();
        for (index, entry) in matches.iter().enumerate() {
            if let Some(start) = entry.address {
                starts.entry(start).or_default().push(index);
            }
            // Loads are matched against the runs, so a load into a table
            // that sits between two runs of another match is not theirs.
            for part in &entry.parts {
                if let Some(address) = part.address {
                    ranges.push((
                        address,
                        address.saturating_add((part.end - part.start) as u64),
                        index,
                    ));
                }
            }
        }
        ranges.sort_unstable();
        Self { starts, ranges }
    }
}

fn reference(entry: &mut Match, function: u32, offset: usize, via: &'static str) {
    entry.reference_count += 1;
    if entry.references.len() < MAX_REFERENCES {
        entry
            .references
            .push(json!({"function_index":function,"byte_offset":offset,"via":via}));
    }
}

/// Walks every body once: constant immediates against the immediate table,
/// and integer immediates and load offsets against the data matches. The
/// bodies are read from the module again rather than kept, so a module of
/// millions of tiny functions costs no stored list.
pub(super) fn scan_functions(
    bytes: &[u8],
    imported_functions: u32,
    data_matches: &mut [Match],
    cancelled: &AtomicBool,
    out: &mut Candidates,
) -> Result<Scan> {
    let table = wasm_constants::immediates();
    let catalog = wasm_constants::catalog();
    let targets = Targets::new(data_matches);
    let mut scan = Scan {
        functions_scanned: 0,
        immediates: 0,
    };
    let mut position = 0u32;
    for payload in Parser::new(0).parse_all(bytes) {
        let body = match payload.map_err(bad)? {
            Payload::CodeSectionEntry(body) => body,
            Payload::DataSection(_) | Payload::End(_) => break,
            _ => continue,
        };
        check_cancelled(cancelled, WHAT)?;
        let function = imported_functions + position;
        position += 1;
        let mut hits: BTreeMap<u16, Hit> = BTreeMap::new();
        let mut reader = body.get_operators_reader().map_err(bad)?;
        let mut count = 0usize;
        // Two value constants in a row can spell one 64-bit element, high or
        // low half first. A value constant is one the next instruction
        // consumes; an i32.const followed by another constant is an operand
        // such as a store address, so `i32.const addr; i32.const lo;
        // i32.store; i32.const addr; i32.const hi; i32.store` pairs lo with
        // hi. `held` waits for the next instruction to classify it, and
        // `previous` is the last value constant not yet paired.
        let mut held: Option<(u32, usize)> = None;
        let mut previous: Option<(u32, usize)> = None;
        let record = |hits: &mut BTreeMap<u16, Hit>,
                      entries: Option<&Vec<(u16, u32)>>,
                      offset: usize,
                      operator: &'static str| {
            for (set, index) in entries.into_iter().flatten() {
                let hit = hits.entry(*set).or_insert_with(|| Hit {
                    first: offset,
                    ..Hit::default()
                });
                hit.indexes.insert(*index);
                hit.site_count += 1;
                if hit.sites.len() < MAX_SITES {
                    hit.sites
                        .push(json!({"byte_offset":offset,"operator":operator}));
                }
            }
        };
        let pair = |hits: &mut BTreeMap<u16, Hit>, high: u32, low: u32, offset: usize| {
            let wide = (u64::from(high) << 32) | u64::from(low);
            let entries = table.high.get(&high).map(|list| {
                list.iter()
                    .filter(|(set, index)| catalog[*set as usize].values[*index as usize] == wide)
                    .copied()
                    .collect::<Vec<_>>()
            });
            let found = entries.as_ref().is_some_and(|list| !list.is_empty());
            record(hits, entries.as_ref(), offset, "i32.const pair");
            found
        };
        let address = |value: u64, offset: usize, data_matches: &mut [Match]| {
            for index in targets.starts.get(&value).into_iter().flatten() {
                reference(
                    &mut data_matches[*index],
                    function,
                    offset,
                    "address_immediate",
                );
            }
        };
        let load = |value: u64, offset: usize, data_matches: &mut [Match]| {
            if value == 0 {
                return;
            }
            let end = targets
                .ranges
                .partition_point(|(start, ..)| *start <= value);
            for (start, stop, index) in targets.ranges[..end].iter().rev().take(4) {
                if value >= *start && value < *stop {
                    reference(&mut data_matches[*index], function, offset, "load_offset");
                }
            }
        };
        while !reader.eof() {
            count += 1;
            if count.is_multiple_of(4096) {
                check_cancelled(cancelled, WHAT)?;
            }
            let (op, offset) = reader.read_with_offset().map_err(bad)?;
            if let Some((value, at)) = held.take()
                && !matches!(op, Operator::I32Const { .. })
            {
                previous = match previous {
                    Some((first, first_at))
                        if pair(&mut hits, first, value, first_at)
                            || pair(&mut hits, value, first, first_at) =>
                    {
                        None
                    }
                    _ => Some((value, at)),
                };
            }
            match op {
                Operator::I32Const { value } => {
                    scan.immediates += 1;
                    let value = value as u32;
                    record(&mut hits, table.four.get(&value), offset, "i32.const");
                    address(u64::from(value), offset, data_matches);
                    held = Some((value, offset));
                }
                Operator::I64Const { value } => {
                    scan.immediates += 1;
                    let value = value as u64;
                    record(&mut hits, table.eight.get(&value), offset, "i64.const");
                    // Go keeps 32-bit arithmetic in i64 registers.
                    if let Ok(narrow) = u32::try_from(value) {
                        record(&mut hits, table.four.get(&narrow), offset, "i64.const");
                    }
                    address(value, offset, data_matches);
                }
                // A float immediate is matched by its bits: an optimizer can
                // move an integer constant through a float store.
                Operator::F32Const { value } => {
                    scan.immediates += 1;
                    record(
                        &mut hits,
                        table.four.get(&value.bits()),
                        offset,
                        "f32.const",
                    );
                }
                Operator::F64Const { value } => {
                    scan.immediates += 1;
                    record(
                        &mut hits,
                        table.eight.get(&value.bits()),
                        offset,
                        "f64.const",
                    );
                }
                Operator::V128Const { value } => {
                    scan.immediates += 1;
                    let lanes = value.bytes();
                    for lane in lanes.as_chunks::<4>().0 {
                        let word = u32::from_le_bytes(*lane);
                        record(&mut hits, table.four.get(&word), offset, "v128.const");
                    }
                    for lane in lanes.as_chunks::<8>().0 {
                        let word = u64::from_le_bytes(*lane);
                        record(&mut hits, table.eight.get(&word), offset, "v128.const");
                    }
                }
                ref other => {
                    if let Some(memory_offset) = memarg_offset(other) {
                        load(memory_offset, offset, data_matches);
                    }
                }
            }
        }
        scan.functions_scanned += 1;
        let mut found = Vec::new();
        for (set_number, hit) in hits {
            let set = &catalog[set_number as usize];
            if hit.indexes.len() < set.immediate_min {
                continue;
            }
            let mut values = BTreeSet::new();
            for index in &hit.indexes {
                let value = set.values[*index as usize];
                values.insert(value);
                if set.width == Width::Word64 {
                    values.insert(value >> 32);
                    values.insert(value & 0xffff_ffff);
                }
            }
            let mut entry = Match {
                set: set_number as usize,
                location: "immediate",
                covered: [0; 4],
                first: 0,
                end_index: 0,
                byte_offset: hit.first,
                byte_end: hit.first,
                preview_end: hit.first,
                segments: Vec::new(),
                encoding: None,
                runs: 0,
                parts: Vec::new(),
                address: None,
                address_end: None,
                references: Vec::new(),
                reference_count: 0,
                function: Some(function),
                sites: hit.sites,
                site_count: hit.site_count,
                values,
            };
            for index in &hit.indexes {
                entry.cover(*index as usize, *index as usize + 1);
            }
            found.push(entry);
        }
        for entry in suppress_immediates(found) {
            out.push(entry);
        }
    }
    Ok(scan)
}
