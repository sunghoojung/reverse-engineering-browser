//! Which if ladders and switches over a buffer look like interpreters.
//! Ordinary code that walks an array and tests each value has the same form,
//! and an armed site records the value it selects on every pass, so one is
//! trusted only when something in its loop moves the read position the way a
//! program counter moves. A ladder that fails is not a candidate. A switch
//! stays one, because older rules already called it one and a fixed-width
//! interpreter has this form too, but nothing arms it by itself.
use super::trace::{Query, Trace};
use super::{Candidate, Facts, Key, Memory, Meter};
use oxc_ast::{AstKind, ast::*};
use oxc_span::{GetSpan, Span};
use oxc_syntax::node::NodeId;
use std::collections::HashMap;

/// Why a site's read position does not look like a program counter.
#[derive(Clone, Copy)]
pub(super) enum Walk {
    /// Only the loop's own steps move the position.
    InOrder,
    /// The loop also tests other elements of the buffer, as a scanner of text
    /// or records does.
    ScansAhead,
    /// The value is not an indexed read this analysis can follow, or checking
    /// it reached the per-site step bound.
    Unknown,
}

impl Walk {
    pub(super) fn ladder_reason(self) -> &'static str {
        match self {
            Self::InOrder => "js-dispatch-ladder-walks-in-order",
            Self::ScansAhead => "js-dispatch-ladder-scans-ahead",
            Self::Unknown => "js-dispatch-ladder-position-unknown",
        }
    }
    pub(super) fn switch_reason(self) -> &'static str {
        match self {
            Self::InOrder => "js-dispatch-switch-walks-in-order",
            Self::ScansAhead => "js-dispatch-switch-scans-ahead",
            Self::Unknown => "js-dispatch-switch-position-unknown",
        }
    }
}

/// Helper calls followed out of the arms of one ladder.
const MAX_ARM_HELPERS: usize = 64;

type LoopKey<'a> = (Option<Key<'a>>, Key<'a>, NodeId, Vec<NodeId>);

#[derive(Default)]
struct LoopFacts {
    /// The loop tests an element of the buffer.
    scans: bool,
    /// The loop writes the position by something other than a fixed step.
    jumps: bool,
    /// Every read of the buffer and write of the position, by start, each
    /// write with whether it runs in the loop, and how many of those do.
    reads: Vec<Span>,
    writes: Vec<(Span, bool)>,
    looped: usize,
}

/// What the sites of one artifact share about their loops.
pub(super) struct Loops<'a> {
    seen: HashMap<LoopKey<'a>, Option<LoopFacts>>,
    memory: Memory,
}

impl Loops<'_> {
    pub(super) fn new(meter: &Meter) -> Self {
        Self {
            seen: HashMap::new(),
            memory: Memory::new(meter),
        }
    }
}

/// Sorted, disjoint spans.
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

impl<'s, 'a> Facts<'s, 'a> {
    /// Why this site does not look like an interpreter's, or None when a jump
    /// or an operand read moves its position. A switch whose value is not an
    /// indexed read is not an array walk, so only a ladder is unknown then.
    pub(super) fn walk(
        &self,
        candidate: &Candidate<'a>,
        trace: &Trace<'a>,
        loops: &mut Loops<'a>,
    ) -> Option<Walk> {
        let (Some(position), Some(loop_id)) = (trace.position, self.loop_id(candidate.node)) else {
            return (candidate.instruction == "if ladder").then_some(Walk::Unknown);
        };
        let mut query = Query {
            left: 4096,
            limited: false,
        };
        let (arms, mut followed) = self.arms(candidate, &mut query);
        // A method the arms call names the same object's members through its
        // own `this`. Nothing else is spelled differently there.
        let this = |key| matches!(key, Key::This(..));
        if !(this(position) || trace.buffer.is_some_and(this)) {
            followed.clear();
        }
        let key = (trace.buffer, position, loop_id, followed);
        if !loops.seen.contains_key(&key) {
            let shared = self.loop_facts(candidate, &key, &mut loops.memory);
            loops.seen.insert(key.clone(), shared);
        }
        let reason = loops.seen[&key]
            .as_ref()
            .map_or(Some(Walk::Unknown), |shared| {
                self.moves(shared, &arms, &mut query)
            });
        if query.limited {
            self.meter.count_limited(true);
            return Some(Walk::Unknown);
        }
        reason
    }

    /// Reads every read of the buffer and every write of the position once,
    /// however many sites of the loop share them. None when the artifact's
    /// work or memory admission ran out.
    fn loop_facts(
        &self,
        candidate: &Candidate<'a>,
        (buffer, position, loop_id, followed): &LoopKey<'a>,
        memory: &mut Memory,
    ) -> Option<LoopFacts> {
        let nodes = self.semantic.nodes();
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
        // The dispatch loop's own clauses: its test may look for a sentinel,
        // and its counter is its step, not a jump.
        let [init, test, update] = match nodes.kind(*loop_id) {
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
        let mut shared = LoopFacts::default();
        for read in (*buffer)
            .into_iter()
            .flat_map(spellings)
            .flat_map(|key| self.reads.get(&key).into_iter().flatten().copied())
        {
            let span = nodes.kind(read).span();
            if !self.meter.charge(1) || !memory.push(&mut shared.reads, span) {
                return None;
            }
            // A scanner looks at its buffer before it consumes it.
            shared.scans |= !part(test, span)
                && self.executes_in_loop(self.context(read).function, span, candidate)
                && self.tested(read, *loop_id);
        }
        for write in
            spellings(*position).flat_map(|key| self.writes.get(&key).into_iter().flatten())
        {
            let in_loop = self.executes_in_loop(write.function, write.span, candidate)
                && !part(init, write.span);
            if !self.meter.charge(1) || !memory.push(&mut shared.writes, (write.span, in_loop)) {
                return None;
            }
            shared.looped += usize::from(in_loop);
            shared.jumps |= in_loop && !write.step && !part(update, write.span);
        }
        shared.reads.sort_unstable_by_key(|span| span.start);
        shared.writes.sort_unstable_by_key(|(span, _)| span.start);
        Some(shared)
    }

    fn moves(&self, shared: &LoopFacts, arms: &[Span], query: &mut Query) -> Option<Walk> {
        if shared.scans {
            return Some(Walk::ScansAhead);
        }
        if shared.jumps {
            return None;
        }
        // A branch that moves the position: beyond the step made outside the
        // branches, as when it passes over an operand, or to take a value from
        // the buffer. Branches that only repeat the loop's one step do not.
        let (mut inside, mut looped_inside, mut read) = (false, 0, false);
        for arm in arms {
            let first = shared
                .writes
                .partition_point(|(span, _)| span.start < arm.start);
            for &(span, in_loop) in &shared.writes[first..] {
                if span.start >= arm.end || !query.step(self.meter, 0) {
                    break;
                }
                if span.end <= arm.end {
                    inside = true;
                    looped_inside += usize::from(in_loop);
                }
            }
            let first = shared.reads.partition_point(|span| span.start < arm.start);
            read |= shared
                .reads
                .get(first)
                .is_some_and(|span| span.end <= arm.end);
        }
        let moved = inside && (shared.looped > looped_inside || read);
        (!moved).then_some(Walk::InOrder)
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

    /// The branches the ladder's tests or the switch's cases choose, and the bodies of the helpers
    /// they call, with those helpers in the order found.
    fn arms(&self, candidate: &Candidate<'a>, query: &mut Query) -> (Vec<Span>, Vec<NodeId>) {
        let nodes = self.semantic.nodes();
        let mut arms = Vec::new();
        if let AstKind::SwitchStatement(switch) = nodes.kind(candidate.node) {
            arms.extend(switch.cases.iter().map(GetSpan::span));
        }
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
