// protocol/native-network-v3.md "What a service worker answers": the answers a
// renderer hands over, through the production host, network sink, artifact sink
// and response body capture.
#pragma once

struct WorkerAnswer {
  std::string mime = "text/plain";
  int resource_type = 13;
  std::string raw = std::string("HTTP/1.1 200 OK\0Content-Type: text/plain\0\0", 42);
  bool has_body = true;
  // No pipe for a body the answer has.
  bool refused = false;
};

void ServiceWorkerAnswers() {
  auto& session = reb::NativeProbeSession::Get();
  session.active = true;
  session.id = kSession;
  session.mask = kMask;
  session.expires = kResponseExpiry;
  session.request_content = true;
  session.emitted = [](const NativeProbeEvent& event) { Emit(event); };
  events.clear();
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  transfers.clear();
  ConfigureResponses();
  RecordingProbeClient client;
  auto host = std::make_unique<reb::NativeProbeHost>(session, 1);
  host->BindClient({&client});
  auto mapping = client.region.Map();
  auto* queue = static_cast<reb::NativeProbeQueue*>(mapping.memory());
  std::uint64_t sequence = 900;
  // The renderer's own end of a request, which the ring carries.
  const auto end = [&](const std::uint32_t request_id, const int error, const bool worker = true) {
    NativeProbeEvent event;
    event.header.category = reb::NativeProbeCategory::kNetwork;
    event.header.type =
        error == 0 ? NativeProbeType::kRequestCompleted : NativeProbeType::kRequestFailed;
    event.header.session_id = kSession;
    event.header.process_id = 123;
    event.header.sequence_number = ++sequence;
    event.header.monotonic_time_ns = 100;
    event.header.request_id = request_id;
    event.header.error_code = error;
    if (worker) {
      event.header.flags |= static_cast<std::uint16_t>(reb::NativeProbeFlag::kFromServiceWorker);
    }
    Check(queue->TryPush(event), "The ring admits the end");
  };
  const auto answer = [&](const std::uint32_t request_id, const WorkerAnswer& spec = {}) {
    const int pipe = spec.has_body && !spec.refused ? next_pipe++ : 0;
    host->CaptureServiceWorkerAnswer(
        kSession, request_id, kFrame,
        std::make_unique<reb::mojom::NativeServiceWorkerAnswer>(
            reb::mojom::NativeServiceWorkerAnswer{.url = "https://app.fixture.test/made?q=1",
                                                  .resource_type = spec.resource_type,
                                                  .mime_type = spec.mime,
                                                  .raw_headers = {spec.raw.begin(), spec.raw.end()},
                                                  .has_body = spec.has_body,
                                                  .body = {pipe}}));
    return pipe;
  };
  const auto deliver = [](const int pipe, const std::span<const std::uint8_t> bytes) {
    NativeArtifactBodyTee::Deliver(pipe, bytes);
    NativeArtifactBodyTee::End(pipe, reb::NativeArtifactBodyEnd::kSourceClosed);
    mojo::DataPipeDrainer::Complete(pipe);
  };
  const auto count = [](const NativeProbeType type) {
    return std::ranges::count(events, type, [](const auto& event) { return event.header.type; });
  };

  // A body the worker made is kept as one from the network is, on a row of its
  // own that names the renderer's request, and is whole when that request ends.
  const auto text = Bytes("made in the worker");
  const int whole = answer(55);
  const auto started = LastOf(NativeProbeType::kResponseStarted);
  Check(started.header.request_id == reb::kNativeWorkerAnswerRequestBase + 1 &&
            started.header.initiator_process_id == 123 &&
            started.header.initiator_request_id == 55 &&
            started.header.browser_context_id_high == 0 &&
            started.header.browser_context_id_low == 0 && started.header.frame_id == kFrame &&
            (started.header.flags &
             static_cast<std::uint16_t>(reb::NativeProbeFlag::kFromServiceWorker)) != 0 &&
            reb::IsValidEvent(std::bit_cast<reb::EventRecord>(started)),
        "The answer is a response from the service worker, linked to the renderer's request");
  deliver(whole, text);
  base::ThreadPool::RunPending();
  Check(count(NativeProbeType::kResponseBody) == 0, "The body waits for the request's end");
  end(55, 0);
  host->EventsAvailable();
  base::ThreadPool::RunPending();
  const Response kept{.id = started.header.request_id, .creator = started.header.sequence_number};
  const auto body = LastOf(NativeProbeType::kResponseBody);
  CheckRetained(body, kept, text, "A service worker's text");
  Check(StateOf(ResponseRecord(body)) == reb::ResponseBodyState::kCaptured &&
            (ResponseRecord(body).flags & reb::kResponseBodyServiceWorker) != 0,
        "It is whole and says who answered");

  // The end may enter the ring before the answer's message arrives.
  end(56, 0);
  const int late = answer(56);
  deliver(late, text);
  base::ThreadPool::RunPending();
  Check(count(NativeProbeType::kResponseBody) == 2 &&
            StateOf(ResponseRecord(LastOf(NativeProbeType::kResponseBody))) ==
                reb::ResponseBodyState::kCaptured,
        "An end that came first completes the body");

  // A failed request cuts its body short; another process's end does not.
  const int cut = answer(57);
  deliver(cut, text);
  end(57, 0, /*worker=*/false);
  host->EventsAvailable();
  base::ThreadPool::RunPending();
  Check(count(NativeProbeType::kResponseBody) == 2, "Only the worker's end completes the body");
  end(57, -2);
  host->EventsAvailable();
  base::ThreadPool::RunPending();
  Check(count(NativeProbeType::kResponseBody) == 3 &&
            StateOf(ResponseRecord(LastOf(NativeProbeType::kResponseBody))) !=
                reb::ResponseBodyState::kCaptured,
        "A failed answer is not said to be whole");

  // Neither an answer without a body nor one the renderer could not copy is
  // silent about it.
  const auto finish = [&](const std::uint32_t request_id) {
    end(request_id, 0);
    host->EventsAvailable();
    base::ThreadPool::RunPending();
    return StateOf(ResponseRecord(LastOf(NativeProbeType::kResponseBody)));
  };
  answer(58, {.has_body = false});
  Check(finish(58) == reb::ResponseBodyState::kEmpty, "An answer without a body reads empty");
  answer(59, {.refused = true});
  Check(finish(59) == reb::ResponseBodyState::kNotCapturedTransferRefused &&
            count(NativeProbeType::kResponseBody) == 5,
        "A body the renderer could not copy is named, once");

  // A script is a source artifact, in every session; a body only where the
  // session keeps contents.
  transfers.clear();
  ConfigureResponses({.enabled = false});
  const auto script = Bytes("self.fromWorker = 1;");
  const int source_pipe = answer(60, {.mime = "text/javascript", .resource_type = 3});
  deliver(source_pipe, script);
  Check(transfers.size() == 1 &&
            transfers.begin()->second->header.kind == reb::NativeArtifactKind::kJavaScript &&
            transfers.begin()->second->header.capture_origin ==
                reb::NativeArtifactCaptureOrigin::kNetworkResponse &&
            transfers.begin()->second->url == "https://app.fixture.test/made?q=1" &&
            std::ranges::equal(transfers.begin()->second->content, script),
        "The text of a script the worker made is kept without request content");
  const auto pending = NativeArtifactBodyTee::pending.size();
  answer(61);
  Check(transfers.size() == 1 && NativeArtifactBodyTee::pending.size() == pending &&
            count(NativeProbeType::kResponseBody) == 5,
        "Outside a content capture only the response itself is recorded");

  // Another session's answer, one without a request and one of an ended
  // session are not this session's records.
  const auto responses = count(NativeProbeType::kResponseStarted);
  const auto refused = [&](const std::uint64_t session_id, const std::uint32_t request_id) {
    host->CaptureServiceWorkerAnswer(session_id, request_id, kFrame,
                                     std::make_unique<reb::mojom::NativeServiceWorkerAnswer>());
  };
  refused(kSession + 1, 62);
  refused(kSession, 0);
  host->CaptureServiceWorkerAnswer(kSession, 62, kFrame, nullptr);
  session.active = false;
  refused(kSession, 62);
  Check(count(NativeProbeType::kResponseStarted) == responses, "Nothing is recorded for them");
  session.active = true;

  // The end of the process is the end of its answers: what arrived is kept and
  // not said to be whole.
  ConfigureResponses();
  const int orphan = answer(63);
  host.reset();
  deliver(orphan, text);
  base::test_now_ns += 11 * kSecond;
  base::ThreadPool::RunPending();
  session.active = false;
  session.emitted = {};
  session.request_content = false;
  ConfigureResponses({.enabled = false});
  events.clear();
  transfers.clear();
  std::cout << "PASS what a service worker answers is kept as a response from the network is, and "
               "an answer that could not be kept says so\n";
}
