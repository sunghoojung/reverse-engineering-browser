//! Enough of JavaScript for a breakpoint condition, a watch expression and a
//! logpoint: literals, identifiers, `.length`, one index, one assignment, and
//! left-associative binary operators with no precedence. The contract says so,
//! and a watch the fixture cannot parse is an `invalid_input`, never a guess.

use super::{Engine, program::Val};

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Ident(String),
    Int(i64),
    Str(String),
    Op(&'static str),
}

fn tokenize(source: &str) -> std::result::Result<Vec<Token>, String> {
    const OPERATORS: [&str; 11] = ["===", "!==", "<=", ">=", "=", "<", ">", "+", "-", "*", "."];
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0usize;
    while at < bytes.len() {
        let byte = bytes[at];
        if byte.is_ascii_whitespace() {
            at += 1;
        } else if byte.is_ascii_digit() {
            let start = at;
            while at < bytes.len() && bytes[at].is_ascii_digit() {
                at += 1;
            }
            let text = &source[start..at];
            tokens.push(Token::Int(
                text.parse()
                    .map_err(|_| "number is out of range".to_owned())?,
            ));
        } else if byte == b'_' || byte == b'$' || byte.is_ascii_alphabetic() {
            let start = at;
            while at < bytes.len()
                && (bytes[at] == b'_' || bytes[at] == b'$' || bytes[at].is_ascii_alphanumeric())
            {
                at += 1;
            }
            tokens.push(Token::Ident(source[start..at].to_owned()));
        } else if byte == b'"' || byte == b'\'' {
            let quote = byte;
            at += 1;
            let start = at;
            while at < bytes.len() && bytes[at] != quote {
                at += 1;
            }
            if at >= bytes.len() {
                return Err("string is not closed".into());
            }
            tokens.push(Token::Str(source[start..at].to_owned()));
            at += 1;
        } else if byte == b'[' || byte == b']' {
            tokens.push(Token::Op(if byte == b'[' { "[" } else { "]" }));
            at += 1;
        } else if let Some(operator) = OPERATORS
            .iter()
            .find(|operator| source[at..].starts_with(**operator))
        {
            tokens.push(Token::Op(operator));
            at += operator.len();
        } else {
            return Err(format!("unexpected character at byte {at}"));
        }
        if tokens.len() > 128 {
            return Err("expression is too long".into());
        }
    }
    if tokens.is_empty() {
        return Err("expression is empty".into());
    }
    Ok(tokens)
}

fn apply(operator: &str, left: &Val, right: &Val) -> std::result::Result<Val, String> {
    let equal = left == right;
    Ok(match (operator, left, right) {
        ("===", _, _) => Val::Int(i64::from(equal)),
        ("!==", _, _) => Val::Int(i64::from(!equal)),
        ("+", Val::Str(left), right) => Val::Str(format!("{left}{}", plain(right))),
        ("+", left, Val::Str(right)) => Val::Str(format!("{}{right}", plain(left))),
        ("+", Val::Int(left), Val::Int(right)) => Val::Int(left.saturating_add(*right)),
        ("-", Val::Int(left), Val::Int(right)) => Val::Int(left.saturating_sub(*right)),
        ("*", Val::Int(left), Val::Int(right)) => Val::Int(left.saturating_mul(*right)),
        ("<", Val::Int(left), Val::Int(right)) => Val::Int(i64::from(left < right)),
        (">", Val::Int(left), Val::Int(right)) => Val::Int(i64::from(left > right)),
        ("<=", Val::Int(left), Val::Int(right)) => Val::Int(i64::from(left <= right)),
        (">=", Val::Int(left), Val::Int(right)) => Val::Int(i64::from(left >= right)),
        _ => return Err(format!("{operator} is not defined for these values")),
    })
}

fn plain(value: &Val) -> String {
    match value {
        Val::Str(text) => text.clone(),
        other => other.text(),
    }
}

/// Whether the text can be an expression at all, which V8 asks of a condition
/// before it sets it. What the names in it mean is found when it runs.
pub(super) fn compiles(source: &str) -> std::result::Result<(), String> {
    let mut value = true;
    let tokens = tokenize(source)?;
    let mut at = 0;
    while at < tokens.len() {
        match (&tokens[at], value) {
            (Token::Op(_), true) => return Err(format!("unexpected token {at}")),
            (Token::Op("." | "["), false) => at += 1,
            (Token::Op(_), false) => value = true,
            (_, true) => value = false,
            (_, false) => return Err("expected an operator".into()),
        }
        at += 1;
        if tokens.get(at) == Some(&Token::Op("]")) {
            at += 1;
        }
    }
    if value {
        return Err("unexpected end of input".into());
    }
    Ok(())
}

impl Engine {
    /// `index` counts from the innermost frame, as the contract numbers them.
    pub(super) fn evaluate_in_frame(
        &mut self,
        index: usize,
        source: &str,
        allow_assignment: bool,
    ) -> std::result::Result<Val, String> {
        if self.stack.is_empty() {
            return Err("no frame is paused".into());
        }
        let depth = self
            .stack
            .len()
            .checked_sub(index + 1)
            .ok_or_else(|| "frame index is past the stack".to_owned())?;
        let tokens = tokenize(source)?;
        if allow_assignment
            && tokens.len() > 2
            && matches!(tokens[1], Token::Op("="))
            && let Token::Ident(name) = &tokens[0]
        {
            let value = self.evaluate_tokens(&tokens[2..], depth)?;
            let name = name.clone();
            if self.stack[depth].env.contains_key(&name) || !self.globals.contains_key(&name) {
                self.stack[depth].env.insert(name, value.clone());
            } else {
                self.globals.insert(name, value.clone());
            }
            return Ok(value);
        }
        self.evaluate_tokens(&tokens, depth)
    }

    pub(super) fn eval(&self, source: &str, depth: usize) -> std::result::Result<Val, String> {
        self.evaluate_tokens(&tokenize(source)?, depth)
    }

    fn evaluate_tokens(&self, tokens: &[Token], depth: usize) -> std::result::Result<Val, String> {
        let (mut value, mut at) = self.primary(tokens, 0, depth)?;
        while at < tokens.len() {
            let Token::Op(operator) = tokens[at] else {
                return Err("expected an operator".into());
            };
            if operator == "=" || operator == "." || operator == "[" || operator == "]" {
                return Err("expected an operator".into());
            }
            let (right, next) = self.primary(tokens, at + 1, depth)?;
            value = apply(operator, &value, &right)?;
            at = next;
        }
        Ok(value)
    }

    fn primary(
        &self,
        tokens: &[Token],
        at: usize,
        depth: usize,
    ) -> std::result::Result<(Val, usize), String> {
        match tokens.get(at) {
            Some(Token::Int(value)) => Ok((Val::Int(*value), at + 1)),
            Some(Token::Str(value)) => Ok((Val::Str(value.clone()), at + 1)),
            Some(Token::Ident(name)) => {
                let base = self
                    .lookup(name, depth)
                    .ok_or_else(|| format!("{name} is not defined"))?;
                match (tokens.get(at + 1), tokens.get(at + 2)) {
                    (Some(Token::Op(".")), Some(Token::Ident(member))) if member == "length" => {
                        let length = match &base {
                            Val::Arr(items) => items.len(),
                            Val::Str(text) => text.chars().count(),
                            _ => return Err(format!("{name} has no length")),
                        };
                        Ok((Val::Int(length as i64), at + 3))
                    }
                    (Some(Token::Op("[")), Some(Token::Int(index))) => {
                        if tokens.get(at + 3) != Some(&Token::Op("]")) {
                            return Err("index is not closed".into());
                        }
                        let Val::Arr(items) = &base else {
                            return Err(format!("{name} is not indexable"));
                        };
                        let item = usize::try_from(*index)
                            .ok()
                            .and_then(|index| items.get(index))
                            .copied();
                        Ok((item.map_or(Val::Undefined, Val::Int), at + 4))
                    }
                    _ => Ok((base, at + 1)),
                }
            }
            _ => Err("expected a value".into()),
        }
    }
}
