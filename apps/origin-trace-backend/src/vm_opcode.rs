use crate::{
    error::{Error, Result},
    evidence, vm,
};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
    sync::LazyLock,
};

#[path = "vm_opcode_native_guest.rs"]
mod native_guest;
#[path = "vm_opcode_native_js.rs"]
pub(crate) mod native_js;
#[path = "vm_opcode_native_module.rs"]
mod native_module;
#[path = "vm_opcode_native_wasm.rs"]
mod native_wasm;

/// Puts `wasm_observation` beside the raw payload of a native Wasm dispatch or
/// call_indirect event, and `wasm_overflow` beside an overflow identity. Other
/// events are left alone. A record the shared decoder rejects, including an
/// unknown payload version, is `{status: invalid}` with no fields, not a
/// partial row.
pub(crate) fn annotate_wasm_observations(events: &mut [Value]) {
    for event in events {
        let kind = event.get("type").and_then(Value::as_str);
        let (field, decoded) = match kind {
            Some("wasm_dispatch_observation" | "wasm_indirect_observation") => (
                "wasm_observation",
                native_wasm::query_observation(event)
                    .unwrap_or_else(|| json!({"status": "invalid"})),
            ),
            Some("wasm_dispatch_overflow" | "wasm_indirect_overflow") => (
                "wasm_overflow",
                native_wasm::query_overflow(event).unwrap_or_else(|| json!({"status": "invalid"})),
            ),
            _ => continue,
        };
        if let Some(object) = event.as_object_mut() {
            object.insert(field.to_owned(), decoded);
        }
    }
}
#[path = "vm_opcode_observed.rs"]
mod observed;
#[path = "vm_opcode_wasm.rs"]
mod wasm;

const PRODUCER_VERSION: &str = "2.21.0";
const MAX_SAMPLES: usize = 4096;
/// The inline window of each runtime snapshot. The snapshot artifact itself
/// is stored whole and Sources reads all of it.
const SNAPSHOT_PREVIEW_BYTES: usize = 4096;

fn count_label(count: u32, singular: &str) -> String {
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{count} {singular}s")
    }
}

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
static IDENTIFIER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_$][\w$]*$").expect("identifier"));
static CONDITIONAL_READ: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:if|for|while|switch|try|catch)\b|\?|&&|\|\|").expect("conditional read")
});

pub(crate) fn is_snapshot_candidate(value: &Value) -> bool {
    value["kind"] == "bytecode_buffer" || value["capture_origin"] == "runtime_typed_array"
}

pub(crate) fn validate_snapshot_artifact(value: &Value) -> Result<()> {
    if value["capture_origin"] == "native_wasm_guest" {
        return evidence::validate_artifact(&mut value.clone());
    }
    let identifiers = [
        "artifact_id",
        "session_id",
        "navigation_id",
        "frame_id",
        "parent_artifact_id",
        "creator_event_id",
        "execution_context_id",
    ];
    let hash = value["sha256"].as_str().unwrap_or("");
    let valid = value["protocol_version"] == 1
        && identifiers
            .iter()
            .all(|key| evidence::canonical(&value[*key], 64, false))
        && value["execution_context_id"] != "0"
        && value["kind"] == "bytecode_buffer"
        && value["capture_origin"] == "runtime_typed_array"
        && value["url"].as_str().is_some_and(|text| !text.is_empty())
        && value["mime_type"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
        && value["byte_size"].as_u64().is_some()
        && value["sensitive"] == false
        && hash.len() == 64
        && hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        && value["content_path"] == format!("blobs/{hash}.bin");
    if !valid {
        return Err(Error::new(
            500,
            "The VM snapshot manifest contains a malformed record",
        ));
    }
    Ok(())
}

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

fn byte_read(expression: &str) -> bool {
    BYTE_READ
        .find(expression)
        .is_some_and(|m| m.start() == 0 && m.end() == expression.len())
}

/// A helper call (`next()`, `this.fetch()`, `read(state)`) whose one
/// definition in the artifact returns exactly one direct indexed byte read.
fn helper_fetch(expression: &str, source: &str) -> bool {
    static CALL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:this\s*\.\s*)?([A-Za-z_$][\w$]*)\s*\([^()]*\)$").expect("helper call")
    });
    let Some(call) = CALL.captures(expression) else {
        return false;
    };
    let name = regex::escape(&call[1]);
    let definition = Regex::new(&format!(
        r"(?:\bfunction\s+{name}\s*\([^()]*\)\s*\{{|(?:^|[{{}};,\s]){name}\s*\([^()]*\)\s*\{{|\b{name}\s*=\s*(?:function\b[^{{]*\{{|(?:\([^()]*\)|[A-Za-z_$][\w$]*)\s*=>\s*(\{{)?))"
    ))
    .expect("helper definition");
    let mut definitions = definition.captures_iter(source);
    let (Some(found), None) = (definitions.next(), definitions.next()) else {
        return false;
    };
    let header = found.get(0).expect("helper header");
    if header.as_str().trim_end().ends_with("=>") {
        // A concise arrow body is its one returned value.
        let body = source[header.end()..]
            .split([';', '\n', ',', ')', '}'])
            .next()
            .unwrap_or("");
        return byte_read(body.trim());
    }
    let opening = header.end() - 1;
    let Some(closing) = matching(source.as_bytes(), opening, b'{', b'}') else {
        return false;
    };
    static RETURN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\breturn\b\s*([^;{}\n]*)").expect("helper return"));
    let body = without_nested_functions(&source[opening..=closing]);
    let mut returns = RETURN.captures_iter(&body);
    matches!(
        (returns.next(), returns.next()),
        (Some(value), None) if byte_read(value[1].trim())
    )
}

/// Per-region memo for [`direct_selector`]. Every dispatch site in a region
/// asks about the same names in the same scope and artifact, so each name's
/// writes and each helper definition are found and judged once, not once per
/// site. Without it, thousands of sites sharing one selector are quadratic.
#[derive(Default)]
struct SelectorFacts {
    /// (name, depth) to the offset of its first write when every write is a
    /// direct selector and the name is never mutated.
    names: HashMap<(String, usize), Option<usize>>,
    helpers: HashMap<String, bool>,
}

// These are deliberately syntactic checks, not an evaluator or a data-flow
// proof. An unrecognized selector cannot establish a fixed opcode mapping.
// `scope` is the region without nested function bodies, `before` the
// dispatch offset in it, and `source` the masked artifact helpers live in.
fn direct_selector(
    expression: &str,
    scope: &str,
    before: usize,
    source: &str,
    depth: usize,
    facts: &mut SelectorFacts,
) -> bool {
    let expression = expression.trim();
    if integer(expression).is_some() || byte_read(expression) {
        return true;
    }
    let helper = match facts.helpers.get(expression) {
        Some(&known) => known,
        None => {
            let known = helper_fetch(expression, source);
            facts.helpers.insert(expression.to_owned(), known);
            known
        }
    };
    if helper {
        return true;
    }
    if depth == 8 || !IDENTIFIER.is_match(expression) {
        return false;
    }
    let key = (expression.to_owned(), depth);
    let first = match facts.names.get(&key) {
        Some(&first) => first,
        None => {
            let first = first_direct_write(expression, scope, source, depth, facts);
            facts.names.insert(key, first);
            first
        }
    };
    // One write must precede the dispatch.
    first.is_some_and(|first| first < before)
}

fn first_direct_write(
    expression: &str,
    scope: &str,
    source: &str,
    depth: usize,
    facts: &mut SelectorFacts,
) -> Option<usize> {
    let name = regex::escape(expression);
    let mutation = Regex::new(&format!(
        r"(?:\b{name}\s*(?:\+\+|--|[+\-^|&*/%<>=]+=)|(?:\+\+|--)\s*\b{name}\b)"
    ))
    .expect("selector mutation");
    if mutation.is_match(scope) {
        return None;
    }
    // Every plain write, declared or assigned, anywhere in the region. A
    // rotated loop fetches before the loop and again at its latch; each write
    // must itself be a direct selector, and one must precede the dispatch. A
    // variable written more than once with a literal is a state machine.
    let assignment = Regex::new(&format!(
        r"(?:^|[^.\w$]){name}\s*=([^=>;{{}}\n,()](?:[^;{{}}\n,()]|\([^(){{}}]*\))*)"
    ))
    .expect("selector binding");
    let values = assignment
        .captures_iter(scope)
        .map(|binding| binding.get(1).expect("selector value"))
        .collect::<Vec<_>>();
    let direct = values.iter().all(|value| {
        (values.len() == 1 || integer(value.as_str().trim()).is_none())
            // Alias cycles end at the depth bound, not in a data-flow proof.
            && direct_selector(value.as_str(), scope, value.start(), source, depth + 1, facts)
    });
    if direct {
        values.first().map(|value| value.start())
    } else {
        None
    }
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

fn static_handlers(source: &str, start: usize, end: usize) -> (Vec<Value>, String, Vec<String>) {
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

/// Why a dispatch site yields no opcode claims. Its arms or constants are
/// not guest opcodes.
fn withheld_reason(
    roles: &vm::dispatch_shape::Roles,
    role: Option<vm::dispatch_shape::Role>,
) -> String {
    use vm::dispatch_shape::Role;
    match role {
        Some(Role::InterpreterCandidate) => String::new(),
        Some(Role::Multiplexer) => "A one-shot router dispatches on a call argument. Its case values route one call and are not claimed as guest opcodes.".into(),
        Some(Role::Other) => "A dispatch site is not a cursor-advancing loop. Its case values are not claimed as guest opcodes.".into(),
        None if roles.limited() => "A dispatch site was not classified: the classification work limit was reached. Its case values are not claimed as guest opcodes.".into(),
        None => "A dispatch site has no structural classification. Its case values are not claimed as guest opcodes.".into(),
    }
}

/// Handlers `static_handlers` recovered, after the opcode-claim gate.
struct Gated {
    handlers: Vec<Value>,
    withheld: usize,
    unknowns: Vec<String>,
}

/// The opcode-claim gate: a pure post-filter on recovered handlers. It keeps
/// a switch case only when that switch is a classified interpreter-candidate
/// site, and a table entry only when the region dispatches through that
/// table (`t[op](...)`, `t[op].call(...)`) at an interpreter-candidate site.
/// It never adds a handler and never feeds recovery, tier or score.
fn gate_handlers(
    source: &str,
    start: usize,
    end: usize,
    handlers: Vec<Value>,
    roles: &vm::dispatch_shape::Roles,
) -> Gated {
    use vm::dispatch_shape::Role;
    let _ = (source, start, end); // Recovery's original byte ranges remain authoritative.
    let mut kept = Vec::new();
    let mut unknowns = Vec::new();
    let mut withheld = 0;
    for handler in handlers {
        let offset = handler["source"]["byte_offset"].as_u64().unwrap_or(0) as usize;
        let verdict = if roles.meter.charge(1) {
            roles.javascript.as_ref().map_or(Ok(None), |proofs| {
                proofs.verdict(
                    offset,
                    handler.get("handler_index").is_some(),
                    handler["handler_index"].as_u64(),
                )
            })
        } else {
            Ok(None)
        };
        match verdict {
            Ok(Some(Role::InterpreterCandidate)) => kept.push(handler),
            verdict => {
                withheld += 1;
                unknowns.push(match verdict {
                    Ok(role) => withheld_reason(roles, role),
                    Err(reason) => reason.to_owned(),
                });
            }
        }
    }
    if roles.meter.exhausted() {
        withheld += kept.len();
        kept.clear();
        unknowns.push(withheld_reason(roles, None));
    }
    unknowns.sort();
    unknowns.dedup();
    Gated {
        handlers: kept,
        withheld,
        unknowns,
    }
}

#[cfg(test)]
thread_local! {
    /// Differential tests run the workspace without the opcode-claim gate.
    static GATE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn gate_enabled() -> bool {
    #[cfg(test)]
    {
        !GATE_DISABLED.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        true
    }
}

fn event_identity(event: &Value) -> Option<(String, u32, String)> {
    if !["session_id", "sequence_number"]
        .iter()
        .all(|key| evidence::canonical(&event[*key], 64, true))
    {
        return None;
    }
    let process = event["process_id"].as_u64()?;
    if process == 0 || process > u64::from(u32::MAX) {
        return None;
    }
    Some((
        event["session_id"].as_str()?.into(),
        process as u32,
        event["sequence_number"].as_str()?.into(),
    ))
}

fn event_reference(event: &Value) -> Value {
    json!({"session_id":event["session_id"], "process_id":event["process_id"],
           "sequence_number":event["sequence_number"]})
}

fn event_payload(event: &Value, kind: &str) -> Option<Vec<u8>> {
    event_payload_versions(event, kind, &[1])
}

/// The 128-byte payload of a VM record whose payload version is listed.
fn event_payload_versions(event: &Value, kind: &str, versions: &[u8]) -> Option<Vec<u8>> {
    if event["category"] != "vm"
        || event["type"] != kind
        || !matches!(event["protocol_version"].as_u64(), Some(2 | 3))
        || (event_identity(event).is_none()
            && crate::vm_dispatch_input::report_reference(event).is_none())
        || event
            .get("payload_truncated")
            .is_some_and(|value| value != false)
        || event.get("payload_size").is_some_and(|value| value != 128)
        || event
            .get("payload_encoding")
            .is_some_and(|value| value != "hex")
        || event
            .get("flags")
            .is_some_and(|value| value.as_u64().is_none_or(|flags| flags & 1 != 0))
    {
        return None;
    }
    let text = event["payload"].as_str()?;
    if text.len() != 256 {
        return None;
    }
    let payload = hex::decode(text).ok()?;
    (versions.contains(&payload[0]) && payload[1..4] == [0, 128, 0]).then_some(payload)
}

pub(crate) struct DispatchBudgetLoss {
    pub artifact_id: String,
    pub session_id: String,
    pub navigation_id: String,
    pub frame_id: String,
    pub dropped: u64,
}

/// A vm gap names a dispatch-budget loss when its artifact id is the interpreter
/// and its payload is the decimal observation count. Queue-full gaps leave the
/// artifact id at zero and stay ordinary capture gaps.
pub(crate) fn dispatch_budget_loss(event: &Value) -> Option<DispatchBudgetLoss> {
    if event["category"] != "vm" || event["type"] != "gap" {
        return None;
    }
    let artifact = event.get("artifact_id")?;
    if !evidence::canonical(artifact, 64, true) {
        return None;
    }
    let payload = hex::decode(event["payload"].as_str()?).ok()?;
    if payload.is_empty()
        || payload.len() > 20
        || payload[0] == b'0'
        || !payload.iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let dropped = std::str::from_utf8(&payload).ok()?.parse::<u64>().ok()?;
    if dropped == 0 {
        return None;
    }
    Some(DispatchBudgetLoss {
        artifact_id: artifact.as_str()?.to_owned(),
        session_id: event["session_id"].as_str()?.to_owned(),
        navigation_id: event["navigation_id"].as_str()?.to_owned(),
        frame_id: event["frame_id"].as_str()?.to_owned(),
        dropped,
    })
}

fn read_u64(payload: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(
        payload[offset..offset + 8]
            .try_into()
            .expect("fixed payload range"),
    )
}

fn sample(
    event: &Value,
    artifact: &Value,
    invocations: &BTreeMap<(String, u32, String), &Value>,
) -> Option<Value> {
    if ["artifact_id", "session_id", "navigation_id", "frame_id"]
        .iter()
        .any(|key| event[*key] != artifact[*key])
    {
        return None;
    }
    let caller = match event["type"].as_str()? {
        "vm_dispatch_report" => {
            crate::vm_dispatch_input::report_reference(event)?;
            let value = event.get("dispatch_provenance")?;
            if !crate::vm_dispatch_input::provenance(value, artifact) {
                return None;
            }
            Some(value)
        }
        "vm_dispatch_sample" if event.get("dispatch_provenance").is_none() => None,
        _ => return None,
    };
    let payload = event_payload(event, event["type"].as_str()?)?;
    let finding = read_u64(&payload, 24);
    let investigation = read_u64(&payload, 32);
    let interpreter = read_u64(&payload, 40);
    let bytecode = read_u64(&payload, 48);
    if payload[20..24].iter().any(|byte| *byte != 0)
        || finding == 0
        || investigation == 0
        || interpreter == 0
        || interpreter.to_string() != artifact["artifact_id"].as_str()?
        || (caller.is_some() && bytecode != 0)
        || payload[56] != 0
        || payload[58..].iter().any(|byte| *byte != 0)
    {
        return None;
    }
    let u32_at = |offset| {
        u32::from_le_bytes(
            payload[offset..offset + 4]
                .try_into()
                .expect("sample range"),
        )
    };
    let mut result = json!({
        "event":event_reference(event),
        "instruction_pointer":u32_at(4), "instruction_pointer_units":"unknown",
        "opcode":u32_at(8), "handler_index":u32_at(12), "sample_index":u32_at(16),
        "operand_count":payload[57], "finding_id":finding.to_string(),
        "investigation_id":investigation.to_string(), "interpreter_artifact_id":interpreter.to_string(),
        "bytecode_artifact_id":bytecode.to_string(), "invocation_id":null, "invocation_event":null,
    });
    if let Some(provenance) = caller {
        result["provenance"] = provenance.clone();
        return Some(result);
    }
    if let Some(parent) = event["parent_event_id"].as_str() {
        let mut identity = event_identity(event)?;
        identity.2 = parent.into();
        if let Some(marker) = invocations.get(&identity)
            && [
                "artifact_id",
                "session_id",
                "navigation_id",
                "frame_id",
                "process_id",
            ]
            .iter()
            .all(|key| marker[*key] == event[*key])
            && parent.parse::<u64>().ok()?
                < event["sequence_number"].as_str()?.parse::<u64>().ok()?
            && bytecode != 0
            && let Some(bytes) = event_payload(marker, "vm_finding")
        {
            let label_size = u16::from_le_bytes(bytes[8..10].try_into().ok()?) as usize;
            // This exact typed native marker declares only owned fixture units.
            // A label alone, a nearby timestamp, or shared frame is insufficient.
            if bytes[4..8] == [3, 0, 1, 4]
                && label_size <= 40
                && bytes[10..24].iter().all(|byte| *byte == 0)
                && read_u64(&bytes, 24) == finding
                && read_u64(&bytes, 32) == investigation
                && read_u64(&bytes, 40) != 0
                && read_u64(&bytes, 48) == bytecode
                && bytes[56..72].iter().all(|byte| *byte == 0)
                && bytes[72 + label_size..].iter().all(|byte| *byte == 0)
                && matches!(
                    &bytes[72..72 + label_size],
                    b"owned-register-v1" | b"owned-stack-v1"
                )
            {
                result["instruction_pointer_units"] = json!("instruction-index");
                result["invocation_id"] = json!(read_u64(&bytes, 40).to_string());
                result["invocation_event"] = event_reference(marker);
            }
        }
    }
    Some(result)
}

fn snapshots(root: &Path, interpreter: &Value, artifacts: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let linked = artifacts
        .iter()
        .filter(|artifact| {
            // `preview_hex` returns these bytes, and a manifest link alone must
            // not turn a body or header block into an interpreter snapshot.
            artifact["sensitive"] == false
                && artifact["kind"] != "wasm_guest_adapter"
                && artifact["parent_artifact_id"] != "0"
                && artifact["parent_artifact_id"] == interpreter["artifact_id"]
                && artifact["session_id"] == interpreter["session_id"]
                && artifact["navigation_id"] == interpreter["navigation_id"]
                && artifact["frame_id"] == interpreter["frame_id"]
        })
        .collect::<Vec<_>>();
    // Every linked snapshot is listed; producers before 2.21.0 kept 16.
    let snapshots = linked
        .into_iter()
        .map(
            |artifact| match evidence::verified_range(root, artifact, 0, SNAPSHOT_PREVIEW_BYTES) {
                Ok(bytes) => json!({
                    "artifact_id": artifact["artifact_id"],
                    "origin": if artifact["capture_origin"] == "native_wasm_guest" { "native-wasm-guest" } else { "runtime-typed-array" },
                    "sha256": artifact["sha256"],
                    "byte_count": artifact["byte_size"],
                    "preview_hex": hex::encode(&bytes),
                    "truncated": artifact["byte_size"].as_u64().unwrap_or(0) > bytes.len() as u64,
                    "unavailable_reason": null,
                }),
                Err(error) => {
                    let reason = bounded_text(
                        format!("Runtime snapshot bytes are unavailable: {}", error.message),
                        240,
                    );
                    json!({
                        "artifact_id": artifact["artifact_id"],
                        "origin": if artifact["capture_origin"] == "native_wasm_guest" { "native-wasm-guest" } else { "runtime-typed-array" },
                        "sha256": artifact["sha256"],
                        "byte_count": artifact["byte_size"],
                        "preview_hex": null,
                        "truncated": false,
                        "unavailable_reason": reason,
                    })
                }
            },
        )
        .collect();
    (snapshots, Vec::new())
}

/// At most `bytes` UTF-8 bytes of `text`, cut on a character boundary: the
/// bound the viewer checks.
fn bounded_text(mut text: String, bytes: usize) -> String {
    if text.len() > bytes {
        let mut end = bytes;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// Bytes of the dispatch instruction shared by the most handlers, whole since
/// producer 2.21.0 (earlier producers kept 4096). Preserve its module-relative
/// offset separately from runtime bytecode snapshots.
fn captured_module_preview(artifact: &Value, bytes: &[u8], handlers: &[Value]) -> Option<Value> {
    let mut counts = BTreeMap::<(u64, u64), usize>::new();
    for handler in handlers {
        let Some(offset) = handler["source"]["byte_offset"].as_u64() else {
            continue;
        };
        let Some(size) = handler["source"]["byte_size"].as_u64() else {
            continue;
        };
        if size == 0 {
            continue;
        }
        *counts.entry((offset, size)).or_default() += 1;
    }
    // Most handlers, then the lowest offset.
    let ((offset, size), _) = counts.iter().max_by_key(|((offset, size), count)| {
        (*count, std::cmp::Reverse(*offset), std::cmp::Reverse(*size))
    })?;
    let start = usize::try_from(*offset).ok()?;
    let full = usize::try_from(*size).ok()?;
    let end = start.checked_add(full)?;
    let slice = bytes.get(start..end)?;
    Some(json!({
        "artifact_id": artifact["artifact_id"],
        "byte_offset": offset,
        "byte_count": slice.len(),
        "preview_hex": hex::encode(slice),
        "truncated": false,
    }))
}

/// A retained sample proves a guest ISA only when its PC units are real and
/// the opcode hits exactly one static handler. Owned exact-hash effects are
/// the other proof. Static arms, unknown PC units, and repeated selectors do not.
fn guest_opcode_isa_proven(
    samples: &[Value],
    handlers: &[Value],
    owned: Option<&Value>,
    module_roles: Option<&vm::dispatch_shape::Roles>,
) -> bool {
    // A Wasm arm proves a guest opcode only at an interpreter-candidate site.
    // Router and ordinary branch arms stay selectors whatever a sample says.
    let interpreter_arm = |handler: &Value| {
        module_roles.is_none_or(|roles| {
            handler["source"]["byte_offset"]
                .as_u64()
                .is_some_and(|offset| {
                    roles.get(offset as usize)
                        == Some(vm::dispatch_shape::Role::InterpreterCandidate)
                })
        })
    };
    let mut sites = BTreeMap::<u32, usize>::new();
    for handler in handlers {
        if let Some(opcode) = handler["opcode"].as_u64() {
            *sites.entry(opcode as u32).or_default() += 1;
        }
    }
    let sample_proves = samples.iter().any(|sample| {
        let units = sample["instruction_pointer_units"].as_str();
        if units != Some("instruction-index") && units != Some("byte-offset") {
            return false;
        }
        let Some(opcode) = sample["opcode"].as_u64().map(|value| value as u32) else {
            return false;
        };
        sites.get(&opcode).copied() == Some(1)
            && handlers.iter().any(|handler| {
                handler["opcode"].as_u64() == Some(u64::from(opcode))
                    && handler["state"] == "observed"
                    && handler["sample_count"].as_u64().unwrap_or(0) > 0
                    && interpreter_arm(handler)
            })
    });
    if sample_proves {
        return true;
    }
    let Some(declaration) = owned else {
        return false;
    };
    if !handlers
        .iter()
        .any(|handler| crate::vm_effects::unique_effect(handler).is_some())
    {
        return false;
    }
    // Byte-addressed owned programs publish an entry offset. Native owned
    // programs keep that offset null and name instruction-index units by
    // exact-hash declaration. Neither path reads an identifier out of an
    // arbitrary page script.
    let declared_model = matches!(declaration["model"].as_str(), Some("stack" | "register"));
    declared_model
        && (declaration["entry_offset"].as_u64().is_some()
            || (declaration["entry_offset"].is_null()
                && declaration["operand_endianness"].is_null()))
}

/// Effect cells are the only machine-state evidence. A null register index
/// does not invent a register file, and a stack-shaped identifier does not
/// count as an observed stack.
fn machine_state(handlers: &[Value]) -> Option<Value> {
    let mut stack = false;
    let mut max_register: Option<u64> = None;
    for handler in handlers {
        let Some(effects) = handler.get("effects").and_then(|value| value.as_array()) else {
            continue;
        };
        for effect in effects {
            for key in ["reads", "writes"] {
                let Some(cells) = effect.get(key).and_then(|value| value.as_array()) else {
                    continue;
                };
                for cell in cells {
                    match cell["space"].as_str() {
                        Some("stack") => stack = true,
                        Some("register") => {
                            if let Some(index) = canonical_index(&cell["index"]) {
                                max_register =
                                    Some(max_register.map_or(index, |prior| prior.max(index)));
                            }
                        }
                        _ => (),
                    }
                }
            }
        }
    }
    if !stack && max_register.is_none() {
        return None;
    }
    Some(json!({
        "register_count": max_register.map(|index| index + 1),
        "stack_observed": if stack { Some(true) } else { None::<bool> },
    }))
}

fn canonical_index(value: &Value) -> Option<u64> {
    let text = value.as_str()?;
    if text == "0" {
        return Some(0);
    }
    if text.is_empty() || text.starts_with('0') || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let index = text.parse::<u64>().ok()?;
    (index < 65536).then_some(index)
}

fn workspace_evidence_class(
    samples: &[Value],
    handlers: &[Value],
    owned: Option<&Value>,
    inventory: Option<&Value>,
    module_roles: Option<&vm::dispatch_shape::Roles>,
) -> Option<&'static str> {
    if guest_opcode_isa_proven(samples, handlers, owned, module_roles) {
        return Some("guest-opcode-isa");
    }
    if let Some(candidates) = inventory
        .and_then(|value| value.get("candidates"))
        .and_then(|value| value.as_array())
    {
        let class_of = |name| candidates.iter().any(|site| site["evidence_class"] == name);
        if class_of("handler-table-candidate") {
            return Some("handler-table-candidate");
        }
        if class_of("call-indirect-table") {
            return Some("call-indirect-table");
        }
        if class_of("cff-helper") {
            return Some("cff-helper");
        }
    }
    handlers
        .iter()
        .any(|handler| handler["opcode"].as_u64().is_some())
        .then_some("handler-table-candidate")
}

/// One artifact's analysis result and the dispatch roles the same metered
/// classification computed for it.
pub(crate) struct Analysis<'a> {
    pub result: &'a Value,
    pub roles: Option<&'a vm::dispatch_shape::Roles>,
}

/// Capture losses the store reported: dispatch-budget gaps and native
/// JavaScript dispatch gaps, each scoped to its own artifact or session.
#[derive(Clone, Copy, Default)]
pub(crate) struct Losses<'a> {
    pub budget: &'a [DispatchBudgetLoss],
    pub native_js: &'a [native_js::Gap],
}

/// Whether an analysis result has an opcode workspace. A ranked Wasm table
/// may be worth inspecting without enough independent evidence for
/// likely-vm; keeping its static workspace never raises that tier.
pub(crate) fn has_workspace(runtime: &str, tier: &str, frontend: &Value) -> bool {
    tier == "likely-vm"
        || (runtime == "webassembly"
            && tier == "candidate"
            && frontend["dispatch_inventory"]["selected_byte_offset"].is_u64())
}

pub(crate) fn workspace(
    root: &Path,
    artifact: &Value,
    bytes: &[u8],
    analysis: Analysis<'_>,
    snapshot_artifacts: &[Value],
    events: &[Value],
    losses: Losses<'_>,
) -> Option<Value> {
    let Analysis { result, roles } = analysis;
    let Losses {
        budget: budget_losses,
        native_js: native_js_gaps,
    } = losses;
    if !has_workspace(
        result["runtime"].as_str().unwrap_or(""),
        result["tier"].as_str().unwrap_or(""),
        &result["frontend"],
    ) {
        return None;
    }
    let runtime = result["runtime"].as_str()?;
    // Roles of every classified site from the same metered classification
    // that produced the analysis: the gate never reads the listed document
    // and never runs a second classification pass.
    let roles = roles.filter(|_| gate_enabled());
    let mut withheld_opcodes = BTreeSet::new();
    let mut layout = None;
    let (mut handlers, model, mut unknowns, mut omissions, module_dispatch, handler_tables) =
        match runtime {
            "javascript" => {
                let source = std::str::from_utf8(bytes).ok()?;
                let region = result["observations"]
                    .as_array()?
                    .iter()
                    .find_map(|observation| {
                        (observation["rule_id"] == "js.dispatch-loop").then_some((
                            observation["function_region"]["byte_offset"].as_u64()? as usize,
                            observation["function_region"]["byte_size"].as_u64()? as usize,
                        ))
                    })?;
                let end = region.0.checked_add(region.1)?;
                if end > source.len()
                    || !source.is_char_boundary(region.0)
                    || !source.is_char_boundary(end)
                {
                    return None;
                }
                // Recovery is the unchanged path that also decides the tier.
                // The gate only removes claims from its output afterwards.
                let (handlers, model, mut unknowns) = static_handlers(source, region.0, end);
                let mut omissions = Vec::new();
                let opcodes = |rows: &[Value]| -> BTreeSet<u32> {
                    rows.iter()
                        .filter_map(|row| row["opcode"].as_u64().map(|op| op as u32))
                        .collect()
                };
                let recovered = opcodes(&handlers);
                let handlers = match &roles {
                    Some(roles) => {
                        let gated = gate_handlers(source, region.0, end, handlers, roles);
                        unknowns.extend(gated.unknowns);
                        if gated.withheld > 0 {
                            omissions.push(json!({"reason":"handler-withheld","detail":format!(
                                "Static recovery found {} that no switch or table tied to a cursor-loop interpreter-candidate site supports, so they are not claimed as guest opcodes. The tier is unchanged.",
                                count_label(gated.withheld as u32, "opcode candidate")
                            )}));
                        }
                        gated.handlers
                    }
                    None => handlers,
                };
                withheld_opcodes = &recovered - &opcodes(&handlers);
                (handlers, model, unknowns, omissions, None, Vec::new())
            }
            "webassembly" => {
                let fallback = vm::dispatch_shape::Meter::new();
                let meter = roles.map_or(&fallback, |roles| &roles.meter);
                let extracted = wasm::handlers_under(bytes, result, meter)?;
                layout = Some(extracted.tables);
                (
                    extracted.handlers,
                    "unknown".into(),
                    extracted.unknowns,
                    extracted.omissions,
                    Some(extracted.dispatch),
                    extracted.handler_tables,
                )
            }
            _ => return None,
        };
    // Withheld handlers are named separately: recovery did find them.
    if handlers.is_empty()
        && !omissions
            .iter()
            .any(|omission| omission["reason"] == "handler-withheld")
    {
        omissions.push(json!({"reason":"handler-unavailable","detail":"No static integer handler candidate was visible in the dispatch region."}));
    }
    let owned = if runtime == "javascript" {
        std::str::from_utf8(bytes)
            .ok()
            .and_then(|source| crate::vm_effects::attach_owned(source, &mut handlers))
    } else {
        None
    };
    let invocations = events
        .iter()
        .filter(|event| event["type"] == "vm_finding")
        .filter_map(|event| event_identity(event).map(|identity| (identity, event)))
        .collect::<BTreeMap<_, _>>();
    let mut samples = BTreeMap::<u32, u64>::new();
    let mut native_samples = BTreeSet::<u32>::new();
    let mut caller_count = 0u64;
    let mut retained_samples = Vec::new();
    let mut sample_count = 0u64;
    for event in events {
        if let Some(value) = sample(event, artifact, &invocations) {
            let opcode = value["opcode"].as_u64().expect("sample opcode") as u32;
            if value.get("provenance").is_some() {
                caller_count += 1;
            } else {
                native_samples.insert(opcode);
            }
            *samples.entry(opcode).or_default() += 1;
            sample_count += 1;
            if retained_samples.len() < MAX_SAMPLES {
                retained_samples.push(value);
            }
        }
    }
    // One lazily decoded index serves both native streams for this artifact.
    let mut module = (artifact["kind"] == "wasm")
        .then(|| native_module::Module::parse(bytes))
        .flatten();
    let observations = native_wasm::collect(artifact, module.as_mut(), events);
    let javascript_rows = native_js::collect(artifact, bytes, events);
    let indirect = native_wasm::collect_indirect(artifact, module.as_mut(), events);
    let guest_samples = native_guest::collect(
        root,
        artifact,
        bytes,
        module.as_mut(),
        snapshot_artifacts,
        events,
    );
    let budget_dropped = budget_losses
        .iter()
        .filter(|loss| {
            loss.artifact_id == artifact["artifact_id"].as_str().unwrap_or("")
                && loss.session_id == artifact["session_id"].as_str().unwrap_or("")
                && loss.navigation_id == artifact["navigation_id"].as_str().unwrap_or("")
                && loss.frame_id == artifact["frame_id"].as_str().unwrap_or("")
        })
        .fold(0u64, |total, loss| total.saturating_add(loss.dropped));
    if caller_count > 0 {
        omissions.push(json!({"reason":"caller-samples-unverified", "detail":
            "Caller-supplied dispatch reports were retained, not independently observed by a native sampler. They cannot confirm handlers, PC units, invocation identity or host-call causality."}));
    }
    let physical_undecodable = observations.undecodable + indirect.undecodable;
    let undecodable = physical_undecodable + guest_samples.undecodable;
    if undecodable > 0 {
        omissions.push(json!({"reason":"native-wasm-module-undecodable","detail":format!(
            "The captured module's sections did not decode, so {} native Wasm observations and {} native guest samples could not be checked against an exact site.",
            physical_undecodable, guest_samples.undecodable
        )}));
    }
    if javascript_rows.invalid > 0 {
        omissions.push(json!({"reason":"native-js-observation-invalid","detail":format!(
            "Rejected {} malformed native JavaScript dispatch records of this script text, or records whose positions are not UTF-16 boundaries of it.",
            javascript_rows.invalid
        )}));
    }
    if javascript_rows.count > javascript_rows.rows.len() as u64 {
        omissions.push(json!({"reason":"native-js-observation-limit","detail":"Only the first 4096 native JavaScript dispatch records are retained; counts include all accepted records."}));
    }
    if runtime == "javascript"
        && let Some(omission) = native_js::gap_omission(artifact, native_js_gaps)
    {
        omissions.push(omission);
    }
    if native_samples.is_empty()
        && observations.count == 0
        && indirect.count == 0
        && guest_samples.count == 0
        && javascript_rows.count == 0
        && budget_dropped == 0
        && undecodable == 0
    {
        omissions.push(json!({"reason":"sampler-unavailable", "detail":
            "No native dispatch samples were retained. Rebuild with native guest capture, enable an exact matching adapter, and inspect capture omissions. Static dispatch, Canvas calls and snapshots alone do not prove a guest PC."}));
    }
    if sample_count > retained_samples.len() as u64 {
        omissions.push(json!({"reason":"sample-limit", "detail":"Only the first 4096 accepted sample records are retained; counts include all accepted samples."}));
    }
    if budget_dropped > 0 {
        omissions.push(json!({"reason":"dispatch-sample-budget", "detail": format!(
            "The 16-sample dispatch budget omitted {budget_dropped} observations for this interpreter. Retained samples are a capped trace, not a complete guest dispatch."
        )}));
    }
    let mut opcode_sites = BTreeMap::<u32, usize>::new();
    for handler in &handlers {
        if let Some(opcode) = handler["opcode"].as_u64() {
            *opcode_sites.entry(opcode as u32).or_default() += 1;
        }
    }
    for handler in &mut handlers {
        let Some(opcode) = handler["opcode"].as_u64().map(|value| value as u32) else {
            continue;
        };
        // A repeated selector is local to its br_table. One sample must not
        // mark every site observed or the handler counts exceed the samples.
        if opcode_sites.get(&opcode).copied().unwrap_or(0) > 1 {
            continue;
        }
        if let Some(count) = samples.get(&opcode) {
            handler["sample_count"] = json!(count);
            if native_samples.contains(&opcode) {
                handler["state"] = json!("observed");
            }
        }
    }
    observations.attach(&mut handlers);
    guest_samples.attach(&mut handlers);
    if guest_samples.invalid > 0 {
        omissions.push(json!({"reason":"native-guest-sample-invalid","detail":format!("Rejected {} malformed or mismatched native guest samples.",guest_samples.invalid)}));
    }
    if guest_samples.count > guest_samples.rows.len() as u64 {
        omissions.push(json!({"reason":"native-guest-sample-limit","detail":"Only the first 4096 native guest samples are retained."}));
    }
    if observations.invalid > 0 {
        omissions.push(json!({"reason":"native-wasm-observation-invalid","detail":format!("Rejected {} malformed, mismatched or out-of-scope native Wasm observations.", observations.invalid)}));
    }
    if observations.count > observations.rows.len() as u64 {
        omissions.push(json!({"reason":"native-wasm-observation-limit","detail":"Only the first 4096 native Wasm observations are retained; counts include all accepted observations."}));
    }
    if observations.count > 0 {
        unknowns.push("Native br_table observations prove physical Wasm site and selector execution, not a guest PC, guest opcode ISA, invocation or host-call causality.".into());
    }
    if indirect.invalid > 0 {
        omissions.push(json!({"reason":"native-wasm-indirect-observation-invalid","detail":format!("Rejected {} malformed, mismatched or out-of-scope native call_indirect observations.", indirect.invalid)}));
    }
    if indirect.count > indirect.rows.len() as u64 {
        omissions.push(json!({"reason":"native-wasm-indirect-observation-limit","detail":"Only the first 4096 native call_indirect observations are retained; counts include all accepted observations."}));
    }
    if indirect.count > 0 {
        unknowns.push("Native call_indirect observations prove the physical site, table slot and resolved callee of one call, not a guest PC, guest opcode ISA, invocation or host-call causality.".into());
    }
    if opcode_sites
        .iter()
        .any(|(opcode, count)| *count > 1 && samples.contains_key(opcode))
    {
        unknowns.push(
            "A reported opcode matches more than one static dispatch site, so it stays unbound."
                .into(),
        );
    }
    for opcode in samples.keys() {
        if !handlers
            .iter()
            .any(|handler| handler["opcode"].as_u64() == Some(u64::from(*opcode)))
        {
            unknowns.push(format!(
                "Reported opcode {opcode} has no static handler candidate in the dispatch region."
            ));
        }
    }
    // Counted before coverage, which is complete only without unknowns.
    if runtime == "webassembly"
        && let Some(roles) = &roles
    {
        let routed = handlers
            .iter()
            .filter_map(|handler| handler["source"]["byte_offset"].as_u64())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter(|offset| {
                roles
                    .get(*offset as usize)
                    .is_some_and(|role| role != vm::dispatch_shape::Role::InterpreterCandidate)
            })
            .count();
        if routed > 0 {
            unknowns.push(format!(
                "{} {} not a cursor-loop interpreter. Those arms are Wasm branch selectors, not guest opcodes.",
                count_label(routed as u32, "retained dispatch site"),
                if routed == 1 { "is" } else { "are" }
            ));
        }
    }
    // Runtime rows supply observed claims beside, never inside, the handlers.
    let observed = observed::derive(observed::Inputs {
        runtime,
        roles,
        classification: result["frontend"].get("dispatch_classification"),
        handlers: &handlers,
        withheld: &withheld_opcodes,
        samples: &retained_samples,
        physical: &observations.rows,
        guest: &guest_samples.rows,
        javascript: &javascript_rows.rows,
        indirect: &indirect.rows,
        // Slot claims read the same layout the element handler tables list.
        tables: layout.as_ref(),
        events,
    });
    unknowns.extend(observed.unknowns);
    omissions.extend(observed.omissions);
    let (snapshots, snapshot_omissions) = snapshots(root, artifact, snapshot_artifacts);
    omissions.extend(snapshot_omissions);
    // Source instruction bytes are display evidence, not a zero-based guest image.
    // They must never supply snapshot identity, traversal, or coverage bytes.
    let module_preview = (runtime == "webassembly")
        .then(|| captured_module_preview(artifact, bytes, &handlers))
        .flatten();
    if snapshots.is_empty() {
        let module = runtime == "webassembly";
        if let Some(snapshot) = result.get("bytecode_snapshot")
            && snapshot["snapshot_hex"].is_string()
        {
            omissions.push(json!({
                "reason": "static-initializer-only",
                "detail": if module {
                    "A bounded static initializer exists in vm-analysis-v1, but no runtime snapshot was retained for this captured module. The handler list comes from the module bytes."
                } else {
                    "A bounded static initializer exists in vm-analysis-v1, but no runtime snapshot names this allocating script in the same session, navigation, and frame."
                }
            }));
        } else if module {
            omissions.push(json!({"reason":"runtime-snapshot-unavailable", "detail":
                "No runtime snapshot was retained for this captured module. The handler list comes from the module bytes, not an allocating script."}));
        } else {
            omissions.push(json!({"reason":"runtime-snapshot-unavailable", "detail":
                "No runtime snapshot names this captured allocating script in the same session, navigation, and frame. The allocating script may not have been captured."}));
        }
    }
    // Every distinct unknown is kept; producers before 2.21.0 kept 256.
    unknowns.sort();
    unknowns.dedup();
    let entry = owned
        .as_ref()
        .and_then(|declaration| declaration["entry_offset"].as_u64())
        .and_then(|offset| u32::try_from(offset).ok());
    let mut traversal = crate::vm_reachability::walk(&snapshots, &handlers, entry);
    // Module bytes are not a guest snapshot. Name that static-only stop
    // instead of an empty snapshot frontier when the dispatch sites exist.
    let static_module = runtime == "webassembly" && snapshots.is_empty() && !handlers.is_empty();
    if static_module {
        traversal["entry_offsets"] = json!([]);
        traversal["instructions"] = json!([]);
        traversal["edges"] = json!([]);
        traversal["frontier"] = json!([{
            "artifact_id": null,
            "byte_offset": null,
            "reason": "static-module-only"
        }]);
        traversal["complete"] = json!(false);
    }
    if traversal["complete"] != true {
        if static_module {
            let dispatch = module_dispatch.as_ref().expect("wasm dispatch summary");
            omissions.push(json!({
                "reason": "static-module-dispatch",
                "detail": format!(
                    "Static module walk kept {} across {}. Guest-byte traversal has no runtime snapshot and does not infer a guest PC.",
                    count_label(dispatch.sites, "dispatch site"),
                    count_label(dispatch.functions, "function")
                ),
            }));
        } else {
            omissions.push(json!({"reason":"reachable-frontier","detail":"The bounded instruction walk has unresolved entries or edges."}));
        }
    }
    let evidence_class = workspace_evidence_class(
        &retained_samples,
        &handlers,
        owned.as_ref(),
        result
            .get("frontend")
            .and_then(|frontend| frontend.get("dispatch_inventory")),
        roles.filter(|_| runtime == "webassembly"),
    );
    let machine = machine_state(&handlers);
    let attributions = crate::vm_reachability::attributions(&traversal, &handlers);
    let coverage = crate::vm_byte_coverage::coverage(
        &snapshots,
        handlers.len(),
        &attributions,
        &unknowns,
        omissions,
    );
    let mut workspace = json!({
        "interpreter_artifact_id": artifact["artifact_id"],
        "source_artifact_sha256": artifact["sha256"],
        "runtime": result["runtime"],
        "capture_mode": "unknown",
        // Physical and guest callbacks fire for the same br_table execution at
        // an adapter site, so each native stream keeps its own count below.
        "sample_count": sample_count,
        "samples": retained_samples,
        "finding_id": result["finding_id"],
        "model": model,
        "handlers": handlers,
        "snapshots": snapshots,
        "coverage": coverage,
        "unknowns": unknowns,
        "traversal": traversal,
    });
    if runtime == "webassembly" {
        workspace["native_guest_samples"] = json!(guest_samples.rows);
        workspace["native_guest_sample_count"] = json!(guest_samples.count);
        workspace["native_wasm_observations"] = json!(observations.rows);
        workspace["native_wasm_observation_count"] = json!(observations.count);
        workspace["native_wasm_indirect_observations"] = json!(indirect.rows);
        workspace["native_wasm_indirect_observation_count"] = json!(indirect.count);
    }
    if runtime == "javascript" {
        workspace["native_js_observations"] = json!(javascript_rows.rows);
        workspace["native_js_observation_count"] = json!(javascript_rows.count);
        if let Some(arming) = roles.and_then(|roles| native_js::arming(artifact, bytes, roles)) {
            workspace["js_dispatch_arming"] = arming;
        }
    }
    if runtime == "webassembly"
        && let Some(inventory) = result["frontend"].get("dispatch_inventory")
    {
        workspace["dispatch_inventory"] = inventory.clone();
    }
    if let Some(classification) = result["frontend"].get("dispatch_classification") {
        workspace["dispatch_classification"] = classification.clone();
    }
    if let Some(class) = evidence_class {
        workspace["evidence_class"] = json!(class);
    }
    if !observed.claims.is_empty() {
        workspace["observed_claims"] = json!(observed.claims);
    }
    if !observed.nested.is_empty() {
        workspace["nested_guests"] = json!(observed.nested);
    }
    if let Some(state) = machine {
        workspace["machine_state"] = state;
    }
    if !handler_tables.is_empty() {
        workspace["handler_tables"] = json!(handler_tables);
    }
    if let Some(preview) = module_preview {
        workspace["captured_module_preview"] = preview;
    }
    if let Some(snapshot) = workspace["snapshots"]
        .as_array()
        .and_then(|items| items.first())
    {
        workspace["bytecode_artifact_id"] = snapshot["artifact_id"].clone();
    }
    Some(workspace)
}

/// Builds the workspace document. vm::store_documents publishes it with the
/// analysis it names.
/// Every workspace is kept; producers before 2.21.0 kept the first 256.
pub(crate) fn document(analysis: &Value, workspaces: Vec<Value>) -> Result<Value> {
    let handler_count = workspaces
        .iter()
        .map(|workspace| workspace["handlers"].as_array().map_or(0, Vec::len))
        .sum::<usize>();
    let snapshot_count = workspaces
        .iter()
        .map(|workspace| workspace["snapshots"].as_array().map_or(0, Vec::len))
        .sum::<usize>();
    let sample_count = workspaces
        .iter()
        .filter_map(|workspace| workspace["sample_count"].as_u64())
        .sum::<u64>();
    let unknown_count = workspaces
        .iter()
        .map(|workspace| workspace["unknowns"].as_array().map_or(0, Vec::len))
        .sum::<usize>();
    let mut document = json!({
        "contract_version": 2,
        "document_kind": "vm-opcode-workspace",
        "capture_mode": analysis["capture_mode"],
        "producer": {"id":"origin-trace-vm-opcode","version":PRODUCER_VERSION},
        "profile_digest": analysis["profile_digest"],
        "analysis_digest": analysis["document_digest"],
        "inputs": {"artifact_manifest_digest":analysis["inputs"]["artifact_manifest_digest"],
            "event_store_digest":analysis["inputs"]["event_store_digest"],
            "capture_provenance_digest":analysis["inputs"]["capture_provenance_digest"]},
        "workspaces": workspaces,
        "summary": {
            "workspace_count": workspaces.len(),
            "handler_count": handler_count,
            "snapshot_count": snapshot_count,
            "sample_count": sample_count,
            "unknown_count": unknown_count,
        },
    });
    document["document_digest"] = json!(vm::digest(&document)?);
    Ok(document)
}

// The C++ golden tests build a real evidence store from native encoder output.
// When the named variable is set, copy that exact store (manifest, events and
// content-addressed blobs) for consumers such as the rendered UI acceptance, so
// they never mirror the fixture by hand.
#[cfg(test)]
fn export_golden_evidence(root: &std::path::Path, variable: &str) {
    let Ok(out) = std::env::var(variable) else {
        return;
    };
    let out = std::path::Path::new(&out);
    std::fs::create_dir_all(out.join("blobs")).unwrap();
    for name in ["manifest.jsonl", "events.jsonl"] {
        std::fs::copy(root.join(name), out.join(name)).unwrap();
    }
    for entry in std::fs::read_dir(root.join("blobs")).unwrap() {
        let path = entry.unwrap().path();
        std::fs::copy(&path, out.join("blobs").join(path.file_name().unwrap())).unwrap();
    }
}

#[cfg(test)]
mod tests;
