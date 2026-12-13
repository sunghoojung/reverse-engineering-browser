//! Statements, declarations, functions and classes: where each one breaks
//! and how its body is indented.
use super::{Layout, rules::same_line_body};
use crate::source_format_doc::Line;
use oxc_ast::ast::*;
use oxc_parser::Kind;
use oxc_span::GetSpan;

impl<'s, 't> Layout<'s, 't> {
    pub(super) fn program(&mut self, program: &Program) {
        if let Some(hashbang) = &program.hashbang {
            if self.peek_kind() == Some(Kind::HashbangComment) {
                self.emit();
            } else {
                self.doc.text(hashbang.span.start, hashbang.span.end);
                self.prev_comment = true;
                self.last_end = hashbang.span.end;
            }
            self.hard(false);
        }
        self.body(&program.directives, &program.body);
        self.emit_until(u32::MAX);
        self.leading_comments(self.source.len() as u32);
    }

    fn body(&mut self, directives: &[Directive], statements: &[Statement]) {
        let mut previous: Option<u32> = None;
        let spans = directives
            .iter()
            .map(|directive| (directive.span, None))
            .chain(
                statements
                    .iter()
                    .map(|statement| (statement.span(), Some(statement))),
            );
        for (span, statement) in spans {
            if let Some(end) = previous {
                let blank = self.blank_between(end, span.start);
                self.hard(blank);
            }
            match statement {
                Some(statement) => self.statement(statement),
                None => self.emit_until(span.end),
            }
            previous = Some(span.end);
        }
    }

    fn block(&mut self, span: oxc_span::Span, directives: &[Directive], statements: &[Statement]) {
        let comments_inside = self.comment_within(span);
        self.emit_until(span.start + 1);
        if directives.is_empty() && statements.is_empty() && !comments_inside {
            self.none();
            self.emit_until(span.end);
            return;
        }
        self.doc.indent();
        self.hard(false);
        self.body(directives, statements);
        self.emit_before_last(span.end);
        self.leading_comments(span.end - 1);
        self.doc.dedent();
        self.hard(false);
        self.emit_until(span.end);
    }

    fn statement(&mut self, statement: &Statement) {
        let span = statement.span();
        self.emit_until(span.start);
        match statement {
            Statement::BlockStatement(block) => self.block(block.span, &[], &block.body),
            Statement::ExpressionStatement(statement) => {
                self.expr(&statement.expression);
                self.finish(span.end);
            }
            Statement::VariableDeclaration(declaration) => {
                self.variables(declaration, false);
                self.finish(span.end);
            }
            Statement::FunctionDeclaration(function) => self.function(function),
            Statement::ClassDeclaration(class) => self.class(class),
            Statement::ReturnStatement(statement) => {
                self.keyword_argument(statement.argument.as_ref(), span.end)
            }
            Statement::ThrowStatement(statement) => {
                self.keyword_argument(Some(&statement.argument), span.end)
            }
            Statement::IfStatement(statement) => self.if_statement(statement),
            Statement::ForStatement(statement) => self.for_statement(statement),
            Statement::ForInStatement(statement) => {
                self.for_each(&statement.left, &statement.right, &statement.body)
            }
            Statement::ForOfStatement(statement) => {
                self.for_each(&statement.left, &statement.right, &statement.body)
            }
            Statement::WhileStatement(statement) => {
                self.doc.open();
                self.keyword_test(&statement.test);
                self.clause(&statement.body);
                self.doc.close();
            }
            Statement::WithStatement(statement) => {
                self.doc.open();
                self.keyword_test(&statement.object);
                self.clause(&statement.body);
                self.doc.close();
            }
            Statement::DoWhileStatement(statement) => {
                self.doc.open();
                self.emit();
                self.clause(&statement.body);
                self.doc.close();
                if matches!(statement.body, Statement::BlockStatement(_)) {
                    self.space();
                } else {
                    self.hard(false);
                }
                self.keyword_test(&statement.test);
                self.finish(span.end);
            }
            Statement::SwitchStatement(statement) => self.switch(statement),
            Statement::TryStatement(statement) => {
                self.emit();
                self.space();
                self.block(statement.block.span, &[], &statement.block.body);
                if let Some(handler) = &statement.handler {
                    self.space();
                    self.emit();
                    if let Some(param) = &handler.param {
                        self.space();
                        self.emit_until(param.span.start);
                        self.binding(&param.pattern);
                        self.none();
                        self.emit_until(handler.body.span.start);
                    }
                    self.space();
                    self.block(handler.body.span, &[], &handler.body.body);
                }
                if let Some(finalizer) = &statement.finalizer {
                    self.space();
                    self.emit_until(finalizer.span.start);
                    self.space();
                    self.block(finalizer.span, &[], &finalizer.body);
                }
            }
            Statement::LabeledStatement(statement) => {
                self.emit_until(statement.label.span.end);
                self.none();
                self.emit_until(statement.body.span().start);
                if matches!(statement.body, Statement::EmptyStatement(_)) {
                    self.none();
                } else {
                    self.space();
                }
                self.statement(&statement.body);
            }
            Statement::ExportDeclaration(export) => {
                self.emit_until(export.declaration.span().start);
                self.space();
                self.declaration(&export.declaration);
            }
            Statement::ExportDefaultDeclaration(export) => {
                let declaration = &export.declaration;
                self.emit_until(declaration.span().start);
                self.space();
                match declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                        self.function(function)
                    }
                    ExportDefaultDeclarationKind::ClassDeclaration(class) => self.class(class),
                    _ => match declaration.as_expression() {
                        Some(expression) => self.expr(expression),
                        None => self.emit_until(declaration.span().end),
                    },
                }
                self.finish(span.end);
            }
            _ => (),
        }
        self.emit_until(span.end);
    }

    fn declaration(&mut self, declaration: &Declaration) {
        match declaration {
            Declaration::VariableDeclaration(variables) => {
                self.variables(variables, false);
                self.finish(variables.span.end);
            }
            Declaration::FunctionDeclaration(function) => self.function(function),
            Declaration::ClassDeclaration(class) => self.class(class),
            _ => self.emit_until(declaration.span().end),
        }
    }

    /// Optional `;` and any trailing tokens of a statement.
    fn finish(&mut self, end: u32) {
        self.none();
        self.emit_until(end);
    }

    fn keyword_argument(&mut self, argument: Option<&Expression>, end: u32) {
        self.emit();
        if let Some(argument) = argument {
            self.space();
            self.expr(argument);
        }
        self.finish(end);
    }

    /// `keyword (test)` with the test indented when it breaks.
    fn keyword_test(&mut self, test: &Expression) {
        let start = test.span().start;
        while self
            .peek()
            .is_some_and(|token| token.kind() != Kind::LParen && token.start() < start)
        {
            self.emit();
        }
        self.space();
        self.emit();
        self.doc.open();
        self.doc.indent();
        self.line(Line::Soft);
        self.test(test);
        self.doc.dedent();
        self.line(Line::Soft);
        self.doc.close();
        self.none();
        self.emit();
    }

    pub(super) fn test(&mut self, test: &Expression) {
        match test {
            Expression::BinaryExpression(_) | Expression::LogicalExpression(_) => {
                self.binary(test, true)
            }
            _ => self.expr(test),
        }
    }

    /// Prettier's `adjustClause`.
    fn clause(&mut self, body: &Statement) {
        match body {
            Statement::BlockStatement(_) => {
                self.space();
                self.statement(body);
            }
            Statement::EmptyStatement(_) => {
                self.none();
                self.statement(body);
            }
            _ => {
                self.doc.indent();
                self.line(Line::Normal);
                self.statement(body);
                self.doc.dedent();
            }
        }
    }

    fn if_statement(&mut self, statement: &IfStatement) {
        self.doc.open();
        self.keyword_test(&statement.test);
        self.clause(&statement.consequent);
        self.doc.close();
        if let Some(alternate) = &statement.alternate {
            if matches!(statement.consequent, Statement::BlockStatement(_)) {
                self.space();
            } else {
                self.hard(false);
            }
            self.emit_until(alternate.span().start);
            if let Statement::IfStatement(nested) = alternate {
                self.space();
                self.if_statement(nested);
            } else {
                self.doc.open();
                self.clause(alternate);
                self.doc.close();
            }
        }
    }

    fn for_statement(&mut self, statement: &ForStatement) {
        self.doc.open();
        self.emit();
        self.space();
        self.emit();
        let body_start = statement.body.span().start;
        if statement.init.is_none() && statement.test.is_none() && statement.update.is_none() {
            while self.peek().is_some_and(|token| token.start() < body_start) {
                self.none();
                self.emit();
            }
        } else {
            self.doc.open();
            self.doc.indent();
            self.line(Line::Soft);
            if let Some(init) = &statement.init {
                match init {
                    ForStatementInit::VariableDeclaration(variables) => {
                        self.variables(variables, true)
                    }
                    _ => {
                        if let Some(expression) = init.as_expression() {
                            self.expr(expression);
                        }
                    }
                }
            }
            let mut gap = false;
            for part in [statement.test.as_ref(), statement.update.as_ref()] {
                if gap {
                    self.space();
                } else {
                    self.none();
                }
                self.emit();
                gap = part.is_none();
                if let Some(expression) = part {
                    self.line(Line::Normal);
                    self.expr(expression);
                }
            }
            self.doc.dedent();
            self.line(Line::Soft);
            self.doc.close();
            self.none();
            self.emit_until(body_start);
        }
        self.clause(&statement.body);
        self.doc.close();
    }

    fn for_each(&mut self, left: &ForStatementLeft, right: &Expression, body: &Statement) {
        self.doc.open();
        self.emit_until(left.span().start);
        match left {
            ForStatementLeft::VariableDeclaration(variables) => self.variables(variables, true),
            _ => match left.as_assignment_target() {
                Some(target) => self.target(target),
                None => self.emit_until(left.span().end),
            },
        }
        self.space();
        self.emit_until(right.span().start);
        self.space();
        self.expr(right);
        self.none();
        self.emit_until(body.span().start);
        self.clause(body);
        self.doc.close();
    }

    fn switch(&mut self, statement: &SwitchStatement) {
        self.keyword_test(&statement.discriminant);
        self.space();
        self.emit();
        if statement.cases.is_empty() {
            self.none();
            self.emit_until(statement.span.end);
            return;
        }
        self.doc.indent();
        let mut previous: Option<u32> = None;
        for case in &statement.cases {
            let blank = previous.is_some_and(|end| self.blank_between(end, case.span.start));
            self.hard(blank);
            self.emit();
            if let Some(test) = &case.test {
                self.space();
                self.expr(test);
            }
            self.none();
            self.emit();
            match case.consequent.as_slice() {
                [Statement::BlockStatement(block)] => {
                    self.space();
                    self.block(block.span, &[], &block.body);
                }
                [] => (),
                statements => {
                    self.doc.indent();
                    let mut previous_statement: Option<u32> = None;
                    for statement in statements {
                        let blank = previous_statement
                            .is_some_and(|end| self.blank_between(end, statement.span().start));
                        self.hard(blank);
                        self.statement(statement);
                        previous_statement = Some(statement.span().end);
                    }
                    self.doc.dedent();
                }
            }
            previous = Some(case.span.end);
        }
        self.emit_before_last(statement.span.end);
        self.leading_comments(statement.span.end - 1);
        self.doc.dedent();
        self.hard(false);
        self.emit_until(statement.span.end);
    }

    fn variables(&mut self, declaration: &VariableDeclaration, in_for: bool) {
        let declarators = &declaration.declarations;
        let Some(first) = declarators.first() else {
            self.emit_until(declaration.span.end);
            return;
        };
        self.emit_until(first.span.start);
        self.space();
        let has_value = declarators
            .iter()
            .any(|declarator| declarator.init.is_some());
        self.doc.open();
        let several = declarators.len() > 1;
        if several {
            self.doc.indent();
        }
        for (index, declarator) in declarators.iter().enumerate() {
            if index > 0 {
                self.none();
                self.emit_until(declarator.span.start);
                if has_value && !in_for {
                    self.hard(false);
                } else {
                    self.line(Line::Normal);
                }
            }
            self.binding(&declarator.id);
            self.emit_until(
                declarator
                    .init
                    .as_ref()
                    .map_or(declarator.span.end, |init| init.span().start)
                    .min(declarator.span.end),
            );
            if let Some(init) = &declarator.init {
                self.rhs(init, false);
            }
            self.emit_until(declarator.span.end);
        }
        if several {
            self.doc.dedent();
        }
        self.doc.close();
    }

    pub(super) fn function(&mut self, function: &Function) {
        self.doc.open();
        let params = function.params.span.start;
        while self.peek().is_some_and(|token| token.start() < params) {
            if self.peek_kind() == Some(Kind::Star) {
                self.none();
                self.emit();
                self.space();
            } else {
                self.emit();
            }
        }
        if function.id.is_none()
            && !matches!(self.prev.map(|token| token.kind()), Some(Kind::Ident))
        {
            self.space();
        } else {
            self.none();
        }
        self.function_tail(function);
        self.doc.close();
    }

    /// Parameters and body; the caller has printed everything before `(`.
    pub(super) fn function_tail(&mut self, function: &Function) {
        self.params(&function.params);
        self.emit_until(
            function
                .body
                .as_ref()
                .map_or(function.span.end, |body| body.span.start),
        );
        if let Some(body) = &function.body {
            self.space();
            self.block(body.span, &body.directives, &body.statements);
        }
        self.emit_until(function.span.end);
    }

    fn params(&mut self, params: &FormalParameters) {
        let mut starts: Vec<u32> = params.items.iter().map(|item| item.span.start).collect();
        if let Some(rest) = &params.rest {
            starts.push(rest.span.start);
        }
        if self.peek_kind() != Some(Kind::LParen) {
            // A single arrow parameter without parentheses.
            if let Some(item) = params.items.first() {
                self.parameter(item);
            }
            return;
        }
        let rest = params.rest.as_deref();
        self.list(
            params.span.end,
            false,
            &starts,
            None,
            false,
            |layout, index| match params.items.get(index) {
                Some(item) => layout.parameter(item),
                None => {
                    if let Some(rest) = rest {
                        layout.rest(&rest.rest);
                    }
                }
            },
        );
    }

    fn parameter(&mut self, parameter: &FormalParameter) {
        self.emit_until(parameter.pattern.span().start);
        self.binding(&parameter.pattern);
        if let Some(initializer) = &parameter.initializer {
            self.space();
            self.emit_until(initializer.span().start);
            self.space();
            self.expr(initializer);
        }
        self.emit_until(parameter.span.end);
    }

    pub(super) fn rest(&mut self, rest: &BindingRestElement) {
        self.emit_until(rest.argument.span().start);
        self.none();
        self.binding(&rest.argument);
        self.emit_until(rest.span.end);
    }

    pub(super) fn arrow(&mut self, arrow: &ArrowFunctionExpression) {
        self.doc.open();
        if arrow.r#async {
            self.emit();
            self.space();
        }
        self.emit_until(arrow.params.span.start);
        self.params(&arrow.params);
        let body_start = match &arrow.body {
            ArrowFunctionBody::FunctionBody(body) => body.span.start,
            _ => arrow.body.span().start,
        };
        self.space();
        self.emit_until(body_start);
        match &arrow.body {
            ArrowFunctionBody::FunctionBody(body) => {
                self.space();
                self.block(body.span, &body.directives, &body.statements);
            }
            _ => {
                let Some(body) = arrow.body.as_expression() else {
                    self.emit_until(arrow.span.end);
                    self.doc.close();
                    return;
                };
                if same_line_body(body) {
                    self.space();
                    self.expr(body);
                } else {
                    self.doc.open();
                    self.doc.indent();
                    self.line(Line::Normal);
                    self.indented(body);
                    self.doc.dedent();
                    self.doc.close();
                }
            }
        }
        self.emit_until(arrow.span.end);
        self.doc.close();
    }

    pub(super) fn class(&mut self, class: &Class) {
        self.doc.open();
        if let Some(heritage) = &class.heritage {
            self.emit_until(heritage.expression.span().start);
            self.space();
            self.expr(&heritage.expression);
        }
        self.emit_until(class.body.span.start);
        self.space();
        let comments_inside = self.comment_within(class.body.span);
        self.emit();
        let members = &class.body.body;
        if members.is_empty() && !comments_inside {
            self.none();
            self.emit_until(class.body.span.end);
            self.doc.close();
            return;
        }
        self.doc.indent();
        let mut previous: Option<u32> = None;
        for member in members {
            let blank = previous.is_some_and(|end| self.blank_between(end, member.span().start));
            self.hard(blank);
            self.class_member(member);
            previous = Some(member.span().end);
        }
        self.emit_before_last(class.body.span.end);
        self.leading_comments(class.body.span.end - 1);
        self.doc.dedent();
        self.hard(false);
        self.emit_until(class.body.span.end);
        self.emit_until(class.span.end);
        self.doc.close();
    }

    fn class_member(&mut self, member: &ClassElement) {
        let span = member.span();
        match member {
            ClassElement::MethodDefinition(method) => {
                self.modifiers(method.key.span().start, method.computed);
                self.key(&method.key, method.computed);
                self.none();
                self.emit_until(method.value.params.span.start);
                self.none();
                self.function_tail(&method.value);
            }
            ClassElement::PropertyDefinition(property) => {
                self.modifiers(property.key.span().start, property.computed);
                self.key(&property.key, property.computed);
                if let Some(value) = &property.value {
                    self.space();
                    self.emit_until(value.span().start);
                    self.rhs(value, false);
                }
                self.finish(span.end);
            }
            ClassElement::AccessorProperty(property) => {
                self.modifiers(property.key.span().start, property.computed);
                self.key(&property.key, property.computed);
                if let Some(value) = &property.value {
                    self.space();
                    self.emit_until(value.span().start);
                    self.rhs(value, false);
                }
                self.finish(span.end);
            }
            ClassElement::StaticBlock(block) => {
                self.emit();
                self.space();
                let open = self.peek().map_or(block.span.end, |token| token.start());
                self.block(oxc_span::Span::new(open, block.span.end), &[], &block.body);
            }
            ClassElement::TSIndexSignature(_) => self.emit_until(span.end),
        }
    }

    /// `static`, `async`, `get`, `set` and `*` before a member key.
    pub(super) fn modifiers(&mut self, key: u32, computed: bool) {
        let first = self.next;
        let end = if computed {
            self.tokens[self.next..]
                .iter()
                .find(|token| token.kind() == Kind::LBrack && token.start() <= key)
                .map_or(key, |token| token.start())
        } else {
            key
        };
        while self.peek().is_some_and(|token| token.start() < end) {
            if self.peek_kind() == Some(Kind::Star) {
                if self.next == first {
                    self.none();
                } else {
                    self.space();
                }
                self.emit();
                self.none();
            } else {
                self.emit();
                self.space();
            }
        }
    }

    pub(super) fn key(&mut self, key: &PropertyKey, computed: bool) {
        if computed && let Some(expression) = key.as_expression() {
            self.emit_until(expression.span().start);
            self.none();
            self.expr(expression);
            self.none();
            self.emit();
        } else {
            self.emit_until(key.span().end);
        }
    }
}
