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
  // A pipe for a body the answer says it has not.
  bool stray = false;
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
  const auto end_of = [&](const std::uint32_t request_id, const int error, const bool worker) {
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
    return event;
  };
  const auto end = [&](const std::uint32_t request_id, const int error, const bool worker = true) {
    Check(queue->TryPush(end_of(request_id, error, worker)), "The ring admits the end");
  };
  const auto answer = [&](const std::uint32_t request_id, const WorkerAnswer& spec = {}) {
    const int pipe = (spec.has_body && !spec.refused) || spec.stray ? next_pipe++ : 0;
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

  // A redirect the page did not follow is an answer whose body nothing read,
  // whatever type it names.
  answer(75, {.mime = "text/javascript",
              .resource_type = 3,
              .raw = std::string("HTTP/1.1 302 Found\0Location: /to\0\0", 34),
              .has_body = false});
  const auto redirect = LastOf(NativeProbeType::kResponseStarted);
  const auto unread = LastOf(NativeProbeType::kResponseBody);
  Check(redirect.header.initiator_request_id == 75 && redirect.header.status_code == 302 &&
            unread.header.parent_event_id == redirect.header.sequence_number &&
            StateOf(ResponseRecord(unread)) == reb::ResponseBodyState::kRedirected &&
            LastOf(NativeProbeType::kResponseHeaders).header.parent_event_id ==
                redirect.header.sequence_number,
        "A redirect a worker answered with keeps its status and headers");
  const auto recorded = count(NativeProbeType::kResponseBody);
  end(75, -3);
  host->EventsAvailable();
  base::ThreadPool::RunPending();
  Check(count(NativeProbeType::kResponseBody) == recorded &&
            count(NativeProbeType::kArtifactCaptureFailed) == 0,
        "Its end adds nothing, and no script is missed");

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
            count(NativeProbeType::kResponseBody) == 6,
        "Outside a content capture only the response itself is recorded");

  // The page stopped reading a script or a module, so its copy ended early,
  // which looks as a whole one does: the request's end tells the two apart,
  // before the copy's end and after it. What arrived is kept, marked.
  const auto failed = [&](const std::uint32_t request_id, const std::string_view reason) {
    const auto& record = LastOf(NativeProbeType::kArtifactCaptureFailed);
    return transfers.size() == 1 && Payload(record) == reason &&
           record.header.request_id ==
               LastOf(NativeProbeType::kResponseStarted).header.request_id &&
           LastOf(NativeProbeType::kResponseStarted).header.initiator_request_id == request_id;
  };
  const WorkerAnswer js{.mime = "text/javascript", .resource_type = 3};
  const auto half = std::span(script).first(script.size() / 2);
  using Completion = reb::NativeArtifactBodyCompletion;
  // The newest artifact is `half`, stored with that end; its record says it.
  const auto cut_as = [&](const Completion completion, const std::string_view payload) {
    const auto newest = std::prev(transfers.end());
    const std::uint64_t artifact = newest->first;
    const bool is_half = newest->second->ended && newest->second->completion == completion &&
                         std::ranges::equal(newest->second->content, half);
    NativeArtifactCaptureSink::TransferCompleted(artifact,
                                                 reb::NativeArtifactReceiveStatus::kAccepted);
    transfers.erase(artifact);
    const auto& record = LastOf(NativeProbeType::kArtifactCaptured);
    return is_half && record.header.artifact_id == artifact && Payload(record) == payload;
  };
  deliver(answer(70, js), half);
  end(70, -3);
  host->EventsAvailable();
  Check(cut_as(Completion::kCancelled, "cancelled"), "A script cut short is stored as that");
  const int module_pipe = answer(71, {.mime = "application/wasm"});
  end(71, -2);
  host->EventsAvailable();
  Check(!transfers.rbegin()->second->ended, "Bytes on their way are waited for");
  deliver(module_pipe, half);
  Check(cut_as(Completion::kAborted, "aborted"), "So is a module, whichever end comes first");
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
  deliver(answer(74, js), half);
  const int newer_pipe = answer(74, js);
  const auto second = transfers.extract(std::prev(transfers.end()));
  Check(cut_as(Completion::kCancelled, "cancelled"),
        "The first answer is not held for an end that names the second");
  transfers.emplace(second.key(), std::move(second.mapped()));
  end(74, -3);
  host->EventsAvailable();
  deliver(newer_pipe, half);
  Check(cut_as(Completion::kCancelled, "cancelled"), "The second one ends as its request does");

  // The ring and the answers are read apart, so an end can be read before its
  // answer: with an answer that came sooner, or because the ring was full.
  const auto ask_script = [&](const std::uint32_t request_id) {
    const int pipe = answer(request_id, js);
    return std::pair{pipe, transfers.rbegin()->first};
  };
  const auto ended = [&](const std::uint64_t artifact) { return transfers.at(artifact)->ended; };
  // What the record of a source that was stored whole says of it.
  const auto stored = [&](const std::uint64_t artifact) {
    Check(ended(artifact) && std::ranges::equal(transfers.at(artifact)->content, script),
          "The text is stored whole");
    NativeArtifactCaptureSink::TransferCompleted(artifact,
                                                 reb::NativeArtifactReceiveStatus::kAccepted);
    transfers.erase(artifact);
    const auto& record = LastOf(NativeProbeType::kArtifactCaptured);
    Check(record.header.artifact_id == artifact, "Its record names it");
    return Payload(record);
  };
  end(80, 0);
  end(81, 0);
  const auto [one_pipe, one] = ask_script(80);
  const auto [two_pipe, two] = ask_script(81);
  deliver(one_pipe, script);
  deliver(two_pipe, script);
  Check(stored(one) == "accepted" && stored(two) == "accepted",
        "Two answers that waited while both ends were read are whole");
  end(82, 0);
  host->EventsAvailable();
  const auto [woken_pipe, woken] = ask_script(82);
  deliver(woken_pipe, script);
  Check(stored(woken) == "accepted", "So is one whose end a wake-up read just before");
  end(83, -3);
  host->EventsAvailable();
  deliver(answer(83, js), half);
  Check(cut_as(Completion::kCancelled, "cancelled"),
        "An end that was read first says as well that it failed");

  // An end the full ring refused never comes: the text is kept after the wait of
  // any body, and its record says that nothing confirmed it.
  while (queue->TryPush(end_of(29'999, 0, false))) {
  }
  Check(!queue->TryPush(end_of(84, 0, true)), "The full ring refuses the end");
  host->EventsAvailable();
  const auto [lost_pipe, lost] = ask_script(84);
  AdvanceSockets(60 * kSecond);
  Check(!ended(lost), "A copy that is still arriving has no time limit");
  deliver(lost_pipe, script);
  AdvanceSockets(9 * kSecond);
  Check(!ended(lost), "Its request may still end");
  AdvanceSockets(kSecond);
  Check(stored(lost) == "completion_unobserved", "A script whose end was lost is kept and marked");
  const auto settled = events.size();
  end(84, -3);
  host->EventsAvailable();
  Check(events.size() == settled + 1, "An end after that changes nothing");

  // So is one whose end was let go for 1,024 newer ones no answer was read for.
  const auto newer = [&](const std::uint32_t from, const std::uint32_t ends) {
    for (std::uint32_t i = 0; i < ends; ++i) {
      end(from + i, 0);
      host->EventsAvailable();
    }
  };
  newer(30'000, 1025);
  const auto [gone_pipe, gone] = ask_script(30'000);
  const auto [oldest_pipe, oldest] = ask_script(30'001);
  deliver(gone_pipe, script);
  deliver(oldest_pipe, script);
  Check(!ended(gone) && stored(oldest) == "accepted", "The newest 1,024 ends are held");
  AdvanceSockets(10 * kSecond);
  Check(stored(gone) == "completion_unobserved", "A script whose end was let go is kept");

  // The session's deadline leaves the receiver time to store what still waits.
  AdvanceSockets(kResponseExpiry - static_cast<std::uint64_t>(base::test_now_ns) - kSecond);
  const auto [last_pipe, last] = ask_script(85);
  deliver(last_pipe, script);
  AdvanceSockets(kSecond / 2);
  Check(!ended(last), "A script waits for its end until just before the deadline");
  AdvanceSockets(kSecond / 4);
  Check(stored(last) == "completion_unobserved", "And is kept before the session is over");
  ConfigureResponses({.enabled = false});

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
  session.active = true;
  // Nor is one that sends a body it says is not there, which no limit counts.
  const auto open_copies = NativeArtifactBodyTee::pending.size();
  answer(62, {.mime = "text/javascript", .resource_type = 3, .has_body = false, .stray = true});
  Check(count(NativeProbeType::kResponseStarted) == responses && transfers.size() == 1 &&
            NativeArtifactBodyTee::pending.size() == open_copies,
        "Nothing is recorded for them");

  // A process has so many answers open at once, and the body of one past them
  // is named. One is over when its copy is, whether its request's end was read
  // or not, and an answer without a body needs no place.
  ConfigureResponses();
  std::uint32_t open = 1000;
  const int first_pipe = answer(++open);
  const int second_pipe = answer(++open);
  const int third_pipe = answer(++open);
  const int fourth_pipe = answer(++open);
  for (std::size_t i = 4; i < reb::kNativeHeaderTrackedRequests; ++i) {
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
  const auto refusals = count(NativeProbeType::kArtifactCaptureFailed);
  end(1001, -3);
  host->EventsAvailable();
  over(js);
  Check(count(NativeProbeType::kArtifactCaptureFailed) == refusals + 1,
        "One whose request ended keeps its place while its copy is open");
  deliver(first_pipe, half);
  over(js);
  Check(count(NativeProbeType::kArtifactCaptureFailed) == refusals + 1,
        "And gives it when the copy ends");
  deliver(second_pipe, half);
  over(js);
  Check(count(NativeProbeType::kArtifactCaptureFailed) == refusals + 2,
        "One whose copy ended keeps its place while its request may end");
  AdvanceSockets(10 * kSecond);
  over(js);
  Check(count(NativeProbeType::kArtifactCaptureFailed) == refusals + 2,
        "And gives it once the wait for that end is over");

  // The end of the process is the end of its answers: what arrived of a body or
  // a script is kept and not said to be whole.
  end(1003, -3);
  end(1004, -3);
  host->EventsAvailable();
  deliver(third_pipe, half);
  deliver(fourth_pipe, half);
  const int orphan = answer(63);
  const int orphan_script = answer(64, js);
  deliver(orphan_script, half);
  host.reset();
  Check(cut_as(Completion::kAborted, "aborted"),
        "A script whose process ended is not known to be whole");
  deliver(orphan, text);
  // Its pipes close with it, and each reader is over with its pipe.
  while (!mojo::DataPipeDrainer::reading.empty()) {
    mojo::DataPipeDrainer::Complete(mojo::DataPipeDrainer::reading.begin()->first);
  }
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
