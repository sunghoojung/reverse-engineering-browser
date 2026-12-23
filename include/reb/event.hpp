#ifndef REB_EVENT_HPP_
#define REB_EVENT_HPP_

#include <array>
#include <bit>
#include <cstddef>
#include <cstdint>
#include <span>
#include <string>
#include <string_view>
#include <type_traits>

namespace reb {
// Raw event envelope ABI is supported only on little-endian targets.
static_assert(std::endian::native == std::endian::little);

inline constexpr std::uint16_t kEventProtocolVersion = 3;
inline constexpr std::size_t kInlinePayloadSize = 128;
inline constexpr std::size_t kEventRecordReservedSize = 48;

enum class EventCategory : std::uint16_t {
  kUnknown = 0,
  kCanvas = 1,
  kWebGl = 2,
  kWebAudio = 3,
  kNavigator = 4,
  kPermissions = 5,
  kStorage = 6,
  kWebRtc = 7,
  kWasm = 8,
  kNetwork = 9,
  kVm = 10,
  kArtifact = 11,
  kRuntime = 12,
};

enum class EventType : std::uint16_t {
  kUnknown = 0,
  kApiCall = 1,
  kPropertyRead = 2,
  kModuleCompiled = 3,
  kModuleInstantiated = 4,
  kRequestStarted = 5,
  kResponseCompleted = 6,
  kGap = 7,
  kRequestInitiated = 8,
  kRequestRedirected = 9,
  kResponseStarted = 10,
  kRequestCompleted = 11,
  kRequestFailed = 12,
  kVmFinding = 13,
  kArtifactCaptured = 14,
  kArtifactCaptureFailed = 15,
  kVmDispatchSample = 16,
  kWasmDispatchObservation = 17,
  kWasmGuestDispatch = 18,
  kWasmGuestInvocation = 19,
  kWasmIndirectObservation = 20,
  // The only definition of this number; see protocol/native-js-dispatch-v1.md.
  kJsDispatchObservation = 21,
  // Request body summary and content-mode request target, see
  // protocol/native-network-v2.md.
  kRequestBody = 22,
  kRequestTarget = 23,
  // The only definitions of these numbers; see protocol/native-js-invocation-v1.md.
  kJsInvocationStart = 24,
  kJsInvocationSettle = 25,
  kJsInvocationRequest = 26,
  // Trap or still-executing follow-up for one host-visible Wasm call.
  // See protocol/native-wasm-dispatch-v1.md.
  kWasmExecutionOutcome = 27,
  // Compact identities for Wasm samples a budget refused. Not full observations.
  // See protocol/native-wasm-dispatch-v1.md.
  kWasmDispatchOverflow = 28,
  kWasmIndirectOverflow = 29,
  // Header block summaries, see protocol/native-network-v3.md.
  kRequestHeaders = 30,
  kResponseHeaders = 31,
  // Cookie records, see "Cookies" in protocol/native-network-v3.md.
  kCookieList = 32,
  // What happened to a response body, see protocol/native-network-v3.md.
  kResponseBody = 33,
  // Request initiator stack and the script identities it names.
  // See protocol/native-network-v3.md.
  kRequestInitiatorStack = 34,
  kScriptIdentity = 35,
  // Counted browser-internal exclusion; see protocol/native-network-v3.md.
  kCaptureExclusion = 36,
  // Worker client tabs and the request that names them; same contract.
  kTabSet = 37,
  kRequestTabLink = 38,
  kScriptCookie = 39,
  // See protocol/native-debugger-observation-v1.md.
  kRequestWatchMatch = 40,
  kListenerDispatch = 41,
  kTimerObservation = 42,
  kCspViolation = 43,
  kExceptionObservation = 44,
  kDomMutation = 45,
  // Navigation and async task callers; see protocol/native-network-v3.md.
  kNavigationInitiatorStack = 46,
  kNavigationInitiatorLink = 47,
  kAsyncTaskStack = 48,
  // Extension traffic recorded by opt-in; see protocol/native-network-v3.md.
  kRequestExtensionLink = 50,
  // One successful V8 compile. See protocol/native-compiled-scripts-v3.md.
  kScriptCompiled = 51,
  // A load Blink answered from a resource it held; see protocol/native-network-v3.md.
  kMemoryCacheReuse = 52,
  // Written only by the broker, in place of a record it refused at
  // validation; never accepted from a producer. See protocol/broker-refusal-v1.md.
  kBrokerRefusal = 53,
  // A producer's account of one event stream when it ends: the sequence
  // numbers it issued and the drops it counted. See
  // protocol/capture-completeness-v1.md.
  kCaptureStreamEnd = 54,
  // WebSocket connections and their messages; see
  // protocol/native-websocket-v1.md.
  kWebSocketRecorder = 55,
  kWebSocketOpened = 56,
  kWebSocketMessages = 57,
  kWebSocketClosed = 58,
  // The pausing debugger acted; never what it saw. Numbers 70 to 75 stay
  // reserved for it. See protocol/native-debugger-pause-v1.md.
  kDebuggerAttached = 66,
  kDebuggerPaused = 67,
  kDebuggerResumed = 68,
  kDebuggerBreakpoint = 69,
};

enum class EventFlag : std::uint16_t {
  kNone = 0,
  kPayloadTruncated = 1U << 0U,
  kFromCache = 1U << 1U,
  kFromServiceWorker = 1U << 2U,
};

struct EventHeader final {
  std::uint16_t protocol_version = kEventProtocolVersion;
  std::uint16_t header_size = sizeof(EventHeader);
  EventCategory category = EventCategory::kUnknown;
  EventType type = EventType::kUnknown;
  std::uint32_t payload_size = 0;
  // Browser-global top-level FrameTreeNode identifier. Zero means the event
  // could not be attributed to a browser tab.
  std::uint32_t tab_id = 0;
  std::uint64_t sequence_number = 0;
  std::uint64_t monotonic_time_ns = 0;
  std::uint64_t session_id = 0;
  std::uint32_t process_id = 0;
  std::uint32_t thread_id = 0;
  std::uint64_t navigation_id = 0;
  std::uint64_t frame_id = 0;
  std::uint64_t artifact_id = 0;
  std::uint64_t parent_event_id = 0;
  std::uint64_t request_id = 0;
  std::uint64_t browser_context_id_high = 0;
  std::uint64_t browser_context_id_low = 0;
  std::int64_t encoded_data_length = 0;
  std::int64_t decoded_body_length = 0;
  std::int32_t status_code = 0;
  std::int32_t error_code = 0;
  std::uint16_t resource_type = 0;
  std::uint16_t flags = 0;
  std::uint32_t initiator_request_id = 0;
  std::uint32_t initiator_process_id = 0;
  // SchemeClass and LoaderKind of a request record
  // (protocol/native-network-v3.md), else 0.
  std::uint8_t scheme_class = 0;
  std::uint8_t loader_kind = 0;
  std::uint16_t reserved2 = 0;
};

struct alignas(64) EventRecord final {
  EventHeader header{};
  std::array<std::byte, kInlinePayloadSize> inline_payload{};
  std::array<std::byte, kEventRecordReservedSize> reserved{};
};

static_assert(std::is_standard_layout_v<EventHeader>);
static_assert(std::is_trivially_copyable_v<EventHeader>);
static_assert(std::is_standard_layout_v<EventRecord>);
static_assert(std::is_trivially_copyable_v<EventRecord>);
static_assert(std::has_unique_object_representations_v<EventHeader>);
static_assert(std::has_unique_object_representations_v<EventRecord>);
#define REB_ASSERT_EVENT_HEADER_OFFSET(member, expected) \
  static_assert(offsetof(EventHeader, member) == expected)
REB_ASSERT_EVENT_HEADER_OFFSET(protocol_version, 0);
REB_ASSERT_EVENT_HEADER_OFFSET(header_size, 2);
REB_ASSERT_EVENT_HEADER_OFFSET(category, 4);
REB_ASSERT_EVENT_HEADER_OFFSET(type, 6);
REB_ASSERT_EVENT_HEADER_OFFSET(payload_size, 8);
REB_ASSERT_EVENT_HEADER_OFFSET(tab_id, 12);
REB_ASSERT_EVENT_HEADER_OFFSET(sequence_number, 16);
REB_ASSERT_EVENT_HEADER_OFFSET(monotonic_time_ns, 24);
REB_ASSERT_EVENT_HEADER_OFFSET(session_id, 32);
REB_ASSERT_EVENT_HEADER_OFFSET(process_id, 40);
REB_ASSERT_EVENT_HEADER_OFFSET(thread_id, 44);
REB_ASSERT_EVENT_HEADER_OFFSET(navigation_id, 48);
REB_ASSERT_EVENT_HEADER_OFFSET(frame_id, 56);
REB_ASSERT_EVENT_HEADER_OFFSET(artifact_id, 64);
REB_ASSERT_EVENT_HEADER_OFFSET(parent_event_id, 72);
REB_ASSERT_EVENT_HEADER_OFFSET(request_id, 80);
REB_ASSERT_EVENT_HEADER_OFFSET(browser_context_id_high, 88);
REB_ASSERT_EVENT_HEADER_OFFSET(browser_context_id_low, 96);
REB_ASSERT_EVENT_HEADER_OFFSET(encoded_data_length, 104);
REB_ASSERT_EVENT_HEADER_OFFSET(decoded_body_length, 112);
REB_ASSERT_EVENT_HEADER_OFFSET(status_code, 120);
REB_ASSERT_EVENT_HEADER_OFFSET(error_code, 124);
REB_ASSERT_EVENT_HEADER_OFFSET(resource_type, 128);
REB_ASSERT_EVENT_HEADER_OFFSET(flags, 130);
REB_ASSERT_EVENT_HEADER_OFFSET(initiator_request_id, 132);
REB_ASSERT_EVENT_HEADER_OFFSET(initiator_process_id, 136);
REB_ASSERT_EVENT_HEADER_OFFSET(scheme_class, 140);
REB_ASSERT_EVENT_HEADER_OFFSET(loader_kind, 141);
REB_ASSERT_EVENT_HEADER_OFFSET(reserved2, 142);
#undef REB_ASSERT_EVENT_HEADER_OFFSET
static_assert(sizeof(EventHeader) == 144);
static_assert(sizeof(EventRecord) == 320);
static_assert(alignof(EventRecord) == 64);
static_assert(offsetof(EventRecord, inline_payload) == 144);
static_assert(offsetof(EventRecord, reserved) == 272);

[[nodiscard]] EventRecord MakeEvent(EventCategory category,
                                    EventType type,
                                    std::uint64_t sequence_number,
                                    std::uint64_t monotonic_time_ns,
                                    std::uint64_t session_id) noexcept;

[[nodiscard]] bool SetInlinePayload(EventRecord& event,
                                    std::span<const std::byte> payload) noexcept;
[[nodiscard]] bool SetInlinePayload(EventRecord& event, std::string_view payload) noexcept;
void SetInlinePayloadPrefix(EventRecord& event, std::string_view payload) noexcept;

[[nodiscard]] std::span<const std::byte> InlinePayload(const EventRecord& event) noexcept;

[[nodiscard]] bool IsValidEvent(const EventRecord& event) noexcept;
// The fixed fields, widest numeric values, and bounded hex payload fit this
// serialization budget. This is not a wire-record size or an admission rule.
inline constexpr std::size_t kMaxEventJsonBytes = 1280;
// Replace the output while retaining its capacity for the next record.
void WriteEventJson(const EventRecord& event, std::string& output);
[[nodiscard]] std::string EventToJson(const EventRecord& event);

[[nodiscard]] std::string_view EventCategoryName(EventCategory category) noexcept;
[[nodiscard]] std::string_view EventTypeName(EventType type) noexcept;

}  // namespace reb

#endif  // REB_EVENT_HPP_
