//! The effects pass: evaluation regions, ordered operations, and the
//! frontiers where this profile stops claiming effects.
use super::{Row, analyzing, declarations::Declarations, key, range, row};
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::{ScopeFlags, ScopeId};
use serde_json::{Value, json};
use std::cell::Cell;

pub(super) struct Effects<'d> {
    declarations: &'d Declarations,
    scopes: Vec<usize>,
    pub(super) regions: Vec<Row>,
    pub(super) operations: Vec<Row>,
    pub(super) frontiers: Vec<Row>,
    current_region: usize,
    callable: Option<usize>,
    orders: Vec<usize>,
}
impl<'d> Effects<'d> {
    pub(super) fn new(declarations: &'d Declarations) -> Self {
        Self {
            declarations,
            scopes: vec![],
            regions: vec![],
            operations: vec![],
            frontiers: vec![],
            current_region: 0,
            callable: None,
            orders: vec![],
        }
    }
    fn analyzed(&self, span: Span) -> bool {
        analyzing(self.declarations.window, span)
    }
    fn next(&mut self) -> usize {
        let n = self.orders[self.current_region];
        self.orders[self.current_region] += 1;
        n
    }
    fn region(&mut self, span: Span, kind: &str, action: impl FnOnce(&mut Self)) {
        let parent = if self.regions.is_empty() {
            None
        } else {
            Some(self.current_region)
        };
        let order = if parent.is_some() { self.next() } else { 0 };
        let old = self.current_region;
        self.current_region = self.regions.len();
        self.regions.push(row(json!({"id":self.current_region,"parent_id":parent,"callable_id":self.callable,"range":range(span),"kind":kind,"entry_order":order})));
        self.orders.push(0);
        action(self);
        self.current_region = old;
    }
    fn op(&mut self, span: Span, kind: &str, detail: Value) {
        let order = self.next();
        self.operations.push(row(json!({"id":self.operations.len(),"region_id":self.current_region,"order":order,"range":range(span),"kind":kind,"detail":detail})));
    }
    fn frontier(&mut self, span: Span, reason: &str) {
        self.frontiers
            .push(row(json!({"range":range(span),"reason":reason})));
    }
    fn target(&mut self, id: &IdentifierReference<'_>) -> Value {
        let target = self
            .declarations
            .resolve(id.name.as_str(), *self.scopes.last().unwrap());
        if target["kind"] != "binding" {
            self.frontier(id.span, target["resolution"].as_str().unwrap());
        }
        target
    }
    fn binding_target(&self, id: &BindingIdentifier<'_>) -> Value {
        let ids = [self.declarations.binding_map[&(id.span.start, id.span.end)]];
        json!({"kind":"binding","binding_ids":ids,"resolution":"declaration","name":id.name.as_str()})
    }
    fn reference<'a>(
        &mut self,
        target: &SimpleAssignmentTarget<'a>,
        enclosing: Span,
    ) -> Option<Value> {
        if target
            .as_member_expression()
            .is_some_and(|m| matches!(m.object(), Expression::Super(_)))
        {
            self.frontier(enclosing, "super-reference-effects");
            return None;
        }
        let result = match target {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => self.target(id),
            SimpleAssignmentTarget::StaticMemberExpression(member) => {
                self.visit_expression(&member.object);
                json!({"kind":"property","object_range":range(member.object.span()),"key_range":range(member.property.span),"computed":false})
            }
            SimpleAssignmentTarget::ComputedMemberExpression(member) => {
                self.visit_expression(&member.object);
                self.visit_expression(&member.expression);
                self.frontier(member.expression.span(), "property-key-coercion");
                json!({"kind":"property","object_range":range(member.object.span()),"key_range":range(member.expression.span()),"computed":true})
            }
            _ => {
                self.frontier(enclosing, "unsupported-assignment-target");
                return None;
            }
        };
        self.op(target.span(), "reference", json!({"target":result}));
        Some(result)
    }
    fn read(&mut self, span: Span, target: &Value) {
        self.op(span, "read", json!({"target":target}));
        if target["kind"] == "property" {
            self.frontier(span, "property-read-getter-proxy-or-throw");
        }
    }
    fn write(&mut self, span: Span, target: &Value, detail: Value) {
        self.op(span, "write", json!({"target":target,"value":detail}));
        if target["kind"] == "property" {
            self.frontier(span, "property-write-setter-proxy-or-throw");
        }
    }
    fn member<'a>(&mut self, member: &MemberExpression<'a>) {
        if matches!(member.object(), Expression::Super(_)) {
            self.frontier(member.span(), "super-reference-effects");
            return;
        }
        if member.optional() {
            self.frontier(member.span(), "optional-chain-effects");
            return;
        }
        let target = match member {
            MemberExpression::StaticMemberExpression(m) => {
                self.visit_expression(&m.object);
                json!({"kind":"property","object_range":range(m.object.span()),"key_range":range(m.property.span),"computed":false})
            }
            MemberExpression::ComputedMemberExpression(m) => {
                self.visit_expression(&m.object);
                self.visit_expression(&m.expression);
                self.frontier(m.expression.span(), "property-key-coercion");
                json!({"kind":"property","object_range":range(m.object.span()),"key_range":range(m.expression.span()),"computed":true})
            }
            _ => {
                self.frontier(member.span(), "private-property-effects");
                return;
            }
        };
        self.op(member.span(), "reference", json!({"target":target}));
        self.read(member.span(), &target);
    }
    fn call<'a>(
        &mut self,
        span: Span,
        callee: &Expression<'a>,
        arguments: &[Argument<'a>],
        construct: bool,
    ) {
        if callee
            .get_inner_expression()
            .as_member_expression()
            .is_some_and(|m| matches!(m.object(), Expression::Super(_)))
        {
            self.frontier(span, "super-reference-effects");
            return;
        }
        self.visit_expression(callee);
        for argument in arguments {
            self.region(argument.span(), "eager-argument", |this| match argument {
                Argument::SpreadElement(spread) => {
                    this.visit_expression(&spread.argument);
                    this.frontier(spread.span, "spread-iterator-effects");
                }
                _ => this.visit_expression(argument.to_expression()),
            });
        }
        let inner = callee.get_inner_expression();
        let receiver = if construct {
            json!({"kind":"constructor"})
        } else if let Some(member) = inner.as_member_expression() {
            json!({"kind":"method","range":range(member.object().span())})
        } else {
            json!({"kind":"detached"})
        };
        let target = if let Expression::Identifier(id) = inner {
            Some(self.target(id))
        } else {
            None
        };
        self.op(span,if construct {"construct"} else {"call"},json!({"callee_range":range(callee.span()),"argument_ranges":arguments.iter().map(|a|range(a.span())).collect::<Vec<_>>(),"receiver":receiver,"target":target,"call_target":"unknown","argument_policy":"eager-left-to-right"}));
        self.frontier(span, "unknown-call-mutation-or-throw");
    }
}
impl<'a> Visit<'a> for Effects<'_> {
    fn enter_scope(&mut self, _: ScopeFlags, cell: &Cell<Option<ScopeId>>) {
        self.scopes.push(self.declarations.scope_map[&key(cell)]);
    }
    fn leave_scope(&mut self) {
        self.scopes.pop();
    }
    fn visit_program(&mut self, it: &Program<'a>) {
        self.region(it.span, "program", |this| {
            if let Some(window) = this.declarations.window {
                for span in [
                    Span::new(it.span.start, window.start),
                    Span::new(window.end, it.span.end),
                ] {
                    if span.start < span.end {
                        this.frontier(span, "outside-analyzed-region");
                    }
                }
            }
            if this.declarations.dynamic {
                this.frontier(it.span, "dynamic-scope");
            }
            for &scope in &this.declarations.uncertain {
                this.frontier(
                    Span::new(
                        this.declarations.scopes[scope].fact["range"]["start"]
                            .as_u64()
                            .unwrap() as u32,
                        this.declarations.scopes[scope].fact["range"]["end"]
                            .as_u64()
                            .unwrap() as u32,
                    ),
                    "unsupported-binding-environment",
                );
            }
            walk::walk_program(this, it);
        });
    }
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if !self.analyzed(it.span) {
            return;
        }
        let old = self.callable;
        self.callable = Some(self.declarations.callable_map[&(it.span.start, it.span.end)]);
        self.region(
            it.body.as_ref().map_or(it.span, |b| b.span),
            "callable-body",
            |this| {
                if it.r#async || it.generator {
                    this.frontier(it.span, "async-or-generator-execution");
                } else {
                    walk::walk_function(this, it, flags);
                }
            },
        );
        self.callable = old;
        self.op(
            it.span,
            "function-value",
            json!({"callable_id":self.declarations.callable_map[&(it.span.start,it.span.end)]}),
        );
    }
    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        if !self.analyzed(it.span) {
            return;
        }
        let old = self.callable;
        self.callable = Some(self.declarations.callable_map[&(it.span.start, it.span.end)]);
        self.region(it.body.span(), "callable-body", |this| {
            if it.r#async {
                this.frontier(it.span, "async-or-generator-execution");
            } else {
                walk::walk_arrow_function_expression(this, it);
            }
        });
        self.callable = old;
        self.op(
            it.span,
            "function-value",
            json!({"callable_id":self.declarations.callable_map[&(it.span.start,it.span.end)]}),
        );
    }
    fn visit_class(&mut self, it: &Class<'a>) {
        self.frontier(it.span, "class-initialization-effects");
    }
    fn visit_formal_parameters(&mut self, it: &FormalParameters<'a>) {
        if it.rest.is_some()
            || it.items.iter().any(|p| {
                !matches!(p.pattern, BindingPattern::BindingIdentifier(_))
                    || p.initializer.is_some()
            })
        {
            self.frontier(it.span, "parameter-default-or-destructuring-effects");
        }
    }
    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if it.kind.is_using() {
            self.frontier(it.span, "resource-disposal-effects");
        }
        walk::walk_variable_declaration(self, it);
    }
    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let Some(init) = &it.init {
            self.visit_expression(init);
        }
        if let BindingPattern::BindingIdentifier(id) = &it.id {
            // `var x;` is not an assignment and cannot erase an earlier value.
            if it.init.is_some()
                || self.declarations.bindings
                    [self.declarations.binding_map[&(id.span.start, id.span.end)]]["kind"]
                    != "var"
            {
                let target = self.binding_target(id);
                self.write(id.span,&target,json!({"kind":"initialize","value_range":it.init.as_ref().map(|v|range(v.span()))}));
            }
        } else {
            self.frontier(it.span, "destructuring-binding-effects");
        }
    }
    fn visit_statement(&mut self, it: &Statement<'a>) {
        if !self.analyzed(it.span()) {
            return;
        }
        match it {
            Statement::IfStatement(s) => {
                self.visit_expression(&s.test);
                self.region(s.consequent.span(), "conditional-then", |t| {
                    t.visit_statement(&s.consequent)
                });
                if let Some(a) = &s.alternate {
                    self.region(a.span(), "conditional-else", |t| t.visit_statement(a));
                }
            }
            Statement::WhileStatement(s) => {
                self.region(s.test.span(), "repeated-test", |t| {
                    t.visit_expression(&s.test)
                });
                self.region(s.body.span(), "repeated-body", |t| {
                    t.visit_statement(&s.body)
                });
            }
            Statement::DoWhileStatement(s) => {
                self.region(s.body.span(), "repeated-body", |t| {
                    t.visit_statement(&s.body)
                });
                self.region(s.test.span(), "repeated-test", |t| {
                    t.visit_expression(&s.test)
                });
            }
            Statement::ForStatement(s) => {
                self.enter_scope(ScopeFlags::empty(), &s.scope_id);
                if let Some(init) = &s.init {
                    self.visit_for_statement_init(init);
                }
                if let Some(test) = &s.test {
                    self.region(test.span(), "repeated-test", |t| t.visit_expression(test));
                }
                self.region(s.body.span(), "repeated-body", |t| {
                    t.visit_statement(&s.body)
                });
                if let Some(update) = &s.update {
                    self.region(update.span(), "repeated-update", |t| {
                        t.visit_expression(update)
                    });
                }
                self.leave_scope();
            }
            Statement::ReturnStatement(s) => {
                if let Some(arg) = &s.argument {
                    self.visit_expression(arg);
                }
                self.op(
                    s.span,
                    "return",
                    json!({"value_range":s.argument.as_ref().map(|a|range(a.span()))}),
                );
                self.frontier(s.span, "abrupt-completion-no-cfg");
            }
            Statement::ThrowStatement(s) => {
                self.visit_expression(&s.argument);
                self.op(
                    s.span,
                    "throw",
                    json!({"value_range":range(s.argument.span())}),
                );
                self.frontier(s.span, "exception-flow");
            }
            Statement::BreakStatement(_) | Statement::ContinueStatement(_) => {
                self.op(it.span(), "control", json!({"flow":"unresolved"}));
                self.frontier(it.span(), "abrupt-completion-no-cfg");
            }
            Statement::TryStatement(_) => self.frontier(it.span(), "try-catch-finally-effects"),
            Statement::SwitchStatement(_) => {
                self.frontier(it.span(), "switch-selection-and-fallthrough")
            }
            Statement::WithStatement(_) => self.frontier(it.span(), "dynamic-scope"),
            Statement::ForInStatement(_) | Statement::ForOfStatement(_) => {
                self.frontier(it.span(), "enumeration-or-iterator-effects")
            }
            Statement::ClassDeclaration(_) => {
                self.frontier(it.span(), "class-initialization-effects")
            }
            Statement::LabeledStatement(_) => self.frontier(it.span(), "labeled-control-flow"),
            Statement::ImportDeclaration(_) => {
                self.frontier(it.span(), "module-linking-and-evaluation")
            }
            Statement::ExportAllDeclaration(_) => {
                self.frontier(it.span(), "module-linking-and-evaluation")
            }
            Statement::ExportDefaultDeclaration(e) => {
                self.frontier(it.span(), "module-linking-and-evaluation");
                walk::walk_export_default_declaration(self, e);
            }
            Statement::ExportNamedDeclaration(e) => {
                self.frontier(it.span(), "module-linking-and-evaluation");
                walk::walk_export_named_declaration(self, e);
            }
            _ => walk::walk_statement(self, it),
        }
    }
    fn visit_expression(&mut self, it: &Expression<'a>) {
        if !self.analyzed(it.span()) {
            return;
        }
        match it {
            Expression::Identifier(id) => {
                let target = self.target(id);
                self.op(id.span, "reference", json!({"target":target}));
                self.read(id.span, &target);
            }
            Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::RegExpLiteral(_)
            | Expression::StringLiteral(_) => {
                self.op(it.span(), "literal", json!({"identity":"original-bytes"}))
            }
            Expression::ThisExpression(_) => {
                self.op(it.span(),"read",json!({"target":{"kind":"unresolved","binding_ids":[],"resolution":"this-environment"}}));
                self.frontier(it.span(), "this-environment");
            }
            Expression::ParenthesizedExpression(e) => self.visit_expression(&e.expression),
            Expression::StaticMemberExpression(_)
            | Expression::ComputedMemberExpression(_)
            | Expression::PrivateFieldExpression(_) => self.member(it.to_member_expression()),
            Expression::FunctionExpression(f) => self.visit_function(f, ScopeFlags::Function),
            Expression::ArrowFunctionExpression(f) => self.visit_arrow_function_expression(f),
            Expression::CallExpression(c) => {
                if c.optional
                    || matches!(
                        c.callee.get_inner_expression(),
                        Expression::ChainExpression(_)
                    )
                {
                    self.frontier(c.span, "optional-chain-effects");
                } else {
                    self.call(c.span, &c.callee, &c.arguments, false);
                }
            }
            Expression::NewExpression(c) => self.call(c.span, &c.callee, &c.arguments, true),
            Expression::LogicalExpression(e) => {
                self.visit_expression(&e.left);
                self.region(e.right.span(), "short-circuit-right", |t| {
                    t.visit_expression(&e.right)
                });
                self.op(
                    e.span,
                    "operator",
                    json!({"operator":e.operator.as_str(),"conditional":true}),
                );
            }
            Expression::ConditionalExpression(e) => {
                self.visit_expression(&e.test);
                self.region(e.consequent.span(), "conditional-then", |t| {
                    t.visit_expression(&e.consequent)
                });
                self.region(e.alternate.span(), "conditional-else", |t| {
                    t.visit_expression(&e.alternate)
                });
            }
            Expression::SequenceExpression(e) => {
                for e in &e.expressions {
                    self.visit_expression(e);
                }
            }
            Expression::BinaryExpression(e) => {
                self.visit_expression(&e.left);
                self.visit_expression(&e.right);
                self.op(e.span, "operator", json!({"operator":e.operator.as_str()}));
                self.frontier(e.span, "operator-coercion-or-throw");
            }
            Expression::UnaryExpression(e) => {
                if e.operator.as_str() == "delete" {
                    self.frontier(e.span, "delete-reference-effects");
                } else {
                    self.visit_expression(&e.argument);
                    self.op(e.span, "operator", json!({"operator":e.operator.as_str()}));
                    if matches!(e.operator.as_str(), "+" | "-" | "~") {
                        self.frontier(e.span, "operator-coercion-or-throw");
                    }
                }
            }
            Expression::UpdateExpression(e) => {
                if let Some(target) = self.reference(&e.argument, e.span) {
                    self.read(e.argument.span(), &target);
                    self.op(e.span,"operator",json!({"operator":e.operator.as_str(),"value_result":if e.prefix{"new"}else{"old"}}));
                    self.frontier(e.span, "update-numeric-coercion-or-throw");
                    self.write(e.argument.span(),&target,json!({"kind":"update","operator":e.operator.as_str(),"stored_value":"new","expression_result":if e.prefix{"new"}else{"old"}}));
                }
            }
            Expression::AssignmentExpression(e) => {
                if let Some(simple) = e.left.as_simple_assignment_target() {
                    if let Some(target) = self.reference(simple, e.span) {
                        if !e.operator.is_assign() {
                            self.read(e.left.span(), &target);
                        }
                        let assign = |t: &mut Self| {
                            t.visit_expression(&e.right);
                            if !e.operator.is_assign() && !e.operator.is_logical() {
                                t.op(e.span, "operator", json!({"operator":e.operator.as_str()}));
                                t.frontier(e.span, "operator-coercion-or-throw");
                            }
                            t.write(e.left.span(),&target,json!({"kind":"assign","operator":e.operator.as_str(),"value_range":range(e.right.span())}));
                        };
                        if e.operator.is_logical() {
                            self.region(e.span, "short-circuit-right", assign);
                        } else {
                            assign(self);
                        }
                    }
                } else {
                    self.frontier(e.span, "destructuring-assignment-effects");
                }
            }
            Expression::ArrayExpression(e) => {
                for item in &e.elements {
                    match item {
                        ArrayExpressionElement::Elision(_) => {}
                        ArrayExpressionElement::SpreadElement(s) => {
                            self.visit_expression(&s.argument);
                            self.frontier(s.span, "spread-iterator-effects");
                        }
                        _ => self.visit_expression(item.to_expression()),
                    }
                }
                self.op(e.span, "array", json!({}));
            }
            Expression::ObjectExpression(e) => {
                for property in &e.properties {
                    match property {
                        ObjectPropertyKind::SpreadProperty(s) => {
                            self.visit_expression(&s.argument);
                            self.frontier(s.span, "spread-property-getter-or-proxy");
                        }
                        ObjectPropertyKind::ObjectProperty(p) => {
                            if p.computed
                                && let Some(k) = p.key.as_expression()
                            {
                                self.visit_expression(k);
                                self.frontier(k.span(), "property-key-coercion");
                            }
                            self.visit_expression(&p.value);
                        }
                    }
                }
                self.op(e.span, "object", json!({}));
            }
            Expression::TemplateLiteral(e) => {
                for item in &e.expressions {
                    self.visit_expression(item);
                    self.frontier(item.span(), "template-substitution-coercion");
                }
                self.op(
                    e.span,
                    "template",
                    json!({"identity":"original-raw-and-cooked-syntax"}),
                );
            }
            Expression::ChainExpression(_) => self.frontier(it.span(), "optional-chain-effects"),
            Expression::TaggedTemplateExpression(_) => {
                self.frontier(it.span(), "tagged-template-call-effects")
            }
            Expression::AwaitExpression(_) | Expression::YieldExpression(_) => {
                self.frontier(it.span(), "async-or-generator-execution")
            }
            Expression::ClassExpression(_) => {
                self.frontier(it.span(), "class-initialization-effects")
            }
            _ => self.frontier(it.span(), "unsupported-expression-effects"),
        }
    }
}
