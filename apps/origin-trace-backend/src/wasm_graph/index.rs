//! The function index: each defined function's body range, type, export
//! and name-section names, read without decoding any instruction.
use super::{Artifact, MAX_NAME_BYTES, artifact, bad};
use crate::{
    error::{Error, Result, check_cancelled},
    list_page::ListPage,
    wasm_annotations::Names,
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

/// A module's functions as the index document lists them.
pub(crate) struct Functions {
    artifact: Artifact,
    pub(crate) imported: u32,
    types: Vec<u32>,
    rows: Vec<Row>,
    names: Vec<(u32, String)>,
    exports: Vec<(u32, String)>,
    omissions: Vec<String>,
}
impl Functions {
    pub(crate) fn sha256(&self) -> Option<&str> {
        self.artifact.sha256.as_str()
    }
    pub(crate) fn defined(&self) -> usize {
        self.rows.len()
    }
    /// The whole index space, imports included.
    pub(crate) fn total(&self) -> u64 {
        u64::from(self.imported) + self.types.len() as u64
    }
    /// The byte range of a defined function's body.
    pub(crate) fn range(&self, function: u32) -> Option<(usize, usize)> {
        let row = self
            .rows
            .get(function.checked_sub(self.imported)? as usize)?;
        Some((row.start, row.end))
    }
    /// The defined function whose body holds module byte `byte`.
    pub(crate) fn at(&self, byte: usize) -> Option<u32> {
        let position = self
            .rows
            .partition_point(|row| row.start <= byte)
            .checked_sub(1)?;
        (byte < self.rows[position].end).then(|| self.imported + position as u32)
    }
    /// The module's own names: the name section's, else an export's.
    pub(crate) fn module_names(&self) -> std::collections::HashMap<u32, &str> {
        self.exports
            .iter()
            .chain(&self.names)
            .map(|(index, name)| (*index, name.as_str()))
            .collect()
    }
}

/// The function list with the researcher names of this module's functions as
/// an `analyst_names` member beside the name-section `names`. A page lists its
/// functions with their names; the names of imported functions, which have no
/// row here, come with the first page.
pub(crate) fn function_index_named(
    root: &Path,
    id: &str,
    analyst: Option<&Names>,
    page: Option<ListPage>,
    cancelled: &AtomicBool,
) -> Result<String> {
    let functions = functions(root, id, cancelled)?;
    let total = functions.total();
    let Functions {
        artifact,
        imported,
        types,
        rows,
        names,
        exports,
        omissions,
    } = functions;
    let shown = page.map_or(0..rows.len(), |page| page.range(rows.len()));
    let mut out = String::with_capacity(shown.len() * 24 + 1024);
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
    for (position, row) in rows.iter().enumerate().take(shown.end).skip(shown.start) {
        if position > shown.start {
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
    let on_page = |index: u32| {
        let position = (index as usize).checked_sub(imported as usize);
        // A name past the last function belongs to no row; the last page has it.
        page.is_none()
            || position.map_or(shown.start == 0, |position| {
                shown.contains(&position) || (position >= rows.len() && shown.end == rows.len())
            })
    };
    for (position, (index, text)) in merged.iter().enumerate() {
        // Later entries are the name section's for the same index.
        if last == Some(*index) || !on_page(*index) {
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
    out.push(']');
    if let Some(page) = page {
        let _ = write!(
            out,
            ",\"page\":{}",
            page.describe(&[("functions", rows.len())])
        );
    }
    let _ = write!(
        out,
        ",\"omissions\":{},\"limits\":{{\"max_name_bytes\":{MAX_NAME_BYTES}}},\"notice\":\"Static function list. Graphs are computed one function at a time.\"}}",
        serde_json::to_string(&omissions).expect("JSON strings"),
    );
    Ok(match (analyst, artifact.sha256.as_str()) {
        (Some(names), Some(sha)) => wasm_names::append_members(
            out,
            &[("analyst_names", names.module_member(sha, total, &[]))],
        ),
        _ => out,
    })
}

/// Lists the functions of one module without decoding an instruction.
pub(crate) fn functions(root: &Path, id: &str, cancelled: &AtomicBool) -> Result<Functions> {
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
    Ok(Functions {
        artifact,
        imported,
        types,
        rows,
        names,
        exports,
        omissions,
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
