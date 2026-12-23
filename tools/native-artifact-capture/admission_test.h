// Artifact sink admission: the in-flight pool's byte bound and the disabled,
// category, disconnected, metadata and refusal paths. Included by main.cc
// inside its anonymous namespace, after the shared helpers it uses.
#pragma once

// Delivers what a stream has queued so far, as the writer would while the
// body is still open, so those frames return their pool share.
void Drain(reb::ArtifactReceiver& receiver, const std::uint64_t id) {
  auto& stream = *NativeArtifactSocketClient::Get().transfers.at(id);
  for (; stream.delivered < stream.frames.size(); ++stream.delivered) {
    Check(ReceiveFrame(receiver, Wire(*stream.frames[stream.delivered])).status ==
              reb::ArtifactReceiveStatus::kAccepted,
          "A drained stream frame is accepted");
    stream.frames[stream.delivered]->reservation.Reset();
  }
}

// The pool bounds bytes in flight, never bodies: a stream holds at most the
// frames the writer has not sent, and waits for room past the stream mark.
void InFlightPool(NativeArtifactCaptureSink& sink,
                  NativeArtifactSocketClient& client,
                  const std::filesystem::path& output) {
  constexpr std::size_t kMiB = 1024U * 1024U;
  constexpr std::size_t kChunk = reb::kNativeArtifactStreamChunkBytes;
  const Request request{301, 0, 9};
  reb::ArtifactReceiver receiver(output / "in-flight-receiver", {});
  std::vector<int> parallel;
  for (int index = 0; index < 40; ++index) {
    parallel.push_back(Begin(request));
  }
  // Until the writer sends its open header a stream holds only its URL and type.
  const std::size_t metadata = sink.in_flight_bytes();
  Check(NativeArtifactBodyTee::pending.size() == 40 && metadata <= 40 * 256,
        "40 parallel responses are open and hold only their metadata before their bytes");
  for (const int pipe : parallel) {
    NativeArtifactBodyTee::Deliver(pipe, std::span(source).first(100));
  }
  Check(sink.in_flight_bytes() == metadata + 40 * 100, "Each holds exactly the bytes it has");
  std::vector<std::uint64_t> parallel_ids;
  for (const int pipe : parallel) {
    parallel_ids.push_back(Finish(pipe, true, std::span(source).subspan(100)));
  }
  Check(std::ranges::none_of(parallel_ids, [](std::uint64_t id) { return id == 0; }) &&
            sink.in_flight_bytes() == metadata + 40 * source.size(),
        "All 40 are streamed, each frame holding exactly its bytes until written");
  for (const auto id : parallel_ids) {
    Receive(receiver, id);
    CheckCapture(id, request.response, request.id);
  }
  Check(sink.in_flight_bytes() == 0, "Written frames return their share");

  // A 3 MiB body streams through one chunk at a time once the writer drains.
  std::vector<std::uint8_t> grown(3 * kMiB + 17);
  for (std::size_t index = 0; index < grown.size(); ++index) {
    grown[index] = static_cast<std::uint8_t>(index * 31U);
  }
  const int growing = Begin(request);
  const auto growing_id = client.transfers.rbegin()->first;
  Drain(receiver, growing_id);
  std::size_t peak = 0;
  for (std::size_t offset = 0; offset < grown.size(); offset += kChunk) {
    NativeArtifactBodyTee::Deliver(
        growing, std::span(grown).subspan(offset, std::min(kChunk, grown.size() - offset)));
    peak = std::max(peak, sink.in_flight_bytes());
    Drain(receiver, growing_id);
  }
  Check(peak <= kChunk && sink.in_flight_bytes() < kChunk,
        "An open body never holds more than one chunk once its frames are written");
  const auto grown_id = Finish(growing, true, {});
  Check(grown_id == growing_id && client.transfers.at(grown_id)->content == grown,
        "The streamed body keeps exactly its bytes");
  Receive(receiver, grown_id);
  CheckCapture(grown_id, request.response, request.id);

  // A full pool makes the tee wait, holding the source pipe, and the body
  // continues once the writer frees room: nothing is refused for memory.
  const auto open = [&](const int pipe) { return NativeArtifactBodyTee::pending.contains(pipe); };
  {
    auto held = reb::NativeArtifactReservation::Acquire(
        sink.memory_pool(), sink.memory_pool().stream_mark(), reb::NativeArtifactPoolUse::kStream);
    Check(held.is_valid(), "The test holds the stream share");
    const int starved = Begin(request);
    const std::vector<std::uint8_t> quarter(256 * 1024, 'q');
    Check(Finish(starved, true, quarter) == 0, "A body the full pool cannot take does not end");
    base::SequencedTaskRunner::RunPosted();
    Check(NativeArtifactBodyTee::Waiting(starved) == quarter.size(),
          "A body the full pool cannot take waits in its source pipe");
    held.Reset();
    base::SequencedTaskRunner::RunPosted();
    Check(!open(starved), "The waiting body completes once the pool has room");
    const auto starved_id = client.transfers.rbegin()->first;
    Check(client.transfers.at(starved_id)->ended &&
              client.transfers.at(starved_id)->content == quarter,
          "The waiting body is kept whole");
  }
  client.transfers.clear();
  Check(sink.in_flight_bytes() == 0, "Written streams return their share");

  // A declared length reserves nothing and bounds nothing.
  network::mojom::URLResponseHead head;
  head.content_length = std::int64_t{8} * 1024 * 1024 * 1024;
  const int declared = Begin(request, true, {}, head);
  Check(sink.in_flight_bytes() <= 256 && Finish(declared, true, std::span(source)) != 0,
        "A declared 8 GiB body holds only its metadata until its bytes arrive");
  client.transfers.clear();

  // A body larger than the whole pool is kept whole: the tee feeds what the
  // stream mark allows and waits for the writer between refills.
  std::vector<std::uint8_t> huge(48 * kMiB + 3);
  for (std::size_t index = 0; index < huge.size(); ++index) {
    huge[index] = static_cast<std::uint8_t>(index * 13U);
  }
  const int big = Begin(request);
  const auto big_id = client.transfers.rbegin()->first;
  Check(Finish(big, true, huge) == 0 && open(big) &&
            sink.in_flight_bytes() <= sink.memory_pool().stream_mark(),
        "A 48 MiB body waits at the stream mark");
  std::size_t refills = 0;
  while (open(big)) {
    DrainQueued();
    Check(sink.in_flight_bytes() <= sink.memory_pool().stream_mark(),
          "Every refill stays within the stream mark");
    ++refills;
  }
  Check(refills >= 2 && client.transfers.at(big_id)->ended &&
            client.transfers.at(big_id)->content == huge &&
            client.transfers.at(big_id)->header.content_size == huge.size(),
        "A 48 MiB response body is kept whole after waiting for the writer");
  Receive(receiver, big_id);
  CheckCapture(big_id, request.response, request.id);
  client.transfers.clear();

  // Content a renderer handed over whole and larger than one frame is pumped
  // from its buffer, waiting for the writer the same way.
  std::vector<std::uint8_t> script(20 * kMiB + 11);
  for (std::size_t index = 0; index < script.size(); ++index) {
    script[index] = static_cast<std::uint8_t>('a' + index % 26U);
  }
  std::uint64_t script_id = 0;
  {
    auto held = reb::NativeArtifactReservation::Acquire(sink.memory_pool(),
                                                        sink.memory_pool().stream_mark() - kMiB,
                                                        reb::NativeArtifactPoolUse::kStream);
    script_id = sink.CaptureGeneratedArtifact(
        reb::NativeArtifactKind::kJavaScript, reb::NativeArtifactCaptureOrigin::kDynamicJavaScript,
        9, 1, kFrame, "fixture://large-script", mojo_base::BigBuffer(script));
    Check(script_id != 0 && !client.transfers.at(script_id)->ended &&
              client.transfers.at(script_id)->content.size() < script.size(),
          "A 20 MiB generated script waits behind a full pool");
  }
  while (!client.transfers.at(script_id)->ended) {
    DrainQueued();
  }
  Check(client.transfers.at(script_id)->content == script &&
            client.transfers.at(script_id)->header.expected_sha256 ==
                crypto::hash::Sha256(std::span<const std::uint8_t>(script)),
        "The generated script is kept whole with its digest");
  Receive(receiver, script_id);
  Check(events.back().header.type == NativeProbeType::kArtifactCaptured &&
            events.back().header.artifact_id == script_id,
        "The pumped script is captured");
  client.transfers.clear();

  // A new configuration ends an open stream with what arrived of it.
  const int stale = Begin(request);
  NativeArtifactBodyTee::Deliver(stale, source);
  Configure();
  const auto kept = client.transfers.extract(client.transfers.begin());
  Check(client.transfers.empty() && kept.mapped()->ended && kept.mapped()->content == source &&
            kept.mapped()->completion == reb::NativeArtifactBodyCompletion::kUnobserved,
        "A stream that is open at a reconfiguration is kept as far as it came");
  Check(Finish(stale) == 0 && client.transfers.empty(), "What it still gets is not recorded");
  kept.mapped()->frames.clear();
  Check(sink.in_flight_bytes() == 0, "No share is left");
  std::cout << "PASS in-flight pool: 40 parallel streams, one chunk held per open body once "
               "written, a waiting body, declared lengths bound nothing, a 48 MiB body and a "
               "20 MiB generated script kept whole through backpressure, an open stream kept at a "
               "reconfiguration\n";
}

// The browser keeps as many runtime snapshots and allocating scripts as pages
// send, far past the counts earlier builds refused at, and forgets the scripts
// with the configuration.
void RuntimeSnapshotsWithoutCountLimit(NativeArtifactCaptureSink& sink,
                                       NativeArtifactSocketClient& client) {
  constexpr std::size_t kScripts = 2000;
  Configure(kSession + 1);
  client.transfers.clear();
  const std::vector<std::uint8_t> buffer(32, 1);
  const auto capture = [&](const std::uint64_t session, const std::size_t script,
                           const bool with_source) {
    sink.CaptureRuntimeTypedArray(
        1, session, script, false, 0, 71, kFrame, "https://fixture.test/stack.js",
        with_source ? mojo_base::BigBuffer(source) : mojo_base::BigBuffer({}), {},
        mojo_base::BigBuffer(buffer), {});
  };
  const auto refused = [&](const std::uint64_t session) {
    return std::ranges::count_if(events, [&](const NativeProbeEvent& event) {
      return event.header.session_id == session &&
             event.header.type == NativeProbeType::kArtifactCaptureFailed;
    });
  };
  for (std::size_t script = 1; script <= kScripts; ++script) {
    capture(kSession + 1, script, true);
  }
  // Each snapshot goes with the source of the script that made it.
  Check(client.transfers.size() == 2 * kScripts && refused(kSession + 1) == 0,
        "Two thousand scripts and snapshots are all sent");
  // A known script needs no source again.
  capture(kSession + 1, 1, false);
  Check(client.transfers.size() == 2 * kScripts + 1 && refused(kSession + 1) == 0,
        "A known script keeps its stored source");
  client.transfers.clear();
  Configure(kSession + 2);
  capture(kSession + 2, 1, false);
  Check(client.transfers.empty() && refused(kSession + 2) == 1 &&
            Payload(events.back()) == "allocating_script_unavailable",
        "A new configuration remembers no allocating script");
  client.transfers.clear();
  Configure();
}

// One task of a page can hand over more small buffers than the pool holds. Each
// waits, charged to its renderer's credit, and none is refused for memory.
void SmallArtifactBurstWaits(NativeArtifactCaptureSink& sink, NativeArtifactSocketClient& client) {
  constexpr std::size_t kBuffers = 2000;
  constexpr std::size_t kBufferBytes = 60U * 1024U;
  auto& pool = sink.memory_pool();
  std::size_t held_by_credit = 0;
  const auto content = [](const std::size_t index) {
    std::vector<std::uint8_t> bytes(kBufferBytes, static_cast<std::uint8_t>(index * 7U));
    bytes[0] = static_cast<std::uint8_t>(index);
    bytes[1] = static_cast<std::uint8_t>(index >> 8U);
    return bytes;
  };
  const auto capture = [&](const std::size_t index) {
    ++held_by_credit;
    return sink.CaptureGeneratedArtifact(
        reb::NativeArtifactKind::kJavaScript, reb::NativeArtifactCaptureOrigin::kDynamicJavaScript,
        9, 71, kFrame, "fixture://burst", mojo_base::BigBuffer(content(index)), 0, {},
        base::ScopedClosureRunner([&held_by_credit] { --held_by_credit; }));
  };
  const auto failures = [&](const std::string_view reason) {
    return std::ranges::count_if(events, [&](const NativeProbeEvent& event) {
      return event.header.type == NativeProbeType::kArtifactCaptureFailed &&
             (reason.empty() || Payload(event) == reason);
    });
  };
  Configure();
  client.transfers.clear();
  events.clear();
  std::vector<std::uint64_t> ids;
  for (std::size_t index = 0; index < kBuffers; ++index) {
    ids.push_back(capture(index));
  }
  const std::size_t sent = client.transfers.size();
  Check(std::ranges::is_sorted(ids) && ids.front() != 0 && failures({}) == 0,
        "A burst far larger than the pool is admitted whole");
  Check(sent > 300 && sent < kBuffers && held_by_credit == kBuffers - sent &&
            sink.in_flight_bytes() <= pool.stream_mark(),
        "What the pool cannot take waits with its credit, and the headroom stays free");
  // Content that no credit bounds still has that headroom, ahead of the queue.
  const auto header_block = sink.CaptureGeneratedArtifact(
      reb::NativeArtifactKind::kJavaScript, reb::NativeArtifactCaptureOrigin::kDynamicJavaScript, 9,
      71, kFrame, "fixture://no-credit", mojo_base::BigBuffer(content(1)));
  Check(header_block != 0 && client.transfers.contains(header_block),
        "Content without a credit does not wait behind the burst");
  std::size_t refills = 0;
  while (client.transfers.size() <= kBuffers && refills < 100) {
    DrainQueued();
    Check(sink.in_flight_bytes() <= pool.stream_mark(),
          "Every refill stays within the stream mark");
    ++refills;
  }
  Check(client.transfers.size() == kBuffers + 1 && held_by_credit == 0 && failures({}) == 0,
        "The writer's progress sends every waiting artifact and returns its credit");
  for (std::size_t index = 0; index < kBuffers; ++index) {
    Check(client.transfers.at(ids[index])->content == content(index),
          "A waiting artifact keeps its bytes");
  }

  // The session can end first: each one that waits is named then, as one the
  // receiver has not answered, and its credit returns.
  client.transfers.clear();
  for (std::size_t index = 0; index < kBuffers; ++index) {
    static_cast<void>(capture(index));
  }
  Check(held_by_credit > 0, "The second burst waits too");
  events.clear();
  // The first burst was never acknowledged either.
  Configure();
  Check(held_by_credit == 0 && failures("capture_ended_before_acknowledgment") ==
                                   static_cast<std::ptrdiff_t>(2 * kBuffers + 1),
        "A waiting artifact is named when its session ends");
  client.transfers.clear();
  base::SequencedTaskRunner::RunPosted();
  Check(client.transfers.empty() && sink.in_flight_bytes() == 0,
        "Nothing of an ended session is sent later");

  // A writer that goes away while they wait: each is named, none is silent.
  for (std::size_t index = 0; index < kBuffers; ++index) {
    static_cast<void>(capture(index));
  }
  const auto waiting = static_cast<std::ptrdiff_t>(held_by_credit);
  events.clear();
  client.connected = false;
  DrainQueued();
  client.connected = true;
  Check(waiting > 0 && held_by_credit == 0 && failures("transfer_disconnected") == waiting,
        "Every artifact that waited for a lost writer is named");
  client.transfers.clear();
  Configure();
  events.clear();
  std::cout << "PASS small artifact burst: " << kBuffers << " buffers of 60 KiB in one task, "
            << sent << " sent at once, the rest after " << refills << " refills, none refused\n";
}

void Admission(const std::filesystem::path& output) {
  Configure();
  const Request request{301, 0, 9};
  auto& sink = NativeArtifactCaptureSink::Get();
  auto& client = NativeArtifactSocketClient::Get();
  const auto no_admission = [&](const std::string& reason, const auto& action) {
    const auto queued = client.transfers.size();
    const auto pending = NativeArtifactBodyTee::pending.size();
    action();
    Check(client.transfers.size() == queued && NativeArtifactBodyTee::pending.size() == pending,
          reason);
  };
  sink.SetEmitter(nullptr, 0, 0, 0);
  auto reads = base::test_clock_reads;
  no_admission("Disabled path cannot allocate a tee", [&] { Begin(request); });
  Check(base::test_clock_reads == reads, "Disabled artifact path avoids reading the clock");
  Configure(kSession, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kNetwork));
  no_admission("Category gate", [&] { Begin(request); });
  Configure();
  client.connected = false;
  no_admission("Disconnected gate", [&] { Begin(request); });
  client.connected = true;
  no_admission("Invalid body gate", [&] {
    Check(!sink.MaybeCaptureResponse(301, kFrame, 9, {}, {}, {}).is_valid(),
          "Invalid handle unchanged");
  });
  network::ResourceRequest unknown;
  unknown.resource_type = 1;
  network::mojom::URLResponseHead head;
  head.mime_type = "image/png";
  no_admission("Unclassified response gate", [&] { Begin(request, true, unknown, head); });
  head.mime_type = "text/javascript";
  unknown.url = GURL(std::string(reb::kNativeArtifactMaxUrlBytes + 1, 'x'));
  no_admission("URL metadata bound", [&] { Begin(request, true, unknown, head); });
  Check(Payload(events.back()) == "metadata_limit", "Metadata failure is visible");
  NativeArtifactBodyTee::unavailable = true;
  no_admission("Mojo tee creation failure", [&] { Begin(request); });
  Check(Payload(events.back()) == "tee_unavailable", "Tee failure is visible");
  NativeArtifactBodyTee::unavailable = false;
  const auto incomplete = Finish(Begin(request), false);
  Check(incomplete != 0 && client.transfers.at(incomplete)->completion ==
                               reb::NativeArtifactBodyCompletion::kAborted,
        "A body whose source failed keeps what arrived and says that it is cut");
  sink.TransferCompleted(incomplete, reb::NativeArtifactReceiveStatus::kAccepted);
  Check(Payload(events.back()) == "aborted", "Its record says so too");
  client.transfers.clear();
  client.reject_next = true;
  no_admission("Queue rejection of the open header", [&] { Begin(request); });
  Check(Payload(events.back()) == "transfer_disconnected", "Queue rejection is visible");
  const int refused_data = Begin(request);
  client.reject_next = true;
  Check(Finish(refused_data) == 0 && Payload(events.back()) == "transfer_disconnected" &&
            client.transfers.empty(),
        "A refused data frame aborts its stream visibly");
  Check(sink.in_flight_bytes() == 0, "Failed and refused bodies return their pool share");
  InFlightPool(sink, client, output);

  // Page script text no response body carried needs the session's opt-in.
  const std::vector<std::uint8_t> script_text{'e', 'v', 'a', 'l'};
  reb::NativeProbeSession::Get().request_content = false;
  for (const auto origin : {reb::NativeArtifactCaptureOrigin::kDynamicJavaScript,
                            reb::NativeArtifactCaptureOrigin::kCompiledScript}) {
    Check(sink.CaptureGeneratedArtifact(reb::NativeArtifactKind::kJavaScript, origin, 9, 1, kFrame,
                                        "fixture://source", mojo_base::BigBuffer(script_text)) == 0,
          "Page script text refused outside content capture");
  }
  // A refusal names the renderer record that made the text: its sequence as the
  // parent and its process in initiator_process_id. Without the process the
  // sequence could be any renderer's, so none is claimed.
  Check(sink.CaptureGeneratedArtifact(reb::NativeArtifactKind::kJavaScript,
                                      reb::NativeArtifactCaptureOrigin::kCompiledScript, 9, 1,
                                      kFrame, "fixture://source", mojo_base::BigBuffer(script_text),
                                      0, {}, {}, 4242) == 0 &&
            events.back().header.type == NativeProbeType::kArtifactCaptureFailed &&
            Payload(events.back()) == "script_source_capture_disabled" &&
            events.back().header.parent_event_id == 9 &&
            events.back().header.initiator_process_id == 4242,
        "A refused script source names its record and its renderer");
  Check(sink.CaptureGeneratedArtifact(
            reb::NativeArtifactKind::kJavaScript, reb::NativeArtifactCaptureOrigin::kCompiledScript,
            9, 1, kFrame, "fixture://source", mojo_base::BigBuffer(script_text)) == 0 &&
            events.back().header.parent_event_id == 0 &&
            events.back().header.initiator_process_id == 0,
        "A creator in no named process is not claimed as a parent");
  reb::NativeProbeSession::Get().request_content = true;

  const std::vector<std::uint8_t> empty;
  Check(sink.CaptureGeneratedArtifact(reb::NativeArtifactKind::kJavaScript,
                                      reb::NativeArtifactCaptureOrigin::kDynamicJavaScript, 9, 1,
                                      kFrame, "fixture://source", mojo_base::BigBuffer(empty)) == 0,
        "Generated empty input rejected");
  const std::vector<std::uint8_t> too_short(31, 0);
  Check(sink.CaptureGeneratedArtifact(reb::NativeArtifactKind::kBytecodeBuffer,
                                      reb::NativeArtifactCaptureOrigin::kRuntimeTypedArray, 9, 1,
                                      kFrame, "fixture://source", mojo_base::BigBuffer(too_short),
                                      1) == 0,
        "Runtime snapshot minimum enforced");
  RuntimeSnapshotsWithoutCountLimit(sink, client);
  SmallArtifactBurstWaits(sink, client);

  // A real receiver refuses this otherwise admitted body to keep its disk
  // reserve free.
  reb::ArtifactReceiver rejecting(
      output / "rejecting-receiver",
      {.disk_reserve_bytes = std::numeric_limits<std::uint64_t>::max(), .allow_sensitive = true});
  const auto rejected = Finish(Begin(request));
  Receive(rejecting, rejected, true, reb::ArtifactReceiveStatus::kDiskReserve);
  Check(events.back().header.type == NativeProbeType::kArtifactCaptureFailed &&
            Payload(events.back()) == "disk_reserve",
        "Real negative ACK yields failure, not exact success");
  const auto lost = sink.CaptureGeneratedArtifact(
      reb::NativeArtifactKind::kJavaScript, reb::NativeArtifactCaptureOrigin::kCompiledScript, 9, 1,
      kFrame, "fixture://lost", mojo_base::BigBuffer(script_text), 0, {}, {}, 4242);
  Check(lost != 0, "Compiled script text accepted for the receiver to refuse");
  Receive(rejecting, lost, true, reb::ArtifactReceiveStatus::kDiskReserve);
  Check(events.back().header.type == NativeProbeType::kArtifactCaptureFailed &&
            events.back().header.artifact_id == lost && Payload(events.back()) == "disk_reserve" &&
            events.back().header.parent_event_id == 9 &&
            events.back().header.initiator_process_id == 4242,
        "A refusal after the transfer names the record and renderer too");
  const auto event_count = events.size();
  NativeArtifactCaptureSink::TransferCompleted(rejected,
                                               reb::NativeArtifactReceiveStatus::kAccepted);
  Check(events.size() == event_count, "Duplicate/unknown ACK cannot upgrade a failed transfer");
  Check(NativeArtifactBodyTee::pending.empty() && client.transfers.empty(),
        "No pending adapter work");
  std::cout << "PASS disabled/category/disconnected admission, metadata bound, incomplete "
               "body, tee/queue failures, real disk reserve refusal and duplicate ACK\n";
}
