// Emits the real native payload encoders through the production core JSON writer.
// Authored test observations, not evidence of a running Brave/V8 build. Cases
// named indirect-* emit a call_indirect observation instead of a br_table one.
#include <bit>
#include <cassert>
#include <cstddef>
#include <cstdint>
#include <iostream>
#include <limits>
#include <string_view>

#include "../browser/integration/brave/overlay/components/reverse_engineering_browser/common/native_wasm_dispatch.h"
#include "reb/broker_refusal.hpp"
#include "reb/event.hpp"
#include "reb/wasm_dispatch.hpp"

int main(int argc, char** argv) {
  std::string_view mode = "default";
  if (argc == 3 && std::string_view(argv[1]) == "--case")
    mode = argv[2];
  else if (argc != 1)
    return 2;
  reb::NativeProbeEvent native;
  native.header.category = reb::NativeProbeCategory::kVm;
  native.header.type = reb::NativeProbeType::kWasmDispatchObservation;
  native.header.payload_size = 128;
  native.header.session_id = 101;
  native.header.frame_id = 103;
  native.header.sequence_number = 104;
  native.header.artifact_id = 107;
  native.header.process_id = 3;
  native.header.thread_id = 4;
  native.header.monotonic_time_ns = 55;
  reb::NativeWasmDispatchObservationPayload payload;
  payload.module_byte_offset = 47;
  payload.selector = std::numeric_limits<std::uint32_t>::max();
  payload.table_count = 2;
  bool syntactically_valid = true;
  if (mode == "default") {
  } else if (mode == "arm")
    payload.selector = 0;
  else if (mode == "wide-identities") {
    native.header.session_id = native.header.sequence_number = native.header.monotonic_time_ns =
        native.header.frame_id = native.header.artifact_id =
            std::numeric_limits<std::uint64_t>::max();
    // The widest producer process ID; the next is the broker's own.
    native.header.process_id = reb::kBrokerProcessId - 1;
    native.header.thread_id = std::numeric_limits<std::uint32_t>::max();
  } else if (mode == "function")
    payload.function_index = 1;
  else if (mode == "count")
    payload.table_count = 3;
  else if (mode == "offset")
    payload.module_byte_offset = 46;
  else if (mode == "reserved") {
    payload.reserved[0] = std::byte{1};
    syntactically_valid = false;
  } else if (mode == "version") {
    payload.protocol_version = 4;
    syntactically_valid = false;
  } else if (mode == "caller-same-instance") {
    // Function 0 is the only function in the golden module, and a real caller.
    payload.protocol_version = 3;
    payload.caller_kind = reb::kWasmDirectCallerSameInstance;
    payload.caller_function_index = 0;
  } else if (mode == "caller-unknown") {
    payload.protocol_version = 3;
    payload.caller_kind = reb::kWasmDirectCallerUnknown;
    payload.caller_function_index = 0;
  } else if (mode == "caller-unknown-index") {
    payload.protocol_version = 3;
    payload.caller_kind = reb::kWasmDirectCallerUnknown;
    payload.caller_function_index = 1;
    syntactically_valid = false;
  } else if (mode == "caller-kind") {
    payload.protocol_version = 3;
    payload.caller_kind = 2;
    syntactically_valid = false;
  } else if (mode == "caller-v2") {
    // Version 2 reserved the caller bytes. A caller there is not a host caller.
    payload.caller_kind = reb::kWasmDirectCallerSameInstance;
    syntactically_valid = false;
  } else if (mode == "legacy-v1") {
    // Version 1 reserved the invocation context bytes and still decodes.
    payload.protocol_version = 1;
  } else if (mode == "invocation") {
    payload.js_invocation_state = 2;
    payload.js_invocation_id = 7;
  } else if (mode == "invocation-legacy") {
    payload.protocol_version = 1;
    payload.js_invocation_state = 2;
    payload.js_invocation_id = 7;
    syntactically_valid = false;
  } else if (mode == "invocation-mismatch") {
    payload.js_invocation_state = 2;
    syntactically_valid = false;
  } else if (mode == "size") {
    payload.payload_size = 127;
    syntactically_valid = false;
  } else if (mode == "truncated") {
    native.header.payload_size = 127;
    syntactically_valid = false;
  } else if (mode == "sample-index") {
    payload.sample_index = 0xffffffffU;
    syntactically_valid = false;
  } else if (mode == "flags") {
    native.header.flags = 1;
    syntactically_valid = false;
  } else if (mode == "parent") {
    native.header.parent_event_id = 9;
    syntactically_valid = false;
  } else if (mode == "identity") {
    native.header.artifact_id = 0;
    syntactically_valid = false;
  } else if (mode == "envelope-version") {
    native.header.protocol_version = 2;
    syntactically_valid = false;
  } else if (mode == "big-endian")
    syntactically_valid = false;
  else if (!mode.starts_with("indirect-"))
    return 2;
  native.inline_payload = reb::EncodeNativeWasmDispatchObservationPayload(payload);
  if (mode.starts_with("indirect-")) {
    // INDIRECT_MODULE in vm_opcode_native_wasm/tests.rs: function 1, table 0, offset 94.
    native.header.type = reb::NativeProbeType::kWasmIndirectObservation;
    reb::NativeWasmIndirectObservationPayload indirect;
    indirect.function_index = 1;
    indirect.module_byte_offset = 94;
    indirect.slot = 1;
    indirect.callee_function_index = 2;
    indirect.resolution = static_cast<std::uint32_t>(reb::NativeWasmIndirectResolution::kResolved);
    const auto kind = mode.substr(9);
    if (kind == "resolved") {
    } else if (kind == "out-of-bounds") {
      indirect.slot = std::numeric_limits<std::uint32_t>::max();
      indirect.callee_function_index = 0;
      indirect.resolution =
          static_cast<std::uint32_t>(reb::NativeWasmIndirectResolution::kOutOfBounds);
    } else if (kind == "wide-identities") {
      native.header.session_id = native.header.sequence_number = native.header.monotonic_time_ns =
          native.header.frame_id = native.header.artifact_id =
              std::numeric_limits<std::uint64_t>::max();
      native.header.process_id = reb::kBrokerProcessId - 1;
      native.header.thread_id = std::numeric_limits<std::uint32_t>::max();
    } else if (kind == "table")
      indirect.table_index = 1;
    else if (kind == "offset")
      indirect.module_byte_offset = 93;
    else if (kind == "reserved") {
      indirect.reserved[87] = std::byte{1};
      syntactically_valid = false;
    } else if (kind == "invocation") {
      indirect.js_invocation_state = 3;
    } else if (kind == "invocation-mismatch") {
      indirect.js_invocation_state = 3;
      indirect.js_invocation_id = 4;
      syntactically_valid = false;
    } else if (kind == "resolution") {
      indirect.resolution = 5;
      syntactically_valid = false;
    } else if (kind == "callee") {
      indirect.resolution = static_cast<std::uint32_t>(reb::NativeWasmIndirectResolution::kNull);
      syntactically_valid = false;
    } else if (kind == "sample-index") {
      indirect.sample_index = 0xffffffffU;
      syntactically_valid = false;
    } else
      return 2;
    native.inline_payload = reb::EncodeNativeWasmIndirectObservationPayload(indirect);
  }
  if (mode == "big-endian") {
    native.inline_payload[0] = std::byte{0};
    native.inline_payload[1] = std::byte{1};
  }
  static_assert(sizeof(reb::NativeProbeEvent) == sizeof(reb::EventRecord));
  static_assert(alignof(reb::NativeProbeEvent) == alignof(reb::EventRecord));
  static_assert(offsetof(reb::NativeProbeEvent, inline_payload) ==
                offsetof(reb::EventRecord, inline_payload));
  static_assert(offsetof(reb::NativeProbeEvent, reserved) == offsetof(reb::EventRecord, reserved));
#define CHECK_FIELD(field) \
  static_assert(offsetof(reb::NativeProbeHeader, field) == offsetof(reb::EventHeader, field))
  CHECK_FIELD(protocol_version);
  CHECK_FIELD(header_size);
  CHECK_FIELD(category);
  CHECK_FIELD(type);
  CHECK_FIELD(payload_size);
  CHECK_FIELD(tab_id);
  CHECK_FIELD(sequence_number);
  CHECK_FIELD(monotonic_time_ns);
  CHECK_FIELD(session_id);
  CHECK_FIELD(process_id);
  CHECK_FIELD(thread_id);
  CHECK_FIELD(navigation_id);
  CHECK_FIELD(frame_id);
  CHECK_FIELD(artifact_id);
  CHECK_FIELD(parent_event_id);
  CHECK_FIELD(request_id);
  CHECK_FIELD(browser_context_id_high);
  CHECK_FIELD(browser_context_id_low);
  CHECK_FIELD(encoded_data_length);
  CHECK_FIELD(decoded_body_length);
  CHECK_FIELD(status_code);
  CHECK_FIELD(error_code);
  CHECK_FIELD(resource_type);
  CHECK_FIELD(flags);
  CHECK_FIELD(initiator_request_id);
  CHECK_FIELD(initiator_process_id);
  CHECK_FIELD(scheme_class);
  CHECK_FIELD(loader_kind);
  CHECK_FIELD(reserved2);
#undef CHECK_FIELD
  const auto event = std::bit_cast<reb::EventRecord>(native);
  assert(reb::IsValidEvent(event) == syntactically_valid);
  if (mode.starts_with("indirect-")) {
    reb::WasmIndirectObservationPayload decoded;
    assert(reb::DecodeWasmIndirectObservationPayload(event.inline_payload, decoded));
    assert(reb::EncodeWasmIndirectObservationPayload(decoded) == native.inline_payload);
  } else {
    reb::WasmDispatchObservationPayload decoded;
    assert(reb::DecodeWasmDispatchObservationPayload(event.inline_payload, decoded));
    assert(reb::EncodeWasmDispatchObservationPayload(decoded) == native.inline_payload);
  }
  std::cout << reb::EventToJson(event) << '\n';
}
