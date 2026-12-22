"""JavaScript dispatch, invocation and compiled script records."""


def valid_js_dispatch(event: dict, payload: bytes) -> bool:
    """Rules of protocol/native-js-dispatch-v1.md, shared with C++, Rust and JS."""
    if (event["protocol_version"] != 3 or event["category"] != "vm" or event["flags"] != 0
            or event["payload_truncated"] or len(payload) != 128
            or any(event[key] == "0" for key in (
                "session_id", "sequence_number", "monotonic_time_ns", "frame_id"))
            or any(event[key] != "0" for key in (
                "artifact_id", "parent_event_id", "navigation_id", "request_id"))
            or not 1 <= event["process_id"] <= 0xFFFFFFFF
            or not 1 <= event["thread_id"] <= 0xFFFFFFFF):
        return False

    def at(offset: int, size: int) -> int:
        return int.from_bytes(payload[offset:offset + size], "little")

    shape, kind, slot, flags = payload[4], payload[5], payload[6], payload[7]
    selector, activation, parent = at(20, 4), at(36, 4), at(40, 4)
    handler = (at(24, 4), at(28, 4), at(32, 4))
    # Version 4 added the realm at 88 and its owner at 80; earlier versions left
    # them zero. Version 3 added shapes 3 (indexed read) and 4 (if ladder).
    # Versions 2 and later have a u32 site ordinal at 44 and any one-byte slot.
    # Version 1, from earlier builds, had 8 slots and u16 indexes below 64 and 256.
    version, owner, realm = at(0, 2), at(80, 8), payload[88]
    if version == 4:
        # A dedicated worker names its creator, a worklet may, and a document,
        # shared worker or service worker never does.
        context = realm in (5, 6) or (owner != 0 if realm == 2 else realm in (1, 3, 4) and owner == 0)
    else:
        context = realm == 0 and owner == 0
    if (version not in (1, 2, 3, 4) or not context or at(2, 2) != 128
            or not 1 <= shape <= (4 if version >= 3 else 2) or not 1 <= kind <= 9
            or (version == 1 and (slot >= 8 or at(44, 2) >= 64 or at(46, 2) >= 256))
            or flags & ~0x0F or at(8, 4) == 0 or at(16, 4) == 0
            or at(12, 4) >= at(16, 4) or activation == 0 or any(payload[89:])):
        return False
    if (kind == 7 and selector > 1) or (kind not in (1, 7) and selector != 0):
        return False
    if flags & 0x08:
        if shape not in (2, 3) or handler[0] == 0 or handler[1] >= handler[2]:
            return False
    elif any(handler):
        return False
    return parent == 0 or (parent < activation and not flags & 0x06)


def valid_invocation_context(state: int, invocation_id: int) -> bool:
    """A consumer record's JavaScript invocation context: protocol/native-js-invocation-v1.md."""
    return state <= 3 and (state == 2) == (invocation_id != 0)


def invocation_envelope(event: dict, payload: bytes) -> bool:
    return not (event["protocol_version"] != 3 or event["category"] != "vm" or event["flags"] != 0
                or event["payload_truncated"] or len(payload) != 128
                or any(event[key] == "0" for key in (
                    "session_id", "sequence_number", "monotonic_time_ns"))
                or any(event[key] != "0" for key in (
                    "artifact_id", "parent_event_id", "navigation_id"))
                or not 1 <= event["process_id"] <= 0xFFFFFFFF
                or not 1 <= event["thread_id"] <= 0xFFFFFFFF)


def valid_value_kind(kind: int, low32: int) -> bool:
    return 1 <= kind <= 14 and (kind == 1 or (low32 <= 1 if kind == 7 else low32 == 0))


def valid_js_invocation(event: dict, payload: bytes) -> bool:
    """Rules of protocol/native-js-invocation-v1.md, shared with C++, Rust and JS."""
    if not invocation_envelope(event, payload):
        return False

    def at(offset: int, size: int) -> int:
        return int.from_bytes(payload[offset:offset + size], "little")

    # Version 2 records every call of every site with u32 ordinals: byte 4 is
    # zero and the u32 slot is at 112 (start) or 72 (settle). Version 1, from
    # earlier builds, had 8 one-byte slots and sampled indexes.
    version = at(0, 2)
    if version not in (1, 2) or at(2, 2) != 128:
        return False
    v1 = version == 1

    def reserved_from(wide: int) -> int | None:
        if v1:
            return wide if payload[4] < 8 else None
        return wide + 4 if payload[4] == 0 else None

    kind = event["type"]
    if kind == "js_invocation_request":
        state = payload[4]
        return (event["request_id"] != "0" and int(event["request_id"]) <= 0xFFFFFFFF
                and state in (2, 3) and valid_invocation_context(state, at(8, 4))
                and (not v1 or (at(12, 2) < 256 and at(14, 2) == 0))
                and not any(payload[5:8]) and not any(payload[16:]))
    if event["frame_id"] == "0" or event["request_id"] != "0":
        return False
    if kind == "js_invocation_start":
        reserved = reserved_from(112)
        flags, argc = payload[5], at(6, 2)
        invocation, parent = at(20, 4), at(24, 4)
        if (reserved is None or (v1 and (at(28, 2) >= 64 or at(30, 2) >= 256))
                or flags & ~0x03 or at(8, 4) == 0 or at(16, 4) == 0
                or at(12, 4) >= at(16, 4) or invocation == 0 or at(104, 8) == 0
                or any(payload[reserved:])):
            return False
        if parent != 0 and (parent >= invocation or flags & 0x01):
            return False
        if bool(flags & 0x02) != (argc > 8):
            return False
        for index in range(8):
            arg_kind, low32 = payload[32 + index], at(40 + 4 * index, 4)
            if index < argc:
                if not valid_value_kind(arg_kind, low32):
                    return False
            elif arg_kind or low32:
                return False
        return True
    # js_invocation_settle
    reserved = reserved_from(72)
    outcome, via, value_kind = payload[5], payload[6], payload[7]
    length, state, encoding, flags = at(12, 4), payload[16], payload[17], payload[18]
    byte_length, rolling = at(20, 4), at(24, 8)
    fulfilled, rejected = outcome == 1, outcome == 2
    if (reserved is None or not (fulfilled or rejected) or not 1 <= value_kind <= 14
            or at(8, 4) == 0 or at(64, 8) == 0 or payload[19] != 0 or flags & ~0x01
            or any(payload[reserved:])):
        return False
    if not ((via == 1 and fulfilled) or (via == 2 and rejected) or via == 3):
        return False
    is_string, is_bytes = value_kind == 3, value_kind in (12, 13)
    if length and not (is_string or is_bytes or value_kind == 11):
        return False
    if state == 1:
        return (fulfilled and byte_length <= 1 << 20
                and ((is_string and encoding == 1) or (is_bytes and encoding == 2))
                and (is_string or not flags & 0x01)
                and (not is_string or byte_length >= length)
                and (not is_bytes or byte_length == length)
                and (byte_length != 0 or rolling == 0))
    if encoding or byte_length or rolling or flags or any(payload[32:64]):
        return False
    if state == 0:
        return True
    if state == 2:
        return not (fulfilled and (is_string or is_bytes))
    if state == 3:
        return fulfilled and (is_string or is_bytes)
    if state == 4:
        return fulfilled and is_bytes
    return False


# Version 3 payload offsets: outcome 6, origin 7, world 76, fetch request 80,
# flags 88, lone surrogates 92 and 96, handler attribute 100 to 128.
_SCRIPT_UNKNOWN_FLAGS = ~((1 << 9) - 1) & 0xFFFFFFFF
# Brave's Shields injected the script; a version 4 record, and only that one.
_SCRIPT_SHIELDS_INJECTED = 1 << 8
_SCRIPT_HANDLER_FLAGS = ((1 << 6) - 1) & ~1
_SCRIPT_ERROR_TEXT = 1 << 6
_SCRIPT_TEXT_NOT_READ = 1 << 7
_SCRIPT_WASM_KIND = 6
_SCRIPT_MAX_WORLD = 0x7FFFFFFF
_SCRIPT_UNKNOWN_WORLD = 0xFFFFFFFF
# A module has origins of its own (7 to 14), and nothing else has one of them.
_SCRIPT_ORIGIN_KINDS = {
    0: range(1, 6),
    1: (1, 2),
    2: (1, 2),
    3: (1,),
    4: (3,),
    5: (1,),
    6: (1, 2, 3),
    **{origin: (_SCRIPT_WASM_KIND,) for origin in range(7, 15)},
}


def valid_script_compiled(event: dict, payload: bytes) -> bool:
    if (
        event["protocol_version"] != 3
        or event["category"] != "artifact"
        or event["flags"] != 0
        or event["payload_truncated"]
        or any(event[key] != "0" for key in ("artifact_id", "parent_event_id", "request_id"))
        or any(event[key] == "0" for key in ("session_id", "sequence_number", "monotonic_time_ns"))
        or not 1 <= event["process_id"] <= 0xFFFFFFFF
        or not 1 <= event["thread_id"] <= 0xFFFFFFFF
        or len(payload) != 128
        or int.from_bytes(payload[0:2], "little") not in (1, 2, 3, 4)
        or int.from_bytes(payload[2:4], "little") != 128
    ):
        return False
    version = payload[0]
    kind, retention, outcome, origin = payload[4], payload[5], payload[6], payload[7]
    script_id = int.from_bytes(payload[8:12], "little")
    creator, position = int.from_bytes(payload[20:24], "little"), int.from_bytes(payload[72:76], "little")
    length = int.from_bytes(payload[32:40], "little")
    digest_is_zero = not any(payload[40:72])
    # Version 1 did not hash past 16 MiB and had a source budget (5) and a size
    # limit (6); versions 2 and 3 hash every source and name a transfer backlog (8).
    limited = version == 1
    limit = 16 * 1024 * 1024
    known = range(1, 8) if limited else (1, 2, 3, 4, 7, 8)
    if retention == 6:
        source_valid = length > limit and digest_is_zero
    elif retention == 7:
        source_valid = digest_is_zero
    else:
        source_valid = length != 0 and not digest_is_zero and (not limited or length <= limit)
    if not (
        1 <= kind <= _SCRIPT_WASM_KIND
        and retention in known
        and source_valid
        and int.from_bytes(payload[24:32], "little") != 0
        and (creator != 0 or position == 0)
    ):
        return False
    tail = payload[76:128]
    if version < 3:
        # Versions 1 and 2 recorded only compiles that succeeded, and only eval
        # and Function text had a creator.
        return (
            kind <= 5
            and outcome == 0
            and origin == 0
            and script_id != 0
            and (kind >= 4 or (creator == 0 and position == 0))
            and not any(tail)
        )
    flags = int.from_bytes(payload[88:92], "little")
    surrogate_count = int.from_bytes(payload[92:96], "little")
    first_surrogate = int.from_bytes(payload[96:100], "little")
    name = payload[100:128]
    name_length = name.index(0) if 0 in name else len(name)
    handler = origin == 4
    surrogates = bool(flags & 1)
    wasm = kind == _SCRIPT_WASM_KIND
    world = int.from_bytes(payload[76:80], "little")
    return (
        outcome <= (4 if wasm else 3)
        and origin <= 14
        and kind in _SCRIPT_ORIGIN_KINDS[origin]
        and (kind not in (4, 5) or origin == 0)
        and bool(flags & _SCRIPT_SHIELDS_INJECTED) == (version == 4)
        and (not flags & _SCRIPT_SHIELDS_INJECTED or not wasm)
        # A world is a small non-negative number, or unknown.
        and (world == _SCRIPT_UNKNOWN_WORLD or world <= _SCRIPT_MAX_WORLD)
        # The surrogates are three bytes each and they, and the units before
        # the first, fit inside the text. A module's bytes have none.
        and (not surrogates or (not wasm and first_surrogate + 3 * surrogate_count <= length))
        # An error text goes with a module outcome that has one.
        and (not flags & _SCRIPT_ERROR_TEXT or (wasm and 1 <= outcome <= 3))
        # An unread text is a script's, and nothing was kept or hashed.
        and (not flags & _SCRIPT_TEXT_NOT_READ or (not wasm and retention == 7))
        # Only a compile that produced a script has a V8 script ID.
        and ((outcome == 0) == (script_id != 0))
        and (int.from_bytes(payload[80:88], "little") == 0 or origin == 1)
        and not flags & _SCRIPT_UNKNOWN_FLAGS
        # The surrogate count and the first index are the flag's evidence.
        and (surrogate_count != 0 if surrogates else surrogate_count == 0 and first_surrogate == 0)
        # The handler fields belong to a handler and to nothing else.
        and (
            (name_length != 0 and not any(name[name_length:]))
            if handler
            else name_length == 0 and not flags & _SCRIPT_HANDLER_FLAGS
        )
    )
