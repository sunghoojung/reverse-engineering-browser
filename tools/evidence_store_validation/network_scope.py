"""Capture exclusions, memory-cache reuses and the tab records that place a request."""

from evidence_store_validation.schema import EXCLUSION_CLASSES, LOADER_KINDS


# A CORS preflight (loader kind 11) names the request_started of the request it
# was sent for, which came before it, and no renderer record.
def valid_loader_kind(event: dict) -> bool:
    kind = event["loader_kind"]
    return (isinstance(kind, int) and not isinstance(kind, bool) and event["category"] == "network"
            and kind in LOADER_KINDS.get(event["type"], ())
            and (kind != 11 or event["request_id"] != "0" and event["initiator_process_id"] == 0
                 and event["initiator_request_id"] == 0
                 and 0 < int(event["parent_event_id"]) < int(event["sequence_number"])))


def valid_capture_exclusion(event: dict, payload: bytes) -> bool:
    if (event["protocol_version"] != 3 or event["category"] != "network" or event["flags"] != 0
            or len(payload) != 16 or payload[:4] != bytes((1, 0, 16, 0)) or any(payload[5:8])
            or payload[4] not in EXCLUSION_CLASSES or not any(payload[8:16])):
        return False
    zero = ("navigation_id", "frame_id", "artifact_id", "parent_event_id", "request_id",
            "browser_context_id_high", "browser_context_id_low", "encoded_data_length",
            "decoded_body_length")
    return (all(event[key] != "0" for key in ("session_id", "sequence_number"))
            and all(event[key] == "0" for key in zero) and event["process_id"] != 0
            and event["tab_id"] == 0 and event["status_code"] == 0 and event["error_code"] == 0
            and event["resource_type"] == 0 and event["initiator_request_id"] == 0
            and (payload[4] not in (64, 66, 67, 69, 72, 73, 74) or event["initiator_process_id"] == 0)
            and (payload[4] not in (70, 71) or event["initiator_process_id"] != 0))


# protocol/native-network-v3.md memory_cache_reuse, shared with include/reb/network_scope.hpp.
def valid_memory_cache_reuse(event: dict, payload: bytes) -> bool:
    if (event["protocol_version"] != 3 or event["category"] != "network" or event["flags"] != 0
            or len(payload) != 128 or payload[0] not in (1, 2) or payload[1:4] != bytes((0, 128, 0))):
        return False
    resource_type, flags, length = payload[4], payload[5], payload[6]
    # Version 2 bit 2: the initiator fields name the reused response's request
    # in the same renderer; static data has none.
    named = bool(flags & 4)
    if flags & ~(7 if payload[0] == 2 else 3) or (named and flags & 1):
        return False
    source = ((event["initiator_process_id"] == event["process_id"] and event["initiator_request_id"] != 0)
              if named else event["initiator_request_id"] == 0 and event["initiator_process_id"] == 0)
    zero = ("navigation_id", "artifact_id", "parent_event_id", "browser_context_id_high",
            "browser_context_id_low", "encoded_data_length")
    return (1 <= resource_type <= 15 and source and length <= 120 and payload[7] == 0
            and (not flags & 2 or length == 120)
            and all(0x21 <= byte <= 0x7E for byte in payload[8:8 + length])
            and not any(payload[8 + length:])
            and all(event[key] != "0" for key in ("session_id", "sequence_number"))
            and all(event[key] == "0" for key in zero) and event["process_id"] != 0
            and not event["decoded_body_length"].startswith("-") and event["status_code"] >= 0
            and event["error_code"] == 0 and event["resource_type"] == 0
            and event.get("scheme_class", 0) != 0 and event.get("loader_kind", 0) in LOADER_KINDS["memory_cache_reuse"])


def quiet_tab_envelope(event: dict, request_fields: bool = False) -> bool:
    zero = ("navigation_id", "artifact_id", "encoded_data_length", "decoded_body_length",
            *(() if request_fields else ("request_id", "browser_context_id_high", "browser_context_id_low")))
    return (event["protocol_version"] == 3 and event["category"] == "network" and event["flags"] == 0
            and "scheme_class" not in event and "loader_kind" not in event
            and all(event[key] != "0" for key in ("session_id", "sequence_number"))
            and all(event[key] == "0" for key in zero) and event["process_id"] != 0
            and event["status_code"] == 0 and event["error_code"] == 0 and event["resource_type"] == 0)


def names_browser_record(event: dict) -> bool:
    return (event["initiator_process_id"] == 0 and event["initiator_request_id"] == 0
            and event["request_id"] != "0"
            and (event["browser_context_id_high"] != "0" or event["browser_context_id_low"] != "0"))


# protocol/native-network-v3.md request_tab_link.
def names_linked_record(event: dict) -> bool:
    renderer = (event["initiator_process_id"] != 0 and event["request_id"] == "0"
                and event["browser_context_id_high"] == "0" and event["browser_context_id_low"] == "0")
    return (quiet_tab_envelope(event, True) and event["parent_event_id"] != "0"
            and (renderer or names_browser_record(event)))


def valid_tab_set(event: dict, payload: bytes) -> bool:
    if len(payload) != 128 or not quiet_tab_envelope(event):
        return False
    part = int.from_bytes(payload[6:8], "little")
    total = int.from_bytes(payload[16:20], "little")
    count = int.from_bytes(payload[20:22], "little")
    tabs = [int.from_bytes(payload[24 + 4 * i:28 + 4 * i], "little") for i in range(26)]
    used = tabs[:count]
    return (payload[:4] == bytes((1, 0, 128, 0)) and payload[4] in (17, 18, 19) and payload[5] in (0, 1)
            and any(payload[8:16]) and not any(payload[22:24]) and total > 0
            and part < -(-total // 26) and count == min(26, total - part * 26)
            and all(used) and used == sorted(set(used)) and not any(tabs[count:])
            and event["tab_id"] == tabs[0]
            and event["initiator_process_id"] == 0 and event["initiator_request_id"] == 0
            and (part == 0) == (event["parent_event_id"] == "0"))


def valid_request_tab_link(event: dict, payload: bytes) -> bool:
    if len(payload) != 24 or not names_linked_record(event):
        return False
    count = int.from_bytes(payload[16:20], "little")
    return (payload[:4] == bytes((1, 0, 24, 0)) and 1 <= payload[4] <= 5 and not any(payload[5:8])
            and any(payload[8:16]) and count > 0 and not any(payload[20:24])
            and (count == 1) == (event["tab_id"] != 0))


def valid_request_extension_link(event: dict, payload: bytes) -> bool:
    if len(payload) != 40 or not names_linked_record(event):
        return False
    return (payload[:4] == bytes((1, 0, 40, 0)) and payload[4] in (4, 6, 11, 17, 18, 19)
            and not any(payload[5:8]) and all(ord("a") <= byte <= ord("p") for byte in payload[8:40])
            and event["tab_id"] == 0 and names_browser_record(event) == (payload[4] in (4, 6, 11)))
