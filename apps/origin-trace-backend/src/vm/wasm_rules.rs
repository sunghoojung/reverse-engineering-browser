//! WebAssembly rule scanning: decodes a module's sections and operators,
//! records dispatch and bytecode-region observations, and ranks the best
//! function.
use super::{observation, rank, wasm_control, wasm_dispatch};
use crate::error::{Error, Result};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use wasmparser::{ElementItems, ElementKind, Operator, Parser, Payload, TypeRef};

pub(super) struct Instruction {
    pub(super) opcode: u8,
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) variable: Option<(bool, u32)>,
    pub(super) loop_depth: usize,
    pub(super) arm_count: Option<u32>,
    // Distinct Wasm label indexes for br_table, including the default. Null for
    // call_indirect. This clusters repeated arms; it is not a guest opcode count.
    pub(super) unique_targets: Option<u32>,
    pub(super) table_index: Option<u32>,
}
pub(super) fn wasm(bytes: &[u8]) -> Result<(Vec<Value>, Value)> {
    let bad = |e: wasmparser::BinaryReaderError| Error::bad(e.to_string());
    let mut sections = 0;
    let mut code_sections = 0;
    let mut data_ranges = Vec::new();
    let mut table_ranges = Vec::new();
    let mut imported = 0;
    let mut defined = 0;
    let mut functions = 0;
    let mut instructions_count = 0;
    let mut best = Vec::new();
    let mut best_rank = (0, 0);
    let mut best_dispatch = None;
    let mut inventory = wasm_dispatch::Inventory::default();
    // Active element-segment funcref initializers, keyed by table index. A missing
    // key means the fanout is unknown. Passive and declarative segments are omitted.
    let mut element_fanout: BTreeMap<u32, u32> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for payload in Parser::new(0).parse_all(bytes) {
        let payload = payload.map_err(bad)?;
        if let Some((id, _)) = payload.as_section() {
            sections += 1;
            if id != 0 && !seen.insert(id) {
                return Err(Error::bad(
                    "WebAssembly contains a duplicate structural section",
                ));
            }
        }
        match payload {
            Payload::Version { num, encoding, .. } => {
                if num != 1 || encoding != wasmparser::Encoding::Module {
                    return Err(Error::bad("Unsupported WebAssembly module"));
                }
            }
            Payload::ImportSection(reader) => {
                for import in reader {
                    if matches!(import.map_err(bad)?.ty, TypeRef::Func(_)) {
                        imported += 1;
                    }
                }
            }
            Payload::FunctionSection(reader) => {
                defined = reader.count();
                for entry in reader {
                    let _ = entry.map_err(bad)?;
                }
            }
            Payload::TableSection(reader) => table_ranges.push(reader.range()),
            Payload::ElementSection(reader) => {
                table_ranges.push(reader.range());
                for element in reader {
                    let element = element.map_err(bad)?;
                    let ElementKind::Active { table_index, .. } = element.kind else {
                        continue;
                    };
                    // MVP active segments omit the table index and mean table 0.
                    let slot = element_fanout.entry(table_index.unwrap_or(0)).or_insert(0);
                    match element.items {
                        ElementItems::Functions(functions) => {
                            for function in functions {
                                let _ = function.map_err(bad)?;
                                *slot = slot.saturating_add(1);
                            }
                        }
                        ElementItems::Expressions(_, expressions) => {
                            for expression in expressions {
                                let mut operators = expression.map_err(bad)?.get_operators_reader();
                                let mut funcref = false;
                                while !operators.eof() {
                                    if matches!(
                                        operators.read().map_err(bad)?,
                                        Operator::RefFunc { .. }
                                    ) {
                                        funcref = true;
                                    }
                                }
                                if funcref {
                                    *slot = slot.saturating_add(1);
                                }
                            }
                        }
                    }
                }
            }
            Payload::DataSection(reader) => data_ranges.push(reader.range()),
            Payload::CodeSectionStart { count, .. } => {
                code_sections += 1;
                if count != defined {
                    return Err(Error::bad("WebAssembly function and code counts disagree"));
                }
            }
            Payload::CodeSectionEntry(body) => {
                let range = body.range();
                let mut reader = body.get_operators_reader().map_err(bad)?;
                let mut decoded = Vec::new();
                let mut control = Vec::new();
                // Open loops, kept as a count: counting the control stack for
                // every instruction is quadratic in a deeply nested body.
                let mut loop_depth = 0usize;
                let mut ended = false;
                while !reader.eof() {
                    instructions_count += 1;
                    let start = reader.original_position();
                    let op = reader.read().map_err(bad)?;
                    let end = reader.original_position();
                    let opcode = bytes[start];
                    let variable = match &op {
                        Operator::LocalGet { local_index }
                        | Operator::LocalSet { local_index }
                        | Operator::LocalTee { local_index } => Some((false, *local_index)),
                        Operator::GlobalGet { global_index }
                        | Operator::GlobalSet { global_index } => Some((true, *global_index)),
                        _ => None,
                    };
                    let (arm_count, unique_targets, table_index) = match &op {
                        Operator::BrTable { targets } => {
                            let mut labels = BTreeSet::new();
                            labels.insert(targets.default());
                            for target in targets.targets() {
                                labels.insert(target.map_err(bad)?);
                            }
                            (
                                Some(targets.len()),
                                Some(u32::try_from(labels.len()).unwrap_or(u32::MAX)),
                                None,
                            )
                        }
                        Operator::CallIndirect { table_index, .. } => {
                            (None, None, Some(*table_index))
                        }
                        _ => (None, None, None),
                    };
                    decoded.push(Instruction {
                        opcode,
                        start,
                        end,
                        variable,
                        loop_depth,
                        arm_count,
                        unique_targets,
                        table_index,
                    });
                    match wasm_control::control(&op) {
                        wasm_control::Control::Open(block) => {
                            loop_depth += usize::from(block == wasm_control::BlockKind::Loop);
                            control.push(block);
                        }
                        wasm_control::Control::Arm(block) if control.last() != Some(&block) => {
                            return Err(Error::bad(if block == wasm_control::BlockKind::If {
                                "WebAssembly else without matching if"
                            } else {
                                "WebAssembly catch without matching try"
                            }));
                        }
                        wasm_control::Control::Close { delegate } => match control.pop() {
                            Some(block) if !delegate || block == wasm_control::BlockKind::Try => {
                                loop_depth -= usize::from(block == wasm_control::BlockKind::Loop);
                            }
                            Some(_) | None if delegate => {
                                return Err(Error::bad(
                                    "WebAssembly delegate without matching try",
                                ));
                            }
                            _ => {
                                ended = true;
                                if !reader.eof() {
                                    return Err(Error::bad(
                                        "WebAssembly function body has trailing instructions",
                                    ));
                                }
                            }
                        },
                        _ => (),
                    }
                }
                if !ended {
                    return Err(Error::bad("WebAssembly function body has an invalid end"));
                }
                let mut obs = Vec::new();
                if let Some(dispatch) = decoded
                    .iter()
                    .find(|i| [0x0e, 0x11].contains(&i.opcode) && i.loop_depth > 0)
                    && let Some(loop_op) = decoded
                        .iter()
                        .find(|i| i.opcode == 3 && i.start < dispatch.start)
                {
                    obs.push(observation(
                        "wasm.dispatch-loop",
                        loop_op.start,
                        dispatch.end,
                        "Decoded br_table or call_indirect dispatch occurs inside a loop.",
                    ));
                }
                let reads = decoded
                    .iter()
                    .filter(|i| [0x20, 0x23].contains(&i.opcode))
                    .filter_map(|i| i.variable)
                    .collect::<BTreeSet<_>>();
                let writes = decoded
                    .iter()
                    .filter(|i| [0x21, 0x22, 0x24].contains(&i.opcode))
                    .filter_map(|i| i.variable)
                    .collect::<BTreeSet<_>>();
                if let (Some(variable), Some(arithmetic)) = (
                    reads.intersection(&writes).next(),
                    decoded
                        .iter()
                        .find(|i| [0x6a, 0x6b, 0x7c, 0x7d].contains(&i.opcode)),
                ) {
                    let first = decoded
                        .iter()
                        .find(|i| [0x20, 0x23].contains(&i.opcode) && i.variable == Some(*variable))
                        .unwrap();
                    obs.push(observation(
                        "wasm.instruction-pointer",
                        first.start,
                        arithmetic.end,
                        "A decoded local or global is both read and written, with arithmetic elsewhere in this function. This is an IP-like pattern, not a data-flow or dispatch-binding proof.",
                    ));
                }
                for (id, detail, opcodes) in [
                    (
                        "wasm.linear-memory",
                        "A decoded load or store accesses linear memory.",
                        (0x28..0x3f).collect::<Vec<_>>(),
                    ),
                    (
                        "wasm.handler-table",
                        "A decoded call_indirect selects a function-table entry.",
                        vec![0x11],
                    ),
                    (
                        "wasm.bounded-exit",
                        "A decoded return or trap bounds a candidate path.",
                        vec![0, 0x0f],
                    ),
                ] {
                    if let Some(i) = decoded.iter().find(|i| opcodes.contains(&i.opcode)) {
                        obs.push(observation(id, i.start, i.end, detail));
                    }
                }
                for o in &mut obs {
                    o["coordinate"]["function_index"] = json!(imported + functions);
                    o["coordinate"]["function_body_offset"] = json!(range.start);
                    o["coordinate"]["function_body_size"] = json!(range.len());
                }
                let score = rank(&obs);
                let dispatch = inventory.function(
                    imported + functions,
                    &range,
                    &decoded,
                    score.0,
                    obs.iter()
                        .any(|o| o["rule_id"] == "wasm.instruction-pointer"),
                    &element_fanout,
                );
                if let Some((site_rank, start, end)) = dispatch {
                    if best_dispatch.is_none_or(|(previous, _)| site_rank > previous) {
                        if let Some(observation) = obs
                            .iter_mut()
                            .find(|o| o["rule_id"] == "wasm.dispatch-loop")
                        {
                            observation["coordinate"]["byte_offset"] = json!(start);
                            observation["coordinate"]["byte_size"] = json!(end - start);
                        }
                        best_dispatch = Some((site_rank, start));
                        best = obs;
                    }
                } else if best_dispatch.is_none() && score > best_rank {
                    best_rank = score;
                    best = obs;
                }
                functions += 1;
            }
            _ => (),
        }
    }
    if !table_ranges.is_empty() && !best.iter().any(|o| o["rule_id"] == "wasm.handler-table") {
        let start = table_ranges[0].start;
        best.push(observation(
            "wasm.handler-table",
            start,
            start + 1,
            "A table or element section is present without decoded indirect dispatch.",
        ));
    }
    if let Some(range) = data_ranges.first() {
        best.push(observation(
            "wasm.bytecode-region",
            range.start,
            range.end.min(range.start + 16),
            "A data section can supply candidate guest bytes.",
        ));
    }
    Ok((
        best,
        json!({"section_count":sections,"code_section_count":code_sections,"data_section_count":data_ranges.len(),"decoded_function_count":functions,"imported_function_count":imported,"decoded_instruction_count":instructions_count,"dispatch_inventory":inventory.value(best_dispatch.map(|(_, offset)| offset))}),
    ))
}
