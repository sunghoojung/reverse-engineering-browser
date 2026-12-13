//! Prettier-style JavaScript layout over Oxc tokens. Every printed token is
//! its original source slice; only whitespace between tokens is chosen.
mod expressions;
mod rules;
mod spacing;
mod statements;
#[cfg(test)]
mod tests;

use crate::source_format_doc::{Doc, Line};
use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_parser::{Kind, Parser, Token, config::TokensParserConfig};
use oxc_span::SourceType;
use spacing::{default_space, hazard};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    Parse,
    /// Re-lexing the output did not reproduce the original tokens.
    Fidelity,
}

pub(crate) fn format(source: &str) -> Result<String, Refusal> {
    // Sloppy scripts first: most captured bundles are classic scripts.
    for source_type in [SourceType::mjs().with_script(true), SourceType::mjs()] {
        if let Some((text, tokens, comments)) = layout(source, source_type) {
            verify(source, &text, source_type, &tokens, &comments)?;
            return Ok(text);
        }
    }
    Err(Refusal::Parse)
}

type Laid = (String, Vec<Token>, Vec<(u32, u32)>);

/// Parses and prints; the parse arena is released before verification.
fn layout(source: &str, source_type: SourceType) -> Option<Laid> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type)
        .with_config(TokensParserConfig)
        .parse();
    if parsed.fatal_error || !parsed.diagnostics.is_empty() {
        return None;
    }
    let tokens: Vec<Token> = parsed
        .tokens
        .iter()
        .copied()
        .filter(|token| token.kind() != Kind::Eof)
        .collect();
    let comments = parsed
        .program
        .comments
        .iter()
        .map(|comment| (comment.span.start, comment.span.end))
        .collect();
    let mut layout = Layout::new(source, &tokens, &parsed.program.comments);
    layout.program(&parsed.program);
    let text = layout.doc.print(source);
    drop(layout);
    Some((text, tokens, comments))
}

/// The output must lex to the same token texts and comments, in order.
fn verify(
    source: &str,
    output: &str,
    source_type: SourceType,
    tokens: &[Token],
    comments: &[(u32, u32)],
) -> Result<(), Refusal> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, output, source_type)
        .with_config(TokensParserConfig)
        .parse();
    if parsed.fatal_error || !parsed.diagnostics.is_empty() {
        return Err(Refusal::Fidelity);
    }
    fn slice(text: &str, start: u32, end: u32) -> &str {
        &text[start as usize..end as usize]
    }
    let original = tokens
        .iter()
        .map(|token| (token.kind(), slice(source, token.start(), token.end())));
    let printed = parsed
        .tokens
        .iter()
        .filter(|token| token.kind() != Kind::Eof)
        .map(|token| (token.kind(), slice(output, token.start(), token.end())));
    let original_comments = comments
        .iter()
        .map(|&(start, end)| slice(source, start, end));
    let printed_comments = parsed
        .program
        .comments
        .iter()
        .map(|comment| slice(output, comment.span.start, comment.span.end));
    if !original.eq(printed) || !original_comments.eq(printed_comments) {
        return Err(Refusal::Fidelity);
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Sep {
    Default,
    None,
    Space,
    Line(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rhs {
    SameLine,
    BreakAfter,
    Fluid,
}

#[derive(Clone, Copy)]
struct Note {
    start: u32,
    end: u32,
    line: bool,
}

struct Layout<'s, 't> {
    source: &'s str,
    tokens: &'t [Token],
    comments: Vec<Note>,
    next: usize,
    next_comment: usize,
    doc: Doc,
    prev: Option<Token>,
    /// The previous token is a property name after `.` or `?.`.
    prev_property: bool,
    prev_comment: bool,
    last_end: u32,
    sep: Sep,
}

impl<'s, 't> Layout<'s, 't> {
    fn new(source: &'s str, tokens: &'t [Token], comments: &[Comment]) -> Self {
        let comments = comments
            .iter()
            .map(|comment| Note {
                start: comment.span.start,
                end: comment.span.end,
                line: matches!(
                    comment.kind,
                    CommentKind::Line | CommentKind::HtmlOpen | CommentKind::HtmlClose
                ),
            })
            .collect();
        Self {
            source,
            tokens,
            comments,
            next: 0,
            next_comment: 0,
            doc: Doc::new(tokens.len() * 2 + 16),
            prev: None,
            prev_property: false,
            prev_comment: false,
            last_end: 0,
            sep: Sep::Default,
        }
    }

    fn peek(&self) -> Option<Token> {
        self.tokens.get(self.next).copied()
    }
    fn peek_kind(&self) -> Option<Kind> {
        self.peek().map(|token| token.kind())
    }
    fn emit(&mut self) {
        let Some(token) = self.peek() else {
            return;
        };
        self.leading_comments(token.start());
        self.separate(token);
        self.doc.text(token.start(), token.end());
        self.prev_property = matches!(
            self.prev.map(|prev| prev.kind()),
            Some(Kind::Dot | Kind::QuestionDot)
        ) && token.kind().is_identifier_name();
        self.prev = Some(token);
        self.prev_comment = false;
        self.last_end = token.end();
        self.next += 1;
        self.sep = Sep::Default;
        self.trailing_comments();
    }
    fn emit_until(&mut self, end: u32) {
        while self.peek().is_some_and(|token| token.start() < end) {
            self.emit();
        }
    }
    /// Emits every token before the one that ends at `end`.
    fn emit_before_last(&mut self, end: u32) {
        while self.peek().is_some_and(|token| token.end() < end) {
            self.emit();
        }
    }
    fn space(&mut self) {
        self.sep = Sep::Space;
    }
    fn none(&mut self) {
        self.sep = Sep::None;
    }
    fn line(&mut self, line: Line) {
        let at = self.doc.line(line);
        self.sep = Sep::Line(at);
    }
    fn hard(&mut self, blank: bool) {
        self.line(if blank { Line::Blank } else { Line::Hard });
    }

    fn separate(&mut self, token: Token) {
        if self.prev_comment {
            match self.sep {
                Sep::Line(at) => self.doc.harden_soft(at),
                Sep::None => (),
                Sep::Default | Sep::Space => self.doc.space(),
            }
            return;
        }
        let Some(prev) = self.prev else {
            return;
        };
        let hazard = hazard(self.source, prev, token);
        match self.sep {
            Sep::Line(at) => {
                if hazard {
                    self.doc.harden_soft(at);
                }
            }
            Sep::None => {
                if hazard {
                    self.doc.space();
                }
            }
            Sep::Space => self.doc.space(),
            Sep::Default => {
                if hazard || default_space(prev, token, self.prev_property) {
                    self.doc.space();
                }
            }
        }
    }

    fn leading_comments(&mut self, before: u32) {
        while let Some(comment) = self.comments.get(self.next_comment).copied()
            && comment.start < before
        {
            let gap = &self.source[self.last_end as usize..comment.start as usize];
            let newlines = gap.matches('\n').count();
            if newlines > 0 && (self.prev.is_some() || self.prev_comment) {
                self.hard(newlines > 1);
            }
            self.comment(comment, before);
        }
    }
    fn trailing_comments(&mut self) {
        let before = self
            .peek()
            .map_or(self.source.len() as u32, |token| token.start());
        // Only comments that end the line stay with the previous token.
        while let Some(comment) = self.comments.get(self.next_comment).copied()
            && comment.start < before
            && !self.source[self.last_end as usize..comment.start as usize].contains('\n')
            && (comment.line || self.ends_line(comment.end, before))
        {
            self.comment(comment, before);
        }
    }
    fn ends_line(&self, end: u32, before: u32) -> bool {
        let next = self
            .comments
            .get(self.next_comment + 1)
            .map_or(before, |next| next.start.min(before));
        self.source[end as usize..next.max(end) as usize].contains('\n')
    }
    /// An unprinted comment lies inside `span`, after its opening token.
    fn comment_within(&self, span: oxc_span::Span) -> bool {
        self.comments[self.next_comment..]
            .iter()
            .take_while(|comment| comment.start < span.end)
            .any(|comment| comment.start > span.start)
    }
    fn comment(&mut self, comment: Note, before: u32) {
        let opener = matches!(
            self.prev.map(|prev| prev.kind()),
            Some(Kind::LParen | Kind::LBrack)
        ) && comment.start == self.last_end;
        match self.sep {
            Sep::Line(_) | Sep::None => (),
            Sep::Default | Sep::Space => {
                if (self.prev.is_some() || self.prev_comment) && !opener {
                    self.doc.space();
                }
            }
        }
        self.doc.text(comment.start, comment.end);
        self.prev_comment = true;
        self.last_end = comment.end;
        self.next_comment += 1;
        let next = self
            .comments
            .get(self.next_comment)
            .map_or(before, |next| next.start.min(before))
            .max(comment.end);
        let after = &self.source[comment.end as usize..next as usize];
        if comment.line || after.contains('\n') {
            self.hard(after.matches('\n').count() > 1);
        } else {
            self.space();
        }
    }

    fn blank_between(&self, end: u32, start: u32) -> bool {
        let gap = &self.source[end.min(start) as usize..start as usize];
        let mut newline = false;
        for byte in gap.bytes() {
            match byte {
                b'\n' if newline => return true,
                b'\n' => newline = true,
                b' ' | b'\t' | b'\r' => (),
                _ => newline = false,
            }
        }
        false
    }

    /// `(a, b)`, `[a, b]` or `{ a, b }`: flat when it fits, else one item per line.
    fn list(
        &mut self,
        end: u32,
        spaced: bool,
        starts: &[u32],
        hug: Option<usize>,
        expand: bool,
        mut each: impl FnMut(&mut Self, usize),
    ) {
        self.doc.open();
        if expand {
            self.doc.force_break();
        }
        let opener = self.peek().map_or(end, |token| token.start());
        let commented = spaced && self.comment_within(oxc_span::Span::new(opener, end));
        self.emit();
        if starts.is_empty() && commented {
            self.doc.indent();
            self.hard(false);
            self.leading_comments(end.saturating_sub(1));
            self.doc.dedent();
            self.hard(false);
            self.emit_until(end);
            self.doc.close();
            return;
        }
        if starts.is_empty() {
            self.none();
            self.emit_before_last(end);
            self.leading_comments(end.saturating_sub(1));
            self.none();
            self.emit_until(end);
            self.doc.close();
            return;
        }
        self.doc.indent();
        self.line(if spaced { Line::Normal } else { Line::Soft });
        let mut previous_end = None;
        for (index, start) in starts.iter().enumerate() {
            if index > 0 {
                self.none();
                self.emit_until(*start);
                let blank =
                    spaced && previous_end.is_some_and(|end| self.blank_between(end, *start));
                if blank {
                    self.hard(true);
                } else {
                    self.line(Line::Normal);
                }
            }
            if hug == Some(index) {
                self.doc.hug_next();
            }
            each(self, index);
            previous_end = Some(self.last_end);
        }
        self.none();
        self.emit_before_last(end);
        self.leading_comments(end.saturating_sub(1));
        self.doc.dedent();
        self.line(if spaced { Line::Normal } else { Line::Soft });
        self.none();
        self.emit_until(end);
        self.doc.close();
    }
}
