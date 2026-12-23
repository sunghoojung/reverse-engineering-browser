//! What a call may say, and what a refused one is told.
use super::super::arguments::{accepted, digits, kinds, nearest};
use super::super::schema::{input_schema, listed_schema};
use super::super::session::start_schema;
use super::super::unknown_tool;
use super::*;
use serde_json::Value;

/// The arguments a call of `name` sends on, or why they are refused.
fn read(name: &str, arguments: &Value) -> Result<Value, String> {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let schema = input_schema(&spec, &ops[name].2).unwrap();
    let arguments = accepted(&schema, arguments);
    match refusal(&schema, &arguments).unwrap() {
        None => Ok(arguments),
        Some(refusal) => Err(refusal),
    }
}

fn refused(name: &str, arguments: Value) -> String {
    read(name, &arguments).expect_err(name)
}

/// A count, an ID and a switch are read as a number or as text, each sent on
/// in the type its schema lists.
#[test]
fn a_scalar_is_read_in_either_spelling() {
    let page = json!({"limit": 10, "process_id": 7, "after": "260479"});
    for arguments in [
        json!({"limit": 10, "process_id": 7, "after": "260479"}),
        json!({"limit": "10", "process_id": "7", "after": 260479}),
        json!({"limit": 10.0, "process_id": "7", "after": 260479.0}),
    ] {
        assert_eq!(read("get_events", &arguments).unwrap(), page, "{arguments}");
    }
    for start in [json!(200), json!("200")] {
        let mut arguments = json!({"artifact_id": "9", "session_id": 4});
        arguments["start_line"] = start.clone();
        arguments["line_count"] = start;
        assert_eq!(
            read("get_source_format", &arguments).unwrap(),
            json!({"artifact_id": "9", "session_id": "4", "start_line": 200, "line_count": 200})
        );
    }
    for failed in [json!(true), json!("true"), json!(1), json!("1")] {
        let arguments = json!({"failed": failed});
        assert_eq!(
            read("get_requests", &arguments).unwrap(),
            json!({"failed": true})
        );
    }
}

/// How a sample gives its numbers.
#[derive(Clone, Copy)]
enum Spelling {
    Listed,
    Text,
    Number,
}

/// A value of `schema` with every field of it, and 5 for each number.
fn sample(schema: &Value, spelling: Spelling, numbers: &mut usize) -> Value {
    if !schema["const"].is_null() {
        return schema["const"].clone();
    }
    let form = ["oneOf", "anyOf"].iter().find_map(|key| schema[key].get(0));
    if let Some(form) = form.filter(|_| schema["type"].is_null()) {
        return sample(form, spelling, numbers);
    }
    let kinds = kinds(schema);
    match kinds.first().copied().unwrap_or("none") {
        // A document with a format of its own is judged as it came.
        "object" if !schema["properties"]["format"]["const"].is_null() => json!({}),
        "object" => {
            let fields = schema["properties"].as_object().into_iter().flatten();
            fields
                .map(|(name, field)| (name.clone(), sample(field, spelling, numbers)))
                .collect::<serde_json::Map<_, _>>()
                .into()
        }
        "array" => json!([sample(&schema["items"], spelling, numbers)]),
        kind @ ("integer" | "number") => {
            *numbers += 1;
            assert!(!kinds.contains(&"string"), "{kind} or text: {schema}");
            match spelling {
                Spelling::Text => json!("5"),
                Spelling::Listed | Spelling::Number => json!(5),
            }
        }
        "string" if digits(schema) => {
            *numbers += 1;
            match spelling {
                Spelling::Listed | Spelling::Text => json!("5"),
                Spelling::Number => json!(5),
            }
        }
        "boolean" => json!(true),
        _ => json!("a"),
    }
}

/// A number out of one answer goes into the next call as it is, whichever
/// spelling either uses, at every place of every tool that takes one.
#[test]
fn every_number_of_every_tool_is_read_in_either_spelling() {
    let spec = specification().unwrap();
    let mut tools = operations(&spec)
        .unwrap()
        .into_iter()
        .map(|(name, (_, _, definition))| (name, input_schema(&spec, &definition).unwrap()))
        .collect::<Vec<_>>();
    tools.push((
        "start_live_session".to_owned(),
        start_schema(&spec).unwrap(),
    ));
    let mut numbers = 0;
    for (name, schema) in &tools {
        // Each action of a body is a form of its own.
        let actions = schema["properties"]["body"]["oneOf"].as_array();
        let actions = actions.filter(|_| schema["properties"]["body"]["type"].is_null());
        for action in 0..actions.map_or(1, Vec::len) {
            let mut one = schema.clone();
            if let Some(actions) = actions {
                one["properties"]["body"] = actions[action].clone();
            }
            let mut sample = |spelling| sample(&one, spelling, &mut numbers);
            let listed = sample(Spelling::Listed);
            for spelled in [sample(Spelling::Text), sample(Spelling::Number)] {
                assert_eq!(accepted(schema, &spelled), listed, "{name}: {spelled}");
            }
        }
    }
    assert!(numbers > 1000, "{numbers} numbers");
}

/// A confirmation is a `true` of the researcher's own, and an evidence package
/// is judged as it came: neither is read as what it nearly says.
#[test]
fn a_confirmation_and_a_document_are_taken_as_they_came() {
    let run = |confirmed: Value| {
        json!({"body": {
            "artifact_id": 41, "sha256": "a".repeat(64), "function_index": "7",
            "memory_reads": [{"offset": "1024", "length": "16"}],
            "confirm_offline_execution": confirmed,
        }})
    };
    let sent = read("run_wasm_function", &run(json!(true))).unwrap();
    assert_eq!(
        sent["body"],
        json!({
            "artifact_id": "41", "sha256": "a".repeat(64), "function_index": 7,
            "memory_reads": [{"offset": 1024, "length": 16}],
            "confirm_offline_execution": true,
        })
    );
    for nearly in [json!("true"), json!(1)] {
        let refusal = refused("run_wasm_function", run(nearly));
        assert!(
            refusal.contains("body.confirm_offline_execution must be true."),
            "{refusal}"
        );
    }
    let package = json!({"body": {"format": "reb-evidence-package", "protocol_version": "1"}});
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let schema = input_schema(&spec, &ops["validate_evidence_package"].2).unwrap();
    assert_eq!(accepted(&schema, &package), package);
}

/// A number JSON readers round is not taken for an ID: the call would read
/// another record than the one meant.
#[test]
fn an_id_never_passes_through_a_float() {
    let text = json!({"after": "18446744073709551615"});
    assert_eq!(read("get_events", &text).unwrap(), text);
    let refusal = refused("get_events", json!({"after": 9_007_199_254_740_993_u64}));
    assert!(refusal.contains("after must be sent as text"), "{refusal}");
    for lossy in [
        json!("010"),
        json!("1e3"),
        json!(1.5),
        json!(-1),
        json!("-1"),
    ] {
        let refusal = refused("get_requests", json!({"offset": lossy}));
        assert!(refusal.contains("offset must be an integer"), "{refusal}");
    }
}

#[test]
fn a_refusal_names_the_argument_and_what_it_accepts() {
    for (name, arguments, says) in [
        (
            "get_requests",
            json!({"order": "sideways"}),
            &["order must be one of asc, desc."][..],
        ),
        (
            "get_request_headers",
            json!({"request_id": "1"}),
            &[
                "Missing parameter: session_id, a whole number of 1 or more as text, such as \"12\".",
            ],
        ),
        (
            "get_events",
            json!({"sesion_id": "1"}),
            &["Unknown argument: sesion_id. Did you mean session_id?"],
        ),
        (
            "get_events",
            json!({"zzz": "1"}),
            &["Unknown argument: zzz.", "The arguments are: ", "before"],
        ),
        (
            "get_request_headers",
            json!({"body": {}}),
            &["This tool takes its arguments directly, without a body."],
        ),
        (
            "wait_for_events",
            json!({"timeout_ms": "soon"}),
            &["timeout_ms must be an integer of"],
        ),
    ] {
        let refusal = refused(name, arguments.clone());
        for says in says {
            assert!(refusal.contains(says), "{name} {arguments}: {refusal}");
        }
    }
}

/// Every operation with a JSON body takes it under `body`. The fields sent
/// beside each other get that said, not a list of unknown names.
#[test]
fn a_flat_body_is_told_to_nest() {
    let flat = json!({"artifact_id": "14", "function": 3});
    let refusal = refused("run_wasm_function", flat);
    assert!(
        refusal.contains("This tool takes its fields under body: {\"body\": {...}}."),
        "{refusal}"
    );
    assert!(
        refusal.contains("Unknown argument: function. Did you mean function_index?"),
        "{refusal}"
    );
    let refusal = refused(
        "native_console_action",
        json!({"body": {"action": "stopp"}}),
    );
    assert!(
        refusal.contains("a JSON object whose action is one of ")
            && refusal.contains("connect_live"),
        "{refusal}"
    );
}

/// What a caller sent can be captured data, so a refusal never repeats it.
#[test]
fn a_refusal_repeats_no_value() {
    let secret = "s3cr3t-value";
    for (name, arguments) in [
        ("get_events", json!({"limit": secret, "after": secret})),
        ("get_requests", json!({"order": secret, "failed": secret})),
        ("get_events", json!({"s3cr3t-value and more": 1})),
        (
            "run_wasm_function",
            json!({"body": {"artifact_id": secret}}),
        ),
        ("run_wasm_function", json!({"body": secret})),
        (
            "native_console_action",
            json!({"body": {"action": secret, "source": secret}}),
        ),
        (
            "native_console_action",
            json!({"body": {"action": "evaluate", "source": {"a": secret}}}),
        ),
    ] {
        let refusal = refused(name, arguments.clone());
        assert!(!refusal.contains(secret), "{name} {arguments}: {refusal}");
    }
}

#[test]
fn the_nearest_name_is_offered_only_when_one_is_near() {
    let names = ["session_id", "process_id", "limit", "type", "before"];
    let near = |wrong| nearest(wrong, &names);
    assert_eq!(near("sessionId"), Some("session_id"));
    assert_eq!(near("session"), Some("session_id"));
    assert_eq!(near("types"), Some("type"));
    assert_eq!(near("lmit"), Some("limit"));
    assert_eq!(near("offset"), None);
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let unknown = unknown_tool(&ops, "list_artifacts");
    assert!(unknown.contains("Did you mean get_artifacts?"), "{unknown}");
}

/// A parameter of one name has one type in every tool that takes it, so an
/// agent does not have to learn it again: counts and offsets are integers,
/// 64-bit IDs text.
#[test]
fn one_parameter_has_one_type() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let mut types = BTreeMap::<String, BTreeMap<String, Vec<String>>>::new();
    for (tool, (_, _, definition)) in &ops {
        let schema = input_schema(&spec, definition).unwrap();
        for (name, parameter) in schema["properties"].as_object().unwrap() {
            if name != "body" {
                types
                    .entry(name.clone())
                    .or_default()
                    .entry(kinds(parameter).first().unwrap_or(&"none").to_string())
                    .or_default()
                    .push(tool.clone());
            }
        }
    }
    for (name, types) in &types {
        // Two names mean another thing in one place: the function index after
        // which annotations go on, and the first row of a flow graph page.
        if !["after", "cursor"].contains(&name.as_str()) {
            assert_eq!(types.len(), 1, "{name}: {types:?}");
        }
    }
    for name in [
        "limit",
        "offset",
        "process_id",
        "root_process_id",
        "function",
    ] {
        assert!(types[name].contains_key("integer"), "{name}");
    }
    for name in ["artifact_id", "session_id", "request_id", "after", "before"] {
        assert!(types[name].contains_key("string"), "{name}");
    }
}

/// The listed schema leaves facts out. It never adds a rule of its own, so a
/// client that checks a call against it refuses nothing the server takes.
#[test]
fn a_listed_schema_is_never_stricter_than_the_checked_one() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    for (name, (_, _, definition)) in &ops {
        let checked = input_schema(&spec, definition).unwrap();
        let listed = listed_schema(&spec, definition).unwrap();
        looser(name, &listed, &checked);
        let named = |schema: &Value| {
            let mut names = schema["properties"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>();
            // No answer gives a model an ETag to send back.
            names.retain(|name| name != "If-None-Match");
            names
        };
        assert_eq!(named(&listed), named(&checked), "{name}");
    }
}

fn looser(place: &str, listed: &Value, checked: &Value) {
    for (keyword, value) in listed.as_object().unwrap() {
        let place = format!("{place}.{keyword}");
        let base = &checked[keyword];
        match (keyword.as_str(), value) {
            ("description", _) => {}
            ("properties", Value::Object(fields)) => {
                for (field, schema) in fields {
                    looser(&format!("{place}.{field}"), schema, &base[field]);
                }
            }
            ("oneOf" | "anyOf" | "allOf" | "prefixItems", Value::Array(forms)) => {
                assert_eq!(forms.len(), base.as_array().unwrap().len(), "{place}");
                for (form, base) in forms.iter().zip(base.as_array().unwrap()) {
                    looser(&place, form, base);
                }
            }
            ("items", Value::Object(_)) => looser(&place, value, base),
            _ => assert_eq!(value, base, "{place}"),
        }
    }
}
