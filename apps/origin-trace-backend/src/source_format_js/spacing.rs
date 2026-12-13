//! The space between two adjacent tokens: the hazards that would make them
//! lex differently, and Prettier's spacing when the layout states none.
use oxc_parser::{Kind, Token};

fn word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$' | b'\\') || byte >= 0x80
}

/// Adjacent tokens that would lex differently without a space.
pub(super) fn hazard(source: &str, prev: Token, next: Token) -> bool {
    let before = &source.as_bytes()[prev.start() as usize..prev.end() as usize];
    let after = &source.as_bytes()[next.start() as usize..next.end() as usize];
    let (Some(&last), Some(&first)) = (before.last(), after.first()) else {
        return false;
    };
    (word_byte(last) && word_byte(first))
        || (last == b'+' && first == b'+')
        || (last == b'-' && first == b'-')
        || (last == b'/' && matches!(first, b'/' | b'*'))
        || (prev.kind() == Kind::RegExp && word_byte(first))
        || (prev.kind() == Kind::Decimal && first == b'.' && before.iter().all(u8::is_ascii_digit))
        || (last == b'<' && first == b'!')
        || (before.ends_with(b"--") && first == b'>')
}

/// Prettier spacing between two tokens when the layout states no preference.
pub(super) fn default_space(prev: Token, next: Token, prev_property: bool) -> bool {
    use Kind::*;
    let (before, after) = (prev.kind(), next.kind());
    if before == Comma && after == Comma {
        return true;
    }
    if matches!(
        after,
        RParen
            | RBrack
            | Comma
            | Semicolon
            | Dot
            | QuestionDot
            | TemplateMiddle
            | TemplateTail
            | Colon
    ) {
        return false;
    }
    if matches!(
        before,
        LParen
            | LBrack
            | Dot
            | QuestionDot
            | Dot3
            | Bang
            | Tilde
            | TemplateHead
            | TemplateMiddle
            | At
    ) {
        return false;
    }
    if before == LCurly && after == RCurly {
        return false;
    }
    if matches!(
        after,
        LParen | LBrack | NoSubstitutionTemplate | TemplateHead
    ) {
        return !(prev_property || callable_end(before));
    }
    true
}

fn callable_end(kind: Kind) -> bool {
    use Kind::*;
    matches!(
        kind,
        This | Super
            | Import
            | True
            | False
            | Null
            | RParen
            | RBrack
            | RCurly
            | Str
            | RegExp
            | NoSubstitutionTemplate
            | TemplateTail
            | PrivateIdentifier
    ) || kind.is_number()
        || (kind.is_identifier_name() && !kind.is_reserved_keyword())
}
