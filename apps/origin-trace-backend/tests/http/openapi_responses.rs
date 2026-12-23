//! Live responses checked against their OpenAPI schemas, conditional reads,
//! action envelopes and stored failures.
use crate::support::{Server, assert_contract_response, assert_schema, specification};
use serde_json::{Value, json};

#[tokio::test]
async fn openapi_responses_match_live_local_http_and_conditional_reads() {
    let server = Server::start().await;
    for route in [
        "/api/health",
        "/api/decoder",
        "/api/api-collection",
        "/api/local-analyst",
        "/api/local-analyst/runner",
        "/api/native-console",
        "/api/live-wasm",
        "/api/events",
        "/api/requests",
        "/api/artifacts",
        "/api/analysis/vm",
        "/api/analysis/vm/opcodes",
    ] {
        let response = server.get(route).await;
        let etag = response.headers().get("etag").cloned();
        assert_contract_response(response, "get", route, 200).await;
        if let Some(etag) = etag {
            let response = server
                .client
                .get(format!("{}{route}", server.url))
                .header("if-none-match", etag)
                .send()
                .await
                .unwrap();
            assert_contract_response(response, "get", route, 304).await;
        }
    }
    for (path, route, status) in [
        ("/api/events?limit=oops", "/api/events", 400),
        ("/api/requests?sort=bytes", "/api/requests", 400),
        ("/api/requests?tab_id=0", "/api/requests", 400),
        ("/api/events?limit=1&limit=2", "/api/events", 400),
        ("/api/artifacts?limit=", "/api/artifacts", 400),
        (
            "/api/artifacts?limit=9223372036854775808",
            "/api/artifacts",
            400,
        ),
        ("/api/analysis/vm?request_id=oops", "/api/analysis/vm", 400),
        ("/api/analysis/vm?request_id=01", "/api/analysis/vm", 400),
        ("/api/deobfuscation", "/api/deobfuscation", 400),
        ("/api/source-facts", "/api/source-facts", 400),
        ("/api/origin-trace", "/api/origin-trace", 400),
        (
            "/api/request-signal-profile",
            "/api/request-signal-profile",
            400,
        ),
        ("/api/request-headers", "/api/request-headers", 400),
        (
            "/api/request-headers?session_id=1&request_id=0",
            "/api/request-headers",
            400,
        ),
        (
            "/api/request-headers?session_id=1&request_id=2&tab_id=3",
            "/api/request-headers",
            400,
        ),
        (
            "/api/request-headers?session_id=1&request_id=2",
            "/api/request-headers",
            200,
        ),
        ("/api/request-cookies", "/api/request-cookies", 400),
        (
            "/api/request-cookies?session_id=1&request_id=2&name=a",
            "/api/request-cookies",
            400,
        ),
        (
            "/api/request-cookies?session_id=1&request_id=2",
            "/api/request-cookies",
            200,
        ),
        (
            "/api/cookie-provenance?session_id=1",
            "/api/cookie-provenance",
            400,
        ),
        (
            "/api/cookie-provenance?session_id=0&name=sid",
            "/api/cookie-provenance",
            400,
        ),
        (
            "/api/cookie-provenance?session_id=1&name=sid",
            "/api/cookie-provenance",
            200,
        ),
        ("/api/wasm?artifact_id=missing", "/api/wasm", 400),
        ("/api/wasm?artifact_id=1&sections=exports", "/api/wasm", 400),
        ("/api/flow-graph", "/api/flow-graph", 400),
        ("/api/flow-graph?session_id=0", "/api/flow-graph", 400),
        (
            "/api/flow-graph?session_id=1&request_id=2",
            "/api/flow-graph",
            400,
        ),
        (
            "/api/flow-graph?session_id=1&limit=many",
            "/api/flow-graph",
            400,
        ),
        (
            "/api/flow-graph?session_id=1&cursor=1",
            "/api/flow-graph",
            400,
        ),
        ("/api/flow-graph?session_id=1", "/api/flow-graph", 200),
        (
            "/api/flow-graph?session_id=1&cursor=0&limit=2",
            "/api/flow-graph",
            200,
        ),
        (
            "/api/flow-graph?session_id=1&generation=gone",
            "/api/flow-graph",
            409,
        ),
        (
            "/api/flow-graph/paths?session_id=1",
            "/api/flow-graph/paths",
            400,
        ),
        (
            "/api/flow-graph/paths?session_id=1&node=0&digest=00",
            "/api/flow-graph/paths",
            400,
        ),
        (
            "/api/flow-graph/paths?session_id=1&request_id=2",
            "/api/flow-graph/paths",
            400,
        ),
        (
            "/api/flow-graph/paths?session_id=1&digest=AB",
            "/api/flow-graph/paths",
            400,
        ),
        (
            "/api/flow-graph/paths?session_id=1&node=0",
            "/api/flow-graph/paths",
            400,
        ),
        (
            "/api/flow-graph/paths?session_id=1&process_id=4&request_id=2",
            "/api/flow-graph/paths",
            200,
        ),
        (
            "/api/flow-graph/paths?session_id=1&digest=0000000000000000000000000000000000000000000000000000000000000000&limit=1",
            "/api/flow-graph/paths",
            200,
        ),
        (
            "/api/flow-graph/paths?session_id=1&generation=gone&process_id=4&request_id=2",
            "/api/flow-graph/paths",
            409,
        ),
        ("/api/request-stack?request_id=3", "/api/request-stack", 400),
        (
            "/api/request-stack?process_id=0&request_id=3",
            "/api/request-stack",
            400,
        ),
        (
            "/api/request-stack?process_id=4&request_id=3",
            "/api/request-stack",
            200,
        ),
        (
            "/api/request-stack?process_id=4&navigation_sequence=9",
            "/api/request-stack",
            200,
        ),
        (
            "/api/request-stack?process_id=4&request_id=3&navigation_sequence=9",
            "/api/request-stack",
            400,
        ),
        (
            "/api/request-stack?process_id=4&navigation_sequence=0",
            "/api/request-stack",
            400,
        ),
        (
            "/api/request-stack?process_id=4&observation_sequence=9",
            "/api/request-stack",
            200,
        ),
        (
            "/api/request-stack?process_id=4&request_id=3&observation_sequence=9",
            "/api/request-stack",
            400,
        ),
        ("/api/request-stack?process_id=4", "/api/request-stack", 400),
        ("/api/native-debugger", "/api/native-debugger", 200),
        (
            "/api/native-debugger?type=timer_observation&limit=300",
            "/api/native-debugger",
            200,
        ),
        (
            "/api/native-debugger?session_id=1&process_id=2&frame_id=9&before=0",
            "/api/native-debugger",
            200,
        ),
        (
            "/api/native-debugger?type=breakpoint",
            "/api/native-debugger",
            400,
        ),
        (
            "/api/native-debugger?session_id=1&process_id=2",
            "/api/native-debugger",
            400,
        ),
        (
            "/api/native-debugger?session_id=1&process_id=2&frame_id=0",
            "/api/native-debugger",
            400,
        ),
        (
            "/api/native-debugger?selector=%23login",
            "/api/native-debugger",
            400,
        ),
        ("/api/xrefs?kind=request&session_id=oops", "/api/xrefs", 400),
        ("/api/xrefs?kind=guess&session_id=1", "/api/xrefs", 400),
        (
            "/api/xrefs?kind=api&session_id=1&process_id=1&sequence_number=1&limit=1&offset=-1",
            "/api/xrefs",
            400,
        ),
        // A selection the store does not hold is a visible state, not an error.
        (
            "/api/xrefs?kind=api&session_id=1&process_id=1&sequence_number=999999",
            "/api/xrefs",
            200,
        ),
    ] {
        assert_contract_response(server.get(path).await, "get", route, status).await;
    }
    // A valid signed limit still clamps; malformed input must not become a 500.
    for route in ["/api/events", "/api/artifacts"] {
        assert_contract_response(
            server.get(&format!("{route}?limit=-1")).await,
            "get",
            route,
            200,
        )
        .await;
    }
    let denied = server
        .client
        .get(format!("{}/api/health", server.url))
        .header("Origin", "https://example.test")
        .send()
        .await
        .unwrap();
    assert_contract_response(denied, "get", "/api/health", 403).await;
    for path in ["/api/api-collection", "/api/local-analyst"] {
        let original: Value = server.get(path).await.json().await.unwrap();
        let (action, field) = if path.ends_with("api-collection") {
            ("replace_api_collection", "requests")
        } else {
            ("replace_local_analyst_workspace", "files")
        };
        let mut folders = original["folders"].as_array().unwrap().clone();
        let mut folder = json!({"id":2,"name":"Contract fixture","parent_id":1});
        if field == "requests" {
            folder["variables"] = json!([]);
        }
        folders.push(folder);
        let request = json!({"action":action,"expected_generation":original["generation"],
            "folders":folders,field:original[field]});
        let route = format!("{path}/actions");
        let response = server.action(&route, request.clone()).await;
        // The tag of a replacement is the one the next read answers to.
        let etag = response.headers()["etag"].clone();
        assert_contract_response(response, "post", &route, 200).await;
        let read = server
            .client
            .get(format!("{}{path}", server.url))
            .header("If-None-Match", etag)
            .send()
            .await
            .unwrap();
        assert_contract_response(read, "get", path, 304).await;
        assert_contract_response(server.action(&route, request).await, "post", &route, 409).await;
    }
}

#[tokio::test]
async fn openapi_action_envelopes_and_stored_failures_are_json_errors() {
    let server = Server::start().await;
    let spec = specification();
    for (route, operations) in spec["paths"].as_object().unwrap() {
        if operations.get("post").is_none() {
            continue;
        }
        for body in ["[]", "{"] {
            let response = server
                .client
                .post(format!("{}{route}", server.url))
                .header("content-type", "application/json")
                .body(body)
                .send()
                .await
                .unwrap();
            assert_contract_response(response, "post", route, 400).await;
        }
    }
    let mut analyst = json!({"action":"run_local_analyst_script","protocol_version":2,
        "run_id":1,"script_id":1,"library_generation":0,"source":"return 1;",
        "variables":{},"evidence":{"events":[],"artifacts":[],"trace_edges":[],
            "signal_profiles":[],"vm_analysis":null,"selected_artifact":null,"summary":{}},
        "confirmed":true,"confirmed_sensitive":false});
    assert_schema(
        &spec,
        &json!({"$ref":"#/components/schemas/AnalystAction"}),
        &analyst,
        "Boolean sensitive-capture confirmation",
    );
    let analyst_schema = json!({"$ref":"#/components/schemas/AnalystAction",
        "components":spec["components"]});
    let analyst_validator = jsonschema::validator_for(&analyst_schema).unwrap();
    for invalid in [Value::Null, json!("false"), json!(0), json!({})] {
        analyst["confirmed_sensitive"] = invalid;
        assert!(analyst_validator.validate(&analyst).is_err());
        assert_contract_response(
            server
                .action("/api/local-analyst/actions", analyst.clone())
                .await,
            "post",
            "/api/local-analyst/actions",
            400,
        )
        .await;
    }
    for (file, route) in [
        ("events.jsonl", "/api/events"),
        ("artifacts/manifest.jsonl", "/api/artifacts"),
    ] {
        server.file(file, b"not-json\n");
        assert_contract_response(server.get(route).await, "get", route, 200).await;
    }
    for (file, route) in [
        ("collection.json", "/api/api-collection"),
        ("analyst.json", "/api/local-analyst"),
    ] {
        server.file(file, b"not-json\n");
        assert_contract_response(server.get(route).await, "get", route, 500).await;
    }
    for (method, path, status) in [
        (reqwest::Method::GET, "/api/missing", 404),
        (reqwest::Method::PUT, "/api/health", 405),
    ] {
        let response = server
            .client
            .request(method, format!("{}{path}", server.url))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), status);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(response.headers()["x-content-type-options"], "nosniff");
        assert_schema(
            &spec,
            &json!({"$ref":"#/components/schemas/Error"}),
            &response.json::<Value>().await.unwrap(),
            path,
        );
    }
}
