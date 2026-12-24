"""Fields, categories, types and integer ranges every evidence record shares."""


EXPECTED_FIELDS = {
    "artifact_id",
    "browser_context_id_high",
    "browser_context_id_low",
    "category",
    "decoded_body_length",
    "encoded_data_length",
    "error_code",
    "flags",
    "frame_id",
    "initiator_process_id",
    "initiator_request_id",
    "monotonic_time_ns",
    "navigation_id",
    "parent_event_id",
    "payload",
    "payload_encoding",
    "payload_size",
    "payload_truncated",
    "process_id",
    "protocol_version",
    "request_id",
    "resource_type",
    "sequence_number",
    "session_id",
    "status_code",
    "thread_id",
    "type",
}


UNSIGNED_STRING_INTEGER_FIELDS = {
    "artifact_id",
    "browser_context_id_high",
    "browser_context_id_low",
    "frame_id",
    "monotonic_time_ns",
    "navigation_id",
    "parent_event_id",
    "request_id",
    "sequence_number",
    "session_id",
}


SIGNED_STRING_INTEGER_FIELDS = {
    "decoded_body_length",
    "encoded_data_length",
}


INTEGER_FIELDS = {
    "error_code",
    "flags",
    "initiator_process_id",
    "initiator_request_id",
    "payload_size",
    "process_id",
    "protocol_version",
    "resource_type",
    "status_code",
    "thread_id",
}


SENSITIVE_PAYLOAD_MARKERS = (
    b"authorization:",
    b"cookie:",
    b"proxy-authorization:",
    b"set-cookie:",
)


EVENT_CATEGORIES = {
    "artifact",
    "canvas",
    "navigator",
    "network",
    "permissions",
    "runtime",
    "storage",
    "vm",
    "wasm",
    "web_audio",
    "webgl",
    "webrtc",
}


EVENT_TYPES = {
    "api_call",
    "artifact_capture_failed",
    "broker_refusal",
    "capture_stream_end",
    "artifact_captured",
    "cookie_list",
    "capture_exclusion",
    "gap",
    "js_dispatch_observation",
    "js_invocation_request",
    "js_invocation_settle",
    "js_invocation_start",
    "module_compiled",
    "module_instantiated",
    "navigation_initiator_stack",
    "navigation_initiator_link",
    "async_task_stack",
    "property_read",
    "request_body",
    "request_completed",
    "request_failed",
    "request_headers",
    "request_initiated",
    "request_initiator_stack",
    "request_watch_match",
    "listener_dispatch",
    "timer_observation",
    "csp_violation",
    "exception_observation",
    "dom_mutation",
    "debugger_attached",
    "debugger_paused",
    "debugger_resumed",
    "debugger_breakpoint",
    "request_redirected",
    "request_started",
    "request_target",
    "response_body",
    "response_completed",
    "response_headers",
    "response_started",
    "request_tab_link",
    "request_extension_link",
    "tab_set",
    "script_cookie",
    "script_identity",
    "vm_finding",
    "vm_dispatch_sample",
    "wasm_dispatch_observation",
    "wasm_guest_dispatch",
    "wasm_guest_invocation",
    "wasm_execution_outcome",
    "wasm_indirect_observation",
    "wasm_dispatch_overflow",
    "wasm_indirect_overflow",
    "script_compiled",
    "memory_cache_reuse",
    "websocket_recorder",
    "websocket_opened",
    "websocket_messages",
    "websocket_closed",
}


# protocol/native-network-v3.md, shared with include/reb/network_scope.hpp.
SCHEME_CLASSES = {*range(0, 9), 15, *range(16, 21)}


SCHEME_CLASS_TYPES = {"request_initiated", "request_started", "request_completed", "request_failed",
                      "memory_cache_reuse"}


# 70 is earlier renderers' memory-cache reuses past their budget, 71 those in pages that are not ordinary,
# 72 the CORS preflights the browser could put on no recorded request, 73 and 74 WebTransport sessions and
# WebRTC connections, which no record holds.
EXCLUSION_CLASSES = {*range(16, 21), *range(64, 75)}


# Loader kinds, shared with include/reb/tab_link.hpp.
LOADER_KINDS = {"request_started": range(1, 13), "request_initiated": range(16, 23),
                "memory_cache_reuse": range(16, 23)}


UINT64_MAX = (1 << 64) - 1


INT64_MIN = -(1 << 63)


INT64_MAX = (1 << 63) - 1


def parse_canonical_integer(value: object, field: str, line_number: int) -> int:
    if not isinstance(value, str) or not value:
        raise ValueError(f"line {line_number}: {field} is not a canonical integer string")
    if value[0] == "-":
        digits = value[1:]
        if not digits or not digits.isdigit() or value.startswith("-0"):
            raise ValueError(f"line {line_number}: {field} is not canonical")
    elif not value.isdigit() or (value.startswith("0") and value != "0"):
        raise ValueError(f"line {line_number}: {field} is not canonical")
    return int(value)
