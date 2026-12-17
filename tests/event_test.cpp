#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <fstream>
#include <iostream>
#include <limits>
#include <sstream>
#include <string>
#include <string_view>
#include <vector>

#include "reb/broker_refusal.hpp"
#include "reb/capture_stream_end.hpp"
#include "reb/compiled_script.hpp"
#include "reb/event.hpp"

namespace {

reb::EventRecord ScriptCompiledRecord(const reb::CompiledScriptPayload& payload) {
  reb::EventRecord event =
      reb::MakeEvent(reb::EventCategory::kArtifact, reb::EventType::kScriptCompiled, 1, 2, 3);
  event.header.process_id = 4;
  event.header.thread_id = 5;
  event.header.payload_size = 128;
  const auto bytes = reb::EncodeCompiledScriptPayload(payload);
  std::copy(bytes.begin(), bytes.end(), event.inline_payload.begin());
  return event;
}

reb::CompiledScriptPayload QueuedEvalPayload() {
  reb::CompiledScriptPayload payload;
  payload.kind = static_cast<std::uint8_t>(reb::CompiledScriptKind::kEval);
  payload.retention = static_cast<std::uint8_t>(reb::CompiledScriptRetention::kQueued);
  payload.script_id = 9;
  payload.creator_script_id = 4;
  payload.creator_position = 120;
  payload.execution_context_id = 77;
  payload.source_length = 32;
  payload.source_sha256[0] = std::byte{1};
  return payload;
}

bool CheckScriptCompiledValidation() {
  const auto accepted = [](const reb::CompiledScriptPayload& payload) {
    return reb::IsValidEvent(ScriptCompiledRecord(payload));
  };
  auto payload = QueuedEvalPayload();
  bool ok = accepted(payload);
  // A worker script has no frame, and that is not malformed.
  ok = ok && ScriptCompiledRecord(payload).header.frame_id == 0;

  const auto refused = [&](auto mutate) {
    auto bad = QueuedEvalPayload();
    mutate(bad);
    return !accepted(bad);
  };
  ok = ok && refused([](auto& p) { p.script_id = 0; });
  ok = ok && refused([](auto& p) { p.execution_context_id = 0; });
  ok = ok && refused([](auto& p) { p.kind = 6; });
  ok = ok && refused([](auto& p) { p.retention = 0; });
  ok = ok && refused([](auto& p) { p.retention = 9; });
  ok = ok && refused([](auto& p) { p.protocol_version = 3; });
  ok = ok && refused([](auto& p) { p.protocol_version = 0; });
  ok = ok && refused([](auto& p) { p.reserved[0] = std::byte{1}; });
  ok = ok && refused([](auto& p) { p.source_sha256 = {}; });
  ok = ok && refused([](auto& p) { p.source_length = 0; });
  // Version 2 retired the source budget and the size limit.
  using Retention = reb::CompiledScriptRetention;
  ok = ok &&
       refused([](auto& p) { p.retention = static_cast<std::uint8_t>(Retention::kBudgetSpent); });
  ok = ok && refused([](auto& p) {
         p.retention = static_cast<std::uint8_t>(Retention::kTooLarge);
         p.source_length = reb::kCompiledScriptMaxSourceBytes + 1;
         p.source_sha256 = {};
       });
  // Only generated code has a creator, and a position needs a creator.
  ok = ok && refused([](auto& p) { p.kind = 1; });
  ok = ok && refused([](auto& p) { p.creator_script_id = 0; });

  // Version 2 hashes a source of any length, and names one it did not send.
  auto large = QueuedEvalPayload();
  large.source_length = 1ULL << 30U;
  ok = ok && accepted(large);
  large.retention = static_cast<std::uint8_t>(Retention::kTransferBacklog);
  ok = ok && accepted(large);
  large.source_sha256 = {};
  ok = ok && !accepted(large);

  // Stored version 1 records keep their limit and budget, and know no backlog.
  auto version1 = QueuedEvalPayload();
  version1.protocol_version = 1;
  ok = ok && accepted(version1);
  version1.retention = static_cast<std::uint8_t>(Retention::kBudgetSpent);
  ok = ok && accepted(version1);
  version1.retention = static_cast<std::uint8_t>(Retention::kTransferBacklog);
  ok = ok && !accepted(version1);
  version1.retention = static_cast<std::uint8_t>(Retention::kQueued);
  version1.source_length = reb::kCompiledScriptMaxSourceBytes + 1;
  ok = ok && !accepted(version1);
  auto too_large = version1;
  too_large.retention = static_cast<std::uint8_t>(Retention::kTooLarge);
  too_large.source_sha256 = {};
  ok = ok && accepted(too_large);
  too_large.source_length = reb::kCompiledScriptMaxSourceBytes;
  ok = ok && !accepted(too_large);

  auto unavailable = QueuedEvalPayload();
  unavailable.retention = static_cast<std::uint8_t>(reb::CompiledScriptRetention::kUnavailable);
  unavailable.source_sha256 = {};
  ok = ok && accepted(unavailable);

  reb::EventRecord with_artifact = ScriptCompiledRecord(payload);
  with_artifact.header.artifact_id = 1;
  ok = ok && !reb::IsValidEvent(with_artifact);

  reb::CompiledScriptPayload decoded;
  const auto bytes = reb::EncodeCompiledScriptPayload(payload);
  ok = ok && reb::DecodeCompiledScriptPayload(bytes, decoded) && decoded.creator_script_id == 4 &&
       decoded.creator_position == 120 && decoded.execution_context_id == 77;
  if (!ok)
    std::cerr << "script_compiled validation rejected or accepted the wrong record\n";
  return ok;
}

bool CheckJsonReuse() {
  reb::EventRecord event =
      reb::MakeEvent(reb::EventCategory::kCanvas, reb::EventType::kApiCall, 1, 2, 3);
  constexpr std::string_view expected =
      "{\"protocol_version\":3,\"session_id\":\"3\",\"sequence_number\":\"1\","
      "\"monotonic_time_ns\":\"2\",\"process_id\":0,\"thread_id\":0,\"tab_id\":0,"
      "\"navigation_id\":\"0\",\"frame_id\":\"0\",\"artifact_id\":\"0\","
      "\"parent_event_id\":\"0\",\"request_id\":\"0\",\"browser_context_id_high\":\"0\","
      "\"browser_context_id_low\":\"0\",\"encoded_data_length\":\"0\","
      "\"decoded_body_length\":\"0\",\"status_code\":0,\"error_code\":0,\"resource_type\":0,"
      "\"flags\":0,\"initiator_request_id\":0,\"initiator_process_id\":0,"
      "\"payload_truncated\":false,\"category\":\"canvas\",\"type\":\"api_call\","
      "\"payload_size\":0,\"payload_encoding\":\"hex\",\"payload\":\"\"}";
  std::string output("previous content must not survive");
  reb::WriteEventJson(event, output);
  if (output != expected || reb::EventToJson(event) != expected) {
    std::cerr << "Event JSON bytes changed\n";
    return false;
  }
  const char* const storage = output.data();
  const std::size_t capacity = output.capacity();

  // Include quotes, backslashes, controls, and malformed UTF-8. All payload
  // bytes remain inert lowercase hex, never string content needing escaping.
  constexpr std::string_view hex = "0123456789abcdef";
  std::string expected_payload_suffix;
  for (const unsigned first : {0U, 128U}) {
    std::array<std::byte, reb::kInlinePayloadSize> bytes;
    std::string expected_hex;
    for (std::size_t index = 0; index < bytes.size(); ++index) {
      const auto value = static_cast<unsigned>(index) + first;
      bytes[index] = static_cast<std::byte>(value);
      expected_hex.push_back(hex[value >> 4U]);
      expected_hex.push_back(hex[value & 15U]);
    }
    if (!reb::SetInlinePayload(event, bytes)) {
      return false;
    }
    expected_payload_suffix = "\"payload\":\"" + expected_hex + "\"}";
    reb::WriteEventJson(event, output);
    if (!output.ends_with(expected_payload_suffix) || output != reb::EventToJson(event)) {
      std::cerr << "Payload byte encoding changed\n";
      return false;
    }
  }

  // Widest numeric representations and longest known enum labels must fit
  // the one-record budget even with a malformed advertised payload length.
  auto& header = event.header;
  header.protocol_version = std::numeric_limits<std::uint16_t>::max();
  header.category = reb::EventCategory::kPermissions;
  header.type = reb::EventType::kArtifactCaptureFailed;
  header.payload_size = std::numeric_limits<std::uint32_t>::max();
  header.tab_id = std::numeric_limits<std::uint32_t>::max();
  header.sequence_number = std::numeric_limits<std::uint64_t>::max();
  header.monotonic_time_ns = std::numeric_limits<std::uint64_t>::max();
  header.session_id = std::numeric_limits<std::uint64_t>::max();
  header.process_id = std::numeric_limits<std::uint32_t>::max();
  header.thread_id = std::numeric_limits<std::uint32_t>::max();
  header.navigation_id = std::numeric_limits<std::uint64_t>::max();
  header.frame_id = std::numeric_limits<std::uint64_t>::max();
  header.artifact_id = std::numeric_limits<std::uint64_t>::max();
  header.parent_event_id = std::numeric_limits<std::uint64_t>::max();
  header.request_id = std::numeric_limits<std::uint64_t>::max();
  header.browser_context_id_high = std::numeric_limits<std::uint64_t>::max();
  header.browser_context_id_low = std::numeric_limits<std::uint64_t>::max();
  header.encoded_data_length = std::numeric_limits<std::int64_t>::min();
  header.decoded_body_length = std::numeric_limits<std::int64_t>::min();
  header.status_code = std::numeric_limits<std::int32_t>::min();
  header.error_code = std::numeric_limits<std::int32_t>::min();
  header.resource_type = std::numeric_limits<std::uint16_t>::max();
  header.flags = std::numeric_limits<std::uint16_t>::max() - 1;
  header.initiator_request_id = std::numeric_limits<std::uint32_t>::max();
  header.initiator_process_id = std::numeric_limits<std::uint32_t>::max();
  header.scheme_class = std::numeric_limits<std::uint8_t>::max();
  reb::WriteEventJson(event, output);
  if (output != reb::EventToJson(event) || output.size() > reb::kMaxEventJsonBytes ||
      output.capacity() != capacity || output.data() != storage || reb::IsValidEvent(event) ||
      !output.ends_with(expected_payload_suffix) ||
      output.find("\"payload_size\":4294967295,") == std::string::npos ||
      output.find("\"scheme_class\":255,") == std::string::npos ||
      output.find("\"encoded_data_length\":\"-9223372036854775808\"") == std::string::npos) {
    std::cerr << "Event JSON budget, reuse, or malformed-input contract failed\n";
    return false;
  }
  event = reb::MakeEvent(reb::EventCategory::kCanvas, reb::EventType::kApiCall, 1, 2, 3);
  for (unsigned iteration = 0; iteration < 10000; ++iteration) {
    reb::WriteEventJson(event, output);
    if (output != expected || output.data() != storage || output.capacity() != capacity) {
      std::cerr << "Empty record retained preceding bytes or replaced its buffer\n";
      return false;
    }
  }
  return true;
}

reb::EventRecord StreamEnd(const reb::CaptureStreamEndPayload& payload) {
  reb::EventRecord event =
      reb::MakeEvent(reb::EventCategory::kRuntime, reb::EventType::kCaptureStreamEnd, 9, 10, 3);
  event.header.process_id = 41;
  static_cast<void>(reb::SetInlinePayload(event, reb::EncodeCaptureStreamEndPayload(payload)));
  return event;
}

// The value after `"key": "` or `"key": ` in one line of the vector file.
std::string VectorField(const std::string& line, const std::string& key) {
  const std::string needle = "\"" + key + "\": ";
  const std::size_t at = line.find(needle);
  if (at == std::string::npos)
    return {};
  std::size_t begin = at + needle.size();
  const bool quoted = begin < line.size() && line[begin] == '"';
  if (quoted)
    ++begin;
  std::size_t end = begin;
  while (end < line.size() && (quoted ? line[end] != '"' : (line[end] != ',' && line[end] != '}')))
    ++end;
  return line.substr(begin, end - begin);
}

// protocol/capture-stream-end-v1.vectors.json holds fixed payload bytes with
// the fields they decode to, and the bytes the validator must refuse. The
// browser overlay's header test and the backend's decoder read the same file,
// so a writer and a reader that disagree on an offset fail one of them.
bool CheckCaptureStreamEndVectors() {
  std::ifstream file("protocol/capture-stream-end-v1.vectors.json");
  if (!file) {
    std::cerr << "protocol/capture-stream-end-v1.vectors.json cannot be read (run from the "
                 "repository root)\n";
    return false;
  }
  std::string line;
  int valid_vectors = 0;
  int refused_vectors = 0;
  while (std::getline(file, line)) {
    const std::string hex = VectorField(line, "hex");
    if (hex.size() != 128)
      continue;
    std::array<std::byte, reb::kCaptureStreamEndPayloadSize> bytes{};
    for (std::size_t index = 0; index < bytes.size(); ++index)
      bytes[index] = static_cast<std::byte>(std::stoul(hex.substr(index * 2, 2), nullptr, 16));
    reb::EventRecord event =
        reb::MakeEvent(reb::EventCategory::kRuntime, reb::EventType::kCaptureStreamEnd, 9, 10, 3);
    event.header.process_id = 41;
    if (!reb::SetInlinePayload(event, bytes)) {
      std::cerr << "A vector's payload did not fit\n";
      return false;
    }
    const bool expected = VectorField(line, "valid") == "true";
    if (reb::IsValidEvent(event) != expected) {
      std::cerr << "Vector " << VectorField(line, "name") << " is "
                << (expected ? "valid" : "refused") << " and the validator disagrees\n";
      return false;
    }
    if (!expected) {
      ++refused_vectors;
      continue;
    }
    ++valid_vectors;
    reb::CaptureStreamEndPayload decoded;
    if (!reb::DecodeCaptureStreamEndPayload(reb::InlinePayload(event), decoded)) {
      std::cerr << "Vector " << VectorField(line, "name") << " did not decode\n";
      return false;
    }
    const struct {
      const char* key;
      std::uint64_t value;
    } fields[] = {
        {"version", decoded.version},
        {"size", decoded.size},
        {"reason", static_cast<std::uint64_t>(decoded.reason)},
        {"stream_process_id", decoded.stream_process_id},
        {"excluded_events", decoded.excluded_events},
        {"first_sequence", decoded.first_sequence},
        {"last_sequence", decoded.last_sequence},
        {"queue_drops", decoded.queue_drops},
        {"burned_sequences", decoded.burned_sequences},
        {"refused_events", decoded.refused_events},
        {"unpublished_events", decoded.unpublished_events},
    };
    for (const auto& field : fields) {
      if (VectorField(line, field.key) != std::to_string(field.value)) {
        std::cerr << "Vector " << VectorField(line, "name") << ": " << field.key << " decoded to "
                  << field.value << ", the file says " << VectorField(line, field.key) << "\n";
        return false;
      }
    }
    // The encoder writes the same bytes the file holds.
    if (reb::EncodeCaptureStreamEndPayload(decoded) != bytes) {
      std::cerr << "Vector " << VectorField(line, "name") << " does not re-encode to its bytes\n";
      return false;
    }
  }
  if (valid_vectors < 10 || refused_vectors < 8) {
    std::cerr << "The vector file holds " << valid_vectors << " valid and " << refused_vectors
              << " refused vectors; one was dropped\n";
    return false;
  }
  return true;
}

// protocol/capture-completeness-v1.md: the record's payload bytes, the checks
// that refuse it and the name it is stored under.
bool CheckCaptureStreamEnd() {
  reb::CaptureStreamEndPayload good;
  good.reason = reb::CaptureStreamEndReason::kCleanStop;
  good.stream_process_id = 41;
  good.first_sequence = 1;
  good.last_sequence = 8;
  good.queue_drops = 2;
  good.burned_sequences = 1;
  good.refused_events = 3;
  good.unpublished_events = 4;
  good.excluded_events = 5;
  const reb::EventRecord event = StreamEnd(good);
  reb::CaptureStreamEndPayload decoded;
  if (!reb::IsValidEvent(event) ||
      !reb::DecodeCaptureStreamEndPayload(reb::InlinePayload(event), decoded) ||
      decoded.last_sequence != 8 || decoded.queue_drops != 2 || decoded.burned_sequences != 1 ||
      decoded.refused_events != 3 || decoded.unpublished_events != 4 ||
      decoded.excluded_events != 5 || decoded.stream_process_id != 41 ||
      reb::EventTypeName(reb::EventType::kCaptureStreamEnd) != "capture_stream_end" ||
      static_cast<std::uint16_t>(reb::EventType::kCaptureStreamEnd) != 54) {
    std::cerr << "A well formed capture_stream_end was refused or decoded wrongly\n";
    return false;
  }
  // The documented byte offsets, so the browser's writer and this reader agree.
  const auto bytes = reb::EncodeCaptureStreamEndPayload(good);
  if (bytes.size() != 64 || bytes[0] != std::byte{1} || bytes[2] != std::byte{64} ||
      bytes[4] != std::byte{1} || bytes[8] != std::byte{41} || bytes[12] != std::byte{5} ||
      bytes[13] != std::byte{0} || bytes[16] != std::byte{1} || bytes[24] != std::byte{8} ||
      bytes[32] != std::byte{2} || bytes[40] != std::byte{1} || bytes[48] != std::byte{3} ||
      bytes[56] != std::byte{4}) {
    std::cerr << "capture_stream_end payload offsets moved\n";
    return false;
  }
  // A stream that issued nothing ends at first_sequence - 1.
  auto empty = good;
  empty.last_sequence = 0;
  empty.queue_drops = empty.burned_sequences = empty.refused_events = empty.unpublished_events = 0;
  empty.excluded_events = 0;
  if (!reb::IsValidEvent(StreamEnd(empty))) {
    std::cerr << "An empty stream's end was refused\n";
    return false;
  }
  // Reason 6 ends a span, not the stream, and is a valid record.
  auto reconfigured = good;
  reconfigured.reason = reb::CaptureStreamEndReason::kReconfigured;
  if (!reb::IsValidEvent(StreamEnd(reconfigured))) {
    std::cerr << "A reconfigured end was refused\n";
    return false;
  }
  struct Case {
    const char* name;
    void (*mutate)(reb::CaptureStreamEndPayload&);
  };
  const Case payload_cases[] = {
      {"version", [](reb::CaptureStreamEndPayload& p) { p.version = 2; }},
      {"size", [](reb::CaptureStreamEndPayload& p) { p.size = 48; }},
      {"unknown reason",
       [](reb::CaptureStreamEndPayload& p) { p.reason = reb::CaptureStreamEndReason::kUnknown; }},
      {"reason past the last",
       [](reb::CaptureStreamEndPayload& p) {
         p.reason = static_cast<reb::CaptureStreamEndReason>(7);
       }},
      {"no process", [](reb::CaptureStreamEndPayload& p) { p.stream_process_id = 0; }},
      {"the broker's process",
       [](reb::CaptureStreamEndPayload& p) { p.stream_process_id = reb::kBrokerProcessId; }},
      {"first sequence zero", [](reb::CaptureStreamEndPayload& p) { p.first_sequence = 0; }},
      {"last before first",
       [](reb::CaptureStreamEndPayload& p) {
         p.first_sequence = 5;
         p.last_sequence = 3;
       }},
  };
  for (const Case& refused : payload_cases) {
    auto bad = good;
    refused.mutate(bad);
    if (reb::IsValidEvent(StreamEnd(bad))) {
      std::cerr << "capture_stream_end with a bad " << refused.name << " was accepted\n";
      return false;
    }
  }
  auto wrong_category = event;
  wrong_category.header.category = reb::EventCategory::kNetwork;
  auto padded = event;
  padded.inline_payload[6] = std::byte{1};
  auto flagged = event;
  flagged.header.flags = static_cast<std::uint16_t>(reb::EventFlag::kFromCache);
  auto short_payload = event;
  short_payload.header.payload_size = 48;
  if (reb::IsValidEvent(wrong_category) || reb::IsValidEvent(padded) ||
      reb::IsValidEvent(flagged) || reb::IsValidEvent(short_payload)) {
    std::cerr << "capture_stream_end with a bad envelope or reserved byte was accepted\n";
    return false;
  }
  std::string json;
  reb::WriteEventJson(event, json);
  if (json.find("\"category\":\"runtime\",\"type\":\"capture_stream_end\"") == std::string::npos ||
      json.find("\"payload_size\":64") == std::string::npos) {
    std::cerr << "capture_stream_end JSON name or size moved\n";
    return false;
  }
  return true;
}

}  // namespace

int main() {
  const reb::EventRecord event =
      reb::MakeEvent(reb::EventCategory::kVm, reb::EventType::kVmDispatchSample, 1, 2, 3);
  if (!reb::IsValidEvent(event) ||
      reb::EventTypeName(reb::EventType::kVmDispatchSample) != "vm_dispatch_sample") {
    std::cerr << "VM dispatch event type contract failed\n";
    return 1;
  }
  return CheckJsonReuse() && CheckScriptCompiledValidation() && CheckCaptureStreamEnd() &&
                 CheckCaptureStreamEndVectors()
             ? 0
             : 1;
}
