//! One parsed JavaScript artifact supplies structural sites and lexical proof.
//! Recovery remains independent; proof records can only remove its claims.
use super::{Classified, Kind, Memory, Meter, Repeats, Role, Site, Source, priority};
use oxc_allocator::Allocator;
use oxc_ast::{AstKind, ast::*};
use oxc_semantic::Semantic;
use oxc_span::{GetSpan, SourceType, Span};
use oxc_syntax::{node::NodeId, scope::ScopeId, symbol::SymbolId};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

#[path = "vm_dispatch_shape_js/index.rs"]
mod index;
#[path = "vm_dispatch_shape_js/ladder.rs"]
mod ladder;
#[path = "vm_dispatch_shape_js/parse.rs"]
mod parse;
#[path = "vm_dispatch_shape_js/trace.rs"]
mod trace;
#[path = "vm_dispatch_shape_js/worker.rs"]
mod worker;

use parse::parsed;
pub use worker::worker_entry;
pub(crate) use worker::{classify, worker_command_for};

const COLUMN_CHECKPOINT: usize = 4096;
const PARSER_STACK: usize = 32 << 20;
/// Stack reserved per measured nesting level on top of `PARSER_STACK`. Debug
/// Oxc needs about 3.3 KB per parenthesis level to parse; the semantic builder
/// and the visitors here recurse on the same tree.
const STACK_PER_LEVEL: usize = 8 << 10;

#[cfg(test)]
thread_local! { static PARSER_ARENA: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
#[cfg(test)]
pub(crate) fn parser_arena_bytes() -> usize {
    PARSER_ARENA.get()
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
enum Refusal {
    Binding,
}
impl Refusal {
    fn reason(self) -> &'static str {
        "handler-binding-unproven"
    }
    fn detail(self) -> &'static str {
        AMBIGUOUS
    }
}
type Verdict = Result<Option<Role>, Refusal>;
const AMBIGUOUS: &str = "A handler table has no unique, stable lexical binding to an interpreter dispatch. Its entries are not claimed as guest opcodes.";
const PARSE_FAILED: &str =
    "JavaScript syntax or semantic analysis failed; recovered handlers have no binding proof.";

pub(crate) struct Proofs {
    // Exact original-byte starts of AST cases and object properties. No source
    // rescan is needed when base recovery asks whether a claim is justified.
    handlers: HashMap<(usize, bool), Verdict>,
    /// Array entries are keyed by position: the AST index of each element,
    /// counting holes, which a recovered handler index must equal.
    positions: HashMap<usize, u32>,
    failure: Option<String>,
    _memory: Memory,
}
impl Proofs {
    pub(crate) fn verdict(
        &self,
        offset: usize,
        table: bool,
        index: Option<u64>,
    ) -> Result<Option<Role>, &str> {
        if let Some(failure) = self.failure.as_deref() {
            return Err(failure);
        }
        if table
            && let Some(position) = self.positions.get(&offset)
            && index != Some(u64::from(*position))
        {
            return Err(Refusal::Binding.detail());
        }
        self.handlers
            .get(&(offset, table))
            .copied()
            .unwrap_or(Err(Refusal::Binding))
            .map_err(Refusal::detail)
    }
}

/// One-based line and character column of a byte offset. Continuation-byte
/// checkpoints keep a column lookup bounded even on one minified line.
pub(crate) struct Lines {
    starts: Vec<u32>,
    continuation: Vec<u32>,
    _memory: Memory,
}

impl Lines {
    pub fn new(source: &str, meter: &Meter) -> Self {
        let memory = Memory::new(meter);
        let mut starts = Vec::new();
        memory.push(&mut starts, 0);
        meter.charge(source.len() as u64 * 2);
        for (index, byte) in source.bytes().enumerate() {
            if byte == b'\n' && !memory.push(&mut starts, (index + 1) as u32) {
                break;
            }
        }
        let mut continuation = Vec::new();
        memory.push(&mut continuation, 0);
        let mut count = 0u32;
        for chunk in source.as_bytes().chunks(COLUMN_CHECKPOINT) {
            count += chunk.iter().filter(|byte| (**byte & 0xc0) == 0x80).count() as u32;
            if !memory.push(&mut continuation, count) {
                break;
            }
        }
        Self {
            starts,
            continuation,
            _memory: memory,
        }
    }

    fn continuation_before(&self, source: &str, offset: usize) -> usize {
        if self.continuation.last() == Some(&0) {
            return 0;
        }
        let checkpoint = offset / COLUMN_CHECKPOINT;
        self.continuation[checkpoint] as usize
            + source.as_bytes()[checkpoint * COLUMN_CHECKPOINT..offset]
                .iter()
                .filter(|byte| (**byte & 0xc0) == 0x80)
                .count()
    }

    /// Line, column, and the bytes counted to find them.
    fn locate(&self, source: &str, offset: usize) -> (usize, usize, u64) {
        let line = self
            .starts
            .partition_point(|start| *start as usize <= offset);
        let start = self.starts[line - 1] as usize;
        let characters = (offset - start)
            - (self.continuation_before(source, offset) - self.continuation_before(source, start));
        let scanned = if self.continuation.last() == Some(&0) {
            1
        } else {
            (offset % COLUMN_CHECKPOINT + start % COLUMN_CHECKPOINT) as u64 + 1
        };
        (line, characters + 1, scanned)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key<'a> {
    Symbol(SymbolId),
    Member(SymbolId, &'a str),
    This(NodeId, &'a str),
    Slot(SymbolId, u64),
}
#[derive(Clone, Copy, Default)]
struct Context {
    function: Option<NodeId>,
    this: Option<NodeId>,
    loop_id: Option<NodeId>,
    parameter: bool,
}
#[derive(Clone, Copy)]
struct Definition<'a> {
    value: &'a Expression<'a>,
    at: u32,
    function: Option<NodeId>,
    /// The `this` owner and scope of the write, for resolving its value.
    this: Option<NodeId>,
    scope: ScopeId,
}
#[derive(Clone, Copy)]
struct Write {
    span: Span,
    function: Option<NodeId>,
    arithmetic: bool,
    /// Moves by a fixed amount: `++`, `+= 1`, `p = p - 4`.
    step: bool,
}
/// One write of a binding: where it stands and the function it runs in.
#[derive(Clone, Copy)]
struct Bound {
    span: Span,
    function: Option<NodeId>,
}
struct Candidate<'a> {
    node: NodeId,
    selector: &'a Expression<'a>,
    table: Option<Key<'a>>,
    kind: Kind,
    instruction: &'static str,
    arms: Option<u64>,
    strings: bool,
    probe: Probe,
    /// An if ladder only: the comparisons that make it one.
    tests: Vec<NodeId>,
}
/// Where the native dispatch probe anchors a site, from the AST alone.
#[derive(Clone, Copy)]
enum Probe {
    /// The `switch` keyword, the statement's own start.
    Switch,
    /// A computed member, the callee of an indexed call or the read that an
    /// aliased call's temporary holds: its object's end and its key's start
    /// bound the `[` that the probe anchors.
    Member { object_end: u32, key_start: u32 },
    /// An optional chain at the call or its callee member.
    Optional,
    /// A self call: every keyed read that feeds its variable, if all are known.
    SelfCall,
    /// The variable in the first test of an if ladder, which stands for the
    /// whole chain.
    Compare(u32),
    /// An if ladder whose first test does not stand for the chain.
    Unobservable,
}
/// The probe's reason for a site with no anchor.
pub(crate) const ANCHOR_UNOBSERVABLE: &str = "js-dispatch-shape-unobservable";
pub(crate) const ANCHOR_UNRESOLVED: &str = "js-dispatch-anchor-unresolved";
/// The read that picks this site's handler already arms another site, as when
/// one temporary is called twice. A record names one site only.
pub(crate) const ANCHOR_SHARED: &str = "js-dispatch-read-shared";

/// The `[` opening a computed member, found from the end of its object.
/// Between them a member that parsed can hold only whitespace, comments,
/// `)` and `?.`; anything else refuses the anchor rather than guessing.
pub(crate) fn member_bracket(source: &str, object_end: usize, key_start: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let end = key_start.min(source.len());
    let mut at = object_end;
    while at < end {
        match bytes[at] {
            b'[' => return Some(at),
            b')' => at += 1,
            b'?' if bytes.get(at + 1) == Some(&b'.') => at += 2,
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                at += 2 + source.get(at + 2..end)?.find("*/")? + 2;
            }
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                let rest = source.get(at..end)?;
                at += rest
                    .find(['\n', '\r', '\u{2028}', '\u{2029}'])
                    .unwrap_or(rest.len());
            }
            _ => {
                let c = source.get(at..)?.chars().next()?;
                if !(c.is_whitespace() || c == '\u{feff}') {
                    return None;
                }
                at += c.len_utf8();
            }
        }
    }
    None
}
struct Facts<'s, 'a> {
    semantic: &'s Semantic<'a>,
    meter: &'s Meter,
    contexts: Vec<Context>,
    opaque: Vec<bool>,
    definitions: HashMap<Key<'a>, Vec<Definition<'a>>>,
    constant_definitions: HashSet<(Key<'a>, Option<NodeId>, Option<NodeId>, u8)>,
    writes: HashMap<Key<'a>, Vec<Write>>,
    parameters: HashSet<SymbolId>,
    changed_symbols: HashSet<SymbolId>,
    /// Every write of a binding, in one place whatever its form: assignment,
    /// update, initializer, destructuring, loop head, catch parameter, and
    /// function or class declaration, block functions included. Parameters
    /// are in `parameters`.
    bound: HashMap<SymbolId, Vec<Bound>>,
    /// Bindings a module exports where it declares them.
    exported: HashSet<SymbolId>,
    /// Scopes a direct `eval` can see. It can write any binding in them.
    eval_scopes: HashSet<ScopeId>,
    /// Functions that name `arguments`, which can write a parameter.
    arguments_users: HashSet<NodeId>,
    loop_tables: HashMap<NodeId, HashSet<Key<'a>>>,
    invoked_loops: HashMap<NodeId, NodeId>,
    /// Each function stored directly in a table literal: the table's key
    /// and the literal node.
    table_functions: HashMap<NodeId, (Key<'a>, NodeId)>,
    /// The functions stored in each table, in AST order.
    table_members: HashMap<Key<'a>, Vec<NodeId>>,
    member_write_counts: HashMap<Key<'a>, usize>,
    /// Object and array table literals with the key they are bound to.
    objects: HashMap<NodeId, (Key<'a>, u32, ScopeId)>,
    /// Tables whose entries are written through a computed member, deleted
    /// or reordered in place: an entry's position no longer names its handler.
    element_writes: HashSet<Key<'a>>,
    /// Values each function returns, including concise arrow bodies.
    returns: HashMap<NodeId, Vec<&'a Expression<'a>>>,
    /// A simple parameter's function and position.
    parameter_positions: HashMap<SymbolId, (NodeId, usize)>,
    /// Statically bound helpers: unreassigned function declarations and
    /// variables bound once to a function.
    helpers: HashMap<SymbolId, NodeId>,
    /// `this` methods per class body or object literal; None when a name is
    /// defined more than once there or also as a field or accessor.
    methods: HashMap<(NodeId, &'a str), Option<NodeId>>,
    /// The class body or object literal defining each method function, and
    /// the class symbol a subclass could extend.
    method_owners: HashMap<NodeId, (NodeId, Option<SymbolId>)>,
    /// Static member names written anywhere, which can replace a method.
    member_names_written: HashSet<&'a str>,
    /// Classes extended by name, and whether any class extends an
    /// expression that could be any class.
    extended: HashSet<SymbolId>,
    opaque_extends: bool,
    this_computed_write: bool,
    candidates: Vec<Candidate<'a>>,
    /// Every indexed or accessor read of each resolved buffer, in AST order.
    reads: HashMap<Key<'a>, Vec<NodeId>>,
    /// Every call of a statically bound helper, in AST order.
    helper_calls: Vec<(NodeId, NodeId)>,
}
impl<'s, 'a> Facts<'s, 'a> {
    fn symbol(&self, id: &IdentifierReference<'a>) -> Option<SymbolId> {
        self.semantic
            .scoping()
            .get_reference(id.reference_id.get()?)
            .symbol_id()
    }
    fn bind(&mut self, symbol: SymbolId, span: Span, function: Option<NodeId>) {
        self.bound
            .entry(symbol)
            .or_default()
            .push(Bound { span, function });
    }
    fn bound(&self, symbol: SymbolId) -> &[Bound] {
        self.bound.get(&symbol).map_or(&[], Vec::as_slice)
    }
    /// Whether code this source does not show can reach a binding: a direct
    /// `eval` in its scope, or another script when it is global. A module's
    /// own scope is private.
    fn seen_by_other_code(&self, symbol: SymbolId) -> bool {
        let scoping = self.semantic.scoping();
        let scope = scoping.symbol_scope_id(symbol);
        self.eval_scopes.contains(&scope)
            || (scope == scoping.root_scope_id() && !self.semantic.source_type().is_module())
    }
    /// The same for writing it. No code can write a `const`.
    fn written_by_other_code(&self, symbol: SymbolId) -> bool {
        self.seen_by_other_code(symbol)
            && !self
                .semantic
                .scoping()
                .symbol_flags(symbol)
                .is_const_variable()
    }
    fn key(&self, expression: &'a Expression<'a>, context: Context) -> Option<Key<'a>> {
        match expression.get_inner_expression() {
            Expression::Identifier(id) => self.symbol(id).map(Key::Symbol),
            Expression::StaticMemberExpression(member) => {
                self.member(&member.object, member.property.name.as_str(), context)
            }
            Expression::ComputedMemberExpression(member) => {
                let Expression::Identifier(id) = member.object.get_inner_expression() else {
                    return None;
                };
                let Expression::NumericLiteral(number) = member.expression.get_inner_expression()
                else {
                    return None;
                };
                self.symbol(id)
                    .map(|symbol| Key::Slot(symbol, number.value.to_bits()))
            }
            _ => None,
        }
    }
    fn member(
        &self,
        receiver: &'a Expression<'a>,
        name: &'a str,
        context: Context,
    ) -> Option<Key<'a>> {
        match receiver.get_inner_expression() {
            Expression::Identifier(id) => self.symbol(id).map(|symbol| Key::Member(symbol, name)),
            Expression::ThisExpression(_) => context.this.map(|owner| Key::This(owner, name)),
            _ => None,
        }
    }
    fn target(&self, target: &'a AssignmentTarget<'a>, context: Context) -> Option<Key<'a>> {
        match target {
            AssignmentTarget::AssignmentTargetIdentifier(id) => self.symbol(id).map(Key::Symbol),
            AssignmentTarget::StaticMemberExpression(m) => {
                self.member(&m.object, m.property.name.as_str(), context)
            }
            _ => None,
        }
    }
    fn simple_target(
        &self,
        target: &'a SimpleAssignmentTarget<'a>,
        context: Context,
    ) -> Option<Key<'a>> {
        match target {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                self.symbol(id).map(Key::Symbol)
            }
            SimpleAssignmentTarget::StaticMemberExpression(m) => {
                self.member(&m.object, m.property.name.as_str(), context)
            }
            _ => None,
        }
    }
    fn scope_opaque(&self, scope: ScopeId) -> bool {
        self.opaque[scope.index()]
    }
    fn context(&self, node: NodeId) -> Context {
        self.contexts[node.index()]
    }
    fn object_owner(&self, object: NodeId) -> Option<(Key<'a>, u32, ScopeId)> {
        let nodes = self.semantic.nodes();
        let parent = nodes.parent_node(object);
        let context = self.context(parent.id());
        let key = match parent.kind() {
            AstKind::VariableDeclarator(d) => {
                let BindingPattern::BindingIdentifier(id) = &d.id else {
                    return None;
                };
                Key::Symbol(id.symbol_id.get()?)
            }
            AstKind::AssignmentExpression(a) => self.target(&a.left, context)?,
            _ => return None,
        };
        Some((key, parent.span().start, parent.scope_id()))
    }
    fn loop_id(&self, node: NodeId) -> Option<NodeId> {
        let context = self.context(node);
        context.loop_id.or_else(|| {
            context
                .function
                .and_then(|function| self.invoked_loops.get(&function).copied())
        })
    }
    fn loop_span(&self, node: NodeId) -> Option<Span> {
        self.loop_id(node)
            .map(|id| self.semantic.nodes().get_node(id).span())
    }
    fn executes_in_loop(
        &self,
        function: Option<NodeId>,
        span: Span,
        candidate: &Candidate<'a>,
    ) -> bool {
        self.loop_span(candidate.node)
            .is_some_and(|range| range.start <= span.start && span.end <= range.end)
            || function.is_some_and(|function| {
                self.invoked_loops.get(&function).copied() == self.loop_id(candidate.node)
            })
    }
    fn add_definition(
        &mut self,
        key: Key<'a>,
        value: &'a Expression<'a>,
        at: u32,
        context: Context,
        scope: ScopeId,
    ) {
        let literal = match value.get_inner_expression() {
            Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_) => Some(0),
            Expression::StringLiteral(_) => Some(1),
            _ => None,
        };
        if let Some(kind) = literal
            && !self
                .constant_definitions
                .insert((key, context.function, context.loop_id, kind))
        {
            return;
        }
        self.definitions.entry(key).or_default().push(Definition {
            value,
            at,
            function: context.function,
            this: context.this,
            scope,
        });
    }
}

fn unavailable(meter: &Meter, reason: &str, detail: &'static str) -> Classified {
    Classified {
        sites: Vec::new(),
        omissions: vec![json!({"reason": reason, "omitted_records": 1, "detail": detail})],
        javascript: Some(Rc::new(Proofs {
            handlers: HashMap::new(),
            positions: HashMap::new(),
            failure: Some(detail.to_owned()),
            _memory: Memory::new(meter),
        })),
    }
}

/// Parser stack for `source`: a fixed base plus a per-level reserve for the
/// nesting the shared iterative token pass measures. The stack is mapped, not
/// committed, so only the depth the parser reaches costs memory, and deep
/// input is parsed rather than refused. This pass only sizes the stack and
/// cannot authorize a site; Oxc still owns parsing and all semantic decisions.
pub(crate) fn syntax_stack(source: &str) -> usize {
    reb_js_lexer::nesting(source)
        .saturating_mul(STACK_PER_LEVEL)
        .saturating_add(PARSER_STACK)
}

fn classify_local(source: &str, meter: &Meter) -> Classified {
    #[cfg(test)]
    PARSER_ARENA.set(0);
    let mut failure = None;
    // Worker allocations are limited before they reach the system allocator.
    // Work admission covers parser passes; stack mappings are not retained heap.
    if !meter.charge(source.len() as u64 * 64) {
        meter.count_unexamined(1);
        failure = Some("JavaScript parser memory or work admission limit reached.");
    }
    let stack = syntax_stack(source);
    if failure.is_none() {
        let result = stacker::grow(stack, || {
            for source_type in [SourceType::mjs().with_script(true), SourceType::mjs()] {
                let allocator = Allocator::default();
                if let Some(result) = parsed(source, meter, &allocator, source_type) {
                    return Some(result);
                }
            }
            None
        });
        if let Some(result) = result {
            return result;
        }
    }
    let reason = if failure.is_some() {
        "classification-work-limit"
    } else {
        "parse-failed"
    };
    unavailable(meter, reason, failure.unwrap_or(PARSE_FAILED))
}

#[cfg(test)]
#[path = "vm_dispatch_shape_js/tests.rs"]
mod tests;
