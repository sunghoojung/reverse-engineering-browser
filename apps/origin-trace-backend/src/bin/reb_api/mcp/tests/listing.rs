//! The tool list, its descriptions and input schemas, and the projection
//! policy it requires.
use super::*;
use sha2::{Digest, Sha256};

/// The server compiles a schema when its tool is called and skips the check
/// against the meta-schema, so both are done here, for every schema.
fn assert_sound(name: &str, schema: &serde_json::Value) {
    jsonschema::validator_for(schema)
        .unwrap_or_else(|error| panic!("{name} schema is not valid: {error}"));
    super::super::schema_validator(schema)
        .unwrap_or_else(|error| panic!("{name} schema did not compile: {error}"));
}

#[test]
fn schemas_of_no_operation_are_sound_and_a_broken_one_sends_nothing() {
    let spec = specification().unwrap();
    let start = session_start_tool(&spec).unwrap();
    assert_sound(START_TOOL, &start["inputSchema"]);
    for name in ["RebExecutionMetadata", "ErrorDetails"] {
        let schema = client_schema(&spec, &spec["components"]["schemas"][name]).unwrap();
        assert_sound(name, &schema);
    }
    for broken in [
        json!({"type": "object", "properties": {"id": {"pattern": "("}}}),
        json!({"type": "object", "properties": {"id": {"type": "text"}}}),
        json!({"type": "object", "required": 1}),
        json!({"type": "object", "properties": {"id": {"$ref": "#/components/schemas/No"}}}),
    ] {
        assert!(refusal(&broken, &json!({"id": "1"})).is_err(), "{broken}");
    }
}

/// What a start answers, with the paths of the CLI and as a tool gives it.
#[cfg(unix)]
#[test]
fn the_answer_of_a_start_fits_its_contract() {
    use origin_trace_backend::session_launch::{StartOptions, Started};
    let spec = specification().unwrap();
    let contract = jsonschema::validator_for(&json!({
        "$ref": "#/components/schemas/LiveSessionStarted",
        "components": spec["components"],
    }))
    .unwrap();
    let started = Started {
        session_id: "7".to_owned(),
        session_dir: "/sessions/7".into(),
        endpoint: "http://127.0.0.1:9".to_owned(),
        endpoint_file: "/sessions/7/research-ui.endpoint".into(),
        instance_id: "a1".to_owned(),
        log_file: "/sessions/7.log".into(),
        canonical_endpoint: false,
        url_opened: None,
        url_error: None,
        page_state: None,
        capture_observed: None,
        js_invocation_sites_armed: None,
        js_dispatch_sites_left_out: Some(0),
        stores: json!({
            "names_and_comments": "/sessions/local-analyst-workspace-v1.json",
            "api_collection": "/sessions/api-collection-v1.json",
            "invocation_sites": "/sessions/agent-sessions/js-invocation-sites-v1.json",
            "browser_profile": "/sessions/agent-sessions/research-profiles/default",
            "not_used": ["/local-analyst-workspace-v1.json"],
        }),
        records: false,
        browser: None,
        launcher_ended: Default::default(),
    };
    let every = json!({
        "url": "http://127.0.0.1:1/", "duration_seconds": 60, "shields_lists": "default",
        "wasm_samples_per_function": 2, "wasm_samples_per_indirect_site": 3,
        "wasm_function_allow": [4], "wasm_function_deny": [5, 6],
        "wasm_module_allowlist": ["ab".repeat(32)], "guest_adapter": "/adapter.json",
        "js_dispatch_sites": "/dispatch.json", "js_invocation_sites": "/sites.json",
        "brave_binary": "/Brave", "confirm_sensitive_capture": true,
    });
    for given in [json!({"url": "http://127.0.0.1:1/"}), every] {
        let options = StartOptions::from_json(&given);
        for paths in [false, true] {
            let answer = started.document(&options, paths);
            let faults = contract
                .iter_errors(&answer)
                .map(|fault| format!("{}: {fault}", fault.instance_path))
                .collect::<Vec<_>>();
            assert!(faults.is_empty(), "{faults:?}");
        }
        // What was given is there, and all of it starts such a session again.
        let answered = started.document(&options, false)["options"].take();
        for (option, value) in given.as_object().unwrap() {
            assert_eq!(&answered[option], value, "{option}");
        }
        assert_eq!(StartOptions::from_json(&answered).effective(), answered);
    }
}

/// A refused tool names the flag and the levels that list it.
#[test]
fn a_refusal_names_the_level() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let refused = |allow_effects, name: &str| {
        let admission = Admission::flags(allow_effects, false, false);
        crate::mcp::admission::refusal(&spec, admission, name, &ops[name].2)
    };
    let effects = refused(false, "get_vm_analysis").unwrap();
    assert!(
        effects.contains("--permission ask, auto or full"),
        "{effects}"
    );
    assert_eq!(refused(true, "get_vm_analysis"), None);
    assert_eq!(refused(false, "get_events"), None);
    // A content read with effects is not listed at ask either.
    for allow_effects in [false, true] {
        let content = refused(allow_effects, "run_wasm_function").unwrap();
        assert!(content.contains("--permission full"), "{content}");
    }
}

#[test]
fn tools_follow_the_openapi_read_only_projection() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let listed = tools(&spec, &ops, false).unwrap();
    let names = listed
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect::<std::collections::BTreeSet<_>>();
    let eligible = ops
        .iter()
        .filter(|(_, operation)| read_only_eligible(&spec, &operation.2))
        .map(|(id, _)| id.clone())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(names, eligible);
    assert!(names.contains("get_health"));
    assert!(names.contains("get_analysis_catalog"));
    assert!(!names.contains("debugger_action"));
    assert!(!names.contains("get_vm_analysis"));
    let health = listed
        .iter()
        .find(|tool| tool["name"] == "get_health")
        .unwrap();
    assert_eq!(health["annotations"]["readOnlyHint"], true);
    assert_eq!(health["annotations"]["destructiveHint"], false);
    assert_eq!(health["annotations"]["openWorldHint"], false);
    assert_eq!(health["inputSchema"]["additionalProperties"], false);
    assert!(health["title"].as_str().unwrap().contains("health"));
    let all = tools(&spec, &ops, true).unwrap();
    assert_eq!(all.len(), ops.len());
    for tool in listed.iter().chain(all.iter()) {
        assert!(
            !schema_has_ref_or_extension(&tool["inputSchema"]),
            "{} input schema still has an OpenAPI $ref or extension",
            tool["name"]
        );
        assert_sound(tool["name"].as_str().unwrap(), &tool["inputSchema"]);
        if tool["annotations"]["readOnlyHint"] == true {
            assert_eq!(tool["annotations"]["destructiveHint"], false);
        }
    }
    assert!(!all.iter().any(|tool| tool["name"] == "debugger_action"
        || tool["name"] == "get_debugger"
        || tool["name"] == "get_debugger_source"));
    let capture = all
        .iter()
        .find(|tool| tool["name"] == "capture_action")
        .unwrap();
    assert_eq!(capture["annotations"]["destructiveHint"], true);
    let analysis = all
        .iter()
        .find(|tool| tool["name"] == "get_vm_analysis")
        .unwrap();
    assert_eq!(analysis["annotations"]["readOnlyHint"], false);
    assert_eq!(analysis["annotations"]["destructiveHint"], true);
    assert!(all.iter().any(|tool| {
        tool["name"] == "get_artifact_content"
            && tool["description"]
                .as_str()
                .unwrap()
                .contains("does not return this binary body")
    }));
}

#[test]
fn tool_descriptions_name_action_inputs_and_parameter_meaning() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let all = tools(&spec, &ops, true).unwrap();
    let find = |name: &str| all.iter().find(|tool| tool["name"] == name).unwrap();
    let text = |name: &str| find(name)["description"].as_str().unwrap().to_owned();
    let console = text("native_console_action");
    assert!(console.contains("start(document_start?, url)"), "{console}");
    assert!(
        console.contains("arm_document_start(confirm_document_start=true, scripts, session_id)"),
        "{console}"
    );
    assert!(
        console.contains("connect_live(binding_id, confirm_live=true, target_id)"),
        "{console}"
    );
    let capture = text("capture_action");
    assert!(capture.contains("stop()") && capture.contains("clear(confirm=true)"));
    assert!(text("get_events").starts_with("Read native events"));
    assert!(text("get_session_summary").contains("checks"));
    let after = find("get_events")["inputSchema"]["properties"]["after"]["description"]
        .as_str()
        .unwrap();
    assert!(after.starts_with("Byte cursor"), "{after}");
    for tool in &all {
        let description = tool["description"].as_str().unwrap();
        assert!(!description.contains("Existing local research UI operation"));
    }
    let read_only = tools(&spec, &ops, false).unwrap();
    for name in ["get_session_summary", "wait_for_events", "get_events"] {
        assert!(read_only.iter().any(|tool| tool["name"] == name), "{name}");
    }
}

#[test]
fn projection_requires_the_page_policy() {
    let mut spec = specification().unwrap();
    spec["x-reb-mcp"]["page"] = json!({"extension": "page"});
    let ops = operations(&spec).unwrap();
    let error = tools(&spec, &ops, false).unwrap_err();
    assert!(error.contains("Unsupported MCP page policy"), "{error}");
}

#[test]
fn projection_rejects_an_unknown_oversized_json_policy() {
    let mut spec = specification().unwrap();
    spec["x-reb-mcp"]["oversized_json"] = json!("truncate");
    let ops = operations(&spec).unwrap();
    let error = tools(&spec, &ops, false).unwrap_err();
    assert!(error.contains("Unsupported x-reb-mcp"), "{error}");
}

fn schema_has_ref_or_extension(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(fields) => {
            fields
                .keys()
                .any(|key| key == "$ref" || key.starts_with("x-"))
                || fields.values().any(schema_has_ref_or_extension)
        }
        serde_json::Value::Array(items) => items.iter().any(schema_has_ref_or_extension),
        _ => false,
    }
}

/// Page text and credential values are set by the projection, never by
/// the model: neither parameter appears in any tool's input schema.
#[test]
fn hidden_parameters_never_reach_input_schemas() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    assert_eq!(
        super::hidden_parameters(&spec, "get_browser_snapshot"),
        ["page_text"]
    );
    assert_eq!(
        super::hidden_parameters(&spec, "get_request_headers"),
        ["credential_values"]
    );
    assert!(super::hidden_parameters(&spec, "get_browser_tabs").is_empty());
    for tool in super::tools(&spec, &ops, true).unwrap() {
        let properties = tool["inputSchema"]["properties"].as_object().unwrap();
        for hidden in ["page_text", "credential_values"] {
            assert!(
                !properties.contains_key(hidden),
                "{} {hidden}",
                tool["name"]
            );
        }
    }
}

/// Every client reads the whole list before its first call, so what a level
/// lists stays small. The list was 306, 399 and 464 KB when every description
/// repeated the rules the workflow guide states.
#[test]
fn the_list_of_each_level_stays_small() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    for (level, budget) in [
        ("read-only", 95_000),
        ("ask", 165_000),
        ("auto", 165_000),
        ("full", 222_000),
    ] {
        let admission = Admission::for_level(&spec, level).unwrap();
        let tools = crate::mcp::listing::listed_tools(&spec, &ops, admission).unwrap();
        let bytes = serde_json::to_vec(&tools).unwrap().len();
        assert!(bytes <= budget, "{level} lists {bytes} bytes");
    }
}

/// A shorter text stands in for one the contract has. An entry of a tool or
/// an argument that was renamed would silently bring the long one back.
#[test]
fn every_shorter_text_replaces_one_the_contract_has() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let start = session_start_tool(&spec).unwrap();
    let list = &spec["x-reb-mcp"]["list"];
    for name in list["texts"].as_object().unwrap().keys() {
        assert!(name == START_TOOL || ops.contains_key(name), "{name}");
    }
    for (name, fields) in list["fields"].as_object().unwrap() {
        let schema = match ops.get(name) {
            Some((_, _, definition)) => {
                crate::mcp::schema::input_schema(&spec, definition).unwrap()
            }
            None => start["inputSchema"].clone(),
        };
        for field in fields.as_object().unwrap().keys() {
            assert!(schema["properties"][field].is_object(), "{name} {field}");
        }
    }
    for reference in list["documents"].as_object().unwrap().keys() {
        let pointer = reference.strip_prefix('#').unwrap();
        assert!(spec.pointer(pointer).is_some(), "{reference}");
    }
}

/// Nothing else tells that a long text has changed and its shorter one, which
/// is what an agent reads, has not. `written_for` holds the digest of the long text each short one was
/// written for, so a change of the one asks for a look at the other.
#[test]
fn every_shorter_text_was_read_against_the_long_one_as_it_is() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let list = &spec["x-reb-mcp"]["list"];
    let digest = |text: &serde_json::Value| {
        let text = text.as_str().unwrap_or("");
        json!(hex::encode(&Sha256::digest(text)[..6]))
    };
    let mut written_for = serde_json::Map::new();
    for name in list["texts"].as_object().unwrap().keys() {
        let long = match ops.get(name) {
            Some((_, _, definition)) => &definition["description"],
            None => &spec["x-reb-mcp"]["session_start"]["description"],
        };
        written_for.insert(name.clone(), digest(long));
    }
    for (name, fields) in list["fields"].as_object().unwrap() {
        let schema = match ops.get(name) {
            Some((_, _, definition)) => {
                crate::mcp::schema::input_schema(&spec, definition).unwrap()
            }
            None => spec["x-reb-mcp"]["session_start"]["input"].clone(),
        };
        for field in fields.as_object().unwrap().keys() {
            let long = &schema["properties"][field]["description"];
            written_for.insert(format!("{name}.{field}"), digest(long));
        }
    }
    let known = list["written_for"].as_object().unwrap();
    let changed: Vec<_> = written_for
        .iter()
        .filter(|(name, digest)| known.get(*name) != Some(digest))
        .map(|(name, digest)| format!("\"{name}\": {digest}"))
        .collect();
    assert!(
        changed.is_empty(),
        "These texts of protocol/openapi.json changed. Bring their shorter ones in x-reb-mcp.list \
         up to date, then put these in its written_for:\n{}",
        changed.join(",\n")
    );
    for name in known.keys() {
        assert!(written_for.contains_key(name), "{name} has no shorter text");
    }
}

/// A description that names a tool sends the agent to it, so every such name
/// is a tool: `list_artifacts` was not.
#[test]
fn descriptions_name_only_real_tools() {
    fn texts<'a>(value: &'a serde_json::Value, found: &mut Vec<&'a str>) {
        match value {
            serde_json::Value::String(text) => found.push(text),
            serde_json::Value::Array(items) => items.iter().for_each(|item| texts(item, found)),
            serde_json::Value::Object(fields) => {
                fields.values().for_each(|field| texts(field, found));
            }
            _ => {}
        }
    }
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    // Actions, Console commands and fields that read like tools.
    let others = ["list_inputs", "get_properties", "list_coverage"];
    let mut found = Vec::new();
    texts(&spec, &mut found);
    let mut named = 0;
    for text in found.into_iter().filter(|text| text.contains(' ')) {
        for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
            let like_a_tool = ["get_", "list_", "search_"]
                .iter()
                .any(|verb| word.strip_prefix(verb).is_some_and(|rest| !rest.is_empty()));
            if like_a_tool && !others.contains(&word) {
                assert!(ops.contains_key(word), "{word} is not a tool: {text}");
                named += 1;
            }
        }
    }
    assert!(named > 100, "{named}");
}
