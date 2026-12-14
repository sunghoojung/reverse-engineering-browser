"""Native Wasm record limits, invocation contexts, direct callers and overflow identities."""

from evidence_store_validation.javascript import valid_invocation_context


# V8's largest Wasm module (kV8MaxWasmModuleSize); include/reb/wasm_dispatch.hpp
# kWasmModuleByteOffsetLimit.
WASM_MODULE_OFFSET_LIMIT = 1 << 30


# A guest sample's index is below its recipe's limit, a Chromium JSON integer;
# include/reb/wasm_guest.hpp kWasmGuestSampleIndexLimit.
WASM_GUEST_SAMPLE_INDEX_LIMIT = (1 << 31) - 1


def wasm_direct_caller_invalid(payload: bytes) -> bool:
    """Version 3 stores the direct caller at bytes 32..40. Older versions reserve them."""
    if payload[0] < 3:
        return any(payload[32:])
    kind = payload[32]
    index = int.from_bytes(payload[36:40], "little")
    if any(payload[33:36]) or any(payload[40:]):
        return True
    if kind == 0:
        return index != 0
    if kind == 1:
        return index >= 16 * 1024 * 1024
    return True


def wasm_context_invalid(payload: bytes, version: int, new_version: int, offset: int) -> bool:
    """Version new_version stores the invocation context at offset; older ones reserve it."""
    state = payload[offset]
    invocation = int.from_bytes(payload[offset + 4:offset + 8], "little")
    return (any(payload[offset + 1:offset + 4])
            or (version < new_version and (state or invocation))
            or not valid_invocation_context(state, invocation))


def valid_wasm_overflow(event: dict, payload: bytes, indirect: bool) -> bool:
    size = 40 if indirect else 32
    if (
        event["protocol_version"] != 3
        or event["category"] != "vm"
        or event["flags"] != 0
        or event["payload_truncated"]
        or event["artifact_id"] != "0"
        or event["parent_event_id"] != "0"
        or any(event[key] == "0" for key in (
            "session_id", "sequence_number", "monotonic_time_ns", "frame_id"
        ))
        or not 1 <= event["process_id"] <= 0xFFFFFFFF
        or not 1 <= event["thread_id"] <= 0xFFFFFFFF
        or len(payload) != size
        or int.from_bytes(payload[0:2], "little") != 1
        or int.from_bytes(payload[2:4], "little") != size
        or payload[5] != 0
    ):
        return False
    if indirect:
        if int.from_bytes(payload[32:40], "little") != 0:
            return False
    elif int.from_bytes(payload[28:32], "little") != 0:
        return False
    kind = payload[4]
    ring = int.from_bytes(payload[6:8], "little")
    omitted_at = 28 if indirect else 24
    omitted = int.from_bytes(payload[omitted_at:omitted_at + 4], "little")
    limit = 16 * 1024 * 1024
    if kind == 2:
        return ring == 0 and omitted >= 1 and not any(payload[8:omitted_at])
    if kind != 1 or omitted != 0 or ring >= 32:
        return False
    function_index = int.from_bytes(payload[8:12], "little")
    offset = int.from_bytes(payload[12:16], "little")
    # The offset has a full observation's bound, not the 16 Mi of an index.
    if function_index >= limit or not 8 <= offset < WASM_MODULE_OFFSET_LIMIT:
        return False
    if not indirect:
        return int.from_bytes(payload[20:24], "little") < limit
    return (
        int.from_bytes(payload[16:20], "little") < limit
        and int.from_bytes(payload[24:28], "little") < 5
    )
