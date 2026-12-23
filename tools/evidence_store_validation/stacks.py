"""Request, navigation and async task stacks and script identities (native-network-v3.md)."""

from evidence_store_validation.network import valid_request_child


def valid_stack_frame(frame: bytes, is_async: bool) -> bool:
    """One 16-byte request stack frame, mirrored from include/reb/request_stack.hpp."""
    kind, flags = frame[0], frame[1]
    combinator = int.from_bytes(frame[2:4], "little")
    script_id = int.from_bytes(frame[4:8], "little")
    detail = int.from_bytes(frame[12:16], "little")
    if kind == 1:
        return not is_async and script_id != 0 and combinator == 0 and flags & ~3 == 0
    if kind == 2:
        return not is_async and script_id != 0 and combinator == 0 and flags == 0
    if kind == 3:
        return is_async and script_id != 0 and combinator == 0 and flags & ~2 == 0
    if kind == 4:
        return is_async and script_id == 0 and 1 <= combinator <= 3 and flags == 0 and detail == 0
    return False


def valid_stack_scope(scope: bytes) -> bool:
    """16-byte stack scope: thread kind 1-4, zero reserved, key zero only for 1."""
    thread, key = scope[0], int.from_bytes(scope[8:16], "little")
    return (not any(scope[1:8])
            and (key == 0 if thread == 1 else 2 <= thread <= 4 and key != 0))


def scoped_tail(tail: bytes, version: int, scoped_version: int) -> bool:
    """A record tail: the scope then zero from scoped_version on, else all zero."""
    if version < scoped_version:
        return not any(tail)
    return valid_stack_scope(tail[:16]) and not any(tail[16:])


def valid_stack_child(event: dict, payload: bytes, versions: tuple = (1,)) -> bool:
    """Envelope of request_initiator_stack and script_identity (native-network-v3.md)."""
    return (valid_request_child(event, payload, versions) and event["artifact_id"] == "0"
            and event["initiator_request_id"] == 0 and event["initiator_process_id"] == 0
            and payload[6:8] == b"\0\0")


def valid_request_stack(event: dict, payload: bytes) -> bool:
    """Version 2 adds the task chain count at bytes 6-7, version 3 the scope at 80,
    version 4 what asked for a request no script started, at 96 of a no_script record."""
    if (not valid_request_child(event, payload, (1, 2, 3, 4)) or event["artifact_id"] != "0"
            or event["initiator_request_id"] != 0 or event["initiator_process_id"] != 0
            or event["request_id"] == "0"):
        return False
    if payload[0] in (3, 4):
        scope_ok = (not any(payload[80:96]) if payload[4] == 3
                    else valid_stack_scope(payload[80:96]))
        starter_ok = payload[96] <= (3 if payload[0] == 4 and payload[4] == 2 else 0)
        if not scope_ok or not starter_ok or any(payload[97:]):
            return False
    elif any(payload[80:]):
        return False
    return valid_stack_summary(payload)


def parentless_stack_envelope(event: dict, payload: bytes) -> bool:
    """navigation_initiator_stack and async_task_stack (native-network-v3.md)."""
    zero = ("parent_event_id", "request_id", "artifact_id", "navigation_id",
            "encoded_data_length", "decoded_body_length")
    return (event["protocol_version"] == 3 and event["category"] == "network"
            and event["flags"] == 0 and not event["payload_truncated"] and len(payload) == 128
            and all(event[key] != "0" for key in ("session_id", "sequence_number"))
            and all(event[key] == "0" for key in zero) and 1 <= event["process_id"] <= 0xFFFFFFFF
            and event["status_code"] == 0 and event["error_code"] == 0
            and event["resource_type"] == 0 and event["initiator_request_id"] == 0
            and event["initiator_process_id"] == 0)


def valid_navigation_stack(event: dict, payload: bytes) -> bool:
    tail = payload[80:]
    return (parentless_stack_envelope(event, payload) and payload[:4] == b"\x02\x00\x80\x00"
            and payload[4] in (1, 4, 5) and 1 <= tail[0] <= 4 and not any(tail[1:8])
            and any(tail[8:16]) and not any(tail[16:]) and valid_stack_summary(payload))


def valid_async_task_stack(event: dict, payload: bytes) -> bool:
    """Version 2 adds message kinds 10-12, promise registrations (kind 9) and the scope."""
    version, kind, flags, registration = payload[0], payload[4], payload[5], payload[6]
    recorded, wasm, scripts = (int.from_bytes(payload[i:i + 4], "little") for i in (8, 12, 16))
    scoped = version == 2
    if kind == 9:
        kinds_ok, limit = scoped and 1 <= registration <= 4, 32
    else:
        kinds_ok, limit = registration == 0 and 1 <= kind <= (12 if scoped else 8), 256
    return (parentless_stack_envelope(event, payload) and version in (1, 2)
            and payload[1:4] == b"\x00\x80\x00" and kinds_ok and flags & ~1 == 0
            and payload[7] == 0 and not any(payload[20:32]) and scoped_tail(payload[80:], version, 2)
            and 1 <= recorded <= limit and (not flags & 1 or recorded == limit)
            and wasm <= recorded and scripts <= recorded
            and any(payload[32:64]) and valid_stack_frame(payload[64:80], False))


def valid_navigation_link(event: dict, payload: bytes) -> bool:
    """A browser child of the navigation's request_started."""
    return (valid_request_child(event, payload) and event["artifact_id"] == "0"
            and event["request_id"] != "0" and payload[4:8] != b"\0\0\0\0"
            and any(payload[8:16]) and not any(payload[16:]))


def valid_stack_summary(payload: bytes) -> bool:
    """Bytes 0-79 shared by request, navigation and debugger observation stacks."""
    tasks = payload[0] in (2, 3, 4)
    task_segments = int.from_bytes(payload[6:8], "little")
    state, flags = payload[4], payload[5]
    total, recorded, omitted = (int.from_bytes(payload[i:i + 4], "little") for i in (8, 12, 16))
    async_frames = int.from_bytes(payload[20:22], "little")
    segments = int.from_bytes(payload[22:24], "little")
    wasm, scripts = (int.from_bytes(payload[i:i + 4], "little") for i in (24, 28))
    digest, innermost = payload[32:64], payload[64:80]
    known = 0x3F if payload[0] == 4 else 0x1F if tasks else 0x0F
    if flags & ~known or (not tasks and task_segments):
        return False
    # Version 3 adds not_walked_thread_limit (6): a worker past the renderer's
    # stack table limit, nothing walked.
    if state in (2, 3) or (state == 6 and payload[0] in (3, 4)):
        return (flags & ~(0 if tasks else 0x08) == 0 and task_segments == 0
                and not any(payload[8:80]))
    if state not in (1, 4, 5):
        return False
    chain = (task_segments <= 32 and segments == async_frames + task_segments
             and (not flags & 0x10 or task_segments == 32)) if tasks else segments <= async_frames
    # Version 4, asked_earlier: nothing was walked, and the nearest task segment
    # is the script that asked.
    if flags & 0x20:
        return (state != 5 and not any(payload[8:22]) and not any(payload[24:32])
                and task_segments >= 1 and chain and not flags & 0x06
                and (not flags & 0x01 or state == 1)
                and any(digest) and valid_stack_frame(innermost, False))
    return (1 <= recorded <= 1024 and recorded + omitted == total
            and (omitted != 0) == bool(flags & 0x02) and (omitted == 0 or recorded == 1024)
            and async_frames <= 32 and chain
            and (not flags & 0x04 or async_frames == 32) and (not flags & 0x01 or state == 1)
            and wasm <= recorded + async_frames and scripts <= recorded + async_frames
            and any(digest) and valid_stack_frame(innermost, False))


# script_identity versions 1 and 2 digest only a source of at most this length.
SCRIPT_IDENTITY_V2_SOURCE_LIMIT = 16 * 1024 * 1024


def valid_script_identity(event: dict, payload: bytes) -> bool:
    """Version 2 adds the scope at byte 72. Version 3 digests a source of any
    length, so it never sets source_too_large (0x04), and adds source_backlog
    (0x20)."""
    if (not valid_stack_child(event, payload, (1, 2, 3)) or event["request_id"] != "0"
            or not scoped_tail(payload[72:], payload[0], 2)):
        return False
    any_length = payload[0] == 3
    kind, flags = payload[4], payload[5]
    script_id = int.from_bytes(payload[8:12], "little")
    context = int.from_bytes(payload[24:32], "little")
    length = int.from_bytes(payload[32:40], "little")
    digest = payload[40:72]
    retention = flags & 0x3E
    if (any(payload[20:24]) or script_id == 0 or context == 0 or flags & ~0x3F
            or flags & (0x04 if any_length else 0x20)
            or retention & (retention - 1) or kind not in (1, 2)
            or (kind == 2 and flags & ~0x0C) or (kind == 1 and retention == 0)):
        return False
    if retention == 0x08:
        return length == 0 and not any(digest)
    if retention == 0x04:
        return length > SCRIPT_IDENTITY_V2_SOURCE_LIMIT and not any(digest)
    return (0 < length and (any_length or length <= SCRIPT_IDENTITY_V2_SOURCE_LIMIT)
            and any(digest))
