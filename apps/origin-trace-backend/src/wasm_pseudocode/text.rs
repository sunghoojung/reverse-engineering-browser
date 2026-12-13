//! Text the lift writes: the display name chosen from the module's names and
//! quoted as an identifier, names bounded at both ends, clipped lines, float
//! constants and joined operands.
use super::{Expr, MAX_NAME_BYTES, MAX_STORED_NAME_BYTES, Names};

/// The one place a function's display name is chosen, in this order: the
/// name section, an export, an import's `module.field`, then `f<index>`.
/// Every line of the readable view and its callee table reads names through
/// here, so another name source (analyst names) is added in this function.
pub(super) fn display_name(names: &Names, index: u32) -> (String, &'static str) {
    if let Some(name) = names.section.get(&index) {
        return (identifier(name, index), "name_section");
    }
    if let Some(name) = names.exports.get(&index) {
        return (identifier(name, index), "export");
    }
    if let Some(name) = names.imports.get(&index) {
        return (identifier(name, index), "import");
    }
    (format!("f{index}"), "index")
}

/// A module name used as written when it reads as an identifier, otherwise
/// quoted with control characters escaped, so it stays one inert line. A
/// name shaped like the lift's own `p0`, `l3`, `t9`, `g1` or `L2` is quoted
/// so it can never read as a local, temporary, global or label.
pub(super) fn identifier(name: &str, index: u32) -> String {
    let plain = !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_$.:<>".contains(c));
    let reserved = name.len() > 1
        && b"pltgLf".contains(&name.as_bytes()[0])
        && name.as_bytes()[1..].iter().all(u8::is_ascii_digit);
    if plain && !reserved {
        return name.to_owned();
    }
    let escaped: String = name.chars().flat_map(char::escape_debug).collect();
    if escaped.len() <= MAX_NAME_BYTES {
        return format!("\"{escaped}\"");
    }
    // The raw name is cut on whole characters and each kept character is
    // escaped as a unit, so a cut never splits an escape: the printed name
    // can neither end inside the quotes on a lone backslash nor contain a
    // bare quote that closes them early and reads as code after it. Names
    // that differ only in a long middle would still print alike, so a
    // shortened name carries its function index.
    let keep = MAX_NAME_BYTES - 3;
    let head_budget = keep * 3 / 5;
    let mut head = String::new();
    for character in name.chars() {
        let piece: String = character.escape_debug().collect();
        if head.len() + piece.len() > head_budget {
            break;
        }
        head.push_str(&piece);
    }
    let mut tail: Vec<String> = Vec::new();
    let mut tail_bytes = 0;
    for character in name.chars().rev() {
        let piece: String = character.escape_debug().collect();
        if tail_bytes + piece.len() > keep - head.len() {
            break;
        }
        tail_bytes += piece.len();
        tail.push(piece);
    }
    tail.reverse();
    format!("\"{head}...{}\"#{index}", tail.concat())
}

/// Text cut to at most `limit` bytes around a `...`, keeping its start and
/// its end: overloads and numbered clones of one demangled name differ at
/// the end, so a head-only cut would print them all the same.
fn head_and_tail(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let keep = limit - 3;
    let mut head = keep * 3 / 5;
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = text.len() - (keep - head);
    while !text.is_char_boundary(tail) {
        tail += 1;
    }
    format!("{}...{}", &text[..head], &text[tail..])
}

/// A module name kept for display. Its start and end survive, so names
/// that differ only in a long middle are the only ones that can collide.
pub(super) fn bounded(name: &str) -> String {
    head_and_tail(name, MAX_STORED_NAME_BYTES)
}

pub(super) fn clip(text: &mut String, limit: usize) -> bool {
    if text.len() <= limit {
        return false;
    }
    let mut cut = limit;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text.truncate(cut);
    text.push_str(" [text limited]");
    true
}

pub(super) fn float32(bits: u32) -> String {
    let value = f32::from_bits(bits);
    if value.is_finite() {
        format!("{value:?}f")
    } else {
        format!("f32.from_bits(0x{bits:08x})")
    }
}
pub(super) fn float64(bits: u64) -> String {
    let value = f64::from_bits(bits);
    if value.is_finite() {
        format!("{value:?}")
    } else {
        format!("f64.from_bits(0x{bits:016x})")
    }
}

pub(super) fn joined(values: &[Expr]) -> String {
    values
        .iter()
        .map(|value| value.text.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}
