//! JavaScript rule scanning: masks literal text, scans each function region's
//! own text once, and finds threaded dispatch cycles.
use super::{JS_RULES, js_lexer, observation, rank};
use crate::error::Result;
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::LazyLock,
};

/// Blank comments, quoted and template text and regular-expression bodies,
/// keeping every byte offset, line terminators outside them, template
/// substitution code and its braces, and each literal's two slashes. A kept
/// slash still names the regex-or-division guess for consumers that refuse it.
/// The input must be complete source text: masking a slice or masked text
/// re-guesses its slashes without the context that decided them.
pub(crate) fn mask(source: &str) -> String {
    use js_lexer::{Kind, Lexer};
    let mut bytes = source.as_bytes().to_vec();
    for token in Lexer::new(source) {
        match token.kind {
            Kind::Comment | Kind::String | Kind::TemplateText => {
                bytes[token.start..token.end].fill(b' ');
            }
            Kind::Regex { body_end, .. } => {
                bytes[token.start + 1..body_end].fill(b' ');
                bytes[body_end + 1..token.end].fill(b' ');
            }
            _ => (),
        }
    }
    // Every blanked range starts and ends at an ASCII delimiter.
    String::from_utf8(bytes).expect("UTF-8 literal masking")
}
/// The closing byte for each of `openings`, ascending offsets of `open` in
/// `text`, found in one pass. Scanning forward from each opening separately
/// costs the distance to its close every time, quadratic in a long text of
/// openings. Only the brackets of the given kind count; memory is one entry
/// per nested wanted opening.
pub(crate) fn closings(
    text: &[u8],
    (open, close): (u8, u8),
    openings: &[usize],
) -> Vec<Option<usize>> {
    let mut found = vec![None; openings.len()];
    let mut wanted = openings.iter().copied().enumerate().peekable();
    // (index into `openings`, the depth just inside that opening)
    let mut inside = Vec::<(usize, usize)>::new();
    let mut depth = 0usize;
    for (offset, &byte) in text.iter().enumerate() {
        if byte == open {
            depth += 1;
            if wanted.peek().is_some_and(|(_, at)| *at == offset) {
                inside.push((wanted.next().unwrap().0, depth));
            }
        } else if byte == close {
            if inside.last().is_some_and(|(_, level)| *level == depth) {
                found[inside.pop().unwrap().0] = Some(offset);
            }
            depth = depth.saturating_sub(1);
        }
    }
    found
}
/// One function region's own text: its masked bytes with each nested
/// region's body collapsed to a single space. A byte is then scanned only by
/// the innermost region that holds it, so the pass over every region is
/// linear in the source however deeply its functions nest. Patterns cannot
/// match inside a collapsed body, which was all blanks before, and an
/// identifier never spans one, so matches are those of the blanked region.
struct OwnText {
    text: String,
    /// (offset in `text`, offset in the region) where each piece begins.
    pieces: Vec<(usize, usize)>,
    /// Each nested region in `text`: just after its `{`, and its `}`.
    nested: Vec<(usize, usize)>,
}
impl OwnText {
    fn new(masked: &str, (start, end): (usize, usize), nested: &[(usize, usize)]) -> Self {
        let bytes = masked.as_bytes();
        let mut text = Vec::with_capacity(end - start);
        let mut pieces = vec![(0, 0)];
        let mut positions = Vec::with_capacity(nested.len());
        let mut at = start;
        for &(a, b) in nested {
            text.extend_from_slice(&bytes[at..a]);
            let inside = text.len();
            if b > a {
                pieces.push((inside, a - start));
                text.push(b' ');
            }
            pieces.push((text.len(), b - start));
            positions.push((inside, text.len()));
            at = b;
        }
        text.extend_from_slice(&bytes[at..end]);
        Self {
            // Every cut is next to an ASCII brace.
            text: String::from_utf8(text).expect("masked nested source"),
            pieces,
            nested: positions,
        }
    }
    /// The region offset of the `text` offset `at`.
    fn region_offset(&self, at: usize) -> usize {
        let (text, region) = self.pieces[self.pieces.partition_point(|(text, _)| *text <= at) - 1];
        region + (at - text)
    }
}
/// The names a body, with every body nested in it, dispatches through an
/// indexed call (`t[i](`) and calls by name. Names borrow the masked source.
#[derive(Default)]
struct Calls<'a> {
    dispatched: BTreeSet<&'a str>,
    called: BTreeSet<&'a str>,
}
impl<'a> Calls<'a> {
    fn own(masked: &'a str, start: usize, own: &OwnText) -> Self {
        static INDEXED_CALL: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\b([A-Za-z_$][\w$]*)\s*\[(?:[^\[\]]+|\[[^\[\]]*\])+\]\s*\(").unwrap()
        });
        static CALLED_NAME: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\b([A-Za-z_$][\w$]*)\s*\(").unwrap());
        let names = |pattern: &Regex| {
            pattern
                .captures_iter(&own.text)
                .map(|captures| {
                    let name = captures.get(1).unwrap();
                    let at = start + own.region_offset(name.start());
                    &masked[at..at + name.len()]
                })
                .collect::<BTreeSet<_>>()
        };
        Self {
            dispatched: names(&INDEXED_CALL),
            called: names(&CALLED_NAME),
        }
    }
    /// Adds a nested body's names, moving the smaller set into the larger so
    /// a name is moved at most a logarithmic number of times.
    fn absorb(&mut self, other: Self) {
        for (mine, theirs) in [
            (&mut self.dispatched, other.dispatched),
            (&mut self.called, other.called),
        ] {
            let mut theirs = theirs;
            if theirs.len() > mine.len() {
                std::mem::swap(mine, &mut theirs);
            }
            mine.extend(theirs);
        }
    }
}
pub(super) fn js(source: &str) -> Result<(Vec<Value>, Vec<Value>)> {
    static SIGNATURE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?:\bfunction\b[^{}]{0,1024}|\([^(){}]{0,1024}\)\s*=>|[A-Za-z_$][\w$]*\s*=>)\s*\{",
        )
        .unwrap()
    });
    static LOOP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:while|for)\s*\(").unwrap());
    static DISPATCH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\bswitch\s*\(|\b[A-Za-z_$][\w$]*\s*\[(?:[^\[\]]+|\[[^\[\]]*\])+\]\s*\(")
            .unwrap()
    });
    // `h = t[selector]` whose temporary the same region calls.
    static ALIASED_READ: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b([A-Za-z_$][\w$]*)\s*=\s*[A-Za-z_$][\w$.]*\s*\[(?:[^\[\]]+|\[[^\[\]]*\])+\]\s*(?:[;,)\n]|$)")
            .unwrap()
    });
    static CALLED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b([A-Za-z_$][\w$]*)\s*(?:\(|\.\s*(?:call|apply)\s*\()").unwrap()
    });
    let dispatch = |region: &str| {
        let direct = DISPATCH.find(region).map(|m| (m.start(), m.end()));
        let called = CALLED
            .captures_iter(region)
            .map(|captures| captures.get(1).unwrap().as_str())
            .collect::<BTreeSet<_>>();
        let aliased = ALIASED_READ
            .captures_iter(region)
            .find(|captures| called.contains(&captures[1]))
            .map(|captures| {
                let m = captures.get(0).unwrap();
                (m.start(), m.end())
            });
        direct.into_iter().chain(aliased).min()
    };
    let masked = mask(source);
    let mut openings = SIGNATURE
        .find_iter(&masked)
        .map(|m| m.end() - 1)
        .collect::<BTreeSet<_>>();
    let mut omissions = Vec::new();
    let mut stack = Vec::new();
    let mut regions = vec![(0, source.len())];
    for (i, c) in masked.bytes().enumerate() {
        if c == b'{' {
            stack.push(i);
        } else if c == b'}'
            && let Some(start) = stack.pop()
            && openings.remove(&start)
        {
            regions.push((start + 1, i));
        }
    }
    if !openings.is_empty() {
        omissions.push(json!({
            "reason": "javascript-unterminated-function",
            "observed_records": openings.len()
        }));
    }
    regions.sort_by_key(|(start, end)| (*start, std::cmp::Reverse(*end)));
    let mut children = BTreeMap::<(usize, usize), Vec<(usize, usize)>>::new();
    let mut parents = Vec::<(usize, usize)>::new();
    for region in &regions {
        while parents.last().is_some_and(|p| region.0 >= p.1) {
            parents.pop();
        }
        if let Some(parent) = parents.last().filter(|p| region.1 <= p.1) {
            children.entry(*parent).or_default().push(*region);
        }
        parents.push(*region);
    }
    // Innermost first: a nested region is strictly smaller than its parent,
    // so the names it calls are known before its parent needs them. The best
    // region is a strict maximum of (score, families, earliest start), so the
    // order never changes which one is reported.
    regions.sort_by_key(|(start, end)| end - start);
    let mut calls = HashMap::<(usize, usize), Calls>::new();
    let mut best = Vec::new();
    let mut best_rank = (0, 0, usize::MAX);
    for (start, end) in regions {
        // Byte coordinates exclude masked comments and quoted text. Original
        // source remains available for bytecode extraction.
        let nested = children.remove(&(start, end)).unwrap_or_default();
        let own = OwnText::new(&masked, (start, end), &nested);
        let nested_calls = nested
            .iter()
            .map(|region| calls.remove(region).unwrap_or_default())
            .collect::<Vec<_>>();
        let span = |a: usize, b: usize| (own.region_offset(a), own.region_offset(b));
        let mut observations = Vec::new();
        if let Some(a) = LOOP.find(&own.text)
            && let Some(b) = dispatch(&own.text)
        {
            let (a, b) = span(a.start().min(b.0), a.end().max(b.1));
            observations.push(observation(
                "js.dispatch-loop",
                a,
                b,
                "A loop and a switch, an indexed callable, or a called alias of an indexed read occur in the same function region.",
            ));
        } else if let Some((a, b)) = threaded_cycle(&own, &nested_calls) {
            observations.push(observation(
                "js.dispatch-loop",
                a,
                b,
                "A table literal's own functions dispatch the table again, directly or through a function of the region: a threaded cycle that repeats without a syntactic loop.",
            ));
        }
        for (id, detail, patterns) in JS_RULES.iter() {
            let mut first = None::<(usize, usize)>;
            let mut count = 0usize;
            for pattern in patterns {
                for m in pattern.find_iter(&own.text) {
                    count += 1;
                    if first.is_none_or(|f| m.start() < f.0) {
                        first = Some((m.start(), m.end()));
                    }
                }
            }
            if let Some((a, b)) = first {
                let (a, b) = span(a, b);
                let mut o = observation(id, a, b, detail);
                o["match_count"] = json!(count);
                // Every match is counted since producer 1.12.0.
                o["matches_truncated"] = json!(false);
                observations.push(o);
            }
        }
        for o in &mut observations {
            o["coordinate"]["byte_offset"] =
                json!(o["coordinate"]["byte_offset"].as_u64().unwrap() + start as u64);
            o["function_region"] = json!({"byte_offset":start,"byte_size":end-start});
        }
        let (score, families) = rank(&observations);
        if score > best_rank.0
            || score == best_rank.0
                && (families > best_rank.1 || families == best_rank.1 && start < best_rank.2)
        {
            best = observations;
            best_rank = (score, families, start);
        }
        if (start, end) != (0, source.len()) {
            let mut region_calls = Calls::own(&masked, start, &own);
            for nested in nested_calls {
                region_calls.absorb(nested);
            }
            calls.insert((start, end), region_calls);
        }
    }
    Ok((best, omissions))
}
/// A table literal of a region whose own function elements dispatch that
/// table again (`ops = [function(s){ return ops[code[pc++]](s); }]`),
/// directly or through a named function of the region they call (a shared
/// `next()`), threads each handler to the next: a dispatch cycle without a
/// syntactic loop. Returns the literal's span in region coordinates.
/// `nested` holds the names each nested body calls, in `own.nested` order.
/// Every literal is checked; its brackets are matched in one pass and only
/// the bodies inside it are visited, so the work is linear in the region.
fn threaded_cycle(own: &OwnText, nested: &[Calls]) -> Option<(usize, usize)> {
    static TABLE_LITERAL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b([A-Za-z_$][\w$]*)\s*=\s*[\[{]").unwrap());
    // The name a child function is declared or bound to, just before its body.
    static NAMED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:\bfunction\s+([A-Za-z_$][\w$]*)\s*\([^()]*\)|\b([A-Za-z_$][\w$]*)\s*=\s*(?:function\b[^(){}]*\([^()]*\)|\([^()]*\)\s*=>))\s*$").unwrap()
    });
    let region = own.text.as_str();
    if !TABLE_LITERAL.is_match(region) {
        return None;
    }
    let bytes = region.as_bytes();
    let names = own
        .nested
        .iter()
        .map(|&(inside, _)| {
            let header = &region[..inside.saturating_sub(1)];
            let window = header.len().saturating_sub(1100);
            (0..=window)
                .rev()
                .find(|at| header.is_char_boundary(*at))
                .and_then(|at| NAMED.captures(&header[at..]))
                .and_then(|captures| captures.get(1).or_else(|| captures.get(2)))
                .map(|name| name.as_str())
        })
        .collect::<Vec<_>>();
    let helpers = names
        .iter()
        .zip(nested)
        .filter_map(|(name, calls)| Some((name.as_ref()?, &calls.dispatched)))
        .filter(|(_, dispatched)| !dispatched.is_empty())
        .collect::<BTreeMap<_, _>>();
    let literals = TABLE_LITERAL
        .captures_iter(region)
        .filter_map(|captures| {
            let table = captures.get(1).unwrap();
            (!region[..table.start()].trim_end().ends_with('.')).then(|| {
                let whole = captures.get(0).unwrap();
                (table.as_str(), whole.start(), whole.end() - 1)
            })
        })
        .collect::<Vec<_>>();
    let mut closing = HashMap::new();
    for pair in [(b'[', b']'), (b'{', b'}')] {
        let openings = literals
            .iter()
            .map(|&(_, _, opening)| opening)
            .filter(|&opening| bytes[opening] == pair.0)
            .collect::<Vec<_>>();
        closing.extend(
            openings
                .iter()
                .copied()
                .zip(closings(bytes, pair, &openings)),
        );
    }
    for (table, start, opening) in literals {
        let Some(Some(closing)) = closing.get(&opening).copied() else {
            continue;
        };
        let first = own.nested.partition_point(|&(inside, _)| inside <= opening);
        let threads = own.nested[first..]
            .iter()
            .zip(&nested[first..])
            .take_while(|((inside, _), _)| *inside < closing)
            .any(|((_, close), calls)| {
                *close < closing
                    && (calls.dispatched.contains(table)
                        || calls.called.iter().any(|name| {
                            helpers
                                .get(name)
                                .is_some_and(|dispatched| dispatched.contains(table))
                        }))
            });
        if threads {
            return Some((own.region_offset(start), own.region_offset(closing) + 1));
        }
    }
    None
}
