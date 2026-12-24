"""Request, response, header and cookie records (protocol/native-network-v3.md)."""


TOKEN_CHARACTERS = frozenset(b"abcdefghijklmnopqrstuvwxyz0123456789!#$%&'*+-.^_`|~")


REQUEST_DIGEST_LIMIT = 4 * 1024 * 1024


def valid_request_child(event: dict, payload: bytes, versions: tuple = (1,)) -> bool:
    """Envelope shared by request_body and request_target (native-network-v2.md)."""
    return (event["protocol_version"] == 3 and event["category"] == "network"
            and event["flags"] == 0 and not event["payload_truncated"] and len(payload) == 128
            and payload[0] in versions and payload[1:4] == bytes((0, 128, 0))
            and all(event[key] != "0" for key in ("session_id", "sequence_number",
                                                  "parent_event_id"))
            and int(event["parent_event_id"]) < int(event["sequence_number"])
            and 1 <= event["process_id"] <= 0xFFFFFFFF and event["navigation_id"] == "0"
            and event["status_code"] == 0 and event["error_code"] == 0
            and event["encoded_data_length"] == "0" and event["decoded_body_length"] == "0"
            and event["resource_type"] == 0)


def valid_request_target(event: dict, payload: bytes) -> bool:
    length = int.from_bytes(payload[4:8], "little")
    prefix = min(length, 116)
    retention, has_artifact = payload[9], event["artifact_id"] != "0"
    # Version 2 byte 9 says where bytes past the prefix went; version 1 has none.
    retention_valid = (retention == 0 and not has_artifact) if payload[0] == 1 else (
        retention <= 5 and (retention == 0) != (length > 116) and (retention == 1) == has_artifact)
    return (valid_request_child(event, payload, (1, 2)) and retention_valid
            and payload[8] <= 4 and 0 not in payload[12:12 + prefix]
            and not any(payload[12 + prefix:]))


# Older sessions only: request body payload v1 and response body payloads v1
# and v2 kept at most this prefix.
RESPONSE_CAPTURE_BYTES = 16 * 1024 * 1024


def request_body_fields_valid(payload: bytes) -> bool:
    """Fields both request_body versions lay out the same way."""
    kind, state, flags, type_length = payload[4], payload[5], payload[6], payload[7]
    body_length = int.from_bytes(payload[8:16], "little")
    captured = int.from_bytes(payload[16:24], "little")
    elements = int.from_bytes(payload[24:28], "little")
    content_type = payload[64:128]
    type_present, type_omitted = bool(flags & 16), bool(flags & 32)
    media = content_type[:type_length]
    return not (kind > 6 or not 1 <= state <= 13 or any(payload[28:32])
                or type_length > 64 or (type_present and type_omitted)
                or type_present != (type_length != 0) or any(content_type[type_length:])
                or (type_present and (media.count(b"/") != 1 or media.startswith(b"/")
                                      or media.endswith(b"/")
                                      or any(b not in TOKEN_CHARACTERS and b != 0x2F
                                             for b in media)))
                or captured > body_length or (kind == 5 and elements < 2))


def valid_request_body_v1(event: dict, payload: bytes) -> bool:
    """Version 1 rules from native-network-v2.md, kept for older sessions."""
    kind, state, flags = payload[4], payload[5], payload[6]
    body_length = int.from_bytes(payload[8:16], "little")
    captured = int.from_bytes(payload[16:24], "little")
    elements = int.from_bytes(payload[24:28], "little")
    digest = payload[32:64]
    content, has_digest, size_limit = bool(flags & 1), bool(flags & 2), bool(flags & 4)
    partial = bool(flags & 8)
    if flags & ~0x7F:
        return False
    is_bytes, is_none = kind == 1, kind == 0
    readable = kind in (2, 3, 4, 5)
    if flags & 64:
        # A body whose file, blob or stream parts the browser read (native-network-v3.md).
        exact, retained = state in (2, 4, 5), state in (4, 5)
        if (not content or not readable or partial == exact
                or (event["artifact_id"] != "0") != retained or (not retained and captured)
                or has_digest != any(digest) or (kind == 5 and elements < 2)
                or (kind == 4 and elements != 1)):
            return False
        return {
            2: has_digest and not size_limit and body_length == 0,
            4: has_digest and not size_limit and 0 < body_length <= RESPONSE_CAPTURE_BYTES
            and captured == body_length,
            5: not has_digest and size_limit and body_length > RESPONSE_CAPTURE_BYTES
            and captured == RESPONSE_CAPTURE_BYTES,
            8: not has_digest and not size_limit,
            10: not has_digest and not size_limit,
            12: not has_digest and not size_limit,
        }.get(state, False)
    if state in (12, 13):
        return False
    if ((has_digest and (not is_bytes or size_limit or body_length > REQUEST_DIGEST_LIMIT))
            or (not has_digest and any(digest))
            or (size_limit and (not is_bytes or body_length <= REQUEST_DIGEST_LIMIT))
            or (is_bytes and state != 11 and has_digest == size_limit)
            or (state == 11 and (has_digest or size_limit))
            or partial != (not is_none and not is_bytes) or is_none != (state == 1)
            or (is_none and (elements or body_length)) or (not is_none and not elements)
            or (kind == 5 and elements < 2)):
        return False
    retained = state in (4, 5)
    if (event["artifact_id"] != "0") != retained or (not retained and captured):
        return False
    return {
        1: True,
        2: is_bytes and body_length == 0,
        3: not content and (not is_bytes or body_length != 0),
        4: content and is_bytes and body_length != 0 and captured == body_length,
        5: content and is_bytes and 0 < captured < body_length,
        6: content and not is_none and not is_bytes,
        7: content and ((is_bytes and body_length != 0) or readable),
        8: content and ((is_bytes and body_length != 0) or readable),
        9: content and ((is_bytes and body_length != 0) or readable),
        10: content and ((is_bytes and body_length != 0) or readable),
        11: True,
    }[state]


def valid_request_body_v2(event: dict, payload: bytes) -> bool:
    """Version 2 rules from native-network-v3.md: every body is read and hashed whole."""
    kind, state, flags = payload[4], payload[5], payload[6]
    body_length = int.from_bytes(payload[8:16], "little")
    captured = int.from_bytes(payload[16:24], "little")
    elements = int.from_bytes(payload[24:28], "little")
    digest = payload[32:64]
    content, has_digest, partial = bool(flags & 1), bool(flags & 2), bool(flags & 8)
    credential = bool(flags & 0x80)
    is_bytes, is_none, unknown = kind == 1, kind == 0, kind == 6
    retained = state == 4
    # Retired: nothing is truncated, budgeted or too large to hash.
    if (flags & 4 or state in (5, 10) or has_digest != any(digest)
            or (event["artifact_id"] != "0") != retained or (not retained and captured)
            or is_none != (state == 1) or (is_none and (credential or elements or body_length))
            or (not is_none and not elements) or (kind == 4 and elements != 1)):
        return False
    if flags & 64:
        exact = state in (2, 3, 4)
        if unknown or is_none or has_digest != exact or partial != (not exact and not is_bytes):
            return False
        if not content:
            # A Metadata only session hashes in-memory bodies and keeps no bytes.
            return state == 3 and is_bytes and not credential and body_length != 0
        return {
            2: body_length == 0,
            4: body_length != 0 and captured == body_length,
            8: True,
            12: True,
            13: True,
        }.get(state, False)
    if (has_digest != (state == 2) or partial != (not is_none and not is_bytes)
            or state in (4, 12, 13) or (not content and credential != (state == 11))):
        return False
    return {
        1: True,
        2: is_bytes and body_length == 0,
        3: not content and (not is_bytes or body_length != 0),
        6: content and not is_bytes,
        7: content and not unknown and (not is_bytes or body_length != 0),
        8: content and not unknown and (not is_bytes or body_length != 0),
        9: content and not unknown and (not is_bytes or body_length != 0),
        11: not content,
    }.get(state, False)


def valid_request_body(event: dict, payload: bytes) -> bool:
    """Every state rule of the request_body payload, mirrored from the C++ core."""
    if not valid_request_child(event, payload, (1, 2)) or not request_body_fields_valid(payload):
        return False
    if payload[0] == 1:
        return valid_request_body_v1(event, payload)
    return valid_request_body_v2(event, payload)


def valid_response_body(event: dict, payload: bytes) -> bool:
    """Every rule of the native-network-v3.md response_body record, mirrored from the C++ core."""
    if not valid_request_child(event, payload, (1, 2, 3, 4)):
        return False
    state, flags, type_length, coding_count = payload[4], payload[5], payload[6], payload[7]
    # Version 2 adds bit 7, snapshots withheld by a byte bound. Version 3 keeps
    # every body whole and every media type: states 2, 9 and 12 are older only.
    # Version 4 adds state 14, a body Chromium's ORB kept from the page.
    known = 0x7F if payload[0] == 1 else 0xFF
    limited = payload[0] < 3
    body_length = int.from_bytes(payload[8:16], "little")
    captured = int.from_bytes(payload[16:24], "little")
    codings, partial_index = payload[24:28], int.from_bytes(payload[28:30], "little")
    digest, content_type = payload[32:64], payload[64:128]
    media = content_type[:type_length]
    type_present = bool(flags & 0x40)
    if (not 1 <= state <= 14 or flags & ~known or any(payload[30:32]) or type_length > 64
            or type_present != (type_length != 0) or any(content_type[type_length:])
            or (type_present and (media.count(b"/") != 1 or media.startswith(b"/")
                                  or media.endswith(b"/")
                                  or any(b not in TOKEN_CHARACTERS and b != 0x2F for b in media)))
            or coding_count > 4 or (flags & 0x10 and coding_count != 4)):
        return False
    for index, coding in enumerate(codings):
        if (coding == 0 or (coding > 7 and coding != 15)) if index < coding_count else coding:
            return False
    retained = captured != 0
    whole = min(body_length, RESPONSE_CAPTURE_BYTES) if limited else body_length
    if (captured > body_length or (event["artifact_id"] != "0") != retained
            or any(digest) != retained or (flags & 1 and not retained)
            or (partial_index != 0) != (state == 3)
            or (flags & 0x20 and state not in (1, 2, 6))):
        return False
    return {
        1: body_length != 0 and captured == body_length,
        2: limited and body_length > RESPONSE_CAPTURE_BYTES and captured == RESPONSE_CAPTURE_BYTES,
        3: body_length != 0 and captured == whole,
        4: not retained or captured == whole,
        5: not retained or captured == whole,
        6: body_length == 0,
        7: body_length == 0,
        8: body_length == 0,
        9: limited and body_length == 0,
        10: not retained,
        11: not retained,
        12: limited and not retained,
        13: not limited and not retained,
        14: payload[0] >= 4 and not retained,
    }[state]


# Version 2 retains a block or cookie list of any length, so its
# not_captured_block_limit is only a length past the 32-bit field; version 1
# had a 320 KiB block and 2 MiB list limit.
HEADER_BLOCK_LIMIT_V1 = 320 * 1024


LENGTH_UNREPRESENTABLE = 0xFFFFFFFF


def too_long(version: int, length: int, v1_limit: int) -> bool:
    return length > v1_limit if version == 1 else length == LENGTH_UNREPRESENTABLE


def valid_header_block(event: dict, payload: bytes) -> bool:
    """Every rule of the native-network-v3.md header record, mirrored from the C++ core."""
    if not valid_request_child(event, payload, (1, 2)):
        return False

    def at(offset: int, size: int) -> int:
        return int.from_bytes(payload[offset:offset + size], "little")

    source, state, policy, family = payload[4], payload[5], payload[6], payload[7]
    count, length, status, port = at(8, 4), at(12, 4), at(20, 2), at(22, 2)
    address, digest = payload[24:40], payload[48:80]
    if not 1 <= state <= 8 or any(payload[44:48]) or any(payload[80:]):
        return False
    addressed = family != 0
    if event["type"] == "response_headers":
        if policy != 0:
            return False
        if source in (1, 2):
            if status > 999 or 0 < status < 100 or (source == 2 and addressed):
                return False
        elif source != 3 or status != 103 or addressed:
            return False
    elif (status != 0 or addressed
          or (source == 1 and not 1 <= policy <= 8)
          or (source != 1 and (source != 2 or policy != 0))):
        return False
    if (family not in (0, 4, 6) or (not addressed and (port or any(address)))
            or (family == 4 and any(address[4:]))):
        return False
    empty, limited = state == 3, state == 4
    if ((count == 0) != empty or (length == 0) != empty or length < 5 * count
            or limited != too_long(payload[0], length, HEADER_BLOCK_LIMIT_V1)
            or (not any(digest)) != limited):
        return False
    return (event["artifact_id"] != "0") == (state in (1, 2))


COOKIE_LIST_LIMIT_V1 = 2 * 1024 * 1024


def valid_cookie_list(event: dict, payload: bytes) -> bool:
    """The native-network-v3.md cookie_list record, mirrored from the C++ core."""
    if not valid_request_child(event, payload, (1, 2)):
        return False

    def at(offset: int, size: int) -> int:
        return int.from_bytes(payload[offset:offset + size], "little")

    direction, state = payload[4], payload[5]
    count, blocked, length = at(8, 4), at(12, 4), at(16, 4)
    digest = payload[32:64]
    if (direction not in (1, 2) or not 1 <= state <= 8 or any(payload[6:8])
            or any(payload[28:32]) or any(payload[64:]) or blocked > count):
        return False
    empty, limited = state == 3, state == 4
    if ((count == 0) != empty or (length == 0) != empty
            or (not empty and length < 16 + 64 * count)
            or limited != too_long(payload[0], length, COOKIE_LIST_LIMIT_V1)
            or (not any(digest)) != limited):
        return False
    return (event["artifact_id"] != "0") == (state in (1, 2))


def valid_script_cookie(event: dict, payload: bytes) -> bool:
    """The native-network-v3.md script_cookie renderer record."""
    if not (event["protocol_version"] == 3 and event["category"] == "network"
            and event["flags"] == 0 and not event["payload_truncated"] and len(payload) == 128
            and payload[0] in (1, 2, 3) and payload[1:4] == bytes((0, 128, 0))
            and event["session_id"] != "0" and event["sequence_number"] != "0"
            and 1 <= event["process_id"] <= 0xFFFFFFFF
            and all(event[key] == "0" for key in ("parent_event_id", "request_id", "artifact_id",
                                                  "navigation_id", "encoded_data_length",
                                                  "decoded_body_length"))
            and event["status_code"] == 0 and event["error_code"] == 0
            and event["resource_type"] == 0):
        return False

    def at(offset: int, size: int) -> int:
        return int.from_bytes(payload[offset:offset + size], "little")

    api, flags = payload[4], payload[5]
    count, name_length, value_length, string_length = at(8, 4), at(12, 4), at(16, 4), at(20, 4)
    kind, frame_flags, combinator, script_id = payload[24], payload[25], at(26, 2), at(28, 4)
    stack, value_digest, prefix = payload[40:72], payload[72:104], payload[104:128]
    version = payload[0]
    if not 1 <= api <= 6 or flags & ~(0x1F if version == 3 else 0x0F) or payload[7] or count == 0:
        return False
    # Version 2 byte 6: the isolate's stack thread, 0 when none was named
    # (then no frame or stack), 2 to 4 with the worker's context ID as frame_id.
    thread = payload[6]
    if version == 1 and thread != 0:
        return False
    if thread > 4 or (thread == 0 and version >= 2 and flags & 6) or (
            thread >= 2 and event["frame_id"] == "0"):
        return False
    # Version 3: a document.cookie read is a nameless read record (bit 4),
    # whose offset 16 counts unrecorded names, or one name it returned; a
    # name that did not fit the table is counted, never recorded alone.
    read_record = bool(flags & 16)
    if read_record and (api != 2 or name_length != 0):
        return False
    if version == 3 and api == 2 and not read_record and (flags & 8 or string_length < name_length):
        return False
    write = api in (1, 3, 6)
    truncated = name_length > 24
    if truncated != bool(flags & 1) or (not truncated and any(prefix[name_length:])):
        return False
    if write:
        if count != 1 or not any(value_digest) or flags & 8:
            return False
    elif (value_length != 0 and not read_record) or any(value_digest):
        return False
    if api == 1:
        if string_length < name_length + value_length:
            return False
    elif api != 2 and string_length != 0:
        return False
    framed = kind in (1, 2) and script_id != 0 and combinator == 0 and not frame_flags & ~0x03
    recorded, stacked = bool(flags & 2), bool(flags & 4)
    if not framed if recorded else any(payload[24:40]):
        return False
    return stacked == any(stack) and (not stacked or recorded)
