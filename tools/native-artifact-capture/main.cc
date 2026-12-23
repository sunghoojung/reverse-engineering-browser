// Native response artifact linkage component integration test.
// No event, artifact metadata, creator sequence or ACK status is repaired in this driver.
#include <algorithm>
#include <array>
#include <bit>
#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <iterator>
#include <limits>
#include <mutex>
#include <numeric>
#include <ranges>
#include <set>
#include <span>
#include <sstream>
#include <stdexcept>
#include <string>
#include <thread>
#include <vector>

#include "brave/components/reverse_engineering_browser/browser/native_artifact_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_factory_scope.h"
#include "brave/components/reverse_engineering_browser/browser/native_network_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_probe_host.h"
#include "brave/components/reverse_engineering_browser/browser/native_tab_resolver.h"
#include "brave/components/reverse_engineering_browser/browser/native_websocket_capture.h"
#include "brave/components/reverse_engineering_browser/browser/native_websocket_pump.h"
#include "brave/components/reverse_engineering_browser/browser/native_websocket_relay.h"
#include "brave/components/reverse_engineering_browser/common/native_emit_admission.h"
#include "brave/components/reverse_engineering_browser/common/native_ending_wait.h"
#include "brave/components/reverse_engineering_browser/common/native_js_dispatch.h"
#include "brave/components/reverse_engineering_browser/common/native_js_invocation.h"
#include "brave/components/reverse_engineering_browser/common/native_network_request.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_queue.h"
#include "brave/components/reverse_engineering_browser/common/native_runtime_snapshot_queue.h"
#include "brave/components/reverse_engineering_browser/common/native_sequence_counter.h"
#include "brave/components/reverse_engineering_browser/common/native_session_expiry.h"
#include "brave/components/reverse_engineering_browser/common/native_stream_ledger.h"
#include "brave/components/reverse_engineering_browser/common/native_websocket_hook.h"
#include "chromium_stubs.h"
#include "crypto/hash.h"
#include "reb/artifact.hpp"
#include "reb/capture_stream_end.hpp"
#include "reb/event.hpp"
#include "reb/network_headers.hpp"
#include "reb/network_request.hpp"
#include "reb/network_response_body.hpp"
#include "reb/wasm_dispatch.hpp"
#include "reb/wasm_guest.hpp"
#include "reb/websocket.hpp"
#include "websocket_mojo_stubs.h"

static_assert(sizeof(reb::NativeArtifactStreamFrame) == sizeof(reb::ArtifactStreamFrame) &&
              reb::kNativeArtifactStreamMagic == reb::kArtifactStreamMagic &&
              reb::kNativeArtifactStreamProtocolVersion == reb::kArtifactStreamProtocolVersion &&
              reb::kNativeArtifactStreamChunkBytes == reb::kMaxArtifactStreamChunkBytes &&
              offsetof(reb::NativeArtifactStreamFrame, expected_sha256) ==
                  offsetof(reb::ArtifactStreamFrame, expected_sha256));

// The factory of the page the relay test opens its connections in
// (browser/native_factory_scope.cc, which needs the browser's tab registry).
reb::NativeFactoryScope reb::NativeFactoryScopeOf(content::BrowserContext*,
                                                  content::RenderFrameHost*,
                                                  int,
                                                  int,
                                                  const url::Origin&) {
  NativeFactoryScope scope;
  scope.tab_id = 1;
  return scope;
}

namespace {
using reb::NativeArtifactBodyTee;
using reb::NativeArtifactCaptureSink;
using reb::NativeArtifactSocketClient;
using reb::NativeProbeEvent;
using reb::NativeProbeType;
constexpr std::uint64_t kSession = 101;
constexpr std::uint64_t kFrame = 11;
constexpr auto kMask = reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kArtifact) |
                       reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kNetwork) |
                       reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kVm);
std::vector<NativeProbeEvent> events;
std::ofstream event_wire;
std::ofstream artifact_wire;
std::ofstream ack_wire;
bool record_corpus = true;
std::vector<std::uint8_t> source;
int next_pipe = 1;
std::size_t assertions = 0;

void Check(bool condition, const std::string& label) {
  ++assertions;
  if (!condition) {
    throw std::runtime_error(label);
  }
}
template <class T>
void Write(std::ostream& out, const T& value) {
  out.write(reinterpret_cast<const char*>(&value), sizeof(value));
}
void Emit(const NativeProbeEvent& event) noexcept {
  events.push_back(event);
  if (record_corpus) {
    Write(event_wire, event);
  }
}
std::string Payload(const NativeProbeEvent& event) {
  return {reinterpret_cast<const char*>(event.inline_payload.data()), event.header.payload_size};
}
// A capture_stream_end record the core accepts (include/reb/
// capture_stream_end.hpp), closing the stream of `stream_pid` (a page
// process's id, or the browser's own). The record is the browser's: runtime
// category, no initiator, and none of the ledger counts it does not name.
bool IsStreamEnd(const NativeProbeEvent& event,
                 reb::NativeStreamEndReason reason,
                 std::uint64_t first_sequence,
                 std::uint64_t last_sequence,
                 std::uint64_t queue_drops,
                 std::uint64_t refused_events,
                 std::uint64_t unpublished_events,
                 std::uint32_t stream_pid,
                 std::uint64_t excluded_events = 0) {
  static_assert(sizeof(NativeProbeEvent) == sizeof(reb::EventRecord));
  const auto record = std::bit_cast<reb::EventRecord>(event);
  reb::CaptureStreamEndPayload payload;
  return reb::IsValidEvent(record) && reb::IsValidCaptureStreamEnd(record) &&
         reb::DecodeCaptureStreamEndPayload(
             std::span<const std::byte>(record.inline_payload.data(), record.header.payload_size),
             payload) &&
         static_cast<std::uint16_t>(payload.reason) == static_cast<std::uint16_t>(reason) &&
         payload.stream_process_id == stream_pid && payload.first_sequence == first_sequence &&
         payload.last_sequence == last_sequence && payload.queue_drops == queue_drops &&
         payload.burned_sequences == 0 && payload.refused_events == refused_events &&
         payload.unpublished_events == unpublished_events &&
         payload.excluded_events == excluded_events &&
         event.header.category == reb::NativeProbeCategory::kRuntime &&
         event.header.initiator_process_id == 0;
}
void Configure(std::uint64_t session = kSession, std::uint64_t mask = kMask) {
  base::test_now_ns = 100;
  NativeArtifactSocketClient::Get().connected = true;
  NativeArtifactCaptureSink::Get().SetEmitter(Emit, session, mask, 200);
  reb::NativeNetworkCaptureSink::Get().SetEmitter(Emit, session, mask, 200);
}
struct Request {
  std::uint64_t id;
  std::uint64_t root;
  std::uint64_t response;
};
Request Start(std::uint64_t id, std::uint64_t context = 11) {
  network::ResourceRequest request;
  network::mojom::URLResponseHead head;
  auto& sink = reb::NativeNetworkCaptureSink::Get();
  sink.RecordRequestStarted(id, 0, 0, 1, kFrame, context, context + 1, request);
  // The start record is followed by its request_body child.
  const auto root = std::find_if(events.rbegin(), events.rend(), [](const auto& event) {
                      return event.header.type == NativeProbeType::kRequestStarted;
                    })->header.sequence_number;
  const auto response = sink.RecordResponseStarted(id, 0, 0, 1, kFrame, context, context + 1, head);
  Check(response == events.back().header.sequence_number, "Response returns its emitted sequence");
  return {id, root, response};
}
// The request each open body answers, which says how it ended.
std::map<int, std::uint64_t> pipe_requests;
int Begin(const Request& request,
          bool has_creator = true,
          const network::ResourceRequest& resource = {},
          const network::mojom::URLResponseHead& head = {}) {
  const int pipe = next_pipe++;
  const auto returned = NativeArtifactCaptureSink::Get().MaybeCaptureResponse(
      request.id, kFrame, has_creator ? request.response : 0, resource, head, {pipe});
  Check(returned.id == pipe, "Adapter preserves the original response body handle");
  pipe_requests[pipe] = request.id;
  return pipe;
}
bool Settled(const reb::NativeArtifactTransfer& transfer) {
  return transfer.stream_id == 0 &&
         (transfer.op == reb::NativeArtifactTransferOp::kWhole || transfer.ended);
}
// The artifact a body completion queued whole or ended, or zero. Its request
// ends as the proxy ends one, after the last byte.
std::uint64_t Finish(int pipe, bool complete = true, std::span<const std::uint8_t> body = source) {
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  std::set<std::uint64_t> settled;
  for (const auto& [id, transfer] : transfers) {
    if (Settled(*transfer)) {
      settled.insert(id);
    }
  }
  NativeArtifactBodyTee::Complete(pipe, complete, body);
  if (const auto request = pipe_requests.extract(pipe); complete && !request.empty()) {
    NativeArtifactCaptureSink::Get().EndResponse(request.mapped(), 0);
  }
  for (const auto& [id, transfer] : transfers) {
    if (Settled(*transfer) && !settled.contains(id)) {
      return id;
    }
  }
  return 0;
}
// One producer frame, byte for byte as the socket writer sends it.
std::string Wire(const reb::NativeArtifactTransfer& transfer) {
  std::ostringstream serialized(std::ios::binary);
  if (transfer.op == reb::NativeArtifactTransferOp::kStream) {
    Write(serialized, transfer.frame);
  } else {
    Write(serialized, transfer.header);
    serialized << transfer.url << transfer.mime_type;
  }
  serialized.write(reinterpret_cast<const char*>(transfer.content.data()),
                   static_cast<std::streamsize>(transfer.content.size()));
  return serialized.str();
}
reb::ArtifactAck ReceiveFrame(reb::ArtifactReceiver& receiver, const std::string& bytes) {
  if (record_corpus) {
    artifact_wire.write(bytes.data(), static_cast<std::streamsize>(bytes.size()));
  }
  std::istringstream stream(bytes, std::ios::binary);
  reb::ArtifactAck ack;
  ack.status = receiver.ReceiveOne(stream);
  ack.artifact_id = receiver.LastArtifactId();
  ack.protocol_version = receiver.ProtocolVersion();
  return ack;
}
// Delivers a whole transfer, or a stream's frames through its end or through
// the named checkpoint, and reports the writer's one result for that ID: the
// final ACK, or the stream's first refusal.
reb::NativeArtifactAck Receive(
    reb::ArtifactReceiver& receiver,
    std::uint64_t id,
    bool deliver = true,
    reb::ArtifactReceiveStatus expected = reb::ArtifactReceiveStatus::kAccepted) {
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  const std::uint64_t snapshot_of = transfers.at(id)->stream_id;
  const bool snapshot = snapshot_of != 0;
  const std::uint64_t stream_id = snapshot ? snapshot_of : id;
  auto& stream = *transfers.at(stream_id);
  reb::ArtifactAck actual_ack;
  if (stream.op == reb::NativeArtifactTransferOp::kWhole) {
    actual_ack = ReceiveFrame(receiver, Wire(stream));
    transfers.erase(id);
  } else {
    Check(snapshot || stream.ended, "A stream is received after it ended");
    bool failed = false;
    while (stream.delivered < stream.frames.size()) {
      const auto& frame = *stream.frames[stream.delivered++];
      actual_ack = ReceiveFrame(receiver, Wire(frame));
      const bool last = frame.op == reb::NativeArtifactTransferOp::kStream &&
                        (snapshot ? frame.frame.op == reb::NativeArtifactStreamOp::kCheckpoint &&
                                        frame.frame.value == id
                                  : frame.frame.op == reb::NativeArtifactStreamOp::kEnd);
      if (last) {
        break;
      }
      if (actual_ack.status != reb::ArtifactReceiveStatus::kAccepted) {
        failed = true;
        actual_ack.artifact_id = id;
        break;
      }
    }
    if (snapshot) {
      transfers.erase(id);
    }
    if (failed || !snapshot) {
      transfers.erase(stream_id);
    }
  }
  Check(actual_ack.status == expected, "Production receiver status: " + receiver.LastError());
  Check(actual_ack.artifact_id == id, "ACK identity comes from ReceiveOne LastArtifactId");
  const auto native_ack = std::bit_cast<reb::NativeArtifactAck>(actual_ack);
  Check(native_ack.magic == reb::kNativeArtifactAckMagic &&
            (native_ack.protocol_version == reb::kNativeArtifactProtocolVersion ||
             native_ack.protocol_version == reb::kNativeArtifactStreamProtocolVersion) &&
            native_ack.ack_size == sizeof(native_ack),
        "Production ACK bytes match native ACK protocol");
  if (record_corpus) {
    Write(ack_wire, native_ack);
  }
  if (deliver) {
    NativeArtifactCaptureSink::TransferCompleted(native_ack.artifact_id, native_ack.status);
  }
  return native_ack;
}
void CheckCapture(std::uint64_t id, std::uint64_t parent, std::uint64_t request) {
  const auto& header = events.back().header;
  Check(header.type == NativeProbeType::kArtifactCaptured && header.artifact_id == id &&
            header.parent_event_id == parent && header.request_id == request,
        "Accepted ACK retains the exact response sequence and request identity");
}
struct Case {
  std::string name;
  Request request;
  std::vector<std::uint64_t> expected;
};
void WriteCases(const std::filesystem::path& output, const std::vector<Case>& cases) {
  std::ofstream stream(output / "cases.json");
  stream << "[";
  for (std::size_t index = 0; index < cases.size(); ++index) {
    const auto& item = cases[index];
    stream
        << (index ? ",\n" : "\n") << "{\"name\":\"" << item.name
        << "\",\"selection\":{\"kind\":\"request\",\"request_id\":\"" << item.request.id
        << "\",\"root_event\":{\"session_id\":\"101\",\"process_id\":42,\"sequence_number\":\""
        << item.request.root
        << "\"},\"edge_semantics\":\"exact-captured-response-body\"},\"expected_artifact_ids\":[";
    for (std::size_t artifact = 0; artifact < item.expected.size(); ++artifact) {
      stream << (artifact ? "," : "") << '"' << item.expected[artifact] << '"';
    }
    stream << "]}";
  }
  stream << "\n]\n";
}
const NativeProbeEvent& LastOf(NativeProbeType type) {
  const auto found = std::find_if(events.rbegin(), events.rend(),
                                  [type](const auto& event) { return event.header.type == type; });
  Check(found != events.rend(), "Expected event type was emitted");
  return *found;
}
reb::RequestBodyPayload BodyPayload(const NativeProbeEvent& event) {
  reb::RequestBodyPayload value;
  Check(reb::DecodeRequestBodyPayload(event.inline_payload, value) &&
            reb::IsValidEvent(std::bit_cast<reb::EventRecord>(event)),
        "Produced request_body record passes the core validator");
  return value;
}
std::string Hex(std::span<const std::uint8_t> bytes) {
  static constexpr char kDigits[] = "0123456789abcdef";
  std::string text;
  for (const auto byte : bytes) {
    text.push_back(kDigits[byte >> 4U]);
    text.push_back(kDigits[byte & 15U]);
  }
  return text;
}
std::vector<std::uint8_t> Bytes(const std::string& text) {
  return {text.begin(), text.end()};
}
std::shared_ptr<network::ResourceRequestBody> BodyOf(const std::string& text) {
  auto body = std::make_shared<network::ResourceRequestBody>();
  body->elements_mutable()->emplace_back(
      network::DataElementBytes(std::vector<std::uint8_t>(text.begin(), text.end())));
  return body;
}

#include "artifact_in_flight_test.h"
#include "emit_admission_test.h"
#include "request_bodies_test.h"
#include "request_body_reads_test.h"
#include "response_bodies_test.h"
#include "response_body_blocks_test.h"
#include "stream_end_vectors_test.h"

void Corpus(reb::ArtifactReceiver& receiver, const std::filesystem::path& output) {
  Configure();
  std::vector<Case> cases;
  const auto exact = Start(101);
  const auto exact_id = Finish(Begin(exact));
  Check(NativeArtifactSocketClient::Get().transfers.at(exact_id)->header.creator_event_id ==
            exact.response,
        "Artifact header preserves actual response creator sequence");
  const auto before_ack = events.size();
  Receive(receiver, exact_id);
  Check(events.size() == before_ack + 1, "Success is emitted only after receiver ACK");
  CheckCapture(exact_id, exact.response, exact.id);
  cases.push_back({"exact", exact, {exact_id}});

  const auto no_ack = Start(102);
  const auto no_ack_id = Finish(Begin(no_ack));
  const auto before_missing_ack = events.size();
  Receive(receiver, no_ack_id, false);
  Check(events.size() == before_missing_ack,
        "Stored artifact without delivered ACK has no success event");
  cases.push_back({"no_ack", no_ack, {}});

  const auto missing_creator = Start(103);
  const auto missing_id = Finish(Begin(missing_creator, false));
  Receive(receiver, missing_id);
  CheckCapture(missing_id, 0, missing_creator.id);
  cases.push_back({"missing_creator", missing_creator, {}});

  const auto generated = Start(104);
  const auto generated_id = NativeArtifactCaptureSink::Get().CaptureGeneratedArtifact(
      reb::NativeArtifactKind::kJavaScript, reb::NativeArtifactCaptureOrigin::kDynamicJavaScript,
      generated.response, 71, kFrame, "https://fixture.test/stack.js",
      mojo_base::BigBuffer(source));
  Receive(receiver, generated_id);
  CheckCapture(generated_id, 0, 0);
  cases.push_back({"generated", generated, {}});

  const auto compiled_id = NativeArtifactCaptureSink::Get().CaptureGeneratedArtifact(
      reb::NativeArtifactKind::kJavaScript, reb::NativeArtifactCaptureOrigin::kCompiledScript,
      generated.response, 71, kFrame, "https://fixture.test/inline", mojo_base::BigBuffer(source));
  Check(compiled_id != 0, "Compiled script text accepted in content capture");
  Receive(receiver, compiled_id);

  // Every way V8 makes a module object has a capture origin of its own, so a
  // stored module says which path created it. A script cannot claim one.
  const std::vector<std::uint8_t> module_bytes{0, 'a', 's', 'm', 1, 0, 0, 0};
  for (const auto origin : {reb::NativeArtifactCaptureOrigin::kWebAssemblyStreaming,
                            reb::NativeArtifactCaptureOrigin::kWebAssemblyEmbedderCompile,
                            reb::NativeArtifactCaptureOrigin::kWebAssemblyImported,
                            reb::NativeArtifactCaptureOrigin::kWebAssemblyDeserialized}) {
    const auto module_id = NativeArtifactCaptureSink::Get().CaptureGeneratedArtifact(
        reb::NativeArtifactKind::kWasm, origin, 0, 71, kFrame, "https://fixture.test/module.wasm",
        mojo_base::BigBuffer(module_bytes));
    Check(module_id != 0, "A module made through any V8 path is accepted");
    Receive(receiver, module_id);
    CheckCapture(module_id, 0, 0);
    Check(NativeArtifactCaptureSink::Get().CaptureGeneratedArtifact(
              reb::NativeArtifactKind::kJavaScript, origin, 0, 71, kFrame,
              "https://fixture.test/module.js", mojo_base::BigBuffer(source)) == 0,
          "A script cannot claim a Wasm creation path");
  }

  const auto runtime = Start(105);
  std::vector<std::uint8_t> initialized(32, 0);
  initialized[0] = 1;
  initialized[1] = 7;
  int runtime_released = 0;
  NativeArtifactCaptureSink::Get().CaptureRuntimeTypedArray(
      42, kSession, 22, false, runtime.response, 71, kFrame, "https://fixture.test/stack.js",
      mojo_base::BigBuffer(source),
      base::ScopedClosureRunner(base::OnceClosure([&] { ++runtime_released; })),
      mojo_base::BigBuffer(initialized),
      base::ScopedClosureRunner(base::OnceClosure([&] { ++runtime_released; })));
  Check(runtime_released == 2, "A typed array and its script return their credit once copied");
  while (!NativeArtifactSocketClient::Get().transfers.empty()) {
    const auto id = NativeArtifactSocketClient::Get().transfers.begin()->first;
    Receive(receiver, id);
    CheckCapture(id, 0, 0);
  }
  cases.push_back({"runtime", runtime, {}});

  const auto ambiguous_a = Start(106, 11);
  const auto ambiguous_b = Start(106, 21);
  const auto ambiguous_id = Finish(Begin(ambiguous_a));
  Receive(receiver, ambiguous_id);
  CheckCapture(ambiguous_id, ambiguous_a.response, ambiguous_a.id);
  cases.push_back({"ambiguous_a", ambiguous_a, {}});
  cases.push_back({"ambiguous_b", ambiguous_b, {}});

  const auto first = Start(107);
  const auto second = Start(108);
  const int first_pipe = Begin(first);
  const int second_pipe = Begin(second);
  const auto second_id = Finish(second_pipe);
  const auto first_id = Finish(first_pipe);
  // Body completion order differs from admission, and ACK order differs from body order.
  Receive(receiver, first_id);
  CheckCapture(first_id, first.response, first.id);
  Receive(receiver, second_id);
  CheckCapture(second_id, second.response, second.id);
  cases.push_back({"out_of_order_a", first, {first_id}});
  cases.push_back({"out_of_order_b", second, {second_id}});
  WriteCases(output, cases);
  RequestBodies(receiver, output);
  ResponseBodies(receiver, output);
  StreamPastExpiry();
  BlockedBodies();
  ResponseBodySchedule(receiver, output);
  record_corpus = false;
  std::cout << "PASS actual sinks/receiver ACK: exact, missing ACK/creator, generated/runtime, "
               "BrowserContext request reuse, out-of-order body and ACK; uint64 roots > 2^53\n";
}
void Lifecycle(reb::ArtifactReceiver& receiver) {
  for (const bool same_session : {false, true}) {
    Configure();
    const auto request = Start(201);
    const int pipe = Begin(request);
    Configure(same_session ? kSession : kSession + 1);
    const auto event_count = events.size();
    Check(Finish(pipe) == 0 && events.size() == event_count,
          "Stale body after emitter reconfiguration cannot enqueue or emit under new generation");

    Configure();
    const auto ack_request = Start(202);
    const auto id = Finish(Begin(ack_request));
    const auto ack = Receive(receiver, id, false);
    Configure(same_session ? kSession : kSession + 1);
    const auto count = events.size();
    NativeArtifactCaptureSink::TransferCompleted(ack.artifact_id, ack.status);
    Check(events.size() == count, "Stale receiver ACK cannot cross emitter generation");
  }
  Configure();
  const auto request = Start(203);
  const int body = Begin(request);
  const auto queued = Finish(Begin(request));
  const auto ack = Receive(receiver, queued, false);
  NativeArtifactCaptureSink::Get().SetEmitter(nullptr, 0, 0, 0);
  Configure();
  const auto count = events.size();
  Check(Finish(body) == 0, "Disabled/re-enabled body is stale even for same session");
  NativeArtifactCaptureSink::TransferCompleted(ack.artifact_id, ack.status);
  Check(events.size() == count, "Disabled/re-enabled ACK cannot create success");

  Configure();
  const int expired_body = Begin(request);
  const auto expired_id = Finish(Begin(request));
  const auto expired_ack = Receive(receiver, expired_id, false);
  const auto before_expiry = events.size();
  base::test_now_ns = 200;
  Check(Finish(expired_body) == 0, "Expired body must not enqueue");
  NativeArtifactCaptureSink::TransferCompleted(expired_ack.artifact_id, expired_ack.status);
  Check(events.size() == before_expiry, "Expiry suppresses body and ACK events");
  std::cout << "PASS same/different-session stale bodies and ACKs, disable/re-enable and expiry\n";
}

// Test bodies, in their original order; the blank line keeps clang-format
// from sorting the two groups together.
#include "admission_test.h"
#include "wasm_filters_test.h"

#include "guest_dependencies_test.h"
#include "probe_host_test.h"
#include "websocket_test.h"

#include "cut_sources_test.h"
#include "service_worker_answers_test.h"
#include "websocket_fixture.h"
#include "websocket_pump_test.h"
#include "websocket_relay_test.h"

#include "websocket_network_model.h"

#include "websocket_equal_test.h"
#include "websocket_relay_random_test.h"
}  // namespace

void NativeWasmExecutionOutcomes(reb::ArtifactReceiver& receiver) {
  record_corpus = false;
  Configure();
  static_assert(static_cast<std::uint16_t>(reb::EventType::kScriptCompiled) ==
                static_cast<std::uint16_t>(reb::NativeProbeType::kScriptCompiled));
  static_assert(static_cast<std::uint16_t>(reb::ArtifactCaptureOrigin::kCompiledScript) ==
                static_cast<std::uint16_t>(reb::NativeArtifactCaptureOrigin::kCompiledScript));
  static_assert(static_cast<std::uint16_t>(reb::EventType::kWasmExecutionOutcome) == 27);
  static_assert(static_cast<std::uint16_t>(reb::EventType::kWasmExecutionOutcome) ==
                static_cast<std::uint16_t>(reb::NativeProbeType::kWasmExecutionOutcome));
  auto& sink = NativeArtifactCaptureSink::Get();
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  const std::vector<std::uint8_t> module{0, 97, 115, 109, 1, 0, 0, 0, 0x11, 0, 0};
  reb::NativeWasmIndirectObservation observation;
  observation.header.session_id = kSession;
  observation.header.frame_id = kFrame;
  observation.header.sequence_number = 3200;
  observation.header.monotonic_time_ns = 99;
  observation.header.process_id = 123;
  observation.header.thread_id = 7;
  observation.execution_context_id = 81;
  observation.document_token_high = 72;
  observation.document_token_low = 73;
  observation.function_index = 1;
  observation.module_byte_offset = 8;
  observation.callee_function_index = 2;
  observation.resolution = reb::NativeWasmIndirectResolution::kResolved;
  observation.source_url = "fixture://native-wasm-execution";
  sink.CaptureWasmIndirect(observation, mojo_base::BigBuffer(module), [] { return true; });
  Check(transfers.size() == 1, "Execution fixture transfers its module");
  const auto id = transfers.begin()->first;
  Receive(receiver, id);
  observation.header.sequence_number = 3201;
  observation.resolution = reb::NativeWasmIndirectResolution::kNull;
  observation.callee_function_index = 0;
  sink.CaptureWasmIndirect(observation, mojo_base::BigBuffer(module), [] { return true; });
  reb::NativeWasmExecutionObservation outcome;
  outcome.header.session_id = kSession;
  outcome.header.frame_id = kFrame;
  outcome.header.sequence_number = 3202;
  outcome.header.monotonic_time_ns = 99;
  outcome.header.process_id = 123;
  outcome.header.thread_id = 7;
  outcome.execution_context_id = 81;
  outcome.document_token_high = 72;
  outcome.document_token_low = 73;
  outcome.invocation_id = 11;
  outcome.function_index = 9;
  outcome.module_byte_offset = 8;
  outcome.related_sample_index = 0;
  outcome.kind = reb::NativeWasmExecutionKind::kTrap;
  outcome.reason = reb::NativeWasmExecutionReason::kSignatureMismatch;
  outcome.known = reb::kNativeWasmExecutionFunctionKnown | reb::kNativeWasmExecutionOffsetKnown;
  outcome.related_stream = reb::NativeWasmExecutionStream::kCallIndirect;
  outcome.source_url = observation.source_url;
  sink.CaptureWasmExecution(outcome, mojo_base::BigBuffer(module), [] { return true; });
  const auto find = [](NativeProbeType type, std::uint64_t sequence) {
    return std::find_if(events.begin(), events.end(), [&](const auto& event) {
      return event.header.type == type && event.header.sequence_number == sequence;
    });
  };
  const auto resolved = find(NativeProbeType::kWasmIndirectObservation, 3200);
  const auto null_entry = find(NativeProbeType::kWasmIndirectObservation, 3201);
  const auto trap = find(NativeProbeType::kWasmExecutionOutcome, 3202);
  Check(resolved != events.end() && null_entry != events.end() && trap != events.end(),
        "Resolved, null and signature-mismatch records are all retained");
  reb::WasmIndirectObservationPayload resolved_payload;
  reb::WasmIndirectObservationPayload null_payload;
  reb::WasmExecutionOutcomePayload trap_payload;
  Check(reb::DecodeWasmIndirectObservationPayload(resolved->inline_payload, resolved_payload) &&
            reb::DecodeWasmIndirectObservationPayload(null_entry->inline_payload, null_payload) &&
            reb::DecodeWasmExecutionOutcomePayload(trap->inline_payload, trap_payload),
        "Execution fixture payloads decode");
  Check(resolved_payload.resolution == 0 && null_payload.resolution == 1 &&
            trap_payload.reason ==
                static_cast<std::uint8_t>(reb::WasmExecutionReason::kSignatureMismatch) &&
            trap_payload.kind == static_cast<std::uint8_t>(reb::WasmExecutionKind::kTrap) &&
            trap_payload.function_index == 9 && trap->header.artifact_id == id &&
            reb::IsValidWasmExecutionOutcome(std::bit_cast<reb::EventRecord>(*trap)),
        "Signature mismatch is a trap record, not resolution null");
  outcome.header.sequence_number = 3203;
  outcome.invocation_id = 12;
  outcome.kind = reb::NativeWasmExecutionKind::kStillExecuting;
  outcome.reason = reb::NativeWasmExecutionReason::kUnknown;
  outcome.function_index = 1;
  sink.CaptureWasmExecution(outcome, mojo_base::BigBuffer(std::span<const std::uint8_t>{}),
                            [] { return true; });
  const auto still = find(NativeProbeType::kWasmExecutionOutcome, 3203);
  Check(still != events.end() && still->header.artifact_id == id,
        "Still-executing binds the one module");
  reb::WasmExecutionOutcomePayload still_payload;
  Check(reb::DecodeWasmExecutionOutcomePayload(still->inline_payload, still_payload) &&
            still_payload.kind ==
                static_cast<std::uint8_t>(reb::WasmExecutionKind::kStillExecuting) &&
            still_payload.reason == 0,
        "Still-executing carries no trap reason");
  outcome.header.sequence_number = 3204;
  outcome.document_token_low = 99;
  outcome.invocation_id = 13;
  sink.CaptureWasmExecution(outcome, mojo_base::BigBuffer(std::span<const std::uint8_t>{}),
                            [] { return true; });
  Check(Payload(events.back()) == "native_wasm_execution_module_unavailable",
        "No module for the document is an explicit gap");
  outcome.document_token_low = 73;
  std::vector<std::uint8_t> other = module;
  other.push_back(1);
  observation.header.sequence_number = 3205;
  observation.resolution = reb::NativeWasmIndirectResolution::kResolved;
  observation.callee_function_index = 2;
  observation.document_token_low = 73;
  sink.CaptureWasmIndirect(observation, mojo_base::BigBuffer(other), [] { return true; });
  Check(transfers.size() == 1, "A second module is its own artifact");
  Receive(receiver, transfers.begin()->first);
  outcome.header.sequence_number = 3206;
  outcome.invocation_id = 14;
  sink.CaptureWasmExecution(outcome, mojo_base::BigBuffer(std::span<const std::uint8_t>{}),
                            [] { return true; });
  Check(Payload(events.back()) == "native_wasm_execution_module_unresolved",
        "Two modules for one document are not guessed");
  std::cout << "PASS native Wasm execution outcome artifact binding\n";
}

int main(int argc, char** argv) {
  try {
    // A process of its own, so nothing before it moves an ID or a number.
    if (argc == 4 && std::string_view(argv[1]) == "--websocket-fixture") {
      WriteWebSocketFixture(argv[2], std::string_view(argv[3]) == "content");
      return 0;
    }
    Check(argc == 3, "Usage: native-artifact-capture OUTPUT AUTHORED_SOURCE");
    const std::filesystem::path output(argv[1]);
    std::filesystem::create_directories(output);
    std::ifstream fixture(argv[2], std::ios::binary);
    Check(static_cast<bool>(fixture), "Authored source fixture opens");
    const std::string text{std::istreambuf_iterator<char>(fixture),
                           std::istreambuf_iterator<char>()};
    source.assign(text.begin(), text.end());
    Check(!source.empty(), "Fixture is not empty");
    static_assert(sizeof(reb::NativeProbeEvent) == sizeof(reb::EventRecord));
    event_wire.open(output / "events.bin", std::ios::binary);
    artifact_wire.open(output / "artifacts.bin", std::ios::binary);
    ack_wire.open(output / "acks.bin", std::ios::binary);
    // Mirrors the production receiver replay, which runs with --allow-sensitive
    // so content-mode request bodies are retained.
    reb::ArtifactReceiver receiver(output / "in-process-artifacts", {.allow_sensitive = true});
    Corpus(receiver, output);
    Lifecycle(receiver);
    ArtifactsInFlightAtCaptureEnd();
    EmitAdmissionAndRefusals();
    StreamEndMatchesContractVectors();
    BrowserStreamCounts();
    Admission(output);
    NativeWasmDispatch(receiver);
    NativeWasmIndirect(receiver);
    NativeWasmSampleBudget(receiver);
    NativeWasmDirectCaller(receiver);
    NativeWasmExecutionOutcomes(receiver);
    NativeGuestDependencies(receiver);
    NativeProbeHostGuestBoundary(receiver);
    NativeProbeHostAfterExit(receiver);
    NativeProbeHostJsDispatchForwarding();
    NativeProbeHostBrowserInternalScope();
    NativeProbeHostWorkerTabLinks();
    NativeProbeHostStackRefusal();
    NativeProbeHostSourceSettled();
    NativeProbeHostStreamEnd();
    NativeProbeHostLastCounts();
    NativeProbeHostHostilePage();
    SessionDeadlineEndsStreams();
    NativeProbeHostRendererTargets();
    NativeProbeHostArtifactCredit();
    CutSources(output);
    ServiceWorkerAnswers();
    NativeProbeHostRecordingRings();
    RequestBodyPolicy(output);
    ResponseBodyLimits(receiver, output);
    WebSockets(output);
    WebSocketPump();
    WebSocketRelay();
    WebSocketEqual();
    WebSocketRelayRandom();
    event_wire.flush();
    artifact_wire.flush();
    ack_wire.flush();
    Check(event_wire.good() && artifact_wire.good() && ack_wire.good(),
          "Native wire files flushed");
    std::cout << "PASS " << assertions
              << " component assertions. Chromium platform/Mojo scheduling "
                 "and socket writer are adapters, not a Brave runtime.\n";
    return 0;
  } catch (const std::exception& error) {
    std::cerr << "FAIL native artifact capture: " << error.what() << '\n';
    return 1;
  }
}
