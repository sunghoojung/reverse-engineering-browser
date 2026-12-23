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
  // The headers the worker set are kept as those from the network are.
  const auto headers = LastOf(NativeProbeType::kResponseHeaders);
  reb::HeaderBlockPayload block;
  Check(headers.header.parent_event_id == started.header.sequence_number &&
            reb::DecodeHeaderBlockPayload(headers.inline_payload, block) &&
            block.state == static_cast<std::uint8_t>(reb::HeaderState::kCaptured) &&
            block.header_count == 1 && transfers.contains(headers.header.artifact_id) &&
            transfers.at(headers.header.artifact_id)->url == "https://app.fixture.test/made?q=1" &&
            std::ranges::equal(transfers.at(headers.header.artifact_id)->content,
                               Bytes("Content-Type: text/plain\r\n")),
        "The headers the worker set are retained under the address of the request");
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
  Check(transfers.size() == 1 && !transfers.begin()->second->ended,
        "A script waits for the request's end, which says whether it is whole");
  end(60, 0);
  host->EventsAvailable();
  Check(transfers.size() == 1 && transfers.begin()->second->ended &&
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

  // The page stopped reading a script or a module, so its copy ended early,
  // which looks as a whole one does: the request's end tells the two apart,
  // before the copy's end and after it.
  const auto failed = [&](const std::uint32_t request_id, const std::string_view reason) {
    const auto& record = LastOf(NativeProbeType::kArtifactCaptureFailed);
    return transfers.size() == 1 && Payload(record) == reason &&
           record.header.request_id ==
               LastOf(NativeProbeType::kResponseStarted).header.request_id &&
           LastOf(NativeProbeType::kResponseStarted).header.initiator_request_id == request_id;
  };
  const WorkerAnswer js{.mime = "text/javascript", .resource_type = 3};
  const auto half = std::span(script).first(script.size() / 2);
  deliver(answer(70, js), half);
  end(70, -3);
  host->EventsAvailable();
  Check(failed(70, "body_incomplete"), "A script cut short is never stored as whole");
  const int module_pipe = answer(71, {.mime = "application/wasm"});
  end(71, -2);
  host->EventsAvailable();
  deliver(module_pipe, half);
  Check(failed(71, "body_incomplete"), "Nor is a module, whichever end comes first");
  // The browser hears the page's end before it has read the whole copy.
  const int behind = answer(72, js);
  end(72, 0);
  host->EventsAvailable();
  Check(transfers.size() == 2 && !transfers.rbegin()->second->ended, "The copy is still read");
  deliver(behind, script);
  Check(transfers.rbegin()->second->ended &&
            std::ranges::equal(transfers.rbegin()->second->content, script),
        "A whole script is stored once its copy ends");
  transfers.erase(std::prev(transfers.end()));
  // One the renderer could not copy, in a session that keeps no contents.
  answer(73, {.mime = "text/javascript", .resource_type = 3, .refused = true});
  Check(failed(73, "tee_unavailable"), "A script without a copy is named");
  // A second answer to a request leaves the first one no end.
  answer(74, js);
  const auto first = LastOf(NativeProbeType::kResponseStarted).header.request_id;
  answer(74, js);
  Check(LastOf(NativeProbeType::kArtifactCaptureFailed).header.request_id == first &&
            Payload(LastOf(NativeProbeType::kArtifactCaptureFailed)) == "body_incomplete",
        "The first answer is not held for an end that names the second");
  end(74, -3);
  host->EventsAvailable();
  Check(failed(74, "body_incomplete"), "The second one ends as its request does");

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

  // A process has so many answers open at once, and the body of one past them
  // is named. Its end frees a place, and an answer without a body needs none.
  ConfigureResponses();
  std::uint32_t open = 1000;
  for (std::size_t i = 0; i < reb::kNativeHeaderTrackedRequests; ++i) {
    answer(++open);
  }
  const auto bodies = count(NativeProbeType::kResponseBody);
  const auto over = [&](const WorkerAnswer& spec) {
    const auto started_before = count(NativeProbeType::kResponseStarted);
    answer(++open, spec);
    Check(count(NativeProbeType::kResponseStarted) == started_before + 1,
          "Every answer keeps its response");
  };
  over({});
  Check(count(NativeProbeType::kResponseBody) == bodies + 1 &&
            StateOf(ResponseRecord(LastOf(NativeProbeType::kResponseBody))) ==
                reb::ResponseBodyState::kNotCapturedTransferRefused,
        "The body of an answer past the limit is named");
  over(js);
  Check(Payload(LastOf(NativeProbeType::kArtifactCaptureFailed)) == "worker_answer_limit",
        "And so is its script");
  end(1001, -3);
  host->EventsAvailable();
  const auto refusals = count(NativeProbeType::kArtifactCaptureFailed);
  over(js);
  Check(count(NativeProbeType::kArtifactCaptureFailed) == refusals, "An ended one gives its place");

  // The end of the process is the end of its answers: what arrived of a body is
  // kept and not said to be whole, and a script waiting for its end is not kept.
  end(1002, -3);
  end(1003, -3);
  host->EventsAvailable();
  const int orphan = answer(63);
  const int orphan_script = answer(64, js);
  const auto script_answer = LastOf(NativeProbeType::kResponseStarted).header.request_id;
  deliver(orphan_script, half);
  host.reset();
  Check(std::ranges::any_of(events,
                            [&](const NativeProbeEvent& event) {
                              return event.header.type == NativeProbeType::kArtifactCaptureFailed &&
                                     event.header.request_id == script_answer &&
                                     Payload(event) == "body_incomplete";
                            }),
        "A script whose process ended is not known to be whole");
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
