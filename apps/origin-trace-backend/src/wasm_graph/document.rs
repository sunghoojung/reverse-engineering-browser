//! The block graph document: written a piece at a time to a string or a
//! streamed answer, with each block's rows, edges and flags.
use super::{
    Artifact, Decoded, EDGE_KINDS, Flow, Graph, MAX_BODY_BYTES, artifact, bad, build, decode,
    decoder::{clause_target, frame_target, scope_of},
    operands::{block_run_text, operands},
};
use crate::{
    error::{Error, Result, check_cancelled},
    list_page::ListPage,
    wasm,
    wasm_annotations::Names,
};
use serde_json::Value;
use std::{fmt::Write as _, path::Path, sync::atomic::AtomicBool};
use wasmparser::{Operator, Parser, Payload};

/// Where a graph document goes: a string, or the chunks of a streamed answer.
pub(crate) trait Out {
    /// False once the reader has gone, which stops the writer.
    fn put(&mut self, text: &str) -> bool;
}
impl Out for String {
    fn put(&mut self, text: &str) -> bool {
        self.push_str(text);
        true
    }
}
impl Out for crate::request_har::Sink {
    fn put(&mut self, text: &str) -> bool {
        self.write(text.as_bytes())
    }
}

/// Document text bound for `out`, handed over a piece at a time, so a graph
/// of any size is never held whole.
struct Writer<'a, O: Out> {
    out: &'a mut O,
    text: String,
    open: bool,
}
pub(super) const PIECE_BYTES: usize = 64 * 1024;
impl<O: Out> Writer<'_, O> {
    /// Hands over a full piece; false once the reader has gone.
    fn spill(&mut self) -> bool {
        if self.text.len() >= PIECE_BYTES {
            self.flush();
        }
        self.open
    }
    fn flush(&mut self) -> bool {
        if self.open && !self.text.is_empty() {
            self.open = self.out.put(&self.text);
        }
        self.text.clear();
        self.open
    }
}

/// Appends `text` as the inside of a JSON string.
fn escape_into(out: &mut String, text: &str) {
    if !text
        .bytes()
        .any(|byte| byte < 0x20 || byte == b'"' || byte == b'\\')
    {
        out.push_str(text);
        return;
    }
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if (control as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", control as u32);
            }
            other => out.push(other),
        }
    }
}

/// The block graph with the function's researcher name as `analyst_name` and
/// every name of its module as `analyst_names`, so a `call N` row resolves.
/// It is written to the `Out` that `open` returns, which runs only once the
/// graph is known to succeed: an error before it is an ordinary error answer,
/// and nothing after it can fail.
pub(crate) fn function_graph_to<O: Out>(
    root: &Path,
    id: &str,
    function: u32,
    analyst: Option<&Names>,
    page: Option<ListPage>,
    cancelled: &AtomicBool,
    open: impl FnOnce() -> O,
) -> Result<O> {
    let artifact = artifact(root, id)?;
    let mut imported = 0u32;
    let mut imported_tags = 0u32;
    let mut types = Vec::new();
    let mut position = 0u32;
    for payload in Parser::new(0).parse_all(&artifact.bytes) {
        let payload = payload.map_err(bad)?;
        match payload {
            Payload::ImportSection(reader) => {
                for import in reader {
                    match import.map_err(bad)?.ty {
                        wasmparser::TypeRef::Func(_) => imported += 1,
                        wasmparser::TypeRef::Tag(_) => imported_tags += 1,
                        _ => {}
                    }
                }
            }
            Payload::FunctionSection(reader) => {
                for ty in reader {
                    types.push(ty.map_err(bad)?);
                }
            }
            Payload::CodeSectionEntry(body) => {
                let index = imported + position;
                position += 1;
                if index != function {
                    continue;
                }
                let range = body.range();
                if range.len() > MAX_BODY_BYTES {
                    return Err(Error::bad(format!(
                        "WASM function {function} is {} bytes, past the {MAX_BODY_BYTES}-byte body limit web engines enforce",
                        range.len()
                    )));
                }
                let mut members = Vec::new();
                if let (Some(names), Some(sha)) = (analyst, artifact.sha256.as_str()) {
                    if let Some(name) = names.function(sha, function) {
                        members.push(("analyst_name", serde_json::json!(name)));
                    }
                    if let Some(comments) = names.function_comments(sha, function) {
                        members.push(("analyst_comments", comments));
                    }
                    let mut refers_to = vec![function];
                    if names.module(sha).is_some() {
                        refers_to.extend(referred(&body));
                    }
                    members.push((
                        "analyst_names",
                        names.module_member(
                            sha,
                            u64::from(imported) + types.len() as u64,
                            &refers_to,
                        ),
                    ));
                }
                let graph = Function {
                    artifact: &artifact,
                    function,
                    ty: types.get(position as usize - 1).copied(),
                    imported_tags,
                    body: &body,
                    members: &members,
                    page,
                };
                return graph.write(cancelled, open);
            }
            Payload::End(_) => break,
            _ => {}
        }
    }
    if function < imported {
        return Err(Error::new(
            404,
            format!("WASM function {function} is imported and has no body in this module"),
        ));
    }
    Err(Error::new(
        404,
        format!("WASM function {function} is not defined by this module"),
    ))
}

/// The functions a body names, whose researcher names its rows need. A body
/// that stops decoding ends the list; the graph reports the error itself.
fn referred(body: &wasmparser::FunctionBody<'_>) -> Vec<u32> {
    use wasmparser::Operator::{Call, RefFunc, ReturnCall};
    let mut found = Vec::new();
    if let Ok(mut reader) = body.get_operators_reader() {
        while let Ok(operator) = reader.read() {
            if let Call { function_index }
            | ReturnCall { function_index }
            | RefFunc { function_index } = operator
            {
                found.push(function_index);
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

/// One function body and what its document says around the graph.
struct Function<'a> {
    artifact: &'a Artifact,
    function: u32,
    ty: Option<u32>,
    imported_tags: u32,
    body: &'a wasmparser::FunctionBody<'a>,
    members: &'a [(&'static str, Value)],
    /// The blocks, edges and rows the document lists; all without one.
    page: Option<ListPage>,
}

impl Function<'_> {
    /// Structure first, then rows: a block lists its first row and row count
    /// before any row text, so the rows are counted in one pass and written
    /// in a second. Both read the body that decoded, so neither can fail.
    fn write<O: Out>(&self, cancelled: &AtomicBool, open: impl FnOnce() -> O) -> Result<O> {
        let mut decoded = decode(self.body, cancelled)?;
        decoded.imported_tags = self.imported_tags;
        let graph = build(&decoded);
        let mut omissions = std::mem::take(&mut decoded.omissions);
        omissions.extend(graph.omissions.iter().cloned());
        let blocks = graph.leaders.len();
        let mut row_counts = vec![0u32; blocks];
        let mut counted = 0u32;
        let finished = each_row(self.body, &decoded, &graph, false, |block, _, _| {
            row_counts[block] += 1;
            counted += 1;
            counted & 4095 != 0 || !cancelled.load(std::sync::atomic::Ordering::Relaxed)
        })?;
        if !finished {
            check_cancelled(cancelled, "WASM block graph")?;
        }
        let mut out = open();
        let mut w = Writer {
            out: &mut out,
            text: String::with_capacity(PIECE_BYTES + 4096),
            open: true,
        };
        let count = decoded.offsets.len();
        let range = self.body.range();
        w.text
            .push_str("{\"schema\":\"wasm-block-graph-v1\",\"artifact_id\":");
        w.text
            .push_str(&serde_json::to_string(&self.artifact.artifact_id).expect("JSON value"));
        w.text.push_str(",\"sha256\":");
        w.text
            .push_str(&serde_json::to_string(&self.artifact.sha256).expect("JSON value"));
        let _ = write!(
            w.text,
            ",\"function_index\":{},\"byte_offset\":{},\"byte_end\":{},\"type_index\":{},\"evidence\":\"declared_static\",\"complete\":false,\"status\":\"{}\",\"block_count\":{blocks},\"edge_count\":{},\"instruction_count\":{count},\"edge_kinds\":{},\"block_fields\":[\"byte_offset\",\"byte_end\",\"first_row\",\"row_count\",\"instruction_count\",\"flags\"],\"flag_bits\":{{\"entry\":1,\"reachable\":2,\"exit\":4,\"trap\":8}},\"edge_fields\":[\"from\",\"to\",\"kind\",\"label\"],\"blocks\":[",
            self.function,
            range.start,
            range.end,
            self.ty.map_or_else(|| "null".to_owned(), |t| t.to_string()),
            if omissions.is_empty() {
                "decoded"
            } else {
                "partial"
            },
            graph.edges.len(),
            serde_json::to_string(&EDGE_KINDS).expect("JSON strings"),
        );
        let shown = |position: usize| self.page.is_none_or(|page| page.holds(position));
        let first_shown = self.page.map_or(0, |page| page.offset);
        let mut first_row = 0u32;
        for (block, (&leader, &rows)) in graph.leaders.iter().zip(&row_counts).enumerate() {
            if !shown(block) {
                first_row += rows;
                continue;
            }
            if block > first_shown {
                w.text.push(',');
            }
            let next = graph.leaders.get(block + 1).copied();
            let start = decoded.offsets[leader as usize];
            let end = next.map_or(decoded.byte_end, |next| decoded.offsets[next as usize]);
            let instructions = next.unwrap_or(count as u32) - leader;
            let _ = write!(
                w.text,
                "[{start},{end},{first_row},{rows},{instructions},{}]",
                graph.flags[block]
            );
            first_row += rows;
            if !w.spill() {
                return Ok(out);
            }
        }
        w.text.push_str("],\"edges\":[");
        for (position, (from, to, kind, label)) in graph.edges.iter().enumerate() {
            if !shown(position) {
                continue;
            }
            if position > first_shown {
                w.text.push(',');
            }
            let _ = write!(
                w.text,
                "[{from},{},{kind},",
                to.map_or_else(|| "null".to_owned(), |t| t.to_string())
            );
            match label {
                Some(text) => {
                    w.text.push('"');
                    escape_into(&mut w.text, text);
                    w.text.push('"');
                }
                None => w.text.push_str("null"),
            }
            w.text.push(']');
            if !w.spill() {
                return Ok(out);
            }
        }
        w.text.push_str("],\"rows\":\"");
        let mut position = 0usize;
        let written = each_row(self.body, &decoded, &graph, true, |_, offset, text| {
            position += 1;
            // The answer has begun, so only its reader leaving stops it.
            if !shown(position - 1) {
                return true;
            }
            let _ = write!(w.text, "{offset:x} ");
            escape_into(&mut w.text, text);
            w.text.push_str("\\n");
            w.spill()
        })?;
        if !written {
            return Ok(out);
        }
        let _ = write!(
            w.text,
            "\",\"row_count\":{first_row},\"omissions\":{},\"limits\":{{\"max_body_bytes\":{MAX_BODY_BYTES}}},\"notice\":\"Declared static control flow. Reachable here is not observed execution, and a complete drawing is not a proof.\"",
            serde_json::to_string(&omissions).expect("JSON strings"),
        );
        if let Some(page) = self.page {
            let totals = [
                ("blocks", blocks),
                ("edges", graph.edges.len()),
                ("rows", first_row as usize),
            ];
            let _ = write!(w.text, ",\"page\":{}", page.describe(&totals));
        }
        for (key, value) in self.members {
            w.text.push(',');
            w.text
                .push_str(&serde_json::to_string(key).expect("JSON key"));
            w.text.push(':');
            w.text
                .push_str(&serde_json::to_string(value).expect("JSON value"));
        }
        w.text.push('}');
        w.flush();
        Ok(out)
    }
}

/// Each row of each block in order, as `row(block, offset, text)`, until
/// `row` returns false. A run of identical `block` openers is structure, not
/// behavior: a dispatcher opens hundreds before its br_table, so one row
/// carries the run's first offset and count, and the card's badge stays
/// exact. Without `text` only openers are formatted, enough to count rows.
fn each_row(
    body: &wasmparser::FunctionBody<'_>,
    decoded: &Decoded,
    graph: &Graph,
    text: bool,
    mut row: impl FnMut(usize, usize, &str) -> bool,
) -> Result<bool> {
    let mut reader = body.get_operators_reader().map_err(bad)?;
    let count = decoded.offsets.len() as u32;
    let mut line = String::new();
    for block in 0..graph.leaders.len() {
        let leader = graph.leaders[block];
        let end = graph.leaders.get(block + 1).map_or(count, |next| *next);
        let mut run: Option<(usize, String, u32)> = None;
        for instruction in leader..end {
            let (op, offset) = reader.read_with_offset().map_err(bad)?;
            if let Operator::Block { .. } = op {
                let operand = operands(&op);
                match &mut run {
                    Some((_, current, count)) if *current == operand => *count += 1,
                    _ => {
                        if let Some((at, operand, count)) = run.replace((offset, operand, 1))
                            && !row(block, at, &block_run_text(&operand, count))
                        {
                            return Ok(false);
                        }
                    }
                }
                continue;
            }
            if let Some((at, operand, count)) = run.take()
                && !row(block, at, &block_run_text(&operand, count))
            {
                return Ok(false);
            }
            line.clear();
            if text {
                line.push_str(&wasm::mnemonic(&op));
                let args = operands(&op);
                if !args.is_empty() {
                    line.push(' ');
                    line.push_str(&args);
                }
                if let Some(target) = branch_target(decoded, instruction, graph) {
                    let _ = write!(line, " -> {target:x}");
                }
                if let Operator::TryTable { .. } = op {
                    handler_targets(&mut line, decoded, instruction);
                }
            }
            if !row(block, offset, &line) {
                return Ok(false);
            }
        }
        if let Some((at, operand, count)) = run.take()
            && !row(block, at, &block_run_text(&operand, count))
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A try_table row names where each clause lands, in clause order, as a
/// branch row names its target: `-> 3a, 51`, or `?` for a label past the
/// open frames.
fn handler_targets(line: &mut String, decoded: &Decoded, instruction: u32) {
    let Some(scope) = scope_of(&decoded.scopes, instruction) else {
        return;
    };
    for (position, clause) in decoded.scopes[scope as usize].clauses.iter().enumerate() {
        line.push_str(if position == 0 { " -> " } else { ", " });
        match clause_target(decoded, clause) {
            Some(target) => {
                let _ = write!(line, "{:x}", decoded.offsets[target as usize]);
            }
            None => line.push('?'),
        }
    }
}

/// The byte offset a direct branch resolves to, shown on its row.
fn branch_target(decoded: &Decoded, instruction: u32, graph: &Graph) -> Option<u32> {
    let flow = decoded
        .flows
        .binary_search_by_key(&instruction, |(index, _)| *index)
        .ok()
        .map(|position| decoded.flows[position].1)?;
    let frame = match flow {
        Flow::Br(frame) | Flow::BrIf(frame) | Flow::BrOn(frame) => frame,
        _ => return None,
    };
    let target = frame_target(&decoded.frames, frame)?;
    graph
        .leaders
        .binary_search(&target)
        .ok()
        .map(|_| decoded.offsets[target as usize])
}
