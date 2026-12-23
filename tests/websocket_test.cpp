// Overlay producer and core consumer of the WebSocket records and their message
// log (protocol/native-websocket-v1.md). --golden prints every checked record
// with the core verdict for tools/check-websocket-wire.mjs.
#include <bit>
#include <cstddef>
#include <cstdint>
#include <iostream>
#include <span>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "components/reverse_engineering_browser/common/native_probe_event.h"
#include "components/reverse_engineering_browser/common/native_tab_link.h"
#include "components/reverse_engineering_browser/common/native_websocket.h"
#include "reb/artifact.hpp"
#include "reb/event.hpp"
#include "reb/tab_link.hpp"
#include "reb/websocket.hpp"
#include "request_child_check.hpp"

namespace {

int failures = 0;
std::vector<std::pair<std::string, reb::EventRecord>> golden;

void Check(const bool condition, const std::string& message) {
  if (!condition) {
    std::cerr << "FAIL " << message << '\n';
    ++failures;
  }
}

void Case(const std::string& name, const reb::EventRecord& event, const bool valid) {
  golden.emplace_back(name, event);
  Check(reb::IsValidEvent(event) == valid, name);
  if (valid && event.header.request_id != 0) {
    Check(reb_test::StaysRequestChild(event), name + ": the record stays a child of its request");
  }
}

template <typename Core, typename Native>
constexpr bool Same(const Core core, const Native native) {
  return static_cast<std::uint64_t>(core) == static_cast<std::uint64_t>(native);
}

static_assert(Same(reb::EventType::kWebSocketRecorder, reb::NativeProbeType::kWebSocketRecorder) &&
              Same(reb::EventType::kWebSocketOpened, reb::NativeProbeType::kWebSocketOpened) &&
              Same(reb::EventType::kWebSocketMessages, reb::NativeProbeType::kWebSocketMessages) &&
              Same(reb::EventType::kWebSocketClosed, reb::NativeProbeType::kWebSocketClosed));
static_assert(Same(reb::LoaderKind::kWebSocket, reb::NativeLoaderKind::kWebSocket));
static_assert(reb::kWebSocketPayloadVersion == reb::kNativeWebSocketPayloadVersion &&
              reb::kWebSocketRecorderPayloadSize == reb::kNativeWebSocketRecorderPayloadSize &&
              reb::kWebSocketExtensionsBytes == reb::kNativeWebSocketExtensionsBytes &&
              reb::kWebSocketReasonBytes == reb::kNativeWebSocketReasonBytes);
static_assert(Same(reb::WebSocketRecorderState::kStarted,
                   reb::NativeWebSocketRecorderState::kStarted) &&
              Same(reb::WebSocketRecorderState::kEnded,
                   reb::NativeWebSocketRecorderState::kEnded) &&
              reb::kWebSocketRecorderContent == reb::kNativeWebSocketRecorderContent &&
              reb::kWebSocketRecorderLogs == reb::kNativeWebSocketRecorderLogs &&
              reb::kWebSocketRecorderCountsOthers == reb::kNativeWebSocketRecorderCountsOthers);
static_assert(reb::kWebSocketProtocolSelected == reb::kNativeWebSocketProtocolSelected &&
              reb::kWebSocketExtensionsTruncated == reb::kNativeWebSocketExtensionsTruncated &&
              reb::kWebSocketDeflate == reb::kNativeWebSocketDeflate &&
              reb::kWebSocketWireObserved == reb::kNativeWebSocketWireObserved);
static_assert(Same(reb::WebSocketSegmentState::kCaptured,
                   reb::NativeWebSocketSegmentState::kCaptured) &&
              Same(reb::WebSocketSegmentState::kCapturedCut,
                   reb::NativeWebSocketSegmentState::kCapturedCut) &&
              Same(reb::WebSocketSegmentState::kNotCapturedArtifactUnavailable,
                   reb::NativeWebSocketSegmentState::kNotCapturedArtifactUnavailable) &&
              Same(reb::WebSocketSegmentState::kNotCapturedTransferRefused,
                   reb::NativeWebSocketSegmentState::kNotCapturedTransferRefused) &&
              Same(reb::WebSocketSegmentState::kNotCapturedDiskReserve,
                   reb::NativeWebSocketSegmentState::kNotCapturedDiskReserve) &&
              reb::kWebSocketSegmentContent == reb::kNativeWebSocketSegmentContent);
static_assert(Same(reb::WebSocketCloser::kPage, reb::NativeWebSocketCloser::kPage) &&
              Same(reb::WebSocketCloser::kServer, reb::NativeWebSocketCloser::kServer) &&
              Same(reb::WebSocketCloser::kNetwork, reb::NativeWebSocketCloser::kNetwork) &&
              Same(reb::WebSocketCloser::kPageGone, reb::NativeWebSocketCloser::kPageGone) &&
              Same(reb::WebSocketCloser::kBrowser, reb::NativeWebSocketCloser::kBrowser) &&
              Same(reb::WebSocketCloser::kStillOpen, reb::NativeWebSocketCloser::kStillOpen));
static_assert(reb::kWebSocketClosedOpened == reb::kNativeWebSocketClosedOpened &&
              reb::kWebSocketClosedClean == reb::kNativeWebSocketClosedClean &&
              reb::kWebSocketClosedCodePresent == reb::kNativeWebSocketClosedCodePresent &&
              reb::kWebSocketClosedReasonInLog == reb::kNativeWebSocketClosedReasonInLog &&
              reb::kWebSocketClosedWireComplete == reb::kNativeWebSocketClosedWireComplete);
static_assert(
    Same(reb::WebSocketEntryKind::kMessage, reb::NativeWebSocketEntryKind::kMessage) &&
    Same(reb::WebSocketEntryKind::kWireSizes, reb::NativeWebSocketEntryKind::kWireSizes) &&
    Same(reb::WebSocketEntryKind::kPageClose, reb::NativeWebSocketEntryKind::kPageClose) &&
    Same(reb::WebSocketEntryKind::kServerClose, reb::NativeWebSocketEntryKind::kServerClose) &&
    Same(reb::WebSocketEntryKind::kDropped, reb::NativeWebSocketEntryKind::kDropped) &&
    Same(reb::WebSocketEntryKind::kFailed, reb::NativeWebSocketEntryKind::kFailed) &&
    reb::kWebSocketEntryStored == reb::kNativeWebSocketEntryStored &&
    reb::kWebSocketEntryFirst == reb::kNativeWebSocketEntryFirst &&
    reb::kWebSocketEntryLast == reb::kNativeWebSocketEntryLast &&
    reb::kWebSocketEntryClean == reb::kNativeWebSocketEntryClean &&
    reb::kWebSocketLogVersion == reb::kNativeWebSocketLogVersion &&
    reb::kWebSocketLogHeaderBytes == reb::kNativeWebSocketLogHeaderBytes &&
    reb::kWebSocketEntryBytes == reb::kNativeWebSocketEntryBytes);

// A record in the envelope the browser's recorder writes.
reb::EventRecord Record(const reb::NativeProbeType type,
                        const reb::NativeWebSocketPayload& payload,
                        const std::uint64_t artifact_id = 0) {
  reb::NativeProbeEvent event;
  event.header.category = reb::NativeProbeCategory::kNetwork;
  event.header.type = type;
  event.header.session_id = 9;
  event.header.sequence_number = 44;
  event.header.monotonic_time_ns = 1002;
  event.header.process_id = 7;
  event.header.thread_id = 8;
  event.header.artifact_id = artifact_id;
  event.header.payload_size = reb::kNativeWebSocketRecorderPayloadSize;
  if (type != reb::NativeProbeType::kWebSocketRecorder) {
    event.header.payload_size = reb::kNativeRequestPayloadSize;
    event.header.tab_id = 3;
    event.header.frame_id = 0x77;
    event.header.request_id = (1ULL << 48U) + 1;
    event.header.parent_event_id = 41;
    event.header.browser_context_id_high = 11;
    event.header.browser_context_id_low = 12;
    event.header.initiator_process_id = 4242;
    event.header.initiator_request_id = 17;
  }
  event.inline_payload = payload;
  return std::bit_cast<reb::EventRecord>(event);
}

// The same record with one payload byte changed.
reb::EventRecord With(reb::EventRecord event, const std::size_t offset, const std::uint8_t value) {
  event.inline_payload[offset] = std::byte{value};
  return event;
}

void Recorder() {
  reb::NativeWebSocketRecorderSummary summary;
  summary.flags = reb::kNativeWebSocketRecorderContent | reb::kNativeWebSocketRecorderLogs |
                  reb::kNativeWebSocketRecorderCountsOthers;
  const auto type = reb::NativeProbeType::kWebSocketRecorder;
  const auto started = Record(type, reb::EncodeNativeWebSocketRecorder(summary));
  Case("recorder started", started, true);
  summary.connections = 1;
  Case("recorder started with counts", Record(type, reb::EncodeNativeWebSocketRecorder(summary)),
       false);
  summary = {};
  summary.state = reb::NativeWebSocketRecorderState::kEnded;
  summary.connections = 5;
  summary.opened = 4;
  summary.still_open = 1;
  summary.sent_messages = 70;
  summary.received_messages = 80;
  summary.lost_messages = 6;
  summary.segments = 9;
  summary.lost_segments = 2;
  const auto ended = Record(type, reb::EncodeNativeWebSocketRecorder(summary));
  Case("recorder ended", ended, true);
  reb::WebSocketRecorderPayload value;
  Check(reb::DecodeWebSocketRecorder(ended.inline_payload, value) && value.state == 2 &&
            value.connections == 5 && value.opened == 4 && value.still_open == 1 &&
            value.sent_messages == 70 && value.received_messages == 80 &&
            value.lost_messages == 6 && value.segments == 9 && value.lost_segments == 2,
        "recorder round trip");
  Case("recorder with more opened than connections", With(ended, 16, 6), false);
  Case("recorder with more lost segments than segments", With(ended, 64, 10), false);
  Case("recorder with more lost messages than messages", With(ended, 48, 151), false);
  Case("recorder state 3", With(ended, 4, 3), false);
  Case("recorder unknown flag", With(started, 5, 8), false);
  Case("recorder version 2", With(started, 0, 2), false);
  Case("recorder reserved byte", With(started, 6, 1), false);
  Case("recorder tail byte", With(started, 72, 1), false);
  auto event = started;
  event.header.tab_id = 3;
  Case("recorder with a tab", event, false);
  event = started;
  event.header.request_id = 3;
  Case("recorder with a request", event, false);
  event = started;
  event.header.payload_size = 128;
  Case("recorder in a long payload", event, false);
}

void Opened() {
  const auto type = reb::NativeProbeType::kWebSocketOpened;
  reb::NativeWebSocketOpenedSummary summary;
  summary.status_code = 101;
  summary.requested_protocol_count = 2;
  summary.selected_protocol_length = 4;
  summary.flags = reb::kNativeWebSocketProtocolSelected | reb::kNativeWebSocketWireObserved;
  reb::SetNativeWebSocketExtensions("permessage-deflate; client_max_window_bits=15", summary);
  const auto opened = Record(type, reb::EncodeNativeWebSocketOpened(summary));
  Case("opened", opened, true);
  reb::WebSocketOpenedPayload value;
  Check(reb::DecodeWebSocketOpened(opened.inline_payload, value) && value.status_code == 101 &&
            value.requested_protocol_count == 2 && value.selected_protocol_length == 4 &&
            value.flags == 0x0d &&
            std::string_view(value.extensions.data(), value.extensions_length) ==
                "permessage-deflate; client_max_window_bits=15",
        "opened round trip");
  Case("opened with no protocol and no extension",
       Record(type, reb::EncodeNativeWebSocketOpened({})), true);
  reb::NativeWebSocketOpenedSummary cut;
  reb::SetNativeWebSocketExtensions(std::string(113, 'x'), cut);
  Check(cut.extensions_length == 112 && (cut.flags & reb::kNativeWebSocketExtensionsTruncated) != 0,
        "long extensions are cut and say so");
  Case("opened with cut extensions", Record(type, reb::EncodeNativeWebSocketOpened(cut)), true);
  // A header may have a tab wherever it may have a space.
  reb::NativeWebSocketOpenedSummary tabbed;
  reb::SetNativeWebSocketExtensions("permessage-deflate;\tclient_max_window_bits=15", tabbed);
  Case("opened with a tab in its extensions",
       Record(type, reb::EncodeNativeWebSocketOpened(tabbed)), true);
  Check(std::string_view(tabbed.extensions.data(), tabbed.extensions_length) ==
            "permessage-deflate; client_max_window_bits=15",
        "a tab in the extensions is written as a space");
  Case("opened cut flag without a full field", With(opened, 4, 0x0f), false);
  Case("opened protocol flag without a length", With(opened, 10, 0), false);
  Case("opened protocol the page did not ask for", With(opened, 8, 0), false);
  Case("opened deflate flag without the extension", With(opened, 16, 'q'), false);
  Case("opened control character in extensions", With(opened, 40, 10), false);
  Case("opened bytes after the extensions", With(opened, 127, 1), false);
  Case("opened unknown flag", With(opened, 4, 0x1d), false);
  Case("opened reserved byte", With(opened, 5, 1), false);
  Case("opened status 7", With(With(opened, 6, 7), 7, 0), false);
  auto event = opened;
  event.header.artifact_id = 5;
  Case("opened with an artifact", event, false);
  event = opened;
  event.header.parent_event_id = 0;
  Case("opened without its request", event, false);
  event = opened;
  event.header.parent_event_id = event.header.sequence_number;
  Case("opened that is its own parent", event, false);
  event = opened;
  event.header.request_id = 0;
  Case("opened with no request ID", event, false);
  event = opened;
  event.header.category = reb::EventCategory::kVm;
  Case("opened outside network", event, false);
}

void Messages() {
  const auto type = reb::NativeProbeType::kWebSocketMessages;
  reb::NativeWebSocketSegmentSummary summary;
  summary.flags = reb::kNativeWebSocketSegmentContent;
  summary.index = 2;
  summary.entries = 5;
  // One message ends here that an earlier segment started.
  summary.sent = {.first = 10, .started = 2, .finished = 3, .bytes = 400};
  summary.received = {.first = 0, .started = 1, .finished = 0, .bytes = 90};
  summary.log_length = 32 + 5 * 32 + 490;
  summary.first_time_ns = 900;
  summary.sha256.fill(0xab);
  const auto stored = Record(type, reb::EncodeNativeWebSocketMessages(summary), 6000);
  Case("messages captured", stored, true);
  reb::WebSocketMessagesPayload value;
  Check(reb::DecodeWebSocketMessages(stored.inline_payload, value) && value.state == 1 &&
            value.flags == 1 && value.index == 2 && value.entries == 5 && value.sent.first == 10 &&
            value.sent.started == 2 && value.sent.finished == 3 && value.sent.bytes == 400 &&
            value.received.first == 0 && value.received.started == 1 &&
            value.received.finished == 0 && value.received.bytes == 90 && value.log_length == 682 &&
            value.first_time_ns == 900 && value.sha256[31] == 0xab,
        "messages round trip");
  summary.state = reb::NativeWebSocketSegmentState::kCapturedCut;
  Case("messages cut", Record(type, reb::EncodeNativeWebSocketMessages(summary), 6000), true);
  Case("messages captured without an artifact",
       Record(type, reb::EncodeNativeWebSocketMessages(summary)), false);
  summary.sha256 = {};
  Case("messages captured without a digest",
       Record(type, reb::EncodeNativeWebSocketMessages(summary), 6000), false);
  for (const auto state : {reb::NativeWebSocketSegmentState::kNotCapturedArtifactUnavailable,
                           reb::NativeWebSocketSegmentState::kNotCapturedTransferRefused,
                           reb::NativeWebSocketSegmentState::kNotCapturedDiskReserve}) {
    summary.state = state;
    const std::string name = "messages state " + std::to_string(static_cast<int>(state));
    Case(name, Record(type, reb::EncodeNativeWebSocketMessages(summary)), true);
    Case(name + " with an artifact",
         Record(type, reb::EncodeNativeWebSocketMessages(summary), 6000), false);
  }
  Case("messages state 12", With(Record(type, reb::EncodeNativeWebSocketMessages(summary)), 4, 12),
       false);
  Case("messages unknown flag", With(stored, 5, 2), false);
  Case("messages without an entry", With(stored, 12, 0), false);
  Case("messages shorter than their entries", With(stored, 12, 21), false);
  Case("messages without a time", With(With(stored, 72, 0), 73, 0), false);
  Case("messages ending two they did not start", With(stored, 28, 4), false);
  Case("messages ending one nothing started", With(With(stored, 16, 0), 28, 3), false);
  Case("messages reserved byte", With(stored, 80, 1), false);
  // Counts no connection gets to: 2^53 is the last that counts.
  const auto exact = With(With(stored, 16, 0), 22, 0x20);
  Case("messages numbered past 2^53", exact, false);
  Case("messages up to 2^53", With(With(exact, 24, 0), 28, 1), true);
  Case("messages numbered at the end of 64 bits", With(With(stored, 23, 0xff), 22, 0xff), false);
  Case("messages with 2^53 bytes", With(With(With(stored, 32, 0), 33, 0), 38, 0x20), true);
  Case("messages with more than 2^53 bytes", With(stored, 38, 0x20), false);
  Case("messages received with more than 2^53 bytes", With(stored, 62, 0x20), false);
  Case("messages with more starts than entries", With(With(stored, 24, 5), 28, 4), false);
  Case("messages with more ends than entries", With(With(With(stored, 24, 4), 28, 5), 52, 1),
       false);
}

void Closed() {
  const auto type = reb::NativeProbeType::kWebSocketClosed;
  reb::NativeWebSocketClosedSummary summary;
  summary.closer = reb::NativeWebSocketCloser::kPage;
  summary.flags = reb::kNativeWebSocketClosedOpened | reb::kNativeWebSocketClosedClean |
                  reb::kNativeWebSocketClosedCodePresent | reb::kNativeWebSocketClosedReasonInLog |
                  reb::kNativeWebSocketClosedWireComplete;
  summary.code = 1000;
  summary.status_code = 101;
  summary.reason_length = 4;
  summary.segments = 3;
  summary.lost_segments = 1;
  summary.sent = {.messages = 12, .bytes = 400, .wire_bytes = 300, .lost = 2};
  summary.received = {.messages = 1, .bytes = 90, .wire_bytes = 91, .lost = 0};
  summary.control_frames = 7;
  const auto closed = Record(type, reb::EncodeNativeWebSocketClosed(summary));
  Case("closed", closed, true);
  reb::WebSocketClosedPayload value;
  Check(reb::DecodeWebSocketClosed(closed.inline_payload, value) && value.closer == 1 &&
            value.flags == 0x1f && value.code == 1000 && value.net_error == 0 &&
            value.status_code == 101 && value.reason_length == 4 && value.segments == 3 &&
            value.lost_segments == 1 && value.sent.messages == 12 && value.sent.bytes == 400 &&
            value.sent.wire_bytes == 300 && value.sent.lost == 2 && value.received.messages == 1 &&
            value.received.bytes == 90 && value.received.wire_bytes == 91 &&
            value.received.lost == 0 && value.control_frames == 7,
        "closed round trip");
  Case("closed by nobody", With(closed, 4, 0), false);
  Case("closed by an unknown side", With(closed, 4, 7), false);
  Case("closed clean while still open", With(closed, 4, 6), false);
  Case("closed unknown flag", With(closed, 5, 0x3f), false);
  Case("closed code flag without a code", With(With(closed, 6, 0), 7, 0), false);
  Case("closed messages on a connection that never opened", With(closed, 5, 0), false);
  Case("closed reason flag without a reason", With(closed, 14, 0), false);
  Case("closed with more lost than sent", With(closed, 48, 13), false);
  Case("closed with more lost segments than segments", With(closed, 20, 4), false);
  Case("closed reserved byte", With(closed, 96, 1), false);
  for (const std::size_t offset : {24U, 32U, 40U, 56U, 64U, 72U}) {
    const std::string name = "closed with a count at " + std::to_string(offset);
    Case(name + " past 2^53", With(closed, offset + 6, 0x20), false);
    Case(name + " of 2^53", With(With(With(closed, offset, 0), offset + 1, 0), offset + 6, 0x20),
         true);
  }
  reb::NativeWebSocketClosedSummary refused;
  refused.net_error = -102;
  refused.status_code = 403;
  refused.reason_length = 40;
  const auto failed = Record(type, reb::EncodeNativeWebSocketClosed(refused));
  Case("closed before it opened", failed, true);
  Check(reb::DecodeWebSocketClosed(failed.inline_payload, value) && value.net_error == -102,
        "net error is signed");
  Case("closed with a positive error", With(failed, 11, 0), false);
  reb::NativeWebSocketClosedSummary open;
  open.closer = reb::NativeWebSocketCloser::kStillOpen;
  open.flags = reb::kNativeWebSocketClosedOpened;
  open.sent.messages = 3;
  const auto still = Record(type, reb::EncodeNativeWebSocketClosed(open));
  Case("still open", still, true);
  Case("still open with an error",
       With(With(With(With(still, 8, 0xff), 9, 0xff), 10, 0xff), 11, 0xff), false);
}

void Log() {
  const std::string text = "hello";
  const std::vector<std::uint8_t> hello(text.begin(), text.end());
  std::vector<std::uint8_t> bytes;
  reb::AppendNativeWebSocketLogHeader(bytes, 3, 10, 20);
  reb::NativeWebSocketEntry entry;
  entry.direction = 2;
  entry.opcode = 1;
  entry.flags = reb::kNativeWebSocketEntryStored | reb::kNativeWebSocketEntryFirst |
                reb::kNativeWebSocketEntryLast;
  entry.message = 20;
  entry.time_ns = 77;
  entry.length = hello.size();
  reb::AppendNativeWebSocketEntry(bytes, entry, hello);
  // A metadata session names the size and keeps no byte of it.
  entry.flags = reb::kNativeWebSocketEntryFirst;
  entry.message = 21;
  reb::AppendNativeWebSocketEntry(bytes, entry, hello);
  reb::NativeWebSocketEntry dropped;
  dropped.kind = reb::NativeWebSocketEntryKind::kDropped;
  dropped.code = 1006;
  dropped.time_ns = 78;
  reb::AppendNativeWebSocketEntry(bytes, dropped, {});
  Check(bytes.size() == 32 + 32 + 5 + 32 + 32, "log layout");

  reb::WebSocketLogReader reader(std::as_bytes(std::span(bytes)));
  Check(reader.has_header() && reader.header().segment == 3 && reader.header().first_sent == 10 &&
            reader.header().first_received == 20 && !reader.whole(),
        "log header");
  reb::WebSocketLogEntry read;
  Check(reader.Next(read) && read.kind == 1 && read.direction == 2 && read.message == 20 &&
            read.time_ns == 77 && read.bytes.size() == 5 && read.bytes[0] == std::byte{'h'},
        "stored entry");
  Check(reader.Next(read) && read.message == 21 && read.length == 5 && read.bytes.empty(),
        "entry without its bytes");
  Check(reader.Next(read) && read.kind == 5 && read.code == 1006, "dropped entry");
  Check(!reader.Next(read) && reader.whole(), "log end");

  // An entry it refuses is passed over and counted, and what follows is read:
  // one of a kind that came later, and one with a reason longer than any.
  for (const auto& [offset, damage] :
       {std::pair<std::size_t, std::uint8_t>{32, 9}, {32 + 16, 0}, {32 + 2, 7}}) {
    auto odd = bytes;
    odd[offset] = damage;
    reb::WebSocketLogReader past(std::as_bytes(std::span(odd)));
    Check(past.Next(read) && read.message == 21 && past.Next(read) && read.kind == 5 &&
              !past.Next(read) && past.refused() == 1 && !past.whole(),
          "goes on after entry damage at " + std::to_string(offset));
  }
  auto reasons = bytes;
  reb::NativeWebSocketEntry shouted;
  shouted.kind = reb::NativeWebSocketEntryKind::kPageClose;
  shouted.flags = reb::kNativeWebSocketEntryStored;
  shouted.time_ns = 79;
  shouted.length = 200;
  reb::AppendNativeWebSocketEntry(reasons, shouted, std::vector<std::uint8_t>(200, 'x'));
  reb::AppendNativeWebSocketEntry(reasons, dropped, {});
  reb::WebSocketLogReader past(std::as_bytes(std::span(reasons)));
  std::size_t kept = 0;
  while (past.Next(read)) {
    ++kept;
  }
  Check(kept == 4 && past.refused() == 1 && !past.whole(), "goes on after a reason of 200 bytes");

  // Cut anywhere, it reads up to the last whole entry and says it is not whole.
  for (std::size_t size = 0; size < bytes.size(); ++size) {
    reb::WebSocketLogReader cut(std::as_bytes(std::span(bytes)).first(size));
    std::size_t entries = 0;
    while (cut.Next(read)) {
      ++entries;
    }
    const std::size_t whole = size >= 101 ? 2U : size >= 69 ? 1U : 0U;
    Check(entries == whole && cut.whole() == (size == 32 || size == 69 || size == 101),
          "log cut at " + std::to_string(size));
  }
  // The length is the reader's to check: it may name bytes that do not exist.
  auto lying = bytes;
  lying[32 + 31] = 0xff;
  reb::WebSocketLogReader hostile(std::as_bytes(std::span(lying)));
  Check(!hostile.Next(read) && !hostile.whole(), "entry longer than the log");
  for (const std::size_t offset : {0U, 8U, 10U}) {
    auto other = bytes;
    ++other[offset];
    Check(!reb::WebSocketLogReader(std::as_bytes(std::span(other))).has_header(),
          "foreign log header byte " + std::to_string(offset));
  }

  Check(reb::NativeWebSocketSegmentAge(0) == 1'000'000'000 &&
            reb::NativeWebSocketSegmentAge(64'000'000'000) == 2'000'000'000 &&
            reb::NativeWebSocketSegmentAge(3'600'000'000'000) == 10'000'000'000,
        "segment age grows with the connection's");
}

}  // namespace

int main(const int argc, char** argv) {
  Recorder();
  Opened();
  Messages();
  Closed();
  Log();
  if (argc == 2 && std::string_view(argv[1]) == "--golden") {
    std::string json;
    std::cout << '[';
    for (std::size_t index = 0; index < golden.size(); ++index) {
      reb::WriteEventJson(golden[index].second, json);
      std::cout << (index ? ",\n" : "\n") << "{\"name\":\"" << golden[index].first
                << "\",\"valid\":" << (reb::IsValidEvent(golden[index].second) ? "true" : "false")
                << ",\"event\":" << json << '}';
    }
    std::cout << "\n]\n";
    return failures == 0 ? 0 : 1;
  }
  if (failures == 0) {
    std::cout << "PASS WebSocket records: " << golden.size()
              << " records and the message log; overlay and core agree\n";
  }
  return failures == 0 ? 0 : 1;
}
