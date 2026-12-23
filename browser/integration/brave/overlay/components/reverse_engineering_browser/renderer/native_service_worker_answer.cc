// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/renderer/native_service_worker_answer.h"

#include <cstddef>
#include <memory>
#include <span>
#include <utility>

#include "base/containers/span.h"
#include "base/functional/bind.h"
#include "base/functional/callback.h"
#include "base/location.h"
#include "base/task/sequenced_task_runner.h"
#include "brave/components/reverse_engineering_browser/common/native_artifact_body_tee.h"
#include "brave/components/reverse_engineering_browser/renderer/native_probe_sink.h"
#include "mojo/public/cpp/system/simple_watcher.h"

namespace reb {
namespace {

// Writes what the page's tee reads into the browser's copy. Lives in the tee's
// observer, on the loader's sequence.
class BodyCopy final {
 public:
  explicit BodyCopy(mojo::ScopedDataPipeProducerHandle target)
      : target_(std::move(target)),
        watcher_(FROM_HERE,
                 mojo::SimpleWatcher::ArmingPolicy::MANUAL,
                 base::SequencedTaskRunner::GetCurrentDefault()) {
    watcher_.Watch(target_.get(), MOJO_HANDLE_SIGNAL_WRITABLE | MOJO_HANDLE_SIGNAL_PEER_CLOSED,
                   MOJO_TRIGGER_CONDITION_SIGNALS_SATISFIED,
                   base::BindRepeating(&BodyCopy::OnWritable, base::Unretained(this)));
  }
  BodyCopy(const BodyCopy&) = delete;
  BodyCopy& operator=(const BodyCopy&) = delete;

  std::size_t Take(const std::span<const std::uint8_t> chunk, base::OnceClosure resume) {
    if (!target_.is_valid()) {
      return chunk.size();
    }
    std::size_t written = 0;
    const MojoResult result = target_->WriteData(base::span<const std::uint8_t>(chunk),
                                                 MOJO_WRITE_DATA_FLAG_NONE, written);
    if (result != MOJO_RESULT_OK && result != MOJO_RESULT_SHOULD_WAIT) {
      // The browser stopped reading: the session ended, or keeps no such body.
      Close();
      return chunk.size();
    }
    if (result == MOJO_RESULT_SHOULD_WAIT) {
      written = 0;
    }
    if (written < chunk.size()) {
      resume_ = std::move(resume);
      watcher_.ArmOrNotify();
    }
    return written;
  }

 private:
  void OnWritable(const MojoResult result, const mojo::HandleSignalsState& state) {
    if (result != MOJO_RESULT_OK || state.peer_closed()) {
      Close();
    }
    if (resume_) {
      std::move(resume_).Run();
    }
  }
  void Close() {
    watcher_.Cancel();
    target_.reset();
  }

  mojo::ScopedDataPipeProducerHandle target_;
  mojo::SimpleWatcher watcher_;
  base::OnceClosure resume_;
};

}  // namespace

bool WantsNativeServiceWorkerAnswers() noexcept {
  return NativeProbeSink::Get().IsCaptureArmed();
}

mojo::ScopedDataPipeProducerHandle OpenNativeServiceWorkerBody(NativeServiceWorkerAnswer& answer) {
  mojo::ScopedDataPipeProducerHandle producer;
  if (mojo::CreateDataPipe(/*options=*/nullptr, producer, answer.body) != MOJO_RESULT_OK) {
    answer.body.reset();
    return {};
  }
  return producer;
}

mojo::ScopedDataPipeConsumerHandle CopyNativeServiceWorkerStream(
    mojo::ScopedDataPipeConsumerHandle stream,
    NativeServiceWorkerAnswer& answer) {
  mojo::ScopedDataPipeProducerHandle target = OpenNativeServiceWorkerBody(answer);
  if (!target.is_valid()) {
    return stream;
  }
  auto copy = std::make_unique<BodyCopy>(std::move(target));
  bool started = false;
  stream = NativeArtifactBodyTee::Create(
      std::move(stream), base::BindOnce([](NativeArtifactBodyEnd) {}),
      base::BindRepeating(
          [](const std::unique_ptr<BodyCopy>& body, const std::span<const std::uint8_t> chunk,
             base::OnceClosure resume) { return body->Take(chunk, std::move(resume)); },
          std::move(copy)),
      started);
  if (!started) {
    answer.body.reset();
  }
  return stream;
}

void RecordNativeServiceWorkerAnswer(const std::int32_t request_id,
                                     NativeServiceWorkerAnswer answer) noexcept {
  NativeProbeSink::Get().RecordServiceWorkerAnswer(request_id, answer);
}

}  // namespace reb
