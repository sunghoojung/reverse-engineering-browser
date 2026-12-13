//! Prettier's layout choices that depend only on the syntax: which bodies
//! stay on the line, which operators flatten, how a right-hand side breaks
//! and which call argument hugs its parentheses.
use super::Rhs;
use oxc_ast::ast::*;
use oxc_syntax::precedence::{GetPrecedence, Precedence};

pub(super) fn same_line_body(body: &Expression) -> bool {
    matches!(
        body,
        Expression::ArrayExpression(_)
            | Expression::ObjectExpression(_)
            | Expression::ArrowFunctionExpression(_)
            | Expression::TemplateLiteral(_)
            | Expression::TaggedTemplateExpression(_)
            | Expression::ParenthesizedExpression(_)
    )
}

pub(super) fn breakable_in_parens(inner: &Expression) -> bool {
    matches!(
        inner,
        Expression::BinaryExpression(_)
            | Expression::LogicalExpression(_)
            | Expression::SequenceExpression(_)
            | Expression::ConditionalExpression(_)
            | Expression::AssignmentExpression(_)
    )
}

pub(super) fn binary_parts<'x, 'a>(
    expression: &'x Expression<'a>,
) -> Option<(&'x Expression<'a>, &'x Expression<'a>)> {
    match expression {
        Expression::BinaryExpression(binary) => Some((&binary.left, &binary.right)),
        Expression::LogicalExpression(logical) => Some((&logical.left, &logical.right)),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Operator {
    Binary(BinaryOperator),
    Logical(LogicalOperator),
}

pub(super) fn operator(expression: &Expression) -> Option<Operator> {
    match expression {
        Expression::BinaryExpression(binary) => Some(Operator::Binary(binary.operator)),
        Expression::LogicalExpression(logical) => Some(Operator::Logical(logical.operator)),
        _ => None,
    }
}

/// Prettier's `shouldFlatten`.
pub(super) fn flattens(parent: Operator, child: Operator) -> bool {
    let precedence = |op: Operator| match op {
        Operator::Binary(op) => op.precedence(),
        Operator::Logical(op) => op.precedence(),
    };
    if precedence(parent) as u8 != precedence(child) as u8 {
        return false;
    }
    match (parent, child) {
        (Operator::Logical(parent), Operator::Logical(child)) => parent == child,
        (Operator::Binary(parent), Operator::Binary(child)) => {
            let group = precedence(Operator::Binary(parent));
            !matches!(group, Precedence::Exponentiation | Precedence::Equals)
                && !(parent != child && matches!(group, Precedence::Multiply | Precedence::Shift))
        }
        _ => false,
    }
}

/// A subset of Prettier's assignment layouts.
pub(super) fn rhs_layout(value: &Expression) -> Rhs {
    match value {
        Expression::FunctionExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::ClassExpression(_)
        | Expression::TemplateLiteral(_)
        | Expression::TaggedTemplateExpression(_) => Rhs::SameLine,
        Expression::CallExpression(call) if call.callee.is_specific_id("require") => Rhs::SameLine,
        Expression::BinaryExpression(_) | Expression::SequenceExpression(_) => Rhs::BreakAfter,
        Expression::LogicalExpression(logical) => {
            let inline = match &logical.right {
                Expression::ObjectExpression(object) => !object.properties.is_empty(),
                Expression::ArrayExpression(array) => !array.elements.is_empty(),
                _ => false,
            };
            if inline { Rhs::Fluid } else { Rhs::BreakAfter }
        }
        Expression::ConditionalExpression(conditional)
            if matches!(
                conditional.test,
                Expression::BinaryExpression(_) | Expression::LogicalExpression(_)
            ) =>
        {
            Rhs::BreakAfter
        }
        Expression::StringLiteral(_) => Rhs::BreakAfter,
        Expression::StaticMemberExpression(member) if is_member_chain(&member.object) => {
            Rhs::BreakAfter
        }
        _ => Rhs::Fluid,
    }
}

fn is_member_chain(expression: &Expression) -> bool {
    match expression {
        Expression::StaticMemberExpression(member) => is_member_chain(&member.object),
        Expression::Identifier(_) | Expression::ThisExpression(_) => true,
        _ => false,
    }
}

/// Prettier's `shouldGroupLast` and `shouldGroupFirst`, simplified.
pub(super) fn hug_argument(arguments: &[Argument]) -> Option<usize> {
    let expandable = |argument: &Argument| match argument {
        Argument::ObjectExpression(object) => !object.properties.is_empty(),
        Argument::ArrayExpression(array) => !array.elements.is_empty(),
        Argument::FunctionExpression(_) => true,
        Argument::ArrowFunctionExpression(arrow) => match &arrow.body {
            ArrowFunctionBody::FunctionBody(_) => true,
            body => matches!(
                body.as_expression(),
                Some(
                    Expression::ObjectExpression(_)
                        | Expression::ArrayExpression(_)
                        | Expression::ArrowFunctionExpression(_)
                        | Expression::CallExpression(_)
                        | Expression::ConditionalExpression(_)
                )
            ),
        },
        _ => false,
    };
    let last = arguments.last()?;
    let penultimate = arguments
        .len()
        .checked_sub(2)
        .map(|index| &arguments[index]);
    if expandable(last)
        && penultimate.is_none_or(|penultimate| {
            std::mem::discriminant(penultimate) != std::mem::discriminant(last)
        })
    {
        return Some(arguments.len() - 1);
    }
    if let [first, second] = arguments {
        let block_function = match first {
            Argument::FunctionExpression(_) => true,
            Argument::ArrowFunctionExpression(arrow) => {
                matches!(arrow.body, ArrowFunctionBody::FunctionBody(_))
            }
            _ => false,
        };
        let simple_second = !expandable(second)
            && !matches!(
                second,
                Argument::FunctionExpression(_)
                    | Argument::ArrowFunctionExpression(_)
                    | Argument::ConditionalExpression(_)
            );
        if block_function && simple_second {
            return Some(0);
        }
    }
    None
}
