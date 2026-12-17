// How the production NativeProbeHost ends a renderer's record stream
// (protocol/native-stream-end-v1.md, protocol/README.md "Capture queue drops"):
// the queue closes, everything a producer claimed is published or counted,
// drops are reported even when the last pass popped nothing, and one end
// record carries the final counts and the sequence range the renderer says it
// issued. Included by probe_host_test.h after RecordingProbeClient.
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
  // The renderer's side of the contract: its sink says where its stream began
  // and notes each number it issues (NativeSequenceCounter).
  const auto issue = [](reb::NativeProbeQueue& queue, std::uint64_t first, std::uint64_t last) {
    queue.BeginSequences(first);
    queue.NoteSequenceIssued(last);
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
    // The renderer issued 10, 11 (the slot), 12 and 13.
    issue(*stream->queue, 10, 13);
    Check(stream->queue->TryPush(make(10)), "The ring admits the first record");
    Check(stream->queue->ClaimWithoutPublishingForTesting(),
          "A producer claims a slot and dies before it publishes");
    Check(stream->queue->TryPush(make(12)) && stream->queue->TryPush(make(13)),
          "Two records are published behind the stuck slot");
    stream->host->EventsAvailable();
    Check(events.size() == 1 && events[0].header.sequence_number == 10,
          "The live consumer keeps stopping at an unpublished slot");
    const unsigned yields = base::test_yields;
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(events.size() == 5 && events[1].header.sequence_number == 12 &&
              events[2].header.sequence_number == 13,
          "Closing the stream recovers the records published behind a stuck slot");
    Check(is_gap(events[3], 1, 123, 13),
          "The slot that was never published is a counted drop in the renderer's own stream");
    Check(IsStreamEnd(events[4], reb::NativeStreamEndReason::kCleanStop, 10, 13, 1, 0, 123),
          "The end record gives the renderer's numbers 10 to 13: 3 stored and the slot as a drop");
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
    issue(*stream->queue, 10, 12);
    Check(stream->queue->TryPush(make(10)) && stream->queue->ClaimWithoutPublishingForTesting() &&
              stream->queue->TryPush(make(12)),
          "A producer died between its claim and its publish");
    const unsigned yields = base::test_yields;
    reb::NativeProbeHost::FinishAfterExit(std::move(stream->host));
    Check(events.size() == 4 && events[0].header.sequence_number == 10 &&
              events[1].header.sequence_number == 12 && is_gap(events[2], 1, 123, 12),
          "The exit publishes the records behind the stuck slot and counts the slot");
    Check(IsStreamEnd(events[3], reb::NativeStreamEndReason::kProcessExit, 10, 12, 1, 0, 123),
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
    issue(*stream->queue, 10, 100 + pushed - 1);
    for (std::uint64_t index = 0; index < 3; ++index) {
      Check(!stream->queue->TryPush(make(1)), "A full ring refuses a record");
    }
    stream->host->EventsAvailable();
    Check(events.size() == 2 && is_gap(events[1], 3, 123, 10),
          "A pass that pops nothing still reports the drops, in the last retained stream position");
    stream->host->EventsAvailable();
    Check(events.size() == 2, "A drop is reported once");
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    // The three published records are recovered; the stuck slot is a fourth loss.
    Check(
        events.size() == 2 + pushed + 1 + 1 && is_gap(events[2 + pushed], 1, 123, 100 + pushed - 1),
        "Closing recovers every record behind the stuck slot and counts the slot");
    Check(IsStreamEnd(events.back(), reb::NativeStreamEndReason::kCleanStop, 10, 100 + pushed - 1,
                      3 + 1, 0, 123),
          "The end record adds the ring's 3 refusals to the unpublished slot as 4 drops");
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
    issue(*stream->queue, 1, 100 + pushed - 1);
    stream->host->EventsAvailable();
    Check(events.size() == 1 && is_gap(events[0], 2, 42, events[0].header.sequence_number) &&
              events[0].header.process_id == 42 && events[0].header.sequence_number != 0,
          "Drops with no retained record are marked in the browser's own stream");
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(IsStreamEnd(events.back(), reb::NativeStreamEndReason::kCleanStop, 1, 100 + pushed - 1,
                      2 + 1, 0, 123),
          "The end record still carries the renderer's counts");
  }

  // A new configuration ends the old stream. The renderer begins the new one
  // where its numbering stands; a renderer that has not bound the new queue
  // issued nothing against it and cannot be asked to account for it.
  {
    events.clear();
    auto stream = start();
    issue(*stream->queue, 10, 10);
    Check(stream->queue->TryPush(make(10)), "The ring admits a record");
    stream->host->Configure(kSession, kMask, 200, false, true);
    Check(stream->client.configured == 2 && events.size() == 2 &&
              events[0].header.sequence_number == 10 &&
              IsStreamEnd(events[1], reb::NativeStreamEndReason::kCleanStop, 10, 10, 0, 0, 123),
          "A reconfiguration publishes the old stream and ends it with its numbers");
    auto next_mapping = stream->client.region.Map();
    auto* const next_queue = static_cast<reb::NativeProbeQueue*>(next_mapping.memory());
    Check(next_queue != stream->queue && next_queue->FirstSequence() == 0,
          "The replacing stream is a new queue whose renderer has not bound it");
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(events.size() == 2, "A stream the renderer never began writes no end record");
  }
  {
    events.clear();
    auto stream = start();
    stream->host->Configure(kSession, kMask, 200, false, true);
    auto next_mapping = stream->client.region.Map();
    auto* const next_queue = static_cast<reb::NativeProbeQueue*>(next_mapping.memory());
    next_queue->BeginSequences(11);
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(events.size() == 1 &&
              IsStreamEnd(events[0], reb::NativeStreamEndReason::kCleanStop, 11, 10, 0, 0, 123),
          "A stream that issued nothing ends with last one before first, not with a zero");
  }

  // What admission turned away took a number and is in no store: the end
  // record reports it once, for its own stream only.
  {
    events.clear();
    auto stream = start();
    issue(*stream->queue, 20, 22);
    Check(stream->queue->TryPush(make(20)) && stream->queue->TryPush(make(21)),
          "The ring admits two of the three numbers the renderer issued");
    session.refused[123] = 1;
    session.refused[999] = 4;
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(events.size() == 3 &&
              IsStreamEnd(events[2], reb::NativeStreamEndReason::kCleanStop, 20, 22, 0, 1, 123),
          "The end record reports the number admission turned away as refused");
    Check(session.refused.count(123) == 0 && session.refused.at(999) == 4,
          "A stream's refusals are reported once and another stream's stay for it");
    session.refused.clear();
  }

  // Disabled: no stream, or no session, writes no end record.
  {
    events.clear();
    session.active = false;
    auto idle = start();
    Check(idle->client.configured == 0, "An inactive session configures no renderer");
    idle->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    idle->host.reset();
    Check(events.empty(), "A host that never had a stream writes no end record");

    session.active = true;
    auto live = start();
    Check(live->client.configured == 1 && live->queue->TryPush(make(10)),
          "A configured renderer queues a record");
    session.active = false;
    live->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    live->host.reset();
    Check(std::none_of(events.begin(), events.end(),
                       [](const auto& event) {
                         return event.header.type == NativeProbeType::kCaptureStreamEnd;
                       }),
          "A session that already ended has nowhere to write an end record");
    session.active = true;
  }

  // A stream that never reported a pid and left no record cannot be named.
  {
    events.clear();
    auto stream = start();
    issue(*stream->queue, 1, 3);
    process.present = false;
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    process.present = true;
    Check(std::none_of(events.begin(), events.end(),
                       [](const auto& event) {
                         return event.header.type == NativeProbeType::kCaptureStreamEnd;
                       }),
          "A stream with no process id to name writes no end record");
  }

  session.active = false;
  session.emitted = {};
  std::cout << "PASS production NativeProbeHost closes a renderer's queue: records behind a dead "
               "producer's slot recovered and counted, drops reported with nothing popped, one "
               "end record per stream\n";
}
