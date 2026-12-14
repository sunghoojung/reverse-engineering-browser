// Content-mode request bodies and request content limits through the real
// network and artifact sinks. Included by main.cc inside its anonymous
// namespace, after the shared helpers it uses.
#pragma once

// Content-mode request bodies through the real network and artifact sinks to
// the production receiver; the Python stage replays them through the broker.
void RequestBodies(reb::ArtifactReceiver& receiver, const std::filesystem::path& output) {
  base::test_now_ns = 100;
  NativeArtifactSocketClient::Get().connected = true;
  NativeArtifactCaptureSink::Get().SetEmitter(Emit, kSession, kMask, 200);
  auto& network = reb::NativeNetworkCaptureSink::Get();
  network.SetEmitter(Emit, kSession, kMask, 200, true);
  struct Body {
    std::uint64_t request_id;
    std::string url;
    std::string content;
  };
  const std::string json = "{\"v\":\"1\",\"host\":\"accounts.hcaptcha.test\",\"sitekey\":\"" +
                           std::string(740, 's') + "\"}";
  // The second body is past the 4 MiB record digest; its artifact digest is
  // computed off the UI sequence and checked by the receiver.
  const Body bodies[] = {
      {401, "https://api.hcaptcha.test/checksiteconfig?v=1&host=accounts.hcaptcha.test", json},
      {402, "https://api.hcaptcha.test/getcaptcha/site",
       "{\"data\":\"" + std::string(5U * 1024U * 1024U, 'm') + "\"}"},
  };
  std::ofstream expected(output / "request-bodies.json");
  std::ofstream expected_headers(output / "request-headers.json");
  std::uint64_t first_header_artifact = 0;
  expected << "[";
  expected_headers << "[";
  for (std::size_t index = 0; index < std::size(bodies); ++index) {
    const auto& body = bodies[index];
    network::ResourceRequest request;
    request.method = "POST";
    request.resource_type = 13;
    request.url = GURL(body.url);
    request.headers.SetHeader("Content-Type", "application/json;charset=UTF-8");
    request.request_body = BodyOf(body.content);
    network.RecordRequestStarted(body.request_id, 0, 0, 1, kFrame, 11, 12, request);
    Check(base::ThreadPool::RunPending() == 1, "The body is read off the UI sequence");
    const auto started = LastOf(NativeProbeType::kRequestStarted);
    const auto target = LastOf(NativeProbeType::kRequestTarget);
    const auto record = LastOf(NativeProbeType::kRequestBody);
    const auto payload = BodyPayload(record);
    Check(target.header.parent_event_id == started.header.sequence_number &&
              record.header.parent_event_id == started.header.sequence_number &&
              reb::IsValidEvent(std::bit_cast<reb::EventRecord>(target)),
          "Target and body are exact children of the start record");
    const auto artifact_id = record.header.artifact_id;
    const auto& transfer = *NativeArtifactSocketClient::Get().transfers.at(artifact_id);
    Check(transfer.header.kind == reb::NativeArtifactKind::kRequestBody &&
              transfer.header.capture_origin == reb::NativeArtifactCaptureOrigin::kNetworkRequest &&
              (transfer.header.flags & reb::kNativeArtifactFlagSensitive) != 0 &&
              transfer.header.creator_event_id == record.header.sequence_number &&
              transfer.url == body.url && transfer.mime_type == "application/json" &&
              std::equal(transfer.content.begin(), transfer.content.end(), body.content.begin(),
                         body.content.end()),
          "Request body artifact header names its body record, full URL and type");
    const auto digest = crypto::hash::Sha256(body.content);
    Check(transfer.header.expected_sha256 == digest, "The artifact carries its exact digest");
    Receive(receiver, artifact_id);
    CheckCapture(artifact_id, record.header.sequence_number, body.request_id);
    Check(payload.sha256 == digest && payload.body_length == body.content.size() &&
              payload.captured_length == body.content.size() &&
              (payload.flags & reb::kRequestBodyRead) != 0 &&
              payload.state == static_cast<std::uint8_t>(reb::RequestBodyState::kCaptured),
          "Body record describes the whole body and its digest, past 4 MiB too");
    // The provisional header block follows the body as its own sensitive
    // artifact; the second request's identical block names the first one.
    const NativeProbeEvent headers = LastOf(NativeProbeType::kRequestHeaders);
    reb::HeaderBlockPayload header_payload;
    Check(headers.header.parent_event_id == started.header.sequence_number &&
              reb::IsValidEvent(std::bit_cast<reb::EventRecord>(headers)) &&
              reb::DecodeHeaderBlockPayload(headers.inline_payload, header_payload),
          "Request header record is a valid child of the start record");
    if (index != 0) {
      Check(header_payload.state == static_cast<std::uint8_t>(reb::HeaderState::kCapturedShared) &&
                headers.header.artifact_id == first_header_artifact &&
                !NativeArtifactSocketClient::Get().transfers.contains(headers.header.artifact_id),
            "An identical header block is retained once and shared by artifact ID");
    } else {
      first_header_artifact = headers.header.artifact_id;
      const auto& header_transfer =
          *NativeArtifactSocketClient::Get().transfers.at(headers.header.artifact_id);
      Check(header_transfer.header.kind == reb::NativeArtifactKind::kRequestHeaders &&
                header_transfer.header.creator_event_id == headers.header.sequence_number &&
                header_transfer.mime_type == "text/plain" && header_transfer.url == body.url,
            "Request header artifact names its header record, URL and text type");
      Receive(receiver, headers.header.artifact_id);
      CheckCapture(headers.header.artifact_id, headers.header.sequence_number, body.request_id);
      expected_headers << "\n{\"start_sequence\":\"" << started.header.sequence_number
                       << "\",\"header_sequence\":\"" << headers.header.sequence_number
                       << "\",\"artifact_id\":\"" << headers.header.artifact_id << "\",\"url\":\""
                       << body.url << "\"}";
    }
    expected << (index ? ",\n" : "\n") << "{\"request_id\":\"" << body.request_id
             << "\",\"start_sequence\":\"" << started.header.sequence_number
             << "\",\"body_sequence\":\"" << record.header.sequence_number
             << "\",\"artifact_id\":\"" << artifact_id << "\",\"url\":\"" << body.url
             << "\",\"mime_type\":\"application/json\",\"body_length\":" << payload.body_length
             << ",\"captured_length\":" << payload.captured_length
             << ",\"state\":" << static_cast<unsigned>(payload.state) << ",\"sha256\":\""
             << Hex(digest) << "\"}";
  }
  // A multipart upload with a file and a stream-body fetch are read off the UI
  // sequence; each record follows its read and creates its artifact.
  struct ReadBody {
    std::uint64_t request_id;
    std::string url;
    std::string content_type;
    std::string mime_type;
    std::vector<network::DataElement> (*parts)();
    std::string content;
  };
  const ReadBody reads[] = {
      {404, "https://api.hcaptcha.test/upload", "multipart/form-data; boundary=b",
       "multipart/form-data",
       [] {
         std::vector<network::DataElement> parts;
         parts.emplace_back(
             network::DataElementBytes(Bytes("--b\r\nContent-Type: image/png\r\n\r\n")));
         parts.emplace_back(network::DataElementFile{});
         parts.emplace_back(network::DataElementBytes(Bytes("\r\n--b--\r\n")));
         return parts;
       },
       "--b\r\nContent-Type: image/png\r\n\r\n" + std::string(3000, '\x89') + "\r\n--b--\r\n"},
      {405, "https://api.hcaptcha.test/stream", "application/x-ndjson", "application/x-ndjson",
       [] {
         std::vector<network::DataElement> parts;
         parts.emplace_back(network::DataElementChunkedDataPipe{});
         return parts;
       },
       "{\"n\":1}\n{\"n\":2}\n"},
  };
  for (const auto& read : reads) {
    network::ResourceRequest request;
    request.method = "POST";
    request.resource_type = 13;
    request.url = GURL(read.url);
    request.headers.SetHeader("Content-Type", read.content_type);
    request.request_body = std::make_shared<network::ResourceRequestBody>();
    *request.request_body->elements_mutable() = read.parts();
    const auto records_before = std::ranges::count_if(
        events, [](const auto& e) { return e.header.type == NativeProbeType::kRequestBody; });
    network.RecordRequestStarted(read.request_id, 0, 0, 1, kFrame, 11, 12, request);
    const auto started = LastOf(NativeProbeType::kRequestStarted);
    Check(std::ranges::count_if(events,
                                [](const auto& e) {
                                  return e.header.type == NativeProbeType::kRequestBody;
                                }) == records_before,
          "A body with file, blob or stream parts waits for its read");
    reb::NativeRequestBodyReader::reads.clear();
    network.TeeRequestBody(read.request_id, request);
    Check(reb::NativeRequestBodyReader::reads.size() == 1, "The read starts at the hook");
    reb::NativeRequestBodyReader::Finish(0, base::as_byte_span(read.content),
                                         reb::NativeRequestBodyReadEnd::kComplete,
                                         read.content.size());
    const auto record = LastOf(NativeProbeType::kRequestBody);
    const auto payload = BodyPayload(record);
    const auto digest = crypto::hash::Sha256(read.content);
    const auto& transfer =
        *NativeArtifactSocketClient::Get().transfers.at(record.header.artifact_id);
    Check(record.header.parent_event_id == started.header.sequence_number &&
              payload.state == static_cast<std::uint8_t>(reb::RequestBodyState::kCaptured) &&
              (payload.flags & reb::kRequestBodyRead) != 0 &&
              (payload.flags & reb::kRequestBodyLengthPartial) == 0 &&
              payload.body_length == read.content.size() &&
              payload.captured_length == read.content.size() && payload.sha256 == digest &&
              transfer.ended && transfer.header.creator_event_id == record.header.sequence_number &&
              transfer.header.expected_sha256 == digest && transfer.mime_type == read.mime_type &&
              std::string(transfer.content.begin(), transfer.content.end()) == read.content,
          "A read body is retained with its exact bytes, length and digest, created by its record");
    Receive(receiver, record.header.artifact_id);
    CheckCapture(record.header.artifact_id, record.header.sequence_number, read.request_id);
    expected << ",\n{\"request_id\":\"" << read.request_id << "\",\"start_sequence\":\""
             << started.header.sequence_number << "\",\"body_sequence\":\""
             << record.header.sequence_number << "\",\"artifact_id\":\""
             << record.header.artifact_id << "\",\"url\":\"" << read.url << "\",\"mime_type\":\""
             << read.mime_type << "\",\"body_length\":" << payload.body_length
             << ",\"captured_length\":" << payload.captured_length
             << ",\"state\":" << static_cast<unsigned>(payload.state) << ",\"sha256\":\""
             << Hex(digest) << "\"}";
  }
  expected << "\n]\n";
  expected_headers << "\n]\n";

  // A GraphQL GET whose target is far past the inline prefix.
  const std::string query =
      "operationName=Search&variables=" + std::string(7900, 'v') + "&extensions=%7B%7D";
  network::ResourceRequest graphql;
  graphql.url = GURL("https://api.hcaptcha.test/graphql?" + query);
  network.RecordRequestStarted(403, 0, 0, 1, kFrame, 11, 12, graphql);
  Check(base::ThreadPool::RunPending() == 0, "The full target is queued whole");
  const auto started = LastOf(NativeProbeType::kRequestStarted);
  const auto target = LastOf(NativeProbeType::kRequestTarget);
  reb::RequestTargetPayload decoded;
  Check(reb::DecodeRequestTargetPayload(target.inline_payload, decoded) &&
            reb::IsValidEvent(std::bit_cast<reb::EventRecord>(target)) &&
            decoded.reserved0 ==
                static_cast<std::uint8_t>(reb::NativeRequestTargetRetention::kRetained) &&
            target.header.artifact_id != 0,
        "A long target names its retained full-target artifact");
  const std::string full = "/graphql?" + query;
  const auto& transfer = *NativeArtifactSocketClient::Get().transfers.at(target.header.artifact_id);
  Check(transfer.header.kind == reb::NativeArtifactKind::kRequestTarget &&
            transfer.header.capture_origin == reb::NativeArtifactCaptureOrigin::kNetworkRequest &&
            (transfer.header.flags & reb::kNativeArtifactFlagSensitive) != 0 &&
            transfer.header.creator_event_id == target.header.sequence_number &&
            transfer.url == "https://api.hcaptcha.test" && transfer.mime_type == "text/plain" &&
            std::string(transfer.content.begin(), transfer.content.end()) == full &&
            decoded.target_length == full.size(),
        "The full target is retained byte for byte under its origin");
  const auto target_id = target.header.artifact_id;
  Receive(receiver, target_id);
  CheckCapture(target_id, target.header.sequence_number, 403);
  std::ofstream targets(output / "request-targets.json");
  targets << "[{\"request_id\":\"403\",\"start_sequence\":\"" << started.header.sequence_number
          << "\",\"target_sequence\":\"" << target.header.sequence_number << "\",\"artifact_id\":\""
          << target_id << "\",\"origin\":\"https://api.hcaptcha.test\""
          << ",\"target_length\":" << full.size() << ",\"sha256\":\""
          << Hex(crypto::hash::Sha256(full)) << "\"}]\n";
  std::cout << "PASS request bodies: content-mode target/body/header children, sensitive "
               "request_body and request_headers artifacts with full URL, every body read and "
               "hashed off the UI sequence, an 8 KB target retained whole, receiver ACK joined "
               "to each creator record\n";
}

reb::RequestTargetPayload TargetPayload(const NativeProbeEvent& event) {
  reb::RequestTargetPayload value;
  Check(reb::DecodeRequestTargetPayload(event.inline_payload, value) &&
            reb::IsValidEvent(std::bit_cast<reb::EventRecord>(event)),
        "Produced request_target record passes the core validator");
  return value;
}

// Writes every frame a stream queued so far, as the writer would while the
// body is still being read, returning their pool shares, then runs the
// resumes the freed pool posted.
void DrainQueued() {
  for (auto& [id, transfer] : NativeArtifactSocketClient::Get().transfers) {
    static_cast<void>(id);
    transfer->reservation.Reset();
    for (auto& frame : transfer->frames) {
      frame->reservation.Reset();
    }
  }
  base::SequencedTaskRunner::RunPosted();
}

// No size limit or session byte budget, repeated bytes, the in-flight pool's
// backpressure, the background read and the disk reserve, all through the
// real network and artifact sinks.
void RequestContentLimits(const std::filesystem::path& output) {
  constexpr std::size_t kMiB = 1024U * 1024U;
  auto& network = reb::NativeNetworkCaptureSink::Get();
  auto& sink = NativeArtifactCaptureSink::Get();
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  std::uint64_t next_request = 600;
  const auto configure = [&] {
    Configure();
    sink.SetEmitter(Emit, kSession, kMask, 200);
    network.SetEmitter(Emit, kSession, kMask, 200, true);
    transfers.clear();
    reb::NativeRequestBodyReader::reads.clear();
  };
  const auto bodies = [] {
    return std::ranges::count_if(
        events, [](const auto& e) { return e.header.type == NativeProbeType::kRequestBody; });
  };
  // No request headers, so every transfer and pool share here is request
  // content. The read runs as the background sequence would, then the record.
  const auto post = [&](network::ResourceRequest request) {
    request.method = "POST";
    const auto before = bodies();
    network.RecordRequestStarted(next_request++, 0, 0, 1, kFrame, 11, 12, request);
    Check(bodies() == before, "An in-memory body's record waits for its read");
    base::ThreadPool::RunPending();
    return LastOf(NativeProbeType::kRequestBody);
  };
  const auto state_of = [](const NativeProbeEvent& event) {
    return static_cast<reb::RequestBodyState>(BodyPayload(event).state);
  };
  const auto with_body = [](std::string content) {
    network::ResourceRequest request;
    request.url = GURL("https://api.fixture.test/collect");
    request.request_body = BodyOf(content);
    return request;
  };
  // The open header's URL and type hold their share until written.
  const std::size_t metadata = std::string_view("https://api.fixture.test/collect").size() +
                               std::string_view("application/octet-stream").size();

  // 5,000 small distinct bodies are all retained, each holding its bytes.
  configure();
  for (int index = 0; index < 5000; ++index) {
    std::string content(200, 'b');
    const std::string number = std::to_string(index);
    std::copy(number.begin(), number.end(), content.begin());
    Check(state_of(post(with_body(std::move(content)))) == reb::RequestBodyState::kCaptured,
          "Every small body is retained");
  }
  Check(transfers.size() == 5000 && sink.in_flight_bytes() == 5000U * (200U + metadata),
        "5,000 bodies are queued, each holding exactly its bytes and metadata");
  transfers.clear();

  // Distinct bodies far past what an older session's 256 MiB budget allowed
  // are still retained: nothing counts what a session already kept.
  for (char fill = 'A'; fill < 'A' + 17; ++fill) {
    const auto record = post(with_body(std::string(16 * kMiB, fill)));
    Check(state_of(record) == reb::RequestBodyState::kCaptured && transfers.size() == 1 &&
              transfers.begin()->second->content.size() == 16 * kMiB,
          "A 16 MiB body past 256 MiB of earlier bodies is retained whole");
    transfers.clear();
  }

  // Identical bytes are sent twice; the receiver keeps one blob per digest.
  const std::string repeated(400 * 1024, 'r');
  Check(state_of(post(with_body(repeated))) == reb::RequestBodyState::kCaptured &&
            state_of(post(with_body(repeated))) == reb::RequestBodyState::kCaptured,
        "Both copies are captured");
  Check(transfers.size() == 2, "The repeat is still transferred and joined to its own record");

  // A password form post is captured like any other body, and says what it is.
  network::ResourceRequest login = with_body("user=a&password=b");
  login.request_body->set_contains_sensitive_info(true);
  const auto login_record = post(login);
  Check(state_of(login_record) == reb::RequestBodyState::kCaptured &&
            (BodyPayload(login_record).flags & reb::kRequestBodyCredentialForm) != 0 &&
            transfers.contains(login_record.header.artifact_id),
        "A content session captures a password form post and flags it");

  // A body larger than the whole in-flight pool is kept whole: the read takes
  // what the pool has room for and waits for the writer, never truncating.
  configure();
  std::string large(70 * kMiB + 5, '\0');
  for (std::size_t index = 0; index < large.size(); ++index) {
    large[index] = static_cast<char>(index * 7U);
  }
  network::ResourceRequest large_request = with_body(large);
  large_request.method = "POST";
  const auto before_large = bodies();
  network.RecordRequestStarted(next_request++, 0, 0, 1, kFrame, 11, 12, large_request);
  Check(base::ThreadPool::RunPending() == 1 && bodies() == before_large &&
            reb::NativeRequestBodyReader::Waiting(0) &&
            sink.in_flight_bytes() <= sink.memory_pool().stream_mark() + metadata,
        "A body past the pool waits for room, holding at most the stream mark");
  std::size_t drains = 0;
  while (reb::NativeRequestBodyReader::Waiting(0)) {
    DrainQueued();
    ++drains;
    Check(sink.in_flight_bytes() <= sink.memory_pool().stream_mark() + metadata,
          "Every refill stays within the stream mark");
  }
  const auto large_record = LastOf(NativeProbeType::kRequestBody);
  const auto large_payload = BodyPayload(large_record);
  const auto& large_copy = *transfers.at(large_record.header.artifact_id);
  Check(drains >= 2 &&
            large_payload.state == static_cast<std::uint8_t>(reb::RequestBodyState::kCaptured) &&
            large_payload.body_length == large.size() &&
            large_payload.captured_length == large.size() &&
            large_payload.sha256 == crypto::hash::Sha256(large) &&
            std::string(large_copy.content.begin(), large_copy.content.end()) == large &&
            large_copy.header.expected_sha256 == large_payload.sha256,
        "A 70 MiB body is captured whole with its digest after waiting for the writer");
  transfers.clear();
  Check(sink.in_flight_bytes() == 0, "Dropped transfers return their share");

  // Response tees and reads share the pool: a pool held full by other streams
  // makes the read wait, and it completes once that room is released.
  {
    auto held = reb::NativeArtifactReservation::Acquire(
        sink.memory_pool(), sink.memory_pool().stream_mark(), reb::NativeArtifactPoolUse::kStream);
    Check(held.is_valid(), "The test holds the whole stream share");
    network::ResourceRequest starved = with_body("{\"starved\":1}");
    starved.method = "POST";
    const auto before_starved = bodies();
    network.RecordRequestStarted(next_request++, 0, 0, 1, kFrame, 11, 12, starved);
    base::ThreadPool::RunPending();
    Check(bodies() == before_starved &&
              reb::NativeRequestBodyReader::Waiting(reb::NativeRequestBodyReader::reads.size() - 1),
          "A read the full pool cannot take waits, it is not refused");
    held.Reset();
    base::SequencedTaskRunner::RunPosted();
    Check(bodies() == before_starved + 1 &&
              state_of(LastOf(NativeProbeType::kRequestBody)) == reb::RequestBodyState::kCaptured,
          "The waiting read completes once the pool has room");
  }
  transfers.clear();

  NativeArtifactSocketClient::Get().reject_next = true;
  network::ResourceRequest refused_open = with_body("{}");
  refused_open.method = "POST";
  network.RecordRequestStarted(next_request++, 0, 0, 1, kFrame, 11, 12, refused_open);
  Check(state_of(LastOf(NativeProbeType::kRequestBody)) ==
                reb::RequestBodyState::kNotCapturedTransferRefused &&
            base::ThreadPool::pending.empty(),
        "A refused open header is named at once");
  reb::NativeRequestBodyReader::refuse = true;
  network::ResourceRequest unstarted = with_body("{}");
  unstarted.method = "POST";
  network.RecordRequestStarted(next_request++, 0, 0, 1, kFrame, 11, 12, unstarted);
  reb::NativeRequestBodyReader::refuse = false;
  Check(state_of(LastOf(NativeProbeType::kRequestBody)) ==
            reb::RequestBodyState::kNotCapturedTransferRefused,
        "A read that cannot start is named at once");
  // A data frame the writer refuses ends the read; the record names it.
  network::ResourceRequest rejected = with_body("{\"b\":2}");
  rejected.method = "POST";
  network.RecordRequestStarted(next_request++, 0, 0, 1, kFrame, 11, 12, rejected);
  NativeArtifactSocketClient::Get().reject_next = true;
  base::ThreadPool::RunPending();
  Check(state_of(LastOf(NativeProbeType::kRequestBody)) ==
                reb::RequestBodyState::kNotCapturedTransferRefused &&
            LastOf(NativeProbeType::kRequestBody).header.artifact_id == 0,
        "A refused data frame is named in the record, never captured");

  // A stream lost while its body is read is named in the record, and nothing
  // more follows it.
  configure();
  network::ResourceRequest losing = with_body(std::string(kMiB, 'c'));
  losing.method = "POST";
  const auto before_loss = bodies();
  network.RecordRequestStarted(next_request++, 0, 0, 1, kFrame, 11, 12, losing);
  const std::uint64_t lost_stream = std::ranges::max(transfers | std::views::keys);
  NativeArtifactCaptureSink::TransferCompleted(lost_stream,
                                               reb::NativeArtifactReceiveStatus::kIoError);
  Check(bodies() == before_loss, "A stream lost during its read waits for the read to end");
  base::ThreadPool::RunPending();
  const auto lost = LastOf(NativeProbeType::kRequestBody);
  Check(state_of(lost) == reb::RequestBodyState::kNotCapturedTransferRefused &&
            lost.header.artifact_id == 0 && !transfers.contains(lost_stream),
        "A stream lost during its read is recorded refused");
  const auto after_loss = events.size();
  NativeArtifactCaptureSink::TransferCompleted(lost_stream,
                                               reb::NativeArtifactReceiveStatus::kAccepted);
  Check(events.size() == after_loss, "The lost read leaves no pending entry behind");
  transfers.clear();

  // The receiver's disk reserve refuses a read body after its record, named
  // as its own reason, and the next body is still offered.
  reb::ArtifactReceiver full(
      output / "disk-reserve-request-receiver",
      {.disk_reserve_bytes = std::numeric_limits<std::uint64_t>::max(), .allow_sensitive = true});
  const auto reserved = post(with_body("{\"reserve\":1}"));
  Receive(full, reserved.header.artifact_id, true, reb::ArtifactReceiveStatus::kDiskReserve);
  Check(events.back().header.type == NativeProbeType::kArtifactCaptureFailed &&
            Payload(events.back()) == "disk_reserve" &&
            events.back().header.parent_event_id == reserved.header.sequence_number &&
            events.back().header.artifact_id == reserved.header.artifact_id,
        "A body the disk reserve refused is a disk_reserve failure joined to its record");
  Check(state_of(post(with_body("{\"reserve\":2}"))) == reb::RequestBodyState::kCaptured,
        "A disk reserve refusal does not stop later bodies being offered");
  transfers.clear();
  configure();

  // Targets: the inline prefix is the whole target up to 116 bytes; past it the
  // full target is retained whole, or the record names why not.
  const auto get = [&](const std::string& url) {
    network::ResourceRequest request;
    request.url = GURL(url);
    network.RecordRequestStarted(next_request++, 0, 0, 1, kFrame, 11, 12, request);
    return LastOf(NativeProbeType::kRequestTarget);
  };
  const auto retention = [](const reb::RequestTargetPayload& value) {
    return static_cast<reb::NativeRequestTargetRetention>(value.reserved0);
  };
  const std::string exact = "/" + std::string(reb::kNativeRequestTargetPrefixBytes - 1, 'e');
  const auto inline_target = get("https://api.fixture.test" + exact);
  Check(retention(TargetPayload(inline_target)) == reb::NativeRequestTargetRetention::kComplete &&
            inline_target.header.artifact_id == 0 && base::ThreadPool::pending.empty(),
        "A 116-byte target is complete inline");
  const auto long_target = get("https://api.fixture.test" + exact + "?q");
  Check(retention(TargetPayload(long_target)) == reb::NativeRequestTargetRetention::kRetained &&
            long_target.header.artifact_id != 0 && base::ThreadPool::pending.empty() &&
            transfers.contains(long_target.header.artifact_id),
        "A 117-byte target is retained in full, queued whole");
  Check(retention(TargetPayload(get("ftp://files.fixture.test" + exact + "?q"))) ==
            reb::NativeRequestTargetRetention::kNotRetainedUrl,
        "A scheme without an origin is named");
  NativeArtifactSocketClient::Get().connected = false;
  Check(retention(TargetPayload(get("https://api.fixture.test" + exact + "?off"))) ==
            reb::NativeRequestTargetRetention::kNotRetainedArtifactUnavailable,
        "A target without the artifact channel is named");
  NativeArtifactSocketClient::Get().connected = true;
  Configure();
  transfers.clear();
  reb::NativeRequestBodyReader::reads.clear();
  Check(sink.in_flight_bytes() == 0 && base::ThreadPool::pending.empty(),
        "No request content is left in flight");
  std::cout << "PASS request content: 5,000 bodies, 272 MiB with no session budget, repeats, a "
               "70 MiB body kept whole through the pool's backpressure, a waiting read, refused "
               "and lost reads, the disk reserve, full targets and every retention state\n";
}
