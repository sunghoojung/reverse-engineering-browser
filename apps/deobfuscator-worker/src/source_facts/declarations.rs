//! The declaration pass: the scopes, bindings and callables of the analyzed
//! window, and lexical name resolution over them.
use super::{analyzing, key, range};
use oxc_ast::{AstKind, ast::*};
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::{ScopeFlags, ScopeId};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
};

pub(super) struct Scope {
    pub(super) fact: Value,
    parent: Option<usize>,
    flags: ScopeFlags,
    names: BTreeMap<String, Vec<usize>>,
}
#[derive(Default)]
pub(super) struct Declarations {
    pub(super) scopes: Vec<Scope>,
    pub(super) bindings: Vec<Value>,
    pub(super) callables: Vec<Value>,
    pub(super) binding_map: BTreeMap<(u32, u32), usize>,
    pub(super) scope_map: BTreeMap<usize, usize>,
    pub(super) callable_map: BTreeMap<(u32, u32), usize>,
    pub(super) scope_stack: Vec<usize>,
    pub(super) node_stack: Vec<Span>,
    pub(super) kind: &'static str,
    pub(super) ignored: BTreeSet<(u32, u32)>,
    pub(super) uncertain: BTreeSet<usize>,
    /// Scopes that own syntax this report did not analyze. Their declaration
    /// tables are open sets, so neither a hit nor a miss in one is a fact.
    pub(super) incomplete: BTreeSet<usize>,
    pub(super) window: Option<Span>,
    pub(super) dynamic: bool,
}
impl Declarations {
    fn current(&self) -> usize {
        *self.scope_stack.last().unwrap()
    }
    fn var_scope(&self) -> usize {
        *self
            .scope_stack
            .iter()
            .rev()
            .find(|&&i| self.scopes[i].flags.is_var())
            .unwrap()
    }
    /// Syntax owned by the current scope chain was skipped. A lexical
    /// declaration would have bound in the current scope and a `var` in the
    /// nearest var scope, so exactly those two tables stop being closed.
    /// Scopes inside the skipped syntax are not in this report at all.
    fn skipped(&mut self) {
        let current = self.current();
        self.incomplete.insert(current);
        let var = self.var_scope();
        self.incomplete.insert(var);
    }
    fn add(&mut self, id: &BindingIdentifier<'_>, kind: &'static str, scope: usize) {
        let index = self.bindings.len();
        self.binding_map.insert((id.span.start, id.span.end), index);
        self.bindings.push(json!({"id":index,"scope_id":scope,"name":id.name.as_str(),"range":range(id.span),"kind":kind}));
        self.scopes[scope]
            .names
            .entry(id.name.to_string())
            .or_default()
            .push(index);
    }
    fn callable(
        &mut self,
        span: Span,
        body: Span,
        kind: &str,
        asynchronous: bool,
        generator: bool,
        params: &FormalParameters<'_>,
    ) {
        let scope = self.scopes.len();
        let id = self.callables.len();
        self.callable_map.insert((span.start, span.end), id);
        self.callables.push(json!({"id":id,"scope_id":scope,"range":range(span),"body_range":range(body),"kind":kind,"async":asynchronous,"generator":generator}));
        if params.rest.is_some()
            || params.items.iter().any(|p| {
                !matches!(p.pattern, BindingPattern::BindingIdentifier(_))
                    || p.initializer.is_some()
            })
        {
            // Parameter environments/default expressions and body var bindings
            // need distinct environments; don't pretend this profile models them.
            self.uncertain.insert(scope);
        }
    }
    pub(super) fn resolve(&self, name: &str, scope: usize) -> Value {
        if self.dynamic {
            return json!({"kind":"unresolved","binding_ids":[],"resolution":"dynamic-scope","name":name});
        }
        let mut at = Some(scope);
        while let Some(index) = at {
            if self.incomplete.contains(&index) {
                // A pruned sibling could declare or duplicate this name here,
                // so a candidate set from this scope would be a guess and a
                // miss would wrongly look external.
                return json!({"kind":"unresolved","binding_ids":[],"resolution":"outside-analyzed-region","name":name});
            }
            if self.uncertain.contains(&index) {
                return json!({"kind":"unresolved","binding_ids":[],"resolution":"unsupported-environment","name":name});
            }
            if name == "arguments"
                && self.scopes[index].flags.is_function()
                && !self.scopes[index].flags.is_arrow()
                && self.scopes[index].names.get(name).is_none_or(|ids| {
                    ids.iter()
                        .all(|&id| self.bindings[id]["kind"] == "function-name")
                })
            {
                return json!({"kind":"unresolved","binding_ids":[],"resolution":"implicit-arguments-environment","name":name});
            }
            if let Some(ids) = self.scopes[index].names.get(name) {
                return json!({"kind":if ids.len()==1 {"binding"} else {"ambiguous"},"binding_ids":ids,
                    "resolution":if ids.len()==1 {"lexical-only"} else {"duplicate-declarations"},"name":name});
            }
            at = self.scopes[index].parent;
        }
        json!({"kind":"unresolved","binding_ids":[],"resolution":"external-or-implicit","name":name})
    }
}
impl<'a> Visit<'a> for Declarations {
    fn visit_statement(&mut self, it: &Statement<'a>) {
        if analyzing(self.window, it.span()) {
            walk::walk_statement(self, it);
        } else {
            self.skipped();
        }
    }
    fn visit_expression(&mut self, it: &Expression<'a>) {
        if analyzing(self.window, it.span()) {
            walk::walk_expression(self, it);
        } else {
            self.skipped();
        }
    }
    fn enter_node(&mut self, it: AstKind<'a>) {
        self.node_stack.push(it.span());
    }
    fn leave_node(&mut self, _: AstKind<'a>) {
        self.node_stack.pop();
    }
    fn enter_scope(&mut self, flags: ScopeFlags, cell: &Cell<Option<ScopeId>>) {
        let id = self.scopes.len();
        let parent = self.scope_stack.last().copied();
        let kind = if flags.is_top() {
            "program"
        } else if flags.is_function() {
            "function"
        } else if flags.is_catch_clause() {
            "catch"
        } else if flags.is_with() {
            "with"
        } else {
            "block"
        };
        self.scopes.push(Scope {fact:json!({"id":id,"parent_id":parent,"range":range(*self.node_stack.last().unwrap()),"kind":kind}),parent,flags,names:BTreeMap::new()});
        self.scope_map.insert(key(cell), id);
        self.scope_stack.push(id);
    }
    fn leave_scope(&mut self) {
        self.scope_stack.pop();
    }
    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        if !self.ignored.contains(&(it.span.start, it.span.end)) {
            self.add(
                it,
                if self.kind.is_empty() {
                    "lexical"
                } else {
                    self.kind
                },
                if self.kind == "var" {
                    self.var_scope()
                } else {
                    self.current()
                },
            );
        }
    }
    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        let old = self.kind;
        self.kind = it.kind.as_str();
        walk::walk_variable_declaration(self, it);
        self.kind = old;
    }
    fn visit_formal_parameters(&mut self, it: &FormalParameters<'a>) {
        let old = self.kind;
        self.kind = "parameter";
        walk::walk_formal_parameters(self, it);
        self.kind = old;
    }
    fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
        let old = self.kind;
        self.kind = "import";
        walk::walk_import_declaration(self, it);
        self.kind = old;
    }
    fn visit_catch_clause(&mut self, it: &CatchClause<'a>) {
        let old = self.kind;
        self.kind = "catch";
        walk::walk_catch_clause(self, it);
        self.kind = old;
    }
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if !analyzing(self.window, it.span) {
            self.skipped();
            return;
        }
        if it.r#type == FunctionType::FunctionDeclaration {
            if let Some(id) = &it.id {
                self.add(id, "function", self.current());
                self.ignored.insert((id.span.start, id.span.end));
            }
            if !self.scopes[self.current()].flags.is_var() {
                self.uncertain.insert(self.var_scope());
            }
        }
        self.callable(
            it.span,
            it.body.as_ref().map_or(it.span, |b| b.span),
            "function",
            it.r#async,
            it.generator,
            &it.params,
        );
        let old = self.kind;
        self.kind = "function-name";
        walk::walk_function(self, it, flags);
        self.kind = old;
    }
    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        if !analyzing(self.window, it.span) {
            self.skipped();
            return;
        }
        self.callable(
            it.span,
            it.body.span(),
            "arrow",
            it.r#async,
            false,
            &it.params,
        );
        let old = self.kind;
        self.kind = "lexical";
        walk::walk_arrow_function_expression(self, it);
        self.kind = old;
    }
    fn visit_class(&mut self, it: &Class<'a>) {
        if it.r#type == ClassType::ClassDeclaration
            && let Some(id) = &it.id
        {
            self.add(id, "class", self.current());
            self.ignored.insert((id.span.start, id.span.end));
        }
        let old = self.kind;
        self.kind = "class-name";
        walk::walk_class(self, it);
        self.kind = old;
    }
    fn visit_with_statement(&mut self, it: &WithStatement<'a>) {
        self.dynamic = true;
        walk::walk_with_statement(self, it);
    }
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if it.callee.get_inner_expression().is_specific_id("eval") {
            self.dynamic = true;
        }
        walk::walk_call_expression(self, it);
    }
}
