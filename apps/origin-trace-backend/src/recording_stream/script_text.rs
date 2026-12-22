//! The text of a recorded script: where each recorded function stands in it, in
//! bytes, and what the source itself says about that function (its name and
//! where it is written).
//!
//! V8 counts a source position in UTF-16 units and the stored blob is UTF-8
//! (a lone surrogate as three bytes), so a range is converted here. The stored
//! artifact of the same SHA-256 holds the same bytes, so the range cuts it
//! too.
//!
//! A name is read from the parsed syntax only: the function's own name, or the
//! property, variable or member the source writes it as. Nothing is guessed,
//! and `written_at` says where the source puts the function, which is not
//! which key a running program used to pick it.
use super::{
    error::Result,
    reader::StreamReader,
    registry::{Registry, blob_bytes, script_flag},
};
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    ArrayExpression, ArrayExpressionElement, ArrowFunctionExpression, AssignmentExpression,
    AssignmentTarget, Expression, Function, MethodDefinition, ObjectExpression, ObjectProperty,
    ObjectPropertyKind, PropertyKey, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType};
use oxc_syntax::scope::ScopeFlags;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, OnceLock},
};

/// UTF-16 units between the marks that convert a position to a byte.
const MARK_EVERY: u64 = 1024;
/// A script longer than this is not parsed: its ranges are given, its names
/// are not.
const PARSE_BYTES: usize = 32 * 1024 * 1024;
/// Bytes of script text one reader keeps, and always the last script.
const KEPT_BYTES: usize = 64 * 1024 * 1024;
/// A name longer than this is not an identifier worth listing.
const NAME_CHARS: usize = 128;

/// Where the source writes a function: an element of an array literal or a
/// property of an object literal, with the name the literal is given when the
/// source gives it one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct WrittenAt {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub array: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub property: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub name: Option<String>,
    pub name_from: Option<&'static str>,
    pub written_at: Option<WrittenAt>,
}

/// A function's place in its script.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct SourceRange {
    /// SHA-256 of the whole script, which `get_artifacts` filters on.
    pub sha256: String,
    pub start_byte: u64,
    pub end_byte: u64,
    /// The stored artifact with that SHA-256, when the session holds one.
    pub artifact_id: Option<String>,
    /// `None` when the source gives the function no name, or the script could
    /// not be parsed (`name_from` says so).
    pub name: Option<String>,
    pub name_from: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub written_at: Option<WrittenAt>,
}

pub struct ScriptText {
    pub bytes: Vec<u8>,
    pub sha256: String,
    /// `(units, byte)` every `MARK_EVERY` units; empty when the text is ASCII.
    marks: Vec<(u64, usize)>,
    facts: OnceLock<std::result::Result<HashMap<usize, Facts>, &'static str>>,
}

fn sequence(lead: u8) -> usize {
    match lead {
        0x00..=0x7f => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        _ => 4,
    }
}

impl ScriptText {
    pub fn new(bytes: Vec<u8>, sha256: String) -> Self {
        let mut marks = Vec::new();
        if !bytes.is_ascii() {
            let (mut units, mut at, mut next) = (0u64, 0usize, 0u64);
            while at < bytes.len() {
                if units >= next {
                    marks.push((units, at));
                    next += MARK_EVERY;
                }
                let n = sequence(bytes[at]);
                units += if n == 4 { 2 } else { 1 };
                at += n;
            }
        }
        Self {
            bytes,
            sha256,
            marks,
            facts: OnceLock::new(),
        }
    }

    /// The byte a UTF-16 position stands at, the end of the text for any
    /// position after it.
    pub fn byte_of(&self, units: u64) -> usize {
        if self.marks.is_empty() {
            return usize::try_from(units).map_or(self.bytes.len(), |u| u.min(self.bytes.len()));
        }
        let i = self.marks.partition_point(|(u, _)| *u <= units);
        let (mut seen, mut at) = self.marks[i.saturating_sub(1)];
        while seen < units && at < self.bytes.len() {
            let n = sequence(self.bytes[at]);
            seen += if n == 4 { 2 } else { 1 };
            at += n;
        }
        at.min(self.bytes.len())
    }

    /// The text of `start..end`, a lone surrogate replaced.
    pub fn slice(&self, start: usize, end: usize) -> String {
        String::from_utf8_lossy(&self.bytes[start..end]).into_owned()
    }

    fn facts(&self) -> &std::result::Result<HashMap<usize, Facts>, &'static str> {
        self.facts.get_or_init(|| names_in(&self.bytes))
    }
}

/// The bytes as a `str` of the same length: a lone surrogate, three bytes,
/// becomes U+FFFD, three bytes, so every position stays where it was.
fn same_length_utf8(bytes: &[u8]) -> Option<String> {
    let mut text = bytes.to_vec();
    let mut at = 0;
    while at + 2 < text.len() {
        if text[at] == 0xed && text[at + 1] >= 0xa0 {
            text[at..at + 3].copy_from_slice("\u{fffd}".as_bytes());
            at += 3;
        } else {
            at += 1;
        }
    }
    String::from_utf8(text).ok()
}

fn names_in(bytes: &[u8]) -> std::result::Result<HashMap<usize, Facts>, &'static str> {
    if bytes.len() > PARSE_BYTES {
        return Err("the script is too large to parse for names");
    }
    let source = same_length_utf8(bytes).ok_or("the script is not text")?;
    let stack = crate::vm::dispatch_shape::javascript::syntax_stack(&source);
    stacker::grow(stack, || {
        for kind in [SourceType::mjs().with_script(true), SourceType::mjs()] {
            let allocator = Allocator::default();
            let parsed = Parser::new(&allocator, &source, kind).parse();
            if parsed.fatal_error || !parsed.diagnostics.is_empty() {
                continue;
            }
            let mut names = Names::default();
            names.visit_program(&parsed.program);
            return Ok(names.finish());
        }
        Err("the script does not parse, so no name is read from it")
    })
}

fn listable(name: &str) -> Option<String> {
    let identifier = !name.is_empty()
        && name.chars().count() <= NAME_CHARS
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '#'));
    identifier.then(|| name.to_string())
}

fn key_name(key: &PropertyKey) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(id) => listable(&id.name),
        PropertyKey::PrivateIdentifier(id) => listable(&format!("#{}", id.name)),
        PropertyKey::StringLiteral(text) => listable(text.value.as_str()?),
        PropertyKey::NumericLiteral(number) => listable(&number.value.to_string()),
        _ => None,
    }
}

/// Where the parameter list of a function expression starts, which is the key
/// its facts are kept under.
fn function_of(expression: &Expression) -> Option<u32> {
    match expression.without_parentheses() {
        Expression::FunctionExpression(f) => Some(f.params.span.start),
        Expression::ArrowFunctionExpression(f) => Some(f.params.span.start),
        _ => None,
    }
}

#[derive(Default)]
struct Names {
    facts: HashMap<u32, Facts>,
    /// The start of a function's whole text, for the forms V8 counts from there.
    starts: HashMap<u32, u32>,
    /// The name an array or object literal is given, by where it starts.
    literals: HashMap<u32, String>,
}

impl Names {
    fn name(&mut self, at: u32, name: Option<String>, from: &'static str) {
        let entry = self.facts.entry(at).or_default();
        if entry.name.is_none()
            && let Some(name) = name
        {
            entry.name = Some(name);
            entry.name_from = Some(from);
        }
    }

    fn literal(&mut self, value: &Expression, name: &str) {
        let value = value.without_parentheses();
        if matches!(
            value,
            Expression::ArrayExpression(_) | Expression::ObjectExpression(_)
        ) && let Some(name) = listable(name)
        {
            self.literals.insert(value.span().start, name);
        }
    }

    fn finish(self) -> HashMap<usize, Facts> {
        let mut out: HashMap<usize, Facts> = self
            .starts
            .iter()
            .filter_map(|(start, at)| {
                let facts = self.facts.get(at)?;
                Some((*start as usize, facts.clone()))
            })
            .collect();
        out.extend(self.facts.into_iter().map(|(at, f)| (at as usize, f)));
        out
    }
}

impl<'a> Visit<'a> for Names {
    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        let at = function.params.span.start;
        self.starts.insert(function.span.start, at);
        if let Some(id) = &function.id {
            // Its own name stands before the one it is written under.
            if let Some(name) = listable(&id.name) {
                let entry = self.facts.entry(at).or_default();
                entry.name = Some(name);
                entry.name_from = Some("its own name");
            }
        }
        walk::walk_function(self, function, flags);
    }

    fn visit_arrow_function_expression(&mut self, arrow: &ArrowFunctionExpression<'a>) {
        self.starts
            .insert(arrow.span.start, arrow.params.span.start);
        walk::walk_arrow_function_expression(self, arrow);
    }

    fn visit_variable_declarator(&mut self, declarator: &VariableDeclarator<'a>) {
        if let (Some(name), Some(value)) = (declarator.id.get_identifier_name(), &declarator.init) {
            if let Some(at) = function_of(value) {
                self.name(at, listable(&name), "the variable it is assigned to");
            }
            self.literal(value, &name);
        }
        walk::walk_variable_declarator(self, declarator);
    }

    fn visit_assignment_expression(&mut self, assignment: &AssignmentExpression<'a>) {
        let (name, from) = match &assignment.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                (Some(id.name.to_string()), "the variable it is assigned to")
            }
            AssignmentTarget::StaticMemberExpression(member) => (
                Some(member.property.name.to_string()),
                "the member it is assigned to",
            ),
            _ => (None, ""),
        };
        if let Some(name) = name {
            if let Some(at) = function_of(&assignment.right) {
                self.name(at, listable(&name), from);
            }
            self.literal(&assignment.right, &name);
        }
        walk::walk_assignment_expression(self, assignment);
    }

    fn visit_array_expression(&mut self, array: &ArrayExpression<'a>) {
        let name = self.literals.get(&array.span.start).cloned();
        for (index, element) in array.elements.iter().enumerate() {
            // A spread shifts every index after it by a number the source does
            // not say.
            if matches!(element, ArrayExpressionElement::SpreadElement(_)) {
                break;
            }
            if let Some(at) = element.as_expression().and_then(function_of) {
                self.facts.entry(at).or_default().written_at = Some(WrittenAt {
                    array: name.clone(),
                    index: Some(index),
                    ..WrittenAt::default()
                });
            }
        }
        walk::walk_array_expression(self, array);
    }

    fn visit_object_expression(&mut self, object: &ObjectExpression<'a>) {
        let name = self.literals.get(&object.span.start).cloned();
        for property in &object.properties {
            let ObjectPropertyKind::ObjectProperty(property) = property else {
                continue;
            };
            if let (Some(at), Some(key)) = (function_of(&property.value), key_name(&property.key)) {
                self.facts.entry(at).or_default().written_at = Some(WrittenAt {
                    object: name.clone(),
                    property: Some(key),
                    ..WrittenAt::default()
                });
            }
        }
        walk::walk_object_expression(self, object);
    }

    fn visit_object_property(&mut self, property: &ObjectProperty<'a>) {
        if let Some(at) = function_of(&property.value) {
            self.name(at, key_name(&property.key), "the property it is written as");
        }
        walk::walk_object_property(self, property);
    }

    fn visit_method_definition(&mut self, method: &MethodDefinition<'a>) {
        let at = method.value.params.span.start;
        self.name(at, key_name(&method.key), "the method name");
        walk::walk_method_definition(self, method);
    }
}

/// A function's script text and where it stands in it, or why there is none.
pub type Found = std::result::Result<(Arc<ScriptText>, SourceRange), &'static str>;

impl StreamReader {
    /// Where the text of each of these JavaScript functions stands, or why
    /// that is not known. One script is read once, however its functions are
    /// mixed with those of others.
    pub fn source_ranges(
        &self,
        numbers: impl Iterator<Item = u32>,
    ) -> Result<BTreeMap<u32, std::result::Result<SourceRange, &'static str>>> {
        let reg = self.registry()?;
        let by_script: BTreeSet<(Option<u32>, u32)> = numbers
            .map(|number| (reg.function(number).map(|f| f.script_id), number))
            .collect();
        by_script
            .into_iter()
            .map(|(_, number)| {
                let found = self.function_text(&reg, number)?;
                Ok((number, found.map(|(_, range)| range)))
            })
            .collect()
    }

    /// The text of the script of JavaScript function `number`, kept for the
    /// next function of the same script.
    pub fn function_text(&self, reg: &Registry, number: u32) -> Result<Found> {
        let Some(function) = reg.function(number) else {
            return Ok(Err("the recording does not define that function"));
        };
        let Some(script) = reg.script(function.script_id) else {
            return Ok(Err("the recording does not hold its script"));
        };
        if script.flags & script_flag::NO_SOURCE != 0 || script.blob == 0 {
            return Ok(Err("V8 had no source text for its script"));
        }
        let Some(blob) = reg.blob(script.blob) else {
            return Ok(Err("the recording does not hold its script's text"));
        };
        let mut kept = self.scripts.lock().unwrap();
        let text = match kept.iter().find(|(n, _)| *n == blob.number) {
            Some((_, text)) => text.clone(),
            None => {
                let bytes = blob_bytes(&self.files, blob, u64::MAX)?;
                let text = Arc::new(ScriptText::new(bytes, super::query::hex(&blob.sha256)));
                kept.push((blob.number, text.clone()));
                let mut held: usize = kept.iter().map(|(_, t)| t.bytes.len()).sum();
                while held > KEPT_BYTES && kept.len() > 1 {
                    held -= kept.remove(0).1.bytes.len();
                }
                text
            }
        };
        drop(kept);
        let start = text.byte_of(u64::from(function.start));
        let end = text.byte_of(u64::from(function.end)).max(start);
        let (facts, refused) = match text.facts() {
            Ok(facts) => (facts.get(&start).cloned().unwrap_or_default(), None),
            Err(why) => (Facts::default(), Some(*why)),
        };
        let range = SourceRange {
            sha256: text.sha256.clone(),
            start_byte: start as u64,
            end_byte: end as u64,
            artifact_id: None,
            name: facts.name,
            name_from: facts.name_from.or(refused),
            written_at: facts.written_at,
        };
        Ok(Ok((text, range)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(source: &str, at: &str) -> Facts {
        let start = source.find(at).unwrap();
        names_in(source.as_bytes())
            .unwrap()
            .get(&start)
            .cloned()
            .unwrap_or_default()
    }

    #[test]
    fn a_name_is_what_the_syntax_says() {
        let source = "var T=[function(a1){},x=>x];var o={add(b1){},'sub':function(c1){},[k]:function(d1){}};\
                      function named(e1){};o.run=function(f1){};class C{go(g1){}};const h=(i1)=>1;";
        let add = facts(source, "(a1)");
        assert_eq!(
            (add.name, add.written_at.clone().unwrap().index),
            (None, Some(0))
        );
        assert_eq!(add.written_at.unwrap().array.as_deref(), Some("T"));
        assert_eq!(facts(source, "x=>x").written_at.unwrap().index, Some(1));
        let method = facts(source, "(b1)");
        assert_eq!(method.name.as_deref(), Some("add"));
        assert_eq!(method.written_at.unwrap().property.as_deref(), Some("add"));
        assert_eq!(facts(source, "(c1)").name.as_deref(), Some("sub"));
        // A computed key is a value the source does not say.
        assert_eq!(facts(source, "(d1)"), Facts::default());
        assert_eq!(facts(source, "(e1)").name.as_deref(), Some("named"));
        assert_eq!(facts(source, "(f1)").name.as_deref(), Some("run"));
        assert_eq!(facts(source, "(g1)").name.as_deref(), Some("go"));
        assert_eq!(facts(source, "(i1)").name.as_deref(), Some("h"));
    }

    #[test]
    fn an_index_after_a_spread_is_not_given() {
        let source = "var T=[...q,function(a1){}];";
        assert_eq!(facts(source, "(a1)").written_at, None);
    }

    #[test]
    fn positions_count_utf16_units() {
        let mut source = "é😀".repeat(2000);
        source.push_str("function f(){}");
        let text = ScriptText::new(source.clone().into_bytes(), String::new());
        let byte = source.find("function").unwrap();
        assert_eq!(text.byte_of(3 * 2000), byte);
        assert_eq!(text.byte_of(3 * 1500), 6 * 1500);
        assert_eq!(text.byte_of(u64::MAX), source.len());
        // A lone surrogate keeps every position.
        let lone = [b'"', 0xed, 0xa0, 0x80, b'"', b';'];
        assert_eq!(same_length_utf8(&lone).unwrap().len(), lone.len());
    }
}
