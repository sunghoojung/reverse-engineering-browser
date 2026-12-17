// How the production NativeProbeHost ends a renderer's record stream
// (protocol/README.md, "Capture stream end" and "Capture queue drops"): the
// queue closes, everything a producer claimed is published or counted, drops
// are reported even when the last pass popped nothing, and one end record
// carries the final counts. Included by probe_host_test.h after
// RecordingProbeClient.
#pragma once

void NativeProbeHostStreamEnd() {
  record_corpus = false;
  auto& session = reb::NativeProbeSession::Get();
  session.active = true;
  session.id = kSession;
  session.mask = kMask;
  session.expires = 200;
  session.adapter_json.clear();
  session.js_sites.clear();
  session.invocation_sites.reset();
  session.invocation_digests = false;
  session.request_content = true;
  session.emitted = [](const NativeProbeEvent& event) { Emit(event); };
  Configure(kSession, kMask);
  events.clear();

  auto& process = content::RenderProcessHost::Instance();
  process.present = true;
  process.process_.pid = 123;
  process.frames.clear();

  const auto make = [](std::uint64_t sequence) {
    NativeProbeEvent record;
    record.header.category = reb::NativeProbeCategory::kVm;
    record.header.type = NativeProbeType::kApiCall;
    record.header.session_id = kSession;
    record.header.process_id = 123;
    record.header.thread_id = 7;
    record.header.sequence_number = sequence;
    record.header.monotonic_time_ns = 100;
    return record;
  };
  const auto is_gap = [](const NativeProbeEvent& event, std::uint64_t weight, std::uint32_t pid,
                         std::uint64_t sequence) {
    return event.header.type == NativeProbeType::kGap &&
           reb::NativeProbeDropWeight(event) == weight && event.header.process_id == pid &&
           event.header.sequence_number == sequence;
  };
  struct Stream {
    RecordingProbeClient client;
    std::unique_ptr<reb::NativeProbeHost> host;
    base::WritableSharedMemoryMapping mapping;
    reb::NativeProbeQueue* queue = nullptr;
  };
  const auto start = [&] {
    auto stream = std::make_unique<Stream>();
    stream->host = std::make_unique<reb::NativeProbeHost>(session, 1);
    stream->host->BindClient({&stream->client});
    stream->mapping = stream->client.region.Map();
    stream->queue = static_cast<reb::NativeProbeQueue*>(stream->mapping.memory());
    return stream;
  };

  // The live consumer stops at a slot its producer may still publish; the
  // close recovers the records published behind a slot whose producer died.
  {
    auto stream = start();
    Check(stream->queue->TryPush(make(10)), "The ring admits the first record");
    Check(stream->queue->ClaimWithoutPublishingForTesting(),
          "A producer claims a slot and dies before it publishes");
    Check(stream->queue->TryPush(make(12)) && stream->queue->TryPush(make(13)),
          "Two records are published behind the stuck slot");
    stream->host->EventsAvailable();
    Check(events.size() == 1 && events[0].header.sequence_number == 10,
          "The live consumer keeps stopping at an unpublished slot");
    const unsigned yields = base::test_yields;
    stream->host->Disable(reb::NativeStreamEndReason::kStopped);
    Check(events.size() == 5 && events[1].header.sequence_number == 12 &&
              events[2].header.sequence_number == 13,
          "Closing the stream recovers the records published behind a stuck slot");
    Check(is_gap(events[3], 1, 123, 13),
          "The slot that was never published is a counted drop in the renderer's own stream");
    Check(IsStreamEnd(events[4], reb::NativeStreamEndReason::kStopped, 13, 3, 0, 1, 123),
          "The end record counts the records drained and the slot that was never published");
    Check(base::test_yields - yields == 256,
          "A producer that may still publish gets a bounded number of yields, then is skipped");
    Check(stream->queue->TryPush(make(14)) == false && stream->queue->DroppedCount() == 1,
          "A push after the close is refused and counted, not written to a mapping nobody reads");
    stream->host.reset();
    Check(events.size() == 5, "A host that already ended its stream writes no second end record");
  }

  // A renderer that exited has no producer left, so a stuck slot is counted
  // without waiting, and the end record names the exit.
  {
    events.clear();
    auto stream = start();
    Check(stream->queue->TryPush(make(10)) && stream->queue->ClaimWithoutPublishingForTesting() &&
              stream->queue->TryPush(make(12)),
          "A producer died between its claim and its publish");
    const unsigned yields = base::test_yields;
    reb::NativeProbeHost::FinishAfterExit(std::move(stream->host));
    Check(events.size() == 4 && events[0].header.sequence_number == 10 &&
              events[1].header.sequence_number == 12 && is_gap(events[2], 1, 123, 12),
          "The exit publishes the records behind the stuck slot and counts the slot");
    Check(IsStreamEnd(events[3], reb::NativeStreamEndReason::kExit, 12, 2, 0, 1, 123),
          "The end record of an exited renderer names the exit");
    Check(base::test_yields == yields, "No one waits for a producer whose process ended");
  }

  // Drops are reported when the last pass popped nothing: a full ring whose
  // head slot is stuck pops nothing, and its refused pushes wake no one.
  {
    events.clear();
    auto stream = start();
    Check(stream->queue->TryPush(make(10)), "The ring admits a record");
    stream->host->EventsAvailable();
    Check(events.size() == 1, "The record is forwarded");
    Check(stream->queue->ClaimWithoutPublishingForTesting(), "A producer dies after its claim");
    // Every other slot takes a record, then the ring is full.
    std::uint64_t pushed = 0;
    while (stream->queue->TryPushUncounted(make(100 + pushed))) {
      ++pushed;
    }
    Check(pushed == reb::kNativeProbeQueueCapacity - 1, "The ring fills behind the stuck slot");
    for (std::uint64_t index = 0; index < 3; ++index) {
      Check(!stream->queue->TryPush(make(1)), "A full ring refuses a record");
    }
    stream->host->EventsAvailable();
    Check(events.size() == 2 && is_gap(events[1], 3, 123, 10),
          "A pass that pops nothing still reports the drops, in the last retained stream position");
    stream->host->EventsAvailable();
    Check(events.size() == 2, "A drop is reported once");
    stream->host->Disable(reb::NativeStreamEndReason::kStopped);
    // The three published records are recovered; the stuck slot is a fourth loss.
    Check(
        events.size() == 2 + pushed + 1 + 1 && is_gap(events[2 + pushed], 1, 123, 100 + pushed - 1),
        "Closing recovers every record behind the stuck slot and counts the slot");
    Check(IsStreamEnd(events.back(), reb::NativeStreamEndReason::kStopped, 100 + pushed - 1,
                      1 + pushed, 3, 1, 123),
          "The end record counts the ring's drops apart from the unpublished slot");
  }

  // Nothing of the stream was ever retained: there is no sequence number to
  // repeat, so the marker takes the browser's own next one.
  {
    events.clear();
    auto stream = start();
    Check(stream->queue->ClaimWithoutPublishingForTesting(), "A producer dies after its claim");
    std::uint64_t pushed = 0;
    while (stream->queue->TryPushUncounted(make(100 + pushed))) {
      ++pushed;
    }
    for (int index = 0; index < 2; ++index) {
      Check(!stream->queue->TryPush(make(1)), "A full ring refuses a record");
    }
    stream->host->EventsAvailable();
    Check(events.size() == 1 && is_gap(events[0], 2, 42, events[0].header.sequence_number) &&
              events[0].header.process_id == 42 && events[0].header.sequence_number != 0,
          "Drops with no retained record are marked in the browser's own stream");
    stream->host->Disable(reb::NativeStreamEndReason::kStopped);
    Check(IsStreamEnd(events.back(), reb::NativeStreamEndReason::kStopped, 100 + pushed - 1, pushed,
                      2, 1, 123),
          "The end record still carries the renderer's counts");
  }

  // A new configuration ends the old stream; the new one counts from zero.
  {
    events.clear();
    auto stream = start();
    Check(stream->queue->TryPush(make(10)), "The ring admits a record");
    stream->host->Configure(kSession, kMask, 200, false, true);
    Check(stream->client.configured == 2 && events.size() == 2 &&
              events[0].header.sequence_number == 10 &&
              IsStreamEnd(events[1], reb::NativeStreamEndReason::kReconfigured, 10, 1, 0, 0, 123),
          "A reconfiguration publishes the old stream and ends it with its counts");
    stream->host->Disable(reb::NativeStreamEndReason::kStopped);
    Check(events.size() == 3 &&
              IsStreamEnd(events[2], reb::NativeStreamEndReason::kStopped, 0, 0, 0, 0, 123),
          "The replacing stream starts its counts at zero");
  }

  // Disabled: no stream, or no session, writes no end record.
  {
    events.clear();
    session.active = false;
    auto idle = start();
    Check(idle->client.configured == 0, "An inactive session configures no renderer");
    idle->host->Disable(reb::NativeStreamEndReason::kStopped);
    idle->host.reset();
    Check(events.empty(), "A host that never had a stream writes no end record");

    session.active = true;
    auto live = start();
    Check(live->client.configured == 1 && live->queue->TryPush(make(10)),
          "A configured renderer queues a record");
    session.active = false;
    live->host->Disable(reb::NativeStreamEndReason::kStopped);
    live->host.reset();
    Check(std::none_of(events.begin(), events.end(),
                       [](const auto& event) {
                         return event.header.type == NativeProbeType::kCaptureStreamEnd;
                       }),
          "A session that already ended has nowhere to write an end record");
    session.active = true;
  }

  session.active = false;
  session.emitted = {};
  std::cout << "PASS production NativeProbeHost closes a renderer's queue: records behind a dead "
               "producer's slot recovered and counted, drops reported with nothing popped, one "
               "end record per stream\n";
}
