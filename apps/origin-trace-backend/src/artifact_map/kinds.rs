//! The kind pass: per-cell kinds from facts the store already has, Wasm
//! section framing and data segments, the JavaScript lexer's string
//! literals, and the published VM byte attributions.
use super::{Kinds, MIXED_FLAG, boundary, check};
use crate::{
    error::{Error, Result},
    evidence, lone_surrogates,
    vm::js_lexer::{Kind as TokenKind, Lexer},
    wasm,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::Path,
    sync::atomic::AtomicBool,
};

pub(super) const WASM_HEADER_BYTES: u64 = 8;

/// The VM opcode workspace the analyzer publishes into the artifact store.
pub(super) const VM_WORKSPACE_DOCUMENT: &str = "analysis/vm-opcode-workspace-v2.json";
/// The analyzer attributes VM bytes only inside this retained preview.
const VM_ANALYZED_BYTES: u64 = 4096;

struct KindRow {
    id: String,
    label: String,
    group: &'static str,
}

/// Per-cell byte counts for each kind, fixed at `cells * kinds` integers.
struct KindCounts {
    counts: Vec<u32>,
    kinds: usize,
    cells: u64,
    byte_length: u64,
    default: u8,
}

impl KindCounts {
    fn new(kinds: usize, cells: u64, byte_length: u64, default: u8) -> Self {
        Self {
            counts: vec![0; kinds * cells as usize],
            kinds,
            cells,
            byte_length,
            default,
        }
    }

    fn add(&mut self, start: u64, end: u64, kind: u8) {
        let end = end.min(self.byte_length);
        if start >= end || self.cells == 0 {
            return;
        }
        let estimate = u128::from(start) * u128::from(self.cells) / u128::from(self.byte_length);
        let mut cell = (estimate as u64).min(self.cells - 1);
        while cell > 0 && boundary(cell, self.cells, self.byte_length) > start {
            cell -= 1;
        }
        while cell < self.cells {
            let cell_start = boundary(cell, self.cells, self.byte_length);
            if cell_start >= end {
                break;
            }
            let cell_end = boundary(cell + 1, self.cells, self.byte_length);
            let overlap = cell_end.min(end).saturating_sub(cell_start.max(start));
            if overlap > 0 {
                self.counts[cell as usize * self.kinds + kind as usize] += overlap as u32;
            }
            cell += 1;
        }
    }

    fn finish(self, kinds: Vec<KindRow>) -> (Vec<u8>, Vec<Value>) {
        let mut cells = vec![0u8; self.cells as usize];
        let mut bytes = vec![0u64; kinds.len()];
        let mut windows = vec![0u64; kinds.len()];
        for cell in 0..self.cells {
            let window = (boundary(cell + 1, self.cells, self.byte_length)
                - boundary(cell, self.cells, self.byte_length)) as u32;
            let row = &self.counts[cell as usize * self.kinds..(cell as usize + 1) * self.kinds];
            let known = row.iter().sum::<u32>();
            // Bytes no fact named belong to the default kind.
            let remainder = window.saturating_sub(known);
            let mut dominant = self.default;
            let mut most = 0;
            let mut distinct = 0;
            for (index, count) in row.iter().enumerate() {
                let effective = *count
                    + if index == self.default as usize {
                        remainder
                    } else {
                        0
                    };
                if effective > 0 {
                    distinct += 1;
                }
                if effective > most {
                    most = effective;
                    dominant = index as u8;
                }
            }
            cells[cell as usize] = dominant | if distinct > 1 { MIXED_FLAG } else { 0 };
            windows[dominant as usize] += 1;
            for (index, count) in row.iter().enumerate() {
                bytes[index] += u64::from(*count);
            }
            bytes[self.default as usize] += u64::from(window - known);
        }
        let table = kinds
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                json!({"id":row.id,"label":row.label,"group":row.group,
                "bytes":bytes[index],"windows":windows[index]})
            })
            .collect();
        (cells, table)
    }
}

pub(super) fn unclassified(byte_length: u64, cell_count: u64, reason: &str) -> Kinds {
    let table = vec![KindRow {
        id: "unclassified".into(),
        label: "no recorded fact".into(),
        group: "unknown",
    }];
    let (cells, table) = KindCounts::new(1, cell_count, byte_length, 0).finish(table);
    Kinds {
        cells,
        table,
        facts: json!({"source":"none","complete":false,"notes":[reason]}),
    }
}

const WASM_DATA_KIND: u8 = 15;
const WASM_TAIL_KIND: u8 = 16;

fn wasm_kind_table() -> Vec<KindRow> {
    let mut rows = vec![KindRow {
        id: "wasm_header".into(),
        label: "module header".into(),
        group: "structure",
    }];
    for id in 0..14u8 {
        let name = wasm::section_name(id);
        rows.push(KindRow {
            id: format!("section_{name}"),
            label: format!("{name} section"),
            group: match name {
                "code" => "code",
                "data" => "data",
                "custom" => "custom",
                _ => "structure",
            },
        });
    }
    rows.push(KindRow {
        id: "data_segment".into(),
        label: "data segment".into(),
        group: "data",
    });
    rows.push(KindRow {
        id: "undecoded_tail".into(),
        label: "undecoded tail".into(),
        group: "undecoded",
    });
    rows
}

struct Frame {
    start: u64,
    end: u64,
    id: u8,
}
/// Every data segment's byte range, in module order, from one streaming pass
/// over the module's sections.
fn data_segments(bytes: &[u8], cancelled: &AtomicBool) -> Result<Vec<(u64, u64)>> {
    let bad = |_| Error::bad("The data section did not decode");
    let mut segments = Vec::new();
    for payload in wasmparser::Parser::new(0).parse_all(bytes) {
        if let wasmparser::Payload::DataSection(reader) = payload.map_err(bad)? {
            for entry in reader.into_iter_with_offsets() {
                if segments.len() % 4096 == 0 {
                    check(cancelled)?;
                }
                let (offset, entry) = entry.map_err(bad)?;
                segments.push((offset as u64, entry.range.end as u64));
            }
        }
    }
    Ok(segments)
}

/// Reads only each section's id and size, then seeks over its payload, so the
/// walk costs one small header per section however large the module is.
fn wasm_frames(
    file: &mut File,
    byte_length: u64,
    cancelled: &AtomicBool,
) -> Result<(Vec<Frame>, u64, Option<String>)> {
    let mut header = [0u8; 8];
    file.seek(SeekFrom::Start(0))?;
    if byte_length < WASM_HEADER_BYTES || file.read_exact(&mut header).is_err() {
        return Ok((Vec::new(), 0, Some("Module header is incomplete.".into())));
    }
    if &header[..4] != b"\0asm" {
        return Ok((Vec::new(), 0, Some("Module header is not \\0asm.".into())));
    }
    let mut frames = Vec::new();
    let mut position = WASM_HEADER_BYTES;
    while position < byte_length {
        check(cancelled)?;
        let mut raw = [0u8; 6];
        file.seek(SeekFrom::Start(position))?;
        let available = (byte_length - position).min(raw.len() as u64) as usize;
        file.read_exact(&mut raw[..available])?;
        // The pinned wasmparser reader decodes the framing integers.
        let mut reader = wasmparser::BinaryReader::new(&raw[..available], 0);
        let frame = reader.read_u8().and_then(|id| {
            let size = reader.read_var_u32()?;
            Ok((id, u64::from(size), reader.original_position() as u64))
        });
        let (id, size, header_bytes) = match frame {
            Ok(frame) => frame,
            Err(_) => {
                return Ok((
                    frames,
                    position,
                    Some(format!("Section framing stopped at byte {position}.")),
                ));
            }
        };
        let end = position + header_bytes + size;
        if id > 13 || end > byte_length {
            return Ok((
                frames,
                position,
                Some(format!("Section framing stopped at byte {position}.")),
            ));
        }
        frames.push(Frame {
            start: position,
            end,
            id,
        });
        position = end;
    }
    Ok((frames, position, None))
}

pub(super) fn wasm_kinds(
    root: &Path,
    artifact: &Value,
    file: &mut File,
    byte_length: u64,
    cell_count: u64,
    cancelled: &AtomicBool,
) -> Result<Kinds> {
    let table = wasm_kind_table();
    let mut counts = KindCounts::new(table.len(), cell_count, byte_length, WASM_TAIL_KIND);
    let (frames, decoded_end, stopped) = wasm_frames(file, byte_length, cancelled)?;
    let mut notes = Vec::new();
    if decoded_end > 0 {
        counts.add(0, WASM_HEADER_BYTES, 0);
    }
    let mut segments = Vec::<(u64, u64)>::new();
    let has_data = frames.iter().any(|frame| frame.id == 11);
    if has_data {
        let bytes = evidence::read(root, artifact)?;
        match data_segments(&bytes, cancelled) {
            Ok(listed) => segments = listed,
            Err(error) if error.status == 499 => return Err(error),
            Err(_) => {
                notes.push(
                    "The data section did not decode; its bytes keep the data section kind."
                        .to_owned(),
                );
            }
        }
    }
    let mut segment_rows = 0;
    for frame in &frames {
        let kind = 1 + frame.id;
        if u32::from(frame.id) == 11 {
            let mut cursor = frame.start;
            for &(start, end) in &segments {
                if start < cursor || end > frame.end || start >= end {
                    continue;
                }
                counts.add(cursor, start, kind);
                counts.add(start, end, WASM_DATA_KIND);
                cursor = end;
                segment_rows += 1;
            }
            counts.add(cursor, frame.end, kind);
        } else {
            counts.add(frame.start, frame.end, kind);
        }
    }
    if decoded_end < byte_length {
        notes.push(stopped.unwrap_or_else(|| "Bytes after the last section are undecoded.".into()));
    } else if let Some(stopped) = stopped {
        notes.push(stopped);
    }
    let (cells, kinds) = counts.finish(table);
    Ok(Kinds {
        cells,
        table: kinds,
        facts: json!({"source":"wasm_section_frames",
            "complete":decoded_end >= byte_length,"sections":frames.len(),
            "data_segments":segment_rows,"notes":notes}),
    })
}

pub(super) fn script_kinds(
    root: &Path,
    artifact: &Value,
    byte_length: u64,
    cell_count: u64,
    cancelled: &AtomicBool,
) -> Result<Kinds> {
    let table = vec![
        KindRow {
            id: "script_text".into(),
            label: "script text".into(),
            group: "code",
        },
        KindRow {
            id: "string".into(),
            label: "string".into(),
            group: "string",
        },
    ];
    let bytes = evidence::read(root, artifact)?;
    // U+FFFD for a lone surrogate keeps every byte offset of a token.
    let Some((source, _)) = lone_surrogates::text(&bytes) else {
        return Ok(unclassified(
            byte_length,
            cell_count,
            "This artifact is not valid UTF-8 JavaScript.",
        ));
    };
    let mut counts = KindCounts::new(table.len(), cell_count, byte_length, 0);
    let mut literals = 0u64;
    let mut string_bytes = 0u64;
    for (index, token) in Lexer::new(&source).enumerate() {
        if matches!(token.kind, TokenKind::String | TokenKind::TemplateText) {
            counts.add(token.start as u64, token.end as u64, 1);
            literals += 1;
            string_bytes += (token.end - token.start) as u64;
        }
        if index.is_multiple_of(65536) {
            check(cancelled)?;
        }
    }
    let (cells, kinds) = counts.finish(table);
    Ok(Kinds {
        cells,
        table: kinds,
        facts: json!({"source":"javascript_lexer","complete":true,
            "string_literals":literals,"string_bytes":string_bytes,"notes":[]}),
    })
}

#[derive(Deserialize)]
struct VmDocument {
    workspaces: Vec<VmWorkspace>,
}
#[derive(Deserialize)]
struct VmWorkspace {
    #[serde(default)]
    snapshots: Vec<VmSnapshot>,
    #[serde(default)]
    coverage: VmCoverage,
}
#[derive(Deserialize)]
struct VmSnapshot {
    artifact_id: String,
    byte_count: u64,
}
#[derive(Deserialize, Default)]
struct VmCoverage {
    #[serde(default)]
    attributions: Vec<VmAttribution>,
}
#[derive(Deserialize)]
struct VmAttribution {
    artifact_id: String,
    byte_offset: u64,
    byte_size: u64,
}

/// What a VM analysis says about a bytecode image: the `workspace` given, or
/// the one published in the store.
pub(super) fn vm_kinds(
    root: &Path,
    workspace: Option<&Value>,
    artifact: &Value,
    byte_length: u64,
    cell_count: u64,
) -> Kinds {
    let unavailable = |reason: &str| unclassified(byte_length, cell_count, reason);
    // Typed fields keep only the attribution rows; other workspace fields are
    // skipped by the reader instead of being materialized.
    let document = if let Some(workspace) = workspace {
        VmDocument::deserialize(workspace)
    } else {
        let Ok(file) = evidence::regular_file(&root.join(VM_WORKSPACE_DOCUMENT)) else {
            return unavailable("VM analysis has not been published for this store.");
        };
        serde_json::from_reader(BufReader::new(file))
    };
    let Ok(document) = document else {
        return unavailable("The published VM analysis could not be read.");
    };
    let id = artifact["artifact_id"].as_str().unwrap_or("");
    let analyzed = document
        .workspaces
        .iter()
        .flat_map(|workspace| &workspace.snapshots)
        .filter(|snapshot| snapshot.artifact_id == id)
        .map(|snapshot| snapshot.byte_count)
        .max()
        .map(|bytes| bytes.min(VM_ANALYZED_BYTES).min(byte_length));
    let Some(analyzed) = analyzed else {
        return unavailable("No VM analysis names this bytecode image.");
    };
    let table = vec![
        KindRow {
            id: "vm_instruction".into(),
            label: "VM instruction coverage".into(),
            group: "code",
        },
        KindRow {
            id: "vm_uncharacterized".into(),
            label: "uncharacterized bytecode".into(),
            group: "undecoded",
        },
        KindRow {
            id: "undecoded_tail".into(),
            label: "undecoded tail".into(),
            group: "undecoded",
        },
    ];
    let mut covered = vec![false; analyzed as usize];
    for attribution in document
        .workspaces
        .iter()
        .flat_map(|workspace| &workspace.coverage.attributions)
        .filter(|row| row.artifact_id == id)
    {
        let end = attribution
            .byte_offset
            .saturating_add(attribution.byte_size)
            .min(analyzed) as usize;
        if let Some(cells) = covered.get_mut((attribution.byte_offset.min(analyzed)) as usize..end)
        {
            cells.fill(true);
        }
    }
    let mut counts = KindCounts::new(table.len(), cell_count, byte_length, 2);
    let mut start = 0usize;
    let mut characterized = 0u64;
    while start < covered.len() {
        let value = covered[start];
        let end = covered[start..]
            .iter()
            .position(|flag| *flag != value)
            .map_or(covered.len(), |run| start + run);
        counts.add(start as u64, end as u64, if value { 0 } else { 1 });
        if value {
            characterized += (end - start) as u64;
        }
        start = end;
    }
    let mut notes = Vec::new();
    if analyzed < byte_length {
        notes.push(format!(
            "VM analysis attributes bytes only in the first {analyzed} bytes it retains; the rest is the undecoded tail."
        ));
    }
    let (cells, kinds) = counts.finish(table);
    Kinds {
        cells,
        table: kinds,
        facts: json!({"source":"vm_byte_coverage","complete":analyzed >= byte_length && characterized >= analyzed,
            "analyzed_bytes":analyzed,"characterized_bytes":characterized,"notes":notes}),
    }
}
