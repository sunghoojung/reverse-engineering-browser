//! Expressions, binding patterns and assignment targets: member chains,
//! operator chains, call arguments and assignment right-hand sides.
use super::{
    Layout, Rhs,
    rules::{binary_parts, breakable_in_parens, flattens, hug_argument, operator, rhs_layout},
};
use crate::source_format_doc::Line;
use oxc_ast::ast::*;
use oxc_parser::Kind;
use oxc_span::GetSpan;

impl<'s, 't> Layout<'s, 't> {
    pub(super) fn expr(&mut self, expression: &Expression) {
        let span = expression.span();
        self.emit_until(span.start);
        match expression {
            Expression::TemplateLiteral(template) => self.template(template),
            Expression::TaggedTemplateExpression(tagged) => {
                self.expr(&tagged.tag);
                self.none();
                self.emit_until(tagged.quasi.span.start);
                self.none();
                self.template(&tagged.quasi);
            }
            Expression::ArrayExpression(array) => {
                let starts: Vec<u32> = array
                    .elements
                    .iter()
                    .map(|element| element.span().start)
                    .collect();
                self.list(span.end, false, &starts, None, false, |layout, index| {
                    layout.element(&array.elements[index]);
                });
            }
            Expression::ObjectExpression(object) => self.object(object),
            Expression::FunctionExpression(function) => self.function(function),
            Expression::ArrowFunctionExpression(arrow) => self.arrow(arrow),
            Expression::ClassExpression(class) => self.class(class),
            Expression::CallExpression(call) => self.call(call),
            Expression::NewExpression(new) => {
                self.emit_until(new.callee.span().start);
                self.space();
                self.expr(&new.callee);
                self.emit_before_paren(span.end);
                if self
                    .peek()
                    .is_some_and(|token| token.kind() == Kind::LParen && token.start() < span.end)
                {
                    self.arguments(span.end, &new.arguments);
                }
            }
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::CallExpression(call) => self.call(call),
                element => match element.as_member_expression() {
                    Some(member) => self.member(member),
                    None => self.emit_until(span.end),
                },
            },
            Expression::StaticMemberExpression(_)
            | Expression::ComputedMemberExpression(_)
            | Expression::PrivateFieldExpression(_) => {
                self.member(expression.to_member_expression())
            }
            Expression::UnaryExpression(unary) => {
                self.emit_until(unary.argument.span().start);
                if unary.operator.is_keyword() {
                    self.space();
                } else {
                    self.none();
                }
                self.expr(&unary.argument);
            }
            Expression::UpdateExpression(update) => {
                if update.prefix {
                    self.emit_until(update.argument.span().start);
                    self.none();
                    self.simple_target(&update.argument);
                } else {
                    self.simple_target(&update.argument);
                    self.none();
                    self.emit_until(span.end);
                }
            }
            Expression::BinaryExpression(_) | Expression::LogicalExpression(_) => {
                self.binary(expression, false)
            }
            Expression::PrivateInExpression(private) => {
                self.emit_until(private.left.span.end);
                self.space();
                self.emit_until(private.right.span().start);
                self.space();
                self.expr(&private.right);
            }
            Expression::ConditionalExpression(conditional) => {
                self.doc.open();
                self.expr(&conditional.test);
                self.doc.indent();
                // Prettier aligns each branch under the text after `? ` and `: `.
                for branch in [&conditional.consequent, &conditional.alternate] {
                    self.line(Line::Normal);
                    self.emit_until(branch.span().start);
                    self.space();
                    self.doc.indent();
                    self.expr(branch);
                    self.doc.dedent();
                }
                self.doc.dedent();
                self.doc.close();
            }
            Expression::AssignmentExpression(assignment) => {
                self.doc.open();
                self.target(&assignment.left);
                self.space();
                self.emit_until(assignment.right.span().start);
                self.rhs(&assignment.right, false);
                self.doc.close();
            }
            Expression::SequenceExpression(sequence) => {
                self.doc.open();
                for (index, expression) in sequence.expressions.iter().enumerate() {
                    if index == 1 {
                        self.doc.indent();
                    }
                    if index > 0 {
                        self.none();
                        self.emit_until(expression.span().start);
                        self.line(Line::Normal);
                    }
                    self.expr(expression);
                }
                if sequence.expressions.len() > 1 {
                    self.doc.dedent();
                }
                self.doc.close();
            }
            Expression::ParenthesizedExpression(paren) => {
                let inner = &paren.expression;
                if breakable_in_parens(inner) {
                    self.doc.open();
                    self.emit();
                    self.doc.indent();
                    self.line(Line::Soft);
                    self.test(inner);
                    self.doc.dedent();
                    self.line(Line::Soft);
                    self.emit_until(span.end);
                    self.doc.close();
                } else {
                    self.emit();
                    self.none();
                    self.expr(inner);
                    self.none();
                    self.emit_until(span.end);
                }
            }
            Expression::AwaitExpression(await_expression) => {
                self.emit();
                self.space();
                self.expr(&await_expression.argument);
            }
            Expression::YieldExpression(yield_expression) => {
                self.emit();
                if yield_expression.delegate {
                    self.none();
                    self.emit();
                }
                if let Some(argument) = &yield_expression.argument {
                    self.space();
                    self.expr(argument);
                }
            }
            Expression::ImportExpression(import) => {
                self.emit();
                self.emit_before_paren(span.end);
                self.none();
                let mut arguments: Vec<&Expression> = vec![&import.source];
                if let Some(options) = &import.options {
                    arguments.push(options);
                }
                let starts: Vec<u32> = arguments
                    .iter()
                    .map(|argument| argument.span().start)
                    .collect();
                self.list(span.end, false, &starts, None, false, |layout, index| {
                    layout.expr(arguments[index]);
                });
            }
            _ => (),
        }
        self.emit_until(span.end);
    }

    fn template(&mut self, template: &TemplateLiteral) {
        for expression in &template.expressions {
            self.emit_until(expression.span().start);
            self.none();
            self.expr(expression);
            self.none();
        }
        self.emit_until(template.span.end);
    }

    fn element(&mut self, element: &ArrayExpressionElement) {
        match element {
            ArrayExpressionElement::SpreadElement(spread) => self.spread(spread),
            ArrayExpressionElement::Elision(_) => (),
            _ => {
                if let Some(expression) = element.as_expression() {
                    self.expr(expression);
                }
            }
        }
    }

    fn spread(&mut self, spread: &SpreadElement) {
        self.emit_until(spread.argument.span().start);
        self.none();
        self.expr(&spread.argument);
    }

    fn argument(&mut self, argument: &Argument) {
        match argument {
            Argument::SpreadElement(spread) => self.spread(spread),
            _ => {
                if let Some(expression) = argument.as_expression() {
                    self.expr(expression);
                }
            }
        }
    }

    fn object(&mut self, object: &ObjectExpression) {
        let starts: Vec<u32> = object
            .properties
            .iter()
            .map(|property| property.span().start)
            .collect();
        // Prettier keeps an object expanded when its first key starts a new line.
        let expand = starts.first().is_some_and(|first| {
            self.source[object.span.start as usize..*first as usize].contains('\n')
        });
        self.list(
            object.span.end,
            true,
            &starts,
            None,
            expand,
            |layout, index| match &object.properties[index] {
                ObjectPropertyKind::ObjectProperty(property) => layout.property(property),
                ObjectPropertyKind::SpreadProperty(spread) => layout.spread(spread),
            },
        );
    }

    fn property(&mut self, property: &ObjectProperty) {
        if property.shorthand {
            self.expr(&property.value);
            return;
        }
        if property.method || property.kind != PropertyKind::Init {
            self.modifiers(property.key.span().start, property.computed);
            self.key(&property.key, property.computed);
            if let Expression::FunctionExpression(function) = &property.value {
                self.none();
                self.emit_until(function.params.span.start);
                self.none();
                self.function_tail(function);
            } else {
                self.expr(&property.value);
            }
            return;
        }
        self.key(&property.key, property.computed);
        self.none();
        self.emit_until(property.value.span().start);
        let short = !property.computed && property.key.span().size() <= 2;
        self.rhs(&property.value, short);
    }

    /// Optional chaining and type arguments before `(`.
    fn emit_before_paren(&mut self, end: u32) {
        while self
            .peek()
            .is_some_and(|token| token.kind() != Kind::LParen && token.start() < end)
        {
            self.none();
            self.emit();
        }
        self.none();
    }

    fn arguments(&mut self, end: u32, arguments: &[Argument]) {
        let starts: Vec<u32> = arguments
            .iter()
            .map(|argument| argument.span().start)
            .collect();
        let hug = hug_argument(arguments);
        self.none();
        self.list(end, false, &starts, hug, false, |layout, index| {
            layout.argument(&arguments[index]);
        });
    }

    fn member(&mut self, member: &MemberExpression) {
        self.expr(member.object());
        self.member_link(member);
    }

    fn member_link(&mut self, member: &MemberExpression) {
        match member {
            MemberExpression::ComputedMemberExpression(computed) => {
                self.none();
                self.emit_until(computed.expression.span().start);
                self.none();
                self.expr(&computed.expression);
                self.none();
                self.emit_until(computed.span.end);
            }
            MemberExpression::StaticMemberExpression(member) => {
                self.none();
                self.emit_until(member.property.span.start);
                self.none();
                self.emit_until(member.span.end);
            }
            MemberExpression::PrivateFieldExpression(member) => {
                self.none();
                self.emit_until(member.field.span.start);
                self.none();
                self.emit_until(member.span.end);
            }
        }
    }

    /// One call and every call or member link under it, printed as a loop so
    /// the source's left-deep chains need no stack and no repeated walk. It
    /// breaks like Prettier's member chain, `head.a().b().c()`, before each
    /// call group; an inner call of a chain too short to break is shorter still.
    fn call(&mut self, call: &CallExpression) {
        enum Link<'x, 'a> {
            Call(&'x CallExpression<'a>),
            Member(&'x MemberExpression<'a>),
        }
        let mut links = vec![Link::Call(call)];
        let mut current = &call.callee;
        loop {
            if let Some(member) = current.as_member_expression() {
                links.push(Link::Member(member));
                current = member.object();
            } else if let Expression::CallExpression(inner) = current {
                links.push(Link::Call(inner));
                current = &inner.callee;
            } else {
                break;
            }
        }
        links.reverse();
        // The head keeps its own calls and computed accesses: `$(x)` or `a[0]`.
        let mut first = 0;
        while let Some(link) = links.get(first) {
            match link {
                Link::Call(_) => first += 1,
                Link::Member(MemberExpression::ComputedMemberExpression(_)) => first += 1,
                Link::Member(_) => break,
            }
        }
        let mut groups: Vec<std::ops::Range<usize>> = Vec::new();
        let mut index = first;
        while index < links.len() {
            let start = index;
            index += 1;
            while let Some(link) = links.get(index) {
                match link {
                    Link::Call(_) | Link::Member(MemberExpression::ComputedMemberExpression(_)) => {
                        index += 1
                    }
                    Link::Member(_) => break,
                }
            }
            groups.push(start..index);
        }
        let calls: Vec<&CallExpression> = links
            .iter()
            .filter_map(|link| match link {
                Link::Call(call) => Some(*call),
                Link::Member(_) => None,
            })
            .collect();
        let merge = first == 0
            && match current {
                Expression::ThisExpression(_) => true,
                Expression::Identifier(identifier) => {
                    let name = identifier.name.as_str();
                    name.len() <= 2
                        || name.starts_with(|c: char| c.is_ascii_uppercase())
                        || name.chars().all(|c| c == '$' || c == '_')
                }
                _ => false,
            };
        let cutoff = if merge { 3 } else { 2 };
        let print = |layout: &mut Self, link: &Link| match link {
            Link::Call(call) => {
                layout.emit_before_paren(call.span.end);
                layout.arguments(call.span.end, &call.arguments);
            }
            Link::Member(member) => layout.member_link(member),
        };
        if groups.len() <= cutoff || calls.len() < 3 {
            self.expr(current);
            for link in &links {
                print(self, link);
            }
            return;
        }
        let complex = calls.iter().any(|call| {
            call.arguments.iter().any(|argument| {
                matches!(
                    argument,
                    Argument::FunctionExpression(_) | Argument::ArrowFunctionExpression(_)
                )
            })
        });
        self.doc.open();
        if complex {
            self.doc.force_break();
        }
        self.expr(current);
        for link in &links[..first] {
            print(self, link);
        }
        let mut groups = groups.into_iter();
        if merge && let Some(group) = groups.next() {
            for link in &links[group] {
                print(self, link);
            }
        }
        self.doc.indent();
        for group in groups {
            self.line(Line::Soft);
            for link in &links[group] {
                print(self, link);
            }
        }
        self.doc.dedent();
        self.doc.close();
    }

    /// `in_test`: the enclosing parentheses own the group.
    pub(super) fn binary(&mut self, expression: &Expression, in_test: bool) {
        self.chain(expression, in_test, false);
    }
    /// `flush`: the enclosing layout already indents the chain.
    fn chain(&mut self, expression: &Expression, in_test: bool, flush: bool) {
        let (Some((mut current, right)), Some(root)) =
            (binary_parts(expression), operator(expression))
        else {
            self.expr(expression);
            return;
        };
        let mut operands = vec![right];
        while let Some((left, right)) = binary_parts(current)
            && let Some(op) = operator(current)
            && flattens(root, op)
        {
            operands.push(right);
            current = left;
        }
        operands.push(current);
        operands.reverse();
        let indent = !in_test && !flush;
        if !in_test {
            self.doc.open();
        }
        self.expr(operands[0]);
        if indent {
            self.doc.indent();
        }
        for operand in &operands[1..] {
            self.space();
            self.emit_until(operand.span().start);
            self.line(Line::Normal);
            self.expr(operand);
        }
        if indent {
            self.doc.dedent();
        }
        if !in_test {
            self.doc.close();
        }
    }
    /// An expression whose enclosing layout already indents its lines.
    pub(super) fn indented(&mut self, expression: &Expression) {
        match expression {
            Expression::BinaryExpression(_) | Expression::LogicalExpression(_) => {
                self.emit_until(expression.span().start);
                self.chain(expression, false, true);
                self.emit_until(expression.span().end);
            }
            _ => self.expr(expression),
        }
    }

    pub(super) fn rhs(&mut self, value: &Expression, short_key: bool) {
        let layout = if short_key {
            Rhs::SameLine
        } else {
            rhs_layout(value)
        };
        match layout {
            Rhs::SameLine => {
                self.space();
                self.expr(value);
            }
            Rhs::BreakAfter => {
                self.doc.open();
                self.doc.indent();
                self.line(Line::Normal);
                self.indented(value);
                self.doc.dedent();
                self.doc.close();
            }
            Rhs::Fluid => {
                let group = self.doc.open();
                self.doc.indent();
                self.line(Line::Normal);
                self.doc.dedent();
                self.doc.close();
                self.doc.indent_if(group);
                self.expr(value);
                self.doc.dedent();
            }
        }
    }

    pub(super) fn binding(&mut self, pattern: &BindingPattern) {
        let span = pattern.span();
        self.emit_until(span.start);
        match pattern {
            BindingPattern::BindingIdentifier(_) => self.emit_until(span.end),
            BindingPattern::AssignmentPattern(assignment) => {
                self.binding(&assignment.left);
                self.space();
                self.emit_until(assignment.right.span().start);
                self.space();
                self.expr(&assignment.right);
            }
            BindingPattern::ObjectPattern(object) => {
                let mut starts: Vec<u32> = object
                    .properties
                    .iter()
                    .map(|property| property.span.start)
                    .collect();
                if let Some(rest) = &object.rest {
                    starts.push(rest.span.start);
                }
                let rest = object.rest.as_deref();
                self.list(
                    span.end,
                    true,
                    &starts,
                    None,
                    false,
                    |layout, index| match object.properties.get(index) {
                        Some(property) => {
                            if property.shorthand {
                                layout.binding(&property.value);
                            } else {
                                layout.key(&property.key, property.computed);
                                layout.none();
                                layout.emit_until(property.value.span().start);
                                layout.space();
                                layout.binding(&property.value);
                            }
                        }
                        None => {
                            if let Some(rest) = rest {
                                layout.rest(rest);
                            }
                        }
                    },
                );
            }
            BindingPattern::ArrayPattern(array) => {
                let mut starts: Vec<u32> = Vec::new();
                let mut previous = array.span.start + 1;
                for element in &array.elements {
                    let start = element
                        .as_ref()
                        .map_or(previous, |element| element.span().start);
                    starts.push(start);
                    previous = element.as_ref().map_or(start, |element| element.span().end);
                }
                if let Some(rest) = &array.rest {
                    starts.push(rest.span.start);
                }
                let rest = array.rest.as_deref();
                let holes = array.elements.iter().any(Option::is_none);
                if holes {
                    // Positions of holes are only implied by commas; keep them flat.
                    self.emit_until(span.end);
                } else {
                    self.list(
                        span.end,
                        false,
                        &starts,
                        None,
                        false,
                        |layout, index| match array.elements.get(index) {
                            Some(Some(element)) => layout.binding(element),
                            Some(None) => (),
                            None => {
                                if let Some(rest) = rest {
                                    layout.rest(rest);
                                }
                            }
                        },
                    );
                }
            }
        }
        self.emit_until(span.end);
    }

    pub(super) fn target(&mut self, target: &AssignmentTarget) {
        if let Some(simple) = target.as_simple_assignment_target() {
            self.simple_target(simple);
        } else {
            self.emit_until(target.span().end);
        }
    }

    fn simple_target(&mut self, target: &SimpleAssignmentTarget) {
        match target.as_member_expression() {
            Some(member) => self.member(member),
            None => self.emit_until(target.span().end),
        }
    }
}
