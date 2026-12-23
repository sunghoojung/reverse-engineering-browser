//! The calls `docs/development/agent-cookbook.md` writes down, and the level
//! each recipe names. The tests of the binary read them from here too.
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) const COOKBOOK: &str = include_str!("../../../../../docs/development/agent-cookbook.md");

pub(crate) struct Call {
    pub(crate) recipe: u32,
    pub(crate) line: usize,
    pub(crate) tool: String,
    pub(crate) arguments: Value,
}

/// Every `tool {arguments}` of the cookbook, in the blocks and in the text.
pub(crate) fn calls(is_tool: impl Fn(&str) -> bool) -> Vec<Call> {
    let mut calls = Vec::new();
    for (at, _) in COOKBOOK.match_indices(" {") {
        let (before, rest) = (&COOKBOOK[..at], &COOKBOOK[at + 1..]);
        let tool = before
            .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .next()
            .unwrap();
        if !is_tool(tool) {
            continue;
        }
        let line = before.lines().count();
        let mut values = serde_json::Deserializer::from_str(rest).into_iter();
        let arguments = values
            .next()
            .unwrap()
            .unwrap_or_else(|error| panic!("line {line}: {tool} is not written as JSON: {error}"));
        let recipe = before
            .rsplit_once("\n## ")
            .and_then(|(_, heading)| heading.split_once('.')?.0.parse().ok())
            .unwrap_or(0);
        calls.push(Call {
            recipe,
            line,
            tool: tool.to_owned(),
            arguments,
        });
    }
    calls
}

/// The levels the table at the top names for each recipe, lowest first.
pub(crate) fn levels() -> BTreeMap<u32, Vec<&'static str>> {
    let mut levels = BTreeMap::<u32, Vec<&'static str>>::new();
    let table = COOKBOOK.split_once("| Level | Recipes |").unwrap().1;
    for row in table
        .lines()
        .skip(2)
        .take_while(|line| line.starts_with('|'))
    {
        let (level, recipes) = row.trim_matches('|').split_once('|').unwrap();
        let level = match level.trim() {
            level if level.starts_with("Read only") => "read-only",
            level if level.starts_with("Ask for actions") => "ask",
            level if level.starts_with("Full access") => "full",
            other => panic!("the level table has an unknown level: {other}"),
        };
        let words = recipes
            .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>();
        for (index, word) in words.iter().enumerate() {
            let Ok(last) = word.parse::<u32>() else {
                continue;
            };
            let first = match index.checked_sub(2).map(|start| &words[start..index]) {
                Some([first, "to"]) => first.parse().unwrap(),
                _ => last,
            };
            for recipe in first..=last {
                let named = levels.entry(recipe).or_default();
                if !named.contains(&level) {
                    named.push(level);
                }
            }
        }
    }
    levels
}

/// `arguments` with each placeholder, a text in angle brackets, replaced by
/// what `value` knows for its name.
pub(crate) fn filled(arguments: &Value, value: &mut dyn FnMut(&str) -> Value) -> Value {
    match arguments {
        Value::String(text) => match placeholder(text) {
            Some(name) => value(name),
            None => arguments.clone(),
        },
        Value::Array(items) => items.iter().map(|item| filled(item, value)).collect(),
        Value::Object(fields) => fields
            .iter()
            .map(|(name, field)| (name.clone(), filled(field, value)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        _ => arguments.clone(),
    }
}

fn placeholder(text: &str) -> Option<&str> {
    text.strip_prefix('<')?.strip_suffix('>')
}
