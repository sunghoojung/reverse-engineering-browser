"""WebSocket records (protocol/native-websocket-v1.md), shared with include/reb/websocket.hpp."""

from evidence_store_validation.network import valid_request_child

WEBSOCKET_TYPES = {"websocket_recorder", "websocket_opened", "websocket_messages", "websocket_closed"}
STILL_OPEN = 6
# The most messages or bytes a record can count; a larger number is damage.
MOST_COUNTED = 1 << 53


def number(payload: bytes, offset: int, size: int) -> int:
    return int.from_bytes(payload[offset:offset + size], "little")


def valid_status(status: int) -> bool:
    return status == 0 or 100 <= status <= 999


def valid_recorder(event: dict, payload: bytes) -> bool:
    zero = ("navigation_id", "frame_id", "artifact_id", "parent_event_id", "request_id",
            "browser_context_id_high", "browser_context_id_low", "encoded_data_length",
            "decoded_body_length")
    if (event["protocol_version"] != 3 or event["category"] != "network" or event["flags"] != 0
            or len(payload) != 80 or payload[:4] != bytes((1, 0, 80, 0)) or payload[5] & ~7
            or any(payload[6:8]) or any(payload[72:])
            or any(event[key] == "0" for key in ("session_id", "sequence_number"))
            or any(event[key] != "0" for key in zero) or event["process_id"] == 0
            or any(event[key] != 0 for key in ("tab_id", "status_code", "error_code", "resource_type",
                                               "initiator_request_id", "initiator_process_id"))):
        return False
    (connections, opened, still_open, sent, received, lost,
     segments, lost_segments) = (number(payload, offset, 8) for offset in range(8, 72, 8))
    if payload[4] == 1:
        return not any(payload[8:])
    return (payload[4] == 2 and opened <= connections and still_open <= connections
            and lost_segments <= segments and lost <= sent + received)


def valid_opened(payload: bytes) -> bool:
    flags, protocols, selected, length = (payload[4], number(payload, 8, 2), number(payload, 10, 2),
                                          number(payload, 12, 2))
    extensions = payload[16:16 + length]
    return (not flags & ~15 and payload[5] == 0 and not any(payload[14:16])
            and valid_status(number(payload, 6, 2)) and bool(flags & 1) == (selected != 0)
            and (selected == 0 or protocols != 0) and length <= 112 and (not flags & 2 or length == 112)
            and all(0x20 <= byte < 0x7F for byte in extensions) and not any(payload[16 + length:])
            and (not flags & 4 or extensions.startswith(b"permessage-deflate")))


def valid_range(payload: bytes, offset: int) -> bool:
    first, started, finished, size = (number(payload, offset, 8), number(payload, offset + 8, 4),
                                      number(payload, offset + 12, 4), number(payload, offset + 16, 8))
    return (abs(started - finished) <= 1 and (finished <= started or first != 0)
            and first + started <= MOST_COUNTED and size <= MOST_COUNTED)


def valid_messages(payload: bytes, has_artifact: bool) -> bool:
    state, entries = payload[4], number(payload, 12, 4)
    stored = state in (1, 2)
    return (state in (1, 2, 10, 11, 13) and not payload[5] & ~1 and not any(payload[6:8])
            and not any(payload[80:96]) and has_artifact == stored and any(payload[96:]) == stored
            and entries != 0 and number(payload, 64, 8) >= 32 + 32 * entries
            and number(payload, 72, 8) != 0 and valid_range(payload, 16) and valid_range(payload, 40)
            # Each message that starts and each that ends has an entry that says so.
            and all(number(payload, 16 + at, 4) + number(payload, 40 + at, 4) <= entries for at in (8, 12)))


def valid_closed(payload: bytes) -> bool:
    closer, flags, code, reason = payload[4], payload[5], number(payload, 6, 2), number(payload, 14, 2)
    error = int.from_bytes(payload[8:12], "little", signed=True)
    opened, clean, still_open = bool(flags & 1), bool(flags & 2), closer == STILL_OPEN
    sent, received = ([number(payload, start + 8 * index, 8) for index in range(4)] for start in (24, 56))
    return (1 <= closer <= STILL_OPEN and not flags & ~31 and bool(flags & 4) == (code != 0)
            and (code == 0 or opened) and (not clean or (opened and not still_open))
            and valid_status(number(payload, 12, 2)) and error <= 0
            and (not still_open or (error == 0 and reason == 0)) and (reason != 0 or not flags & 8)
            and number(payload, 20, 4) <= number(payload, 16, 4) and sent[3] <= sent[0]
            and received[3] <= received[0] and max(sent + received) <= MOST_COUNTED
            and (opened or (sent[0] == 0 and received[0] == 0))
            and not any(payload[96:]))


def valid_websocket(event: dict, payload: bytes) -> bool:
    if event["type"] == "websocket_recorder":
        return valid_recorder(event, payload)
    if not valid_request_child(event, payload) or event["request_id"] == "0":
        return False
    has_artifact = event["artifact_id"] != "0"
    if event["type"] == "websocket_messages":
        return valid_messages(payload, has_artifact)
    return not has_artifact and (valid_opened if event["type"] == "websocket_opened" else valid_closed)(payload)
