//! A selected Wasm function's links: the names and target of its retained
//! module, the import, export and call rows decoded from its bytes, and the
//! callers and callees its native dispatch samples record.
use std::collections::HashMap;

use serde_json::Value;
use wasmparser::{ExternalKind, Operator, Parser, Payload, TypeRef};

use super::{
    Direction, PassFacts, Sink,
    classify::host_event,
    row::{ArtifactRef, artifact_row, event_row, operation, text_id, unsigned},
};
use crate::{event_window, vm_opcode};

pub(super) struct WasmModule {
    names: HashMap<u32, String>,
    imported: u32,
    pub(super) target: Option<u32>,
    pub(super) target_is_import: bool,
}

/// Names and target of a retained module. A malformed module is a coverage
/// note for the caller, never a panic.
pub(super) fn inspect_module(bytes: &[u8], byte_offset: Option<u32>) -> Option<WasmModule> {
    let mut names = HashMap::new();
    let mut imported = 0u32;
    let mut defined = 0u32;
    let mut target = None;
    let mut target_is_import = false;
    for payload in Parser::new(0).parse_all(bytes) {
        match payload.ok()? {
            Payload::ImportSection(reader) => {
                for entry in reader.into_iter_with_offsets() {
                    let (offset, import) = entry.ok()?;
                    if matches!(import.ty, TypeRef::Func(_)) {
                        names.insert(imported, format!("{}.{}", import.module, import.name));
                        if byte_offset == Some(offset as u32) {
                            target = Some(imported);
                            target_is_import = true;
                        }
                        imported += 1;
                    }
                }
            }
            Payload::ExportSection(reader) => {
                for entry in reader.into_iter_with_offsets() {
                    let (offset, export) = entry.ok()?;
                    if export.kind == ExternalKind::Func {
                        names
                            .entry(export.index)
                            .or_insert_with(|| export.name.to_owned());
                        if byte_offset == Some(offset as u32) {
                            target = Some(export.index);
                            target_is_import = export.index < imported;
                        }
                    }
                }
            }
            Payload::CodeSectionEntry(body) => {
                let index = imported.checked_add(defined)?;
                defined += 1;
                let range = body.range();
                if byte_offset.is_some_and(|offset| {
                    (offset as usize) >= range.start && (offset as usize) < range.end
                }) {
                    target = Some(index);
                }
            }
            _ => {}
        }
    }
    Some(WasmModule {
        names,
        imported,
        target,
        target_is_import,
    })
}

impl WasmModule {
    pub(super) fn function_name(&self, index: u32) -> String {
        self.names
            .get(&index)
            .cloned()
            .unwrap_or_else(|| format!("func {index}"))
    }
}

pub(super) fn classify_wasm(
    event: &mut Value,
    artifact: u64,
    target: u32,
    module: &WasmModule,
    facts: &mut PassFacts,
    sinks: &mut [Sink; 2],
    needle: &str,
) {
    if event["type"] == "gap" {
        if let Some(named) = event_window::named_gap(event)
            && named.0 == "vm"
            && named.1.contains("wasm")
            && facts.saw_gap_reasons.len() < 16
        {
            facts.saw_gap_reasons.insert(named.1.clone());
        }
        return;
    }
    let process = unsigned(&event["process_id"]);
    let sequence = unsigned(&event["sequence_number"]);
    let is_observation = matches!(
        event["type"].as_str(),
        Some("wasm_dispatch_observation" | "wasm_indirect_observation")
    );
    if is_observation && unsigned(&event["artifact_id"]) == artifact {
        facts.saw_samples = true;
        vm_opcode::annotate_wasm_observations(std::slice::from_mut(event));
        let observation = &event["wasm_observation"];
        if observation["status"] != "decoded" {
            return;
        }
        let function = observation["function_index"].as_u64().unwrap_or(u64::MAX);
        let direct = (observation["direct_caller"]["kind"] == "same-instance")
            .then(|| observation["direct_caller"]["function_index"].as_u64())
            .flatten();
        // Only a resolved entry names a callee of this instance. A null,
        // out-of-bounds, foreign or unresolved entry records index 0, which
        // is not function 0, so it is labeled by its resolution instead.
        let resolution = observation["resolution"].as_str();
        let callee = (resolution == Some("resolved"))
            .then(|| observation["callee_function_index"].as_u64())
            .flatten();
        let unresolved = resolution.filter(|value| *value != "resolved");
        let offset = observation["module_byte_offset"].as_u64().unwrap_or(0);
        let function_name = |index: u64| module.function_name(index as u32);
        if function == u64::from(target) {
            facts.link_parents.insert((process, sequence));
            if let Some(caller) = direct {
                let mut row = event_row(
                    "direct_caller",
                    function_name(caller),
                    format!("called this function · sample {sequence} · byte {offset}"),
                    event,
                );
                row.function = u32::try_from(caller).ok();
                sinks[0].push(&row, Direction::In, needle);
            }
            if let Some(callee) = callee {
                let mut row = event_row(
                    "indirect_call",
                    function_name(callee),
                    format!(
                        "call_indirect · slot {} · byte {offset}",
                        observation["slot"]
                    ),
                    event,
                );
                row.function = u32::try_from(callee).ok();
                sinks[1].push(&row, Direction::Out, needle);
            } else if let Some(resolution) = unresolved {
                let row = event_row(
                    "indirect_call",
                    format!("{resolution} callee"),
                    format!(
                        "call_indirect · slot {} · byte {offset} · no callee of this instance",
                        observation["slot"]
                    ),
                    event,
                );
                sinks[1].push(&row, Direction::Out, needle);
            }
            return;
        }
        if direct == Some(u64::from(target)) {
            let mut row = event_row(
                "direct_caller",
                function_name(function),
                format!("called by this function · sample {sequence}"),
                event,
            );
            row.function = u32::try_from(function).ok();
            sinks[1].push(&row, Direction::Out, needle);
            return;
        }
        if callee == Some(u64::from(target)) {
            let mut row = event_row(
                "indirect_call",
                function_name(function),
                format!(
                    "call_indirect · slot {} · byte {offset}",
                    observation["slot"]
                ),
                event,
            );
            row.function = u32::try_from(function).ok();
            sinks[0].push(&row, Direction::In, needle);
        }
        return;
    }
    if host_event(event)
        && facts
            .link_parents
            .contains(&(process, unsigned(&event["parent_event_id"])))
    {
        let name = operation(event);
        let detail = format!(
            "dispatch parent {} · {}",
            text_id(&event["parent_event_id"]),
            event["category"].as_str().unwrap_or("")
        );
        let row = event_row("host_link", name, detail, event);
        sinks[1].push(&row, Direction::Out, needle);
    }
}

/// Walks the retained module once more, for one page, and keeps nothing.
pub(super) fn emit_wasm_static(
    module: &WasmModule,
    bytes: &[u8],
    session: &str,
    artifact: &str,
    info: &ArtifactRef,
    sinks: &mut [Sink; 2],
    needle: &str,
) {
    let mut defined = 0u32;
    let target = module.target;
    for payload in Parser::new(0).parse_all(bytes) {
        let Ok(payload) = payload else { return };
        match payload {
            Payload::ImportSection(reader) if target.is_none() => {
                let mut index = 0u32;
                for entry in reader.into_iter_with_offsets().flatten() {
                    let (offset, import) = entry;
                    if matches!(import.ty, TypeRef::Func(_)) {
                        let name = format!("{}.{}", import.module, import.name);
                        let mut row = artifact_row(
                            "wasm_import",
                            name,
                            format!("import · func {index}"),
                            session,
                            artifact,
                            info,
                            Some(offset as u32),
                        );
                        row.function = Some(index);
                        sinks[1].push(&row, Direction::Out, needle);
                        index += 1;
                    }
                }
            }
            Payload::ExportSection(reader) => {
                for entry in reader.into_iter_with_offsets().flatten() {
                    let (offset, export) = entry;
                    if export.kind == ExternalKind::Func
                        && target.is_none_or(|target| export.index == target)
                    {
                        let mut row = artifact_row(
                            "wasm_export",
                            export.name.to_owned(),
                            format!("export · func {}", export.index),
                            session,
                            artifact,
                            info,
                            Some(offset as u32),
                        );
                        row.function = Some(export.index);
                        sinks[0].push(&row, Direction::In, needle);
                    }
                }
            }
            Payload::CodeSectionEntry(body) => {
                let Some(caller) = module.imported.checked_add(defined) else {
                    return;
                };
                defined += 1;
                let Some(target) = target else { continue };
                if caller != target && module.target_is_import && target >= module.imported {
                    continue;
                }
                let Ok(reader) = body.get_operators_reader() else {
                    continue;
                };
                for item in reader.into_iter_with_offsets() {
                    let Ok((operator, offset)) = item else { break };
                    let callee = match operator {
                        Operator::Call { function_index }
                        | Operator::ReturnCall { function_index } => function_index,
                        _ => continue,
                    };
                    if callee == target {
                        let mut row = artifact_row(
                            "wasm_call",
                            module.function_name(caller),
                            format!("calls this function · byte {offset}"),
                            session,
                            artifact,
                            info,
                            Some(offset as u32),
                        );
                        row.function = Some(caller);
                        sinks[0].push(&row, Direction::In, needle);
                    }
                    if caller == target {
                        let mut row = artifact_row(
                            "wasm_call",
                            module.function_name(callee),
                            format!("call · byte {offset}"),
                            session,
                            artifact,
                            info,
                            Some(offset as u32),
                        );
                        row.function = Some(callee);
                        sinks[1].push(&row, Direction::Out, needle);
                    }
                }
            }
            _ => {}
        }
    }
}
