// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/browser/native_artifact_capture_sink.h"

#include <algorithm>
#include <array>
#include <bit>
#include <cstddef>
#include <cstdint>
#include <iterator>
#include <limits>
#include <memory>
#include <span>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/location.h"
#include "base/process/process_handle.h"
#include "base/task/sequenced_task_runner.h"
#include "base/task/thread_pool.h"
#include "base/threading/platform_thread.h"
#include "base/time/time.h"
#include "brave/components/reverse_engineering_browser/browser/native_network_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_probe_session.h"
#include "brave/components/reverse_engineering_browser/browser/native_response_body_capture.h"
#include "brave/components/reverse_engineering_browser/browser/native_websocket_capture.h"
#include "brave/components/reverse_engineering_browser/common/native_artifact_body_tee.h"
#include "brave/components/reverse_engineering_browser/common/native_js_invocation.h"
#include "brave/components/reverse_engineering_browser/common/native_request_namespace.h"
#include "crypto/hash.h"
#include "net/base/net_errors.h"
#include "services/network/public/cpp/data_element.h"
#include "services/network/public/cpp/resource_request.h"
#include "services/network/public/cpp/resource_request_body.h"
#include "services/network/public/mojom/url_response_head.mojom.h"
#include "url/gurl.h"
#include "url/url_constants.h"

namespace reb {
namespace {

// NativeProbeEvent has no padding, so equal bytes mean equal records.
bool SameEventBytes(const NativeProbeEvent& left, const NativeProbeEvent& right) {
  using Bytes = std::array<std::uint8_t, sizeof(NativeProbeEvent)>;
  return std::bit_cast<Bytes>(left) == std::bit_cast<Bytes>(right);
}

constexpr std::size_t kRuntimeTypedArrayMinBytes = 32;
constexpr std::uint64_t kExpiryFlushLeadNs = 250'000'000;
// Live guest documents bound per session across all renderers.
constexpr std::size_t kGuestBindingLimit = 16;
// Synced with blink.mojom.ResourceType.kScript. MIME classification below also
// covers module and worker script requests that use another resource type.
constexpr int kScriptResourceType = 3;

bool IsJavaScriptMimeType(const std::string_view mime_type) noexcept {
  return mime_type == "application/ecmascript" || mime_type == "application/javascript" ||
         mime_type == "application/x-ecmascript" || mime_type == "application/x-javascript" ||
         mime_type == "text/ecmascript" || mime_type == "text/javascript" ||
         mime_type == "text/javascript1.0" || mime_type == "text/javascript1.1" ||
         mime_type == "text/javascript1.2" || mime_type == "text/javascript1.3" ||
         mime_type == "text/javascript1.4" || mime_type == "text/javascript1.5" ||
         mime_type == "text/jscript" || mime_type == "text/livescript" ||
         mime_type == "text/x-ecmascript" || mime_type == "text/x-javascript";
}

NativeArtifactKind Classify(const network::ResourceRequest& request,
                            const network::mojom::URLResponseHead& response_head) {
  if (response_head.mime_type == "application/wasm") {
    return NativeArtifactKind::kWasm;
  }
  if (request.resource_type == kScriptResourceType ||
      IsJavaScriptMimeType(response_head.mime_type)) {
    return NativeArtifactKind::kJavaScript;
  }
  return NativeArtifactKind::kUnknown;
}

std::string StatusName(const NativeArtifactReceiveStatus status) {
  switch (status) {
    case NativeArtifactReceiveStatus::kAccepted:
      return "accepted";
    case NativeArtifactReceiveStatus::kEndOfStream:
      return "end_of_stream";
    case NativeArtifactReceiveStatus::kInvalid:
      return "invalid";
    case NativeArtifactReceiveStatus::kTooLarge:
      return "too_large";
    case NativeArtifactReceiveStatus::kSensitiveCaptureDisabled:
      return "sensitive_capture_disabled";
    case NativeArtifactReceiveStatus::kConflict:
      return "conflict";
    case NativeArtifactReceiveStatus::kIoError:
      return "io_error";
    case NativeArtifactReceiveStatus::kDiskReserve:
      return "disk_reserve";
  }
  return "unknown";
}

// What the artifact_captured of a script or a module that nothing showed to be
// whole says in place of `accepted`.
const char* CompletionName(const NativeArtifactBodyCompletion completion) {
  switch (completion) {
    case NativeArtifactBodyCompletion::kAborted:
      return "aborted";
    case NativeArtifactBodyCompletion::kCancelled:
      return "cancelled";
    case NativeArtifactBodyCompletion::kUnobserved:
      return "completion_unobserved";
    case NativeArtifactBodyCompletion::kWhole:
      break;
  }
  return "accepted";
}

// Why a stream did not open: no room for its metadata, or no writer.
const char* OpenFailure(const NativeArtifactStream& stream) {
  return stream.state() == NativeArtifactStreamState::kMemoryLimit ? "active_memory_limit"
                                                                   : "transfer_disconnected";
}

// Queues `content` in one frame. False when the writer is gone. BigBuffer may
// be shared memory the renderer can still write, so it is copied once here,
// before anything reads it.
bool EnqueueWhole(const NativeArtifactHeader& header,
                  const std::string& url,
                  const std::string& mime_type,
                  const mojo_base::BigBuffer& content,
                  NativeArtifactReservation reservation) {
  const std::span<const std::uint8_t> received(content);
  auto transfer = std::make_unique<NativeArtifactTransfer>();
  transfer->header = header;
  transfer->header.content_size = received.size();
  transfer->header.url_size = static_cast<std::uint32_t>(url.size());
  transfer->header.mime_type_size = static_cast<std::uint32_t>(mime_type.size());
  transfer->url = url;
  transfer->mime_type = mime_type;
  transfer->content.assign(received.begin(), received.end());
  transfer->reservation = std::move(reservation);
  return NativeArtifactSocketClient::Get().Enqueue(std::move(transfer));
}

}  // namespace

NativeArtifactCaptureSink& NativeArtifactCaptureSink::Get() {
  static base::NoDestructor<NativeArtifactCaptureSink> sink;
  return *sink;
}

std::atomic<NativeProbeEmitter> NativeArtifactCaptureSink::emitter_{nullptr};

NativeArtifactCaptureSink::NativeArtifactCaptureSink() = default;
NativeArtifactCaptureSink::~NativeArtifactCaptureSink() = default;

bool NativeArtifactCaptureSink::IsEnabled() const noexcept {
  return IsEnabledFor(NativeProbeCategory::kArtifact);
}

bool NativeArtifactCaptureSink::IsEnabledFor(const NativeProbeCategory category) const noexcept {
  if (emitter_.load(std::memory_order_acquire) == nullptr ||
      !NativeArtifactSocketClient::Get().IsConnected() ||
      (category_mask_.load(std::memory_order_relaxed) & NativeProbeCategoryMask(category)) == 0) {
    return false;
  }
  const std::uint64_t now =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  return now < expires_at_monotonic_ns_.load(std::memory_order_relaxed);
}

void NativeArtifactCaptureSink::SetEmitter(
    const NativeProbeEmitter emitter,
    const std::uint64_t session_id,
    const std::uint64_t category_mask,
    const std::uint64_t expires_at_monotonic_ns,
    const NativeResponseBodyPolicy& response_bodies) noexcept {
  // The ending configuration's unresolved records become gaps while its
  // session can still record them, and each artifact still waiting for the
  // receiver's verdict gets its failure result before the maps are cleared.
  if (emitter_.load(std::memory_order_acquire)) {
    FlushPendingWork("native_guest_pending_at_capture_end",
                     "native_wasm_dispatch_pending_at_capture_end");
    FailArtifactsInFlight("capture_ended_before_acknowledgment");
  }
  emitter_.store(nullptr, std::memory_order_release);
  generation_.fetch_add(1, std::memory_order_acq_rel);
  session_id_.store(emitter ? session_id : 0, std::memory_order_relaxed);
  category_mask_.store(emitter ? category_mask : 0, std::memory_order_relaxed);
  expires_at_monotonic_ns_.store(emitter ? expires_at_monotonic_ns : 0, std::memory_order_relaxed);
  pending_.clear();
  response_streams_.clear();
  generated_streams_.clear();
  waiting_artifacts_.clear();
  guest_groups_.clear();
  guest_invocations_.clear();
  guest_dispatches_.clear();
  guest_receipts_.clear();
  guest_unpublished_invocations_.clear();
  guest_unsettled_dispatches_.clear();
  guest_host_identities_.clear();
  guest_host_malformed_gap_emitted_ = false;
  guest_host_parent_lost_gap_emitted_ = false;
  wasm_dispatch_modules_.clear();
  wasm_sample_budget_ = {};
  allocating_scripts_.clear();
  emitter_.store(emitter, std::memory_order_release);
  NativeResponseBodyCapture::Get().Configure(emitter, session_id, category_mask,
                                             expires_at_monotonic_ns, response_bodies);
  const auto now =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  if (emitter && expires_at_monotonic_ns > now && base::SequencedTaskRunner::HasCurrentDefault()) {
    // The session refuses every record after expiry, so pending guest work is
    // turned into explicit gaps slightly earlier. The generation check makes a
    // replaced configuration's flush a no-op.
    const auto lead = std::min<std::uint64_t>(kExpiryFlushLeadNs, expires_at_monotonic_ns - now);
    const auto delay = expires_at_monotonic_ns - now - lead;
    base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
        FROM_HERE,
        base::BindOnce([](std::uint64_t generation) { Get().FlushBeforeExpiry(generation); },
                       generation_.load(std::memory_order_acquire)),
        base::Nanoseconds(static_cast<std::int64_t>(delay)));
  }
}

bool NativeArtifactCaptureSink::KeepsAsSource(
    const network::ResourceRequest& request,
    const network::mojom::URLResponseHead& response_head) {
  return Classify(request, response_head) != NativeArtifactKind::kUnknown;
}

mojo::ScopedDataPipeConsumerHandle NativeArtifactCaptureSink::MaybeCaptureResponse(
    const std::uint64_t request_id,
    const std::uint64_t frame_id,
    const std::uint64_t creator_event_id,
    const network::ResourceRequest& request,
    const network::mojom::URLResponseHead& response_head,
    mojo::ScopedDataPipeConsumerHandle body) {
  if (!IsEnabled()) {
    return body;
  }
  const NativeArtifactKind kind = Classify(request, response_head);
  if (kind == NativeArtifactKind::kUnknown) {
    return NativeResponseBodyCapture::Get().MaybeCapture(creator_event_id, request, response_head,
                                                         std::move(body));
  }
  if (!body.is_valid()) {
    return body;
  }

  const std::uint64_t artifact_id = next_artifact_id_.fetch_add(1, std::memory_order_relaxed);
  std::string url = request.url.spec();
  if (url.empty() || url.size() > kNativeArtifactMaxUrlBytes || response_head.mime_type.empty() ||
      response_head.mime_type.size() > kNativeArtifactMaxMimeTypeBytes) {
    EmitResult(NativeProbeType::kArtifactCaptureFailed, artifact_id, request_id, frame_id,
               "metadata_limit");
    return body;
  }
  NativeArtifactHeader header;
  header.kind = kind;
  header.session_id = session_id_.load(std::memory_order_relaxed);
  header.frame_id = frame_id;
  header.artifact_id = artifact_id;
  header.creator_event_id = creator_event_id;
  header.capture_origin = NativeArtifactCaptureOrigin::kNetworkResponse;
  // The receiver hashes scripts and Wasm; nothing is hashed on this sequence.
  NativeArtifactStream stream(memory_pool_, header, std::move(url), response_head.mime_type,
                              /*digest=*/false);
  if (!stream.is_open()) {
    EmitResult(NativeProbeType::kArtifactCaptureFailed, artifact_id, request_id, frame_id,
               OpenFailure(stream));
    return body;
  }
  pending_.emplace(artifact_id,
                   PendingContext{.request_id = request_id,
                                  .frame_id = frame_id,
                                  .session_id = header.session_id,
                                  .generation = generation_.load(std::memory_order_acquire),
                                  .parent_event_id = creator_event_id});
  response_streams_.emplace(
      artifact_id,
      ResponseStream{.request_id = request_id, .frame_id = frame_id, .stream = std::move(stream)});
  bool started = false;
  body = NativeArtifactBodyTee::Create(std::move(body),
                                       base::BindOnce(&NativeArtifactCaptureSink::OnBodyComplete,
                                                      base::Unretained(this), artifact_id),
                                       base::BindRepeating(&NativeArtifactCaptureSink::OnBodyData,
                                                           base::Unretained(this), artifact_id),
                                       started);
  if (!started) {
    FailResponseStream(artifact_id, "tee_unavailable");
  }
  return body;
}

std::size_t NativeArtifactCaptureSink::OnBodyData(const std::uint64_t artifact_id,
                                                  const std::span<const std::uint8_t> chunk,
                                                  base::OnceClosure resume) {
  const auto found = response_streams_.find(artifact_id);
  if (found == response_streams_.end()) {
    return chunk.size();
  }
  NativeArtifactStream& stream = found->second.stream;
  const std::size_t taken = stream.Offer(chunk);
  if (!stream.is_open()) {
    FailResponseStream(artifact_id, "transfer_disconnected");
    return chunk.size();
  }
  // The body waits for the pool rather than passing bytes it could not keep.
  if (taken < chunk.size()) {
    stream.WaitForSpace(std::move(resume));
  }
  return taken;
}

void NativeArtifactCaptureSink::OnBodyComplete(const std::uint64_t artifact_id,
                                               const NativeArtifactBodyEnd end) {
  const auto found = response_streams_.find(artifact_id);
  if (found == response_streams_.end()) {
    // Already failed, or retired by a new configuration.
    return;
  }
  found->second.end = end;
  if (end != NativeArtifactBodyEnd::kSourceClosed || found->second.error_code ||
      !base::SequencedTaskRunner::HasCurrentDefault()) {
    FinishResponseStream(artifact_id);
    return;
  }
  base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE,
      base::BindOnce([](std::uint64_t id) { Get().FinishResponseStream(id); }, artifact_id),
      base::Nanoseconds(kNativeCompletionWaitNs));
}

void NativeArtifactCaptureSink::FinishResponseStream(const std::uint64_t artifact_id,
                                                     const bool capture_ends) {
  const auto found = response_streams_.find(artifact_id);
  if (found == response_streams_.end() || (!found->second.end && !capture_ends)) {
    return;
  }
  if (!IsEnabled()) {
    FailResponseStream(artifact_id, "session_inactive");
    return;
  }
  ResponseStream& response = found->second;
  // As NativeResponseBodyCapture::Finish reads the end of a body.
  NativeArtifactBodyCompletion completion = NativeArtifactBodyCompletion::kWhole;
  if (response.end == NativeArtifactBodyEnd::kTargetClosed ||
      response.error_code == net::ERR_ABORTED) {
    completion = NativeArtifactBodyCompletion::kCancelled;
  } else if (response.end == NativeArtifactBodyEnd::kSourceFailed ||
             response.error_code.value_or(net::OK) != net::OK) {
    completion = NativeArtifactBodyCompletion::kAborted;
  } else if (!response.error_code || !response.end) {
    // Bytes may still have been on their way when the capture ended, whatever
    // the end of the request said.
    completion = NativeArtifactBodyCompletion::kUnobserved;
  }
  if (!response.stream.End(0, completion)) {
    FailResponseStream(artifact_id, "transfer_disconnected");
    return;
  }
  if (const auto context = pending_.find(artifact_id); context != pending_.end()) {
    context->second.completion = completion;
  }
  // The end ACK reports it through pending_.
  CloseResponseStream(found);
}

NativeArtifactCaptureSink::ResponseStream NativeArtifactCaptureSink::CloseResponseStream(
    const std::map<std::uint64_t, ResponseStream>::iterator found) {
  ResponseStream closed = std::move(found->second);
  response_streams_.erase(found);
  if (IsNativeWorkerAnswerRequest(closed.request_id)) {
    NativeNetworkCaptureSink::Get().WorkerAnswerClosed(closed.request_id);
  }
  return closed;
}

bool NativeArtifactCaptureSink::HoldsWorkerAnswer(const std::uint64_t request_id,
                                                  const std::uint64_t frame_id) const noexcept {
  return NativeResponseBodyCapture::Get().IsOpen(request_id, frame_id) ||
         std::ranges::any_of(response_streams_, [&](const auto& response) {
           return response.second.request_id == request_id;
         });
}

void NativeArtifactCaptureSink::EndResponse(const std::uint64_t request_id,
                                            const std::int32_t error_code) noexcept {
  for (auto next = response_streams_.begin(); next != response_streams_.end();) {
    const auto response = next++;
    if (response->second.request_id == request_id) {
      response->second.error_code = error_code;
      // Bytes that are still on their way are waited for: they arrived.
      FinishResponseStream(response->first);
    }
  }
}

void NativeArtifactCaptureSink::RecordSourceNotKept(const std::uint64_t request_id,
                                                    const std::uint64_t frame_id,
                                                    const char* const reason) noexcept {
  if (IsEnabled()) {
    EmitResult(NativeProbeType::kArtifactCaptureFailed, NextArtifactId(), request_id, frame_id,
               reason);
  }
}

void NativeArtifactCaptureSink::FailResponseStream(const std::uint64_t artifact_id,
                                                   const char* const reason) {
  const auto found = response_streams_.find(artifact_id);
  if (found == response_streams_.end()) {
    return;
  }
  const ResponseStream failed = CloseResponseStream(found);
  pending_.erase(artifact_id);
  EmitResult(NativeProbeType::kArtifactCaptureFailed, artifact_id, failed.request_id,
             failed.frame_id, reason);
}

std::uint64_t NativeArtifactCaptureSink::CaptureHeaderBlock(const NativeArtifactKind kind,
                                                            const std::uint64_t request_id,
                                                            const std::uint64_t frame_id,
                                                            const std::uint64_t creator_event_id,
                                                            std::string url,
                                                            std::vector<std::uint8_t> content) {
  if ((kind != NativeArtifactKind::kRequestHeaders &&
       kind != NativeArtifactKind::kResponseHeaders && kind != NativeArtifactKind::kCookieList) ||
      !IsEnabled() || creator_event_id == 0 || content.empty() || url.empty() ||
      url.size() > kNativeArtifactMaxUrlBytes) {
    return 0;
  }
  // The block already exists in this process, so it may use the headroom that
  // waiting streams leave free.
  auto reservation = NativeArtifactReservation::Acquire(memory_pool_, content.size(),
                                                        NativeArtifactPoolUse::kWhole);
  if (!reservation.is_valid()) {
    return 0;
  }
  std::string mime_type =
      kind == NativeArtifactKind::kCookieList ? "application/x-reb-cookie-list" : "text/plain";
  const std::uint64_t session_id = session_id_.load(std::memory_order_relaxed);
  const std::uint64_t artifact_id = next_artifact_id_.fetch_add(1, std::memory_order_relaxed);
  auto transfer = std::make_unique<NativeArtifactTransfer>();
  transfer->header.kind = kind;
  transfer->header.flags |= kNativeArtifactFlagSensitive;
  transfer->header.session_id = session_id;
  transfer->header.frame_id = frame_id;
  transfer->header.artifact_id = artifact_id;
  transfer->header.creator_event_id = creator_event_id;
  transfer->header.capture_origin = NativeArtifactCaptureOrigin::kNetworkRequest;
  transfer->header.content_size = content.size();
  transfer->header.url_size = static_cast<std::uint32_t>(url.size());
  transfer->header.mime_type_size = static_cast<std::uint32_t>(mime_type.size());
  transfer->url = std::move(url);
  transfer->mime_type = std::move(mime_type);
  transfer->content = std::move(content);
  transfer->reservation = std::move(reservation);
  if (!NativeArtifactSocketClient::Get().Enqueue(std::move(transfer))) {
    return 0;
  }
  pending_.emplace(artifact_id,
                   PendingContext{.request_id = request_id,
                                  .frame_id = frame_id,
                                  .session_id = session_id,
                                  .generation = generation_.load(std::memory_order_acquire),
                                  .parent_event_id = creator_event_id,
                                  .shared_block = true});
  return artifact_id;
}

NativeRequestContentAdmission NativeArtifactCaptureSink::CaptureRequestContent(
    NativeRequestContent content,
    std::uint64_t& artifact_id) {
  artifact_id = 0;
  if (!IsEnabled()) {
    return NativeRequestContentAdmission::kUnavailable;
  }
  if (content.kind != NativeArtifactKind::kRequestTarget || content.creator_event_id == 0 ||
      content.size == 0 || content.text.size() < content.size || content.url.empty() ||
      content.url.size() > kNativeArtifactMaxUrlBytes || content.mime_type.empty() ||
      content.mime_type.size() > kNativeArtifactMaxMimeTypeBytes) {
    return NativeRequestContentAdmission::kRefused;
  }
  // A target is at most url::kMaxURLChars and already in this process, so it
  // is sent whole from the headroom that waiting streams leave free.
  auto reservation = NativeArtifactReservation::Acquire(
      memory_pool_, content.size + content.url.size() + content.mime_type.size(),
      NativeArtifactPoolUse::kWhole);
  if (!reservation.is_valid()) {
    return NativeRequestContentAdmission::kRefused;
  }
  const std::uint64_t session_id = session_id_.load(std::memory_order_relaxed);
  const std::uint64_t id = next_artifact_id_.fetch_add(1, std::memory_order_relaxed);
  auto transfer = std::make_unique<NativeArtifactTransfer>();
  transfer->header.kind = content.kind;
  transfer->header.flags |= kNativeArtifactFlagSensitive;
  transfer->header.session_id = session_id;
  transfer->header.frame_id = content.frame_id;
  transfer->header.artifact_id = id;
  transfer->header.creator_event_id = content.creator_event_id;
  transfer->header.capture_origin = NativeArtifactCaptureOrigin::kNetworkRequest;
  transfer->header.content_size = content.size;
  transfer->header.url_size = static_cast<std::uint32_t>(content.url.size());
  transfer->header.mime_type_size = static_cast<std::uint32_t>(content.mime_type.size());
  transfer->url = std::move(content.url);
  transfer->mime_type = std::move(content.mime_type);
  transfer->content.assign(content.text.begin(),
                           content.text.begin() + static_cast<std::ptrdiff_t>(content.size));
  transfer->reservation = std::move(reservation);
  if (!NativeArtifactSocketClient::Get().Enqueue(std::move(transfer))) {
    return NativeRequestContentAdmission::kRefused;
  }
  // From here the receiver can refuse or lose the artifact, and the writer
  // reports that once and only once, on this sequence.
  pending_.emplace(id, PendingContext{.request_id = content.request_id,
                                      .frame_id = content.frame_id,
                                      .session_id = session_id,
                                      .generation = generation_.load(std::memory_order_acquire),
                                      .parent_event_id = content.creator_event_id});
  artifact_id = id;
  return NativeRequestContentAdmission::kQueued;
}

NativeRequestContentAdmission NativeArtifactCaptureSink::ReadRequestBody(
    network::ResourceRequestBody& body,
    const std::uint64_t request_id,
    const std::uint64_t frame_id,
    std::string url,
    std::string mime_type,
    NativeRequestBodyRecorder record) {
  if (!IsEnabled()) {
    return NativeRequestContentAdmission::kUnavailable;
  }
  if (url.empty() || url.size() > kNativeArtifactMaxUrlBytes || mime_type.empty() ||
      mime_type.size() > kNativeArtifactMaxMimeTypeBytes) {
    return NativeRequestContentAdmission::kRefused;
  }
  NativeArtifactHeader header;
  header.kind = NativeArtifactKind::kRequestBody;
  header.flags = kNativeArtifactFlagSensitive;
  header.session_id = session_id_.load(std::memory_order_relaxed);
  header.frame_id = frame_id;
  header.artifact_id = next_artifact_id_.fetch_add(1, std::memory_order_relaxed);
  header.capture_origin = NativeArtifactCaptureOrigin::kNetworkRequest;
  // The body record is emitted when the read ends; its end frame names it.
  NativeArtifactStream stream(memory_pool_, header, std::move(url), std::move(mime_type),
                              /*digest=*/true);
  if (!stream.is_open()) {
    return NativeRequestContentAdmission::kRefused;
  }
  const std::uint64_t generation = generation_.load(std::memory_order_acquire);
  // The writer reports a refused or lost stream once. Until the read ends there
  // is no record to parent a failure to, so the report waits here for it.
  pending_.emplace(header.artifact_id, PendingContext{.request_id = request_id,
                                                      .frame_id = frame_id,
                                                      .session_id = header.session_id,
                                                      .generation = generation,
                                                      .read_open = true});
  if (!NativeRequestBodyReader::Start(
          body, std::move(stream),
          base::BindOnce(&NativeArtifactCaptureSink::OnRequestBodyRead, base::Unretained(this),
                         generation, request_id, frame_id, std::move(record)))) {
    pending_.erase(header.artifact_id);
    return NativeRequestContentAdmission::kRefused;
  }
  return NativeRequestContentAdmission::kQueued;
}

void NativeArtifactCaptureSink::OnRequestBodyRead(const std::uint64_t generation,
                                                  const std::uint64_t request_id,
                                                  const std::uint64_t frame_id,
                                                  NativeRequestBodyRecorder record,
                                                  NativeRequestBodyReadResult result) {
  if (generation != generation_.load(std::memory_order_acquire)) {
    return;
  }
  NativeArtifactStream& stream = result.stream;
  const std::uint64_t stream_id = stream.artifact_id();
  const auto open = pending_.find(stream_id);
  const bool lost = open == pending_.end() || open->second.read_lost;
  NativeRequestBodyReadOutcome outcome;
  outcome.body_length = std::max(result.body_length, stream.observed());
  if (lost && open != pending_.end() &&
      open->second.read_status == NativeArtifactReceiveStatus::kDiskReserve) {
    outcome.state = NativeRequestBodyState::kNotCapturedDiskReserve;
  } else if (lost || !stream.is_open()) {
    outcome.state = NativeRequestBodyState::kNotCapturedTransferRefused;
  } else if (result.end != NativeRequestBodyReadEnd::kComplete) {
    outcome.state = NativeRequestBodyState::kNotCapturedReadIncomplete;
  } else {
    // The reader offers every byte and waits for room, so a complete read
    // kept the whole body.
    outcome.state =
        stream.kept() == 0 ? NativeRequestBodyState::kEmpty : NativeRequestBodyState::kCaptured;
    outcome.sha256 = stream.Digest();
    if (stream.kept() != 0) {
      outcome.artifact_id = stream.artifact_id();
      outcome.captured_length = stream.kept();
    }
  }
  const std::uint64_t artifact_id = outcome.artifact_id;
  if (artifact_id == 0) {
    stream.Abort(outcome.state == NativeRequestBodyState::kEmpty
                     ? NativeArtifactStreamAbortReason::kNothingToStore
                     : NativeArtifactStreamAbortReason::kUnstated);
    if (open != pending_.end()) {
      pending_.erase(open);
    }
    std::move(record).Run(outcome);
    return;
  }
  const std::uint64_t creator = std::move(record).Run(outcome);
  if (creator == 0 || !stream.End(creator)) {
    // A record that names an artifact the receiver never got is followed by
    // its failure.
    stream.Abort();
    pending_.erase(open);
    if (creator != 0) {
      EmitResult(NativeProbeType::kArtifactCaptureFailed, artifact_id, request_id, frame_id,
                 "transfer_disconnected", NativeProbeCategory::kArtifact, creator);
    }
    return;
  }
  // The end frame is queued: from here a report is an ACK for this record.
  open->second.parent_event_id = creator;
  open->second.read_open = false;
}

static_assert(kNativeArtifactMaxUrlBytes == url::kMaxURLChars,
              "An artifact URL is bounded by the longest URL Chromium carries");

void NativeArtifactCaptureSink::CaptureRuntimeTypedArray(
    const int renderer_process_id,
    const std::uint64_t capture_session_id,
    const std::uint64_t script_id,
    const bool is_eval,
    const std::uint64_t creator_event_id,
    const std::uint64_t execution_context_id,
    const std::uint64_t frame_id,
    const std::string_view source_url,
    mojo_base::BigBuffer script_source,
    base::ScopedClosureRunner source_released,
    mojo_base::BigBuffer content,
    base::ScopedClosureRunner content_released) {
  if (!IsEnabledFor(NativeProbeCategory::kVm) || capture_session_id == 0 ||
      capture_session_id != session_id_.load(std::memory_order_relaxed)) {
    return;
  }
  if (script_id == 0 || execution_context_id == 0) {
    EmitResult(NativeProbeType::kArtifactCaptureFailed, 0, 0, frame_id,
               "allocating_script_unavailable", NativeProbeCategory::kVm);
    return;
  }
  const ScriptKey key{renderer_process_id, execution_context_id, frame_id, script_id};
  auto parent = allocating_scripts_.find(key);
  if (parent == allocating_scripts_.end()) {
    if (script_source.size() == 0) {
      EmitResult(NativeProbeType::kArtifactCaptureFailed, 0, 0, frame_id,
                 "allocating_script_unavailable", NativeProbeCategory::kVm);
      return;
    }
    // Eval source uses the same exact-script capture path. is_eval is kept on
    // the submission for admission; it never changes the identity relation.
    static_cast<void>(is_eval);
    const std::uint64_t artifact_id = CaptureGeneratedArtifact(
        NativeArtifactKind::kJavaScript, NativeArtifactCaptureOrigin::kRuntimeAllocatingScript, 0,
        execution_context_id, frame_id, source_url, std::move(script_source), 0, {},
        std::move(source_released));
    if (artifact_id == 0) {
      EmitResult(NativeProbeType::kArtifactCaptureFailed, 0, 0, frame_id,
                 "allocating_script_unavailable", NativeProbeCategory::kVm);
      return;
    }
    parent = allocating_scripts_.emplace(key, artifact_id).first;
  }
  CaptureGeneratedArtifact(NativeArtifactKind::kBytecodeBuffer,
                           NativeArtifactCaptureOrigin::kRuntimeTypedArray, creator_event_id,
                           execution_context_id, frame_id, source_url, std::move(content),
                           parent->second, {}, std::move(content_released));
}

namespace {
std::uint64_t GuestField(const NativeProbeEvent& event, std::size_t offset, std::size_t width = 8) {
  std::uint64_t value = 0;
  for (std::size_t i = 0; i < width; ++i)
    value |= std::to_integer<std::uint64_t>(event.inline_payload[offset + i]) << (i * 8U);
  return value;
}
// The renderer writes dispatch payload version 1 and invocation version
// kNativeWasmGuestInvocationVersion; the browser ships with it, so no other
// version is accepted.
bool GuestEnvelope(const NativeProbeEvent& event, std::uint64_t payload_version) {
  const auto& h = event.header;
  return h.protocol_version == kNativeProbeProtocolVersion && h.header_size == sizeof(h) &&
         h.category == NativeProbeCategory::kVm && h.payload_size == 128 && h.flags == 0 &&
         h.loader_kind == 0 && h.session_id && h.process_id && h.thread_id && h.frame_id &&
         h.sequence_number && h.monotonic_time_ns && h.artifact_id == 0 && h.navigation_id == 0 &&
         GuestField(event, 0, 2) == payload_version && GuestField(event, 2, 2) == 128 &&
         std::all_of(event.reserved.begin(), event.reserved.end(),
                     [](auto b) { return b == std::byte{0}; });
}
bool GuestSameScope(const NativeProbeEvent& a, const NativeProbeEvent& b) {
  return a.header.session_id == b.header.session_id && a.header.process_id == b.header.process_id &&
         a.header.thread_id == b.header.thread_id && a.header.frame_id == b.header.frame_id &&
         a.header.navigation_id == b.header.navigation_id;
}
}  // namespace

void NativeArtifactCaptureSink::EmitRendererGap(const NativeProbeEvent& source,
                                                const std::string_view reason) noexcept {
  const auto emitter = emitter_.load(std::memory_order_acquire);
  if (!emitter)
    return;
  if (!source.header.sequence_number || !source.header.process_id) {
    EmitResult(NativeProbeType::kGap, 0, 0, source.header.frame_id, std::string(reason),
               NativeProbeCategory::kVm);
    return;
  }
  NativeProbeEvent gap;
  gap.header.category = NativeProbeCategory::kVm;
  gap.header.type = NativeProbeType::kGap;
  gap.header.session_id = source.header.session_id;
  gap.header.process_id = source.header.process_id;
  gap.header.thread_id = source.header.thread_id;
  gap.header.frame_id = source.header.frame_id;
  gap.header.tab_id = source.header.tab_id;
  gap.header.sequence_number = source.header.sequence_number;
  gap.header.monotonic_time_ns = source.header.monotonic_time_ns;
  const auto size = std::min(reason.size(), gap.inline_payload.size());
  for (std::size_t i = 0; i < size; ++i)
    gap.inline_payload[i] = static_cast<std::byte>(static_cast<unsigned char>(reason[i]));
  gap.header.payload_size = static_cast<std::uint32_t>(size);
  emitter(gap);
}

void NativeArtifactCaptureSink::PublishUnparentedHost(NativeProbeEvent host,
                                                      bool& gap_emitted,
                                                      const std::string_view reason) {
  const auto emitter = emitter_.load(std::memory_order_acquire);
  if (!emitter)
    return;
  host.header.parent_event_id = 0;
  host.header.artifact_id = 0;
  emitter(host);
  if (!gap_emitted) {
    gap_emitted = true;
    EmitResult(NativeProbeType::kGap, 0, 0, host.header.frame_id, std::string(reason),
               NativeProbeCategory::kVm);
  }
}

void NativeArtifactCaptureSink::CaptureNativeGuest(const NativeGuestCapture& capture,
                                                   const std::uint64_t epoch,
                                                   std::function<bool()> is_current_document,
                                                   std::function<void(bool)> module_status) {
  DrainGuestDependencies();
  const auto& dispatch = capture.dispatch;
  const auto& invocation = capture.invocation;
  const bool carries_module = !capture.module_bytes.empty();
  // Every refusal fills the dispatch's renderer sequence slot with an explicit
  // gap, and a refused module transfer lets the renderer resend those bytes.
  const auto refuse = [&](std::string_view reason) {
    EmitRendererGap(dispatch, reason);
    if (carries_module && module_status)
      module_status(false);
  };
  if (!emitter_.load(std::memory_order_acquire) ||
      dispatch.header.session_id != session_id_.load(std::memory_order_relaxed))
    return;
  if (!IsEnabledFor(NativeProbeCategory::kVm) || !IsEnabled()) {
    refuse("native_guest_artifact_unavailable");
    return;
  }
  // Each renderer's host already holds it to the recipe's sample limit;
  // there is no browser-wide ceiling.
  if (!epoch || !is_current_document || !is_current_document() || !GuestEnvelope(dispatch, 1) ||
      !GuestEnvelope(invocation, kNativeWasmGuestInvocationVersion) ||
      !GuestSameScope(dispatch, invocation) ||
      dispatch.header.type != NativeProbeType::kWasmGuestDispatch ||
      invocation.header.type != NativeProbeType::kWasmGuestInvocation ||
      invocation.header.parent_event_id ||
      dispatch.header.parent_event_id != invocation.header.sequence_number ||
      dispatch.header.sequence_number <= invocation.header.sequence_number ||
      !capture.execution_context_id ||
      !(capture.document_token_high || capture.document_token_low) ||
      (carries_module && capture.module_bytes.size() < 8) || capture.adapter_json.empty() ||
      capture.adapter_json.size() > kNativeGuestAdapterLimit || capture.bytecode_bytes.empty() ||
      capture.bytecode_bytes.size() > kNativeGuestSnapshotLimit || capture.source_url.empty() ||
      capture.source_url.size() > kNativeArtifactMaxUrlBytes ||
      GuestField(dispatch, 72, 4) != capture.bytecode_bytes.size() ||
      GuestField(dispatch, 40) >= capture.bytecode_bytes.size() || GuestField(dispatch, 56) ||
      !GuestField(dispatch, 24) || !GuestField(dispatch, 32) ||
      GuestField(dispatch, 24) != GuestField(invocation, 8) ||
      GuestField(dispatch, 32) != GuestField(invocation, 16) ||
      GuestField(dispatch, 4, 4) != GuestField(invocation, 4, 4) || GuestField(invocation, 24) ||
      // A parent is another activation; its exact dispatch names it and
      // precedes this marker. The browser does not retarget a lost parent.
      GuestField(invocation, 64) == GuestField(invocation, 16) ||
      (GuestField(invocation, 72) &&
       (!GuestField(invocation, 64) ||
        GuestField(invocation, 72) >= invocation.header.sequence_number)) ||
      // The host checked the named site against the adapter; it is bounded here.
      GuestField(invocation, 80, 4) >= kNativeGuestSiteLimit ||
      // Bytes 84..92 name the JavaScript invocation the activation began in.
      !IsValidNativeJsInvocationContext(
          static_cast<std::uint8_t>(GuestField(invocation, 84, 1)),
          static_cast<std::uint32_t>(GuestField(invocation, 88, 4))) ||
      GuestField(invocation, 85, 3) ||
      !std::all_of(invocation.inline_payload.begin() + 92, invocation.inline_payload.end(),
                   [](auto b) { return b == std::byte{0}; })) {
    refuse("native_guest_dependency_rejected");
    return;
  }
  const GuestEventKey key{dispatch.header.process_id, dispatch.header.sequence_number};
  if (guest_dispatches_.contains(key) || guest_invocations_.contains(key) ||
      guest_dispatches_.contains(
          {invocation.header.process_id, invocation.header.sequence_number})) {
    refuse("native_guest_dependency_rejected");
    return;
  }
  const auto module_digest = NativeGuestDigest(capture.module_bytes);
  const auto recipe_bytes =
      std::span(reinterpret_cast<const std::uint8_t*>(capture.adapter_json.data()),
                capture.adapter_json.size());
  const auto recipe_digest = NativeGuestDigest(recipe_bytes);
  for (std::size_t i = 0; i < recipe_digest.size(); ++i) {
    if (dispatch.inline_payload[96 + i] != static_cast<std::byte>(recipe_digest[i]) ||
        invocation.inline_payload[32 + i] != static_cast<std::byte>(recipe_digest[i])) {
      refuse("native_guest_dependency_rejected");
      return;
    }
  }
  GuestGroup* group = nullptr;
  for (auto& candidate : guest_groups_) {
    if (candidate.epoch == epoch && candidate.process_id == dispatch.header.process_id &&
        candidate.document_high == capture.document_token_high &&
        candidate.document_low == capture.document_token_low &&
        candidate.context_id == capture.execution_context_id &&
        candidate.frame_id == dispatch.header.frame_id &&
        candidate.recipe_digest == recipe_digest) {
      group = &candidate;
      break;
    }
  }
  if (!group) {
    if (!carries_module) {
      refuse("native_guest_module_unbound");
      return;
    }
    if (guest_groups_.size() >= kGuestBindingLimit)
      ReclaimGuestGroups();
    if (guest_groups_.size() >= kGuestBindingLimit) {
      refuse("native_guest_document_limit");
      return;
    }
    GuestGroup created;
    created.epoch = epoch;
    created.process_id = dispatch.header.process_id;
    created.document_high = capture.document_token_high;
    created.document_low = capture.document_token_low;
    created.context_id = capture.execution_context_id;
    created.frame_id = dispatch.header.frame_id;
    created.recipe_digest = recipe_digest;
    created.current_document = is_current_document;
    guest_groups_.push_back(std::move(created));
    group = &guest_groups_.back();
  }
  if (group->binding == GuestBinding::kUnbound || group->binding == GuestBinding::kRejected) {
    // Only freshly sent module bytes bind, or revive a rejected binding.
    if (!carries_module || group->attempts >= kNativeGuestModuleAttemptLimit) {
      refuse(carries_module                             ? "native_guest_module_unavailable"
             : group->binding == GuestBinding::kUnbound ? "native_guest_module_unbound"
                                                        : "native_guest_module_lost");
      return;
    }
    ++group->attempts;
    group->binding = GuestBinding::kPending;
    group->module_digest = module_digest;
    const auto transfer_binding = [&](NativeArtifactKind kind, NativeArtifactCaptureOrigin origin,
                                      std::span<const std::uint8_t> bytes, std::uint64_t parent,
                                      std::uint64_t creator) {
      const auto id = CaptureGeneratedArtifactInternal(
          kind, origin, creator, capture.execution_context_id, dispatch.header.frame_id,
          capture.source_url, mojo_base::BigBuffer(bytes), parent, true);
      // A stream can already have failed on its first frame, before this
      // receipt existed for it to settle.
      if (id)
        guest_receipts_.emplace(
            id, pending_.contains(id) ? GuestReceipt::kPending : GuestReceipt::kRejected);
      return id;
    };
    group->module_id =
        transfer_binding(NativeArtifactKind::kWasm, NativeArtifactCaptureOrigin::kUnknown,
                         capture.module_bytes, 0, 0);
    group->adapter_id =
        group->module_id
            ? transfer_binding(NativeArtifactKind::kWasmGuestAdapter,
                               NativeArtifactCaptureOrigin::kNativeWasmGuest, recipe_bytes,
                               group->module_id, invocation.header.sequence_number)
            : 0;
    if (!group->adapter_id) {
      group->binding = GuestBinding::kRejected;
      refuse("native_guest_module_unavailable");
      return;
    }
    if (module_status)
      group->status_waiters.push_back(std::move(module_status));
  } else if (carries_module) {
    // The renderer resent bytes before it observed this binding's verdict.
    if (group->module_digest != module_digest) {
      refuse("native_guest_dependency_rejected");
      return;
    }
    if (module_status) {
      if (group->binding == GuestBinding::kAccepted)
        module_status(true);
      else
        group->status_waiters.push_back(std::move(module_status));
    }
  }
  const GuestEventKey invocation_key{invocation.header.process_id,
                                     invocation.header.sequence_number};
  auto canonical_invocation = invocation;
  canonical_invocation.header.artifact_id = group->module_id;
  NativeGuestPut(canonical_invocation.inline_payload, 24, group->adapter_id, 8);
  if (auto prior = guest_invocations_.find(invocation_key); prior != guest_invocations_.end()) {
    // An unpublished invocation may move to a retried module binding.
    if (!prior->second.published && prior->second.module_id != group->module_id) {
      prior->second = GuestInvocation{canonical_invocation, group->module_id, group->adapter_id,
                                      is_current_document, false};
      guest_unpublished_invocations_.insert(invocation_key);
    } else if (prior->second.module_id != group->module_id ||
               !SameEventBytes(prior->second.event, canonical_invocation)) {
      refuse("native_guest_dependency_rejected");
      return;
    }
  } else {
    guest_invocations_.emplace(
        invocation_key, GuestInvocation{canonical_invocation, group->module_id, group->adapter_id,
                                        is_current_document, false});
    guest_unpublished_invocations_.insert(invocation_key);
  }
  const auto bytecode_id = CaptureGeneratedArtifactInternal(
      NativeArtifactKind::kBytecodeBuffer, NativeArtifactCaptureOrigin::kNativeWasmGuest,
      dispatch.header.sequence_number, capture.execution_context_id, dispatch.header.frame_id,
      capture.source_url, mojo_base::BigBuffer(capture.bytecode_bytes), group->module_id, true);
  if (!bytecode_id) {
    EmitRendererGap(dispatch, "native_guest_snapshot_unavailable");
    return;
  }
  guest_receipts_.emplace(bytecode_id, GuestReceipt::kPending);
  GuestDispatch pending;
  pending.event = dispatch;
  pending.event.header.artifact_id = group->module_id;
  NativeGuestPut(pending.event.inline_payload, 56, bytecode_id, 8);
  pending.invocation = invocation_key;
  pending.epoch = epoch;
  pending.module_id = group->module_id;
  pending.adapter_id = group->adapter_id;
  pending.bytecode_id = bytecode_id;
  pending.current_document = std::move(is_current_document);
  guest_dispatches_.emplace(key, std::move(pending));
  guest_unsettled_dispatches_.insert(key);
  DrainGuestDependencies();
}

void NativeArtifactCaptureSink::CaptureNativeGuestHost(const NativeProbeEvent& event,
                                                       const std::uint64_t epoch) {
  DrainGuestDependencies();
  if (!emitter_.load(std::memory_order_acquire) ||
      event.header.session_id != session_id_.load(std::memory_order_relaxed))
    return;
  const auto& h = event.header;
  if (h.protocol_version != kNativeProbeProtocolVersion ||
      h.header_size != sizeof(NativeProbeHeader) || h.flags || h.loader_kind || h.artifact_id ||
      !h.parent_event_id || !h.sequence_number || !h.monotonic_time_ns ||
      h.payload_size > kNativeProbeInlinePayloadSize ||
      !std::all_of(event.reserved.begin(), event.reserved.end(),
                   [](auto b) { return b == std::byte{0}; }) ||
      (h.type != NativeProbeType::kApiCall && h.type != NativeProbeType::kPropertyRead) ||
      h.category == NativeProbeCategory::kVm || h.category == NativeProbeCategory::kArtifact ||
      h.category == NativeProbeCategory::kUnknown) {
    if (h.sequence_number && h.process_id)
      EmitRendererGap(event, "native_guest_host_malformed");
    else if (!guest_host_malformed_gap_emitted_) {
      guest_host_malformed_gap_emitted_ = true;
      EmitResult(NativeProbeType::kGap, 0, 0, h.frame_id, "native_guest_host_malformed",
                 NativeProbeCategory::kVm);
    }
    return;
  }
  if (!IsEnabled() || !IsEnabledFor(h.category)) {
    // Without the artifact channel no parent can be published; the session
    // still decides whether the host itself is recordable.
    PublishUnparentedHost(event, guest_host_parent_lost_gap_emitted_,
                          "native_guest_host_parent_lost");
    return;
  }
  const GuestEventKey identity{h.process_id, h.sequence_number};
  if (guest_host_identities_.contains(identity) || guest_dispatches_.contains(identity) ||
      guest_invocations_.contains(identity))
    return;  // A replayed record is not new evidence.
  guest_host_identities_.insert(identity);
  const auto found = guest_dispatches_.find({h.process_id, h.parent_event_id});
  if (found == guest_dispatches_.end() || found->second.failed || epoch != found->second.epoch ||
      !found->second.current_document || !found->second.current_document() ||
      !GuestSameScope(event, found->second.event) ||
      h.sequence_number <= found->second.event.header.sequence_number ||
      h.monotonic_time_ns < found->second.event.header.monotonic_time_ns) {
    // Lost parents are never retargeted; the host itself is still evidence.
    PublishUnparentedHost(event, guest_host_parent_lost_gap_emitted_,
                          "native_guest_host_parent_lost");
    return;
  }
  auto& dispatch = found->second;
  auto host = event;
  host.header.artifact_id = dispatch.module_id;
  host.header.tab_id = dispatch.event.header.tab_id;
  if (dispatch.published) {
    if (const auto emitter = emitter_.load(std::memory_order_acquire))
      emitter(host);
    return;
  }
  // Held until the parent settles, however many: published with it, or
  // unparented if it is lost.
  dispatch.hosts.push_back(host);
}

void NativeArtifactCaptureSink::DrainGuestDependencies() {
  const auto now =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  if (now >= expires_at_monotonic_ns_.load(std::memory_order_relaxed)) {
    // FlushBeforeExpiry already reported this work while the session could
    // still record it; nothing can be published after expiry.
    guest_dispatches_.clear();
    guest_invocations_.clear();
    guest_receipts_.clear();
    guest_groups_.clear();
    guest_unpublished_invocations_.clear();
    guest_unsettled_dispatches_.clear();
    return;
  }
  if (!IsEnabled() || !IsEnabledFor(NativeProbeCategory::kVm))
    return;
  const auto emitter = emitter_.load(std::memory_order_acquire);
  if (!emitter)
    return;
  const auto receipt = [&](std::uint64_t id) {
    const auto found = guest_receipts_.find(id);
    return found == guest_receipts_.end() ? GuestReceipt::kRejected : found->second;
  };
  const auto accepted = [&](std::uint64_t id) { return receipt(id) == GuestReceipt::kAccepted; };
  const auto rejected = [&](std::uint64_t id) { return receipt(id) == GuestReceipt::kRejected; };
  for (auto& group : guest_groups_) {
    if (group.binding != GuestBinding::kPending)
      continue;
    const bool lost = rejected(group.module_id) || rejected(group.adapter_id);
    const bool bound = accepted(group.module_id) && accepted(group.adapter_id);
    if (!lost && !bound)
      continue;
    group.binding = bound ? GuestBinding::kAccepted : GuestBinding::kRejected;
    auto waiters = std::move(group.status_waiters);
    group.status_waiters.clear();
    for (auto& waiter : waiters)
      waiter(bound);
  }
  // Invocation is observed independently of successful bytecode capture.
  // Retain the first invocation that created a shared adapter artifact. Only
  // unsettled work is visited, so a drain never walks every sample of a
  // configuration. An invocation whose document is gone can never publish.
  for (auto key = guest_unpublished_invocations_.begin();
       key != guest_unpublished_invocations_.end();) {
    auto& invocation = guest_invocations_.at(*key);
    if (!invocation.current_document || !invocation.current_document()) {
      key = guest_unpublished_invocations_.erase(key);
      continue;
    }
    if (!accepted(invocation.module_id) || !accepted(invocation.adapter_id)) {
      ++key;
      continue;
    }
    emitter(invocation.event);
    invocation.published = true;
    key = guest_unpublished_invocations_.erase(key);
  }
  for (auto key = guest_unsettled_dispatches_.begin(); key != guest_unsettled_dispatches_.end();) {
    auto& pending = guest_dispatches_.at(*key);
    if (!pending.current_document || !pending.current_document() || rejected(pending.module_id) ||
        rejected(pending.adapter_id) || rejected(pending.bytecode_id)) {
      pending.failed = true;
      EmitRendererGap(pending.event, "native_guest_dependency_lost");
      for (const auto& host : pending.hosts)
        PublishUnparentedHost(host, guest_host_parent_lost_gap_emitted_,
                              "native_guest_host_parent_lost");
      pending.hosts.clear();
      guest_receipts_.erase(pending.bytecode_id);
      key = guest_unsettled_dispatches_.erase(key);
      continue;
    }
    if (!accepted(pending.module_id) || !accepted(pending.adapter_id) ||
        !accepted(pending.bytecode_id)) {
      ++key;
      continue;
    }
    auto& invocation = guest_invocations_.at(pending.invocation);
    if (!invocation.published) {
      emitter(invocation.event);
      invocation.published = true;
      guest_unpublished_invocations_.erase(pending.invocation);
    }
    emitter(pending.event);
    pending.published = true;
    for (const auto& host : pending.hosts)
      emitter(host);
    pending.hosts.clear();
    // The snapshot belongs to this dispatch alone; its verdict is spent.
    guest_receipts_.erase(pending.bytecode_id);
    key = guest_unsettled_dispatches_.erase(key);
  }
}

void NativeArtifactCaptureSink::ReclaimGuestGroups() {
  std::vector<std::function<void(bool)>> waiters;
  std::erase_if(guest_groups_, [&](GuestGroup& group) {
    if (group.current_document && group.current_document())
      return false;
    std::move(group.status_waiters.begin(), group.status_waiters.end(),
              std::back_inserter(waiters));
    return true;
  });
  // Dispatches bound to a reclaimed group keep their artifact IDs and are
  // settled by DrainGuestDependencies, which sees the same lost document.
  for (auto& waiter : waiters)
    waiter(false);
}

void NativeArtifactCaptureSink::FlushBeforeExpiry(const std::uint64_t generation) {
  if (generation != generation_.load(std::memory_order_acquire))
    return;
  NativeNetworkCaptureSink::Get().FlushDeferredBodies();
  DrainGuestDependencies();
  FlushPendingWork("native_guest_pending_at_expiry", "native_wasm_dispatch_pending_at_expiry");
}

void NativeArtifactCaptureSink::FlushPendingWork(const std::string_view guest_reason,
                                                 const std::string_view wasm_reason) {
  for (auto next = response_streams_.begin(); next != response_streams_.end();) {
    FinishResponseStream((next++)->first, /*capture_ends=*/true);
  }
  NativeResponseBodyCapture::Get().Flush();
  NativeWebSocketCapture::Get().Flush();
  for (const auto& key : guest_unsettled_dispatches_) {
    auto& pending = guest_dispatches_.at(key);
    pending.failed = true;
    EmitRendererGap(pending.event, guest_reason);
    for (const auto& host : pending.hosts)
      PublishUnparentedHost(host, guest_host_parent_lost_gap_emitted_,
                            "native_guest_host_parent_lost");
    pending.hosts.clear();
    guest_receipts_.erase(pending.bytecode_id);
  }
  guest_unsettled_dispatches_.clear();
  for (auto& [artifact_id, context] : pending_) {
    static_cast<void>(artifact_id);
    for (const auto& [observation, unused] : context.wasm_observations) {
      static_cast<void>(unused);
      EmitRendererGap(observation, wasm_reason);
    }
    context.wasm_observations.clear();
  }
}

void NativeArtifactCaptureSink::FailArtifactsInFlight(const std::string& detail) {
  // The receiver has not answered these, and the session that can record them
  // ends now, so the record is written while it can be: it says the verdict
  // had not arrived (`detail`), which is all the browser knows. The receiver
  // may still store the artifact, so a later accepted verdict is not reported
  // (nothing is settled twice) and the artifact store is what says whether
  // the artifact is there. Waiting for the answer would hold the browser
  // sequence for as long as the receiver takes.
  // Settling can run a hook that offers another transfer, so the map is taken
  // first and the hooks see an empty one.
  std::map<std::uint64_t, PendingContext> ending;
  ending.swap(pending_);
  for (const auto& [artifact_id, context] : ending) {
    if (!IsCurrentCapture(context.session_id, context.generation)) {
      continue;
    }
    if (context.read_open) {
      // A request body still being read has no record to parent a failure to.
      // The network sink names it as an incomplete read when the same
      // configuration ends, and the read's late result is ignored.
      continue;
    }
    SettleTransfer(artifact_id, context, false, detail);
  }
}

void NativeArtifactCaptureSink::SetWasmSampleBudgetPolicy(
    const NativeWasmSampleBudgetPolicy& policy) noexcept {
  if (!IsValidNativeWasmSampleBudgetPolicy(policy))
    return;
  wasm_sample_budget_ = policy;
}

namespace {

// The module a record carried itself, copied out of renderer-writable memory.
NativeWasmModuleTransfer CopyWasmModule(const mojo_base::BigBuffer& content) {
  NativeWasmModuleTransfer module;
  module.size = content.size();
  if (content.size() == 0)
    return module;
  module.bytes.assign(content.begin(), content.end());
  module.known = true;
  module.digest = NativeGuestDigest(module.bytes);
  return module;
}

}  // namespace

void NativeArtifactCaptureSink::CaptureWasmDispatch(
    const NativeWasmDispatchObservation& observation,
    mojo_base::BigBuffer content,
    std::function<bool()> is_current_document) {
  auto module = CopyWasmModule(content);
  module.known = true;
  CaptureWasmDispatch(observation, std::move(module), std::move(is_current_document));
}

void NativeArtifactCaptureSink::CaptureWasmIndirect(
    const NativeWasmIndirectObservation& observation,
    mojo_base::BigBuffer content,
    std::function<bool()> is_current_document) {
  auto module = CopyWasmModule(content);
  module.known = true;
  CaptureWasmIndirect(observation, std::move(module), std::move(is_current_document));
}

void NativeArtifactCaptureSink::CaptureWasmExecution(
    const NativeWasmExecutionObservation& observation,
    mojo_base::BigBuffer content,
    std::function<bool()> is_current_document) {
  // No bytes and no token: the document's one module, as before.
  CaptureWasmExecution(observation, CopyWasmModule(content), std::move(is_current_document));
}

void NativeArtifactCaptureSink::CaptureWasmDispatch(
    const NativeWasmDispatchObservation& observation,
    NativeWasmModuleTransfer module,
    std::function<bool()> is_current_document) {
  if (!emitter_.load(std::memory_order_acquire) ||
      observation.header.session_id != session_id_.load(std::memory_order_relaxed))
    return;
  // Every refusal fills the observation's own renderer sequence slot.
  const auto gap = [&](std::string_view reason) {
    EmitRendererGap(NativeProbeEvent{.header = observation.header}, reason);
  };
  if (!IsEnabledFor(NativeProbeCategory::kVm) || !IsEnabled()) {
    gap("native_wasm_dispatch_artifact_unavailable");
    return;
  }
  if (!is_current_document || !is_current_document()) {
    gap("native_wasm_dispatch_document_unavailable");
    return;
  }
  if (module.size < 8 || !observation.header.sequence_number ||
      !observation.header.monotonic_time_ns || !observation.header.process_id ||
      !observation.header.thread_id || observation.function_index >= 16U * 1024U * 1024U ||
      observation.table_count >= 16U * 1024U * 1024U) {
    gap("native_wasm_dispatch_limit_or_invalid");
    return;
  }
  if (!NativeWasmFunctionAllowed(wasm_sample_budget_, observation.function_index) ||
      !NativeWasmModuleAllowed(wasm_sample_budget_, module.digest.data())) {
    gap("native_wasm_dispatch_browser_filtered");
    return;
  }
  auto checked = observation;
  checked.module_bytes = module.bytes;
  if (module.bytes.empty() ? !IsValidNativeWasmDispatchFields(checked, module.size)
                           : !IsValidNativeWasmDispatchInput(checked)) {
    gap("native_wasm_dispatch_module_invalid");
    return;
  }
  NativeProbeEvent event;
  event.header = observation.header;
  event.header.category = NativeProbeCategory::kVm;
  event.header.type = NativeProbeType::kWasmDispatchObservation;
  event.header.parent_event_id = 0;
  event.header.payload_size = 128;
  // Version 3 is the walked caller. Version 2 means the walk did not run.
  const NativeWasmDispatchObservationPayload sample{
      .protocol_version = static_cast<std::uint16_t>(observation.caller_observed ? 3 : 2),
      .function_index = observation.function_index,
      .module_byte_offset = observation.module_byte_offset,
      .selector = observation.selector,
      .table_count = observation.table_count,
      .sample_index = observation.sample_index,
      .js_invocation_state = observation.js_invocation_state,
      .js_invocation_id = observation.js_invocation_id,
      .caller_kind = observation.caller_kind,
      .caller_function_index = observation.caller_function_index};
  event.inline_payload = EncodeNativeWasmDispatchObservationPayload(sample);
  PublishAfterWasmModule(event, module, observation.execution_context_id,
                         observation.document_token_high, observation.document_token_low,
                         observation.source_url, std::move(is_current_document));
}

void NativeArtifactCaptureSink::CaptureWasmIndirect(
    const NativeWasmIndirectObservation& observation,
    NativeWasmModuleTransfer module,
    std::function<bool()> is_current_document) {
  if (!emitter_.load(std::memory_order_acquire) ||
      observation.header.session_id != session_id_.load(std::memory_order_relaxed))
    return;
  // Every refusal fills the observation's own renderer sequence slot.
  const auto gap = [&](std::string_view reason) {
    EmitRendererGap(NativeProbeEvent{.header = observation.header}, reason);
  };
  if (!IsEnabledFor(NativeProbeCategory::kVm) || !IsEnabled()) {
    gap("native_wasm_indirect_artifact_unavailable");
    return;
  }
  if (!is_current_document || !is_current_document()) {
    gap("native_wasm_indirect_document_unavailable");
    return;
  }
  if (module.size < 8 || !observation.header.sequence_number ||
      !observation.header.monotonic_time_ns || !observation.header.process_id ||
      !observation.header.thread_id) {
    gap("native_wasm_indirect_limit_or_invalid");
    return;
  }
  if (!NativeWasmFunctionAllowed(wasm_sample_budget_, observation.function_index) ||
      !NativeWasmModuleAllowed(wasm_sample_budget_, module.digest.data())) {
    gap("native_wasm_indirect_browser_filtered");
    return;
  }
  auto checked = observation;
  checked.module_bytes = module.bytes;
  if (module.bytes.empty() ? !IsValidNativeWasmIndirectFields(checked, module.size)
                           : !IsValidNativeWasmIndirectInput(checked)) {
    gap("native_wasm_indirect_module_invalid");
    return;
  }
  NativeProbeEvent event;
  event.header = observation.header;
  event.header.category = NativeProbeCategory::kVm;
  event.header.type = NativeProbeType::kWasmIndirectObservation;
  event.header.parent_event_id = 0;
  event.header.payload_size = 128;
  const NativeWasmIndirectObservationPayload sample{
      .function_index = observation.function_index,
      .module_byte_offset = observation.module_byte_offset,
      .table_index = observation.table_index,
      .slot = observation.slot,
      .callee_function_index = observation.callee_function_index,
      .resolution = static_cast<std::uint32_t>(observation.resolution),
      .sample_index = observation.sample_index,
      .js_invocation_state = observation.js_invocation_state,
      .js_invocation_id = observation.js_invocation_id};
  event.inline_payload = EncodeNativeWasmIndirectObservationPayload(sample);
  PublishAfterWasmModule(event, module, observation.execution_context_id,
                         observation.document_token_high, observation.document_token_low,
                         observation.source_url, std::move(is_current_document));
}

void NativeArtifactCaptureSink::PublishAfterWasmModule(NativeProbeEvent event,
                                                       const NativeWasmModuleTransfer& module,
                                                       const std::uint64_t execution_context_id,
                                                       const std::uint64_t document_token_high,
                                                       const std::uint64_t document_token_low,
                                                       const std::string_view source_url,
                                                       std::function<bool()> is_current_document) {
  // Observations of one module in one document share a single artifact,
  // whichever physical stream (br_table or call_indirect) recorded them.
  const WasmModuleKey module_key{event.header.process_id, event.header.frame_id,
                                 execution_context_id,    document_token_high,
                                 document_token_low,      module.digest};
  if (const auto known = wasm_dispatch_modules_.find(module_key);
      known != wasm_dispatch_modules_.end()) {
    event.header.artifact_id = known->second.first;
    if (known->second.second) {
      if (const auto emitter = emitter_.load(std::memory_order_acquire))
        emitter(event);
      return;
    }
    if (const auto pending = pending_.find(known->second.first); pending != pending_.end()) {
      pending->second.wasm_observations.emplace_back(event, std::move(is_current_document));
      return;
    }
  }
  // A record that named an earlier record's module has no bytes to start an
  // artifact with. Its thread sends them again in the next window.
  if (module.bytes.empty()) {
    EmitRendererGap(event, event.header.type == NativeProbeType::kWasmIndirectObservation
                               ? "native_wasm_indirect_module_unbound"
                           : event.header.type == NativeProbeType::kWasmExecutionOutcome
                               ? "native_wasm_execution_module_unbound"
                               : "native_wasm_dispatch_module_unbound");
    return;
  }
  const auto artifact_id = CaptureGeneratedArtifactInternal(
      NativeArtifactKind::kWasm, NativeArtifactCaptureOrigin::kUnknown, 0, execution_context_id,
      event.header.frame_id, source_url, mojo_base::BigBuffer(module.bytes), 0, true);
  const auto found = pending_.find(artifact_id);
  if (!artifact_id || found == pending_.end()) {
    EmitRendererGap(event, "native_wasm_dispatch_artifact_unavailable");
    return;
  }
  event.header.artifact_id = artifact_id;
  wasm_dispatch_modules_[module_key] = {artifact_id, false};
  found->second.wasm_observations.emplace_back(event, std::move(is_current_document));
}

void NativeArtifactCaptureSink::CaptureWasmExecution(
    const NativeWasmExecutionObservation& observation,
    NativeWasmModuleTransfer module,
    std::function<bool()> is_current_document) {
  if (!emitter_.load(std::memory_order_acquire) ||
      observation.header.session_id != session_id_.load(std::memory_order_relaxed))
    return;
  const auto gap = [&](std::string_view reason) {
    EmitRendererGap(NativeProbeEvent{.header = observation.header}, reason);
  };
  if (!IsEnabledFor(NativeProbeCategory::kVm) || !IsEnabled()) {
    gap("native_wasm_execution_artifact_unavailable");
    return;
  }
  if (!is_current_document || !is_current_document()) {
    gap("native_wasm_execution_document_unavailable");
    return;
  }
  if (!observation.header.sequence_number || !observation.header.monotonic_time_ns ||
      !observation.header.process_id || !observation.header.thread_id) {
    gap("native_wasm_execution_limit_or_invalid");
    return;
  }
  auto checked = observation;
  checked.module_bytes = module.bytes;
  if (!IsValidNativeWasmExecutionInput(checked) ||
      (module.known && module.bytes.empty() &&
       (module.size < 8 || ((observation.known & kNativeWasmExecutionOffsetKnown) != 0 &&
                            observation.module_byte_offset >= module.size)))) {
    gap("native_wasm_execution_limit_or_invalid");
    return;
  }
  NativeProbeEvent event;
  event.header = observation.header;
  event.header.category = NativeProbeCategory::kVm;
  event.header.type = NativeProbeType::kWasmExecutionOutcome;
  event.header.parent_event_id = 0;
  event.header.payload_size = 128;
  const NativeWasmExecutionOutcomePayload sample{
      .kind = static_cast<std::uint8_t>(observation.kind),
      .reason = static_cast<std::uint8_t>(observation.reason),
      .bounds = static_cast<std::uint8_t>(observation.bounds),
      .known = observation.known,
      .function_index = observation.function_index,
      .module_byte_offset = observation.module_byte_offset,
      .invocation_id = observation.invocation_id,
      .related_sample_index = observation.related_sample_index,
      .related_stream = static_cast<std::uint8_t>(observation.related_stream),
      .js_invocation_state = observation.js_invocation_state,
      .js_invocation_id = observation.js_invocation_id};
  event.inline_payload = EncodeNativeWasmExecutionOutcomePayload(sample);
  if (module.known) {
    PublishAfterWasmModule(event, module, observation.execution_context_id,
                           observation.document_token_high, observation.document_token_low,
                           observation.source_url, std::move(is_current_document));
    return;
  }
  WasmModuleKey matched{};
  int matches = 0;
  for (const auto& entry : wasm_dispatch_modules_) {
    const auto& key = entry.first;
    if (std::get<0>(key) != event.header.process_id || std::get<1>(key) != event.header.frame_id ||
        std::get<2>(key) != observation.execution_context_id ||
        std::get<3>(key) != observation.document_token_high ||
        std::get<4>(key) != observation.document_token_low)
      continue;
    matched = key;
    ++matches;
  }
  if (matches == 0) {
    gap("native_wasm_execution_module_unavailable");
    return;
  }
  if (matches != 1) {
    gap("native_wasm_execution_module_unresolved");
    return;
  }
  const auto known = wasm_dispatch_modules_.find(matched);
  event.header.artifact_id = known->second.first;
  if (known->second.second) {
    if (const auto emitter = emitter_.load(std::memory_order_acquire))
      emitter(event);
    return;
  }
  if (const auto pending = pending_.find(known->second.first); pending != pending_.end()) {
    pending->second.wasm_observations.emplace_back(event, std::move(is_current_document));
    return;
  }
  gap("native_wasm_execution_module_unavailable");
}

std::uint64_t NativeArtifactCaptureSink::CaptureGeneratedArtifact(
    NativeArtifactKind kind,
    NativeArtifactCaptureOrigin capture_origin,
    std::uint64_t creator_event_id,
    std::uint64_t execution_context_id,
    std::uint64_t frame_id,
    std::string_view source_url,
    mojo_base::BigBuffer content,
    std::uint64_t parent_artifact_id,
    std::function<void()> on_refused,
    base::ScopedClosureRunner content_released,
    std::uint32_t creator_process_id,
    std::function<void()> on_stored) {
  const std::uint64_t artifact_id = CaptureGeneratedArtifactInternal(
      kind, capture_origin, creator_event_id, execution_context_id, frame_id, source_url,
      std::move(content), parent_artifact_id, false, on_refused, std::move(content_released),
      creator_process_id, std::move(on_stored));
  if (artifact_id == 0 && on_refused) {
    on_refused();
  }
  return artifact_id;
}

std::uint64_t NativeArtifactCaptureSink::CaptureGeneratedArtifactInternal(
    const NativeArtifactKind kind,
    const NativeArtifactCaptureOrigin capture_origin,
    const std::uint64_t creator_event_id,
    const std::uint64_t execution_context_id,
    const std::uint64_t frame_id,
    const std::string_view source_url,
    mojo_base::BigBuffer content,
    const std::uint64_t parent_artifact_id,
    const bool native_wasm_runtime,
    std::function<void()> on_refused,
    base::ScopedClosureRunner content_released,
    const std::uint32_t creator_process_id,
    std::function<void()> on_stored) {
  const bool is_runtime_typed_array =
      kind == NativeArtifactKind::kBytecodeBuffer &&
      capture_origin == NativeArtifactCaptureOrigin::kRuntimeTypedArray;
  const bool is_allocating_script =
      kind == NativeArtifactKind::kJavaScript &&
      capture_origin == NativeArtifactCaptureOrigin::kRuntimeAllocatingScript;
  const NativeProbeCategory result_category = (is_runtime_typed_array || is_allocating_script)
                                                  ? NativeProbeCategory::kVm
                                                  : NativeProbeCategory::kArtifact;
  if (!IsEnabledFor(result_category)) {
    return 0;
  }
  // A renderer's creator record is named by its process and sequence; without
  // the process the sequence could be any process's (see PendingContext).
  const std::uint64_t parent_event = creator_process_id != 0 ? creator_event_id : 0;
  const std::uint64_t capture_session_id = session_id_.load(std::memory_order_relaxed);
  const std::uint64_t capture_generation = generation_.load(std::memory_order_acquire);
  const std::uint64_t artifact_id = next_artifact_id_.fetch_add(1, std::memory_order_relaxed);
  // Canvas images are sensitive: the session's opt-in decides, not the
  // renderer's view of its configuration.
  if (kind == NativeArtifactKind::kCanvasDataUrl &&
      !NativeProbeSession::Get().capture_canvas_images()) {
    EmitResult(NativeProbeType::kArtifactCaptureFailed, artifact_id, 0, frame_id,
               "canvas_image_capture_disabled", result_category, parent_event, creator_process_id);
    return 0;
  }
  const bool is_page_script_source =
      kind == NativeArtifactKind::kJavaScript &&
      (capture_origin == NativeArtifactCaptureOrigin::kDynamicJavaScript ||
       capture_origin == NativeArtifactCaptureOrigin::kCompiledScript ||
       capture_origin == NativeArtifactCaptureOrigin::kShieldsInjected);
  // This text is page content no response body carried. The session's opt-in
  // decides, not the renderer's view of its configuration.
  if (is_page_script_source && !NativeProbeSession::Get().capture_request_content()) {
    EmitResult(NativeProbeType::kArtifactCaptureFailed, artifact_id, 0, frame_id,
               "script_source_capture_disabled", result_category, parent_event, creator_process_id);
    return 0;
  }
  // Inline source can embed per-user data, so a script a stack names follows
  // the same opt-in: a Metadata only session keeps its frames and digest, not
  // its text.
  if (kind == NativeArtifactKind::kJavaScript &&
      capture_origin == NativeArtifactCaptureOrigin::kStackScript &&
      !NativeProbeSession::Get().capture_request_content()) {
    EmitResult(NativeProbeType::kArtifactCaptureFailed, artifact_id, 0, frame_id,
               "stack_script_content_capture_disabled", result_category, parent_event,
               creator_process_id);
    return 0;
  }
  const bool valid_kind_and_origin =
      (native_wasm_runtime &&
       ((kind == NativeArtifactKind::kWasm &&
         capture_origin == NativeArtifactCaptureOrigin::kUnknown) ||
        ((kind == NativeArtifactKind::kWasmGuestAdapter ||
          kind == NativeArtifactKind::kBytecodeBuffer) &&
         capture_origin == NativeArtifactCaptureOrigin::kNativeWasmGuest))) ||
      is_page_script_source ||
      // Request initiator stacks, protocol/native-network-v3.md.
      (((kind == NativeArtifactKind::kStack &&
         capture_origin == NativeArtifactCaptureOrigin::kRequestStack) ||
        (kind == NativeArtifactKind::kJavaScript &&
         capture_origin == NativeArtifactCaptureOrigin::kStackScript)) &&
       creator_event_id != 0) ||
      // The module's bytes, and the text of the error V8 gave for a module it
      // refused, which names the compiled script record it explains.
      ((kind == NativeArtifactKind::kWasm ||
        (kind == NativeArtifactKind::kWasmError && creator_event_id != 0)) &&
       (capture_origin == NativeArtifactCaptureOrigin::kWebAssemblyCompile ||
        capture_origin == NativeArtifactCaptureOrigin::kWebAssemblyModule ||
        capture_origin == NativeArtifactCaptureOrigin::kWebAssemblyInstantiate ||
        capture_origin == NativeArtifactCaptureOrigin::kWebAssemblyStreaming ||
        capture_origin == NativeArtifactCaptureOrigin::kWebAssemblyEmbedderCompile ||
        capture_origin == NativeArtifactCaptureOrigin::kWebAssemblyImported ||
        capture_origin == NativeArtifactCaptureOrigin::kWebAssemblyDeserialized ||
        capture_origin == NativeArtifactCaptureOrigin::kWebAssemblyValidate)) ||
      (kind == NativeArtifactKind::kCanvasDataUrl &&
       capture_origin == NativeArtifactCaptureOrigin::kCanvasToDataUrl && creator_event_id != 0 &&
       execution_context_id == 0) ||
      is_runtime_typed_array || is_allocating_script;
  if (!valid_kind_and_origin ||
      (kind != NativeArtifactKind::kCanvasDataUrl && execution_context_id == 0) ||
      content.size() == 0 ||
      (is_runtime_typed_array && content.size() < kRuntimeTypedArrayMinBytes) ||
      source_url.empty() || source_url.size() > kNativeArtifactMaxUrlBytes) {
    EmitResult(NativeProbeType::kArtifactCaptureFailed, artifact_id, 0, frame_id,
               "generated_metadata_or_size_limit", result_category, parent_event,
               creator_process_id);
    return 0;
  }
  const std::string captured_url(source_url);
  const std::string mime_type = kind == NativeArtifactKind::kJavaScript         ? "text/javascript"
                                : kind == NativeArtifactKind::kWasm             ? "application/wasm"
                                : kind == NativeArtifactKind::kWasmGuestAdapter ? "application/json"
                                : kind == NativeArtifactKind::kStack ? "application/x-reb-stack"
                                : kind == NativeArtifactKind::kBytecodeBuffer
                                    ? "application/octet-stream"
                                    : "text/plain";
  if (captured_url.empty() || captured_url.size() > kNativeArtifactMaxUrlBytes) {
    EmitResult(NativeProbeType::kArtifactCaptureFailed, artifact_id, 0, frame_id,
               "generated_url_invalid", result_category, parent_event, creator_process_id);
    return 0;
  }

  NativeArtifactHeader header;
  header.kind = kind;
  header.session_id = capture_session_id;
  header.frame_id = frame_id;
  header.artifact_id = artifact_id;
  header.creator_event_id = creator_event_id;
  header.parent_artifact_id = parent_artifact_id;
  if (kind == NativeArtifactKind::kCanvasDataUrl) {
    header.flags |= kNativeArtifactFlagSensitive;
  }
  header.execution_context_id = execution_context_id;
  header.capture_origin = capture_origin;
  PendingContext context{.frame_id = frame_id,
                         .session_id = capture_session_id,
                         .generation = capture_generation,
                         .parent_event_id = parent_event,
                         .creator_process_id = creator_process_id,
                         .result_category = result_category,
                         .on_refused = std::move(on_refused),
                         .on_stored = std::move(on_stored)};
  if (content.size() > kNativeArtifactStreamChunkBytes) {
    // Larger content streams from the renderer's buffer as the pool drains,
    // so the browser holds that buffer, never a second whole copy. Each frame
    // is copied out of it before it is queued, and the receiver checks the
    // digest of exactly those copies.
    NativeArtifactStream stream(memory_pool_, header, captured_url, mime_type, /*digest=*/true);
    if (!stream.is_open()) {
      EmitResult(NativeProbeType::kArtifactCaptureFailed, artifact_id, 0, frame_id,
                 OpenFailure(stream), result_category, parent_event, creator_process_id);
      return 0;
    }
    pending_.emplace(artifact_id, std::move(context));
    generated_streams_.emplace(artifact_id,
                               GeneratedStream{.content = std::move(content),
                                               .content_released = std::move(content_released),
                                               .stream = std::move(stream)});
    PumpGeneratedStream(artifact_id, capture_generation);
    return artifact_id;
  }
  // A page can hand over thousands of small artifacts in one task, faster than
  // the writer drains them. What is still charged to its renderer's credit
  // waits for room below the stream mark, as a stream's bytes do; the headroom
  // above the mark stays for content that nothing else bounds.
  const bool can_wait = static_cast<bool>(content_released);
  if (!can_wait || waiting_artifacts_.empty()) {
    auto reservation = NativeArtifactReservation::Acquire(
        memory_pool_, content.size() + captured_url.size() + mime_type.size(),
        can_wait ? NativeArtifactPoolUse::kStream : NativeArtifactPoolUse::kWhole);
    if (reservation.is_valid()) {
      if (!EnqueueWhole(header, captured_url, mime_type, content, std::move(reservation))) {
        EmitResult(NativeProbeType::kArtifactCaptureFailed, artifact_id, 0, frame_id,
                   "transfer_disconnected", result_category, parent_event, creator_process_id);
        return 0;
      }
      pending_.emplace(artifact_id, std::move(context));
      return artifact_id;
    }
    if (!can_wait) {
      EmitResult(NativeProbeType::kArtifactCaptureFailed, artifact_id, 0, frame_id,
                 "active_memory_limit", result_category, parent_event, creator_process_id);
      return 0;
    }
  }
  pending_.emplace(artifact_id, std::move(context));
  const bool first = waiting_artifacts_.empty();
  waiting_artifacts_.emplace(artifact_id,
                             WaitingArtifact{.header = header,
                                             .url = captured_url,
                                             .mime_type = mime_type,
                                             .content = std::move(content),
                                             .content_released = std::move(content_released)});
  if (first) {
    WaitToSendArtifacts();
  }
  return artifact_id;
}

void NativeArtifactCaptureSink::WaitToSendArtifacts() {
  NativeArtifactStream::WaitForPoolSpace(
      memory_pool_,
      base::BindOnce(&NativeArtifactCaptureSink::SendWaitingArtifacts, base::Unretained(this),
                     generation_.load(std::memory_order_acquire)));
}

void NativeArtifactCaptureSink::SendWaitingArtifacts(const std::uint64_t generation) {
  if (generation != generation_.load(std::memory_order_acquire)) {
    return;
  }
  // Settling can run a hook that offers or ends more, so each turn starts
  // from the map as it is.
  while (!waiting_artifacts_.empty() && generation == generation_.load(std::memory_order_acquire)) {
    const auto next = waiting_artifacts_.begin();
    WaitingArtifact& waiting = next->second;
    auto reservation = NativeArtifactReservation::Acquire(
        memory_pool_, waiting.content.size() + waiting.url.size() + waiting.mime_type.size(),
        NativeArtifactPoolUse::kStream);
    if (!reservation.is_valid()) {
      WaitToSendArtifacts();
      return;
    }
    const std::uint64_t artifact_id = next->first;
    const bool sent = EnqueueWhole(waiting.header, waiting.url, waiting.mime_type, waiting.content,
                                   std::move(reservation));
    waiting_artifacts_.erase(next);
    if (sent) {
      // The receiver's ACK reports it through pending_.
      continue;
    }
    // No ACK will come, so this settles everything that waited for one.
    if (auto context = pending_.extract(artifact_id)) {
      SettleTransfer(artifact_id, context.mapped(), false, "transfer_disconnected");
    }
  }
}

void NativeArtifactCaptureSink::PumpGeneratedStream(const std::uint64_t artifact_id,
                                                    const std::uint64_t generation) {
  if (generation != generation_.load(std::memory_order_acquire)) {
    return;
  }
  const auto found = generated_streams_.find(artifact_id);
  if (found == generated_streams_.end()) {
    // Refused by the receiver; that report already ran.
    return;
  }
  GeneratedStream& pump = found->second;
  const std::span<const std::uint8_t> content(pump.content);
  pump.offset += pump.stream.Offer(content.subspan(pump.offset));
  if (pump.stream.is_open() && pump.offset < content.size()) {
    pump.stream.WaitForSpace(base::BindOnce(&NativeArtifactCaptureSink::PumpGeneratedStream,
                                            base::Unretained(this), artifact_id, generation));
    return;
  }
  const bool ended = pump.stream.is_open() && pump.stream.End();
  generated_streams_.erase(found);
  if (ended) {
    // The end ACK reports it through pending_.
    return;
  }
  // No ACK will come, so this settles everything that waited for one.
  if (auto context = pending_.extract(artifact_id)) {
    SettleTransfer(artifact_id, context.mapped(), false, "transfer_disconnected");
  }
}

void NativeArtifactCaptureSink::TrackStream(const std::uint64_t artifact_id,
                                            const std::uint64_t request_id,
                                            const std::uint64_t frame_id,
                                            const std::uint64_t creator_event_id) noexcept {
  pending_.emplace(artifact_id,
                   PendingContext{.request_id = request_id,
                                  .frame_id = frame_id,
                                  .session_id = session_id_.load(std::memory_order_relaxed),
                                  .generation = generation_.load(std::memory_order_acquire),
                                  .parent_event_id = creator_event_id,
                                  .tracked_stream = true});
}

void NativeArtifactCaptureSink::TransferCompleted(
    const std::uint64_t artifact_id,
    const NativeArtifactReceiveStatus status) noexcept {
  Get().OnTransferCompleted(artifact_id, status);
}

void NativeArtifactCaptureSink::OnTransferCompleted(
    const std::uint64_t artifact_id,
    const NativeArtifactReceiveStatus status) noexcept {
  // A refusal while a tee or a pump still runs ends that stream here.
  if (const auto open = response_streams_.find(artifact_id); open != response_streams_.end()) {
    CloseResponseStream(open);
  }
  generated_streams_.erase(artifact_id);
  if (status != NativeArtifactReceiveStatus::kAccepted &&
      (NativeResponseBodyCapture::Get().OnStreamRefused(artifact_id, status) ||
       NativeWebSocketCapture::Get().OnStreamRefused(artifact_id, status))) {
    return;
  }
  const auto found = pending_.find(artifact_id);
  if (found == pending_.end()) {
    return;
  }
  if (found->second.read_open) {
    // No record exists yet; OnRequestBodyRead names the loss in it.
    found->second.read_lost = true;
    found->second.read_status = status;
    return;
  }
  const PendingContext context = found->second;
  pending_.erase(found);
  if (!IsCurrentCapture(context.session_id, context.generation)) {
    return;
  }
  const bool accepted = status == NativeArtifactReceiveStatus::kAccepted;
  SettleTransfer(artifact_id, context, accepted,
                 accepted && context.completion != NativeArtifactBodyCompletion::kWhole
                     ? CompletionName(context.completion)
                     : StatusName(status));
}

void NativeArtifactCaptureSink::SettleTransfer(const std::uint64_t artifact_id,
                                               const PendingContext& context,
                                               const bool accepted,
                                               const std::string& detail) noexcept {
  if (context.on_refused && !accepted) {
    context.on_refused();
  }
  if (context.on_stored && accepted) {
    context.on_stored();
  }
  if (context.shared_block) {
    NativeNetworkCaptureSink::Get().HeaderBlockSettled(artifact_id, accepted);
  }
  if (context.tracked_stream) {
    NativeResponseBodyCapture::Get().OnTransferCompleted(artifact_id, accepted);
    NativeWebSocketCapture::Get().OnTransferCompleted(artifact_id, accepted);
  }
  if (auto receipt = guest_receipts_.find(artifact_id); receipt != guest_receipts_.end()) {
    receipt->second = accepted ? GuestReceipt::kAccepted : GuestReceipt::kRejected;
    DrainGuestDependencies();
  }
  // The module map follows every receipt, including one whose observations
  // were already flushed as gaps, so later observations reuse or replace it.
  for (auto entry = wasm_dispatch_modules_.begin(); entry != wasm_dispatch_modules_.end();
       ++entry) {
    if (entry->second.first != artifact_id)
      continue;
    if (accepted)
      entry->second.second = true;
    else
      wasm_dispatch_modules_.erase(entry);
    break;
  }
  if (!context.wasm_observations.empty()) {
    if (!IsEnabledFor(NativeProbeCategory::kVm) || !IsEnabled())
      return;
    const auto emitter = emitter_.load(std::memory_order_acquire);
    for (const auto& [observation, is_current_document] : context.wasm_observations) {
      if (accepted && emitter && is_current_document && is_current_document())
        emitter(observation);
      else
        EmitRendererGap(observation, "native_wasm_dispatch_artifact_or_document_lost");
    }
  }
  EmitResult(
      accepted ? NativeProbeType::kArtifactCaptured : NativeProbeType::kArtifactCaptureFailed,
      artifact_id, context.request_id, context.frame_id, detail, context.result_category,
      context.parent_event_id, context.creator_process_id);
}

void NativeArtifactCaptureSink::EmitResult(const NativeProbeType type,
                                           const std::uint64_t artifact_id,
                                           const std::uint64_t request_id,
                                           const std::uint64_t frame_id,
                                           const std::string& detail,
                                           const NativeProbeCategory category,
                                           const std::uint64_t parent_event_id,
                                           const std::uint32_t initiator_process_id) noexcept {
  const NativeProbeEmitter emitter = emitter_.load(std::memory_order_acquire);
  if (!emitter) {
    return;
  }
  const std::uint64_t now =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  if (now >= expires_at_monotonic_ns_.load(std::memory_order_relaxed)) {
    return;
  }
  NativeProbeEvent event;
  event.header.category = category;
  event.header.type = type;
  event.header.sequence_number = NativeProbeSession::Get().NextBrowserSequence();
  event.header.monotonic_time_ns = now;
  event.header.session_id = session_id_.load(std::memory_order_relaxed);
  event.header.process_id = static_cast<std::uint32_t>(base::GetCurrentProcId());
  event.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  event.header.frame_id = frame_id;
  event.header.artifact_id = artifact_id;
  event.header.request_id = request_id;
  event.header.parent_event_id = parent_event_id;
  event.header.initiator_process_id = initiator_process_id;
  const std::size_t size = std::min(detail.size(), event.inline_payload.size());
  std::transform(detail.begin(), detail.begin() + static_cast<std::ptrdiff_t>(size),
                 event.inline_payload.begin(), [](const char value) {
                   return static_cast<std::byte>(static_cast<unsigned char>(value));
                 });
  event.header.payload_size = static_cast<std::uint32_t>(size);
  if (size != detail.size()) {
    event.header.flags |= static_cast<std::uint16_t>(NativeProbeFlag::kPayloadTruncated);
  }
  emitter(event);
}

bool NativeArtifactCaptureSink::IsCurrentCapture(const std::uint64_t session_id,
                                                 const std::uint64_t generation) const noexcept {
  return generation == generation_.load(std::memory_order_acquire) &&
         session_id == session_id_.load(std::memory_order_relaxed);
}

}  // namespace reb
