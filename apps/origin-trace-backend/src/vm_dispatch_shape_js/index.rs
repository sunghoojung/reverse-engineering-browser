//! The single AST pass that indexes one parsed source: bindings, writes,
//! object owners, loops and the dispatch candidates later traced.
use super::{Candidate, Context, Facts, Key, Kind, Meter, Probe, Write};
use oxc_ast::{AstKind, ast::*};
use oxc_semantic::Semantic;
use oxc_span::GetSpan;
use oxc_syntax::{node::NodeId, symbol::SymbolId};
use std::collections::{HashMap, HashSet};

impl<'s, 'a> Facts<'s, 'a> {
    pub(super) fn index(semantic: &'s Semantic<'a>, meter: &'s Meter) -> Self {
        let nodes = semantic.nodes();
        let scoping = semantic.scoping();
        let mut aliased = Vec::new();
        let mut facts = Self {
            semantic,
            meter,
            contexts: vec![Context::default(); nodes.len()],
            opaque: vec![false; scoping.scopes_len()],
            definitions: HashMap::new(),
            constant_definitions: HashSet::new(),
            writes: HashMap::new(),
            parameters: HashSet::new(),
            changed_symbols: HashSet::new(),
            bound: HashMap::new(),
            exported: HashSet::new(),
            eval_scopes: HashSet::new(),
            arguments_users: HashSet::new(),
            loop_tables: HashMap::new(),
            invoked_loops: HashMap::new(),
            table_functions: HashMap::new(),
            table_members: HashMap::new(),
            member_write_counts: HashMap::new(),
            objects: HashMap::new(),
            element_writes: HashSet::new(),
            returns: HashMap::new(),
            parameter_positions: HashMap::new(),
            helpers: HashMap::new(),
            methods: HashMap::new(),
            method_owners: HashMap::new(),
            member_names_written: HashSet::new(),
            extended: HashSet::new(),
            opaque_extends: false,
            this_computed_write: false,
            candidates: Vec::new(),
            reads: HashMap::new(),
            helper_calls: Vec::new(),
        };
        // Scope IDs and node IDs are preorder. Inherited facts take one lookup,
        // including at thousands of nested functions, never an ancestor walk.
        for scope in scoping.scope_descendants_from_root() {
            let flags = scoping.scope_flags(scope);
            facts.opaque[scope.index()] = flags.is_with()
                || scoping
                    .scope_parent_id(scope)
                    .is_some_and(|parent| facts.opaque[parent.index()]);
        }
        for node in nodes.iter() {
            let id = node.id();
            let mut context = if id.index() == 0 {
                Context::default()
            } else {
                facts.context(nodes.parent_id(id))
            };
            match node.kind() {
                AstKind::Function(_) => {
                    context.function = Some(id);
                    context.this = Some(id);
                    context.loop_id = None;
                    context.parameter = false;
                }
                AstKind::ArrowFunctionExpression(_) => {
                    context.function = Some(id);
                    context.loop_id = None;
                    context.parameter = false;
                }
                AstKind::Class(_) => {
                    context.this = None;
                    context.loop_id = None;
                }
                AstKind::FormalParameters(_) => context.parameter = true,
                AstKind::WhileStatement(_)
                | AstKind::ForStatement(_)
                | AstKind::DoWhileStatement(_)
                | AstKind::ForInStatement(_)
                | AstKind::ForOfStatement(_) => context.loop_id = Some(id),
                _ => (),
            }
            facts.contexts[id.index()] = context;
            if !meter.charge(8) {
                break;
            }
            match node.kind() {
                AstKind::IdentifierReference(reference) => {
                    if let Some(reference_id) = reference.reference_id.get() {
                        let reference = scoping.get_reference(reference_id);
                        if reference.is_write()
                            && let Some(symbol) = reference.symbol_id()
                        {
                            facts.changed_symbols.insert(symbol);
                            facts.bind(symbol, node.kind().span(), context.function);
                        }
                    }
                    if reference.name == "arguments"
                        && let Some(function) = context.this
                    {
                        facts.arguments_users.insert(function);
                    }
                }
                AstKind::Function(function) if function.is_declaration() => {
                    if let Some(symbol) = function.id.as_ref().and_then(|id| id.symbol_id.get()) {
                        let outer = facts.context(nodes.parent_id(id)).function;
                        facts.bind(symbol, function.span, outer);
                    }
                }
                AstKind::CatchParameter(parameter) => {
                    for binding in parameter.pattern.get_binding_identifiers() {
                        if let Some(symbol) = binding.symbol_id.get() {
                            facts.bind(symbol, parameter.span, context.function);
                        }
                    }
                }
                AstKind::BindingIdentifier(binding) if context.parameter => {
                    if let Some(symbol) = binding.symbol_id.get() {
                        facts.parameters.insert(symbol);
                    }
                }
                AstKind::VariableDeclarator(d) => {
                    let declaration = nodes.parent_id(id);
                    let head = match nodes.parent_kind(declaration) {
                        AstKind::ForInStatement(f) => {
                            f.left.span() == nodes.kind(declaration).span()
                        }
                        AstKind::ForOfStatement(f) => {
                            f.left.span() == nodes.kind(declaration).span()
                        }
                        _ => false,
                    };
                    let exported = matches!(
                        nodes.parent_kind(declaration),
                        AstKind::ExportDeclaration(_)
                    );
                    for binding in d.id.get_binding_identifiers() {
                        let Some(symbol) = binding.symbol_id.get() else {
                            continue;
                        };
                        if exported {
                            facts.exported.insert(symbol);
                        }
                        if d.init.is_none() && !head {
                            continue;
                        }
                        facts.changed_symbols.insert(symbol);
                        facts.bind(symbol, d.span, context.function);
                        if !matches!(nodes.kind(declaration), AstKind::VariableDeclaration(list) if list.kind == VariableDeclarationKind::Var)
                        {
                            continue;
                        }
                        // `var x = 1` where a catch parameter is also `x`
                        // writes that parameter.
                        for scope in scoping.scope_ancestors(node.scope_id()) {
                            if !meter.charge(1) || scoping.scope_flags(scope).is_var() {
                                break;
                            }
                            if let Some(shadow) = scoping.get_binding(scope, binding.name)
                                && shadow != symbol
                            {
                                facts.bind(shadow, d.span, context.function);
                            }
                        }
                    }
                    if let (BindingPattern::BindingIdentifier(binding), Some(value)) =
                        (&d.id, &d.init)
                        && let Some(symbol) = binding.symbol_id.get()
                    {
                        facts.add_definition(
                            Key::Symbol(symbol),
                            value,
                            d.span.start,
                            context,
                            node.scope_id(),
                        );
                    }
                }
                AstKind::AssignmentExpression(a) => {
                    if let Some(key) = facts.target(&a.left, context) {
                        let arithmetic = a.operator.as_str() != "="
                            || matches!(a.right.get_inner_expression(), Expression::BinaryExpression(binary) if matches!(binary.operator.as_str(), "+" | "-") && facts.key(&binary.left, context) == Some(key));
                        let fixed = |value: &Expression| {
                            matches!(value.get_inner_expression(), Expression::NumericLiteral(_))
                        };
                        let step = match a.operator.as_str() {
                            "+=" | "-=" => fixed(&a.right),
                            "=" => {
                                matches!(a.right.get_inner_expression(), Expression::BinaryExpression(binary)
                                if matches!(binary.operator.as_str(), "+" | "-")
                                    && facts.key(&binary.left, context) == Some(key)
                                    && fixed(&binary.right))
                            }
                            _ => false,
                        };
                        facts.writes.entry(key).or_default().push(Write {
                            span: a.span,
                            function: context.function,
                            arithmetic,
                            step,
                        });
                        if a.operator.as_str() == "=" {
                            facts.add_definition(
                                key,
                                &a.right,
                                a.span.start,
                                context,
                                node.scope_id(),
                            );
                        }
                    }
                }
                AstKind::UpdateExpression(update) => {
                    if let Some(key) = facts.simple_target(&update.argument, context) {
                        facts.writes.entry(key).or_default().push(Write {
                            span: update.span,
                            function: context.function,
                            arithmetic: true,
                            step: true,
                        });
                    }
                }
                AstKind::ObjectExpression(object) => {
                    if let Some(owner) = facts.object_owner(id) {
                        facts.objects.insert(object.node_id.get(), owner);
                    }
                }
                AstKind::ArrayExpression(array) => {
                    if let Some(owner) = facts.object_owner(id) {
                        facts.objects.insert(array.node_id.get(), owner);
                    }
                }
                AstKind::CallExpression(call) => {
                    if let Expression::StaticMemberExpression(member) =
                        call.callee.get_inner_expression()
                        && super::trace::ACCESSORS.contains(&member.property.name.as_str())
                        && let Some(key) = facts.key(&member.object, context)
                    {
                        facts.reads.entry(key).or_default().push(id);
                    }
                    if !call.optional
                        && matches!(call.callee.get_inner_expression(), Expression::Identifier(id) if id.name == "eval")
                    {
                        for scope in scoping.scope_ancestors(node.scope_id()) {
                            if !meter.charge(1) || !facts.eval_scopes.insert(scope) {
                                break;
                            }
                        }
                    }
                    if let Expression::StaticMemberExpression(member) =
                        call.callee.get_inner_expression()
                        && matches!(
                            member.property.name.as_str(),
                            "splice"
                                | "shift"
                                | "unshift"
                                | "reverse"
                                | "sort"
                                | "copyWithin"
                                | "fill"
                        )
                        && let Some(key) = facts.key(&member.object, context)
                    {
                        facts.element_writes.insert(key);
                    }
                    let mut optional = call.optional;
                    let callee = match call.callee.get_inner_expression() {
                        Expression::StaticMemberExpression(member)
                            if matches!(member.property.name.as_str(), "call" | "apply") =>
                        {
                            optional |= member.optional;
                            member.object.get_inner_expression()
                        }
                        other => other,
                    };
                    if let Expression::ComputedMemberExpression(member) = callee {
                        facts.candidates.push(Candidate {
                            node: id,
                            selector: &member.expression,
                            table: facts.key(&member.object, context),
                            kind: Kind::HandlerTable,
                            instruction: "indexed call",
                            arms: None,
                            strings: false,
                            tests: Vec::new(),
                            probe: if optional || member.optional {
                                Probe::Optional
                            } else {
                                Probe::Member {
                                    object_end: member.object.span().end,
                                    key_start: member.expression.span().start,
                                }
                            },
                        });
                    } else if let Expression::Identifier(callee) = callee
                        && let Some(symbol) = facts.symbol(callee)
                    {
                        aliased.push((id, symbol));
                    }
                }
                AstKind::ComputedMemberExpression(member) => {
                    let parent = nodes.parent_kind(id);
                    let target = matches!(parent, AstKind::AssignmentExpression(a) if a.left.span() == member.span);
                    if !target && let Some(key) = facts.key(&member.object, context) {
                        facts.reads.entry(key).or_default().push(id);
                    }
                }
                AstKind::ReturnStatement(statement) => {
                    if let (Some(value), Some(function)) = (&statement.argument, context.function) {
                        facts.returns.entry(function).or_default().push(value);
                    }
                }
                AstKind::ArrowFunctionExpression(arrow) => {
                    if let Some(value) = arrow.get_expression() {
                        facts.returns.entry(id).or_default().push(value);
                    }
                }
                AstKind::FormalParameters(parameters) => {
                    if let Some(function) = context.function {
                        for (position, parameter) in parameters.items.iter().enumerate() {
                            if let BindingPattern::BindingIdentifier(binding) = &parameter.pattern
                                && let Some(symbol) = binding.symbol_id.get()
                            {
                                facts
                                    .parameter_positions
                                    .insert(symbol, (function, position));
                            }
                        }
                    }
                }
                AstKind::Class(class) => {
                    if class.is_declaration()
                        && let Some(symbol) = class.id.as_ref().and_then(|id| id.symbol_id.get())
                    {
                        facts.bind(symbol, class.span, context.function);
                    }
                    if let Some(heritage) = &class.heritage {
                        match heritage.expression.get_inner_expression() {
                            Expression::Identifier(id) => {
                                if let Some(symbol) = facts.symbol(id) {
                                    facts.extended.insert(symbol);
                                }
                            }
                            _ => facts.opaque_extends = true,
                        }
                    }
                }
                AstKind::MethodDefinition(method) => {
                    let container = nodes.parent_id(id);
                    if let Some(std::borrow::Cow::Borrowed(name)) = method
                        .key
                        .static_name()
                        .and_then(|name| name.into_cow_str())
                        && !method.computed
                    {
                        let plain = method.kind == MethodDefinitionKind::Method && !method.r#static;
                        let class = match nodes.parent_kind(container) {
                            AstKind::Class(class) => class
                                .id
                                .as_ref()
                                .and_then(|id| id.symbol_id.get())
                                .or_else(|| match nodes.parent_kind(nodes.parent_id(container)) {
                                    AstKind::VariableDeclarator(declarator) => {
                                        match &declarator.id {
                                            BindingPattern::BindingIdentifier(id) => {
                                                id.symbol_id.get()
                                            }
                                            _ => None,
                                        }
                                    }
                                    _ => None,
                                }),
                            _ => None,
                        };
                        let function = method.value.node_id.get();
                        let defined = facts.methods.contains_key(&(container, name));
                        facts
                            .methods
                            .insert((container, name), (plain && !defined).then_some(function));
                        if plain {
                            facts.method_owners.insert(function, (container, class));
                        }
                    }
                }
                AstKind::ObjectProperty(property) => {
                    if !property.computed
                        && let Some(std::borrow::Cow::Borrowed(name)) = property
                            .key
                            .static_name()
                            .and_then(|name| name.into_cow_str())
                    {
                        let container = nodes.parent_id(id);
                        // An arrow's `this` is lexical, never the object.
                        let function = match &property.value {
                            Expression::FunctionExpression(function)
                                if property.kind == PropertyKind::Init =>
                            {
                                Some(function.node_id.get())
                            }
                            _ => None,
                        };
                        let defined = facts.methods.contains_key(&(container, name));
                        facts
                            .methods
                            .insert((container, name), function.filter(|_| !defined));
                        if let Some(function) = function {
                            facts.method_owners.insert(function, (container, None));
                        }
                    }
                }
                AstKind::PropertyDefinition(property) => {
                    // A field replaces a prototype method on every instance.
                    if let Some(std::borrow::Cow::Borrowed(name)) = property
                        .key
                        .static_name()
                        .and_then(|name| name.into_cow_str())
                    {
                        facts.methods.insert((nodes.parent_id(id), name), None);
                    }
                }
                AstKind::SwitchStatement(switch) => {
                    facts.candidates.push(Candidate {
                        node: id,
                        selector: &switch.discriminant,
                        table: None,
                        kind: Kind::SwitchOnValue,
                        instruction: "switch",
                        arms: Some(switch.cases.len() as u64),
                        strings: switch
                            .cases
                            .iter()
                            .any(|case| matches!(case.test, Some(Expression::StringLiteral(_)))),
                        tests: Vec::new(),
                        probe: Probe::Switch,
                    });
                }
                _ => (),
            }
        }
        // Count only writes to this exact resolved receiver and static key.
        // This also includes destructuring, loop targets and deletes, whose
        // member targets are not direct AssignmentExpression children.
        for node in nodes.iter() {
            if !meter.charge(1) {
                break;
            }
            if let AstKind::ComputedMemberExpression(member) = node.kind()
                && matches!(
                    nodes.parent_kind(node.id()),
                    AstKind::AssignmentExpression(_)
                        | AstKind::UpdateExpression(_)
                        | AstKind::UnaryExpression(_)
                        | AstKind::ArrayAssignmentTarget(_)
                        | AstKind::AssignmentTargetRest(_)
                        | AstKind::AssignmentTargetWithDefault(_)
                        | AstKind::AssignmentTargetPropertyProperty(_)
                        | AstKind::ForInStatement(_)
                        | AstKind::ForOfStatement(_)
                )
                && let Some(key) = facts.key(&member.object, facts.context(node.id()))
            {
                let write = match nodes.parent_kind(node.id()) {
                    AstKind::AssignmentExpression(a) => a.left.span() == member.span,
                    AstKind::UnaryExpression(u) => u.operator.as_str() == "delete",
                    AstKind::ForInStatement(f) => f.left.span() == member.span,
                    AstKind::ForOfStatement(f) => f.left.span() == member.span,
                    _ => true,
                };
                if write {
                    facts.element_writes.insert(key);
                }
            }
            if let AstKind::ComputedMemberExpression(member) = node.kind()
                && matches!(
                    member.object.get_inner_expression(),
                    Expression::ThisExpression(_)
                )
                && match nodes.parent_kind(node.id()) {
                    AstKind::AssignmentExpression(a) => a.left.span() == member.span,
                    AstKind::UpdateExpression(_) => true,
                    AstKind::UnaryExpression(u) => u.operator.as_str() == "delete",
                    _ => false,
                }
            {
                facts.this_computed_write = true;
            }
            if let AstKind::StaticMemberExpression(member) = node.kind()
                && matches!(
                    nodes.parent_kind(node.id()),
                    AstKind::AssignmentExpression(_)
                        | AstKind::UpdateExpression(_)
                        | AstKind::UnaryExpression(_)
                        | AstKind::ArrayAssignmentTarget(_)
                        | AstKind::AssignmentTargetRest(_)
                        | AstKind::AssignmentTargetWithDefault(_)
                        | AstKind::AssignmentTargetPropertyProperty(_)
                        | AstKind::ForInStatement(_)
                        | AstKind::ForOfStatement(_)
                )
                && let Some(key) = facts.member(
                    &member.object,
                    member.property.name.as_str(),
                    facts.context(node.id()),
                )
            {
                // A member read on an assignment's right is not a write.
                let write = match nodes.parent_kind(node.id()) {
                    AstKind::AssignmentExpression(a) => a.left.span() == member.span,
                    AstKind::UnaryExpression(u) => u.operator.as_str() == "delete",
                    AstKind::ForInStatement(f) => f.left.span() == member.span,
                    AstKind::ForOfStatement(f) => f.left.span() == member.span,
                    _ => true,
                };
                if write {
                    *facts.member_write_counts.entry(key).or_default() += 1;
                }
            }
            if let AstKind::StaticMemberExpression(member) = node.kind()
                && match nodes.parent_kind(node.id()) {
                    AstKind::AssignmentExpression(a) => a.left.span() == member.span,
                    AstKind::UpdateExpression(_)
                    | AstKind::ArrayAssignmentTarget(_)
                    | AstKind::AssignmentTargetRest(_)
                    | AstKind::AssignmentTargetWithDefault(_)
                    | AstKind::AssignmentTargetPropertyProperty(_) => true,
                    AstKind::UnaryExpression(u) => u.operator.as_str() == "delete",
                    AstKind::ForInStatement(f) => f.left.span() == member.span,
                    AstKind::ForOfStatement(f) => f.left.span() == member.span,
                    _ => false,
                }
            {
                facts
                    .member_names_written
                    .insert(member.property.name.as_str());
            }
        }
        // Annex B block functions can copy into an existing var binding at
        // runtime. Oxc resolves the block and outer references correctly, but
        // this implicit assignment has no IdentifierReference write node.
        // It comes before the first question about a binding's writes.
        // The hoist preflight bounds all ancestor work in this pass.
        for node in nodes.iter() {
            let AstKind::Function(function) = node.kind() else {
                continue;
            };
            if !function.is_declaration()
                || function.r#async
                || function.generator
                || scoping.scope_flags(node.scope_id()).is_strict_mode()
                || matches!(
                    nodes.parent_kind(node.id()),
                    AstKind::Program(_) | AstKind::FunctionBody(_)
                )
            {
                continue;
            }
            let Some(id) = &function.id else { continue };
            let function_span = function.span;
            for scope in scoping.scope_ancestors(node.scope_id()) {
                if !meter.charge(1) {
                    break;
                }
                if scoping.scope_flags(scope).is_var() {
                    if let Some(symbol) = scoping.get_binding(scope, id.name) {
                        let flags = scoping.symbol_flags(symbol);
                        if flags.is_function_scoped_declaration() || flags.is_function() {
                            facts.changed_symbols.insert(symbol);
                            let function = facts.context(nodes.parent_id(node.id())).function;
                            facts.bind(symbol, function_span, function);
                        }
                    }
                    break;
                }
                // An intervening lexical declaration suppresses Annex B. A
                // simple catch parameter does not.
                if scope != node.scope_id()
                    && scoping
                        .get_binding(scope, id.name)
                        .is_some_and(|symbol| !scoping.symbol_flags(symbol).is_catch_variable())
                {
                    break;
                }
            }
        }
        let mut comparisons = HashMap::<
            (Option<NodeId>, Option<NodeId>, SymbolId),
            (Vec<NodeId>, &Expression<'a>, HashSet<u64>, Span),
        >::new();
        for node in nodes.iter() {
            if !meter.charge(1) {
                break;
            }
            match node.kind() {
                AstKind::BinaryExpression(binary)
                    if matches!(binary.operator.as_str(), "==" | "===") =>
                {
                    let pair = match (
                        binary.left.get_inner_expression(),
                        binary.right.get_inner_expression(),
                    ) {
                        (Expression::Identifier(id), Expression::NumericLiteral(value)) => {
                            Some((id, &binary.left, value.value))
                        }
                        (Expression::NumericLiteral(value), Expression::Identifier(id)) => {
                            Some((id, &binary.right, value.value))
                        }
                        _ => None,
                    };
                    if let Some((id, expression, value)) = pair
                        && value.fract() == 0.0
                        && let Some(symbol) = facts.symbol(id)
                    {
                        let context = facts.context(node.id());
                        let group = comparisons
                            .entry((context.function, context.loop_id, symbol))
                            .or_insert_with(|| {
                                (Vec::new(), expression, HashSet::new(), binary.span)
                            });
                        group.0.push(node.id());
                        group.2.insert(value.to_bits());
                        group.3 = binary.span;
                    }
                }
                AstKind::AssignmentExpression(assignment)
                    if assignment.operator.as_str() == "=" =>
                {
                    let context = facts.context(node.id());
                    if let Expression::CallExpression(call) =
                        assignment.right.get_inner_expression()
                        && let Some(key) = facts.target(&assignment.left, context)
                        && Some(key) == facts.key(&call.callee, context)
                    {
                        let table = facts.threaded_table(key, call);
                        facts.candidates.push(Candidate {
                            node: node.id(),
                            selector: &call.callee,
                            table,
                            kind: Kind::Threaded,
                            instruction: "self call",
                            arms: None,
                            strings: false,
                            tests: Vec::new(),
                            probe: Probe::SelfCall,
                        });
                    }
                }
                _ => (),
            }
        }
        for ((_, _, symbol), (tests, selector, constants, last)) in comparisons {
            if constants.len() >= crate::vm::dispatch_shape::MIN_COMPARE_ARMS {
                let node = tests[0];
                let probe = if facts.first_test_stands_for_chain(node, symbol, last) {
                    Probe::Compare(selector.get_inner_expression().span().start)
                } else {
                    Probe::Unobservable
                };
                facts.candidates.push(Candidate {
                    node,
                    selector,
                    table: None,
                    kind: Kind::CompareChain,
                    instruction: "if ladder",
                    arms: Some(constants.len() as u64),
                    strings: false,
                    tests,
                    probe,
                });
            }
        }
        // A call through a temporary bound once to an indexed table read
        // (`const h = t[op]; h(s)`) dispatches that table like `t[op](s)`.
        // The read must be in the calling function, so its loop is the call's.
        for (node, symbol) in aliased {
            if !meter.charge(1) {
                break;
            }
            let key = Key::Symbol(symbol);
            let context = facts.context(node);
            let Some(&[definition]) = facts.definitions.get(&key).map(Vec::as_slice) else {
                continue;
            };
            if facts.bound(symbol).len() != 1
                || facts.parameters.contains(&symbol)
                || definition.function != context.function
                || facts.scope_opaque(definition.scope)
            {
                continue;
            }
            let Expression::ComputedMemberExpression(member) =
                definition.value.get_inner_expression()
            else {
                continue;
            };
            let table = facts.key(
                &member.object,
                Context {
                    this: definition.this,
                    ..context
                },
            );
            facts.candidates.push(Candidate {
                node,
                selector: &member.expression,
                table,
                kind: Kind::HandlerTable,
                instruction: "aliased call",
                arms: None,
                strings: false,
                tests: Vec::new(),
                // The call has read its temporary before its arguments run, so
                // a read inside them picks a later call's handler.
                probe: if member.optional {
                    Probe::Optional
                } else if facts.written_by_other_code(symbol)
                    || nodes
                        .get_node(node)
                        .span()
                        .contains_inclusive(definition.value.span())
                {
                    Probe::Unobservable
                } else {
                    Probe::Member {
                        object_end: member.object.span().end,
                        key_start: member.expression.span().start,
                    }
                },
            });
        }
        let resolved = facts
            .candidates
            .iter()
            .map(|candidate| candidate.table.map(|table| facts.resolve_table(table)))
            .collect::<Vec<_>>();
        for (candidate, table) in facts.candidates.iter_mut().zip(resolved) {
            candidate.table = table;
        }
        // Each function stored directly in a table is associated once. Writes
        // in these functions can advance that table's selector cursor.
        for node in nodes.iter() {
            if !meter.charge(1) {
                break;
            }
            if matches!(
                node.kind(),
                AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)
            ) {
                let parent = nodes.parent_id(node.id());
                let literal = match nodes.kind(parent) {
                    AstKind::ObjectProperty(_) => nodes.parent_id(parent),
                    AstKind::ArrayExpression(_) => parent,
                    _ => continue,
                };
                if let Some(&(key, _, _)) = facts.objects.get(&literal) {
                    facts.table_functions.insert(node.id(), (key, literal));
                    facts.table_members.entry(key).or_default().push(node.id());
                }
            }
        }
        // Statically bound helpers: unreassigned function declarations, and
        // variables bound once to a function or arrow.
        for node in nodes.iter() {
            if !meter.charge(1) {
                break;
            }
            if let AstKind::Function(function) = node.kind()
                && let Some(id) = &function.id
                && let Some(symbol) = id.symbol_id.get()
                && !facts.changed_symbols.contains(&symbol)
            {
                facts.helpers.insert(symbol, node.id());
            }
        }
        let bound = facts
            .definitions
            .iter()
            .filter_map(|(key, definitions)| match (key, definitions.as_slice()) {
                (Key::Symbol(symbol), [definition])
                    if facts.bound(*symbol).len() == 1
                        && !facts.scope_opaque(definition.scope)
                        && matches!(
                            definition.value.get_inner_expression(),
                            Expression::FunctionExpression(_)
                                | Expression::ArrowFunctionExpression(_)
                        ) =>
                {
                    Some((*symbol, definition.value.get_inner_expression().node_id()))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        meter.charge(facts.definitions.len() as u64);
        facts.helpers.extend(bound);
        // Follow statically bound helper calls, at most 16 edges. This lets a
        // step function's dispatch, and a fetch helper's cursor writes,
        // inherit the invoking loop without rewalking bodies or following
        // unknown call targets.
        let mut calls = Vec::new();
        for node in nodes.iter() {
            if !meter.charge(1) {
                break;
            }
            if let AstKind::CallExpression(call) = node.kind()
                && let Some(function) = facts.helper(&call.callee, facts.context(node.id()))
            {
                calls.push((node.id(), function));
            }
        }
        // A table's own handler that dispatches it again outside any loop
        // threads to the next handler, directly or through a helper it calls
        // (a shared `next()`). The table literal is the cycle that repeats
        // it, so the handler, and through it that helper, inherit it as
        // their loop. A dispatch inside a loop is driven by that loop.
        let mut dispatching = HashMap::<NodeId, Vec<(usize, Key<'a>)>>::new();
        for (position, candidate) in facts.candidates.iter().enumerate() {
            let context = facts.context(candidate.node);
            if let (None, Some(function), Some(table)) =
                (context.loop_id, context.function, candidate.table)
            {
                dispatching
                    .entry(function)
                    .or_default()
                    .push((position, table));
            }
        }
        let mut threaded = Vec::new();
        let mut cycles = Vec::new();
        let mut enter = |function: NodeId, dispatcher: NodeId| {
            let Some(&(key, literal)) = facts.table_functions.get(&function) else {
                return;
            };
            for &(position, table) in dispatching.get(&dispatcher).into_iter().flatten() {
                if table == key {
                    threaded.push(position);
                    cycles.push((function, literal));
                }
            }
        };
        for &function in facts.table_functions.keys() {
            meter.charge(1);
            enter(function, function);
        }
        for &(call, helper) in &calls {
            meter.charge(1);
            if let Some(function) = facts.context(call).function {
                enter(function, helper);
            }
        }
        for position in threaded {
            facts.candidates[position].kind = Kind::Threaded;
        }
        for (function, literal) in cycles {
            facts.invoked_loops.entry(function).or_insert(literal);
        }
        for _ in 0..16 {
            let mut changed = false;
            for &(call, function) in &calls {
                if !meter.charge(1) {
                    break;
                }
                if let Some(loop_id) = facts.loop_id(call)
                    && let std::collections::hash_map::Entry::Vacant(entry) =
                        facts.invoked_loops.entry(function)
                {
                    entry.insert(loop_id);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        for candidate in &facts.candidates {
            if let (Some(loop_id), Some(table)) = (facts.loop_id(candidate.node), candidate.table) {
                facts.loop_tables.entry(loop_id).or_default().insert(table);
            }
        }
        facts.helper_calls = calls;
        facts
    }
}
