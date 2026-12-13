//! Syntactic proof that a dispatch selector is a direct bytecode fetch: an
//! integer, an adjacent indexed read, a one-read helper, or a name every write
//! of which is one of those. A selector it cannot prove has no fixed opcode
//! mapping.
use super::{BYTE_READ, integer, matching, without_nested_functions};
use regex::Regex;
use std::{collections::HashMap, sync::LazyLock};

static IDENTIFIER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_$][\w$]*$").expect("identifier"));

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
pub(super) struct SelectorFacts {
    /// (name, depth) to the offset of its first write when every write is a
    /// direct selector and the name is never mutated.
    names: HashMap<(String, usize), Option<usize>>,
    helpers: HashMap<String, bool>,
}

// These are deliberately syntactic checks, not an evaluator or a data-flow
// proof. An unrecognized selector cannot establish a fixed opcode mapping.
// `scope` is the region without nested function bodies, `before` the
// dispatch offset in it, and `source` the masked artifact helpers live in.
pub(super) fn direct_selector(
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
