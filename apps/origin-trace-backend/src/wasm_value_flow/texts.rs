//! Instruction text: each page node's instruction decoded from its own byte
//! offset, and the bounded expression and synthetic text of every node kind.
use super::{EXPRESSION_DEPTH, MAX_EXPRESSION_BYTES, MAX_LISTED_CLAUSES, MAX_TEXT_BYTES, Texts};
use crate::{
    error::Result,
    wasm,
    wasm_def_use::{self, EdgeKind, NONE, NodeKind, Simulation},
    wasm_graph,
};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write as _,
};
use wasmparser::Operator;

/// Instruction text for the requested instruction indices, each decoded from
/// its own byte offset in the original module, so a page costs its own rows
/// and not the body before them, and no text is retained for nodes outside
/// the page.
pub(super) fn instruction_text(
    bytes: &[u8],
    body: &wasmparser::FunctionBody<'_>,
    sim: &Simulation,
    wanted: &HashSet<u32>,
) -> Result<HashMap<u32, String>> {
    let mut texts = HashMap::with_capacity(wanted.len());
    let end = body.range().end;
    for index in wanted {
        let Some(offset) = sim.instructions.get(*index as usize) else {
            continue;
        };
        let offset = *offset as usize;
        let Some(window) = bytes.get(offset..end) else {
            continue;
        };
        let mut reader =
            wasmparser::OperatorsReader::new(wasmparser::BinaryReader::new(window, offset));
        let op = reader.read().map_err(wasm_def_use::bad)?;
        texts.insert(*index, operator_text(&op));
    }
    Ok(texts)
}

/// Whether the instruction at `index` opens a `try_table` or a `try`, whose
/// catch values exist only once the simulation reaches its handlers.
pub(super) fn opens_handler(body: &wasmparser::FunctionBody<'_>, index: u32) -> Result<bool> {
    let mut reader = body.get_operators_reader().map_err(wasm_def_use::bad)?;
    for _ in 0..index {
        reader.read().map_err(wasm_def_use::bad)?;
    }
    Ok(matches!(
        reader.read().map_err(wasm_def_use::bad)?,
        Operator::TryTable { .. } | Operator::Try { .. }
    ))
}

/// One instruction as `mnemonic operands`, the same spelling as graph rows.
/// Exception handlers name their clauses instead of a parser dump.
fn operator_text(op: &Operator<'_>) -> String {
    let mut text = wasm::mnemonic(op);
    let operands = match op {
        Operator::TryTable { try_table } => {
            let mut listed = try_table
                .catches
                .iter()
                .take(MAX_LISTED_CLAUSES)
                .map(|catch| match catch {
                    wasmparser::Catch::One { tag, label } => format!("(catch {tag} {label})"),
                    wasmparser::Catch::OneRef { tag, label } => {
                        format!("(catch_ref {tag} {label})")
                    }
                    wasmparser::Catch::All { label } => format!("(catch_all {label})"),
                    wasmparser::Catch::AllRef { label } => format!("(catch_all_ref {label})"),
                })
                .collect::<Vec<_>>()
                .join(" ");
            if try_table.catches.len() > MAX_LISTED_CLAUSES {
                let _ = write!(listed, " ... {} clauses", try_table.catches.len());
            }
            listed
        }
        Operator::Try { .. } => String::new(),
        Operator::Catch { tag_index } => tag_index.to_string(),
        _ => wasm_graph::operands(op),
    };
    if !operands.is_empty() {
        text.push(' ');
        text.push_str(&operands);
    }
    text
}

/// Like `expression`, a node's text is capped so no single node can fill a
/// page by itself.
pub(super) fn capped(mut text: String) -> String {
    if text.len() > MAX_TEXT_BYTES {
        let mut cut = MAX_TEXT_BYTES;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str("...");
    }
    text
}

impl Texts<'_> {
    fn instruction(&self, index: u32) -> Option<&String> {
        self.instructions.and_then(|texts| texts.get(&index))
    }
}

impl Texts<'_> {
    fn synthetic(&self, node: u32) -> String {
        let n = &self.sim.nodes[node as usize];
        match n.kind {
            NodeKind::Param => format!("param {}", n.index),
            NodeKind::LocalInit => format!("local {} (zero at entry)", n.index),
            NodeKind::Phi if n.index != NONE => format!("join of local {}", n.index),
            NodeKind::Phi => format!("join of result {}", n.aux),
            NodeKind::ExceptionValue => "exception values".to_owned(),
            NodeKind::Unknown => "unknown (no operand was on the stack)".to_owned(),
            NodeKind::Return => "return".to_owned(),
            NodeKind::MemoryCell => {
                let cell = &self.sim.cells[n.index as usize];
                let base = if cell.base == wasm_def_use::ABSOLUTE {
                    format!("0x{:x}", cell.displacement)
                } else if cell.displacement == 0 {
                    format!(
                        "base@0x{:x}",
                        self.sim.nodes[cell.base.node as usize].offset
                    )
                } else {
                    format!(
                        "base@0x{:x}+0x{:x}",
                        self.sim.nodes[cell.base.node as usize].offset, cell.displacement
                    )
                };
                format!(
                    "memory cell {base} offset={} width={}",
                    cell.offset, cell.width
                )
            }
            _ => String::new(),
        }
    }

    pub(super) fn text(&self, node: u32) -> String {
        let n = &self.sim.nodes[node as usize];
        if n.kind == NodeKind::Return
            && n.instruction != NONE
            && let Some(text) = self.instruction(n.instruction)
            && text != "end"
        {
            return text.clone();
        }
        match n.kind {
            NodeKind::Param
            | NodeKind::LocalInit
            | NodeKind::Phi
            | NodeKind::Unknown
            | NodeKind::Return
            | NodeKind::MemoryCell => self.synthetic(node),
            NodeKind::ExceptionValue => {
                let tag = if n.index == NONE {
                    "any tag".to_owned()
                } else {
                    format!("tag {}", n.index)
                };
                match self.instruction(n.instruction) {
                    Some(handler) => format!("exception values of {tag} at {handler}"),
                    None => format!("exception values of {tag}"),
                }
            }
            _ => self
                .instruction(n.instruction)
                .cloned()
                .unwrap_or_else(|| self.synthetic(node)),
        }
    }

    /// A bounded nested rendering of the value a node produces.
    fn expression(&self, node: u32, result: u32, depth: u32, out: &mut String) {
        if out.len() > MAX_EXPRESSION_BYTES {
            return;
        }
        let n = &self.sim.nodes[node as usize];
        match n.kind {
            NodeKind::Param => {
                let _ = write!(out, "param {}", n.index);
            }
            NodeKind::LocalInit => {
                let _ = write!(out, "0 /* local {} */", n.index);
            }
            NodeKind::Phi => {
                let _ = write!(out, "join@0x{:x}", n.offset);
            }
            NodeKind::MemoryCell => {
                let _ = write!(out, "memory@0x{:x}", n.offset);
            }
            NodeKind::LocalGet => {
                let _ = write!(out, "local {}", n.index);
            }
            NodeKind::GlobalGet => {
                let _ = write!(out, "global {}", n.index);
            }
            NodeKind::Unknown => out.push('?'),
            NodeKind::ExceptionValue => {
                let _ = write!(out, "exception[{result}]");
            }
            NodeKind::Const => {
                let text = self.text(node);
                out.push_str(
                    text.split_once(' ')
                        .map_or(text.as_str(), |(_, value)| value),
                );
            }
            _ => {
                let text = self.text(node);
                out.push_str(&text);
                let inputs: Vec<u32> = self
                    .sim
                    .adjacency
                    .inputs(node)
                    .iter()
                    .copied()
                    .filter(|edge| {
                        !matches!(
                            self.sim.edges[*edge as usize].kind,
                            EdgeKind::Merge
                                | EdgeKind::ForwardedStore
                                | EdgeKind::ForwardedGlobal
                                | EdgeKind::MemoryMay
                                | EdgeKind::Control
                        )
                    })
                    .collect();
                if inputs.is_empty() {
                    return;
                }
                if depth == 0 {
                    out.push_str("(...)");
                    return;
                }
                out.push('(');
                for (position, edge) in inputs.iter().enumerate() {
                    if position > 0 {
                        out.push_str(", ");
                    }
                    let edge = self.sim.edges[*edge as usize];
                    self.expression(edge.from, u32::from(edge.result), depth - 1, out);
                    if out.len() > MAX_EXPRESSION_BYTES {
                        return;
                    }
                }
                out.push(')');
            }
        }
    }

    pub(super) fn bounded_expression(&self, node: u32) -> String {
        let mut out = String::new();
        self.expression(node, 0, EXPRESSION_DEPTH, &mut out);
        if out.len() > MAX_EXPRESSION_BYTES {
            let mut cut = MAX_EXPRESSION_BYTES;
            while !out.is_char_boundary(cut) {
                cut -= 1;
            }
            out.truncate(cut);
            out.push_str("...");
        }
        out
    }
}
