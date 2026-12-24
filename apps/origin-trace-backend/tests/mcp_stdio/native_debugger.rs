//! The native debugger tools: effectful, refused without their flags,
//! and page values and names held back below `--allow-content`.
use crate::support::{Mcp, Server, tool_names, tool_text};
use serde_json::{Value, json};
use std::process::{Command, Stdio};

/// The pausing debugger through the projection. Every pausing action controls
/// the browser, so the action tool is hidden without `--allow-effects`, and
/// the read sends one command to the peer, so it is classified like
/// `get_live_wasm` rather than as a pure local read.
/// See protocol/native-debugger-pause-v1.md.
#[test]
fn the_native_debugger_tools_are_effectful_and_refuse_without_a_peer() {
    let server = Server::start();
    let mut read_only = Mcp::start(&server.url, false);
    let names = tool_names(&read_only.request("tools/list", json!({})));
    for hidden in ["native_debugger_action", "get_native_debugger"] {
        assert!(
            !names.iter().any(|name| name == hidden),
            "{hidden} is listed without --allow-effects"
        );
    }

    let mut effects = Mcp::start(&server.url, true);
    let listed = effects.request("tools/list", json!({}));
    let names = tool_names(&listed);
    assert!(names.iter().any(|name| name == "native_debugger_action"));
    assert!(names.iter().any(|name| name == "get_native_debugger"));

    let tool = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "native_debugger_action")
        .expect("the action tool is listed");
    let schema = serde_json::to_string(&tool["inputSchema"]).unwrap();
    for action in [
        "select_document",
        "release_document",
        "set_breakpoint",
        "remove_breakpoint",
        "pause_on_exceptions",
        "pause",
        "resume",
        "step_over",
        "step_into",
        "step_out",
        "release_lease",
        "evaluate_on_frame",
        "get_properties",
    ] {
        assert!(schema.contains(action), "the projection omits {action}");
    }
    // The DOMDebugger kinds are deliberately absent: an in-process
    // V8InspectorSession cannot dispatch that domain, so the contract has no
    // action a client could call and get a working breakpoint from.
    for absent in [
        "set_xhr_breakpoint",
        "set_event_listener_breakpoint",
        "set_dom_breakpoint",
        "set_csp_breakpoint",
    ] {
        assert!(
            !schema.contains(absent),
            "the projection still offers {absent}"
        );
    }

    let state = effects.request("tools/call", json!({"name": "get_native_debugger"}));
    let structured = &state["result"]["structuredContent"];
    assert_eq!(structured["availability"], "unsupported");
    assert_eq!(structured["reason"], "browser_debugger_unsupported");
    assert_eq!(structured["policy"], "approved");
    assert_eq!(structured["paused"], false);
    assert_eq!(structured["pause"], Value::Null);

    // Without a peer the command is refused and nothing is sent.
    let refused = effects.request(
        "tools/call",
        json!({"name": "native_debugger_action", "arguments": {"body": {
            "action": "select_document", "target_id": "22", "confirm_pause": true}}}),
    );
    assert!(
        tool_text(&refused).contains("no page paused, stepped or resumed"),
        "{refused}"
    );

    // An unconfirmed selection never reaches the socket layer at all, and the
    // refusal names every action this contract defines.
    let unconfirmed = effects.request(
        "tools/call",
        json!({"name": "native_debugger_action", "arguments": {"body": {
            "action": "select_document", "target_id": "22"}}}),
    );
    let refusal = &unconfirmed["result"]["structuredContent"];
    assert_eq!(unconfirmed["result"]["isError"], true, "{unconfirmed}");
    assert_eq!(
        refusal["details"]["missing_fields"],
        json!(["confirm_pause"])
    );
    assert!(
        refusal["error"]
            .as_str()
            .unwrap_or_default()
            .contains("No request was sent")
    );
    let allowed: Vec<&str> = refusal["details"]["allowed_actions"]
        .as_array()
        .expect("the refusal lists the actions")
        .iter()
        .map(|action| action.as_str().unwrap())
        .collect();
    assert_eq!(
        allowed,
        [
            "evaluate_on_frame",
            "get_properties",
            "pause",
            "pause_on_exceptions",
            "release_document",
            "release_lease",
            "remove_breakpoint",
            "resume",
            "select_document",
            "set_breakpoint",
            "step_into",
            "step_out",
            "step_over",
        ],
        "the refusal names every action the contract defines"
    );
}

/// True when any string anywhere in `value` is exactly `needle`.
fn contains_string(value: &Value, needle: &str) -> bool {
    match value {
        Value::String(text) => text == needle,
        Value::Array(items) => items.iter().any(|item| contains_string(item, needle)),
        Value::Object(fields) => fields.values().any(|field| contains_string(field, needle)),
        _ => false,
    }
}

/// Values read out of a paused page are captured content, and so are the
/// page-derived names they are keyed by: a property name carries a secret as
/// well as its value. Below --allow-content both are omitted, and at full
/// access both come back. See x-reb-mcp.paused_values.
#[test]
fn paused_page_values_and_their_names_need_allow_content() {
    use origin_trace_backend::native_debugger_pause::{
        Engine, FIXTURE_SCRIPT_ID, FIXTURE_SCRIPT_URL, FIXTURE_TARGET, Peer,
    };
    let peer = Peer::spawn(Engine::new()).unwrap();
    let server = Server::start_with_debugger(peer.socket());
    let target = FIXTURE_TARGET.to_string();

    // Arm and pause through the peer, the way a researcher would.
    peer.with_engine(|engine| {
        assert_eq!(
            engine.command_by_action(
                FIXTURE_TARGET,
                0,
                &json!({"action": "select_document", "confirm_pause": true}),
            ),
            "ok"
        );
        // One whose condition fails where it runs, named by the script's URL.
        assert_eq!(
            engine.command_by_action(
                FIXTURE_TARGET,
                0,
                &json!({"action": "set_breakpoint", "url": FIXTURE_SCRIPT_URL, "line": 7,
                    "column": 4, "condition": "missing === 2", "confirm_pause": true}),
            ),
            "ok"
        );
        assert_eq!(
            engine.command_by_action(
                FIXTURE_TARGET,
                0,
                &json!({"action": "set_breakpoint", "script_id": FIXTURE_SCRIPT_ID, "line": 7,
                    "column": 4, "condition": "item === 2", "confirm_pause": true}),
            ),
            "ok"
        );
        engine.run();
    });
    assert!(peer.with_engine(|engine| engine.is_paused()));

    // The third case is the raw-flag path: --allow-effects on its own does
    // not carry --allow-content, so it must withhold the same content.
    for (level, flags, content) in [
        ("auto", vec!["--permission", "auto"], false),
        ("full", vec!["--permission", "full"], true),
        ("effects-only", vec!["--allow-effects"], false),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_reb-api"));
        command
            .args(["mcp", "--base-url", &server.url, "--timeout", "15"])
            .args(&flags)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut mcp = Mcp::from_command(&mut command);
        let state = mcp.request("tools/call", json!({"name": "get_native_debugger"}));
        let structured = &state["result"]["structuredContent"];
        assert_eq!(structured["paused"], true, "{level}");
        assert_eq!(
            structured["active_indication"], "Debugger active (detectable)",
            "{level}"
        );
        let frame = &structured["pause"]["frames"][0];
        let scope = frame["scopes"][0]["object_id"].as_str().unwrap().to_owned();
        let lease = structured["lease"]["lease_id"].as_str().unwrap().to_owned();
        if content {
            assert_eq!(frame["function_name"], "collect", "{level}");
        } else {
            assert_eq!(frame["function_name"]["omitted"], "content", "{level}");
            assert!(!state.to_string().contains("collect"), "{state}");
        }
        // What scheduled the paused code and why a condition failed are the
        // page's words too.
        let scheduled = &structured["pause"]["async_stack"][0];
        let failed = &structured["breakpoints"][0]["condition_error"];
        if content {
            assert_eq!(scheduled["cause"], "setTimeout", "{level}");
            assert_eq!(scheduled["function_name"], "start", "{level}");
            assert_eq!(failed, "ReferenceError: missing is not defined", "{level}");
        } else {
            assert_eq!(scheduled["cause"]["omitted"], "content", "{level}");
            assert_eq!(scheduled["function_name"]["omitted"], "content", "{level}");
            assert_eq!(failed["omitted"], "content", "{level}");
            assert!(!state.to_string().contains("missing"), "{state}");
        }
        assert_eq!(scheduled["line"], 11, "{level}");
        // Identifiers and positions are returned at every level.
        assert_eq!(frame["script_id"], FIXTURE_SCRIPT_ID, "{level}");
        assert_eq!(frame["line"], 7, "{level}");

        let read = mcp.request(
            "tools/call",
            json!({"name": "native_debugger_action", "arguments": {"body": {
                "action": "get_properties", "target_id": target, "lease_id": lease,
                "object_id": scope, "offset": 0}}}),
        );
        let items = &read["result"]["structuredContent"]["properties"]["items"];
        if content {
            let names: Vec<&str> = items
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["name"].as_str().unwrap())
                .collect();
            assert_eq!(names, ["item", "items", "total"], "{level}");
            assert_eq!(items[0]["text"], "2", "{level}");
        } else {
            assert_eq!(items[0]["name"]["omitted"], "content", "{level}");
            assert_eq!(items[0]["text"]["omitted"], "content", "{level}");
            // No string anywhere in the result is a name or value from the
            // page, however it is nested.
            for page in ["item", "items", "total", "collect"] {
                assert!(
                    !contains_string(&read, page),
                    "{level}: {page} reached the model: {read}"
                );
            }
        }
        assert_eq!(
            items.as_array().unwrap().len(),
            3,
            "{level}: the count is not a secret"
        );
        // An object is read in pages of the size the caller names.
        let paged = mcp.request(
            "tools/call",
            json!({"name": "native_debugger_action", "arguments": {"body": {
                "action": "get_properties", "target_id": target, "lease_id": lease,
                "object_id": scope, "offset": 1, "limit": 1}}}),
        );
        let page = &paged["result"]["structuredContent"]["properties"];
        assert_eq!(page["items"].as_array().unwrap().len(), 1, "{level}");
        assert_eq!(page["total"], 3, "{level}");
        assert_eq!(page["next_offset"], "2", "{level}");
    }
}
