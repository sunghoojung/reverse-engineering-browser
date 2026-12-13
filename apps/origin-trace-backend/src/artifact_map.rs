//! Whole-artifact map: one fixed-size entropy and kind summary per artifact.
//!
//! Memory is independent of artifact size. The file is read in 64 KiB chunks
//! and reduced to at most 128 by 128 cells of one byte each, so a 1 GiB module
//! costs the same as a 1 MiB one and no byte is left out to save memory. The
//! kind pass reuses facts the store already has: Wasm section framing and the
//! Inspect data rows, the existing JavaScript lexer, and the published VM byte
//! attributions. Nothing here executes the artifact or adds a format parser.
use crate::{
    error::{Code, Error, Result},
    evidence, validation,
};
use base64::Engine;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Read,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

mod kinds;

use kinds::{script_kinds, unclassified, vm_kinds, wasm_kinds};

pub const VERSION: u32 = 1;
const MAX_SIDE: u64 = 128;
/// A window shorter than the 256 possible byte values cannot reach 8 bits per
/// byte: Shannon entropy over W bytes is at most log2(W), so a 4-byte window
/// tops out at 2 bits and a color scale reading 0 to 8 would mean nothing. A
/// short artifact gets a smaller grid rather than smaller windows.
pub const MIN_WINDOW_BYTES: u64 = 256;
/// Entropy cells are stored as whole 1/30ths of a bit, so 7.0 is an exact
/// level and the threshold test below matches what the legend states.
const UNITS_PER_BIT: f64 = 30.0;
const HIGH_ENTROPY_BITS: u8 = 7;
const HIGH_UNITS: u8 = HIGH_ENTROPY_BITS * 30;
const READ_BUFFER_BYTES: usize = 64 * 1024;
const MAX_HIGHEST_RANGES: usize = 8;
/// Set on a kind cell when the window holds more than one kind.
const MIXED_FLAG: u8 = 0x80;

/// The map has no deadline: a large artifact takes as long as its one read
/// does, and the request that started it stops it by going away.
fn check(cancelled: &AtomicBool) -> Result<()> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(
            Error::new(499, "Artifact map request was cancelled").with_code(Code::Cancelled)
        );
    }
    Ok(())
}

/// Largest power-of-two side whose windows stay at or above the minimum, so
/// the grid always fills and never shows unexplained empty cells.
fn grid(byte_length: u64) -> (u64, u64) {
    if byte_length == 0 {
        return (0, 0);
    }
    let mut side = MAX_SIDE;
    while side > 1 && byte_length / (side * side) < MIN_WINDOW_BYTES {
        side /= 2;
    }
    (side, side * side)
}

/// The first byte of cell `index`. Cells differ in size by at most one byte.
fn boundary(index: u64, cells: u64, byte_length: u64) -> u64 {
    ((u128::from(index) * u128::from(byte_length)) / u128::from(cells)) as u64
}

fn open_blob(root: &Path, artifact: &Value) -> Result<(File, u64)> {
    let root = root.canonicalize()?;
    let path = root
        .join(
            artifact["content_path"]
                .as_str()
                .ok_or_else(|| Error::new(500, "Malformed artifact content path"))?,
        )
        .canonicalize()?;
    if !path.starts_with(&root) {
        return Err(Error::new(
            500,
            "Artifact content path escapes the artifact store",
        ));
    }
    let file = evidence::regular_file(&path)?;
    let expected = artifact["byte_size"]
        .as_u64()
        .ok_or_else(|| Error::new(500, "Artifact content byte size is invalid"))?;
    if file.metadata()?.len() != expected {
        return Err(Error::new(500, "Artifact content byte size is invalid"));
    }
    Ok((file, expected))
}

/// Shannon entropy of a histogram, in bits per byte.
fn shannon(counts: &[u64; 256], total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    let length = total as f64;
    counts
        .iter()
        .filter(|count| **count > 0)
        .map(|count| {
            let probability = *count as f64 / length;
            -probability * probability.log2()
        })
        .sum()
}

struct Entropy {
    cells: Vec<u8>,
    mean_bits: f64,
    max_bits: f64,
}

/// Streams the whole blob once, hashing as it goes, so integrity is proven by
/// the same read that produced the map.
fn entropy_pass(
    file: &mut File,
    artifact: &Value,
    byte_length: u64,
    cell_count: u64,
    cancelled: &AtomicBool,
) -> Result<Entropy> {
    let mut cells = vec![0u8; cell_count as usize];
    let mut buffer = [0u8; READ_BUFFER_BYTES];
    let mut hash = Sha256::new();
    let mut counts = [0u64; 256];
    let mut position = 0u64;
    let mut cell = 0u64;
    let mut cell_end = if cell_count == 0 {
        0
    } else {
        boundary(1, cell_count, byte_length)
    };
    let mut sum_bits = 0.0f64;
    let mut max_bits = 0.0f64;
    loop {
        check(cancelled)?;
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
        let mut chunk = &buffer[..read];
        while !chunk.is_empty() {
            if position + chunk.len() as u64 > byte_length {
                return Err(Error::new(500, "Artifact changed while it was being read"));
            }
            let take = chunk.len().min((cell_end - position) as usize);
            for byte in &chunk[..take] {
                counts[*byte as usize] += 1;
            }
            position += take as u64;
            chunk = &chunk[take..];
            if position == cell_end && cell < cell_count {
                let start = boundary(cell, cell_count, byte_length);
                let window = cell_end - start;
                let bits = shannon(&counts, window);
                sum_bits += bits * window as f64;
                max_bits = max_bits.max(bits);
                cells[cell as usize] = (bits * UNITS_PER_BIT).floor().min(240.0) as u8;
                counts = [0; 256];
                cell += 1;
                if cell < cell_count {
                    cell_end = boundary(cell + 1, cell_count, byte_length);
                }
            }
        }
    }
    if position != byte_length
        || file.metadata()?.len() != byte_length
        || hex::encode(hash.finalize()) != artifact["sha256"].as_str().unwrap_or("")
    {
        return Err(Error::new(500, "Artifact content integrity is invalid"));
    }
    let mean_bits = if byte_length == 0 {
        0.0
    } else {
        sum_bits / byte_length as f64
    };
    Ok(Entropy {
        cells,
        mean_bits,
        max_bits,
    })
}

struct Kinds {
    cells: Vec<u8>,
    table: Vec<Value>,
    facts: Value,
}

struct Range {
    start_cell: u64,
    end_cell: u64,
    peak: u8,
    high: bool,
}

/// Highest-entropy ranges: adjacent high windows merged. An artifact with none
/// lists its highest single windows instead.
fn highest_ranges(cells: &[u8]) -> Vec<Range> {
    let mut ranges: Vec<Range> = Vec::new();
    let mut index = 0usize;
    while index < cells.len() {
        if cells[index] < HIGH_UNITS {
            index += 1;
            continue;
        }
        let start = index;
        let mut peak = 0;
        while index < cells.len() && cells[index] >= HIGH_UNITS {
            peak = peak.max(cells[index]);
            index += 1;
        }
        insert_ranked(
            &mut ranges,
            Range {
                start_cell: start as u64,
                end_cell: index as u64,
                peak,
                high: true,
            },
        );
    }
    if ranges.is_empty() {
        // Nothing crossed the threshold; list the highest windows instead so
        // the summary still points somewhere. Filling alongside high ranges
        // would only add low-entropy noise.
        let mut order: Vec<usize> = (0..cells.len()).collect();
        order.sort_unstable_by_key(|index| std::cmp::Reverse(cells[*index]));
        for index in order.into_iter().take(MAX_HIGHEST_RANGES) {
            ranges.push(Range {
                start_cell: index as u64,
                end_cell: index as u64 + 1,
                peak: cells[index],
                high: false,
            });
        }
    }
    ranges
}

fn insert_ranked(ranges: &mut Vec<Range>, range: Range) {
    let span = |value: &Range| value.end_cell - value.start_cell;
    let position = ranges
        .iter()
        .position(|other| (range.peak, span(&range)) > (other.peak, span(other)))
        .unwrap_or(ranges.len());
    if position < MAX_HIGHEST_RANGES {
        ranges.insert(position, range);
        ranges.truncate(MAX_HIGHEST_RANGES);
    }
}

fn round(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

/// Builds the versioned map document for one validated artifact record.
///
/// Refuses the kinds Sources refuses, so a request body or Canvas image keeps
/// its existing boundary even for an entropy-only summary.
pub fn build(root: &Path, artifact: &Value, cancelled: &AtomicBool) -> Result<Value> {
    let kind = artifact["kind"].as_str().unwrap_or("");
    if matches!(kind, "request_body" | "canvas_data_url") {
        return Err(Error::bad(
            "Request bodies and Canvas images are not mapped in Sources",
        ));
    }
    let (mut file, byte_length) = open_blob(root, artifact)?;
    let (side, cell_count) = grid(byte_length);
    let entropy = entropy_pass(&mut file, artifact, byte_length, cell_count, cancelled)?;
    let kinds = match kind {
        _ if cell_count == 0 => unclassified(0, 0, "This artifact has no bytes."),
        "wasm" => wasm_kinds(
            root,
            artifact,
            &mut file,
            byte_length,
            cell_count,
            cancelled,
        )?,
        "javascript" => script_kinds(root, artifact, byte_length, cell_count, cancelled)?,
        "bytecode_buffer" => vm_kinds(root, artifact, byte_length, cell_count),
        _ => unclassified(
            byte_length,
            cell_count,
            "The store records no byte-level facts for this artifact kind.",
        ),
    };
    let high_windows = entropy
        .cells
        .iter()
        .filter(|cell| **cell >= HIGH_UNITS)
        .count();
    let high_bytes = entropy
        .cells
        .iter()
        .enumerate()
        .filter(|(_, cell)| **cell >= HIGH_UNITS)
        .map(|(index, _)| {
            boundary(index as u64 + 1, cell_count, byte_length)
                - boundary(index as u64, cell_count, byte_length)
        })
        .sum::<u64>();
    let ranges = highest_ranges(&entropy.cells)
        .iter()
        .map(|range| {
            json!({
                "start": boundary(range.start_cell, cell_count, byte_length),
                "end": boundary(range.end_cell, cell_count, byte_length),
                "peak_bits": round(f64::from(range.peak) / UNITS_PER_BIT),
                "high": range.high,
            })
        })
        .collect::<Vec<_>>();
    let encoded = base64::engine::general_purpose::STANDARD;
    Ok(json!({
        "version": VERSION,
        "schema": "artifact-map-v1",
        "artifact_id": artifact["artifact_id"],
        "session_id": artifact["session_id"],
        "sha256": artifact["sha256"],
        "artifact_kind": kind,
        "byte_length": byte_length,
        "integrity": "verified",
        "grid": {
            "order": "hilbert",
            "side": side,
            "cell_count": cell_count,
            "window_bytes": byte_length.checked_div(cell_count).unwrap_or(0),
            "min_window_bytes": MIN_WINDOW_BYTES,
            "below_min_window": byte_length > 0 && byte_length < MIN_WINDOW_BYTES,
        },
        "entropy": {
            "encoding": "base64",
            "units_per_bit": UNITS_PER_BIT as u64,
            "cells": encoded.encode(&entropy.cells),
            "mean_bits": round(entropy.mean_bits),
            "max_bits": round(entropy.max_bits),
        },
        "high_entropy": {
            "threshold_bits": f64::from(HIGH_ENTROPY_BITS),
            "threshold_units": HIGH_UNITS,
            "windows": high_windows,
            "bytes": high_bytes,
        },
        "kind_map": {
            "encoding": "base64",
            "mixed_flag": MIXED_FLAG,
            "cells": encoded.encode(&kinds.cells),
            "kinds": kinds.table,
        },
        "facts": kinds.facts,
        "highest_ranges": ranges,
    }))
}

/// Native helper entry point: resolves the artifact record, then builds.
pub fn load(root: &Path, id: &str) -> Result<Value> {
    validation::canonical(&json!(id), 64, true, "Artifact ID")?;
    let artifact = evidence::find_artifact(root, id)?;
    build(root, &artifact, &AtomicBool::new(false))
}

#[cfg(test)]
mod tests;
