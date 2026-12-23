//! Seed resolution: the instruction operand or local a request names, found
//! in the simulation, or the error that says why it cannot be.
use super::{Seed, SeedInfo, texts::opens_handler};
use crate::{
    count_text::plural,
    error::{Error, Result},
    wasm_def_use::{EdgeKind, NONE, NodeKind, Simulation},
    wasm_value_slice::Roots,
};

fn stopped_before(stopped: u32, offset: u32, omissions: &[String]) -> Error {
    Error::bad(format!(
        "Value flow stopped at byte 0x{stopped:x}, at or before the seed at byte 0x{offset:x}: {}",
        omissions.join(" ")
    ))
}

pub(super) fn resolve_seed(
    sim: &Simulation,
    body: &wasmparser::FunctionBody<'_>,
    function: u32,
    seed: Seed,
) -> Result<(Roots, SeedInfo)> {
    let range = body.range();
    match seed {
        Seed::Instruction { offset, operand } => {
            let Some(instruction) = sim.instruction_at(offset) else {
                // Past the last simulated instruction, or no instruction was
                // simulated at all: the stop, not the offset, is the answer.
                let simulated_to = sim.instructions.last().copied();
                if let Some(stopped) = sim.stopped_at
                    && (offset as usize) < range.end
                    && (offset >= stopped || simulated_to.is_none_or(|last| offset > last))
                {
                    return Err(stopped_before(stopped, offset, &sim.omissions));
                }
                return Err(Error::new(
                    404,
                    format!(
                        "No instruction of WASM function {function} starts at byte 0x{offset:x}"
                    ),
                ));
            };
            if let Some(stopped) = sim.stopped_at
                && offset >= stopped
            {
                return Err(stopped_before(stopped, offset, &sim.omissions));
            }
            if !sim.instruction_live[instruction as usize] {
                return Err(Error::bad(format!(
                    "The instruction at byte 0x{offset:x} is unreachable in declared control flow, so no value flows through it"
                )));
            }
            let inputs = sim.inputs(instruction).to_vec();
            let node = sim.instruction_nodes[instruction as usize];
            let roots = match operand {
                Some(position) => {
                    let Some(value) = inputs.get(position as usize).copied() else {
                        return Err(Error::bad(format!(
                            "The instruction at byte 0x{offset:x} has {}; operand {position} does not exist",
                            plural(inputs.len(), "operand", "operands")
                        )));
                    };
                    let operand_edge = (node != NONE)
                        .then(|| {
                            sim.adjacency.inputs(node).iter().copied().find(|edge| {
                                let edge = sim.edges[*edge as usize];
                                u32::from(edge.operand) == position
                                    && edge.kind != EdgeKind::Merge
                                    && edge.from == value.node
                                    && u32::from(edge.result) == value.result
                            })
                        })
                        .flatten();
                    Roots {
                        nodes: if node == NONE { Vec::new() } else { vec![node] },
                        values: vec![value],
                        operand_edge,
                    }
                }
                None => {
                    if node == NONE && inputs.is_empty() {
                        // A try_table's catch values are made at its end; a
                        // stop inside its body never reached them.
                        if let Some(stopped) = sim.stopped_at
                            && opens_handler(body, instruction)?
                        {
                            return Err(Error::bad(format!(
                                "Value flow stopped at byte 0x{stopped:x}, inside the handler at byte 0x{offset:x}, before its catch values were made: {}",
                                sim.omissions.join(" ")
                            )));
                        }
                        return Err(Error::bad(format!(
                            "The instruction at byte 0x{offset:x} neither produces nor consumes a value"
                        )));
                    }
                    if node != NONE {
                        // A try_table makes one exception node per catch
                        // clause; the whole instruction seeds every one.
                        let mut nodes = vec![node];
                        if sim.nodes[node as usize].kind == NodeKind::ExceptionValue {
                            nodes.extend((0..sim.nodes.len() as u32).filter(|other| {
                                *other != node
                                    && sim.nodes[*other as usize].kind == NodeKind::ExceptionValue
                                    && sim.nodes[*other as usize].instruction == instruction
                            }));
                        }
                        Roots {
                            nodes,
                            values: Vec::new(),
                            operand_edge: None,
                        }
                    } else {
                        // A block end or a branch has no node of its own: its
                        // operands' producers are the roots.
                        Roots {
                            nodes: Vec::new(),
                            values: inputs.clone(),
                            operand_edge: None,
                        }
                    }
                }
            };
            Ok((
                roots,
                SeedInfo {
                    offset: Some(offset),
                    operand,
                    local: None,
                    operand_count: Some(inputs.len()),
                    note: None,
                },
            ))
        }
        Seed::Local(local) => {
            if local >= sim.locals {
                return Err(Error::bad(format!(
                    "WASM function {function} has {}; local {local} does not exist",
                    plural(sim.locals, "local", "locals")
                )));
            }
            let defs: Vec<u32> = sim
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, node)| {
                    node.index == local
                        && matches!(
                            node.kind,
                            NodeKind::Param
                                | NodeKind::LocalInit
                                | NodeKind::LocalSet
                                | NodeKind::LocalTee
                                | NodeKind::Phi
                        )
                })
                .map(|(position, _)| position as u32)
                .collect();
            let note = defs.is_empty().then(|| match sim.stopped_at {
                Some(stopped) if sim.instructions.is_empty() => format!(
                    "Simulation stopped at byte 0x{stopped:x} before any instruction, so local {local} was not traced."
                ),
                Some(stopped) => format!(
                    "Local {local} is not read or written before simulation stopped at byte 0x{stopped:x}."
                ),
                None => format!("Local {local} is never read or written in this function."),
            });
            Ok((
                Roots {
                    nodes: defs,
                    values: Vec::new(),
                    operand_edge: None,
                },
                SeedInfo {
                    offset: None,
                    operand: None,
                    local: Some(local),
                    operand_count: None,
                    note,
                },
            ))
        }
    }
}
