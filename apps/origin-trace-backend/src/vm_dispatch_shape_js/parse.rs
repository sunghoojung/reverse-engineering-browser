//! Parsing and semantic analysis of one source under the admission bounds,
//! followed by classification of its dispatch candidates.
#[cfg(test)]
use super::PARSER_ARENA;
use super::trace::{Query, Trace};
use super::walk::Loops;
use super::{
    ANCHOR_SHARED, ANCHOR_UNOBSERVABLE, ANCHOR_UNRESOLVED, Classified, Facts, Key, Lines, Memory,
    Meter, Probe, Proofs, Refusal, Repeats, Role, Site, Source, member_bracket, unavailable,
};
use oxc_allocator::Allocator;
use oxc_ast::{AstKind, ast::*};
use oxc_ast_visit::Visit;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::{GetSpan, SourceType};
use oxc_syntax::{node::NodeId, scope::ScopeId};
use serde_json::json;
use std::{collections::HashMap, rc::Rc};

/// One read can pick the handler of several calls, as when a temporary is
/// called twice. A record names one site, so an interpreter candidate, then
/// the first site in source order, keeps the read and the others say so.
fn share_reads(sites: &mut [Site], meter: &Meter) {
    if !meter.charge(sites.len() as u64) {
        return;
    }
    let mut order = (0..sites.len()).collect::<Vec<_>>();
    order.sort_by_key(|&index| {
        let site = &sites[index];
        (
            site.role() != Role::InterpreterCandidate,
            site.byte_offset,
            site.byte_size,
        )
    });
    let mut taken = std::collections::HashSet::new();
    for index in order {
        let site = &mut sites[index];
        let anchors = site
            .anchor_offset
            .iter()
            .chain(&site.read_anchors)
            .copied()
            .collect::<Vec<_>>();
        if anchors.iter().any(|anchor| taken.contains(anchor)) {
            site.anchor_offset = None;
            site.read_anchors.clear();
            site.anchor_refusal = Some(ANCHOR_SHARED.into());
        } else {
            taken.extend(anchors);
        }
    }
}

pub(super) fn parsed(
    source: &str,
    meter: &Meter,
    allocator: &Allocator,
    source_type: SourceType,
) -> Option<Classified> {
    let parse = Parser::new(allocator, source, source_type).parse();
    #[cfg(test)]
    PARSER_ARENA.set(PARSER_ARENA.get().max(allocator.capacity()));
    if !parse.diagnostics.is_empty() {
        return None;
    }
    // Oxc's binder expands a var declaration into each intervening block for
    // redeclaration checks. Bound that expansion before semantic allocation.
    // The same linear AST prepass bounds upstream ancestor walks.
    let mut hoists = SemanticAdmission::default();
    hoists.visit_program(&parse.program);
    if hoists.expansion > source.len() as u64 * 2 {
        return Some(unavailable(
            meter,
            "classification-work-limit",
            "JavaScript block-hoisting admission limit reached.",
        ));
    }
    // Syntax checks walk AST ancestors, resolution walks scope ancestors, and
    // parameter early resolution can revisit references in enclosing defaults.
    // AST depth upper-bounds scope depth. The sum is computed in one traversal.
    // Reserve headroom for valid code below 100 AST levels while rejecting
    // quadratic deep-scope inputs before calling unmodified upstream semantics.
    let semantic_work = hoists.ancestor_work.saturating_add(hoists.extra_work);
    if semantic_work > (source.len() as u64).saturating_mul(128)
        || !meter.charge(semantic_work + hoists.expansion)
    {
        return Some(unavailable(
            meter,
            "classification-work-limit",
            "JavaScript semantic ancestor-work admission limit reached.",
        ));
    }
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .with_check_syntax_error(true)
        .build(&parse.program);
    if !semantic.diagnostics.is_empty() {
        return None;
    }
    #[cfg(test)]
    PARSER_ARENA.set(PARSER_ARENA.get().max(allocator.capacity()));
    let facts = Facts::index(&semantic.semantic, meter);
    let lines = Lines::new(source, meter);
    let strengths = facts
        .candidates
        .iter()
        .map(|candidate| {
            u8::from(facts.bounded(candidate.selector, candidate, 0)) * 4
                + u8::from(facts.loop_id(candidate.node).is_some()) * 2
                + u8::from(matches!(
                    candidate.selector.get_inner_expression(),
                    Expression::ComputedMemberExpression(_) | Expression::Identifier(_)
                ))
        })
        .collect::<Vec<_>>();
    // Eight structural buckets in AST order, including comparison groups
    // collected through a hash map. Scheduling is linear and deterministic.
    let mut by_node = vec![None; semantic.semantic.nodes().len()];
    for (index, candidate) in facts.candidates.iter().enumerate() {
        by_node[candidate.node.index()] = Some(index);
    }
    let mut order = Vec::with_capacity(facts.candidates.len());
    for strength in (0..8).rev() {
        order.extend(
            by_node
                .iter()
                .flatten()
                .copied()
                .filter(|index| strengths[*index] == strength),
        );
    }
    let mut sites = Vec::new();
    let mut loops = Loops::new(meter);
    let mut roles = HashMap::new();
    let mut tables = HashMap::<Key<'_>, Vec<(NodeId, Role)>>::new();
    for index in &order {
        if meter.exhausted() {
            meter.count_unclassified(1);
            continue;
        }
        let candidate = &facts.candidates[*index];
        let mut query = Query {
            left: 4096,
            limited: false,
        };
        let trace = if candidate.instruction == "self call" {
            facts.threaded(candidate, &mut query)
        } else {
            facts.trace(candidate.selector, candidate, &mut query, 0, &[])
        };
        let trace = if query.limited {
            Trace::new(Source::Unknown)
        } else {
            trace
        };
        meter.count_limited(query.limited);
        let node = semantic.semantic.nodes().get_node(candidate.node);
        let span = node.span();
        let (line, column, work) = lines.locate(source, span.start as usize);
        if !meter.charge(work) {
            meter.count_unclassified(1);
            continue;
        }
        let mut selector_end = candidate
            .selector
            .span()
            .end
            .min(candidate.selector.span().start.saturating_add(160))
            as usize;
        selector_end = source.floor_char_boundary(selector_end);
        let selector = &source[candidate.selector.span().start as usize..selector_end];
        let function = facts.context(candidate.node).function;
        let body_start = function
            .map(|id| match semantic.semantic.nodes().kind(id) {
                AstKind::Function(function) => function
                    .body
                    .as_ref()
                    .map_or(function.span.start, |body| body.span.start + 1),
                AstKind::ArrowFunctionExpression(function) => function.body.span().start + 1,
                _ => 0,
            })
            .unwrap_or(0);
        let mut read_anchors = Vec::new();
        let (anchor_offset, anchor_refusal) = match candidate.probe {
            Probe::Switch => (Some(span.start as usize), None),
            Probe::Member {
                object_end,
                key_start,
            } => match member_bracket(source, object_end as usize, key_start as usize) {
                Some(at) => (Some(at), None),
                None => (None, Some(ANCHOR_UNRESOLVED.into())),
            },
            Probe::Compare(at) => (Some(at as usize), None),
            Probe::SelfCall => {
                let refusal = match facts.self_call_reads(candidate) {
                    None => Some(ANCHOR_UNOBSERVABLE.into()),
                    // All of them or none: a chain observed at some of its
                    // reads would look complete and is not.
                    Some(reads) => match reads
                        .iter()
                        .map(|&(end, key)| member_bracket(source, end as usize, key as usize))
                        .collect::<Option<Vec<_>>>()
                    {
                        Some(found) => {
                            read_anchors = found;
                            None
                        }
                        None => Some(ANCHOR_UNRESOLVED.into()),
                    },
                };
                (None, refusal)
            }
            Probe::Optional | Probe::Unobservable => (None, Some(ANCHOR_UNOBSERVABLE.into())),
        };
        let mut site = Site {
            strength: strengths[*index],
            kind: candidate.kind,
            source: trace.source,
            repeats: if facts.loop_span(candidate.node).is_none() {
                Repeats::Once
            } else if trace.repeats {
                Repeats::Loop
            } else {
                Repeats::Unknown
            },
            instruction: candidate.instruction.into(),
            function_index: None,
            function_body_offset: Some(body_start as usize),
            byte_offset: span.start as usize,
            byte_size: (span.end - span.start) as usize,
            line: Some(line),
            column: Some(column),
            selector_expression: selector.to_owned(),
            selector_offset: trace.anchor.map(|at| at as usize),
            through_lookup: trace.lookup,
            through_helper: trace.helper,
            arm_count: candidate.arms,
            loop_range: facts
                .loop_span(candidate.node)
                .map(|span| (span.start as usize, span.end as usize)),
            buffer_kind: if candidate.strings {
                Some("string".into())
            } else {
                trace.buffer_kind.map(Into::into)
            },
            anchor_offset,
            anchor_refusal,
            read_anchors,
            table: None,
            ladder_left_out: None,
            arming_withheld: None,
        };
        // Ordinary loops over data have these forms too, so one is trusted
        // only when its position moves like a program counter.
        if site.role() == Role::InterpreterCandidate {
            if candidate.instruction == "if ladder" {
                site.ladder_left_out = facts
                    .walk(candidate, &trace, &mut loops)
                    .map(|walk| walk.ladder_reason().into());
            } else if candidate.instruction == "switch" {
                site.arming_withheld = facts
                    .walk(candidate, &trace, &mut loops)
                    .map(|walk| walk.switch_reason().into());
            }
        }
        if !meter.retain(site.retained_bytes()) {
            meter.count_unclassified(1);
            continue;
        }
        let role = site.role();
        roles.insert(candidate.node, role);
        if let Some(table) = candidate.table {
            tables
                .entry(table)
                .or_default()
                .push((candidate.node, role));
        }
        sites.push(site);
    }
    share_reads(&mut sites, meter);
    let memory = Memory::new(meter);
    let mut handlers = HashMap::new();
    let mut positions = HashMap::new();
    let mut refusals = std::collections::BTreeMap::<&str, (u64, &str)>::new();
    let nodes = semantic.semantic.nodes();
    // Prove each object once, not once per property times every dispatch.
    // Stability permits only one definition for a key, so each dispatch is
    // considered at most once across these object queries.
    let mut object_verdicts = HashMap::new();
    for (&object, &(key, at, scope)) in &facts.objects {
        if !meter.charge(1) {
            break;
        }
        let verdict = if let Err(reason) = facts.stable(key, at, scope) {
            Err(reason)
        } else {
            let mut verdict = None;
            for &(dispatch, role) in tables.get(&key).into_iter().flatten() {
                if !meter.charge(1) {
                    break;
                }
                let site = nodes.get_node(dispatch);
                if facts.scope_opaque(site.scope_id()) {
                    continue;
                }
                if matches!(key, Key::This(owner, _) if facts.context(dispatch).function != Some(owner))
                {
                    continue;
                }
                if verdict.is_none() || role == Role::InterpreterCandidate {
                    verdict = Some(role);
                }
            }
            if verdict.is_none() && tables.contains_key(&key) {
                Err(Refusal::Binding)
            } else {
                Ok(verdict)
            }
        };
        object_verdicts.insert(object, verdict);
    }
    for node in nodes.iter() {
        if !meter.charge(1) {
            break;
        }
        // An array entry's opcode is its position. Elements after a spread
        // have no static position and get no proof.
        if let AstKind::ArrayExpression(array) = node.kind()
            && let Some(verdict) = object_verdicts.get(&node.id()).copied()
        {
            for (position, element) in array.elements.iter().enumerate() {
                if !meter.charge(1) || !memory.keep(128) {
                    break;
                }
                if matches!(element, ArrayExpressionElement::SpreadElement(_)) {
                    break;
                }
                if !matches!(
                    element,
                    ArrayExpressionElement::FunctionExpression(_)
                        | ArrayExpressionElement::ArrowFunctionExpression(_)
                ) {
                    continue;
                }
                let offset = element.span().start as usize;
                if let Err(reason) = verdict {
                    let entry = refusals
                        .entry(reason.reason())
                        .or_insert((0, reason.detail()));
                    entry.0 += 1;
                }
                positions.insert(offset, position as u32);
                handlers.insert((offset, true), verdict);
            }
            continue;
        }
        let (offset, table, verdict) = match node.kind() {
            AstKind::SwitchCase(case) => (
                case.span.start as usize,
                false,
                Ok(roles.get(&nodes.parent_id(node.id())).copied()),
            ),
            AstKind::ObjectProperty(property) => {
                let verdict = object_verdicts
                    .get(&nodes.parent_id(node.id()))
                    .copied()
                    .unwrap_or(Err(Refusal::Binding));
                (property.span.start as usize, true, verdict)
            }
            _ => continue,
        };
        if !memory.keep(96) {
            break;
        }
        if let Err(reason) = verdict
            && matches!(node.kind(), AstKind::ObjectProperty(property)
                if matches!(property.value.get_inner_expression(), Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_))
                && property.key.static_name().is_some_and(|name| name.as_str().is_some_and(|name| name.parse::<u32>().is_ok())))
        {
            let entry = refusals
                .entry(reason.reason())
                .or_insert((0, reason.detail()));
            entry.0 += 1;
        }
        handlers.insert((offset, table), verdict);
    }
    let mut omissions = meter.omissions("JavaScript artifact", "JavaScript artifacts");
    omissions.extend(refusals.into_iter().map(|(reason, (count, detail))|
        json!({"reason": reason, "omitted_records": count, "detail": detail})));
    Some(Classified {
        sites,
        omissions,
        javascript: Some(Rc::new(Proofs {
            handlers,
            positions,
            failure: None,
            _memory: memory,
        })),
    })
}

#[derive(Default)]
struct SemanticAdmission<'a> {
    ast_depth: u64,
    ancestor_work: u64,
    extra_work: u64,
    class_elements: Vec<u64>,
    private_names: u64,
    redeclarations: HashMap<(u32, &'a str), u64>,
    scopes: Vec<u32>,
    next_scope: u32,
    depth: u64,
    functions: Vec<u64>,
    expansion: u64,
}
impl<'a> Visit<'a> for SemanticAdmission<'a> {
    fn enter_scope(
        &mut self,
        _: oxc_syntax::scope::ScopeFlags,
        _: &std::cell::Cell<Option<ScopeId>>,
    ) {
        self.scopes.push(self.next_scope);
        self.next_scope += 1;
    }
    fn leave_scope(&mut self) {
        self.scopes.pop();
    }

    fn enter_node(&mut self, kind: AstKind<'a>) {
        self.ast_depth += 1;
        self.ancestor_work = self.ancestor_work.saturating_add(self.ast_depth * 2);
        match kind {
            AstKind::Class(class) => {
                let names = class
                    .body
                    .body
                    .iter()
                    .map(|element| u64::from(element.span().size()))
                    .sum();
                self.class_elements.push(names);
                self.private_names += names;
            }
            AstKind::PrivateIdentifier(id) => {
                // Upstream suggests undeclared private names by comparing all
                // ancestor class elements (including edit-distance work).
                self.extra_work = self.extra_work.saturating_add(
                    self.private_names.saturating_mul(id.name.len() as u64 + 1) * 8,
                );
            }
            AstKind::Function(function) if function.is_declaration() => {
                // Only equal names in one scope can accumulate redeclarations.
                if let Some(id) = &function.id {
                    let count = self
                        .redeclarations
                        .entry((self.scopes.last().copied().unwrap_or(0), id.name.as_str()))
                        .or_default();
                    self.extra_work = self.extra_work.saturating_add(*count);
                    *count += 1;
                }
            }
            _ => (),
        }
        match kind {
            AstKind::Function(function) => {
                if function.is_declaration() {
                    self.expansion += self.depth;
                }
                self.functions.push(self.depth);
                self.depth = 0;
            }
            AstKind::ArrowFunctionExpression(_) => {
                self.functions.push(self.depth);
                self.depth = 0;
            }
            AstKind::VariableDeclaration(declaration)
                if declaration.kind == VariableDeclarationKind::Var =>
            {
                // Pattern bytes upper-bound its number of bound names, even
                // for destructuring, without a second traversal of the pattern.
                self.expansion += declaration
                    .declarations
                    .iter()
                    .map(|d| u64::from(d.id.span().size()) * self.depth)
                    .sum::<u64>();
            }
            AstKind::BlockStatement(_)
            | AstKind::CatchClause(_)
            | AstKind::ForStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_)
            | AstKind::SwitchStatement(_)
            | AstKind::WithStatement(_)
            | AstKind::StaticBlock(_) => self.depth += 1,
            _ => (),
        }
    }
    fn leave_node(&mut self, kind: AstKind<'a>) {
        self.ast_depth -= 1;
        if matches!(kind, AstKind::Class(_)) {
            self.private_names -= self.class_elements.pop().unwrap();
        }
        match kind {
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => {
                self.depth = self.functions.pop().unwrap();
            }
            AstKind::BlockStatement(_)
            | AstKind::CatchClause(_)
            | AstKind::ForStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_)
            | AstKind::SwitchStatement(_)
            | AstKind::WithStatement(_)
            | AstKind::StaticBlock(_) => self.depth -= 1,
            _ => (),
        }
    }
}
