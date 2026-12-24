//! Every call of the cookbook, checked against the tools as they are.
//! `tests/mcp_stdio/cookbook.rs` runs the ones a stored session answers.
#[path = "../../../../../tests/mcp_stdio/cookbook/recipes.rs"]
mod recipes;
use super::super::arguments::accepted;
use super::super::listing::listed_tools;
use super::super::schema::input_schema;
use super::*;
use serde_json::Value;

/// A value of the kind a placeholder names. Only its form counts here.
fn example(name: &str) -> Value {
    match name {
        "the authorized page" | "a page of the authorized site" => {
            json!("https://authorized.example/")
        }
        "child origin" => json!("https://authorized.example"),
        "sha256" => json!("ab".repeat(32)),
        "host" => json!("authorized.example"),
        "name" => json!("Continue"),
        name if name == "ref" || name.starts_with("ref of the ") => json!("e7"),
        "function"
        | "another function"
        | "instruction offset"
        | "script_id"
        | "index"
        | "index of the opener"
        | "index of the popup"
        | "call_frame_index" => json!(3),
        "run_id" => json!("0123456789abcdef0123456789abcdef"),
        _ => json!("3"),
    }
}

/// A recipe that names a tool its level does not list, or arguments the tool
/// refuses, sends every agent that follows it into an error.
#[test]
fn every_call_fits_its_tool_at_the_level_the_recipe_names() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let start = session_start_tool(&spec).unwrap()["inputSchema"].clone();
    let listed = ["read-only", "ask", "full"].map(|level| {
        let admission = Admission::for_level(&spec, level).unwrap();
        let tools = listed_tools(&spec, &ops, admission).unwrap();
        let names = tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned());
        (level, names.collect::<std::collections::BTreeSet<_>>())
    });
    let levels = recipes::levels();
    let calls = recipes::calls(|name| ops.contains_key(name) || name == START_TOOL);
    assert!(calls.len() > 100, "{}", calls.len());
    let mut wrong = Vec::new();
    for call in &calls {
        let recipes::Call {
            recipe, line, tool, ..
        } = call;
        // Recipe 24 is about Full access itself.
        let named = levels.get(recipe).map_or(&["full"][..], Vec::as_slice);
        let reaches = |(level, tools): &(&str, std::collections::BTreeSet<String>)| {
            named.contains(level) && tools.contains(tool)
        };
        if !listed.iter().any(reaches) {
            wrong.push(format!("line {line}: {tool} is not listed at {named:?}"));
        }
        let schema = match ops.get(tool) {
            Some((_, _, definition)) => input_schema(&spec, definition).unwrap(),
            None => start.clone(),
        };
        let arguments = recipes::filled(&call.arguments, &mut example);
        let arguments = accepted(&schema, &arguments);
        if let Some(refusal) = refusal(&schema, &arguments).unwrap() {
            wrong.push(format!("line {line}: {tool} {arguments}: {refusal}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A page stops where its rows fill the answer, so a next page at a fixed step
/// skips rows, and a copied cursor belongs to somebody else's session.
#[test]
fn a_place_to_read_on_from_is_never_a_number() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    for call in recipes::calls(|name| ops.contains_key(name)) {
        for (name, value) in call.arguments.as_object().unwrap() {
            let place = ["after", "before", "cursor", "start", "since_ns", "until_ns"]
                .contains(&name.as_str())
                || name.ends_with("offset");
            let start = *value == 0 || value == "0";
            let named = value.as_str().is_some_and(|text| text.starts_with('<'));
            assert!(
                !place || start || named,
                "line {}: {} {name} is {value}",
                call.line,
                call.tool
            );
        }
    }
}

#[test]
fn every_recipe_names_its_level() {
    let levels = recipes::levels();
    let recipes = recipes::COOKBOOK
        .lines()
        .filter_map(|line| {
            line.strip_prefix("## ")?
                .split_once('.')?
                .0
                .parse::<u32>()
                .ok()
        })
        .collect::<Vec<_>>();
    assert!(recipes.len() > 30, "{recipes:?}");
    for recipe in recipes {
        // The text under the table says why these two are not in it.
        assert!(
            levels.contains_key(&recipe) || [24, 37].contains(&recipe),
            "recipe {recipe} is not in the level table"
        );
    }
}
