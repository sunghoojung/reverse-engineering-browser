//! The function index: each defined function's body range, type, export
//! and name-section names, read without decoding any instruction.
use super::{MAX_NAME_BYTES, artifact, bad};
use crate::{
    error::{Error, Result, check_cancelled},
    wasm_names,
};
use std::{fmt::Write as _, path::Path, sync::atomic::AtomicBool};
use wasmparser::{ExternalKind, KnownCustom, Name, Parser, Payload};

/// A body's byte range and its declared type, retained per function only for
/// the index document, never decoded into instructions.
struct Row {
    start: usize,
    end: usize,
    ty: u32,
}

/// The function list with the researcher names of this module's functions as
/// an `analyst_names` member beside the name-section `names`.
pub(crate) fn function_index_named(
    root: &Path,
    id: &str,
    analyst: Option<&wasm_names::Names>,
    cancelled: &AtomicBool,
) -> Result<String> {
    let artifact = artifact(root, id)?;
    let mut imported = 0u32;
    let mut types = Vec::new();
    let mut rows: Vec<Row> = Vec::new();
    let mut names: Vec<(u32, String)> = Vec::new();
    let mut exports: Vec<(u32, String)> = Vec::new();
    let mut omissions: Vec<String> = Vec::new();
    let mut ended = false;
    for payload in Parser::new(0).parse_all(&artifact.bytes) {
        check_cancelled(cancelled, "WASM function index")?;
        let payload = payload.map_err(bad)?;
        match payload {
            Payload::Version { num: 1, .. } | Payload::Version { .. } => {}
            Payload::ImportSection(reader) => {
                for import in reader.into_iter() {
                    if matches!(import.map_err(bad)?.ty, wasmparser::TypeRef::Func(_)) {
                        imported += 1;
                    }
                }
            }
            Payload::FunctionSection(reader) => {
                for ty in reader {
                    types.push(ty.map_err(bad)?);
                }
            }
            Payload::ExportSection(reader) => {
                for export in reader {
                    let export = export.map_err(bad)?;
                    if export.kind == ExternalKind::Func {
                        exports.push((export.index, bounded_name(export.name)));
                    }
                }
            }
            Payload::CodeSectionEntry(body) => {
                let range = body.range();
                let ty = types
                    .get(rows.len())
                    .copied()
                    .ok_or_else(|| Error::protocol("WASM function declaration is unavailable"))?;
                rows.push(Row {
                    start: range.start,
                    end: range.end,
                    ty,
                });
            }
            Payload::CustomSection(reader) => {
                if let KnownCustom::Name(section) = reader.as_known() {
                    for subsection in section {
                        // A name section is advisory; a malformed one never
                        // fails an index built from the code section.
                        if let Ok(Name::Function(map)) = subsection {
                            for naming in map.into_iter().flatten() {
                                names.push((naming.index, bounded_name(naming.name)));
                            }
                        }
                    }
                }
            }
            Payload::End(_) => ended = true,
            _ => {}
        }
    }
    if !ended {
        omissions.push("Module traversal stopped before its end.".into());
    }
    if rows.is_empty() {
        omissions.push("This module declares no function bodies.".into());
    }
    let mut out = String::with_capacity(rows.len() * 24 + 1024);
    out.push_str("{\"schema\":\"wasm-function-index-v1\",\"artifact_id\":");
    out.push_str(&serde_json::to_string(&artifact.artifact_id).expect("JSON value"));
    out.push_str(",\"sha256\":");
    out.push_str(&serde_json::to_string(&artifact.sha256).expect("JSON value"));
    let _ = write!(
        out,
        ",\"byte_size\":{},\"status\":\"{}\",\"imported_functions\":{imported},\"defined_functions\":{},\"listed_functions\":{},\"function_fields\":[\"index\",\"byte_offset\",\"byte_end\",\"type_index\"],\"functions\":[",
        artifact.bytes.len(),
        if omissions.is_empty() {
            "decoded"
        } else {
            "partial"
        },
        types.len(),
        rows.len()
    );
    let mut first = true;
    for (position, row) in rows.iter().enumerate() {
        if !std::mem::take(&mut first) {
            out.push(',');
        }
        let _ = write!(
            out,
            "[{},{},{},{}]",
            imported as u64 + position as u64,
            row.start,
            row.end,
            row.ty
        );
    }
    out.push_str("],\"names\":[");
    // The name section wins over an export, which wins over nothing, so one
    // line per function and a name can never move a row.
    let mut merged: Vec<(u32, &str)> = exports.iter().map(|(i, n)| (*i, n.as_str())).collect();
    merged.extend(names.iter().map(|(i, n)| (*i, n.as_str())));
    merged.sort_by_key(|(index, _)| *index);
    let mut last = None;
    let mut wrote = 0usize;
    for (position, (index, text)) in merged.iter().enumerate() {
        // Later entries are the name section's for the same index.
        if last == Some(*index) {
            continue;
        }
        let next_same = merged.get(position + 1).is_some_and(|(i, _)| i == index);
        let chosen = if next_same {
            merged[position + 1].1
        } else {
            *text
        };
        if wrote > 0 {
            out.push(',');
        }
        wrote += 1;
        let _ = write!(
            out,
            "[{index},{}]",
            serde_json::to_string(chosen).expect("JSON string")
        );
        last = Some(*index);
    }
    let _ = write!(
        out,
        "],\"omissions\":{},\"limits\":{{\"max_name_bytes\":{MAX_NAME_BYTES}}},\"notice\":\"Static function list. Graphs are computed one function at a time.\"}}",
        serde_json::to_string(&omissions).expect("JSON strings"),
    );
    Ok(match (analyst, artifact.sha256.as_str()) {
        (Some(names), Some(sha)) => wasm_names::append_members(
            out,
            &[(
                "analyst_names",
                names.module_member(sha, u64::from(imported) + types.len() as u64),
            )],
        ),
        _ => out,
    })
}

/// A name stays one inert line of bounded text, whatever the module supplied.
pub(crate) fn bounded_name(name: &str) -> String {
    let mut text = String::new();
    for character in name.chars().flat_map(char::escape_debug) {
        if text.len() + character.len_utf8() > MAX_NAME_BYTES {
            text.push_str("...");
            break;
        }
        text.push(character);
    }
    text
}
