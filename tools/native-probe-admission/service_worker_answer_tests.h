// What a service worker answers (protocol/native-network-v3.md), from the
// loader's calls to the message the browser gets.
#pragma once

#include <memory>
#include <span>
#include <string>
#include <utility>
#include <vector>

#include "brave/components/reverse_engineering_browser/renderer/native_fetch_owner.h"
#include "brave/components/reverse_engineering_browser/renderer/native_service_worker_answer.h"

namespace {

void ServiceWorkerAnswers() {
  using Host = reb::mojom::NativeProbeHost;
  using Tee = reb::NativeArtifactBodyTee;
  const auto bytes = [](const std::string_view text) {
    return std::vector<std::uint8_t>(text.begin(), text.end());
  };
  const auto stream = [] {
    mojo::ScopedDataPipeProducerHandle producer;
    mojo::ScopedDataPipeConsumerHandle consumer;
    mojo::CreateDataPipe(nullptr, producer, consumer);
    return consumer;
  };
  const auto wake = [](mojo::TestPipe& pipe) { std::exchange(pipe.writable, nullptr)(); };
  const auto offer = [](const std::span<const std::uint8_t> chunk, bool& resumed) {
    return Tee::observer(chunk, base::OnceClosure([&resumed] { resumed = true; }));
  };
  const auto sent = Host::answers;

  // Off, a loader makes no copy, and an answer it had begun goes nowhere.
  transport.Disable();
  assert(!reb::WantsNativeServiceWorkerAnswers());
  reb::RecordNativeServiceWorkerAnswer(7000, {});
  assert(Host::answers == sent);

  NativeProbeQueue queue;
  ConfigureScope(queue, true, false, 71);
  assert(reb::WantsNativeServiceWorkerAnswers());
  {
    const reb::NativeFetchOwnerScope document({reb::NativeLoaderKind::kDocument, 0x7171});
    static_cast<void>(sink.RecordRequestInitiated(7000, "GET", "https", "app.test"));
  }
  Drain(queue);

  // The page's stream is copied as it passes. A browser without room holds it
  // back, and the rest goes when there is room again.
  reb::NativeServiceWorkerAnswer answer{.url = "https://app.test/made",
                                        .resource_type = 13,
                                        .mime_type = "text/plain",
                                        .raw_headers = std::string("HTTP/1.1 200 OK\0\0", 17),
                                        .has_body = true,
                                        .body = {}};
  auto page = reb::CopyNativeServiceWorkerStream(stream(), answer);
  assert(page.is_valid() && answer.body.is_valid());
  reb::RecordNativeServiceWorkerAnswer(7000, std::move(answer));
  assert(Host::answers == sent + 1 && Host::answered.session_id == 71 &&
         Host::answered.request_id == 7000 && Host::answered.frame_id == 0x7171);
  const auto& taken = *Host::answered.answer;
  assert(taken.url == "https://app.test/made" && taken.resource_type == 13 &&
         taken.mime_type == "text/plain" && taken.raw_headers.size() == 17 && taken.has_body);
  mojo::TestPipe& copy = *taken.body.get();
  const auto body = bytes("abcdef");
  bool resumed = false;
  assert(offer(body, resumed) == 4 && copy.bytes == bytes("abcd") && !resumed);
  copy.bytes.clear();
  wake(copy);
  assert(resumed);
  resumed = false;
  assert(offer(std::span(body).subspan(4), resumed) == 2 && copy.bytes == bytes("ef") &&
         copy.producer_open);
  // The stream's end is the copy's end.
  Tee::observer = nullptr;
  assert(!copy.producer_open);

  // A browser that stops reading, before a chunk or while one waits for it,
  // does not hold the page's stream.
  const auto copied = [&] {
    reb::NativeServiceWorkerAnswer next;
    next.has_body = true;
    page = reb::CopyNativeServiceWorkerStream(stream(), next);
    return next;
  };
  auto closed = copied();
  closed.body.reset();
  assert(offer(body, resumed) == body.size() && !resumed);
  auto closing = copied();
  assert(offer(body, resumed) == 4);
  const auto pipe = closing.body.get();
  assert(pipe->writable);
  auto notify = std::exchange(pipe->writable, nullptr);
  pipe->consumer_open = false;
  notify();
  assert(resumed && offer(std::span(body).subspan(4), resumed) == 2);
  Tee::observer = nullptr;

  // Without room for a copy the page still gets its stream, and the answer
  // says it has a body that is not here.
  Tee::unavailable = true;
  auto untaken = copied();
  Tee::unavailable = false;
  assert(page.is_valid() && untaken.has_body && !untaken.body.is_valid());
  page = stream();
  auto kept = std::move(page);
  mojo::test_pipes_exhausted = true;
  reb::NativeServiceWorkerAnswer none;
  none.has_body = true;
  page = reb::CopyNativeServiceWorkerStream(std::move(kept), none);
  assert(page.is_valid() && !none.body.is_valid());
  assert(!reb::OpenNativeServiceWorkerBody(none).is_valid());
  mojo::test_pipes_exhausted = false;
  const auto blob = reb::OpenNativeServiceWorkerBody(none);
  assert(blob.is_valid() && none.body.is_valid());

  // A start whose slot a later one took has no frame to name, and one of
  // another configuration is no request of this one.
  static_cast<void>(sink.RecordRequestInitiated(7000 + 1024, "GET", "https", "app.test"));
  reb::RecordNativeServiceWorkerAnswer(7000, {});
  assert(Host::answers == sent + 2 && Host::answered.frame_id == 0);
  auto second = std::make_unique<NativeProbeQueue>();
  ConfigureScope(*second, false, false, 72);
  reb::RecordNativeServiceWorkerAnswer(7000 + 1024, {});
  assert(Host::answers == sent + 2);

  // Without the Network category there is no request to answer.
  auto quiet = std::make_unique<NativeProbeQueue>();
  RenewQueue(*quiet);
  transport.Configure(73, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kVm), kForever,
                      false, {quiet.get(), sizeof(*quiet)}, 0, {}, {}, {}, false, false, false);
  reb::RecordNativeServiceWorkerAnswer(7001, {});
  assert(Host::answers == sent + 2);
  transport.Disable();
  Host::answered = {};
  std::cout << "PASS a service worker's answer reaches the browser with its request's frame, and "
               "its copy never holds the page's stream for a browser that stopped reading\n";
}

}  // namespace
