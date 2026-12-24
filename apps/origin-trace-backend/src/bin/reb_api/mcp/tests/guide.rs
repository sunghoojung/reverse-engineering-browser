//! The workflow guide names only real tools.
use super::*;

/// The workflow guide names tools an agent will call. A renamed or
/// misspelled tool would send it to a tool that does not exist, so every
/// snake_case word must be a tool or one of the fields listed here.
#[test]
fn instructions_name_only_real_tools() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let fields = [
        "live_admission",
        "capture_options",
        "request_content",
        "document_start",
        "js_invocation",
        "frame_id",
        "request_id",
        "next_before",
        "next_after",
        "timeout_ms",
        "top_relation",
        "out_of_process",
        "binding_id",
        "target_id",
        "confirm_live",
        "session_id",
        "confirm_offline_execution",
        "connect_live",
        "stale_target",
        "arm_document_start",
        "document_start_supported",
        "after_sequence",
        "document_id",
        "clear_document_start",
        "operationId",
        "js_invocation_digests",
        "confirm_sensitive_capture",
        "js_invocation_sites",
        "js_invocation_saved_sites",
        "open_url",
        "capture_observed",
        "wasm_samples_per_function",
        "wasm_samples_per_indirect_site",
        "wasm_function_allow",
        "wasm_function_deny",
        "wasm_module_allowlist",
        "wasm_every_record",
        "wasm_dispatch",
        "wasm_call_indirect",
        "reset_wasm_sample_budgets",
        "read_memory",
        "write_memory",
        "call_export",
        "call_function",
        "instance_id",
        "document_token_high",
        "document_token_low",
        "document_epoch",
        "unknown_export",
        "unknown_function",
        "signature_mismatch",
        "did_not_return",
        "tab_id",
        "first_offset",
        "wait_ms",
        "request_stacks",
        "process_id",
        "third_party",
        "artifact_id",
        "next_offset",
        "next_start",
        "start_line",
        "line_count",
        "row_offset",
        "byte_offset",
        "total_matches",
        "row_limit",
        "line_offset",
        "line_limit",
        "total_matches",
        "canvas_images",
        "url_contains",
        "request_watch_match",
        "listener_dispatch",
        "timer_observation",
        "csp_violation",
        "exception_observation",
        "dom_mutation",
        "debugger_observation",
        "wasm_observation",
        "named_gaps",
        "stack_read",
        "browser_internal",
        "extension_traffic",
        "fresh_profile",
        "shields_lists",
        "promise_stacks",
        "native_debugger",
        "complete_recording",
        "light_recording",
        "select_document",
        "confirm_pause",
        "set_breakpoint",
        "pause_on_exceptions",
        "release_document",
        "snapshot_id",
        "events_after",
        "network_idle",
        "new_tab",
        "switch_tab",
        "close_tab",
        "answer_dialog",
        "dialog_open",
        "page_state",
        "network_error",
        "browser_page",
        "sign_in",
        "blocks_input",
        "tabs_changed",
        "active_title",
        "dependency_unavailable",
        "complete_with_named_exclusions",
        "mcp_page",
        "mcp_next",
        "next_part",
    ];
    let full = Admission::for_level(&spec, "full").unwrap();
    let text = super::instructions(full);
    let mut tools = std::collections::BTreeSet::new();
    for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
        if !word.contains('_') || word.starts_with('_') {
            continue;
        }
        if ops.contains_key(word) || word == super::START_TOOL {
            tools.insert(word);
            continue;
        }
        assert!(
            fields.contains(&word),
            "instructions name an unknown tool {word}"
        );
    }
    for tool in [
        "get_session_context",
        "get_session_summary",
        "get_session_completeness",
        "get_events",
        "get_requests",
        "get_request_headers",
        "get_request_cookies",
        "get_cookie_provenance",
        "get_request_stack",
        "get_source_format",
        "get_native_debugger",
        "wait_for_events",
        "get_native_console",
        "native_console_action",
        "get_native_console_document_start",
        "resolve_js_invocation_site",
        "js_invocation_site_action",
        "start_live_session",
        "session_action",
        "get_browser_tabs",
        "get_browser_snapshot",
        "get_browser_screenshot",
        "browser_action",
    ] {
        assert!(tools.contains(tool), "instructions omit {tool}");
    }
    for level in ["read-only", "ask", "auto"] {
        let text = super::instructions(Admission::for_level(&spec, level).unwrap());
        assert!(!text.contains("browser_action"), "{level}");
        assert!(!text.contains("get_browser_screenshot"), "{level}");
    }
    assert!(!super::instructions(Admission::default()).contains("start_live_session"));
    assert!(!super::instructions(Admission::default()).contains("get_artifact_text"));
    assert!(text.contains("get_artifact_text") && text.contains("search_artifact_text"));
    let read_only = super::tools(&spec, &ops, false).unwrap();
    assert!(
        read_only
            .iter()
            .all(|tool| tool["name"] != "get_native_debugger"),
        "the instructions say this tool needs --allow-effects"
    );
    assert!(text.contains("get_native_debugger (needs --allow-effects)"));
}

/// What a complete recording turns on is said in the instructions, in the list
/// and in the schema, and a start does just that.
#[cfg(unix)]
#[test]
fn the_texts_on_a_complete_recording_say_what_a_start_does() {
    use origin_trace_backend::session_launch::StartOptions;
    let start = StartOptions::from_json(
        &json!({"complete_recording": true, "confirm_sensitive_capture": true}),
    );
    start.validate().unwrap();
    assert!(start.request_content && start.request_stacks);
    assert!(!start.wasm_dispatch && !start.wasm_call_indirect && !start.wasm_every_record);
    let text = instructions(Admission::flags(true, true, false));
    assert!(
        text.contains(
            "sets request_content and request_stacks, and it takes no Wasm samples unless"
        ),
        "{text}"
    );
    let spec = specification().unwrap();
    let listed = &spec["x-reb-mcp"]["list"]["fields"]["start_live_session"]["complete_recording"];
    let schema = &spec["components"]["schemas"]["LiveSessionStart"]["properties"];
    for (text, says) in [
        (
            listed,
            "Turns request_content and request_stacks on and Wasm sampling off",
        ),
        (
            &schema["complete_recording"]["description"],
            "turns request_content and request_stacks on and arms no Wasm sampling",
        ),
    ] {
        assert!(text.as_str().unwrap().contains(says), "{text}");
    }
}
