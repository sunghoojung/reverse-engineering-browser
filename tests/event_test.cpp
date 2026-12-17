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
  ok = ok && refused([](auto& p) { p.protocol_version = 4; });
  ok = ok && refused([](auto& p) { p.protocol_version = 0; });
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
  // A position needs a creator.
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

// Version 3 adds outcome, origin, world, request, flags, surrogates and the
// handler attribute. Versions 1 and 2 stay readable and may not use any.
bool CheckScriptCompiledVersion3() {
  using Origin = reb::CompiledScriptOrigin;
  using Outcome = reb::CompiledScriptOutcome;
  const auto accepted = [](const reb::CompiledScriptPayload& payload) {
    return reb::IsValidEvent(ScriptCompiledRecord(payload));
  };
  const auto classic = [] {
    auto p = QueuedEvalPayload();
    p.kind = static_cast<std::uint8_t>(reb::CompiledScriptKind::kScript);
    p.creator_script_id = 0;
    p.creator_position = 0;
    p.origin = static_cast<std::uint8_t>(Origin::kFetched);
    p.world_id = 0;
    return p;
  };
  bool ok = accepted(classic());
  const auto refused = [&](auto mutate) {
    auto bad = classic();
    mutate(bad);
    return !accepted(bad);
  };
  // A compile that produced no script has outcome 1 to 3 and no script ID.
  auto failed = classic();
  failed.outcome = static_cast<std::uint8_t>(Outcome::kSyntaxError);
  failed.script_id = 0;
  ok = ok && accepted(failed);
  failed.outcome = static_cast<std::uint8_t>(Outcome::kBlocked);
  ok = ok && accepted(failed);
  failed.outcome = static_cast<std::uint8_t>(Outcome::kFailed);
  ok = ok && accepted(failed);
  failed.outcome = 4;
  ok = ok && !accepted(failed);
  failed.outcome = 1;
  failed.script_id = 3;
  ok = ok && !accepted(failed);
  ok = ok && refused([](auto& p) { p.script_id = 0; });
  // A blocked string with no text names itself unavailable.
  auto blocked = QueuedEvalPayload();
  blocked.outcome = static_cast<std::uint8_t>(Outcome::kBlocked);
  blocked.script_id = 0;
  blocked.creator_script_id = 0;
  blocked.creator_position = 0;
  blocked.retention = static_cast<std::uint8_t>(reb::CompiledScriptRetention::kUnavailable);
  blocked.source_length = 0;
  blocked.source_sha256 = {};
  ok = ok && accepted(blocked);
  // A script a page started has a creator in every kind; a position needs one.
  auto creator = classic();
  creator.creator_script_id = 12;
  creator.creator_position = 300;
  ok = ok && accepted(creator);
  ok = ok && refused([](auto& p) { p.creator_position = 5; });
  // The fetch request names a fetched script only.
  ok = ok && refused([](auto& p) {
         p.origin = static_cast<std::uint8_t>(Origin::kInline);
         p.fetch_request_id = 7;
       });
  auto fetched = classic();
  fetched.fetch_request_id = 7;
  ok = ok && accepted(fetched);
  // Eval and Function text have no feature origin, and a feature origin needs
  // its kind.
  ok = ok && refused([](auto& p) {
         p.kind = static_cast<std::uint8_t>(reb::CompiledScriptKind::kFunctionConstructor);
       });
  ok = ok &&
       refused([](auto& p) { p.origin = static_cast<std::uint8_t>(Origin::kHandlerAttribute); });
  ok = ok && refused([](auto& p) { p.origin = 7; });
  ok = ok && refused([](auto& p) {
         p.kind = static_cast<std::uint8_t>(reb::CompiledScriptKind::kModule);
         p.origin = static_cast<std::uint8_t>(Origin::kJavascriptUrl);
       });
  // A lone surrogate count and its flag go together.
  auto lone = classic();
  lone.flags = reb::kCompiledScriptFlagLoneSurrogates;
  ok = ok && !accepted(lone);
  lone.lone_surrogate_count = 2;
  lone.first_lone_surrogate_index = 5;
  ok = ok && accepted(lone);
  lone.flags = 0;
  ok = ok && !accepted(lone);
  ok = ok && refused([](auto& p) { p.flags = 1U << 6U; });
  // A handler names its attribute, and nothing else may.
  auto handler = classic();
  handler.kind = static_cast<std::uint8_t>(reb::CompiledScriptKind::kFunction);
  handler.origin = static_cast<std::uint8_t>(Origin::kHandlerAttribute);
  handler.flags = reb::kCompiledScriptFlagHandlerElementScope;
  const std::string_view attribute = "onclick";
  for (std::size_t i = 0; i < attribute.size(); ++i)
    handler.handler_attribute[i] = static_cast<std::byte>(attribute[i]);
  ok = ok && accepted(handler);
  auto nameless = handler;
  nameless.handler_attribute = {};
  ok = ok && !accepted(nameless);
  auto unpadded = handler;
  unpadded.handler_attribute[attribute.size() + 1] = std::byte{'x'};
  ok = ok && !accepted(unpadded);
  ok = ok && refused([&](auto& p) { p.handler_attribute[0] = std::byte{'o'}; });
  ok = ok && refused([](auto& p) { p.flags = reb::kCompiledScriptFlagHandlerSvgAlias; });
  // Versions 1 and 2 know none of it.
  auto version2 = QueuedEvalPayload();
  version2.protocol_version = 2;
  ok = ok && accepted(version2);
  const auto old_refused = [&](auto mutate) {
    auto bad = version2;
    mutate(bad);
    return !accepted(bad);
  };
  ok = ok && old_refused([](auto& p) { p.outcome = 1; });
  ok = ok && old_refused([](auto& p) { p.origin = 1; });
  ok = ok && old_refused([](auto& p) { p.world_id = 1; });
  ok = ok && old_refused([](auto& p) { p.fetch_request_id = 1; });
  ok = ok && old_refused([](auto& p) { p.flags = 1; });
  ok = ok && old_refused([](auto& p) { p.handler_attribute[0] = std::byte{1}; });
  // Before version 3 only eval and Function text had a creator.
  version2.kind = static_cast<std::uint8_t>(reb::CompiledScriptKind::kScript);
  ok = ok && !accepted(version2);
  version2.creator_script_id = 0;
  version2.creator_position = 0;
  ok = ok && accepted(version2);

  // The layout is fixed: these offsets are the contract.
  auto layout = classic();
  layout.world_id = 0x01020304U;
  layout.fetch_request_id = 0x1112131415161718ULL;
  layout.flags = reb::kCompiledScriptFlagLoneSurrogates;
  layout.lone_surrogate_count = 9;
  layout.first_lone_surrogate_index = 4;
  layout.outcome = 0;
  const auto bytes = reb::EncodeCompiledScriptPayload(layout);
  ok = ok && std::to_integer<int>(bytes[0]) == 3 && std::to_integer<int>(bytes[6]) == 0 &&
       std::to_integer<int>(bytes[7]) == 1 && std::to_integer<int>(bytes[76]) == 0x04 &&
       std::to_integer<int>(bytes[79]) == 0x01 && std::to_integer<int>(bytes[80]) == 0x18 &&
       std::to_integer<int>(bytes[87]) == 0x11 && std::to_integer<int>(bytes[88]) == 1 &&
       std::to_integer<int>(bytes[92]) == 9 && std::to_integer<int>(bytes[96]) == 4;
  reb::CompiledScriptPayload decoded;
  ok = ok && reb::DecodeCompiledScriptPayload(bytes, decoded) && decoded.world_id == 0x01020304U &&
       decoded.fetch_request_id == 0x1112131415161718ULL && decoded.lone_surrogate_count == 9;
  if (!ok)
    std::cerr << "script_compiled version 3 validation rejected or accepted the wrong record\n";
  return ok;
}

// A WebAssembly module's record pairs a module origin with the module kind,
// has the outcome "validated" for no module made, and has no lone surrogates.
bool CheckScriptCompiledWasmModule() {
  using Origin = reb::CompiledScriptOrigin;
  using Outcome = reb::CompiledScriptOutcome;
  const auto accepted = [](const reb::CompiledScriptPayload& payload) {
    return reb::IsValidEvent(ScriptCompiledRecord(payload));
  };
  const auto module = [] {
    auto p = QueuedEvalPayload();
    p.kind = static_cast<std::uint8_t>(reb::CompiledScriptKind::kWasmModule);
    p.creator_script_id = 0;
    p.creator_position = 0;
    p.origin = static_cast<std::uint8_t>(Origin::kWasmCompile);
    p.world_id = 0;
    return p;
  };
  const auto refused = [&](auto mutate) {
    auto bad = module();
    mutate(bad);
    return !accepted(bad);
  };
  bool ok = accepted(module());
  for (std::uint8_t origin = 7; origin <= 14; ++origin) {
    auto p = module();
    p.origin = origin;
    ok = ok && accepted(p);
  }
  ok = ok && refused([](auto& p) { p.origin = 15; });
  // A module has an origin of its own, and a script has none of them.
  ok = ok && refused([](auto& p) { p.origin = 0; });
  ok = ok && refused([](auto& p) { p.origin = static_cast<std::uint8_t>(Origin::kFetched); });
  ok = ok && refused([](auto& p) {
         p.kind = static_cast<std::uint8_t>(reb::CompiledScriptKind::kScript);
       });
  // Bytes V8 refused have no script, and WebAssembly.validate says yes with
  // outcome 4. A script has no such outcome.
  for (std::uint8_t outcome = 1; outcome <= 4; ++outcome) {
    auto p = module();
    p.outcome = outcome;
    p.script_id = 0;
    ok = ok && accepted(p);
    p.script_id = 3;
    ok = ok && !accepted(p);
  }
  ok = ok && refused([](auto& p) {
         p.outcome = 5;
         p.script_id = 0;
       });
  auto classic = QueuedEvalPayload();
  classic.kind = static_cast<std::uint8_t>(reb::CompiledScriptKind::kScript);
  classic.creator_script_id = 0;
  classic.creator_position = 0;
  classic.outcome = static_cast<std::uint8_t>(Outcome::kValidated);
  classic.script_id = 0;
  ok = ok && !accepted(classic);
  // The error text goes with a refusal that has one.
  for (std::uint8_t outcome = 0; outcome <= 4; ++outcome) {
    auto p = module();
    p.outcome = outcome;
    p.script_id = outcome == 0 ? 3 : 0;
    p.flags = reb::kCompiledScriptFlagErrorText;
    ok = ok && (accepted(p) == (outcome >= 1 && outcome <= 3));
  }
  auto script_with_error = QueuedEvalPayload();
  script_with_error.flags = reb::kCompiledScriptFlagErrorText;
  ok = ok && !accepted(script_with_error);
  // A module's bytes have no lone surrogates.
  ok = ok && refused([](auto& p) {
         p.flags = reb::kCompiledScriptFlagLoneSurrogates;
         p.lone_surrogate_count = 1;
       });
  // Before version 3 there were no modules.
  ok = ok && refused([](auto& p) {
         p.protocol_version = 2;
         p.origin = 0;
       });
  // The surrogates and the first index fit inside the text, and a world is a
  // small number or unknown.
  auto lone = classic;
  lone.outcome = 0;
  lone.script_id = 9;
  lone.flags = reb::kCompiledScriptFlagLoneSurrogates;
  lone.lone_surrogate_count = 10;
  lone.first_lone_surrogate_index = 2;
  ok = ok && accepted(lone);
  lone.first_lone_surrogate_index = 3;
  ok = ok && !accepted(lone);
  lone.lone_surrogate_count = 0xFFFFFFFFU;
  lone.first_lone_surrogate_index = 0;
  ok = ok && !accepted(lone);
  auto world = classic;
  world.outcome = 0;
  world.script_id = 9;
  world.world_id = reb::kCompiledScriptMaxWorld;
  ok = ok && accepted(world);
  world.world_id = reb::kCompiledScriptMaxWorld + 1;
  ok = ok && !accepted(world);
  world.world_id = reb::kCompiledScriptUnknownWorld;
  ok = ok && accepted(world);
  if (!ok)
    std::cerr << "script_compiled Wasm module validation rejected or accepted the wrong record\n";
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
  return CheckJsonReuse() && CheckScriptCompiledValidation() && CheckScriptCompiledVersion3() &&
                 CheckScriptCompiledWasmModule() && CheckCaptureStreamEnd() &&
                 CheckCaptureStreamEndVectors()
             ? 0
             : 1;
}
