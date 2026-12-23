//! Inert binary inspection of a module of any size, read page by page.
//!
//! One pass indexes where each unit's rows begin (a section header, a
//! section's entries, one function body); a page decodes only the units it
//! shows, from their original bytes. Decoding is not semantic validation or
//! execution.
mod decode;
mod find;
mod operators;
#[cfg(test)]
mod tests;

use crate::{
    count_text::plural,
    error::{Error, Result, check_cancelled},
    result_cache::{Cache, kept},
    vm::{
        dispatch_shape::Meter,
        wasm_tables::{evaluate, place},
    },
    wasm_graph,
};
use decode::{Entries, Unit, decode, row};
pub use find::needle;
use find::{Tally, occurrences, tally};
pub(crate) use operators::{instruction, mnemonic, operator_name};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{Arc, Mutex, atomic::AtomicBool},
};
use wasmparser::{ElementItems, Encoding, Parser, Payload, TypeRef};

/// Every section name once, comma separated, is the longest honest request.
const MAX_SECTION_REQUEST: usize = 128;
/// A row window stops at `row_limit` rows or `WINDOW_BYTES` of serialized
/// rows, whichever comes first, so one page always fits a 128 KiB MCP result;
/// `next_offset` continues.
pub const WINDOW_MAX_ROWS: usize = 2048;
pub const WINDOW_BYTES: usize = 98_304;
/// Matches per search page; `next_offset` continues.
pub const MATCH_PAGE: usize = 1000;
/// Indexes and search tallies kept by module SHA-256 and section request, so
/// later pages and Find steps decode only the units they show.
const CACHED_INSPECTIONS: usize = 4;
const CACHED_SEARCHES: usize = 8;
/// Rows between polls of the request, so an abandoned read stops.
const POLL_ROWS: u64 = 4096;
const WHAT: &str = "WASM inspection";
const NOTICE: &str = "Static binary decoding only. Type validity, runtime calls, traps, memory growth, and value flow are not established.";

/// Section names double as the request vocabulary, so a row label and the
/// filter that selects it cannot drift apart. The index is the section ID.
const SECTION_NAMES: [&str; 14] = [
    "custom",
    "type",
    "import",
    "function",
    "table",
    "memory",
    "global",
    "export",
    "start",
    "element",
    "code",
    "data",
    "data_count",
    "tag",
];

fn bad(error: wasmparser::BinaryReaderError) -> Error {
    Error::protocol(format!("WASM decoding failed: {error}"))
}

pub(crate) fn section_name(id: u8) -> &'static str {
    SECTION_NAMES.get(id as usize).copied().unwrap_or("unknown")
}

/// Names in section ID order, which is not always the binary's order:
/// `data_count` (12) precedes `code` (10) and `tag` (13) sits between `memory`
/// and `global`. Repeated custom sections and IDs this version cannot name
/// collapse to one name.
fn section_list(ids: &BTreeSet<u8>) -> Vec<&'static str> {
    let mut names = ids.iter().map(|id| section_name(*id)).collect::<Vec<_>>();
    names.dedup();
    names
}

/// Parses a `sections` request value into section IDs.
///
/// An empty or unknown name is refused instead of widening to the whole
/// module: a caller that misspells a section must not receive a
/// complete-looking document it never asked for. The rejected name is not
/// echoed back, so the message carries the vocabulary instead of the input.
pub fn requested_sections(raw: &str) -> Result<BTreeSet<u8>> {
    if raw.len() > MAX_SECTION_REQUEST {
        return Err(Error::bad("WASM section request exceeds 128 bytes"));
    }
    let mut ids = BTreeSet::new();
    for name in raw.split(',') {
        let id = SECTION_NAMES
            .iter()
            .position(|known| *known == name)
            .ok_or_else(|| {
                Error::bad(format!(
                    "A WASM section request names only: {}",
                    SECTION_NAMES.join(", ")
                ))
            })?;
        ids.insert(id as u8);
    }
    Ok(ids)
}

struct Segment {
    first_row: u64,
    /// The first row's byte offset. Rows never move backward in the binary,
    /// so a byte offset is found by bisecting these.
    first_byte: usize,
    unit: Unit,
}

/// One module's row index under one section request.
pub struct Inspection {
    summary: Value,
    segments: Vec<Segment>,
    total_rows: u64,
}

struct Builder<'b> {
    bytes: &'b [u8],
    cancelled: &'b AtomicBool,
    segments: Vec<Segment>,
    total_rows: u64,
    instructions: u64,
}
impl Builder<'_> {
    /// Walks a unit once, so its row count comes from the same decode a page
    /// uses and every byte it covers is decoded before any page is served.
    fn add(&mut self, unit: Unit) -> Result<u64> {
        let (mut rows, mut first, mut instructions) = (0u64, None, 0u64);
        let cancelled = self.cancelled;
        decode(self.bytes, &unit, &mut |coord, _| {
            if rows.is_multiple_of(POLL_ROWS) {
                check_cancelled(cancelled, WHAT)?;
            }
            first.get_or_insert(coord.start);
            rows += 1;
            instructions += u64::from(coord.kind == "instruction");
            Ok(true)
        })?;
        if let Some(first_byte) = first {
            self.segments.push(Segment {
                first_row: self.total_rows,
                first_byte,
                unit,
            });
            self.total_rows += rows;
            self.instructions += instructions;
        }
        Ok(rows)
    }
}

/// Indexes `bytes`, with rows only for the requested sections.
///
/// `sections` of `None` requests the whole module. A request narrows which
/// sections produce rows; it never narrows the traversal itself, so section
/// framing, import and function counts, and the function/code agreement check
/// hold exactly as they do for an unfiltered request.
fn index(
    bytes: &[u8],
    sections: Option<&BTreeSet<u8>>,
    cancelled: &AtomicBool,
) -> Result<Inspection> {
    // An absent request selects every section, including an ID this version
    // cannot name. A present request selects exactly the IDs it names.
    let selected = |id: u8| sections.is_none_or(|ids| ids.contains(&id));
    let mut built = Builder {
        bytes,
        cancelled,
        segments: Vec::new(),
        total_rows: 0,
        instructions: 0,
    };
    let mut omissions: Vec<String> = Vec::new();
    let mut analyzed = BTreeSet::new();
    let mut excluded = BTreeSet::new();
    let mut truncated = BTreeSet::new();
    // The section whose rows are being decoded, or `None` while a section the
    // request excluded is walked, so an excluded section is never reported
    // as left opaque.
    let mut current = None;
    let mut section_count = 0u64;
    let mut imported_functions = 0u32;
    let mut functions = 0u32;
    let mut declared_functions = 0u32;
    let mut types = 0u64;
    let mut ended = false;
    let mut function_types = Vec::new();
    let meter = Meter::new();
    let (mut imported_globals, mut constants, mut minimums) = (0u32, Vec::new(), Vec::new());
    let mut trapped = false;
    for payload in Parser::new(0).parse_all(bytes) {
        check_cancelled(cancelled, WHAT)?;
        let payload = payload.map_err(bad)?;
        if let Some((id, range)) = payload.as_section() {
            section_count += 1;
            if selected(id) {
                analyzed.insert(id);
                current = Some(id);
            } else {
                excluded.insert(id);
                current = None;
            }
            // Every section keeps its row, including one the request excludes,
            // so a filtered document still names the bytes it did not decode.
            built.add(Unit::Single {
                kind: "section",
                start: range.start,
                end: range.end,
                function: None,
                text: format!(
                    "{} section ({})",
                    section_name(id),
                    plural(range.len(), "byte", "bytes")
                ),
            })?;
        }
        let entries = |wanted: bool, kind: Entries, range: std::ops::Range<usize>| {
            wanted.then_some(Unit::Entries {
                kind,
                start: range.start,
                end: range.end,
            })
        };
        let unit = match payload {
            Payload::Version {
                num: 1,
                encoding: Encoding::Module,
                ..
            } => None,
            Payload::Version { .. } => {
                return Err(Error::protocol(
                    "Only WASM core module version 1 is supported",
                ));
            }
            Payload::TypeSection(reader) => {
                let range = reader.range();
                if selected(1) {
                    types += built.add(Unit::Types {
                        start: range.start,
                        end: range.end,
                        first_type: types,
                    })?;
                }
                None
            }
            Payload::ImportSection(reader) => {
                // A defined function's index continues the imported range, so
                // imports are always counted even when their rows are not
                // requested. Only the rows follow the request.
                let range = reader.range();
                let first_function = imported_functions;
                for (seen, entry) in reader.into_iter().enumerate() {
                    if (seen as u64).is_multiple_of(POLL_ROWS) {
                        check_cancelled(cancelled, WHAT)?;
                    }
                    match entry.map_err(bad)?.ty {
                        TypeRef::Func(_) => {
                            imported_functions = imported_functions
                                .checked_add(1)
                                .ok_or_else(|| Error::protocol("WASM function index overflow"))?;
                        }
                        TypeRef::Global(_) => imported_globals += 1,
                        TypeRef::Table(table) => minimums.push(table.initial),
                        _ => {}
                    }
                }
                selected(2).then_some(Unit::Imports {
                    start: range.start,
                    end: range.end,
                    first_function,
                })
            }
            Payload::FunctionSection(reader) => {
                let range = reader.range();
                declared_functions = reader.count();
                for (seen, ty) in reader.into_iter().enumerate() {
                    if (seen as u64).is_multiple_of(POLL_ROWS) {
                        check_cancelled(cancelled, WHAT)?;
                    }
                    function_types.push(ty.map_err(bad)?);
                }
                selected(3).then_some(Unit::Declarations {
                    start: range.start,
                    end: range.end,
                    first_function: imported_functions,
                })
            }
            Payload::TableSection(reader) => {
                let range = reader.range();
                for table in reader.clone() {
                    minimums.push(table.map_err(bad)?.ty.initial);
                }
                entries(selected(4), Entries::Table, range)
            }
            Payload::MemorySection(reader) => entries(selected(5), Entries::Memory, reader.range()),
            Payload::GlobalSection(reader) => {
                // An element segment's offset may read a defined global.
                let range = reader.range();
                for global in reader {
                    let global = global.map_err(bad)?;
                    let value = (!global.ty.mutable)
                        .then(|| evaluate(&global.init_expr, imported_globals, &constants, &meter))
                        .flatten();
                    constants.push(value);
                }
                entries(selected(6), Entries::Global, range)
            }
            Payload::TagSection(reader) => entries(selected(13), Entries::Tag, reader.range()),
            Payload::ExportSection(reader) => entries(selected(7), Entries::Export, reader.range()),
            Payload::ElementSection(reader) => {
                if selected(9) {
                    for (segment, element) in reader.into_iter().enumerate() {
                        check_cancelled(cancelled, WHAT)?;
                        let element = element.map_err(bad)?;
                        let count = match &element.items {
                            ElementItems::Functions(items) => items.count(),
                            ElementItems::Expressions(_, items) => items.count(),
                        };
                        let (table, placement) = place(
                            &element.kind,
                            count as usize,
                            imported_globals,
                            &constants,
                            &minimums,
                            &mut trapped,
                            &meter,
                        );
                        built.add(Unit::Element {
                            start: element.range.start,
                            end: element.range.end,
                            segment: segment as u32,
                            table,
                            placement,
                        })?;
                    }
                }
                None
            }
            Payload::DataSection(reader) => entries(selected(11), Entries::Data, reader.range()),
            Payload::StartSection { func, range } => selected(8).then(|| Unit::Single {
                kind: "start",
                start: range.start,
                end: range.end,
                function: Some(func),
                text: format!("start function {func}"),
            }),
            Payload::CodeSectionStart { count, .. } => {
                if count != declared_functions {
                    return Err(Error::protocol("WASM function and code counts disagree"));
                }
                None
            }
            Payload::CodeSectionEntry(body) => {
                let index = imported_functions
                    .checked_add(functions)
                    .ok_or_else(|| Error::protocol("WASM function index overflow"))?;
                let ty = *function_types
                    .get(functions as usize)
                    .ok_or_else(|| Error::protocol("WASM function declaration is unavailable"))?;
                functions += 1;
                // A body this request did not ask for is counted from the
                // section's own framing and never read: its locals,
                // instructions and control structure stay unverified, which
                // the coverage lists report.
                let range = body.range();
                selected(10).then_some(Unit::Body {
                    index,
                    ty,
                    start: range.start,
                    end: range.end,
                })
            }
            Payload::CustomSection(reader) => selected(0).then(|| {
                let range = reader.range();
                Unit::Single {
                    kind: "custom",
                    start: range.start,
                    end: range.end,
                    function: None,
                    text: format!(
                        "{:?} - {} (opaque custom data)",
                        reader.name(),
                        plural(reader.data().len(), "byte", "bytes")
                    ),
                }
            }),
            Payload::DataCountSection { .. } => None,
            Payload::End(_) => {
                ended = true;
                None
            }
            _ => {
                // Every payload reaching this arm carries a section ID, so the
                // section row above named it and its contents stay opaque.
                let reason = "An unsupported section was left opaque.";
                if !omissions.iter().any(|v| v == reason) {
                    omissions.push(reason.into());
                }
                if let Some(id) = current {
                    truncated.insert(id);
                }
                None
            }
        };
        if let Some(unit) = unit {
            built.add(unit)?;
        }
    }
    if ended && declared_functions != functions {
        return Err(Error::protocol("WASM function bodies are missing"));
    }
    for id in &truncated {
        analyzed.remove(id);
    }
    if let Some(ids) = sections {
        // A filtered document never claims the whole module, even when the
        // request happened to exclude nothing present in these bytes.
        omissions.push(format!(
            "Only the requested sections were decoded: {}.",
            section_list(ids).join(", ")
        ));
    }
    let summary = json!({"schema":"wasm-inspection-v2","artifact_id":null,"sha256":null,"byte_size":bytes.len(),
        "status":if ended && omissions.is_empty() {"decoded"} else {"partial"},
        "sections":section_count,"defined_functions":functions,"imported_functions":imported_functions,
        "instructions":built.instructions,"omissions":omissions,
        "coverage":{"requested_sections":sections.map(section_list),"analyzed_sections":section_list(&analyzed),
        "excluded_sections":section_list(&excluded),"truncated_sections":section_list(&truncated),
        "section_map_complete":ended},
        "notice":NOTICE});
    Ok(Inspection {
        summary,
        segments: built.segments,
        total_rows: built.total_rows,
    })
}

/// Where a row window starts.
#[derive(Clone, Copy)]
pub enum Start {
    Row(u64),
    /// The first row at this byte offset, or else the last row before it.
    Byte(usize),
}

impl Inspection {
    fn segment_of_row(&self, row: u64) -> usize {
        self.segments
            .partition_point(|segment| segment.first_row <= row)
            .saturating_sub(1)
    }

    /// The first row whose byte offset is `byte`, or else the last row that
    /// starts before it.
    fn locate(&self, bytes: &[u8], byte: usize, cancelled: &AtomicBool) -> Result<u64> {
        if byte >= bytes.len() {
            return Err(Error::bad("byte_offset is past the module's last byte"));
        }
        let after = self.segments.partition_point(|s| s.first_byte < byte);
        if let Some(exact) = self.segments.get(after).filter(|s| s.first_byte == byte) {
            return Ok(exact.first_row);
        }
        let Some(segment) = after.checked_sub(1).map(|at| &self.segments[at]) else {
            return Err(Error::bad("byte_offset precedes the first inspection row"));
        };
        let (mut at, mut found) = (segment.first_row, segment.first_row);
        decode(bytes, &segment.unit, &mut |coord, _| {
            if (at - segment.first_row).is_multiple_of(POLL_ROWS) {
                check_cancelled(cancelled, WHAT)?;
            }
            if coord.start > byte {
                return Ok(false);
            }
            found = at;
            at += 1;
            Ok(coord.start != byte)
        })?;
        Ok(found)
    }

    /// Rows from `offset`, up to `limit` rows or `WINDOW_BYTES`.
    fn rows(
        &self,
        bytes: &[u8],
        offset: u64,
        limit: usize,
        cancelled: &AtomicBool,
    ) -> Result<Vec<Value>> {
        let mut rows = Vec::new();
        let mut used = 0usize;
        let mut full = false;
        for segment in &self.segments[self.segment_of_row(offset).min(self.segments.len())..] {
            let mut at = segment.first_row;
            decode(bytes, &segment.unit, &mut |coord, text| {
                if (at - segment.first_row).is_multiple_of(POLL_ROWS) {
                    check_cancelled(cancelled, WHAT)?;
                }
                at += 1;
                if at <= offset {
                    return Ok(true);
                }
                let value = row(coord, text());
                let size = serde_json::to_vec(&value).map_or(usize::MAX, |v| v.len() + 1);
                if !rows.is_empty() && used.saturating_add(size) > WINDOW_BYTES {
                    full = true;
                    return Ok(false);
                }
                used = used.saturating_add(size);
                rows.push(value);
                full = rows.len() >= limit;
                Ok(!full)
            })?;
            if full {
                break;
            }
        }
        Ok(rows)
    }
}

type Key = (String, Option<BTreeSet<u8>>);

fn inspection(
    artifact: &wasm_graph::Artifact,
    sections: Option<&BTreeSet<u8>>,
    cancelled: &AtomicBool,
) -> Result<Arc<Inspection>> {
    static INSPECTIONS: Cache<Key, Inspection> = Mutex::new(Vec::new());
    let key = (
        artifact.sha256.as_str().unwrap_or_default().to_owned(),
        sections.cloned(),
    );
    kept(&INSPECTIONS, key, CACHED_INSPECTIONS, || {
        index(&artifact.bytes, sections, cancelled)
    })
}

/// One window of a module's inspection. The bytes are read and verified on
/// every request; only the row index is kept between requests.
pub fn load(
    root: &Path,
    id: &str,
    sections: Option<&BTreeSet<u8>>,
    start: Start,
    limit: usize,
    cancelled: &AtomicBool,
) -> Result<Value> {
    let artifact = wasm_graph::artifact(root, id)?;
    let inspection = inspection(&artifact, sections, cancelled).map_err(|mut error| {
        // A module cut inside a section does not decode at all.
        if let Some(detail) = artifact.cut_short {
            error.message = format!("{}. {detail}", error.message);
        }
        error
    })?;
    let offset = match start {
        Start::Row(row) if row > inspection.total_rows => {
            return Err(Error::bad("row_offset exceeds the row count"));
        }
        Start::Row(row) => row,
        Start::Byte(byte) => inspection.locate(&artifact.bytes, byte, cancelled)?,
    };
    let rows = inspection.rows(&artifact.bytes, offset, limit, cancelled)?;
    let next = offset + rows.len() as u64;
    let mut document = inspection.summary.clone();
    document["artifact_id"] = artifact.artifact_id;
    document["sha256"] = artifact.sha256;
    if let Some(detail) = artifact.cut_short {
        document["status"] = json!("partial");
        document["omissions"]
            .as_array_mut()
            .expect("inspection omissions")
            .push(json!(detail));
    }
    document["row_window"] = json!({
        "offset": offset,
        "rows": rows.len(),
        "total_rows": inspection.total_rows,
        "next_offset": if next < inspection.total_rows { json!(next) } else { Value::Null },
    });
    document["rows"] = Value::Array(rows);
    Ok(document)
}

/// Every case-insensitive occurrence of `query` in the rows' text, paged. The
/// whole inspection is searched once per query, and the count of matches in
/// each unit is kept, so a later page decodes only the units it lists.
pub fn search(
    root: &Path,
    id: &str,
    sections: Option<&BTreeSet<u8>>,
    query: &str,
    offset: u64,
    limit: usize,
    cancelled: &AtomicBool,
) -> Result<Value> {
    static SEARCHES: Cache<(Key, String), Tally> = Mutex::new(Vec::new());
    let needle = needle(query)?;
    let artifact = wasm_graph::artifact(root, id)?;
    let inspection = inspection(&artifact, sections, cancelled)?;
    let key = (
        (
            artifact.sha256.as_str().unwrap_or_default().to_owned(),
            sections.cloned(),
        ),
        needle.clone(),
    );
    let tally = kept(&SEARCHES, key, CACHED_SEARCHES, || {
        tally(&inspection, &artifact.bytes, &needle, cancelled)
    })?;
    if offset > tally.total {
        return Err(Error::bad("match_offset exceeds the match count"));
    }
    let mut matches = Vec::new();
    let mut scratch = String::new();
    let first = tally
        .starts
        .partition_point(|start| *start <= offset)
        .saturating_sub(1);
    for (at, (segment, start)) in inspection
        .segments
        .iter()
        .zip(&tally.starts)
        .enumerate()
        .skip(first)
    {
        if matches.len() >= limit || *start >= tally.total {
            break;
        }
        // A unit without a match is never decoded.
        if tally.starts.get(at + 1).is_some_and(|next| next == start) {
            continue;
        }
        let (mut at, mut rank) = (segment.first_row, *start);
        decode(&artifact.bytes, &segment.unit, &mut |coord, text| {
            if (at - segment.first_row).is_multiple_of(POLL_ROWS) {
                check_cancelled(cancelled, WHAT)?;
            }
            let row = at;
            at += 1;
            occurrences(&text(), &needle, &mut scratch, &mut |column, length| {
                rank += 1;
                if rank > offset {
                    matches.push(json!({"row":row,"byte_offset":coord.start,"column":column,"length":length}));
                }
                Ok(matches.len() < limit)
            })
        })?;
    }
    let next = offset + matches.len() as u64;
    Ok(
        json!({"schema":"wasm-inspection-search-v1","artifact_id":artifact.artifact_id,"sha256":artifact.sha256,
        "query":query,"requested_sections":sections.map(section_list),"total_matches":tally.total,
        "total_rows":inspection.total_rows,"matches":matches,
        "match_window":{"offset":offset,"matches":matches.len(),
        "next_offset":if next < tally.total {json!(next)} else {Value::Null}}}),
    )
}
