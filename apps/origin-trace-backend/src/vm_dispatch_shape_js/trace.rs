//! Selector and handler-table tracing over the indexed facts, bounded by
//! helper frames and each query's step budget.
use super::{Candidate, Context, Facts, Key, Meter, Refusal, Source, priority};
use oxc_ast::{AstKind, ast::*};
use oxc_span::{GetSpan, Span};
use oxc_syntax::{node::NodeId, scope::ScopeId, symbol::SymbolId};

#[derive(Clone, Copy)]
pub(super) struct Trace<'a> {
    pub(super) source: Source,
    pub(super) repeats: bool,
    pub(super) anchor: Option<u32>,
    pub(super) buffer: Option<Key<'a>>,
    /// The variable, member or slot that indexes an indexed read.
    pub(super) position: Option<Key<'a>>,
    pub(super) buffer_kind: Option<&'static str>,
    pub(super) lookup: bool,
    /// The selector is the value a statically bound helper returns.
    pub(super) helper: bool,
}
/// A followed helper call and the function it resolves to. Its parameters
/// stand for the call's arguments.
type Frame<'a> = (&'a CallExpression<'a>, NodeId);
/// Methods that read one element of their receiver at a given position.
pub(super) const ACCESSORS: [&str; 9] = [
    "charCodeAt",
    "charAt",
    "codePointAt",
    "getUint8",
    "getInt8",
    "getUint16",
    "getInt16",
    "getUint32",
    "at",
];
/// Nested helper calls followed for one selector.
const MAX_HELPER_FRAMES: usize = 4;
impl Trace<'_> {
    pub(super) fn new(source: Source) -> Self {
        Self {
            source,
            repeats: false,
            anchor: None,
            buffer: None,
            position: None,
            buffer_kind: None,
            lookup: false,
            helper: false,
        }
    }
}
pub(super) struct Query {
    pub(super) left: u32,
    pub(super) limited: bool,
}
impl Query {
    pub(super) fn step(&mut self, meter: &Meter, depth: u8) -> bool {
        if self.left == 0 || depth > 16 {
            self.limited = true;
            return false;
        }
        self.left -= 1;
        meter.charge(1)
    }
}

impl<'s, 'a> Facts<'s, 'a> {
    /// The function a call statically resolves to: a bound helper, or a
    /// `this.m()` method defined once in the class body or object literal
    /// of the calling method. A name written as a member anywhere, a computed
    /// `this` write, or a subclass that could override it resolves nothing.
    pub(super) fn helper(&self, callee: &'a Expression<'a>, context: Context) -> Option<NodeId> {
        match callee.get_inner_expression() {
            Expression::Identifier(id) => self.helpers.get(&self.symbol(id)?).copied(),
            Expression::StaticMemberExpression(member)
                if matches!(
                    member.object.get_inner_expression(),
                    Expression::ThisExpression(_)
                ) =>
            {
                let name = member.property.name.as_str();
                if self.this_computed_write || self.member_names_written.contains(name) {
                    return None;
                }
                let &(container, class) = self.method_owners.get(&context.this?)?;
                if class.is_some_and(|class| self.extended.contains(&class))
                    || (self.opaque_extends
                        && matches!(self.semantic.nodes().kind(container), AstKind::ClassBody(_)))
                {
                    return None;
                }
                *self.methods.get(&(container, name))?
            }
            _ => None,
        }
    }
    /// The table a self call `h = h(...)` threads through: a variable every
    /// other write of which reads one table (`h = ops[code[pc++]]`) or is a
    /// literal (`h = null`). A parameter, a compound write, a write that is
    /// neither an assignment nor an initializer (destructuring, a loop head,
    /// an Annex B function) or a `with` scope leaves the chain untied, and
    /// its handlers unknown.
    pub(super) fn threaded_table(
        &self,
        key: Key<'a>,
        call: &'a CallExpression<'a>,
    ) -> Option<Key<'a>> {
        let Key::Symbol(symbol) = key else {
            return None;
        };
        let writes = self.writes.get(&key).map_or(&[][..], Vec::as_slice);
        let definitions = self.definitions.get(&key).map_or(&[][..], Vec::as_slice);
        // Initializers are the definitions no assignment write produced.
        let initializers = definitions
            .iter()
            .filter(|definition| {
                self.meter.charge(1);
                !writes.iter().any(|write| write.span.start == definition.at)
            })
            .count();
        if self.parameters.contains(&symbol)
            || writes.iter().any(|write| write.arithmetic)
            || self.bound(symbol).len() != writes.len() + initializers
        {
            return None;
        }
        let mut table = None;
        for definition in definitions {
            if !self.meter.charge(1) || self.scope_opaque(definition.scope) {
                return None;
            }
            let context = Context {
                this: definition.this,
                ..self.context(definition.value.node_id())
            };
            match definition.value.get_inner_expression() {
                Expression::CallExpression(other) if std::ptr::eq(other.as_ref(), call) => (),
                Expression::NullLiteral(_)
                | Expression::BooleanLiteral(_)
                | Expression::NumericLiteral(_) => (),
                Expression::ComputedMemberExpression(member) => {
                    let read = self.resolve_table(self.key(&member.object, context)?);
                    if table.is_some_and(|table| table != read) {
                        return None;
                    }
                    table = Some(read);
                }
                _ => return None,
            }
        }
        table
    }
    /// Every keyed read that can supply the handler of a self call: each other
    /// write of its variable and each value a handler of its table returns,
    /// as the read's object end and key start. None unless all of them are
    /// known: the table must be one variable's literal whose entries are all
    /// functions written in it, no other code may reach or change the table,
    /// and every value must be a read of that table or a value that ends the
    /// chain.
    pub(super) fn self_call_reads(&self, candidate: &Candidate<'a>) -> Option<Vec<(u32, u32)>> {
        let nodes = self.semantic.nodes();
        let table = candidate.table?;
        let AstKind::AssignmentExpression(assignment) = nodes.kind(candidate.node) else {
            return None;
        };
        let call = assignment.right.get_inner_expression().span();
        let Key::Symbol(symbol) = table else {
            return None;
        };
        let key = self.key(candidate.selector, self.context(candidate.node))?;
        if !self.only_indexed(symbol, 0)
            || !matches!(key, Key::Symbol(next) if !self.written_by_other_code(next))
        {
            return None;
        }
        let mut literals = self
            .objects
            .iter()
            .filter(|(_, (key, _, _))| self.meter.charge(1) && *key == table);
        let (&literal, &(_, at, scope)) = literals.next()?;
        if literals.next().is_some() || self.stable(table, at, scope).is_err() {
            return None;
        }
        let entries = match nodes.kind(literal) {
            AstKind::ArrayExpression(array) => array.elements.len(),
            // An accessor is a function in the literal, not an entry.
            AstKind::ObjectExpression(object)
                if object.properties.iter().all(|property| {
                    matches!(property, ObjectPropertyKind::ObjectProperty(property) if property.kind == PropertyKind::Init)
                }) =>
            {
                object.properties.len()
            }
            _ => return None,
        };
        let members = self
            .table_members
            .get(&table)
            .map_or(&[][..], Vec::as_slice);
        if members.len() != entries {
            return None;
        }
        let writes = self.definitions.get(&key).into_iter().flatten();
        let returns = members
            .iter()
            .flat_map(|function| self.returns.get(function).into_iter().flatten().copied());
        let mut reads = Vec::new();
        for value in writes.map(|definition| definition.value).chain(returns) {
            if !self.meter.charge(1) {
                return None;
            }
            match value.get_inner_expression() {
                Expression::ComputedMemberExpression(member) if !member.optional => {
                    let read = self.key(&member.object, self.context(member.node_id()))?;
                    if self.resolve_table(read) != table {
                        return None;
                    }
                    reads.push((member.object.span().end, member.expression.span().start));
                }
                // The self call itself, whose value a handler returned.
                Expression::CallExpression(value) if value.span == call => (),
                Expression::NullLiteral(_)
                | Expression::BooleanLiteral(_)
                | Expression::NumericLiteral(_) => (),
                Expression::Identifier(id)
                    if id.name == "undefined" && self.symbol(id).is_none() => {}
                Expression::UnaryExpression(unary) if unary.operator.as_str() == "void" => (),
                _ => return None,
            }
        }
        reads.sort_unstable();
        (!reads.is_empty()).then_some(reads)
    }
    /// Whether every use of a table variable, or of a variable bound to it, only
    /// reads an entry or its length, and no other code can reach either.
    /// Anything else could add a handler this source does not show: passing the
    /// table to a function, or calling an entry in place, which hands the
    /// table over as `this` and, by a name such as `push`, changes it.
    fn only_indexed(&self, symbol: SymbolId, depth: u8) -> bool {
        let nodes = self.semantic.nodes();
        depth < 8
            && !self.element_writes.contains(&Key::Symbol(symbol))
            && !self.exported.contains(&symbol)
            && !self.seen_by_other_code(symbol)
            && self
                .semantic
                .scoping()
                .get_resolved_references(symbol)
                .all(|reference| {
                    let node = reference.node_id();
                    let span = nodes.get_node(node).span();
                    self.meter.charge(1)
                        && match nodes.parent_kind(node) {
                            AstKind::ComputedMemberExpression(member) => {
                                member.object.span() == span
                                    && self.only_read(nodes.parent_id(node))
                            }
                            AstKind::StaticMemberExpression(member) => {
                                member.property.name == "length"
                                    && self.only_read(nodes.parent_id(node))
                            }
                            AstKind::VariableDeclarator(declarator) => match &declarator.id {
                                BindingPattern::BindingIdentifier(id) => id
                                    .symbol_id
                                    .get()
                                    .is_some_and(|alias| self.only_indexed(alias, depth + 1)),
                                _ => false,
                            },
                            _ => false,
                        }
                })
    }
    /// Whether a member expression is read for its value, not written, deleted
    /// or called in place.
    fn only_read(&self, member: NodeId) -> bool {
        let nodes = self.semantic.nodes();
        let mut child = member;
        loop {
            let parent = nodes.parent_id(child);
            let span = nodes.get_node(child).span();
            if !self.meter.charge(1) {
                return false;
            }
            return match nodes.kind(parent) {
                AstKind::ParenthesizedExpression(_) | AstKind::ChainExpression(_) => {
                    child = parent;
                    continue;
                }
                AstKind::CallExpression(call) => call.callee.span() != span,
                AstKind::TaggedTemplateExpression(tagged) => tagged.tag.span() != span,
                AstKind::AssignmentExpression(assignment) => assignment.left.span() != span,
                AstKind::UnaryExpression(unary) => unary.operator.as_str() != "delete",
                AstKind::ForInStatement(f) => f.left.span() != span,
                AstKind::ForOfStatement(f) => f.left.span() != span,
                AstKind::UpdateExpression(_)
                | AstKind::ArrayAssignmentTarget(_)
                | AstKind::ObjectAssignmentTarget(_)
                | AstKind::AssignmentTargetRest(_)
                | AstKind::AssignmentTargetWithDefault(_)
                | AstKind::AssignmentTargetPropertyProperty(_) => false,
                _ => true,
            };
        }
    }
    /// Whether the value in an if ladder's first test is the value the whole
    /// chain selects on. The test must begin its `if`; every later test must
    /// sit in that `if` or after it in the same statement list, so none runs
    /// without it; and nothing may write the variable from the first test to
    /// the last. A write from another function could run in between, so the
    /// variable may only be written where the chain is, and not by code this
    /// source does not show. `arguments` can write a parameter.
    pub(super) fn first_test_stands_for_chain(
        &self,
        first: NodeId,
        symbol: SymbolId,
        last: Span,
    ) -> bool {
        let nodes = self.semantic.nodes();
        let start = nodes.get_node(first).span().start;
        let mut child = first;
        let statement = loop {
            let parent = nodes.parent_id(child);
            if !self.meter.charge(1) {
                return false;
            }
            match nodes.kind(parent) {
                AstKind::ParenthesizedExpression(_) => (),
                AstKind::LogicalExpression(logical)
                    if logical.left.span() == nodes.get_node(child).span() => {}
                AstKind::IfStatement(statement)
                    if statement.test.span() == nodes.get_node(child).span() =>
                {
                    break parent;
                }
                _ => return false,
            }
            child = parent;
        };
        let container = match nodes.parent_kind(statement) {
            AstKind::BlockStatement(block) => block.span,
            AstKind::FunctionBody(body) => body.span,
            AstKind::Program(program) => program.span,
            _ => nodes.get_node(statement).span(),
        };
        let function = self.context(first).function;
        last.end <= container.end
            && !self.scope_opaque(nodes.get_node(first).scope_id())
            && !self.written_by_other_code(symbol)
            && !self
                .parameter_positions
                .get(&symbol)
                .is_some_and(|(owner, _)| self.arguments_users.contains(owner))
            && self.bound(symbol).iter().all(|write| {
                self.meter.charge(1)
                    && write.function == function
                    && (write.span.end <= start || write.span.start >= last.end)
            })
    }
    /// The next-handler index of a self call `h = h(...)`. Untied, it is
    /// a chain of handler addresses. Tied to a table, each other write of
    /// the variable and each value a handler of the table returns is one
    /// alternative. A table read contributes its index; inside a handler, a
    /// parameter stands for the self call's argument, and a read repeats
    /// when the self call does.
    pub(super) fn threaded(&self, candidate: &Candidate<'a>, query: &mut Query) -> Trace<'a> {
        let mut chain = Trace::new(Source::HandlerAddress);
        chain.repeats = self.loop_id(candidate.node).is_some();
        let (AstKind::AssignmentExpression(assignment), Some(table)) =
            (self.semantic.nodes().kind(candidate.node), candidate.table)
        else {
            return chain;
        };
        let Expression::CallExpression(call) = assignment.right.get_inner_expression() else {
            return chain;
        };
        let index = |value: &'a Expression<'a>| match value.get_inner_expression() {
            Expression::ComputedMemberExpression(member)
                if self
                    .key(&member.object, self.context(member.node_id()))
                    .map(|key| self.resolve_table(key))
                    == Some(table) =>
            {
                &member.expression
            }
            value => value,
        };
        let mut best = chain;
        let context = self.context(candidate.node);
        let key = self.key(candidate.selector, context);
        let writes = key
            .and_then(|key| self.definitions.get(&key))
            .into_iter()
            .flatten()
            .filter(|definition| {
                !matches!(definition.value.get_inner_expression(), Expression::CallExpression(other) if std::ptr::eq(other.as_ref(), call.as_ref()))
            })
            .map(|definition| (definition.value, None));
        let returns = self
            .table_members
            .get(&table)
            .into_iter()
            .flatten()
            .flat_map(|function| {
                self.returns
                    .get(function)
                    .into_iter()
                    .flatten()
                    .map(move |value| (*value, Some(*function)))
            });
        for (value, handler) in writes.chain(returns) {
            if !query.step(self.meter, 0) {
                break;
            }
            let frames = handler.map(|handler| (call.as_ref(), handler));
            let mut trace = self.trace(index(value), candidate, query, 1, frames.as_slice());
            if handler.is_none()
                && !self.executes_in_loop(context.function, value.span(), candidate)
            {
                trace.repeats = false;
            }
            if (trace.repeats, priority(trace.source)) > (best.repeats, priority(best.source)) {
                best = trace;
            }
        }
        best
    }
    /// A table key followed through aliases bound once (`var t = ops`), by
    /// Oxc symbol, at most 8 links. A link with any other write, a parameter
    /// or an ambiguous `with` scope ends the chain at that alias.
    pub(super) fn resolve_table(&self, mut key: Key<'a>) -> Key<'a> {
        for _ in 0..8 {
            let Key::Symbol(symbol) = key else { break };
            let Some(&[definition]) = self.definitions.get(&key).map(Vec::as_slice) else {
                break;
            };
            if !self.meter.charge(1)
                || self.bound(symbol).len() != 1
                || self.parameters.contains(&symbol)
                || self.scope_opaque(definition.scope)
            {
                break;
            }
            let context = Context {
                this: definition.this,
                ..Context::default()
            };
            match self.key(definition.value, context) {
                Some(next) if next != key => key = next,
                _ => break,
            }
        }
        key
    }
    fn index_key(
        &self,
        expression: &'a Expression<'a>,
        context: Context,
        depth: u8,
    ) -> Option<Key<'a>> {
        if depth > 16 {
            return None;
        }
        match expression.get_inner_expression() {
            Expression::UpdateExpression(update) => self.simple_target(&update.argument, context),
            Expression::BinaryExpression(binary)
                if matches!(
                    binary.right.get_inner_expression(),
                    Expression::NumericLiteral(_)
                ) =>
            {
                self.index_key(&binary.left, context, depth + 1)
            }
            expression => self.key(expression, context),
        }
    }
    fn advances(
        &self,
        key: Key<'a>,
        candidate: &Candidate<'a>,
        arithmetic: bool,
        query: &mut Query,
    ) -> bool {
        if self.loop_span(candidate.node).is_none() {
            return false;
        }
        let context = self.context(candidate.node);
        for write in self.writes.get(&key).into_iter().flatten() {
            if !query.step(self.meter, 0) {
                return false;
            }
            if arithmetic && !write.arithmetic {
                continue;
            }
            if !write.arithmetic
                && !self
                    .definitions
                    .get(&key)
                    .into_iter()
                    .flatten()
                    .take(64)
                    .any(|definition| {
                        matches!(
                            definition.value.get_inner_expression(),
                            Expression::NumericLiteral(_)
                        )
                    })
            {
                continue;
            }
            if (write.function == context.function
                || write.function.is_some_and(|function| {
                    self.invoked_loops.get(&function).copied() == self.loop_id(candidate.node)
                }))
                && self.executes_in_loop(write.function, write.span, candidate)
            {
                return true;
            }
            if let Some((table, _)) = write
                .function
                .and_then(|function| self.table_functions.get(&function))
            {
                if candidate.table == Some(*table) {
                    return true;
                }
                // A switch's default/arms may dispatch the same table. The
                // table index is precomputed per loop rather than rescanned.
                if self
                    .loop_tables
                    .get(&self.loop_id(candidate.node).unwrap())
                    .is_some_and(|tables| tables.contains(table))
                {
                    return true;
                }
            }
        }
        false
    }
    /// The argument a followed helper call passes for a parameter, and the
    /// frames that remain outside that call.
    fn argument<'f>(
        &self,
        symbol: SymbolId,
        frames: &'f [Frame<'a>],
    ) -> Option<(&'a Expression<'a>, &'f [Frame<'a>])> {
        let &(function, position) = self.parameter_positions.get(&symbol)?;
        let at = frames.iter().rposition(|(_, frame)| *frame == function)?;
        let argument = frames[at].0.arguments.get(position)?.as_expression()?;
        Some((argument, &frames[..at]))
    }
    /// Whether a key read inside followed helpers advances in the loop. A
    /// parameter stands for its argument; a member reached through a
    /// parameter is shared with the caller, so the helper's own writes to it
    /// count too. A write to a plain parameter changes only the helper's copy.
    fn advances_through(
        &self,
        key: Key<'a>,
        candidate: &Candidate<'a>,
        arithmetic: bool,
        query: &mut Query,
        frames: &[Frame<'a>],
    ) -> Option<Key<'a>> {
        let substituted = self.substitute(key, frames);
        if let Some(caller) = substituted
            && self.advances(caller, candidate, arithmetic, query)
        {
            return Some(caller);
        }
        (matches!(key, Key::Member(..)) && substituted != Some(key))
            .then(|| self.advances(key, candidate, arithmetic, query))
            .filter(|advances| *advances)
            .map(|_| key)
    }
    /// A key read inside a followed helper, restated in its caller's terms
    /// when it names a parameter (`pc`, or `state.pc` for a `state` argument).
    fn substitute(&self, key: Key<'a>, frames: &[Frame<'a>]) -> Option<Key<'a>> {
        let (symbol, name) = match key {
            Key::Symbol(symbol) => (symbol, None),
            Key::Member(symbol, name) => (symbol, Some(name)),
            _ => return Some(key),
        };
        let Some((argument, outer)) = self.argument(symbol, frames) else {
            return Some(key);
        };
        let context = self.context(argument.node_id());
        let key = match name {
            None => self.index_key(argument, context, 0)?,
            Some(name) => self.member(argument, name, context)?,
        };
        self.substitute(key, outer)
    }
    pub(super) fn trace(
        &self,
        expression: &'a Expression<'a>,
        candidate: &Candidate<'a>,
        query: &mut Query,
        depth: u8,
        frames: &[Frame<'a>],
    ) -> Trace<'a> {
        if !query.step(self.meter, depth) {
            return Trace::new(Source::Unknown);
        }
        let expression = expression.get_inner_expression();
        // Each expression resolves `this` and its function where it is
        // written, which inside a followed helper is the helper.
        let context = self.context(expression.node_id());
        match expression {
            Expression::NumericLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_) => Trace::new(Source::Constant),
            Expression::Identifier(identifier) => {
                let Some(symbol) = self.symbol(identifier) else {
                    return Trace::new(Source::Unknown);
                };
                if let Some((argument, outer)) = self.argument(symbol, frames) {
                    return self.trace(argument, candidate, query, depth + 1, outer);
                }
                let mut best = Trace::new(if self.parameters.contains(&symbol) {
                    Source::CallArgument
                } else {
                    Source::Unknown
                });
                for definition in self
                    .definitions
                    .get(&Key::Symbol(symbol))
                    .into_iter()
                    .flatten()
                {
                    if !query.step(self.meter, depth) {
                        break;
                    }
                    // An in-place coercion keeps the parameter's source. A
                    // self reference is not another traversal of all writes.
                    if let Expression::BinaryExpression(binary) =
                        definition.value.get_inner_expression()
                        && self.key(&binary.left, context) == Some(Key::Symbol(symbol))
                    {
                        continue;
                    }
                    let mut trace =
                        self.trace(definition.value, candidate, query, depth + 1, frames);
                    trace.anchor = trace
                        .anchor
                        .filter(|_| trace.helper)
                        .or(Some(definition.at));
                    if !self.executes_in_loop(
                        definition.function,
                        definition.value.span(),
                        candidate,
                    ) || definition.function != context.function
                    {
                        trace.repeats = false;
                    }
                    if (trace.repeats, priority(trace.source))
                        > (best.repeats, priority(best.source))
                    {
                        best = trace;
                    }
                }
                best
            }
            Expression::ComputedMemberExpression(member) => self.read(
                &member.object,
                &member.expression,
                expression.span(),
                candidate,
                query,
                depth,
                None,
                frames,
            ),
            Expression::StaticMemberExpression(_) => {
                let mut trace = Trace::new(Source::FrameSlot);
                if let Some(key) = self.key(expression, context) {
                    trace.repeats = self
                        .advances_through(key, candidate, true, query, frames)
                        .is_some();
                }
                trace.anchor = Some(expression.span().start);
                trace
            }
            Expression::CallExpression(call) => {
                if let Expression::StaticMemberExpression(member) =
                    call.callee.get_inner_expression()
                    && ACCESSORS.contains(&member.property.name.as_str())
                    && let Some(index) = call.arguments.first().and_then(Argument::as_expression)
                {
                    let text = matches!(
                        member.property.name.as_str(),
                        "charCodeAt" | "charAt" | "codePointAt"
                    )
                    .then_some("string");
                    self.read(
                        &member.object,
                        index,
                        call.span,
                        candidate,
                        query,
                        depth,
                        text,
                        frames,
                    )
                } else if frames.len() < MAX_HELPER_FRAMES
                    && let Some(helper) = self.helper(&call.callee, context)
                {
                    // The value a statically bound helper returns. Each
                    // returned expression is one alternative, as each write
                    // of a variable is.
                    let mut inner = frames.to_vec();
                    inner.push((call, helper));
                    let mut best = Trace::new(Source::Unknown);
                    for value in self.returns.get(&helper).into_iter().flatten() {
                        if !query.step(self.meter, depth) {
                            break;
                        }
                        let mut trace = self.trace(value, candidate, query, depth + 1, &inner);
                        trace.helper = trace.source != Source::Unknown;
                        if (trace.repeats, priority(trace.source))
                            > (best.repeats, priority(best.source))
                        {
                            best = trace;
                        }
                    }
                    best
                } else {
                    Trace::new(Source::Unknown)
                }
            }
            Expression::BinaryExpression(binary) => {
                let left = self.trace(&binary.left, candidate, query, depth + 1, frames);
                let right = self.trace(&binary.right, candidate, query, depth + 1, frames);
                if (left.repeats, priority(left.source)) >= (right.repeats, priority(right.source))
                {
                    left
                } else {
                    right
                }
            }
            Expression::UnaryExpression(unary) => {
                self.trace(&unary.argument, candidate, query, depth + 1, frames)
            }
            Expression::AssignmentExpression(a) => {
                self.trace(&a.right, candidate, query, depth + 1, frames)
            }
            Expression::SequenceExpression(sequence) => sequence.expressions.last().map_or_else(
                || Trace::new(Source::Unknown),
                |value| self.trace(value, candidate, query, depth + 1, frames),
            ),
            Expression::UpdateExpression(update) => {
                let mut trace = Trace::new(Source::Constant);
                if let Some(key) = self.simple_target(&update.argument, context) {
                    trace.repeats = self
                        .advances_through(key, candidate, true, query, frames)
                        .is_some();
                }
                trace
            }
            _ => Trace::new(Source::Unknown),
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn read(
        &self,
        buffer: &'a Expression<'a>,
        index: &'a Expression<'a>,
        span: Span,
        candidate: &Candidate<'a>,
        query: &mut Query,
        depth: u8,
        buffer_kind: Option<&'static str>,
        frames: &[Frame<'a>],
    ) -> Trace<'a> {
        let context = self.context(index.node_id());
        if let Some(key) = self.index_key(index, context, 0).and_then(|key| {
            self.advances_through(
                key,
                candidate,
                !matches!(key, Key::Symbol(_)),
                query,
                frames,
            )
        }) {
            let mut trace = Trace::new(if matches!(key, Key::Symbol(_)) {
                Source::CursorIndex
            } else {
                Source::FrameSlot
            });
            // A read inside a followed helper repeats when the outermost
            // followed call does.
            trace.repeats = match frames.first() {
                Some((call, _)) => self.executes_in_loop(
                    self.context(call.node_id()).function,
                    call.span,
                    candidate,
                ),
                None => self.executes_in_loop(context.function, span, candidate),
            };
            trace.anchor = Some(span.start);
            trace.position = Some(key);
            let buffer = match buffer.get_inner_expression() {
                Expression::Identifier(id) => self
                    .symbol(id)
                    .and_then(|symbol| self.argument(symbol, frames))
                    .map_or(buffer, |(argument, _)| argument),
                _ => buffer,
            };
            let context = self.context(buffer.node_id());
            trace.buffer = self.key(buffer, context);
            trace.buffer_kind = buffer_kind.or_else(|| self.buffer_kind(buffer, context));
            return trace;
        }
        let mut trace = self.trace(index, candidate, query, depth + 1, frames);
        if trace.source.cursor_like() {
            trace.lookup = true;
        }
        trace
    }
    fn buffer_kind(&self, buffer: &'a Expression<'a>, context: Context) -> Option<&'static str> {
        if matches!(buffer.get_inner_expression(), Expression::Identifier(id) if id.name == "arguments")
        {
            return Some("arguments");
        }
        let kind = |value: &Expression<'a>| match value.get_inner_expression() {
            Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => "string",
            Expression::ArrayExpression(_) => "array",
            Expression::NewExpression(new) if matches!(new.callee.get_inner_expression(), Expression::Identifier(id) if matches!(id.name.as_str(), "Uint8Array" | "Int8Array" | "Uint8ClampedArray" | "Uint16Array" | "Int16Array" | "Uint32Array" | "Int32Array")) => {
                "typed-array"
            }
            _ => "unknown",
        };
        let direct = kind(buffer);
        if direct != "unknown" {
            return Some(direct);
        }
        let Some(key) = self.key(buffer, context) else {
            return Some("unknown");
        };
        let Some(definitions) = self.definitions.get(&key) else {
            return Some("unknown");
        };
        let mut value = None;
        for definition in definitions.iter().take(64) {
            self.meter.charge(1);
            let current = kind(definition.value);
            if value.is_some_and(|previous| previous != current) {
                return Some("unknown");
            }
            value = Some(current);
        }
        if definitions.len() > 64 {
            Some("unknown")
        } else {
            value.or(Some("unknown"))
        }
    }
    pub(super) fn stable(&self, key: Key<'a>, at: u32, scope: ScopeId) -> Result<(), Refusal> {
        let single_definition = self
            .definitions
            .get(&key)
            .is_some_and(|definitions| definitions.len() == 1 && definitions[0].at == at);
        let single_write = match key {
            Key::Symbol(symbol) => self.bound(symbol).len() == 1,
            Key::Member(symbol, _) => {
                self.bound(symbol).len() <= 1 && self.member_write_counts.get(&key) == Some(&1)
            }
            Key::This(owner, _) => {
                self.member_write_counts.get(&key) == Some(&1)
                    && self
                        .definitions
                        .get(&key)
                        .is_some_and(|definitions| definitions[0].function == Some(owner))
            }
            Key::Slot(_, _) => false,
        };
        if !self.scope_opaque(scope)
            && single_definition
            && single_write
            && !self.element_writes.contains(&key)
        {
            Ok(())
        } else {
            Err(Refusal::Binding)
        }
    }
    pub(super) fn bounded(
        &self,
        expression: &'a Expression<'a>,
        candidate: &Candidate<'a>,
        depth: u8,
    ) -> bool {
        if depth > 8 || !self.meter.charge(1) {
            return false;
        }
        let context = self.context(candidate.node);
        let Some(loop_id) = self.loop_id(candidate.node) else {
            return false;
        };
        let test = match self.semantic.nodes().kind(loop_id) {
            AstKind::WhileStatement(node) => Some(&node.test),
            AstKind::DoWhileStatement(node) => Some(&node.test),
            AstKind::ForStatement(node) => node.test.as_ref(),
            _ => None,
        };
        let Some(Expression::BinaryExpression(test)) = test.map(Expression::get_inner_expression)
        else {
            return false;
        };
        let (cursor, length) = match test.operator.as_str() {
            "<" | "<=" => (&test.left, &test.right),
            ">" | ">=" => (&test.right, &test.left),
            _ => return false,
        };
        let Expression::StaticMemberExpression(length) = length.get_inner_expression() else {
            return false;
        };
        if length.property.name != "length" {
            return false;
        }
        let expression = expression.get_inner_expression();
        if let Expression::ComputedMemberExpression(read) = expression {
            return self.key(cursor, context).is_some()
                && self.key(cursor, context) == self.index_key(&read.expression, context, 0)
                && self.key(&read.object, context).is_some()
                && self.key(&read.object, context) == self.key(&length.object, context);
        }
        if let Expression::Identifier(identifier) = expression
            && let Some(key) = self.symbol(identifier).map(Key::Symbol)
        {
            return self
                .definitions
                .get(&key)
                .into_iter()
                .flatten()
                .take(4)
                .any(|definition| self.bounded(definition.value, candidate, depth + 1));
        }
        false
    }
}
