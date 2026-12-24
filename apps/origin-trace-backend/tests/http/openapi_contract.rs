//! The OpenAPI document against the code: removed limits, references,
//! native-only operations, and execution metadata for every operation,
//! action and dispatch arm.
use crate::support::{assert_schema, specification};
use serde_json::{Value, json};
use std::path::Path;

/// Content sessions have no budget or media choice, so capture_options names
/// none, and start_live_session takes none.
#[test]
fn removed_content_limits_are_absent_from_the_schema() {
    let spec = specification();
    let schemas = &spec["components"]["schemas"];
    let options = &schemas["SessionContext"]["properties"]["capture_options"];
    assert!(options["properties"].get("content_limits").is_none());
    for field in [
        "request_content_budget_mib",
        "response_body_budget_mib",
        "response_media",
    ] {
        assert!(
            schemas["LiveSessionStart"]["properties"]
                .get(field)
                .is_none(),
            "{field}"
        );
    }
}

#[test]
fn openapi_references_and_native_only_operations_are_consistent() {
    use std::collections::BTreeSet;
    fn references(spec: &Value, value: &Value) {
        match value {
            Value::Object(object) => {
                if let Some(reference) = object.get("$ref").and_then(Value::as_str) {
                    assert!(
                        reference.starts_with("#/"),
                        "Nonlocal reference: {reference}"
                    );
                    assert!(
                        spec.pointer(&reference[1..]).is_some(),
                        "Unresolved reference: {reference}"
                    );
                }
                for value in object.values() {
                    references(spec, value);
                }
            }
            Value::Array(values) => {
                for value in values {
                    references(spec, value);
                }
            }
            _ => (),
        }
    }
    let spec = specification();
    assert_eq!(spec["openapi"], "3.1.0");
    assert_eq!(spec["security"], json!([]));
    references(&spec, &spec);
    let mut ids = BTreeSet::new();
    for item in spec["paths"].as_object().unwrap().values() {
        for operation in item.as_object().unwrap().values() {
            let id = operation["operationId"].as_str().unwrap();
            assert!(ids.insert(id), "Duplicate operation ID: {id}");
        }
    }
    assert_eq!(ids.len(), 101, "Review route coverage when the API changes");
    assert!(ids.contains("get_wasm_run_memory"));
    assert!(ids.contains("export_requests_har"));
    assert!(ids.contains("get_backend_map"));
    for id in [
        "get_websocket",
        "get_websocket_messages",
        "get_websocket_message",
        "get_websocket_message_content",
        "list_recording_streams",
        "get_recording_functions",
        "get_recording_steps",
        "get_recording_site_executions",
        "get_recording_dispatchers",
        "locate_recording_event",
        "get_recording_function_source",
        "get_recording_values",
    ] {
        assert!(ids.contains(id), "{id}");
    }
    assert!(
        ids.contains("get_browser_tabs")
            && ids.contains("get_browser_snapshot")
            && ids.contains("get_browser_screenshot")
            && ids.contains("browser_action")
    );
    assert!(ids.contains("get_wasm_pseudocode"));
    assert!(ids.contains("search_wasm_inspection"));
    assert!(ids.contains("get_wasm_pseudocode"));
    assert!(ids.contains("get_request_headers"));
    assert!(ids.contains("get_request_cookies") && ids.contains("get_cookie_provenance"));
    assert!(ids.contains("get_xrefs"));
    assert!(ids.contains("get_wasm_value_flow"));
    assert!(ids.contains("get_flow_graph") && ids.contains("get_flow_graph_paths"));
    assert!(ids.contains("post_graph_layout"));
    assert!(
        ids.contains("get_js_invocation_sites")
            && ids.contains("resolve_js_invocation_site")
            && ids.contains("js_invocation_site_action")
    );
    assert!(ids.contains("get_vm_state") && ids.contains("vm_state_action"));
    assert!(ids.contains("vm_pack_apply") && ids.contains("vm_pack_compare"));
    assert!(!ids.contains("debugger_action"));
    assert!(
        !spec["paths"]
            .as_object()
            .unwrap()
            .keys()
            .any(|path| path.starts_with("/api/debugger"))
    );
    // A source-backed fixture for the manifest lookup deadline in evidence.rs.
    // The HTTP suite does not deliberately stall artifact I/O for five seconds.
    let deadline_schema = &spec["paths"]["/api/artifacts/{artifact_id}/content"]["get"]["responses"]
        ["408"]["content"]["application/json"]["schema"];
    assert_eq!(deadline_schema["$ref"], "#/components/schemas/Error");
    let message = "Artifact manifest read exceeded its deadline";
    assert_schema(
        &spec,
        deadline_schema,
        &json!({"error":message,"code":"unspecified","details":{}}),
        message,
    );
}

#[test]
fn execution_metadata_covers_operations_actions_and_dispatch_without_safe_defaults() {
    use std::collections::BTreeSet;
    let spec = specification();
    assert_eq!(
        spec["x-reb-execution-policy"],
        json!({
            "version":1,"advisory":true,"automatic_retry":"never","idempotence":"unproven"
        })
    );
    let schema = &spec["components"]["schemas"]["RebExecutionMetadata"];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let check = |entry: &Value, label: &str| {
        assert_schema(&spec, schema, entry, label);
        let mut prerequisites = BTreeSet::new();
        for prerequisite in entry["prerequisites"].as_array().unwrap() {
            assert!(
                prerequisites.insert(prerequisite["id"].as_str().unwrap()),
                "Duplicate prerequisite: {label}"
            );
        }
        for source in entry["sources"].as_array().unwrap() {
            let path = source["path"].as_str().unwrap();
            assert!(path.starts_with("apps/origin-trace-backend/src/"));
            let contents = std::fs::read_to_string(root.join(path)).unwrap();
            let symbol = source["symbol"]
                .as_str()
                .unwrap()
                .rsplit("::")
                .next()
                .unwrap();
            assert!(
                contents.contains(&format!("fn {symbol}(")),
                "Missing source symbol: {path}::{symbol}"
            );
        }
    };
    let mut operation_count = 0;
    for item in spec["paths"].as_object().unwrap().values() {
        for operation in item.as_object().unwrap().values() {
            let label = operation["operationId"].as_str().unwrap();
            check(&operation["x-reb-execution"], label);
            assert_eq!(
                operation["x-reb-execution-schema"]["$ref"],
                "#/components/schemas/RebExecutionMetadata"
            );
            assert!(
                operation["x-reb-execution"]["prerequisites"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["id"] == "local-request")
            );
            operation_count += 1;
        }
    }
    assert_eq!(operation_count, 101);
    let schemas = &spec["components"]["schemas"];
    let mut action_count = 0;
    for name in [
        "CaptureAction",
        "DecoderAction",
        "CollectionAction",
        "AnalystAction",
        "NativeConsoleAction",
        "OwnedVmDebuggerAction",
        "SessionAction",
        "JsInvocationSiteAction",
        "LiveWasmAction",
        "BrowserAction",
        "WasmAnnotationAction",
        "VmStateAction",
    ] {
        let variants = schemas[name]["oneOf"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| vec![schemas[name].clone()]);
        let mut names = BTreeSet::new();
        for variant in variants {
            let action = variant["properties"]["action"]["const"].as_str().unwrap();
            assert!(
                names.insert(action.to_owned()),
                "Duplicate action: {name}/{action}"
            );
            let entry = &variant["x-reb-execution"];
            check(entry, action);
            assert_eq!(entry["kind"], "action");
            let mut fields = entry["confirmations"]
                .as_array()
                .unwrap()
                .iter()
                .map(|confirmation| {
                    let field = confirmation["field"].as_str().unwrap();
                    assert!(
                        variant["properties"].get(field).is_some(),
                        "Unknown confirmation: {action}/{field}"
                    );
                    jsonschema::validator_for(&confirmation["when"]).unwrap();
                    field
                })
                .collect::<BTreeSet<_>>();
            // A confirmation that stored state decides is listed once, apart
            // from the request predicates.
            for confirmation in entry["state_dependent_confirmations"]
                .as_array()
                .into_iter()
                .flatten()
            {
                let field = confirmation["field"].as_str().unwrap();
                assert!(
                    variant["properties"].get(field).is_some(),
                    "Unknown confirmation: {action}/{field}"
                );
                assert!(fields.insert(field), "Listed twice: {action}/{field}");
            }
            let expected = variant["properties"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .filter(|field| field.contains("confirm"))
                .collect::<BTreeSet<_>>();
            assert_eq!(fields, expected, "Confirmation coverage: {action}");
            action_count += 1;
        }
    }
    // Only retained native and offline actions are advertised after CDP removal.
    // reset_wasm_sample_budgets is the extra SessionAction. The four
    // LiveWasmAction variants are read_memory, write_memory, call_export,
    // and call_function. set_wasm_function_name is the narrow AnalystAction
    // write of one researcher Wasm name. interrupt is the NativeConsoleAction
    // that stops a running command, and add_document_start and
    // remove_document_start change an armed set without replacing it. The
    // fourteen BrowserAction variants are click, hover, type, press, scroll,
    // navigate, new_tab, back, forward, reload, switch_tab, close_tab,
    // answer_dialog and wait. The two WasmAnnotationAction variants are set_wasm_annotations and
    // carry_wasm_annotations. VmStateAction has start and stop.
    assert_eq!(action_count, 62);
    // Source checks intentionally follow the dispatch syntax. If it changes,
    // audit the new handler before updating this narrow test helper.
    fn arms<'a>(source: &'a str, start: &str, end: &str, indent: usize) -> BTreeSet<&'a str> {
        let body = source
            .split_once(start)
            .unwrap()
            .1
            .split_once(end)
            .unwrap()
            .0;
        let prefix = " ".repeat(indent);
        body.lines()
            .filter_map(|line| line.strip_prefix(&prefix))
            .filter(|line| line.starts_with('"') || line.starts_with("| \""))
            .flat_map(|line| {
                line.split("=>")
                    .next()
                    .unwrap()
                    .split('"')
                    .skip(1)
                    .step_by(2)
            })
            .collect()
    }
    let action_names = |name: &str| {
        schemas[name]["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .map(|variant| variant["properties"]["action"]["const"].as_str().unwrap())
            .collect::<BTreeSet<_>>()
    };
    for (name, source, start, end, indent) in [
        (
            "DecoderAction",
            include_str!("../../src/decoder.rs"),
            "        match action {",
            "        if !worker::executable",
            12,
        ),
        (
            "AnalystAction",
            include_str!("../../src/app.rs"),
            "async fn analyst_action(",
            "    async fn post(",
            12,
        ),
        (
            "WasmAnnotationAction",
            include_str!("../../src/wasm_annotations/actions.rs"),
            "pub fn action(",
            "Wasm annotation action is invalid",
            8,
        ),
    ] {
        assert_eq!(
            action_names(name),
            arms(source, start, end, indent),
            "Dispatch coverage: {name}"
        );
    }
    for (name, source, pattern) in [
        (
            "NativeConsoleAction",
            include_str!("../../src/native_console.rs"),
            // interrupt is answered before the action lock, from the request.
            r#"(?:action|request\["action"\])\s*(?:==|!=)\s*"([a-z_]+)""#,
        ),
        (
            "CaptureAction",
            include_str!("../../src/app.rs"),
            r#""action":"([a-z_]+)""#,
        ),
        (
            "SessionAction",
            include_str!("../../src/live_browser.rs"),
            r#"Some\("([a-z_]+)"\) =>"#,
        ),
        (
            "JsInvocationSiteAction",
            include_str!("../../src/app.rs")
                .split_once("async fn invocation_site_action")
                .unwrap()
                .1
                .split_once("async fn find_artifact")
                .unwrap()
                .0,
            r#"Some\("([a-z_]+)"\) =>"#,
        ),
    ] {
        let pattern = regex::Regex::new(pattern).unwrap();
        let names = pattern
            .captures_iter(source)
            .map(|capture| capture.get(1).unwrap().as_str())
            .collect::<BTreeSet<_>>();
        assert_eq!(action_names(name), names, "Dispatch coverage: {name}");
    }
    // browser_page::parse_action dispatches on one arm per line at its
    // first indent; the inner matches of wait sit deeper.
    let browser = include_str!("../../src/browser_page/actions.rs")
        .split_once("pub fn parse_action(")
        .unwrap()
        .1
        .split_once("\n}\n")
        .unwrap()
        .0
        .lines()
        .filter_map(|line| line.strip_prefix("        Some("))
        .flat_map(|line| {
            line.split("=>")
                .next()
                .unwrap()
                .split('"')
                .skip(1)
                .step_by(2)
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(
        action_names("BrowserAction"),
        browser,
        "Dispatch coverage: BrowserAction"
    );
    let workspace = include_str!("../../src/workspace.rs")
        .split_once("let expected_action = match kind {")
        .unwrap()
        .1
        .split_once("        };")
        .unwrap()
        .0;
    assert_eq!(
        workspace
            .lines()
            .filter_map(|line| line.split('"').nth(1))
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            schemas["CollectionAction"]["properties"]["action"]["const"]
                .as_str()
                .unwrap(),
            "replace_local_analyst_workspace"
        ])
    );
}

#[test]
fn execution_metadata_keeps_destructive_conditional_and_unproven_effects_visible() {
    let spec = specification();
    let action = |schema: &str, name: &str| {
        spec["components"]["schemas"][schema]["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["properties"]["action"]["const"] == name)
            .unwrap()["x-reb-execution"]
            .clone()
    };
    let effect = |entry: &Value, name: &str| {
        entry["effects"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|v| v == name)
            || entry["state_dependent_effects"]
                .as_array()
                .unwrap()
                .iter()
                .any(|condition| {
                    condition["effects"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|v| v == name)
                })
    };
    assert!(effect(&action("CaptureAction", "clear"), "data-discard"));
    assert_eq!(
        action("CaptureAction", "clear")["confirmations"][0]["field"],
        "confirm"
    );
    let vm = &spec["paths"]["/api/analysis/vm"]["get"]["x-reb-execution"];
    assert!(effect(vm, "filesystem-write"));
    assert!(!vm["state_dependent_effects"].as_array().unwrap().is_empty());
    let native_state = &spec["paths"]["/api/native-console"]["get"]["x-reb-execution"];
    for kind in ["process-stop", "filesystem-write", "data-discard"] {
        assert!(effect(native_state, kind));
    }
    assert!(
        action("NativeConsoleAction", "evaluate")["confirmations"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        !action("NativeConsoleAction", "runtime")["uncertainties"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    for name in [
        "/api/events",
        "/api/artifacts",
        "/api/api-collection",
        "/api/local-analyst",
    ] {
        assert!(!effect(
            &spec["paths"][name]["get"]["x-reb-execution"],
            "browser-control"
        ));
    }
    let confirmation = action("DecoderAction", "jwt_create")["confirmations"][0].clone();
    let predicate = jsonschema::validator_for(&confirmation["when"]).unwrap();
    assert!(predicate.is_valid(&json!({"algorithm":"none"})));
    assert!(!predicate.is_valid(&json!({"algorithm":"HS256"})));
    assert!(!predicate.is_valid(&json!({})));
    // Only the stored record says whether the named artifact is sensitive. A
    // request predicate would ask for the confirmation on every run that
    // names one, so it is a state-dependent confirmation the host asks for.
    let run = action("AnalystAction", "run_local_analyst_script");
    assert_eq!(
        run["confirmations"],
        json!([{"field":"confirmed","value":true,"when":{}}])
    );
    assert_eq!(
        run["state_dependent_confirmations"][0]["field"],
        "confirmed_sensitive"
    );
    // Empty records or invented-safe effects are not valid metadata.
    let schema =
        jsonschema::validator_for(&spec["components"]["schemas"]["RebExecutionMetadata"]).unwrap();
    assert!(!schema.is_valid(&json!({})));
    let mut altered = action("CaptureAction", "clear");
    altered["effects"] = json!(["read-only"]);
    assert!(!schema.is_valid(&altered));
}
