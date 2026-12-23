"""Every rule of one broker evidence record, and of a whole JSONL evidence store."""

import json
from pathlib import Path

from evidence_store_validation.broker_refusal import valid_broker_refusal
from evidence_store_validation.capture_stream_end import valid_capture_stream_end
from evidence_store_validation.debugger import (OBSERVATION_TYPES, PAUSE_TYPES, valid_debugger_pause,
                                                valid_observation)
from evidence_store_validation.javascript import valid_js_dispatch, valid_js_invocation, valid_script_compiled
from evidence_store_validation.network import (valid_cookie_list, valid_header_block, valid_request_body,
                                               valid_request_target, valid_response_body, valid_script_cookie)
from evidence_store_validation.network_scope import (valid_capture_exclusion, valid_memory_cache_reuse,
                                                     valid_request_extension_link, valid_request_tab_link,
                                                     valid_tab_set)
from evidence_store_validation.schema import (EVENT_CATEGORIES, EVENT_TYPES, EXPECTED_FIELDS, INT64_MAX,
                                              INT64_MIN, INTEGER_FIELDS, LOADER_KINDS, SCHEME_CLASS_TYPES,
                                              SCHEME_CLASSES, SENSITIVE_PAYLOAD_MARKERS,
                                              SIGNED_STRING_INTEGER_FIELDS, UINT64_MAX,
                                              UNSIGNED_STRING_INTEGER_FIELDS, parse_canonical_integer)
from evidence_store_validation.stacks import (valid_async_task_stack, valid_navigation_link,
                                              valid_navigation_stack, valid_request_stack,
                                              valid_script_identity)
from evidence_store_validation.wasm import (WASM_GUEST_SAMPLE_INDEX_LIMIT, WASM_MODULE_OFFSET_LIMIT,
                                            valid_wasm_overflow, wasm_context_invalid,
                                            wasm_direct_caller_invalid)
from evidence_store_validation.websocket import WEBSOCKET_TYPES, valid_websocket


def validate_event(event: object, line_number: int) -> None:
    if not isinstance(event, dict):
        raise ValueError(f"line {line_number}: event must be a JSON object")

    protocol_version = event.get("protocol_version")
    expected_fields = EXPECTED_FIELDS | ({"tab_id"} if protocol_version == 3 else set())
    fields = set(event)
    # scheme_class is written only when nonzero.
    if protocol_version == 3 and "scheme_class" in fields:
        expected_fields = expected_fields | {"scheme_class"}
    if protocol_version == 3 and "loader_kind" in fields:
        expected_fields = expected_fields | {"loader_kind"}
    if fields != expected_fields:
        missing = sorted(expected_fields - fields)
        unexpected = sorted(fields - expected_fields)
        raise ValueError(
            f"line {line_number}: evidence schema mismatch; "
            f"missing={missing}, unexpected={unexpected}"
        )

    for field in UNSIGNED_STRING_INTEGER_FIELDS:
        value = parse_canonical_integer(event[field], field, line_number)
        if not 0 <= value <= UINT64_MAX:
            raise ValueError(f"line {line_number}: {field} is outside uint64 range")

    for field in SIGNED_STRING_INTEGER_FIELDS:
        value = parse_canonical_integer(event[field], field, line_number)
        if not INT64_MIN <= value <= INT64_MAX:
            raise ValueError(f"line {line_number}: {field} is outside int64 range")

    for field in INTEGER_FIELDS:
        if not isinstance(event[field], int) or isinstance(event[field], bool):
            raise ValueError(f"line {line_number}: {field} is not an integer")

    if protocol_version == 3 and (
        not isinstance(event["tab_id"], int)
        or isinstance(event["tab_id"], bool)
        or not 0 <= event["tab_id"] < 2**32
    ):
        raise ValueError(f"line {line_number}: tab_id is outside uint32 range")

    if not isinstance(event["payload_truncated"], bool):
        raise ValueError(f"line {line_number}: payload_truncated is not a boolean")
    if protocol_version not in {2, 3}:
        raise ValueError(f"line {line_number}: unsupported protocol version")
    # Only a refusal of a record whose category was not a known one files
    # under the unknown category.
    known_category = event["category"] in EVENT_CATEGORIES or (
        event["type"] == "broker_refusal" and event["category"] == "unknown")
    if not known_category or event["type"] not in EVENT_TYPES:
        raise ValueError(f"line {line_number}: unknown category or event type")
    if not 0 <= event["flags"] <= 7:
        raise ValueError(f"line {line_number}: unsupported event flags")
    if not 0 <= event["payload_size"] <= 128:
        raise ValueError(f"line {line_number}: payload size exceeds the inline limit")
    if event["payload_encoding"] != "hex":
        raise ValueError(f"line {line_number}: unsupported payload encoding")
    try:
        payload = bytes.fromhex(event["payload"])
    except (TypeError, ValueError) as exception:
        raise ValueError(f"line {line_number}: payload is not valid hex") from exception
    if len(payload) != event["payload_size"]:
        raise ValueError(f"line {line_number}: payload size does not match encoded data")
    if event["type"] == "vm_dispatch_sample" and (
        event["category"] != "vm"
        or len(payload) != 128
        or int.from_bytes(payload[0:2], "little") != 1
        or int.from_bytes(payload[2:4], "little") != 128
        or int.from_bytes(payload[20:24], "little") != 0
        or int.from_bytes(payload[24:32], "little") == 0
        or int.from_bytes(payload[32:40], "little") == 0
        or payload[56] != 0
        or int.from_bytes(payload[58:60], "little") != 0
        or int.from_bytes(payload[60:64], "little") != 0
        or int.from_bytes(payload[64:72], "little") != 0
        or any(payload[72:])
    ):
        raise ValueError(f"line {line_number}: VM dispatch sample payload is invalid")
    if event["type"] == "wasm_dispatch_observation" and (
        protocol_version != 3
        or event["category"] != "vm"
        or event["flags"] != 0
        or event["payload_truncated"]
        or event["parent_event_id"] != "0"
        or any(event[key] == "0" for key in (
            "session_id", "sequence_number", "monotonic_time_ns", "frame_id", "artifact_id"
        ))
        or not 1 <= event["process_id"] <= 0xFFFFFFFF
        or not 1 <= event["thread_id"] <= 0xFFFFFFFF
        or len(payload) != 128
        or payload[0] not in (1, 2, 3)
        or payload[1:4] != bytes((0, 128, 0))
        or int.from_bytes(payload[4:8], "little") >= 16777216
        or not 8 <= int.from_bytes(payload[8:12], "little") < WASM_MODULE_OFFSET_LIMIT
        or int.from_bytes(payload[16:20], "little") >= 16777216
        or int.from_bytes(payload[20:24], "little") == 0xFFFFFFFF
        or wasm_context_invalid(payload, payload[0], 2, 24)
        or wasm_direct_caller_invalid(payload)
    ):
        raise ValueError(f"line {line_number}: native Wasm dispatch observation is invalid")
    if event["type"] == "wasm_indirect_observation" and (
        protocol_version != 3
        or event["category"] != "vm"
        or event["flags"] != 0
        or event["payload_truncated"]
        or event["parent_event_id"] != "0"
        or any(event[key] == "0" for key in (
            "session_id", "sequence_number", "monotonic_time_ns", "frame_id", "artifact_id"
        ))
        or not 1 <= event["process_id"] <= 0xFFFFFFFF
        or not 1 <= event["thread_id"] <= 0xFFFFFFFF
        or len(payload) != 128
        or payload[0] not in (1, 2)
        or payload[1:4] != bytes((0, 128, 0))
        or int.from_bytes(payload[4:8], "little") >= 16777216
        or not 8 <= int.from_bytes(payload[8:12], "little") < WASM_MODULE_OFFSET_LIMIT
        or int.from_bytes(payload[12:16], "little") >= 16777216
        or int.from_bytes(payload[20:24], "little") >= 16777216
        or int.from_bytes(payload[24:28], "little") >= 5
        or (int.from_bytes(payload[24:28], "little") != 0 and any(payload[20:24]))
        or int.from_bytes(payload[28:32], "little") == 0xFFFFFFFF
        or wasm_context_invalid(payload, payload[0], 2, 32)
        or any(payload[40:])
    ):
        raise ValueError(f"line {line_number}: native Wasm call_indirect observation is invalid")
    if event["type"] == "wasm_execution_outcome":
        version = payload[0] if len(payload) > 0 else 0
        kind = payload[4] if len(payload) > 4 else 0
        reason = payload[5] if len(payload) > 5 else 0
        bounds = payload[6] if len(payload) > 6 else 0
        known = payload[7] if len(payload) > 7 else 0
        function_index = int.from_bytes(payload[8:12], "little") if len(payload) >= 12 else 0
        module_offset = int.from_bytes(payload[12:16], "little") if len(payload) >= 16 else 0
        invocation = int.from_bytes(payload[16:20], "little") if len(payload) >= 20 else 0
        sample = int.from_bytes(payload[20:24], "little") if len(payload) >= 24 else 0
        stream = payload[24] if len(payload) > 24 else 0
        if (
            protocol_version != 3
            or event["category"] != "vm"
            or event["flags"] != 0
            or event["payload_truncated"]
            or event["parent_event_id"] != "0"
            or any(event[key] == "0" for key in (
                "session_id", "sequence_number", "monotonic_time_ns", "frame_id", "artifact_id"
            ))
            or not 1 <= event["process_id"] <= 0xFFFFFFFF
            or not 1 <= event["thread_id"] <= 0xFFFFFFFF
            or len(payload) != 128
            or version != 1
            or payload[1:4] != bytes((0, 128, 0))
            or (known & ~3) != 0
            or kind > 1
            or stream > 2
            or invocation == 0
            or (function_index >= 16777216 if known & 1 else function_index != 0)
            or (module_offset < 8 or module_offset >= WASM_MODULE_OFFSET_LIMIT
                if known & 2 else module_offset != 0)
            or (reason != 0 or bounds != 0 if kind == 1 else reason >= 6)
            or (bounds >= 7 if reason == 3 else bounds != 0)
            or ((sample == 0xFFFFFFFF) != (stream == 0))
            or any(payload[25:28])
            or wasm_context_invalid(payload, version, 1, 28)
            or any(payload[36:])
        ):
            raise ValueError(f"line {line_number}: native Wasm execution outcome is invalid")
    if event["type"] == "script_compiled" and not valid_script_compiled(event, payload):
        raise ValueError(f"line {line_number}: script_compiled record is invalid")
    if event["type"] in ("wasm_dispatch_overflow", "wasm_indirect_overflow") and not valid_wasm_overflow(
        event, payload, event["type"] == "wasm_indirect_overflow"
    ):
        raise ValueError(f"line {line_number}: native Wasm overflow identity is invalid")
    if event["type"] == "js_dispatch_observation" and not valid_js_dispatch(event, payload):
        raise ValueError(f"line {line_number}: native JavaScript dispatch observation is invalid")
    if event["type"] == "request_body" and not valid_request_body(event, payload):
        raise ValueError(f"line {line_number}: native request body record is invalid")
    if event["type"] == "request_target" and not valid_request_target(event, payload):
        raise ValueError(f"line {line_number}: native request target record is invalid")
    scheme_class = event.get("scheme_class", 0)
    if (not isinstance(scheme_class, int) or isinstance(scheme_class, bool)
            or scheme_class not in SCHEME_CLASSES or ("scheme_class" in event and scheme_class == 0)
            or (scheme_class and (event["category"] != "network"
                                  or event["type"] not in SCHEME_CLASS_TYPES))):
        raise ValueError(f"line {line_number}: scheme class is invalid")
    if event["type"] == "capture_exclusion" and not valid_capture_exclusion(event, payload):
        raise ValueError(f"line {line_number}: capture exclusion record is invalid")
    if event["type"] == "memory_cache_reuse" and not valid_memory_cache_reuse(event, payload):
        raise ValueError(f"line {line_number}: memory-cache reuse record is invalid")
    if event["type"] == "broker_refusal" and not valid_broker_refusal(event, payload):
        raise ValueError(f"line {line_number}: broker refusal record is invalid")
    if event["type"] == "capture_stream_end" and not valid_capture_stream_end(event, payload):
        raise ValueError(f"line {line_number}: capture stream end record is invalid")
    loader_kind = event.get("loader_kind", 0)
    if "loader_kind" in event and (not isinstance(loader_kind, int) or isinstance(loader_kind, bool)
                                   or event["category"] != "network"
                                   or loader_kind not in LOADER_KINDS.get(event["type"], ())):
        raise ValueError(f"line {line_number}: loader kind is invalid")
    if event["type"] == "tab_set" and not valid_tab_set(event, payload):
        raise ValueError(f"line {line_number}: tab set record is invalid")
    if event["type"] == "request_tab_link" and not valid_request_tab_link(event, payload):
        raise ValueError(f"line {line_number}: request tab link record is invalid")
    if event["type"] == "request_extension_link" and not valid_request_extension_link(event, payload):
        raise ValueError(f"line {line_number}: request extension link record is invalid")
    if event["type"] in WEBSOCKET_TYPES and not valid_websocket(event, payload):
        raise ValueError(f"line {line_number}: WebSocket record is invalid")
    if event["type"] == "response_body" and not valid_response_body(event, payload):
        raise ValueError(f"line {line_number}: native response body record is invalid")
    if event["type"] in ("request_headers", "response_headers") and not valid_header_block(
        event, payload
    ):
        raise ValueError(f"line {line_number}: native header block record is invalid")
    if event["type"] == "cookie_list" and not valid_cookie_list(event, payload):
        raise ValueError(f"line {line_number}: native cookie list record is invalid")
    if event["type"] == "script_cookie" and not valid_script_cookie(event, payload):
        raise ValueError(f"line {line_number}: native script cookie record is invalid")
    if event["type"] == "request_initiator_stack" and not valid_request_stack(event, payload):
        raise ValueError(f"line {line_number}: native request initiator stack record is invalid")
    if event["type"] == "script_identity" and not valid_script_identity(event, payload):
        raise ValueError(f"line {line_number}: native script identity record is invalid")
    if event["type"] == "navigation_initiator_stack" and not valid_navigation_stack(event, payload):
        raise ValueError(f"line {line_number}: native navigation initiator stack record is invalid")
    if event["type"] == "navigation_initiator_link" and not valid_navigation_link(event, payload):
        raise ValueError(f"line {line_number}: navigation initiator link record is invalid")
    if event["type"] == "async_task_stack" and not valid_async_task_stack(event, payload):
        raise ValueError(f"line {line_number}: native async task stack record is invalid")
    if event["type"] in OBSERVATION_TYPES and not valid_observation(event, payload):
        raise ValueError(f"line {line_number}: native debugger observation record is invalid")
    if event["type"] in PAUSE_TYPES and not valid_debugger_pause(event, payload):
        raise ValueError(f"line {line_number}: native debugger pause record is invalid")
    if event["type"].startswith("js_invocation_") and not valid_js_invocation(event, payload):
        raise ValueError(f"line {line_number}: native JavaScript invocation record is invalid")
    if event["type"] in ("wasm_guest_dispatch", "wasm_guest_invocation"):
        # Invocation version 2 adds the exact parent dispatch at bytes 72..80,
        # version 3 the adapter site (at most 8) at bytes 80..84 and version 4
        # the JavaScript invocation context at bytes 84..92.
        versions = (1, 2, 3, 4) if event["type"] == "wasm_guest_invocation" else (1,)
        if (protocol_version != 3 or event["category"] != "vm" or event["flags"] != 0
                or event["payload_truncated"] or len(payload) != 128
                or payload[0] not in versions or payload[1:4] != bytes((0, 128, 0))
                or any(event[k] == "0" for k in ("session_id", "sequence_number", "monotonic_time_ns", "frame_id", "artifact_id"))
                or not 1 <= event["process_id"] <= 0xFFFFFFFF
                or not 1 <= event["thread_id"] <= 0xFFFFFFFF):
            raise ValueError(f"line {line_number}: native guest envelope invalid")

        def at(offset: int, size: int) -> int:
            return int.from_bytes(payload[offset:offset + size], "little")

        invalid = at(4, 4) >= 16777216
        if event["type"] == "wasm_guest_invocation":
            parent_dispatch = at(72, 8)
            invalid |= (event["parent_event_id"] != "0" or at(8, 8) == 0 or at(16, 8) == 0
                        or at(24, 8) == 0 or at(24, 8) == int(event["artifact_id"])
                        or at(64, 8) == at(16, 8) or not any(payload[32:64]) or any(payload[92:])
                        or wasm_context_invalid(payload, payload[0], 4, 84)
                        or (payload[0] < 3 and at(80, 4) != 0) or at(80, 4) >= 8
                        or (parent_dispatch != 0
                            and (payload[0] == 1 or at(64, 8) == 0
                                 or parent_dispatch >= int(event["sequence_number"]))))
        else:
            invalid |= (not 0 < int(event["parent_event_id"]) < int(event["sequence_number"])
                        or not 8 <= at(8, 4) < WASM_MODULE_OFFSET_LIMIT or at(16, 4) >= 16777216
                        or at(20, 4) >= WASM_GUEST_SAMPLE_INDEX_LIMIT or at(24, 8) == 0 or at(32, 8) == 0
                        or at(56, 8) == 0 or at(56, 8) == int(event["artifact_id"])
                        or not 0 < at(72, 4) <= 65536 or at(40, 8) >= at(72, 4)
                        or at(64, 8) + at(72, 4) > 0xFFFFFFFFFFFFFFFF or not any(payload[96:]))
        if invalid:
            raise ValueError(f"line {line_number}: native guest payload invalid")
    lowered_payload = payload.lower()
    if any(marker in lowered_payload for marker in SENSITIVE_PAYLOAD_MARKERS):
        raise ValueError(f"line {line_number}: payload contains sensitive HTTP metadata")


def validate_store(path: Path) -> int:
    event_count = 0
    with path.open(encoding="utf-8") as stream:
        for line_number, line in enumerate(stream, start=1):
            if not line.strip():
                continue
            validate_event(json.loads(line), line_number)
            event_count += 1
    if event_count == 0:
        raise ValueError("evidence store is empty")
    return event_count
