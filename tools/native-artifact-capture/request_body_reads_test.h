// File, blob and stream request body reads, header and expiry edges, and
// RequestBodyPolicy, which runs the request content cases after its own.
// Included by main.cc after request_bodies_test.h, whose cases it calls.
#pragma once

// File, blob and stream bodies: the deferred record, the pool's backpressure,
// the disk reserve, incomplete reads, capture end, a missing hook and refusals.
void ReadRequestBodies(const std::filesystem::path& output) {
  auto& network = reb::NativeNetworkCaptureSink::Get();
  auto& sink = NativeArtifactCaptureSink::Get();
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  auto& reads = reb::NativeRequestBodyReader::reads;
  using Read = reb::NativeRequestBodyReadEnd;
  std::uint64_t next_request = 950;
  const auto configure = [&] {
    Configure();
    sink.SetEmitter(Emit, kSession, kMask, 200);
    network.SetEmitter(Emit, kSession, kMask, 200, true);
    transfers.clear();
    reads.clear();
  };
  const auto upload = [&](network::DataElement part) {
    network::ResourceRequest request;
    request.method = "POST";
    request.url = GURL("https://api.fixture.test/upload");
    request.request_body = std::make_shared<network::ResourceRequestBody>();
    request.request_body->elements_mutable()->push_back(std::move(part));
    return request;
  };
  const auto bodies = [] {
    return std::ranges::count_if(
        events, [](const auto& e) { return e.header.type == NativeProbeType::kRequestBody; });
  };
  const auto start = [&](network::ResourceRequest& request, const bool hook = true) {
    const auto id = next_request++;
    network.RecordRequestStarted(id, 0, 0, 1, kFrame, 11, 12, request);
    if (hook) {
      network.TeeRequestBody(id, request);
    }
    return LastOf(NativeProbeType::kRequestStarted).header.sequence_number;
  };
  const auto record = [](const NativeProbeEvent& event) { return BodyPayload(event); };
  const auto state = [](const reb::RequestBodyPayload& value) {
    return static_cast<reb::RequestBodyState>(value.state);
  };

  // A read waits for the writer whenever the pool's stream share is full, so
  // a body many times the pool is captured whole.
  const auto drain = [&](const std::size_t index) {
    while (reb::NativeRequestBodyReader::Waiting(index)) {
      Check(sink.in_flight_bytes() <= sink.memory_pool().stream_mark() + 64,
            "A waiting read holds at most the stream mark");
      DrainQueued();
    }
  };
  configure();
  auto blob = upload(network::DataElement(network::DataElementDataPipe{}));
  start(blob);
  std::vector<std::uint8_t> large(40U * 1024U * 1024U + 77);
  for (std::size_t index = 0; index < large.size(); ++index) {
    large[index] = static_cast<std::uint8_t>(index * 5U);
  }
  const auto bodies_before_large = bodies();
  reb::NativeRequestBodyReader::Finish(0, large, Read::kComplete, large.size());
  Check(reb::NativeRequestBodyReader::Waiting(0) && bodies() == bodies_before_large,
        "A 40 MiB read waits for the writer, its record after it");
  drain(0);
  const auto large_event = LastOf(NativeProbeType::kRequestBody);
  const auto whole_large = record(large_event);
  const auto& large_copy = *transfers.at(large_event.header.artifact_id);
  Check(state(whole_large) == reb::RequestBodyState::kCaptured &&
            whole_large.body_length == large.size() &&
            whole_large.captured_length == large.size() &&
            whole_large.sha256 == crypto::hash::Sha256(large) &&
            (whole_large.flags & reb::kRequestBodyLengthPartial) == 0 &&
            reb::IsValidRequestBodyPayload(whole_large, true) && large_copy.content == large &&
            large_copy.header.expected_sha256 == whole_large.sha256,
        "A 40 MiB read body is captured whole with its exact length and digest");
  transfers.clear();

  // Lengths on and off the 64 KiB frame boundary read the same way.
  for (const std::size_t length :
       {std::size_t{16} * 1024 * 1024, std::size_t{16} * 1024 * 1024 + 1}) {
    configure();
    auto body = upload(network::DataElement(network::DataElementFile{}));
    start(body);
    reb::NativeRequestBodyReader::Finish(0, std::span(large).first(length), Read::kComplete,
                                         length);
    drain(0);
    const NativeProbeEvent event = LastOf(NativeProbeType::kRequestBody);
    const auto value = record(event);
    Check(state(value) == reb::RequestBodyState::kCaptured && value.body_length == length &&
              value.captured_length == length &&
              value.sha256 == crypto::hash::Sha256(std::span(large).first(length)) &&
              reb::IsValidRequestBodyPayload(value, true) &&
              transfers.at(event.header.artifact_id)->content.size() == length,
          "A body on or off the frame boundary is captured whole, with its digest");
    transfers.clear();
  }

  // Parallel reads share the pool: the second waits for room the first frees,
  // and both are kept whole.
  configure();
  const std::size_t half = 16U * 1024U * 1024U;
  auto stream = upload(network::DataElement(network::DataElementChunkedDataPipe{}));
  start(stream);
  auto second = upload(network::DataElement(network::DataElementFile{}));
  start(second);
  Check(reads.size() == 2, "A second read starts while the first runs");
  reb::NativeRequestBodyReader::Finish(0, std::span(large).first(half), Read::kComplete, half);
  reb::NativeRequestBodyReader::Finish(1, std::span(large).subspan(1, half), Read::kComplete, half);
  Check(!reb::NativeRequestBodyReader::Waiting(0) && reb::NativeRequestBodyReader::Waiting(1),
        "The second read waits for room behind the first");
  const auto first_read = record(LastOf(NativeProbeType::kRequestBody));
  drain(1);
  const auto second_read = record(LastOf(NativeProbeType::kRequestBody));
  Check(state(first_read) == reb::RequestBodyState::kCaptured &&
            state(second_read) == reb::RequestBodyState::kCaptured &&
            first_read.captured_length == half && second_read.captured_length == half &&
            second_read.sha256 == crypto::hash::Sha256(std::span(large).subspan(1, half)),
        "Both parallel reads are captured whole");
  transfers.clear();

  // The disk reserve refusing a stream while it is read is named in the record
  // as its own state, read flag set, never captured.
  configure();
  const std::vector<std::uint8_t> fits(1000, 'f');
  start(second);
  const std::uint64_t reserved_stream = std::ranges::max(transfers | std::views::keys);
  NativeArtifactCaptureSink::TransferCompleted(reserved_stream,
                                               reb::NativeArtifactReceiveStatus::kDiskReserve);
  reb::NativeRequestBodyReader::Finish(0, fits, Read::kComplete, fits.size());
  const auto reserved_event = LastOf(NativeProbeType::kRequestBody);
  const auto reserved = record(reserved_event);
  Check(state(reserved) == reb::RequestBodyState::kNotCapturedDiskReserve &&
            reserved_event.header.artifact_id == 0 && reserved.captured_length == 0 &&
            (reserved.flags & reb::kRequestBodyRead) != 0 &&
            (reserved.flags & reb::kRequestBodyLengthPartial) != 0 &&
            reb::IsValidRequestBodyPayload(reserved, false) &&
            reb::IsValidEvent(std::bit_cast<reb::EventRecord>(reserved_event)) &&
            !transfers.contains(reserved_stream),
        "A read the disk reserve refused is recorded as not_captured_disk_reserve");

  // A read the full pool cannot take waits, however long, and completes once
  // the pool has room; nothing is refused for lack of memory.
  configure();
  auto pooled = upload(network::DataElement(network::DataElementDataPipe{}));
  start(pooled);
  {
    // The open stream's metadata already holds part of the pool.
    auto held = reb::NativeArtifactReservation::Acquire(
        sink.memory_pool(), sink.memory_pool().stream_mark() - sink.in_flight_bytes(),
        reb::NativeArtifactPoolUse::kStream);
    Check(held.is_valid(), "The test holds the rest of the stream share");
    const auto waiting_before = bodies();
    reb::NativeRequestBodyReader::Finish(0, fits, Read::kComplete, fits.size());
    base::SequencedTaskRunner::RunPosted();
    Check(reb::NativeRequestBodyReader::Waiting(0) && bodies() == waiting_before,
          "A read waits while the pool stays full");
  }
  base::SequencedTaskRunner::RunPosted();
  Check(state(record(LastOf(NativeProbeType::kRequestBody))) == reb::RequestBodyState::kCaptured &&
            !reb::NativeRequestBodyReader::Waiting(0),
        "The waiting read completes once the pool has room");
  transfers.clear();

  // A part that changed or failed is incomplete; nothing is published.
  configure();
  auto file = upload(network::DataElement(network::DataElementFile{}));
  start(file);
  reb::NativeRequestBodyReader::Finish(0, fits, Read::kIncomplete, fits.size());
  const auto incomplete = record(LastOf(NativeProbeType::kRequestBody));
  Check(state(incomplete) == reb::RequestBodyState::kNotCapturedReadIncomplete &&
            incomplete.body_length == fits.size() && transfers.empty(),
        "An incomplete read is named, with what it read, and its stream is aborted");

  // An empty file is an empty body with the digest of nothing.
  start(file);
  reb::NativeRequestBodyReader::Finish(1, {}, Read::kComplete, 0);
  const auto empty = record(LastOf(NativeProbeType::kRequestBody));
  Check(state(empty) == reb::RequestBodyState::kEmpty &&
            empty.sha256 == crypto::hash::Sha256(std::span<const std::uint8_t>()) &&
            transfers.empty(),
        "An empty read is an empty body, not an artifact");

  // Capture end records a read that is still running; its result is dropped.
  start(file);
  const auto before_end = bodies();
  Configure();
  Check(bodies() == before_end + 1 && state(record(LastOf(NativeProbeType::kRequestBody))) ==
                                          reb::RequestBodyState::kNotCapturedReadIncomplete,
        "Capture end records an unfinished read as incomplete");
  const auto after_end = events.size();
  reb::NativeRequestBodyReader::Finish(2, fits, Read::kComplete, fits.size());
  Check(events.size() == after_end && transfers.empty(),
        "A read finishing after capture end emits nothing and publishes nothing");

  // Without the hook the body is recorded unread, never lost.
  configure();
  start(file, false);
  const auto unread_before = bodies();
  start(file, false);
  Check(bodies() == unread_before + 1 &&
            state(record(LastOf(NativeProbeType::kRequestBody))) ==
                reb::RequestBodyState::kNotCapturedBodyKind &&
            reads.empty(),
        "A body never handed to the reader is recorded as described, not read");
  Configure();

  // Refusals before any read keep the record immediate.
  configure();
  reb::NativeRequestBodyReader::refuse = true;
  start(file);
  reb::NativeRequestBodyReader::refuse = false;
  Check(state(record(LastOf(NativeProbeType::kRequestBody))) ==
                reb::RequestBodyState::kNotCapturedTransferRefused &&
            transfers.empty(),
        "A reader that cannot start is named");
  NativeArtifactSocketClient::Get().connected = false;
  start(file);
  NativeArtifactSocketClient::Get().connected = true;
  Check(state(record(LastOf(NativeProbeType::kRequestBody))) ==
            reb::RequestBodyState::kNotCapturedArtifactUnavailable,
        "Without the artifact channel the record says so at once");
  auto unknown = upload(network::DataElement());
  start(unknown);
  Check(state(record(LastOf(NativeProbeType::kRequestBody))) ==
                reb::RequestBodyState::kNotCapturedBodyKind &&
            reads.empty(),
        "A part the browser cannot identify is described, not read");

  // The writer reports a stream it lost once, whenever it notices, and later
  // frames for it are dropped without a report. That report must reach the record.
  const auto newest_stream = [&] { return std::ranges::max(transfers | std::views::keys); };
  const auto failures = [] {
    return std::ranges::count_if(events, [](const auto& e) {
      return e.header.type == NativeProbeType::kArtifactCaptureFailed;
    });
  };
  start(file);
  const std::uint64_t lost_stream = newest_stream();
  const auto failures_before_loss = failures();
  const auto bodies_before_loss = bodies();
  NativeArtifactCaptureSink::TransferCompleted(lost_stream,
                                               reb::NativeArtifactReceiveStatus::kIoError);
  Check(bodies() == bodies_before_loss && failures() == failures_before_loss,
        "A stream lost during its read waits for the read to end");
  reb::NativeRequestBodyReader::Finish(reads.size() - 1, fits, Read::kComplete, fits.size());
  const auto lost_event = LastOf(NativeProbeType::kRequestBody);
  const auto lost_record = record(lost_event);
  Check(state(lost_record) == reb::RequestBodyState::kNotCapturedTransferRefused &&
            lost_event.header.artifact_id == 0 && lost_record.captured_length == 0 &&
            (lost_record.flags & reb::kRequestBodyDigestPresent) == 0 &&
            reb::IsValidRequestBodyPayload(lost_record, false) &&
            !transfers.contains(lost_stream) && failures() == failures_before_loss,
        "A stream lost during its read is recorded refused, never captured");
  const auto events_after_lost = events.size();
  NativeArtifactCaptureSink::TransferCompleted(lost_stream,
                                               reb::NativeArtifactReceiveStatus::kIoError);
  Check(events.size() == events_after_lost, "The settled read leaves no pending entry behind");
  transfers.clear();

  // Lost after the record went out: that record already names the artifact, so
  // a failure parented to it is what corrects it.
  start(file);
  const std::uint64_t ended_stream = newest_stream();
  reb::NativeRequestBodyReader::Finish(reads.size() - 1, fits, Read::kComplete, fits.size());
  const auto ended = LastOf(NativeProbeType::kRequestBody);
  Check(ended.header.artifact_id == ended_stream &&
            state(record(ended)) == reb::RequestBodyState::kCaptured,
        "A read whose stream is still open records its artifact");
  const auto failures_after_end = failures();
  NativeArtifactCaptureSink::TransferCompleted(ended_stream,
                                               reb::NativeArtifactReceiveStatus::kIoError);
  Check(failures() == failures_after_end + 1 &&
            events.back().header.type == NativeProbeType::kArtifactCaptureFailed &&
            events.back().header.parent_event_id == ended.header.sequence_number &&
            events.back().header.artifact_id == ended_stream,
        "A stream lost after its read ended is a failure joined to the record");
  const auto events_after_failure = events.size();
  NativeArtifactCaptureSink::TransferCompleted(ended_stream,
                                               reb::NativeArtifactReceiveStatus::kAccepted);
  Check(events.size() == events_after_failure, "A loss is reported for its stream once");
  transfers.clear();

  // A file part its renderer may not read is never opened, and the record says
  // the read did not complete.
  configure();
  reb::NativeRequestBodyReader::refuse_files = true;
  const auto reads_before_refusal = reads.size();
  start(file);
  reb::NativeRequestBodyReader::refuse_files = false;
  const auto refused_file = LastOf(NativeProbeType::kRequestBody);
  const auto refused_file_record = record(refused_file);
  Check(state(refused_file_record) == reb::RequestBodyState::kNotCapturedReadIncomplete &&
            refused_file.header.artifact_id == 0 && reads.size() == reads_before_refusal &&
            transfers.empty() && (refused_file_record.flags & reb::kRequestBodyRead) != 0 &&
            (refused_file_record.flags & reb::kRequestBodyLengthPartial) != 0 &&
            reb::IsValidRequestBodyPayload(refused_file_record, false),
        "A file part the renderer may not read is not read and the record says so");

  // A stream element beside others is described, not read: only a lone one is teed.
  network::ResourceRequest mixed_stream =
      upload(network::DataElement(network::DataElementChunkedDataPipe{}));
  mixed_stream.request_body->elements_mutable()->push_back(
      network::DataElement(network::DataElementFile{}));
  const auto reads_before_mixed = reads.size();
  start(mixed_stream);
  Check(state(record(LastOf(NativeProbeType::kRequestBody))) ==
                reb::RequestBodyState::kNotCapturedBodyKind &&
            reads.size() == reads_before_mixed,
        "A chunked element beside another element is not read");

  // A receiver without --allow-sensitive refuses the stream after its record.
  configure();
  start(file);
  reb::NativeRequestBodyReader::Finish(reads.size() - 1, fits, Read::kComplete, fits.size());
  const auto refused_record = LastOf(NativeProbeType::kRequestBody);
  reb::ArtifactReceiver refusing(output / "refusing-read-body-receiver", {});
  Receive(refusing, refused_record.header.artifact_id, true,
          reb::ArtifactReceiveStatus::kSensitiveCaptureDisabled);
  Check(events.back().header.type == NativeProbeType::kArtifactCaptureFailed &&
            events.back().header.parent_event_id == refused_record.header.sequence_number,
        "The receiver's refusal of a read body joins its record");
  Configure();
  transfers.clear();
  reads.clear();
  Check(sink.in_flight_bytes() == 0, "No read leaves a pool share behind");
  std::cout << "PASS read request bodies: a 40 MiB body whole through the pool, frame "
               "boundaries, parallel reads sharing the pool, a waiting read, the disk reserve, "
               "incomplete and empty reads, capture end, missing hook, refusals and receiver "
               "refusal joined to the deferred record\n";
}

// Shared header blocks, the request tracking limit and pre-expiry flushing of
// bodies still being read, through the real network and artifact sinks.
void HeaderAndExpiryEdges() {
  record_corpus = false;
  auto& network = reb::NativeNetworkCaptureSink::Get();
  auto& sink = NativeArtifactCaptureSink::Get();
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  auto& reads = reb::NativeRequestBodyReader::reads;
  const auto configure = [&] {
    Configure();
    sink.SetEmitter(Emit, kSession, kMask, 200);
    network.SetEmitter(Emit, kSession, kMask, 200, true);
    transfers.clear();
    reads.clear();
  };
  std::uint64_t next_request = 5000;
  const auto headers = [&] {
    network::ResourceRequest request;
    request.url = GURL("https://api.fixture.test/shared");
    request.headers.SetHeader("Accept", "application/json");
    network.RecordRequestStarted(next_request++, 0, 0, 1, kFrame, 11, 12, request);
    const NativeProbeEvent record = LastOf(NativeProbeType::kRequestHeaders);
    reb::HeaderBlockPayload payload;
    Check(reb::DecodeHeaderBlockPayload(record.inline_payload, payload), "Decodes a header record");
    return std::make_pair(record, payload);
  };
  const auto state_of = [](const reb::HeaderBlockPayload& payload) {
    return static_cast<reb::HeaderState>(payload.state);
  };

  // Only an accepted block is shared. An identical block recorded while the
  // first is in flight carries its own artifact, so the first one's failure
  // cannot leave it naming an artifact that does not exist.
  configure();
  const auto [first, first_payload] = headers();
  Check(state_of(first_payload) == reb::HeaderState::kCaptured, "The first block is retained");
  const auto [in_flight, in_flight_payload] = headers();
  Check(state_of(in_flight_payload) == reb::HeaderState::kCaptured &&
            in_flight.header.artifact_id != first.header.artifact_id &&
            transfers.contains(in_flight.header.artifact_id),
        "An identical block in flight gets its own artifact, not a share of an unconfirmed one");
  NativeArtifactCaptureSink::TransferCompleted(first.header.artifact_id,
                                               reb::NativeArtifactReceiveStatus::kIoError);
  Check(events.back().header.type == NativeProbeType::kArtifactCaptureFailed &&
            events.back().header.artifact_id == first.header.artifact_id &&
            events.back().header.parent_event_id == first.header.sequence_number,
        "The failed block reports its failure against its own record");
  const auto [retry, retry_payload] = headers();
  Check(state_of(retry_payload) == reb::HeaderState::kCaptured &&
            retry.header.artifact_id != first.header.artifact_id,
        "A block after a failed transfer gets its own attempt, not the dead artifact");
  NativeArtifactCaptureSink::TransferCompleted(in_flight.header.artifact_id,
                                               reb::NativeArtifactReceiveStatus::kAccepted);
  Check(events.back().header.type == NativeProbeType::kArtifactCaptured &&
            events.back().header.artifact_id == in_flight.header.artifact_id &&
            events.back().header.parent_event_id == in_flight.header.sequence_number,
        "The block that was in flight when the first failed still ends captured");
  const auto [accepted, accepted_payload] = headers();
  Check(state_of(accepted_payload) == reb::HeaderState::kCapturedShared &&
            accepted.header.artifact_id == in_flight.header.artifact_id,
        "A later identical block shares only the artifact the receiver accepted");
  NativeArtifactCaptureSink::TransferCompleted(retry.header.artifact_id,
                                               reb::NativeArtifactReceiveStatus::kAccepted);
  const auto [kept, kept_payload] = headers();
  Check(state_of(kept_payload) == reb::HeaderState::kCapturedShared &&
            kept.header.artifact_id == in_flight.header.artifact_id,
        "A second accepted copy leaves the first accepted artifact shared");

  // Past the tracking limit a request can get no network block, and every
  // later header record counts that.
  configure();
  for (std::size_t index = 0; index < reb::kNativeHeaderTrackedRequests; ++index) {
    Check(headers().second.unattributed_blocks == 0, "Tracked requests lose nothing");
  }
  Check(headers().second.unattributed_blocks == 1 && headers().second.unattributed_blocks == 2,
        "Each request past 4,096 tracked is counted on its own header record");

  // Shortly before expiry a read in progress and a body never handed over are
  // recorded while the session can still record them.
  auto& runner = *base::SequencedTaskRunner::GetCurrentDefault();
  runner.tasks.clear();
  configure();
  Check(!runner.tasks.empty(), "Configuration schedules the pre-expiry flush");
  const auto upload = [&] {
    network::ResourceRequest request;
    request.method = "POST";
    request.url = GURL("https://api.fixture.test/upload");
    request.request_body = std::make_shared<network::ResourceRequestBody>();
    request.request_body->elements_mutable()->push_back(
        network::DataElement(network::DataElementFile{}));
    return request;
  };
  auto reading = upload();
  const auto read_id = next_request++;
  network.RecordRequestStarted(read_id, 0, 0, 1, kFrame, 11, 12, reading);
  network.TeeRequestBody(read_id, reading);
  auto never_handed = upload();
  network.RecordRequestStarted(next_request++, 0, 0, 1, kFrame, 11, 12, never_handed);
  const auto count_bodies = [] {
    return std::ranges::count_if(
        events, [](const auto& e) { return e.header.type == NativeProbeType::kRequestBody; });
  };
  const auto before_flush = count_bodies();
  runner.tasks.back().second();
  Check(count_bodies() == before_flush + 2, "Both deferred bodies are recorded before expiry");
  std::vector<NativeProbeEvent> flushed;
  std::ranges::copy_if(events, std::back_inserter(flushed), [](const auto& e) {
    return e.header.type == NativeProbeType::kRequestBody;
  });
  const auto incomplete = BodyPayload(flushed[flushed.size() - 2]);
  const auto unread = BodyPayload(flushed.back());
  Check(static_cast<reb::RequestBodyState>(incomplete.state) ==
                reb::RequestBodyState::kNotCapturedBodyKind ||
            static_cast<reb::RequestBodyState>(unread.state) ==
                reb::RequestBodyState::kNotCapturedBodyKind,
        "The body never handed over is named as unread");
  Check(static_cast<reb::RequestBodyState>(incomplete.state) ==
                reb::RequestBodyState::kNotCapturedReadIncomplete ||
            static_cast<reb::RequestBodyState>(unread.state) ==
                reb::RequestBodyState::kNotCapturedReadIncomplete,
        "The read in progress is named as incomplete");
  const auto after_flush = events.size();
  reb::NativeRequestBodyReader::Finish(reads.size() - 1, std::vector<std::uint8_t>(1000, 'f'),
                                       reb::NativeRequestBodyReadEnd::kComplete, 1000);
  Check(events.size() == after_flush && transfers.empty(),
        "A read finishing after the flush emits nothing and publishes nothing");
  // A body starting after the flush is named at once: a read could end past
  // expiry, with no record left to follow it.
  const auto reads_after_flush = reads.size();
  auto too_late = upload();
  const auto too_late_id = next_request++;
  network.RecordRequestStarted(too_late_id, 0, 0, 1, kFrame, 11, 12, too_late);
  const auto too_late_body = BodyPayload(LastOf(NativeProbeType::kRequestBody));
  network.TeeRequestBody(too_late_id, too_late);
  Check(static_cast<reb::RequestBodyState>(too_late_body.state) ==
                reb::RequestBodyState::kNotCapturedReadIncomplete &&
            (too_late_body.flags & reb::kRequestBodyRead) != 0 &&
            reads.size() == reads_after_flush && transfers.empty(),
        "A body starting after the pre-expiry flush is recorded unread, and no read starts");
  // The flush closes only its own configuration.
  configure();
  auto next_session = upload();
  const auto next_session_id = next_request++;
  network.RecordRequestStarted(next_session_id, 0, 0, 1, kFrame, 11, 12, next_session);
  network.TeeRequestBody(next_session_id, next_session);
  Check(reads.size() == 1, "A new configuration reads deferred bodies again");
  Configure();
  transfers.clear();
  reads.clear();
  std::cout << "PASS header and expiry edges: a failed block is not shared, requests past the "
               "tracking limit are counted, deferred bodies are recorded before expiry\n";
}

void RequestBodyPolicy(const std::filesystem::path& output) {
  record_corpus = false;
  Configure();
  auto& network = reb::NativeNetworkCaptureSink::Get();
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  network::ResourceRequest request;
  request.method = "POST";
  request.url = GURL("https://api.hcaptcha.test/checkcaptcha/site/key");
  request.headers.SetHeader("Content-Type", "application/x-www-form-urlencoded");
  request.request_body = BodyOf("answers=1");
  // Metadata-only configuration: no target record and no bytes leave the browser.
  const auto before = events.size();
  network.RecordRequestStarted(501, 0, 0, 1, kFrame, 11, 12, request);
  Check(events.size() == before + 1, "The body's record waits for its digest");
  Check(base::ThreadPool::RunPending() == 1 && transfers.empty() && events.size() == before + 2 &&
            BodyPayload(events.back()).state ==
                static_cast<std::uint8_t>(reb::RequestBodyState::kMetadataOnly) &&
            BodyPayload(events.back()).sha256 == crypto::hash::Sha256(std::string("answers=1")) &&
            (BodyPayload(events.back()).flags & reb::kRequestBodyRead) != 0,
        "Metadata-only session records digest, length and type but no body or target");
  // A password form post keeps neither bytes nor a digest here.
  network::ResourceRequest login = request;
  login.request_body = BodyOf("password=secret");
  login.request_body->set_contains_sensitive_info(true);
  network.RecordRequestStarted(504, 0, 0, 1, kFrame, 11, 12, login);
  const auto login_record = BodyPayload(LastOf(NativeProbeType::kRequestBody));
  Check(base::ThreadPool::pending.empty() && transfers.empty() &&
            login_record.state ==
                static_cast<std::uint8_t>(reb::RequestBodyState::kNotCapturedCredentialForm) &&
            login_record.sha256 == decltype(login_record.sha256){} &&
            (login_record.flags & reb::kRequestBodyCredentialForm) != 0,
        "A Metadata only session's password form post has no digest");
  // A receiver without --allow-sensitive refuses the bytes; the refusal is an event.
  network.SetEmitter(Emit, kSession, kMask, 200, true);
  network.RecordRequestStarted(502, 0, 0, 1, kFrame, 11, 12, request);
  base::ThreadPool::RunPending();
  const auto& record = LastOf(NativeProbeType::kRequestBody);
  const auto body_sequence = record.header.sequence_number;
  reb::ArtifactReceiver refusing(output / "refusing-request-body-receiver", {});
  Receive(refusing, record.header.artifact_id, true,
          reb::ArtifactReceiveStatus::kSensitiveCaptureDisabled);
  Check(events.back().header.type == NativeProbeType::kArtifactCaptureFailed &&
            Payload(events.back()) == "sensitive_capture_disabled" &&
            events.back().header.parent_event_id == body_sequence &&
            events.back().header.request_id == 502,
        "Receiver refusal of request content is explicit and joined to the body record");
  const auto header_sequence = LastOf(NativeProbeType::kRequestHeaders).header.sequence_number;
  Receive(refusing, LastOf(NativeProbeType::kRequestHeaders).header.artifact_id, true,
          reb::ArtifactReceiveStatus::kSensitiveCaptureDisabled);
  Check(events.back().header.type == NativeProbeType::kArtifactCaptureFailed &&
            events.back().header.parent_event_id == header_sequence,
        "Receiver refusal of a header block is joined to its header record");
  // Artifact category off: the body record says the channel was unavailable.
  Configure(kSession, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kNetwork));
  network.SetEmitter(Emit, kSession,
                     reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kNetwork), 200, true);
  network.RecordRequestStarted(503, 0, 0, 1, kFrame, 11, 12, request);
  Check(transfers.empty() &&
            BodyPayload(LastOf(NativeProbeType::kRequestBody)).state ==
                static_cast<std::uint8_t>(reb::RequestBodyState::kNotCapturedArtifactUnavailable),
        "Content session without the artifact category names the missing channel");
  Configure();
  std::cout << "PASS request body policy: metadata-only, receiver sensitive refusal and missing "
               "artifact channel are explicit\n";
  RequestContentLimits(output);
  ReadRequestBodies(output);
  HeaderAndExpiryEdges();
}
