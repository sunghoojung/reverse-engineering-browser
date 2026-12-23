// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// What service workers answer (protocol/native-network-v3.md "What a service
// worker answers"). A page's request its service worker answers never reaches
// a loader factory of the proxy, so the page's renderer hands the answer over.

#include <memory>
#include <string>
#include <utility>

#include "base/containers/span.h"
#include "base/memory/scoped_refptr.h"
#include "brave/components/reverse_engineering_browser/browser/native_artifact_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_network_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_response_body_capture.h"
#include "brave/components/reverse_engineering_browser/common/native_request_namespace.h"
#include "mojo/public/cpp/system/data_pipe_drainer.h"
#include "net/http/http_response_headers.h"
#include "services/network/public/cpp/resource_request.h"
#include "services/network/public/mojom/url_response_head.mojom.h"

namespace reb {
namespace {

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
  const std::uint64_t response =
      RecordResponseStarted(id, static_cast<std::int32_t>(asked.request_id), asked.process_id,
                            asked.tab_id, asked.frame_id, 0, 0, head);
  if (response == 0) {
    return;
  }
  if (!capture_content_.load(std::memory_order_relaxed) &&
      !NativeArtifactCaptureSink::KeepsAsSource(request, head)) {
    return;
  }
  if (answer.has_body && !answer.body.is_valid()) {
    NativeResponseBodyCapture::Get().RecordNotKept(
        response, head, NativeResponseBodyState::kNotCapturedTransferRefused);
    return;
  }
  open_answers_.insert_or_assign({asked.process_id, asked.request_id},
                                 std::pair{id, asked.frame_id});
  mojo::ScopedDataPipeConsumerHandle body = NativeArtifactCaptureSink::Get().MaybeCaptureResponse(
      id, asked.frame_id, response, request, head, std::move(answer.body));
  if (body.is_valid()) {
    AnswerReader::Start(std::move(body));
  }
}

void NativeNetworkCaptureSink::EndServiceWorkerAnswer(const std::uint32_t process_id,
                                                      const std::uint32_t request_id,
                                                      const std::int32_t error_code) noexcept {
  const auto found = open_answers_.find({process_id, request_id});
  if (found == open_answers_.end()) {
    return;
  }
  const auto [id, frame_id] = found->second;
  open_answers_.erase(found);
  NativeResponseBodyCapture::Get().OnCompleted(id, frame_id, error_code);
}

void NativeNetworkCaptureSink::ForgetServiceWorkerAnswers(const std::uint32_t process_id) noexcept {
  std::erase_if(open_answers_,
                [process_id](const auto& answer) { return answer.first.first == process_id; });
}

}  // namespace reb
