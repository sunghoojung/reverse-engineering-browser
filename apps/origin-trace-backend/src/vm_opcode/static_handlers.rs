//! Static handler recovery for a JavaScript dispatch region: integer switch
//! cases, indexed handler assignments, numeric object maps and function arrays,
//! each cited by its source byte range, with a static operand-width guess.
//! Recovery is the unchanged path that also decides the tier; the opcode-claim
//! gate only removes claims from its output afterwards.
use crate::vm;
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

mod selector;

use selector::{SelectorFacts, direct_selector};

static FUNCTION_SIGNATURE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:\bfunction\b[^{}]{0,1024}|\([^(){}]{0,1024}\)\s*=>|[A-Za-z_$][\w$]*\s*=>)\s*\{")
        .expect("function signature")
});
static SWITCH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bswitch\s*\(").expect("switch"));
static CASE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bcase\s+(0x[0-9a-f]+|\d+)\s*:").expect("integer case"));
static INDEXED_HANDLER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(handlers?|opcodes?)\s*\[\s*(0x[0-9a-f]+|\d+)\s*\]\s*=\s*(?:function\b|\([^)]*\)\s*=>|[A-Za-z_$][\w$]*\s*=>)",
    )
    .expect("indexed handler")
});
static COMPUTED_HANDLER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:handlers?|opcodes?)\s*\[\s*([^\]]+)\s*\]\s*=\s*(?:function\b|\([^)]*\)\s*=>|[A-Za-z_$][\w$]*\s*=>)",
    )
    .expect("computed handler")
});
static INDEXED_DISPATCH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b([A-Za-z_$][\w$]*)\s*\[((?:[^\[\]]+|\[[^\[\]]*\])+)\]\s*\(")
        .expect("indexed dispatch")
});
/// `h = t[selector]` for a callable temporary, and `t = ops` for an alias.
static ALIASED_READ: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b([A-Za-z_$][\w$]*)\s*=\s*((?:[A-Za-z_$][\w$]*\.)*[A-Za-z_$][\w$]*)\s*\[((?:[^\[\]]+|\[[^\[\]]*\])+)\]\s*(?:[;,)\n]|$)")
        .expect("aliased read")
});
static TABLE_ALIAS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b([A-Za-z_$][\w$]*)\s*=\s*((?:[A-Za-z_$][\w$]*\.)*[A-Za-z_$][\w$]*)\s*(?:[;,)\n]|$)",
    )
    .expect("table alias")
});
static CALLED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b([A-Za-z_$][\w$]*)\s*(?:\(|\.\s*(?:call|apply)\s*\()").expect("called name")
});
static NUMERIC_OBJECT_ENTRY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?im)\b(0x[0-9a-f]+|\d+)\s*:\s*(?:function\b|\([^)]*\)\s*=>|[A-Za-z_$][\w$]*\s*=>)",
    )
    .expect("numeric object handler")
});
static NUMERIC_METHOD_ENTRY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)\b(0x[0-9a-f]+|\d+)\s*\([^)]*\)\s*\{").expect("numeric object method")
});
static COMPUTED_OBJECT_ENTRY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)\[[^\]]+\]\s*:\s*(?:function\b|\([^)]*\)\s*=>)")
        .expect("computed object handler")
});
static STACK_IDENTIFIER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bstack\b").expect("stack identifier"));
static REGISTER_IDENTIFIER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:regs|registers?)\b").expect("register identifier"));
static CASE_BOUNDARY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bcase\b[^:;{}]*:|\bdefault\s*:").expect("case boundary"));
static BYTE_READ: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b((?:[A-Za-z_$][\w$]*\.)?(?:program|bytecode|code|instructions|bytes))\s*\[\s*((?:[A-Za-z_$][\w$]*\.)?(?:pc|ip|instructionPointer|offset|cursor))\s*(?:(\+\+)|\+\s*([0-9]+))?\s*\]")
        .expect("adjacent byte read")
});
static CONDITIONAL_READ: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:if|for|while|switch|try|catch)\b|\?|&&|\|\|").expect("conditional read")
});

fn integer(text: &str) -> Option<u32> {
    if text.starts_with("0x") || text.starts_with("0X") {
        u32::from_str_radix(&text[2..], 16).ok()
    } else {
        text.parse().ok()
    }
}

fn matching(bytes: &[u8], opening: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    for (index, byte) in bytes.iter().enumerate().skip(opening) {
        if *byte == open {
            depth += 1;
        } else if *byte == close {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

/// `region` is already masked as part of its whole artifact; it is never
/// re-masked, because its slashes were decided by context outside it.
fn without_nested_functions(region: &str) -> String {
    let mut masked = region.as_bytes().to_vec();
    let mut ranges = Vec::new();
    for signature in FUNCTION_SIGNATURE.find_iter(region) {
        let opening = signature.end() - 1;
        if let Some(closing) = matching(&masked, opening, b'{', b'}') {
            ranges.push((opening + 1, closing));
        }
    }
    for (start, end) in ranges {
        masked[start..end].fill(b' ');
    }
    String::from_utf8(masked).expect("nested function masking")
}

fn operand_width(body: &str) -> (usize, &'static str) {
    let body = without_nested_functions(body);
    let reads = BYTE_READ.captures_iter(&body).take(5).collect::<Vec<_>>();
    if reads.is_empty() {
        return (
            0,
            "Operand width is unknown: no adjacent bytecode indexed read is visible.",
        );
    }
    if CONDITIONAL_READ.is_match(&body) {
        return (
            0,
            "Operand width is unknown: indexed reads are conditional or repeated.",
        );
    }
    let first = &reads[0];
    let mut remainder = body.as_bytes().to_vec();
    for read in &reads {
        let matched = read.get(0).expect("byte read");
        remainder[matched.start()..matched.end()].fill(b' ');
    }
    let pointer_write = Regex::new(&format!(
        r"(?:\b{0}\s*(?:\+\+|--|[+\-*/^|&%<>=]*=)|(?:\+\+|--)\s*\b{0}\b)",
        regex::escape(&first[2])
    ))
    .expect("operand pointer write");
    if reads.len() > 1
        && pointer_write.is_match(std::str::from_utf8(&remainder).expect("masked reads"))
    {
        return (
            0,
            "Operand width is unknown: the instruction pointer changes between indexed reads.",
        );
    }
    let incrementing = first.get(3).is_some();
    let mut offsets = BTreeSet::new();
    for (index, read) in reads.iter().enumerate() {
        let matched = read.get(0).expect("indexed read");
        let tail = body[matched.end()..].trim_start();
        static INDEXED_WRITE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^(?:=[^=]|=$|[+\-*/%&|^<>=]+=|\+\+|--)").expect("indexed write")
        });
        let prefix = body[..matched.start()].trim_end();
        if INDEXED_WRITE.is_match(tail) || prefix.ends_with("++") || prefix.ends_with("--") {
            return (
                0,
                "Operand width is unknown: an indexed access writes bytecode.",
            );
        }
        if read[1] != first[1] || read[2] != first[2] || read.get(3).is_some() != incrementing {
            return (
                0,
                "Operand width is unknown: indexed reads do not form one adjacent sequence.",
            );
        }
        let offset = if incrementing {
            index
        } else {
            read.get(4)
                .map_or(Some(0), |m| m.as_str().parse::<usize>().ok())
                .unwrap_or(usize::MAX)
        };
        offsets.insert(offset);
    }
    let width = offsets.len();
    if !matches!(width, 1 | 2 | 4) || offsets.iter().copied().ne(0..width) {
        return (
            0,
            "Operand width is unknown: no bounded 1, 2, or 4 byte sequence is visible.",
        );
    }
    (
        width,
        "Operand width is a static guess from adjacent bytecode indexed reads.",
    )
}

/// The first handler seen for an opcode is its candidate. Every distinct
/// opcode is kept; producers before 2.21.0 kept the first 1024.
fn add_handler(
    handlers: &mut BTreeMap<u32, Value>,
    opcode: u32,
    handler_index: Option<u32>,
    range: (usize, usize),
    body: &str,
    note: &str,
) {
    handlers.entry(opcode).or_insert_with(|| {
        let (width, width_note) = operand_width(body);
        let mut value = json!({
            "opcode": opcode,
            "state": "inferred",
            "source": {"byte_offset": range.0, "byte_size": (range.1 - range.0).max(1)},
            "operand_width": width,
            "sample_count": 0,
            "notes": format!("{note} {width_note}"),
            "effects": [],
        });
        if let Some(index) = handler_index {
            value["handler_index"] = json!(index);
        }
        value
    });
}

fn function_body(region: &str, header: regex::Match<'_>) -> Option<(usize, usize)> {
    let opening = if header.as_str().ends_with('{') {
        header.end() - 1
    } else {
        let opening = region[header.end()..].find('{')? + header.end();
        let tail = region[header.end()..opening].trim();
        if header.as_str().ends_with("function") {
            static PARAMETERS: LazyLock<Regex> = LazyLock::new(|| {
                Regex::new(r"^(?:[A-Za-z_$][\w$]*\s*)?\([^(){};]*\)$").expect("function parameters")
            });
            if !PARAMETERS.is_match(tail) {
                return None;
            }
        } else if !tail.is_empty() {
            return None;
        }
        opening
    };
    Some((opening, matching(region.as_bytes(), opening, b'{', b'}')?))
}

fn shallow_braces(region: &str) -> String {
    let mut bytes = region.as_bytes().to_vec();
    let mut depth = 0usize;
    for byte in &mut bytes {
        match *byte {
            b'{' => {
                depth += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
            }
            _ if depth > 0 => {
                *byte = b' ';
            }
            _ => (),
        }
    }
    String::from_utf8(bytes).expect("masked object members")
}

fn last_segment(path: &str) -> &str {
    path.rsplit('.').next().unwrap_or(path)
}

/// A binding written as a bare name, not a member such as `x.h = ...`.
fn bare_write(text: &str, captures: &regex::Captures<'_>) -> bool {
    let start = captures.get(0).expect("write").start();
    !text[..start].trim_end().ends_with('.')
}

/// Tables read into a temporary that the same body calls (`h = t[op]; h()`).
fn aliased_reads(outer: &str) -> Vec<regex::Captures<'_>> {
    let called = CALLED
        .captures_iter(outer)
        .map(|captures| captures.get(1).expect("called name").as_str())
        .collect::<BTreeSet<_>>();
    ALIASED_READ
        .captures_iter(outer)
        .filter(|captures| called.contains(&captures[1]) && bare_write(outer, captures))
        .collect()
}

/// Names a region may dispatch a handler table through, followed through
/// plain aliases (`t = ops`) for at most 8 links. An alias whose dispatch is
/// blocked blocks the table it names.
fn table_names(
    region: &str,
    outer: &str,
    mut blocked_tables: BTreeSet<String>,
) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for captures in INDEXED_DISPATCH.captures_iter(region) {
        names.insert(captures[1].to_owned());
    }
    for captures in aliased_reads(outer) {
        names.insert(last_segment(&captures[2]).to_owned());
    }
    names.extend([
        "handler".into(),
        "handlers".into(),
        "opcode".into(),
        "opcodes".into(),
    ]);
    let aliases = TABLE_ALIAS
        .captures_iter(region)
        .filter(|captures| bare_write(region, captures))
        .map(|captures| {
            (
                captures[1].to_owned(),
                last_segment(&captures[2]).to_owned(),
            )
        })
        .collect::<Vec<_>>();
    for _ in 0..8 {
        let mut changed = false;
        for (alias, target) in &aliases {
            if names.contains(alias) {
                changed |= names.insert(target.clone());
            }
            if blocked_tables.contains(alias) {
                changed |= blocked_tables.insert(target.clone());
            }
        }
        if !changed {
            break;
        }
    }
    names.retain(|name| !blocked_tables.contains(name));
    names
}

fn object_handlers(
    region: &str,
    base: usize,
    names: &BTreeSet<String>,
    handlers: &mut BTreeMap<u32, Value>,
    unknowns: &mut Vec<String>,
) {
    for name in names {
        let assignment = Regex::new(&format!(r"\b{}\s*=\s*\{{", regex::escape(name)))
            .expect("object assignment");
        for candidate in assignment.find_iter(region) {
            let opening = candidate.end() - 1;
            let Some(closing) = matching(region.as_bytes(), opening, b'{', b'}') else {
                continue;
            };
            let object = &region[opening + 1..closing];
            // Nested helper bodies remain available for the source citation,
            // but numbers inside them are not object-map entries.
            let entries = shallow_braces(object);
            for pattern in [&*NUMERIC_OBJECT_ENTRY, &*NUMERIC_METHOD_ENTRY] {
                for captures in pattern.captures_iter(&entries) {
                    let Some(opcode) = integer(&captures[1]) else {
                        continue;
                    };
                    let matched = captures.get(0).expect("object handler match");
                    let Some((body_start, body_end)) = function_body(object, matched) else {
                        continue;
                    };
                    let offset = base + opening + 1;
                    add_handler(
                        handlers,
                        opcode,
                        Some(opcode),
                        (offset + matched.start(), offset + body_end + 1),
                        &object[body_start + 1..body_end],
                        "A numeric object-map handler is statically visible.",
                    );
                }
            }
            if COMPUTED_OBJECT_ENTRY.is_match(&entries) {
                unknowns.push(
                    "A computed object-map property cannot be assigned a static opcode.".into(),
                );
            }
        }
    }
}

/// Byte ranges of the top-level elements of `[ ... ]`, holes included.
/// The text is masked, so brackets and commas inside literals are gone.
fn array_elements(text: &str) -> Vec<(usize, usize)> {
    let mut elements = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (index, byte) in text.bytes().enumerate() {
        match byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                elements.push((start, index));
                start = index + 1;
            }
            _ => (),
        }
    }
    // A trailing comma ends the list; it does not add a hole.
    if !text[start..].trim().is_empty() {
        elements.push((start, text.len()));
    }
    elements
}

/// Function-array tables (`t = [function(s){...}, (s) => ..., ...]`): each
/// function element's opcode is its position. Arrays come from the region's
/// own body, not its nested functions, whose arrays are their own dispatch.
fn array_handlers(
    region: &str,
    outer: &str,
    base: usize,
    names: &BTreeSet<String>,
    handlers: &mut BTreeMap<u32, Value>,
) {
    static ELEMENT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:function\b[^{]*\{|(?:\([^()]*\)|[A-Za-z_$][\w$]*)\s*=>)")
            .expect("array function element")
    });
    for name in names {
        let assignment =
            Regex::new(&format!(r"\b{}\s*=\s*\[", regex::escape(name))).expect("array assignment");
        for candidate in assignment.find_iter(outer) {
            let opening = candidate.end() - 1;
            let Some(closing) = matching(outer.as_bytes(), opening, b'[', b']') else {
                continue;
            };
            let list = &outer[opening + 1..closing];
            for (position, (start, end)) in array_elements(list).into_iter().enumerate() {
                let piece = &list[start..end];
                let element = piece.trim_start();
                if element.starts_with("...") {
                    break;
                }
                let Some(header) = ELEMENT.find(element) else {
                    continue;
                };
                let from = opening + 1 + start + (piece.len() - element.len());
                let to = opening + 1 + start + piece.trim_end().len();
                let text = &region[from..to];
                let body = if header.as_str().ends_with('{') {
                    let open = from + header.end() - 1;
                    match matching(region.as_bytes(), open, b'{', b'}') {
                        Some(close) if close < to => &region[open + 1..close],
                        _ => continue,
                    }
                } else {
                    let arrow = text[header.end()..].trim_start();
                    match arrow.strip_prefix('{') {
                        Some(_) => {
                            let open = to - arrow.len();
                            match matching(region.as_bytes(), open, b'{', b'}') {
                                Some(close) if close < to => &region[open + 1..close],
                                _ => continue,
                            }
                        }
                        None => arrow,
                    }
                };
                let Ok(opcode) = u32::try_from(position) else {
                    break;
                };
                add_handler(
                    handlers,
                    opcode,
                    Some(opcode),
                    (base + from, base + to),
                    body,
                    "A function-array handler is statically visible; its opcode is its position.",
                );
            }
        }
    }
}

pub(super) fn static_handlers(
    source: &str,
    start: usize,
    end: usize,
) -> (Vec<Value>, String, Vec<String>) {
    let masked = vm::mask(source);
    let region = masked[start..end].to_owned();
    let outer = without_nested_functions(&region);
    let mut handlers = BTreeMap::new();
    let mut unknowns = Vec::new();
    let mut blocked_tables = BTreeSet::new();
    let mut facts = SelectorFacts::default();
    for captures in INDEXED_DISPATCH.captures_iter(&outer) {
        if !direct_selector(
            &captures[2],
            &outer,
            captures.get(0).expect("dispatch match").start(),
            &masked,
            0,
            &mut facts,
        ) {
            blocked_tables.insert(captures[1].to_owned());
            unknowns.push("A computed, position-dependent, or saved-state handler selector has no proven fixed opcode mapping.".into());
        }
    }
    for captures in aliased_reads(&outer) {
        let read = captures.get(3).expect("aliased selector");
        if !direct_selector(read.as_str(), &outer, read.start(), &masked, 0, &mut facts) {
            blocked_tables.insert(last_segment(&captures[2]).to_owned());
            unknowns.push("A computed, position-dependent, or saved-state handler selector has no proven fixed opcode mapping.".into());
        }
    }
    let mut previous_switch_end = 0;
    for switch_match in SWITCH.find_iter(&outer) {
        if switch_match.start() < previous_switch_end {
            continue;
        }
        let opening_paren = switch_match.end() - 1;
        let Some(closing_paren) = matching(region.as_bytes(), opening_paren, b'(', b')') else {
            continue;
        };
        let Some(opening_brace) = region[closing_paren + 1..]
            .find('{')
            .map(|offset| closing_paren + 1 + offset)
        else {
            continue;
        };
        let Some(closing_brace) = matching(region.as_bytes(), opening_brace, b'{', b'}') else {
            continue;
        };
        previous_switch_end = closing_brace + 1;
        if !direct_selector(
            &region[opening_paren + 1..closing_paren],
            &outer,
            switch_match.start(),
            &masked,
            0,
            &mut facts,
        ) {
            unknowns.push("A computed, position-dependent, or saved-state switch selector has no proven fixed opcode mapping.".into());
            continue;
        }
        let body = &region[opening_brace + 1..closing_brace];
        let mut depth = 0usize;
        let mut cursor = 0;
        let labels = CASE_BOUNDARY
            .find_iter(body)
            .filter(|label| {
                for byte in body.as_bytes()[cursor..label.start()].iter() {
                    match byte {
                        b'{' => depth += 1,
                        b'}' => depth = depth.saturating_sub(1),
                        _ => (),
                    }
                }
                cursor = label.start();
                depth == 0
            })
            .collect::<Vec<_>>();
        for (index, label) in labels.iter().enumerate() {
            let Some(captures) = CASE.captures(label.as_str()) else {
                continue;
            };
            let Some(opcode) = integer(&captures[1]) else {
                continue;
            };
            let mut last_label = index;
            while let Some(next) = labels.get(last_label + 1) {
                if !body[labels[last_label].end()..next.start()]
                    .trim()
                    .is_empty()
                {
                    break;
                }
                last_label += 1;
            }
            let case_end = labels
                .get(last_label + 1)
                .map_or(body.len(), |next| next.start());
            let offset = start + opening_brace + 1;
            add_handler(
                &mut handlers,
                opcode,
                None,
                (offset + label.start(), offset + case_end),
                &body[label.end()..case_end],
                "An integer switch handler is statically visible.",
            );
        }
    }
    for captures in INDEXED_HANDLER.captures_iter(&region) {
        if blocked_tables.contains(&captures[1]) {
            continue;
        }
        let Some(opcode) = integer(&captures[2]) else {
            continue;
        };
        let matched = captures.get(0).expect("indexed handler match");
        let Some((body_start, body_end)) = function_body(&region, matched) else {
            continue;
        };
        add_handler(
            &mut handlers,
            opcode,
            Some(opcode),
            (start + matched.start(), start + body_end + 1),
            &region[body_start + 1..body_end],
            "A numeric indexed handler assignment is statically visible.",
        );
    }
    for captures in COMPUTED_HANDLER.captures_iter(&region) {
        if integer(captures[1].trim()).is_none() {
            unknowns.push("A computed handler index cannot be assigned a static opcode.".into());
        }
    }
    let names = table_names(&region, &outer, blocked_tables);
    object_handlers(&region, start, &names, &mut handlers, &mut unknowns);
    array_handlers(&region, &outer, start, &names, &mut handlers);
    let stack_count = STACK_IDENTIFIER.find_iter(&region).count();
    let register_count = REGISTER_IDENTIFIER.find_iter(&region).count();
    let model = match (stack_count, register_count) {
        (0, 0) => {
            unknowns
                .push("No stack or register identifier is visible in the dispatch region.".into());
            "unknown"
        }
        (stack, registers) if stack > registers => "stack",
        (stack, registers) if registers > stack => "register",
        _ => {
            unknowns.push(
                "Stack and register identifiers are equally visible in the dispatch region.".into(),
            );
            "unknown"
        }
    };
    unknowns.sort();
    unknowns.dedup();
    (handlers.into_values().collect(), model.into(), unknowns)
}
