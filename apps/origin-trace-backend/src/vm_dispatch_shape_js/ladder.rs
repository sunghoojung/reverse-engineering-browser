//! Which if ladders may be called interpreter candidates. Ordinary code that
//! walks an array and tests each value has the same form as an interpreter,
//! and an armed ladder records the value it tests on every pass, so a ladder
//! is left out unless something in its loop moves the read position the way a
//! program counter moves.
use super::trace::{Query, Trace};
use super::{Candidate, Facts, Key};
use oxc_ast::{AstKind, ast::*};
use oxc_span::{GetSpan, Span};
use oxc_syntax::node::NodeId;

/// Only the loop's own steps move the position.
const WALKS_IN_ORDER: &str = "js-dispatch-ladder-walks-in-order";
/// The loop also tests other elements of the buffer, as a scanner of text or
/// records does.
const SCANS_AHEAD: &str = "js-dispatch-ladder-scans-ahead";
/// The value is not an indexed read this analysis can follow, or checking it
/// reached the per-site step bound.
const POSITION_UNKNOWN: &str = "js-dispatch-ladder-position-unknown";
/// Helper calls followed out of the arms of one ladder.
const MAX_ARM_HELPERS: usize = 64;

/// Sorted, disjoint spans, so membership is one search.
fn merged(mut spans: Vec<Span>) -> Vec<Span> {
    spans.sort_unstable_by_key(|span| (span.start, span.end));
    let mut merged: Vec<Span> = Vec::with_capacity(spans.len());
    for span in spans {
        match merged.last_mut() {
            Some(last) if span.start <= last.end => last.end = last.end.max(span.end),
            _ => merged.push(span),
        }
    }
    merged
}

fn within(spans: &[Span], inner: Span) -> bool {
    let after = spans.partition_point(|span| span.start <= inner.start);
    after > 0 && inner.end <= spans[after - 1].end
}

impl<'s, 'a> Facts<'s, 'a> {
    /// Why this ladder is not an interpreter candidate, or None when a jump
    /// or an operand read moves its position.
    pub(super) fn ladder_left_out(
        &self,
        candidate: &Candidate<'a>,
        trace: &Trace<'a>,
    ) -> Option<&'static str> {
        let (Some(position), Some(loop_id)) = (trace.position, self.loop_id(candidate.node)) else {
            return Some(POSITION_UNKNOWN);
        };
        let mut query = Query {
            left: 4096,
            limited: false,
        };
        let reason = self.moves(candidate, trace.buffer, position, loop_id, &mut query);
        if query.limited {
            self.meter.count_limited(true);
            return Some(POSITION_UNKNOWN);
        }
        reason
    }

    fn moves(
        &self,
        candidate: &Candidate<'a>,
        buffer: Option<Key<'a>>,
        position: Key<'a>,
        loop_id: NodeId,
        query: &mut Query,
    ) -> Option<&'static str> {
        let nodes = self.semantic.nodes();
        let (arms, followed) = self.arms(candidate, query);
        // A method the arms call names the same object's members through its
        // own `this`.
        let spellings = |key: Key<'a>| {
            let own = match key {
                Key::This(_, name) => Some(name),
                _ => None,
            };
            std::iter::once(key).chain(followed.iter().filter_map(move |&function| {
                own.map(|name| Key::This(function, name))
                    .filter(|spelled| *spelled != key)
            }))
        };
        let reads = || {
            buffer
                .into_iter()
                .flat_map(spellings)
                .flat_map(|key| self.reads.get(&key).into_iter().flatten().copied())
        };
        // The dispatch loop's own clauses: its test may look for a sentinel,
        // and its counter is its step, not a jump.
        let [init, test, update] = match nodes.kind(loop_id) {
            AstKind::ForStatement(node) => [
                node.init.as_ref().map(GetSpan::span),
                node.test.as_ref().map(GetSpan::span),
                node.update.as_ref().map(GetSpan::span),
            ],
            AstKind::WhileStatement(node) => [None, Some(node.test.span()), None],
            AstKind::DoWhileStatement(node) => [None, Some(node.test.span()), None],
            _ => [None; 3],
        };
        let part = |clause: Option<Span>, span| {
            clause.is_some_and(|clause| clause.contains_inclusive(span))
        };
        // A scanner looks at its buffer before it consumes it.
        for read in reads() {
            if !query.step(self.meter, 0) {
                return None;
            }
            let span = nodes.kind(read).span();
            if !part(test, span)
                && self.executes_in_loop(self.context(read).function, span, candidate)
                && self.tested(read, loop_id)
            {
                return Some(SCANS_AHEAD);
            }
        }
        let writes =
            || spellings(position).flat_map(|key| self.writes.get(&key).into_iter().flatten());
        for write in writes() {
            if !query.step(self.meter, 0) {
                return None;
            }
            if !write.step
                && self.executes_in_loop(write.function, write.span, candidate)
                && !part(init, write.span)
                && !part(update, write.span)
            {
                return None;
            }
        }
        // A branch that moves the position: beyond the step made outside the
        // branches, as when it passes over an operand, or to take a value from
        // the buffer. Branches that only repeat the loop's one step do not.
        let (mut inside, mut outside) = (false, false);
        for write in writes() {
            if !query.step(self.meter, 0) {
                return None;
            }
            if within(&arms, write.span) {
                inside = true;
            } else if self.executes_in_loop(write.function, write.span, candidate)
                && !part(init, write.span)
            {
                outside = true;
            }
        }
        let moved = inside
            && (outside
                || reads().any(|read| {
                    query.step(self.meter, 0) && within(&arms, nodes.kind(read).span())
                }));
        (!moved).then_some(WALKS_IN_ORDER)
    }

    /// Whether a read is compared with a literal, or decides an `if`, a
    /// conditional or a loop inside the dispatch loop.
    fn tested(&self, read: NodeId, loop_id: NodeId) -> bool {
        let nodes = self.semantic.nodes();
        let loop_span = nodes.get_node(loop_id).span();
        let mut child = read;
        loop {
            let parent = nodes.parent_id(child);
            let span = nodes.kind(child).span();
            if !self.meter.charge(1) {
                return false;
            }
            // A test of a statement inside the dispatch loop.
            let inner = |test: Span, whole: Span| {
                test.contains_inclusive(span)
                    && parent != loop_id
                    && loop_span.contains_inclusive(whole)
            };
            return match nodes.kind(parent) {
                AstKind::BinaryExpression(binary)
                    if (binary.operator.is_equality() || binary.operator.is_compare())
                        && [&binary.left, &binary.right].iter().any(|side| {
                            matches!(
                                side.get_inner_expression(),
                                Expression::NumericLiteral(_) | Expression::StringLiteral(_)
                            )
                        }) =>
                {
                    true
                }
                AstKind::IfStatement(node) => inner(node.test.span(), node.span),
                AstKind::ConditionalExpression(node) => inner(node.test.span(), node.span),
                AstKind::WhileStatement(node) => inner(node.test.span(), node.span),
                AstKind::DoWhileStatement(node) => inner(node.test.span(), node.span),
                AstKind::ForStatement(node) => node
                    .test
                    .as_ref()
                    .is_some_and(|test| inner(test.span(), node.span)),
                // `(o = code[pc++]) === 1` is the fetch itself.
                AstKind::AssignmentExpression(_)
                | AstKind::VariableDeclarator(_)
                | AstKind::ExpressionStatement(_)
                | AstKind::ReturnStatement(_)
                | AstKind::Function(_)
                | AstKind::ArrowFunctionExpression(_)
                | AstKind::Program(_) => false,
                _ => {
                    child = parent;
                    continue;
                }
            };
        }
    }

    /// The branches the ladder's tests choose, and the bodies of the helpers
    /// they call, with those helpers in the order found.
    fn arms(&self, candidate: &Candidate<'a>, query: &mut Query) -> (Vec<Span>, Vec<NodeId>) {
        let nodes = self.semantic.nodes();
        let mut arms = Vec::new();
        for &test in &candidate.tests {
            let mut child = test;
            loop {
                if !query.step(self.meter, 0) {
                    return (Vec::new(), Vec::new());
                }
                let parent = nodes.parent_id(child);
                let span = nodes.kind(child).span();
                match nodes.kind(parent) {
                    AstKind::IfStatement(node) if node.test.span() == span => {
                        arms.push(node.consequent.span());
                        arms.extend(node.alternate.as_ref().map(GetSpan::span));
                    }
                    AstKind::ConditionalExpression(node) if node.test.span() == span => {
                        arms.extend([node.consequent.span(), node.alternate.span()]);
                    }
                    AstKind::LogicalExpression(node) if node.left.span() == span => {
                        arms.push(node.right.span());
                        child = parent;
                        continue;
                    }
                    AstKind::LogicalExpression(_) | AstKind::ParenthesizedExpression(_) => {
                        child = parent;
                        continue;
                    }
                    _ => (),
                }
                break;
            }
        }
        let mut arms = merged(arms);
        let mut seen = std::collections::HashSet::new();
        let mut followed = Vec::new();
        // Each round follows one more level of calls.
        while followed.len() < MAX_ARM_HELPERS {
            let mut bodies = Vec::new();
            for span in &arms {
                let first = self
                    .helper_calls
                    .partition_point(|&(call, _)| nodes.kind(call).span().start < span.start);
                for &(call, function) in &self.helper_calls[first..] {
                    if nodes.kind(call).span().start >= span.end || !query.step(self.meter, 0) {
                        break;
                    }
                    if followed.len() < MAX_ARM_HELPERS && seen.insert(function) {
                        followed.push(function);
                        bodies.push(nodes.get_node(function).span());
                    }
                }
            }
            if bodies.is_empty() {
                break;
            }
            bodies.extend(arms);
            arms = merged(bodies);
        }
        (arms, followed)
    }
}
