//! Source-anchored, inert lexical/evaluation facts. These are not a CFG, runtime
//! trace, reaching definitions, call-target proof, or a JavaScript interpreter.
mod declarations;
mod effects;
#[cfg(test)]
mod tests;

use declarations::Declarations;
use effects::Effects;
use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};
use oxc_syntax::scope::{ScopeFlags, ScopeId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use std::cell::Cell;

/// Half-open original-byte window carried from `region_start_byte` and
/// `region_end_byte`. The worker never derives one from text, a name or a
/// previous report.
#[derive(Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub start: u32,
    pub end: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub operation: String,
    pub source: String,
    #[serde(default)]
    pub region: Option<Region>,
}
/// Facts outside `coverage.analyzed_range` are not produced. A region narrows
/// the question; nothing else does, so a program of any size is analyzed whole.
const SCOPED: &str =
    "analysis covered coverage.analyzed_range only; omitted syntax remains unknown";

/// A node is analyzed when it overlaps the analyzed window. Every enclosing
/// node overlaps, so the real scope chain above a selected callable body is
/// retained while its siblings are skipped.
fn analyzing(window: Option<Span>, span: Span) -> bool {
    window.is_none_or(|w| span.start < w.end && span.end > w.start)
}
fn contains(outer: Span, inner: Span) -> bool {
    outer.start <= inner.start && outer.end >= inner.end
}
fn range(span: Span) -> Value {
    json!({"start":span.start,"end":span.end})
}
fn key(cell: &Cell<Option<ScopeId>>) -> usize {
    cell as *const _ as usize
}
/// One fact as compact JSON text. A whole bundle yields about a hundred
/// thousand facts per megabyte of source, and a JSON tree per fact costs more
/// than ten times its text, so the large tables never hold trees.
type Row = Box<RawValue>;
fn row(value: Value) -> Row {
    serde_json::value::to_raw_value(&value).expect("a JSON value serializes")
}

/// The report serializes straight to the worker's output.
#[derive(Serialize)]
pub struct Report {
    schema: &'static str,
    profile: &'static str,
    offset_unit: &'static str,
    source_bytes: usize,
    ok: bool,
    coverage: Coverage,
    scopes: Vec<Value>,
    bindings: Vec<Value>,
    callables: Vec<Value>,
    regions: Vec<Row>,
    operations: Vec<Row>,
}
#[derive(Serialize)]
struct Coverage {
    status: &'static str,
    diagnostics: Vec<&'static str>,
    analyzed_range: Value,
    frontiers: Vec<Row>,
}
fn response(bytes: usize) -> Report {
    Report {
        schema: "reb-javascript-source-facts-v2",
        profile: "lexical-effects-v1",
        offset_unit: "utf-8-byte",
        source_bytes: bytes,
        ok: true,
        coverage: Coverage {
            status: "complete",
            diagnostics: vec![],
            analyzed_range: json!({"start":0,"end":bytes}),
            frontiers: vec![],
        },
        scopes: vec![],
        bindings: vec![],
        callables: vec![],
        regions: vec![],
        operations: vec![],
    }
}
pub fn invalid(message: &'static str, bytes: usize) -> Report {
    let mut out = response(bytes);
    out.ok = false;
    out.coverage.status = "unavailable";
    out.coverage.diagnostics = vec![message];
    out
}
pub fn analyze(request: Request) -> Report {
    let source = &request.source;
    if request.operation != "source_facts" {
        return invalid("invalid operation", source.len());
    }
    let requested = match request.region {
        None => None,
        Some(region) => {
            let (start, end) = (region.start as usize, region.end as usize);
            if start > end
                || end > source.len()
                || !source.is_char_boundary(start)
                || !source.is_char_boundary(end)
            {
                return invalid(
                    "requested region is not an original byte range",
                    source.len(),
                );
            }
            Some(Span::new(region.start, region.end))
        }
    };
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::unambiguous()).parse();
    if !parsed.diagnostics.is_empty() {
        // Diagnostics are deliberately stable and bounded; callers can retain
        // the original bytes without copying parser excerpts into logs.
        return invalid(
            "Oxc found malformed or unsupported JavaScript",
            source.len(),
        );
    }
    // Select the analysis unit inside the real parse of the complete source. A
    // requested byte range is never parsed on its own: its meaning depends on
    // the scope chain, strictness and syntactic position of the bytes around it.
    let window = requested.and_then(|want| {
        let mut select = Select { want, body: None };
        select.visit_program(&parsed.program);
        select.body
    });
    let analyzed = window.unwrap_or(parsed.program.span);
    let mut out = response(source.len());
    let mut declarations = Declarations {
        window,
        ..Default::default()
    };
    declarations.visit_program(&parsed.program);
    let mut effects = Effects::new(&declarations);
    effects.visit_program(&parsed.program);
    let Effects {
        regions,
        operations,
        frontiers,
        ..
    } = effects;
    let diagnostics = if window.is_some() {
        vec![SCOPED]
    } else {
        vec![]
    };
    out.coverage = Coverage {
        status: if frontiers.is_empty() && diagnostics.is_empty() {
            "complete"
        } else {
            "partial"
        },
        diagnostics,
        analyzed_range: range(analyzed),
        frontiers,
    };
    out.scopes = declarations.scopes.into_iter().map(|s| s.fact).collect();
    out.bindings = declarations.bindings;
    out.callables = declarations.callables;
    out.regions = regions;
    out.operations = operations;
    out
}
/// Resolve the innermost callable body containing the requested window. A body
/// is the analysis unit because its own declaration table stays closed: nothing
/// inside it is skipped. A window no callable body contains analyzes the whole
/// program rather than a syntactic fragment of one.
struct Select {
    want: Span,
    body: Option<Span>,
}
impl<'a> Visit<'a> for Select {
    fn visit_statement(&mut self, it: &Statement<'a>) {
        if contains(it.span(), self.want) {
            walk::walk_statement(self, it);
        }
    }
    fn visit_expression(&mut self, it: &Expression<'a>) {
        if contains(it.span(), self.want) {
            walk::walk_expression(self, it);
        }
    }
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if !contains(it.span, self.want) {
            return;
        }
        if let Some(body) = &it.body
            && contains(body.span, self.want)
        {
            self.body = Some(body.span);
        }
        walk::walk_function(self, it, flags);
    }
    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        if !contains(it.span, self.want) {
            return;
        }
        if contains(it.body.span(), self.want) {
            self.body = Some(it.body.span());
        }
        walk::walk_arrow_function_expression(self, it);
    }
}
