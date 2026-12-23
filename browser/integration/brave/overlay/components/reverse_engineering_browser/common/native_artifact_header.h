// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_ARTIFACT_HEADER_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_ARTIFACT_HEADER_H_

#include <array>
#include <cstddef>
#include <cstdint>
#include <span>
#include <string_view>
#include <type_traits>

namespace reb {

inline constexpr std::uint32_t kNativeArtifactMagic = 0x41424552U;
inline constexpr std::uint16_t kNativeArtifactProtocolVersion = 1;
inline constexpr std::size_t kNativeArtifactHeaderSize = 128;
inline constexpr std::uint32_t kNativeArtifactAckMagic = 0x4b414252U;
inline constexpr std::size_t kNativeArtifactAckSize = 32;
// url::kMaxURLChars, the longest URL Chromium carries between processes. Only
// a script's own name (a sourceURL comment) can be longer, and such a name is
// handled as a script with no name.
inline constexpr std::uint32_t kNativeArtifactMaxUrlBytes = 2U * 1024U * 1024U;
inline constexpr std::uint32_t kNativeArtifactMaxMimeTypeBytes = 255;
// Artifact content has no size limit. This is the content a renderer has
// handed to the browser that the browser has not yet copied out: script
// sources, Wasm modules, runtime buffers, canvas images and stack scripts. A
// producing thread cannot wait, so this bounds the shared memory a page that
// produces faster than the receiver writes can pin. Past it the record is kept
// and the bytes are not sent. One item larger than the bound goes when nothing
// else is waiting.
inline constexpr std::uint64_t kNativeRendererArtifactCreditBytes = 256ULL * 1024ULL * 1024ULL;
// How long a thread of a complete recording waits for the browser to return
// credit for a script or module text before the text is refused and the
// session is told. The browser copies a buffer out in milliseconds; a wait
// this long means it is not answering.
inline constexpr std::uint64_t kNativeCompleteRecordingCreditWaitNs = 3'000'000'000ULL;
inline constexpr std::uint16_t kNativeArtifactFlagSensitive = 1U << 0U;
// Version 2 streams teed bodies: an open header, then stream frames.
inline constexpr std::uint16_t kNativeArtifactStreamProtocolVersion = 2;
inline constexpr std::uint32_t kNativeArtifactStreamMagic = 0x53424552U;
inline constexpr std::size_t kNativeArtifactStreamFrameSize = 80;
inline constexpr std::size_t kNativeArtifactStreamChunkBytes = 64U * 1024U;

enum class NativeArtifactKind : std::uint16_t {
  kUnknown = 0,
  kJavaScript = 1,
  kWasm = 2,
  kSourceMap = 3,
  kResponseBody = 4,
  kCanvasDataUrl = 5,
  kBytecodeBuffer = 6,
  kWasmGuestAdapter = 7,
  kRequestBody = 8,
  kRequestTarget = 9,
  kRequestHeaders = 10,
  kResponseHeaders = 11,
  kCookieList = 12,
  kStack = 13,
  // The text of V8's error for a Wasm module it refused, beside the bytes.
  kWasmError = 14,
  // One segment of a WebSocket connection's message log
  // (protocol/native-websocket-v1.md).
  kWebSocketMessages = 15,
};

enum class NativeArtifactCaptureOrigin : std::uint16_t {
  kUnknown = 0,
  kNetworkResponse = 1,
  kDynamicJavaScript = 2,
  kWebAssemblyCompile = 3,
  kWebAssemblyModule = 4,
  kWebAssemblyInstantiate = 5,
  kCanvasToDataUrl = 6,
  kRuntimeTypedArray = 7,
  kRuntimeAllocatingScript = 8,
  kNativeWasmGuest = 9,
  kNetworkRequest = 10,
  kRequestStack = 12,
  kStackScript = 13,
  kCompiledScript = 14,
  // Which way the module object was made when none of the three JavaScript
  // API calls above was it (protocol/native-wasm-dispatch-v1.md):
  // compileStreaming and instantiateStreaming, an embedder compile such as an
  // ES module import, a module received through structured clone or IndexedDB,
  // and one rebuilt from V8's code cache.
  kWebAssemblyStreaming = 15,
  kWebAssemblyEmbedderCompile = 16,
  kWebAssemblyImported = 17,
  kWebAssemblyDeserialized = 18,
  // The bytes passed to WebAssembly.validate, which makes no module.
  kWebAssemblyValidate = 19,
  // A script Brave's Shields injected into the page: not the page's own.
  kShieldsInjected = 20,
  kWebSocket = 21,
};

// Transient views: emitters must copy before returning. The script identity is
// native V8 identity scoped by the execution context, never inferred from a URL.
struct NativeRuntimeScript final {
  std::uint64_t script_id = 0;
  bool is_eval = false;
  std::span<const std::uint8_t> source;
  std::uint64_t session_id = 0;
  // Original deferred producer generation; zero is an immediate submission.
  std::uint64_t capture_generation = 0;
};

// True when the content went to the browser, which now owns its credit. False
// when the renderer dropped it (no host bound, or the capture changed) and
// released the credit itself, so the caller must not remember it as stored.
using NativeGeneratedArtifactEmitter = bool (*)(NativeArtifactKind kind,
                                                NativeArtifactCaptureOrigin capture_origin,
                                                std::uint64_t creator_event_id,
                                                std::uint64_t execution_context_id,
                                                std::uint64_t frame_id,
                                                std::string_view source_url,
                                                std::span<const std::uint8_t> content,
                                                const NativeRuntimeScript& script,
                                                std::uint64_t credit_bytes) noexcept;

enum class NativeArtifactReceiveStatus : std::uint32_t {
  kAccepted = 0,
  kEndOfStream = 1,
  kInvalid = 2,
  kTooLarge = 3,
  kSensitiveCaptureDisabled = 4,
  kConflict = 5,
  kIoError = 6,
  // The store's volume would keep less free space than the receiver's reserve.
  kDiskReserve = 7,
};

struct NativeArtifactAck final {
  std::uint32_t magic = kNativeArtifactAckMagic;
  std::uint16_t protocol_version = kNativeArtifactProtocolVersion;
  std::uint16_t ack_size = static_cast<std::uint16_t>(kNativeArtifactAckSize);
  NativeArtifactReceiveStatus status = NativeArtifactReceiveStatus::kInvalid;
  std::uint32_t reserved0 = 0;
  std::uint64_t artifact_id = 0;
  std::array<std::byte, 8> reserved1{};
};

static_assert(sizeof(NativeArtifactAck) == kNativeArtifactAckSize);
static_assert(std::is_standard_layout_v<NativeArtifactAck>);
static_assert(std::is_trivially_copyable_v<NativeArtifactAck>);
static_assert(offsetof(NativeArtifactAck, status) == 8);
static_assert(offsetof(NativeArtifactAck, artifact_id) == 16);

struct NativeArtifactHeader final {
  std::uint32_t magic = kNativeArtifactMagic;
  std::uint16_t protocol_version = kNativeArtifactProtocolVersion;
  std::uint16_t header_size = static_cast<std::uint16_t>(kNativeArtifactHeaderSize);
  NativeArtifactKind kind = NativeArtifactKind::kUnknown;
  std::uint16_t flags = 0;
  std::uint32_t reserved0 = 0;
  std::uint64_t session_id = 0;
  std::uint64_t navigation_id = 0;
  std::uint64_t frame_id = 0;
  std::uint64_t artifact_id = 0;
  std::uint64_t parent_artifact_id = 0;
  std::uint64_t creator_event_id = 0;
  std::uint64_t content_size = 0;
  std::uint32_t url_size = 0;
  std::uint32_t mime_type_size = 0;
  std::array<std::uint8_t, 32> expected_sha256{};
  std::uint64_t execution_context_id = 0;
  NativeArtifactCaptureOrigin capture_origin = NativeArtifactCaptureOrigin::kUnknown;
  std::uint16_t reserved1 = 0;
  std::uint32_t reserved2 = 0;
};

static_assert(sizeof(NativeArtifactHeader) == kNativeArtifactHeaderSize);
static_assert(std::is_standard_layout_v<NativeArtifactHeader>);
static_assert(std::is_trivially_copyable_v<NativeArtifactHeader>);
static_assert(std::has_unique_object_representations_v<NativeArtifactHeader>);
#define REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(member, expected) \
  static_assert(offsetof(NativeArtifactHeader, member) == expected)
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(magic, 0);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(protocol_version, 4);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(header_size, 6);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(kind, 8);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(flags, 10);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(reserved0, 12);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(session_id, 16);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(navigation_id, 24);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(frame_id, 32);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(artifact_id, 40);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(parent_artifact_id, 48);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(creator_event_id, 56);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(content_size, 64);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(url_size, 72);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(mime_type_size, 76);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(expected_sha256, 80);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(execution_context_id, 112);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(capture_origin, 120);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(reserved1, 122);
REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET(reserved2, 124);
#undef REB_ASSERT_NATIVE_ARTIFACT_HEADER_OFFSET

enum class NativeArtifactStreamOp : std::uint16_t {
  kData = 1,
  kCheckpoint = 2,
  kEnd = 3,
  kAbort = 4,
};

// Mirrors reb::ArtifactStreamAbortReason: an abort frame's value. The receiver
// checks each claim against the bytes it holds.
enum class NativeArtifactStreamAbortReason : std::uint64_t {
  kUnstated = 0,
  kNothingToStore = 1,
  kAlreadyStored = 2,
};

// Mirrors reb::ArtifactCompletion: how the response that a script or a module is
// ended, in the end frame, which the receiver writes beside the artifact.
enum class NativeArtifactBodyCompletion : std::uint16_t {
  kWhole = 0,
  kAborted = 1,
  kCancelled = 2,
  kUnobserved = 3,
};

// Mirrors reb::ArtifactStreamFrame.
struct NativeArtifactStreamFrame final {
  std::uint32_t magic = kNativeArtifactStreamMagic;
  std::uint16_t protocol_version = kNativeArtifactStreamProtocolVersion;
  std::uint16_t frame_size = static_cast<std::uint16_t>(kNativeArtifactStreamFrameSize);
  NativeArtifactStreamOp op = NativeArtifactStreamOp::kData;
  NativeArtifactBodyCompletion completion = NativeArtifactBodyCompletion::kWhole;
  std::uint32_t data_size = 0;
  std::uint64_t session_id = 0;
  std::uint64_t artifact_id = 0;
  std::uint64_t value = 0;
  std::uint64_t content_size = 0;
  std::array<std::uint8_t, 32> expected_sha256{};
};

static_assert(sizeof(NativeArtifactStreamFrame) == kNativeArtifactStreamFrameSize);
static_assert(std::is_standard_layout_v<NativeArtifactStreamFrame>);
static_assert(std::is_trivially_copyable_v<NativeArtifactStreamFrame>);
static_assert(std::has_unique_object_representations_v<NativeArtifactStreamFrame>);
static_assert(offsetof(NativeArtifactStreamFrame, op) == 8);
static_assert(offsetof(NativeArtifactStreamFrame, completion) == 10);
static_assert(offsetof(NativeArtifactStreamFrame, data_size) == 12);
static_assert(offsetof(NativeArtifactStreamFrame, session_id) == 16);
static_assert(offsetof(NativeArtifactStreamFrame, artifact_id) == 24);
static_assert(offsetof(NativeArtifactStreamFrame, value) == 32);
static_assert(offsetof(NativeArtifactStreamFrame, content_size) == 40);
static_assert(offsetof(NativeArtifactStreamFrame, expected_sha256) == 48);

// Only the browser-process bridge owns the authenticated receiver connection.
// Renderer probes may submit bounded generated-source bytes to that bridge,
// but must never write files or open the receiver connection themselves.

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_ARTIFACT_HEADER_H_
