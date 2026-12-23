//! The tools projected from protocol/openapi.json, checked against the
//! live loopback API, and the MCP admission the session context reports.
use crate::support::{Mcp, Server, operation, response_schema, specification, tool_text};
use serde_json::{Value, json};
use std::{process::Command, time::Duration};

fn required_parameters(definition: &Value) -> Vec<String> {
    definition["parameters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|parameter| parameter["required"] == true)
        .map(|parameter| parameter["name"].as_str().unwrap().to_owned())
        .collect()
}

fn is_binary(definition: &Value) -> bool {
    definition["responses"]["200"]["content"]
        .get("application/octet-stream")
        .is_some()
}

#[tokio::test]
async fn openapi_mcp_matches_the_live_loopback_api() {
    let spec = specification();
    assert_eq!(spec["x-reb-mcp"]["transport"], "stdio");
    assert_eq!(spec["x-reb-mcp"]["default_tools"], "read_only_eligible");
    assert_eq!(spec["x-reb-mcp"]["binary_inline"], false);
    assert_eq!(spec["x-reb-mcp"]["oversized_json"], "structural_summary");
    assert_eq!(spec["x-reb-mcp"]["summary_string_chars"], 160);
    assert_eq!(spec["x-reb-mcp"]["batching"], false);
    assert_eq!(spec["x-reb-mcp"]["message_limit_bytes"], 33_554_432);
    assert_eq!(
        spec["x-reb-mcp"]["protocols"],
        json!(["2024-11-05", "2025-03-26", "2025-06-18"])
    );
    let server = Server::start();
    let discovery: Value = serde_json::from_slice(
        &Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args(["list", "--json"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let eligible = discovery["operations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|operation| operation["read_only_eligible"] == true)
        .map(|operation| operation["operation_id"].as_str().unwrap().to_owned())
        // Content reads are read-only but list only with --allow-content.
        .filter(|id| {
            !spec["x-reb-mcp"]["content_reads"]["operations"]
                .as_array()
                .unwrap()
                .contains(&json!(id))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        spec["x-reb-mcp"]["content_reads"]["operations"],
        json!([
            "get_artifact_text",
            "search_artifact_text",
            "search_wasm_inspection",
            "run_wasm_function",
            "get_wasm_runs",
            "get_wasm_run_memory",
            "export_requests_har",
            "get_browser_screenshot",
            "get_recording_function_source",
            "get_websocket_message",
            "get_recording_values",
            "get_vm_states",
            "get_vm_machine",
            "get_vm_program",
            "get_vm_steps",
            "get_vm_state",
            "get_vm_value",
            "trace_vm_value",
            "get_vm_pictures",
            "vm_state_action"
        ])
    );
    let mut mcp = Mcp::start(&server.url, false);
    let listed = mcp.request("tools/list", json!({}));
    let names = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(names, eligible);
    assert!(!names.iter().any(|name| name == "debugger_action"));
    assert!(!names.iter().any(|name| name == "native_console_action"));
    // The saved invocation sites are readable. Resolving runs the analysis
    // worker and changing the set changes the app's next capture, so both
    // stay hidden until --allow-effects.
    assert!(names.iter().any(|name| name == "get_js_invocation_sites"));
    assert!(!names
        .iter()
        .any(|name| name == "resolve_js_invocation_site" || name == "js_invocation_site_action"));

    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap();
    let mut checked = 0u32;
    for name in &names {
        let (method, path, definition) = operation(&spec, name);
        let required = required_parameters(definition);
        if is_binary(definition) {
            let mut arguments = serde_json::Map::new();
            for name in &required {
                let parameters = definition["parameters"].as_array().unwrap();
                let schema = &parameters
                    .iter()
                    .find(|p| p["name"] == name.as_str())
                    .unwrap()["schema"];
                let one = schema["enum"].get(0).cloned();
                arguments.insert(name.clone(), one.unwrap_or(json!("1")));
            }
            let response = mcp.request("tools/call", json!({"name": name, "arguments": arguments}));
            assert_eq!(response["result"]["isError"], true, "{name}");
            assert!(
                tool_text(&response).contains("does not inline binary responses"),
                "{name}: {}",
                tool_text(&response)
            );
            checked += 1;
            continue;
        }
        if !required.is_empty() || definition.get("requestBody").is_some() {
            let response = mcp.request("tools/call", json!({"name": name, "arguments": {}}));
            assert_eq!(response["result"]["isError"], true, "{name}");
            let text = tool_text(&response);
            assert!(
                text.contains("Missing parameter") || text.contains("requires a JSON object body"),
                "{name}: {text}"
            );
            checked += 1;
            continue;
        }
        assert_eq!(method, "get", "{name}");
        assert!(!path.contains('{'), "{name} has an unsubstituted path");
        // A waiting read takes its shortest wait here; only its own elapsed
        // time can differ between the two calls.
        let (arguments, query) = if name == "wait_for_events" {
            (json!({"timeout_ms": 1}), "?timeout_ms=1")
        } else {
            (json!({}), "")
        };
        let response = mcp.request("tools/call", json!({"name": name, "arguments": arguments}));
        assert_eq!(
            response["result"]["isError"],
            false,
            "{name}: {}",
            tool_text(&response)
        );
        let mut body: Value = serde_json::from_str(tool_text(&response)).unwrap();
        let mut direct: Value = client
            .get(format!(
                "{}{}{query}",
                server.url.trim_end_matches('/'),
                path
            ))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        if name == "get_session_context" {
            assert!(direct["allow_effects"].is_null());
            direct["allow_effects"] = json!(false);
            direct["effects_admission"] = json!("read_only_projection");
            assert!(
                direct.get("mcp_admission").is_none(),
                "only MCP adds its admission"
            );
            direct["mcp_admission"] = json!({
                "permission": null, "effects": false, "session_start": false,
                "content_reads": false, "content_omitted": true
            });
        }
        if name == "wait_for_events" {
            assert_eq!(body["wait"]["timed_out"], true);
            body["wait"]["waited_ms"] = direct["wait"]["waited_ms"].clone();
        }
        if body.is_object() && name != "wait_for_events" {
            assert_eq!(response["result"]["structuredContent"], body, "{name}");
        }
        // The projection's own member: which page this is and how to go on.
        let page = body
            .as_object_mut()
            .and_then(|fields| fields.remove("mcp_page"));
        // Without an artifact get_wasm_annotations lists the modules, whole.
        let paged = definition["x-reb-mcp-page"].is_object() && name != "get_wasm_annotations";
        assert_eq!(page.is_some(), paged, "{name}");
        assert!(page.is_none_or(|page| page["next"].is_null()), "{name}");
        assert_eq!(body, direct, "{name} MCP body differs from HTTP");
        let schema = response_schema(&spec, definition);
        let validator = jsonschema::validator_for(&schema)
            .unwrap_or_else(|error| panic!("{name} schema did not compile: {error}"));
        assert!(
            validator.is_valid(&body),
            "{name} does not match its OpenAPI response schema: {body}"
        );
        checked += 1;
    }
    assert!(checked >= 10, "checked only {checked} tools");

    let before = client
        .get(format!("{}/api/debugger", server.url.trim_end_matches('/')))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let rejected = mcp.request(
        "tools/call",
        json!({"name": "debugger_action", "arguments": {"body": {"action": "pause"}}}),
    );
    assert!(rejected.get("result").is_none(), "{rejected}");
    assert_eq!(rejected["error"]["code"], -32602);
    assert!(
        rejected["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Unknown OpenAPI operationId")
    );
    let after = client
        .get(format!("{}/api/debugger", server.url.trim_end_matches('/')))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(before, after, "rejected MCP action changed debugger state");

    let unknown = mcp.request("tools/call", json!({"name": "not_an_operation"}));
    assert!(unknown.get("result").is_none(), "{unknown}");
    assert_eq!(unknown["error"]["code"], -32602);
    assert!(
        unknown["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Unknown OpenAPI operationId")
    );

    let events = client
        .get(format!("{}/api/events", server.url.trim_end_matches('/')))
        .send()
        .await
        .unwrap();
    assert!(events.status().is_success());
    let etag = events
        .headers()
        .get("etag")
        .expect("events etag")
        .to_str()
        .unwrap()
        .to_owned();
    events.bytes().await.unwrap();
    let conditional = mcp.request(
        "tools/call",
        json!({"name": "get_events", "arguments": {"If-None-Match": etag}}),
    );
    assert_eq!(
        conditional["result"]["isError"],
        false,
        "{}",
        tool_text(&conditional)
    );
    assert_eq!(
        conditional["result"]["structuredContent"]["http_status"],
        304
    );
    assert_eq!(conditional["result"]["structuredContent"]["etag"], etag);
    let conditional_body: Value = serde_json::from_str(tool_text(&conditional)).unwrap();
    assert_eq!(conditional_body, conditional["result"]["structuredContent"]);

    let mut effects = Mcp::start(&server.url, true);
    let expanded = effects.request("tools/list", json!({}));
    let expanded_names = expanded["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(!expanded_names.contains(&"debugger_action"));
    assert!(!expanded_names.contains(&"get_debugger"));
    assert!(!expanded_names.contains(&"get_debugger_source"));
    assert!(expanded_names.contains(&"get_vm_analysis"));
    let health = effects.request("tools/call", json!({"name": "get_health"}));
    assert_eq!(health["result"]["isError"], false);
    assert_eq!(health["result"]["structuredContent"]["status"], "ok");
}

#[test]
fn session_context_reports_actual_mcp_admission_and_action_guidance() {
    let server = Server::start();
    for allow_effects in [false, true] {
        let mut mcp = Mcp::start(&server.url, allow_effects);
        let response = mcp.request("tools/call", json!({"name":"get_session_context"}));
        let context = &response["result"]["structuredContent"];
        assert_eq!(response["result"]["isError"], false);
        assert_eq!(context["allow_effects"], allow_effects);
        assert_eq!(context["endpoint"], server.url);
        assert_eq!(context["capture_mode"], "idle");
        assert_eq!(context["live_admission"], "idle");
        assert!(context["wasm_scripts"].as_array().unwrap().is_empty());
        assert!(
            context["wasm_artifacts"]["items"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let health = mcp.request("tools/call", json!({"name":"get_health"}));
        assert_eq!(
            context["instance_id"],
            health["result"]["structuredContent"]["instance_id"]
        );
        let spec = specification();
        let (_, _, definition) = operation(&spec, "get_session_context");
        assert!(
            jsonschema::validator_for(&response_schema(&spec, definition))
                .unwrap()
                .is_valid(context)
        );
        assert!(tool_text(&response).len() < 8192);
        if !allow_effects {
            continue;
        }
        {
            let (name, valid) = ("capture_action", "stop");
            let response = mcp.request("tools/call", json!({"name":name,"arguments":{"body":{}}}));
            assert_eq!(response["result"]["isError"], true);
            let error = &response["result"]["structuredContent"];
            assert_eq!(error["code"], "invalid_request");
            assert!(
                error["details"]["allowed_actions"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(valid))
            );
            assert_eq!(error["details"]["missing_fields"], json!(["action"]));
            let response = mcp.request(
                "tools/call",
                json!({"name":name,"arguments":{"body":{"action":valid}}}),
            );
            assert_eq!(response["result"]["isError"], true);
            let error: Value = serde_json::from_str(tool_text(&response)).unwrap();
            assert_eq!(error["code"], "idle_backend");
        }
    }
}
