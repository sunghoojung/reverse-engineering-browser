// Request body read waits and request content (bodies, targets and response
// bodies) through the production network and artifact sinks. Included by
// main.cc after header_blocks_test.h.
#pragma once

// A request waits to send a body that capture still reads or hashes apart
// from it, and goes once that ends, whatever the outcome; a stream is read as
// it is sent, so it never waits.
void BodyReadWaits() {
  auto& sink = reb::NativeNetworkCaptureSink::Get();
  auto& artifacts = reb::NativeArtifactCaptureSink::Get();
  const auto mask = reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kNetwork);
  base::test_now_ns = 100;
  network::ResourceRequest request;
  request.method = "POST";
  request.url = GURL("https", "api.example.test", "/upload", "");
  int resumed = 0;
  const auto resume = [&resumed] { return base::OnceClosure([&resumed] { ++resumed; }); };
  // Each case starts with no read, hash or posted task of an earlier one.
  const auto start = [&](const std::uint64_t id) {
    base::ThreadPool::RunPending();
    artifacts.read_calls.clear();
    base::SequencedTaskRunner::RunPosted();
    events.clear();
    resumed = 0;
    sink.RecordRequestStarted(id, 0, 0, 4, 5, 11, 12, request, reb::NativeBrowserLoaderKind(2));
    sink.TeeRequestBody(id, request);
  };
  reb::NativeRequestBodyReadOutcome outcome;
  outcome.state = reb::NativeRequestBodyState::kCaptured;
  outcome.artifact_id = 970;
  outcome.body_length = 7;
  outcome.captured_length = 7;

  // In memory: the record is emitted first, then the request goes on this sequence.
  sink.SetEmitter(Emit, 22, mask, 200, true);
  request.request_body = BytesBody({Bytes("payload")});
  start(301);
  assert(artifacts.read_calls.size() == 1 && sink.WaitForBodyRead(301, resume()));
  assert(std::move(artifacts.read_calls[0].record).Run(outcome) ==
         Last(reb::NativeProbeType::kRequestBody).header.sequence_number);
  assert(resumed == 0 && base::SequencedTaskRunner::RunPosted() == 1 && resumed == 1);
  assert(!sink.WaitForBodyRead(301, resume()) && resumed == 1);

  // A file or blob part is read from its own source, so its request waits too.
  for (auto element : {network::DataElement(network::DataElementFile{}),
                       network::DataElement(network::DataElementDataPipe{})}) {
    request.request_body = std::make_shared<network::ResourceRequestBody>();
    request.request_body->elements_mutable()->push_back(std::move(element));
    start(302);
    assert(artifacts.read_calls.size() == 1 && sink.WaitForBodyRead(302, resume()));
    static_cast<void>(std::move(artifacts.read_calls[0].record).Run(outcome));
    assert(base::SequencedTaskRunner::RunPosted() == 1 && resumed == 1);
  }

  // A stream is read through the request's own upload: waiting would never end.
  request.request_body = std::make_shared<network::ResourceRequestBody>();
  request.request_body->elements_mutable()->emplace_back(network::DataElementChunkedDataPipe{});
  start(303);
  assert(artifacts.read_calls.size() == 1 && !sink.WaitForBodyRead(303, resume()));
  static_cast<void>(std::move(artifacts.read_calls[0].record).Run(outcome));
  assert(base::SequencedTaskRunner::RunPosted() == 0 && resumed == 0);

  // A read of an earlier session records nothing and still lets its request go,
  // as does a read whose recorder is dropped unrun.
  request.request_body = BytesBody({Bytes("payload")});
  start(304);
  assert(sink.WaitForBodyRead(304, resume()));
  sink.SetEmitter(Emit, 23, mask, 200, true);
  assert(std::move(artifacts.read_calls[0].record).Run(outcome) == 0);
  assert(base::SequencedTaskRunner::RunPosted() == 1 && resumed == 1);
  start(305);
  assert(sink.WaitForBodyRead(305, resume()));
  artifacts.read_calls.clear();
  assert(base::SequencedTaskRunner::RunPosted() == 1 && resumed == 1);

  // A read the artifact sink refuses holds its request for one task at most.
  artifacts.read_admission = reb::NativeRequestContentAdmission::kRefused;
  start(306);
  assert(artifacts.read_calls.empty() && sink.WaitForBodyRead(306, resume()));
  assert(base::SequencedTaskRunner::RunPosted() == 1 && resumed == 1);
  artifacts.read_admission = reb::NativeRequestContentAdmission::kQueued;

  // Metadata only: the request waits for the hash, and for nothing when the
  // worker refuses it or the body is a password form, which is not hashed.
  sink.SetEmitter(Emit, 22, mask, 200);
  start(307);
  assert(sink.WaitForBodyRead(307, resume()) && base::ThreadPool::RunPending() == 1);
  assert(Body(Last(reb::NativeProbeType::kRequestBody)).state ==
             static_cast<std::uint8_t>(State::kMetadataOnly) &&
         resumed == 0 && base::SequencedTaskRunner::RunPosted() == 1 && resumed == 1);
  base::ThreadPool::refuse = true;
  start(308);
  base::ThreadPool::refuse = false;
  assert(base::SequencedTaskRunner::RunPosted() == 1 && !sink.WaitForBodyRead(308, resume()));
  request.request_body->set_contains_sensitive_info(true);
  start(309);
  assert(base::ThreadPool::pending.empty() && !sink.WaitForBodyRead(309, resume()));
  // Outside capture nothing is read, so nothing waits.
  sink.SetEmitter(nullptr, 0, 0, 0);
  request.request_body = BytesBody({Bytes("payload")});
  start(310);
  assert(events.empty() && !sink.WaitForBodyRead(310, resume()) && resumed == 0);
  std::cout << "PASS native request body reads: in-memory, file and blob bodies hold their "
               "request until read or hashed, streams never wait, every end releases\n";
}

// A number the sink takes and never writes reads as a lost record. Each way a
// body can be recorded, at once or after its read, hash or flush, leaves the
// browser sequence whole.
void RequestBodyNumbering() {
  auto& sink = reb::NativeNetworkCaptureSink::Get();
  auto& artifacts = reb::NativeArtifactCaptureSink::Get();
  const auto mask = reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kNetwork);
  base::test_now_ns = 100;
  const auto whole = [](const std::size_t records) {
    std::vector<std::uint64_t> numbers;
    for (const auto& event : events) {
      numbers.push_back(event.header.sequence_number);
    }
    std::sort(numbers.begin(), numbers.end());
    assert(CountType(reb::NativeProbeType::kRequestBody) == records);
    for (std::size_t i = 1; i < numbers.size(); ++i) {
      assert(numbers[i] == numbers[i - 1] + 1);
    }
  };
  network::ResourceRequest request;
  request.method = "POST";
  request.url = GURL("https", "api.example.test", "/collect", "");
  const auto send = [&](const std::uint64_t id) {
    sink.RecordRequestStarted(id, 0, 0, 4, 5, 11, 12, request, reb::NativeBrowserLoaderKind(2));
    sink.TeeRequestBody(id, request);
  };
  reb::NativeRequestBodyReadOutcome outcome;
  outcome.state = reb::NativeRequestBodyState::kCaptured;

  // Three bodies in memory, read out of order.
  events.clear();
  artifacts.read_calls.clear();
  sink.SetEmitter(Emit, 22, mask, 200, true);
  request.request_body = BytesBody({Bytes("token")});
  for (const std::uint64_t id : {401U, 402U, 403U}) {
    send(id);
  }
  assert(artifacts.read_calls.size() == 3);
  for (const std::size_t index : {2U, 0U, 1U}) {
    assert(std::move(artifacts.read_calls[index].record).Run(outcome) != 0);
  }
  whole(3);

  // A file part, a refused read, no body, and one still reading at the flush.
  events.clear();
  artifacts.read_calls.clear();
  request.request_body = std::make_shared<network::ResourceRequestBody>();
  request.request_body->elements_mutable()->emplace_back(network::DataElementFile{});
  send(404);
  assert(std::move(artifacts.read_calls[0].record).Run(outcome) != 0);
  artifacts.read_admission = reb::NativeRequestContentAdmission::kRefused;
  request.request_body = BytesBody({Bytes("token")});
  send(405);
  artifacts.read_admission = reb::NativeRequestContentAdmission::kQueued;
  request.request_body = nullptr;
  send(406);
  request.request_body = BytesBody({Bytes("token")});
  send(407);
  sink.FlushDeferredBodies();
  whole(4);

  // Metadata only: hashed apart, and recorded at once without a worker.
  events.clear();
  sink.SetEmitter(Emit, 23, mask, 200);
  send(408);
  send(409);
  assert(base::ThreadPool::RunPending() == 2);
  base::ThreadPool::refuse = true;
  send(410);
  base::ThreadPool::refuse = false;
  whole(3);

  sink.SetEmitter(nullptr, 0, 0, 0);
  artifacts.read_calls.clear();
  base::SequencedTaskRunner::RunPosted();
  std::cout << "PASS native request body numbering: read, hashed, refused, absent and flushed "
               "bodies leave no hole in the browser sequence\n";
}

void RequestContent() {
  auto& sink = reb::NativeNetworkCaptureSink::Get();
  auto& artifacts = reb::NativeArtifactCaptureSink::Get();
  const auto mask = reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kNetwork);
  base::test_now_ns = 100;
  network::ResourceRequest request;
  request.method = "POST";
  request.url = GURL("https", "api.hcaptcha.test", "/checksiteconfig",
                     "v=1&host=accounts.hcaptcha.test&sitekey=site");
  request.headers.SetHeader("Content-Type", "Application/JSON; charset=UTF-8");
  const std::string json(816, '{');
  request.request_body = BytesBody({Bytes(json.substr(0, 300)), Bytes(json.substr(300))});
  const auto start = [&] {
    sink.RecordRequestStarted(172, 0, 0, 4, 5, 11, 12, request, reb::NativeBrowserLoaderKind(2));
  };

  // Metadata-only session: host-only start, body summary without bytes or path.
  events.clear();
  artifacts.calls.clear();
  sink.SetEmitter(Emit, 22, mask, 200);
  start();
  // The body is hashed off this sequence; its record follows the hash.
  assert(events.size() == 1 && base::ThreadPool::RunPending() == 1);
  assert(events.size() == 2 && AllValid());
  assert(events[0].header.type == reb::NativeProbeType::kRequestStarted &&
         Payload(events[0]) == "POST api.hcaptcha.test" && events[0].header.scheme_class == 2 &&
         events[1].header.scheme_class == 0 && events[0].header.loader_kind == 3 &&
         events[1].header.loader_kind == 0);
  auto body = Body(events[1]);
  assert(events[1].header.parent_event_id == events[0].header.sequence_number);
  assert(events[1].header.request_id == 172 && events[1].header.tab_id == 4 &&
         events[1].header.frame_id == 5 && events[1].header.browser_context_id_high == 11 &&
         events[1].header.browser_context_id_low == 12 && events[1].header.artifact_id == 0);
  assert(body.state == static_cast<std::uint8_t>(State::kMetadataOnly) &&
         body.kind == static_cast<std::uint8_t>(Kind::kBytes) && body.body_length == 816 &&
         body.element_count == 2 && body.captured_length == 0 &&
         (body.flags & reb::kRequestBodyContentCapture) == 0 &&
         (body.flags & reb::kRequestBodyDigestPresent) != 0 &&
         (body.flags & reb::kRequestBodyRead) != 0 && Type(body) == "application/json");
  assert(body.sha256 == crypto::hash::Sha256(json));
  assert(artifacts.calls.empty());

  // Content session: raw target and the provisional header block (HeaderBlocks
  // covers it), then the body record once the artifact sink has read it.
  const auto read = [&](const std::uint64_t length, const std::uint64_t artifact,
                        const std::array<std::uint8_t, 32>& digest) {
    reb::NativeRequestBodyReadOutcome outcome;
    outcome.state = reb::NativeRequestBodyState::kCaptured;
    outcome.artifact_id = artifact;
    outcome.body_length = length;
    outcome.captured_length = length;
    outcome.sha256 = digest;
    assert(artifacts.read_calls.size() == 1);
    const auto creator = std::move(artifacts.read_calls[0].record).Run(outcome);
    assert(creator == Last(reb::NativeProbeType::kRequestBody).header.sequence_number);
    return Body(Last(reb::NativeProbeType::kRequestBody));
  };
  events.clear();
  artifacts.read_calls.clear();
  sink.SetEmitter(Emit, 22, mask, 200, true);
  start();
  assert(events.size() == 3 && AllValid() &&
         events[2].header.type == reb::NativeProbeType::kRequestHeaders &&
         base::ThreadPool::pending.empty());
  const auto target = Target(events[1]);
  const std::string expected_target =
      "/checksiteconfig?v=1&host=accounts.hcaptcha.test&sitekey=site";
  assert(events[1].header.parent_event_id == events[0].header.sequence_number);
  assert(target.scheme == static_cast<std::uint8_t>(reb::RequestScheme::kHttps) &&
         target.port == 0 && target.target_length == expected_target.size() &&
         std::string(target.target_prefix.data(), expected_target.size()) == expected_target);
  assert(artifacts.read_calls.size() == 1 && artifacts.read_calls[0].request_id == 172 &&
         artifacts.read_calls[0].frame_id == 5 &&
         artifacts.read_calls[0].mime_type == "application/json" &&
         artifacts.read_calls[0].url == "https://api.hcaptcha.test" + expected_target);
  body = read(json.size(), 900, crypto::hash::Sha256(json));
  assert(AllValid() && Last(reb::NativeProbeType::kRequestBody).header.parent_event_id ==
                           events[0].header.sequence_number);
  assert(body.state == static_cast<std::uint8_t>(State::kCaptured) && body.captured_length == 816 &&
         (body.flags & reb::kRequestBodyContentCapture) != 0 &&
         (body.flags & reb::kRequestBodyRead) != 0 &&
         (body.flags & reb::kRequestBodyLengthPartial) == 0 &&
         body.sha256 == crypto::hash::Sha256(json) &&
         Last(reb::NativeProbeType::kRequestBody).header.artifact_id == 900);
  assert(artifacts.Count(reb::NativeArtifactKind::kRequestBody) == 0);

  // A long target keeps its original length and is retained whole under its
  // origin; the body artifact URL stays whole.
  const std::string key(300, 'k');
  request.url = GURL("https", "api.hcaptcha.test", "/checkcaptcha/site/" + key, "", 8443);
  request.headers = {};
  events.clear();
  artifacts.read_calls.clear();
  start();
  assert(AllValid());
  const auto long_record = Last(reb::NativeProbeType::kRequestTarget);
  const auto long_target = Target(long_record);
  assert(long_target.target_length == 19 + key.size() && long_target.port == 8443 &&
         long_target.reserved0 ==
             static_cast<std::uint8_t>(reb::RequestTargetRetention::kRetained) &&
         long_record.header.artifact_id != 0);
  const auto& full = artifacts.calls.back();
  assert(full.kind == reb::NativeArtifactKind::kRequestTarget &&
         full.creator_event_id == long_record.header.sequence_number &&
         full.url == "https://api.hcaptcha.test:8443" && full.mime_type == "text/plain" &&
         std::string(full.content.begin(), full.content.end()) == "/checkcaptcha/site/" + key);
  assert(artifacts.read_calls.size() == 1 &&
         artifacts.read_calls[0].url == "https://api.hcaptcha.test:8443/checkcaptcha/site/" + key &&
         artifacts.read_calls[0].mime_type == "application/octet-stream");
  body = read(json.size(), 901, crypto::hash::Sha256(json));
  assert(AllValid() && body.content_type_length == 0 && (body.flags & 0x30) == 0);

  // A body past what older sessions kept is read whole: its record takes the
  // read's exact length and digest.
  request.headers.SetHeader("content-type", "text/plain");
  const std::vector<std::uint8_t> large(17U * 1024U * 1024U, 'x');
  request.request_body = BytesBody({large});
  events.clear();
  artifacts.read_calls.clear();
  start();
  assert(std::none_of(events.begin(), events.end(), [](const auto& event) {
    return event.header.type == reb::NativeProbeType::kRequestBody;
  }));
  body = read(large.size(), 902, crypto::hash::Sha256(large));
  assert(AllValid() && body.state == static_cast<std::uint8_t>(State::kCaptured) &&
         body.body_length == large.size() && body.captured_length == large.size() &&
         body.sha256 == crypto::hash::Sha256(large) &&
         (body.flags & reb::kRequestBodyDigestSizeLimit) == 0);

  // File, blob, stream and mixed bodies are read once the hook hands the
  // request over; the record follows the read. An unknown part is named, not read.
  const auto calls = artifacts.Count(reb::NativeArtifactKind::kRequestBody);
  const auto kind_case = [&](network::DataElement first, Kind kind, bool with_bytes) {
    auto element_body = std::make_shared<network::ResourceRequestBody>();
    if (with_bytes) {
      element_body->elements_mutable()->emplace_back(network::DataElementBytes(Bytes("abc")));
    }
    element_body->elements_mutable()->push_back(std::move(first));
    request.request_body = element_body;
    events.clear();
    artifacts.read_calls.clear();
    start();
    if (kind == Kind::kUnknown) {
      const auto value = Body(Last(reb::NativeProbeType::kRequestBody));
      assert(AllValid() && value.state == static_cast<std::uint8_t>(State::kNotCapturedBodyKind) &&
             (value.flags & reb::kRequestBodyLengthPartial) != 0);
      return;
    }
    assert(std::none_of(events.begin(), events.end(), [](const auto& event) {
      return event.header.type == reb::NativeProbeType::kRequestBody;
    }));
    sink.TeeRequestBody(172, request);
    assert(artifacts.read_calls.size() == 1 && artifacts.read_calls[0].request_id == 172 &&
           artifacts.read_calls[0].url ==
               "https://api.hcaptcha.test:8443/checkcaptcha/site/" + key &&
           artifacts.read_calls[0].mime_type == "text/plain");
    reb::NativeRequestBodyReadOutcome outcome;
    outcome.state = reb::NativeRequestBodyState::kCaptured;
    outcome.artifact_id = 960;
    outcome.body_length = 4096;
    outcome.captured_length = 4096;
    outcome.sha256.fill(0x5a);
    const auto creator = std::move(artifacts.read_calls[0].record).Run(outcome);
    const auto& record = Last(reb::NativeProbeType::kRequestBody);
    const auto value = Body(record);
    assert(AllValid() && creator == record.header.sequence_number &&
           record.header.artifact_id == 960 &&
           record.header.parent_event_id ==
               Last(reb::NativeProbeType::kRequestStarted).header.sequence_number &&
           value.kind == static_cast<std::uint8_t>(kind) &&
           value.state == static_cast<std::uint8_t>(State::kCaptured) &&
           (value.flags & reb::kRequestBodyRead) != 0 &&
           (value.flags & reb::kRequestBodyLengthPartial) == 0 &&
           (value.flags & reb::kRequestBodyDigestPresent) != 0 && value.body_length == 4096);
  };
  kind_case(network::DataElement(network::DataElementFile{}), Kind::kFile, false);
  kind_case(network::DataElement(network::DataElementDataPipe{}), Kind::kDataPipe, false);
  kind_case(network::DataElement(network::DataElementChunkedDataPipe{}), Kind::kChunkedDataPipe,
            false);
  kind_case(network::DataElement(), Kind::kUnknown, false);
  kind_case(network::DataElement(network::DataElementFile{}), Kind::kMixed, true);
  assert(artifacts.Count(reb::NativeArtifactKind::kRequestBody) == calls);
  // A read the disk reserve refused keeps the read flag and a lower-bound length.
  request.request_body = std::make_shared<network::ResourceRequestBody>();
  request.request_body->elements_mutable()->emplace_back(network::DataElementFile{});
  events.clear();
  artifacts.read_calls.clear();
  start();
  sink.TeeRequestBody(172, request);
  {
    reb::NativeRequestBodyReadOutcome outcome;
    outcome.state = reb::NativeRequestBodyState::kNotCapturedDiskReserve;
    outcome.body_length = 65536;
    assert(std::move(artifacts.read_calls[0].record).Run(outcome) != 0);
    const auto& record = Last(reb::NativeProbeType::kRequestBody);
    const auto value = Body(record);
    assert(AllValid() && record.header.artifact_id == 0 &&
           value.state == static_cast<std::uint8_t>(State::kNotCapturedDiskReserve) &&
           (value.flags & reb::kRequestBodyRead) != 0 &&
           (value.flags & reb::kRequestBodyLengthPartial) != 0 &&
           (value.flags & reb::kRequestBodyDigestPresent) == 0 && value.body_length == 65536);
  }
  // A read the artifact sink refuses at the hook is recorded at once, unread.
  request.request_body = std::make_shared<network::ResourceRequestBody>();
  request.request_body->elements_mutable()->emplace_back(network::DataElementFile{});
  for (const auto& [admission, state] :
       {std::pair{reb::NativeRequestContentAdmission::kRefused, State::kNotCapturedTransferRefused},
        std::pair{reb::NativeRequestContentAdmission::kUnavailable,
                  State::kNotCapturedArtifactUnavailable}}) {
    artifacts.read_admission = admission;
    events.clear();
    start();
    sink.TeeRequestBody(172, request);
    const auto value = Body(Last(reb::NativeProbeType::kRequestBody));
    assert(AllValid() && value.state == static_cast<std::uint8_t>(state) &&
           (value.flags & reb::kRequestBodyRead) == 0 &&
           (value.flags & reb::kRequestBodyLengthPartial) != 0);
  }
  artifacts.read_admission = reb::NativeRequestContentAdmission::kQueued;
  // A read still running at capture end is recorded incomplete; its late result is dropped.
  events.clear();
  artifacts.read_calls.clear();
  start();
  sink.TeeRequestBody(172, request);
  sink.SetEmitter(Emit, 22, mask, 200, true);
  const auto flushed = Body(Last(reb::NativeProbeType::kRequestBody));
  assert(AllValid() &&
         flushed.state == static_cast<std::uint8_t>(State::kNotCapturedReadIncomplete) &&
         (flushed.flags & reb::kRequestBodyRead) != 0);
  assert(std::move(artifacts.read_calls[0].record).Run({}) == 0);

  // A password form post is read like any other body in a content session and
  // says what it is; a Metadata only session keeps neither bytes nor a digest.
  request.request_body = BytesBody({Bytes("user=a&password=b")});
  request.request_body->set_contains_sensitive_info(true);
  events.clear();
  artifacts.read_calls.clear();
  start();
  body = read(17, 903, crypto::hash::Sha256(std::string_view("user=a&password=b")));
  assert(AllValid() && body.state == static_cast<std::uint8_t>(State::kCaptured) &&
         (body.flags & reb::kRequestBodyCredentialForm) != 0);
  sink.SetEmitter(Emit, 22, mask, 200);
  events.clear();
  start();
  body = Body(Last(reb::NativeProbeType::kRequestBody));
  assert(AllValid() && base::ThreadPool::pending.empty() &&
         body.state == static_cast<std::uint8_t>(State::kNotCapturedCredentialForm) &&
         body.body_length == 17 && (body.flags & 0x06) == 0 &&
         (body.flags & reb::kRequestBodyCredentialForm) != 0 &&
         artifacts.Count(reb::NativeArtifactKind::kRequestBody) == calls);
  sink.SetEmitter(Emit, 22, mask, 200, true);

  // Empty, unavailable, refused and unsupported-URL outcomes are explicit.
  request.request_body = BytesBody({{}});
  events.clear();
  start();
  body = Body(Last(reb::NativeProbeType::kRequestBody));
  assert(AllValid() && body.state == static_cast<std::uint8_t>(State::kEmpty) &&
         body.sha256 == crypto::hash::Sha256(std::string_view()));
  request.request_body = BytesBody({Bytes("payload")});
  const auto retention = [] {
    return static_cast<reb::RequestTargetRetention>(
        Target(Last(reb::NativeProbeType::kRequestTarget)).reserved0);
  };
  artifacts.enabled = false;
  events.clear();
  start();
  assert(AllValid() &&
         Body(Last(reb::NativeProbeType::kRequestBody)).state ==
             static_cast<std::uint8_t>(State::kNotCapturedArtifactUnavailable) &&
         retention() == reb::RequestTargetRetention::kNotRetainedArtifactUnavailable);
  artifacts.enabled = true;
  for (const auto& [admission, state, target_retention] :
       {std::tuple{reb::NativeRequestContentAdmission::kRefused, State::kNotCapturedTransferRefused,
                   reb::RequestTargetRetention::kNotRetainedTransferRefused},
        std::tuple{reb::NativeRequestContentAdmission::kUnavailable,
                   State::kNotCapturedArtifactUnavailable,
                   reb::RequestTargetRetention::kNotRetainedArtifactUnavailable}}) {
    artifacts.admission = admission;
    artifacts.read_admission = admission;
    events.clear();
    start();
    assert(AllValid() &&
           Body(Last(reb::NativeProbeType::kRequestBody)).state ==
               static_cast<std::uint8_t>(state) &&
           retention() == target_retention &&
           Last(reb::NativeProbeType::kRequestTarget).header.artifact_id == 0);
  }
  artifacts.admission = reb::NativeRequestContentAdmission::kQueued;
  artifacts.read_admission = reb::NativeRequestContentAdmission::kQueued;
  // A WebSocket's opening request has no body, and its target is kept whole
  // like any other.
  request.url = GURL("wss", "socket.test", "/stream/" + key);
  request.request_body = nullptr;
  events.clear();
  artifacts.read_calls.clear();
  start();
  assert(AllValid() &&
         Body(Last(reb::NativeProbeType::kRequestBody)).state ==
             static_cast<std::uint8_t>(State::kNoBody) &&
         Target(Last(reb::NativeProbeType::kRequestTarget)).scheme ==
             static_cast<std::uint8_t>(reb::RequestScheme::kWss) &&
         retention() == reb::RequestTargetRetention::kRetained &&
         artifacts.calls.back().url == "wss://socket.test");
  request.request_body = BytesBody({Bytes("payload")});
  // A body to a URL longer than any artifact URL keeps its origin; its target,
  // at the request target bound, is whole.
  static_assert(reb::kNativeRequestTargetMaxBytes == reb::kNativeArtifactMaxUrlBytes);
  const std::string long_path = "/" + std::string(reb::kNativeArtifactMaxUrlBytes - 1, 'p');
  request.url = GURL("https", "api.test", long_path);
  events.clear();
  artifacts.read_calls.clear();
  start();
  assert(artifacts.read_calls.size() == 1 && artifacts.read_calls[0].url == "https://api.test" &&
         artifacts.calls.back().content.size() == long_path.size() &&
         retention() == reb::RequestTargetRetention::kRetained);
  assert(read(7, 904, crypto::hash::Sha256(std::string_view("payload"))).state ==
             static_cast<std::uint8_t>(State::kCaptured) &&
         AllValid());
  request.url = GURL("ftp", "files.test", long_path);
  events.clear();
  artifacts.read_calls.clear();
  start();
  assert(AllValid() && artifacts.read_calls.size() == 1 &&
         artifacts.read_calls[0].url == "ftp://files.test" &&
         retention() == reb::RequestTargetRetention::kNotRetainedUrl);
  // A data: URL is named by its media type and keeps the start of itself.
  request.url = GURL("data", "", "text/plain;base64," + std::string(4096, 'A'));
  events.clear();
  artifacts.read_calls.clear();
  start();
  assert(AllValid() && artifacts.read_calls.size() == 1 &&
         artifacts.read_calls[0].url == "data:text/plain;base64" &&
         retention() == reb::RequestTargetRetention::kNotRetainedUrl);
  request.url.valid_ = false;
  events.clear();
  start();
  assert(AllValid() &&
         Body(Last(reb::NativeProbeType::kRequestBody)).state ==
             static_cast<std::uint8_t>(State::kNotCapturedUrl) &&
         Target(Last(reb::NativeProbeType::kRequestTarget)).target_length == 0);

  // Redirects in a content session carry their new target as a child.
  net::RedirectInfo redirect;
  redirect.new_method = "GET";
  redirect.new_url = GURL("https", "accounts.hcaptcha.test", "/demo", "sitekey=site");
  network::mojom::URLResponseHead head;
  head.headers = std::make_shared<net::HttpResponseHeaders>();
  head.headers->code = 307;
  head.headers->content_encoding = "gzip";
  head.mime_type = "text/html";
  events.clear();
  sink.RecordRequestRedirected(172, 0, 0, 4, 5, 11, 12, redirect, head);
  assert(events.size() == 4 && AllValid() &&
         events[1].header.parent_event_id == events[0].header.sequence_number &&
         Target(events[1]).target_length == 18);
  // Chromium discards a redirect's body, so the hop says so instead of looking empty.
  reb::ResponseBodyPayload hop;
  assert(events[2].header.type == reb::NativeProbeType::kResponseBody &&
         events[2].header.parent_event_id == events[0].header.sequence_number &&
         events[2].header.artifact_id == 0 &&
         reb::DecodeResponseBodyPayload(events[2].inline_payload, hop) &&
         hop.state == static_cast<std::uint8_t>(reb::ResponseBodyState::kRedirected) &&
         hop.coding_count == 1 && hop.codings[0] == 1 &&
         std::string_view(hop.content_type.data(), hop.content_type_length) == "text/html" &&
         events[3].header.type == reb::NativeProbeType::kResponseHeaders);

  // The body record's parent is noted for the tee, or says the channel is down.
  auto& bodies = reb::NativeResponseBodyCapture::Get();
  bodies.noted.clear();
  events.clear();
  const auto response = sink.RecordResponseStarted(172, 0, 0, 4, 5, 11, 12, head);
  assert(events.size() == 2 && bodies.noted.size() == 1 &&
         bodies.noted[0].sequence_number == response && bodies.noted[0].tab_id == 4);
  artifacts.enabled = false;
  events.clear();
  static_cast<void>(sink.RecordResponseStarted(172, 0, 0, 4, 5, 11, 12, head));
  assert(events.size() == 3 && AllValid() && bodies.noted.size() == 1);
  reb::ResponseBodyPayload unavailable;
  assert(reb::DecodeResponseBodyPayload(events[1].inline_payload, unavailable) &&
         unavailable.state ==
             static_cast<std::uint8_t>(reb::ResponseBodyState::kNotCapturedArtifactUnavailable) &&
         events[1].header.parent_event_id == events[0].header.sequence_number);
  artifacts.enabled = true;
  events.clear();
  static_cast<void>(sink.RecordResponseStarted(172, 0, 0, 4, 5, 11, 12, head, true));
  assert(events.size() == 1 && bodies.noted.size() == 1);
  network::URLLoaderCompletionStatus aborted;
  aborted.error_code = -3;
  sink.RecordRequestCompleted(172, 0, 0, 4, 5, 11, 12, aborted);
  assert(bodies.completions.size() == 1 && bodies.completions[0].request_id == 172 &&
         bodies.completions[0].frame_id == 5 && bodies.completions[0].error_code == -3);

  // Reconfiguring without content returns to metadata-only.
  sink.SetEmitter(Emit, 22, mask, 200);
  events.clear();
  sink.RecordRequestRedirected(172, 0, 0, 4, 5, 11, 12, redirect, head);
  static_cast<void>(sink.RecordResponseStarted(172, 0, 0, 4, 5, 11, 12, head));
  sink.RecordRequestCompleted(172, 0, 0, 4, 5, 11, 12, aborted);
  start();
  assert(std::none_of(events.begin(), events.end(),
                      [](const auto& event) {
                        return event.header.type == reb::NativeProbeType::kRequestTarget ||
                               event.header.type == reb::NativeProbeType::kResponseBody;
                      }) &&
         bodies.noted.size() == 1 && bodies.completions.size() == 1);
  sink.SetEmitter(nullptr, 0, 0, 0, true);
  events.clear();
  start();
  assert(events.empty());
  std::cout
      << "PASS native request content: metadata-only off-thread digest/type/length, content "
         "target and body read, a 17 MiB body whole, file/blob/stream/mixed kinds, credential "
         "form captured and flagged, unavailable/refused/URL/disk-reserve outcomes for bodies "
         "and full targets, "
         "redirect target, redirected and unavailable response bodies, tee parent and "
         "completion hand-off\n";
}
