"""The browser's per-stream end record (protocol/capture-completeness-v1.md)."""

# Reasons 1 to 6, as include/reb/capture_stream_end.hpp numbers them.
CAPTURE_STREAM_END_REASONS = (
    "clean_stop", "process_exit", "session_expired", "browser_shutdown", "stalled",
    "reconfigured",
)

BROKER_PROCESS_ID = 0xFFFFFFFF


def valid_capture_stream_end(event: dict, payload: bytes) -> bool:
    def at(offset: int, size: int) -> int:
        return int.from_bytes(payload[offset:offset + size], "little")

    # The envelope carries nothing a stream end could use.
    if (event["protocol_version"] != 3 or event["category"] != "runtime" or len(payload) != 64
            or event["flags"] != 0 or event["payload_truncated"] or "scheme_class" in event
            or "loader_kind" in event
            or any(event[key] != "0" for key in ("encoded_data_length", "decoded_body_length"))
            or any(event[key] != 0 for key in ("status_code", "error_code", "resource_type",
                                                "initiator_request_id", "initiator_process_id"))):
        return False
    if at(0, 2) != 1 or at(2, 2) != 64 or not 1 <= at(4, 2) <= len(CAPTURE_STREAM_END_REASONS):
        return False
    # Bytes 6 and 7 are reserved zero. Bytes 12 to 16 are excluded_events and 56 to 64 are
    # unpublished_events, which any value fills.
    if at(6, 2):
        return False
    first, last = at(16, 8), at(24, 8)
    return at(8, 4) not in (0, BROKER_PROCESS_ID) and first >= 1 and last >= first - 1
