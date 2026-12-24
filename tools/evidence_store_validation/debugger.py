"""Debugger observation and pause records (native-debugger-observation-v1.md and
native-debugger-pause-v1.md)."""

from evidence_store_validation.stacks import valid_stack_frame, valid_stack_summary


def ascii_name(field: bytes, length: int, required: bool) -> bool:
    if length > len(field) or (required and length == 0):
        return False
    return (all(0x20 < c < 0x7F for c in field[:length]) and not any(field[length:]))


def optional_js_frame(frame: bytes) -> bool:
    return not any(frame) or (frame[0] == 1 and valid_stack_frame(frame, False))


OBSERVATION_TYPES = frozenset((
    "request_watch_match", "listener_dispatch", "timer_observation",
    "csp_violation", "exception_observation", "dom_mutation"))


def observation_envelope(event: dict, payload: bytes, request: bool) -> bool:
    """observation_detail::Envelope in include/reb/debugger_observation.hpp."""
    zero = ("artifact_id", "navigation_id", "encoded_data_length", "decoded_body_length")
    parent = int(event["parent_event_id"])
    return (event["protocol_version"] == 3 and len(payload) == 128
            and event["category"] == ("network" if request else "runtime")
            and event["flags"] == 0 and not event["payload_truncated"]
            and all(event[key] != "0" for key in ("session_id", "sequence_number"))
            and all(event[key] == "0" for key in zero) and 1 <= event["process_id"] <= 0xFFFFFFFF
            and event["status_code"] == 0 and event["error_code"] == 0
            and event["resource_type"] == 0 and event["initiator_request_id"] == 0
            and event["initiator_process_id"] == 0 and (not request or parent != 0)
            and (parent == 0 or parent < int(event["sequence_number"])))


def valid_observation(event: dict, payload: bytes) -> bool:
    """Types 40-45, protocol/native-debugger-observation-v1.md."""
    kind = event["type"]
    request = kind == "request_watch_match"
    if (not observation_envelope(event, payload, request)
            or payload[:4] != b"\x01\x00\x80\x00" or payload[6:8] != b"\0\0"
            or (event["request_id"] == "0") == request
            or not valid_stack_summary(payload)):
        return False
    t = payload[80:]
    if request:
        return t[0] < 8 and t[1] & ~1 == 0 and not any(t[2:])
    if kind == "listener_dispatch":
        return (t[0] < 16 and 1 <= t[1] <= 5 and optional_js_frame(t[4:20])
                and ascii_name(t[21:48], t[20], True))
    if kind == "timer_observation":
        return (t[0] in (1, 2) and t[1] in (1, 2) and t[2] & ~1 == 0 and t[3] == 0
                and optional_js_frame(t[12:28]) and not any(t[28:]))
    if kind == "csp_violation":
        return t[1] in (1, 2) and ascii_name(t[3:48], t[2], False)
    if kind == "exception_observation":
        return t[0] in (1, 2, 3) and not any(t[1:4]) and optional_js_frame(t[4:20]) and not any(t[20:])
    return (t[0] in (1, 2, 3) and t[1] < 4 and ascii_name(t[5:37], t[4], t[0] == 1)
            and (t[0] == 1 or t[4] == 0) and not any(t[37:]))


PAUSE_TYPES = frozenset((
    "debugger_attached", "debugger_paused", "debugger_resumed", "debugger_breakpoint"))


def valid_debugger_pause(event: dict, payload: bytes) -> bool:
    """Types 66-69, protocol/native-debugger-pause-v1.md."""
    kind = event["type"]
    if (not observation_envelope(event, payload, False)
            or payload[:4] != b"\x01\x00\x80\x00" or payload[6:8] != b"\0\0"
            or event["request_id"] != "0" or event["frame_id"] == "0"
            or int(event["parent_event_id"]) != 0
            or not valid_stack_summary(payload)):
        return False
    t = payload[80:]

    def number(at: int, size: int) -> int:
        return int.from_bytes(t[at:at + size], "little")

    def word(at: int) -> int:
        return number(at, 2)

    def long(at: int) -> int:
        return number(at, 4)

    def wide(at: int) -> int:
        return number(at, 8)
    if kind == "debugger_attached":
        attach = t[0] == 1
        return (t[0] in (1, 2) and not any(t[2:4]) and not any(t[8:])
                and (t[1] == 0 and long(4) == 0 if attach else 1 <= t[1] <= 5))
    if kind == "debugger_paused":
        # 1 breakpoint, 2 exception, 3 step, 4 pause, 5 the page's own
        # debugger statement, 6 a stop with no word of its own; 7 to 9 are
        # reserved for a later phase.
        return (1 <= t[0] <= 6 and t[1] & ~1 == 0 and word(2) <= 1024 and word(4) <= 32
                and not any(t[6:8]) and wide(8) != 0 and not any(t[20:])
                and (long(16) == 0 or t[0] == 1))
    if kind == "debugger_resumed":
        # 6 is a stop in another document of the group, ended at once; 7 is a
        # pause something else continued.
        return 1 <= t[0] <= 7 and not any(t[1:4]) and wide(8) != 0 and not any(t[16:])
    refused = t[0] == 3
    return (1 <= t[0] <= 3 and 1 <= t[1] <= 3 and not any(t[2:4]) and not any(t[16:])
            and (long(12) == 0) == refused)
