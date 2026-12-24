// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// What service workers answer (protocol/native-network-v3.md "What a service
// worker answers"). A page's request its service worker answers never reaches
// a loader factory of the proxy, so the page's renderer hands the answer over.

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <map>
#include <memory>
#include <string>
#include <utility>

#include "base/containers/span.h"
#include "base/memory/scoped_refptr.h"
#include "brave/components/reverse_engineering_browser/browser/native_artifact_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_artifact_url.h"
#include "brave/components/reverse_engineering_browser/browser/native_network_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_response_body_capture.h"
#include "brave/components/reverse_engineering_browser/common/native_network_headers.h"
#include "brave/components/reverse_engineering_browser/common/native_request_namespace.h"
#include "mojo/public/cpp/system/data_pipe_drainer.h"
#include "net/base/net_errors.h"
#include "net/http/http_response_headers.h"
#include "services/network/public/cpp/resource_request.h"
#include "services/network/public/mojom/url_response_head.mojom.h"

namespace reb {
namespace {

// The ends of a process that wait for an answer still on its way, newest kept.
// The ring and the answers' pipe are read apart, so a busy browser can read the
// ends of a whole page before the first answer. An answer whose end was let go
// is kept too, after a wait and with a mark.
constexpr std::size_t kNativeWorkerEndsKept = 1024;

// Reads the pipe the response tee fills to its end, as the page reads a
// response from the network. Owns itself.
class AnswerReader final : public mojo::DataPipeDrainer::Client {
 public:
  static void Start(mojo::ScopedDataPipeConsumerHandle body) {
    auto* const reader = new AnswerReader();
    reader->drainer_ = std::make_unique<mojo::DataPipeDrainer>(reader, std::move(body));
  }
  AnswerReader(const AnswerReader&) = delete;
  AnswerReader& operator=(const AnswerReader&) = delete;

  void OnDataAvailable(base::span<const std::uint8_t>) override {}
  void OnDataComplete() override { delete this; }

 private:
  AnswerReader() = default;
  ~AnswerReader() override = default;

  std::unique_ptr<mojo::DataPipeDrainer> drainer_;
};

}  // namespace

void NativeNetworkCaptureSink::RecordServiceWorkerAnswer(const NativeAnsweredRequest& asked,
                                                         NativeNetworkAnswer answer) noexcept {
  network::ResourceRequest request;
  request.url = std::move(answer.url);
  request.resource_type = answer.resource_type;
  network::mojom::URLResponseHead head;
  head.headers = base::MakeRefCounted<net::HttpResponseHeaders>(answer.raw_headers);
  head.mime_type = std::move(answer.mime_type);
  head.was_fetched_via_service_worker = true;
  const std::uint64_t id = kNativeWorkerAnswerRequestBase + ++worker_answers_;
  // No browser context: the row stays the renderer's, and a network attempt
  // that raced the worker keeps its own records beside this one.
  const std::uint64_t response = RecordResponseStarted(
      id, static_cast<std::int32_t>(asked.request_id), asked.process_id, asked.tab_id,
      asked.frame_id, 0, 0, head, false, nullptr, true, NativeArtifactUrl(request.url));
  if (response == 0) {
    return;
  }
  // The renderer hands a redirect over only when the page did not follow it,
  // and nothing read a body of it.
  if (head.headers->IsRedirect(nullptr)) {
    NativeResponseBodyCapture::Get().RecordNotKept(response, head,
                                                   NativeResponseBodyState::kRedirected);
    return;
  }
  const bool source = NativeArtifactCaptureSink::KeepsAsSource(request, head);
  if (!source && !capture_content_.load(std::memory_order_relaxed)) {
    return;
  }
  AnsweredProcess& process = answered_processes_[asked.process_id];
  if (answer.has_body) {
    // A request has one such answer, so a second one leaves the first no end.
    if (process.awaiting.contains(asked.request_id)) {
      EndServiceWorkerAnswer(asked.process_id, asked.request_id, net::ERR_ABORTED);
    }
    const bool full = process.open >= kNativeHeaderTrackedRequests;
    if (full || !answer.body.is_valid()) {
      if (source) {
        NativeArtifactCaptureSink::Get().RecordSourceNotKept(
            id, asked.frame_id, full ? "worker_answer_limit" : "tee_unavailable");
      } else {
        NativeResponseBodyCapture::Get().RecordNotKept(
            response, head, NativeResponseBodyState::kNotCapturedTransferRefused);
      }
      return;
    }
  }
  mojo::ScopedDataPipeConsumerHandle body = NativeArtifactCaptureSink::Get().MaybeCaptureResponse(
      id, asked.frame_id, response, request, head, std::move(answer.body));
  if (NativeArtifactCaptureSink::Get().HoldsWorkerAnswer(id, asked.frame_id)) {
    open_answers_.emplace(id, std::pair{asked.process_id, asked.request_id});
    ++process.open;
    process.awaiting.emplace(asked.request_id, std::pair{id, asked.frame_id});
    const auto end =
        std::ranges::find(process.ends, asked.request_id, &AnsweredProcess::End::request_id);
    if (end != process.ends.end()) {
      const std::int32_t error_code = end->error_code;
      process.ends.erase(end);
      EndServiceWorkerAnswer(asked.process_id, asked.request_id, error_code);
    }
  }
  if (body.is_valid()) {
    AnswerReader::Start(std::move(body));
  }
}

void NativeNetworkCaptureSink::EndServiceWorkerAnswer(const std::uint32_t process_id,
                                                      const std::uint32_t request_id,
                                                      const std::int32_t error_code) noexcept {
  AnsweredProcess& process = answered_processes_[process_id];
  const auto found = process.awaiting.find(request_id);
  if (found == process.awaiting.end()) {
    if (process.ends.size() == kNativeWorkerEndsKept) {
      process.ends.pop_front();
    }
    process.ends.push_back({.request_id = request_id, .error_code = error_code});
    return;
  }
  const auto [id, frame_id] = found->second;
  process.awaiting.erase(found);
  NativeArtifactCaptureSink::Get().EndResponse(id, error_code);
  NativeResponseBodyCapture::Get().OnCompleted(id, frame_id, error_code);
}

void NativeNetworkCaptureSink::WorkerAnswerClosed(const std::uint64_t id) noexcept {
  const auto closed = open_answers_.extract(id);
  if (closed.empty()) {
    return;
  }
  const auto [process_id, request_id] = closed.mapped();
  AnsweredProcess& process = answered_processes_[process_id];
  --process.open;
  if (const auto found = process.awaiting.find(request_id);
      found != process.awaiting.end() && found->second.first == id) {
    process.awaiting.erase(found);
  }
}

void NativeNetworkCaptureSink::ForgetServiceWorkerAnswers(const std::uint32_t process_id) noexcept {
  const auto process = answered_processes_.extract(process_id);
  if (process.empty()) {
    return;
  }
  std::erase_if(open_answers_,
                [&](const auto& answer) { return answer.second.first == process_id; });
  for (const auto& [request_id, answer] : process.mapped().awaiting) {
    NativeArtifactCaptureSink::Get().EndResponse(answer.first, net::ERR_FAILED);
  }
}

}  // namespace reb
