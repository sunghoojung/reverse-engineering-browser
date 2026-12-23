// How the production NativeProbeHost ends a renderer's record stream
// (protocol/native-stream-end-v1.md, protocol/README.md):
// the queue closes, everything a producer claimed is published or counted,
// drops are reported even when the last pass popped nothing, and one end
// record carries the numbers the renderer issued and what became of each.
// The renderer here is the real NativeSequenceCounter and NativeProbeQueue, so
// the numbers come from shared memory as they do in a page process.
// Included by probe_host_test.h after RecordingProbeClient.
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
  // A page process: the counter that takes its numbers from the queue, and the
  // steps a record goes through. Each step is separate, so a test kills the
  // process between any two of them.
  struct Stream {
    RecordingProbeClient client;
    std::unique_ptr<reb::NativeProbeHost> host;
    base::WritableSharedMemoryMapping mapping;
    reb::NativeProbeQueue* queue = nullptr;
    reb::NativeSequenceCounter counter;
    std::uint64_t Take() { return counter.fetch_add(1, std::memory_order_relaxed); }
  };
  const auto start = [&] {
    auto stream = std::make_unique<Stream>();
    stream->host = std::make_unique<reb::NativeProbeHost>(session, 1);
    stream->host->BindClient({&stream->client});
    stream->mapping = stream->client.region.Map();
    stream->queue = static_cast<reb::NativeProbeQueue*>(stream->mapping.memory());
    stream->counter.Bind(stream->queue);
    return stream;
  };

  // The live consumer stops at a slot its producer may still publish; the
  // close recovers the records published behind a slot whose producer died,
  // and the number that slot held is unpublished, not a queue drop.
  {
    auto stream = start();
    Check(stream->queue->FirstSequence() == 1 && stream->queue->NextSequence() == 1,
          "The renderer began its stream at the first number");
    const std::uint64_t first = stream->Take();
    Check(stream->queue->TryPush(make(first)), "The ring admits the first record");
    const std::uint64_t stuck = stream->Take();
    Check(stream->queue->ClaimWithoutPublishingForTesting(),
          "A producer claims a slot and dies before it publishes");
    const std::uint64_t third = stream->Take();
    const std::uint64_t fourth = stream->Take();
    Check(stream->queue->TryPush(make(third)) && stream->queue->TryPush(make(fourth)),
          "Two records are published behind the stuck slot");
    Check(stuck == 2 && fourth == 4 && stream->queue->NextSequence() == 5,
          "The queue holds the last number issued");
    stream->host->EventsAvailable();
    Check(events.size() == 1 && events[0].header.sequence_number == 1,
          "The live consumer keeps stopping at an unpublished slot");
    const unsigned yields = base::test_yields;
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(events.size() == 5 && events[1].header.sequence_number == 3 &&
              events[2].header.sequence_number == 4,
          "Closing the stream recovers the records published behind a stuck slot");
    Check(is_gap(events[3], 1, 123, 4),
          "The slot that was never published is marked in the renderer's own stream");
    Check(IsStreamEnd(events[4], reb::NativeStreamEndReason::kCleanStop, 1, 4, 0, 0, 1, 123),
          "The end record gives the numbers 1 to 4: 3 stored and the slot's as unpublished");
    Check(base::test_yields - yields == 256,
          "A producer that may still publish gets a bounded number of yields, then is skipped");
    // The refused take still adds to the word, so the record's count is the
    // number the close returned, never a later reading.
    Check(stream->Take() == 0 && stream->queue->NextSequence() == 6,
          "No number is taken after the close, so the count the record gave is final");
    stream->host.reset();
    Check(events.size() == 5, "A host that already ended its stream writes no second end record");
  }

  // Killed at each step of one record, the ledger closes every time:
  // issued = stored + drops + refused + unpublished. The steps a writer thread
  // can be killed at: after taking its number, after claiming its slot (which
  // is also the state after writing and before publishing), and after
  // publishing it. tools/native-transport-loss kills real threads at every
  // instruction; this is the host's side of the same ledger.
  for (int step = 0; step < 3; ++step) {
    events.clear();
    auto stream = start();
    for (int index = 0; index < 3; ++index) {
      Check(stream->queue->TryPush(make(stream->Take())), "A whole record is published");
    }
    const std::uint64_t dying = stream->Take();
    if (step == 1) {
      Check(stream->queue->ClaimWithoutPublishingForTesting(), "The slot is claimed");
    }
    if (step == 2) {
      Check(stream->queue->TryPush(make(dying)), "The record is published");
    }
    reb::NativeProbeHost::FinishAfterExit(std::move(stream->host));
    const auto end = std::find_if(events.begin(), events.end(), [](const auto& event) {
      return event.header.type == NativeProbeType::kCaptureStreamEnd;
    });
    Check(end != events.end(), "A killed process still gets an end record");
    reb::CaptureStreamEndPayload payload;
    const auto record = std::bit_cast<reb::EventRecord>(*end);
    Check(reb::DecodeCaptureStreamEndPayload(
              std::span<const std::byte>(record.inline_payload.data(), record.header.payload_size),
              payload),
          "The end record decodes");
    std::set<std::uint64_t> stored;
    for (const auto& event : events) {
      if (event.header.process_id == 123 &&
          event.header.sequence_number >= payload.first_sequence &&
          event.header.sequence_number <= payload.last_sequence &&
          event.header.type == NativeProbeType::kApiCall) {
        stored.insert(event.header.sequence_number);
      }
    }
    const std::uint64_t issued = payload.last_sequence - payload.first_sequence + 1;
    Check(issued == 4 && issued == stored.size() + payload.queue_drops + payload.burned_sequences +
                                       payload.refused_events + payload.unpublished_events,
          "Killed at this step, every number issued is stored or counted");
    Check(payload.unpublished_events == (step == 2 ? 0U : 1U),
          "The record the process never finished is the one unpublished number");
  }

  // A renderer that exited has no producer left, so a stuck slot is counted
  // without waiting, and the end record names the exit.
  {
    events.clear();
    auto stream = start();
    const std::uint64_t first = stream->Take();
    Check(stream->queue->TryPush(make(first)), "The ring admits a record");
    static_cast<void>(stream->Take());
    Check(stream->queue->ClaimWithoutPublishingForTesting(),
          "A producer died between its claim and its publish");
    Check(stream->queue->TryPush(make(stream->Take())), "A record is published behind it");
    const unsigned yields = base::test_yields;
    reb::NativeProbeHost::FinishAfterExit(std::move(stream->host));
    Check(events.size() == 4 && events[0].header.sequence_number == 1 &&
              events[1].header.sequence_number == 3 && is_gap(events[2], 1, 123, 3),
          "The exit publishes the records behind the stuck slot and counts the slot");
    Check(IsStreamEnd(events[3], reb::NativeStreamEndReason::kProcessExit, 1, 3, 0, 0, 1, 123),
          "The end record of an exited renderer names the exit");
    Check(base::test_yields == yields, "No one waits for a producer whose process ended");
  }

  // Drops are reported when the last pass popped nothing: a full ring whose
  // head slot is stuck pops nothing, and its refused pushes wake no one.
  {
    events.clear();
    auto stream = start();
    Check(stream->queue->TryPush(make(stream->Take())), "The ring admits a record");
    stream->host->EventsAvailable();
    Check(events.size() == 1, "The record is forwarded");
    static_cast<void>(stream->Take());
    Check(stream->queue->ClaimWithoutPublishingForTesting(), "A producer dies after its claim");
    // Every other slot takes a record, then the ring is full.
    std::uint64_t pushed = 0;
    while (stream->queue->TryPush(make(stream->Take()))) {
      ++pushed;
    }
    Check(pushed == reb::kNativeProbeQueueCapacity - 1, "The ring fills behind the stuck slot");
    // The push that found the ring full was the first refusal; two more.
    for (std::uint64_t index = 0; index < 2; ++index) {
      Check(!stream->queue->TryPush(make(stream->Take())), "A full ring refuses a record");
    }
    Check(stream->queue->NumbersDropped() == 3,
          "The queue counts each refused record, in numbers, as the renderer pushes it");
    stream->host->EventsAvailable();
    Check(events.size() == 2 && is_gap(events[1], 3, 123, 1),
          "A pass that pops nothing still reports the drops, in the last retained stream position");
    stream->host->EventsAvailable();
    Check(events.size() == 2, "A drop is reported once");
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    // The published records are recovered; the stuck slot is a separate loss.
    Check(events.size() == 2 + pushed + 1 + 1 && is_gap(events[2 + pushed], 1, 123, pushed + 2),
          "Closing recovers every record behind the stuck slot and counts the slot");
    Check(IsStreamEnd(events.back(), reb::NativeStreamEndReason::kCleanStop, 1, pushed + 5, 3, 0, 1,
                      123),
          "The end record keeps the ring's 3 refusals apart from the unpublished slot");
  }

  // Nothing of the stream was ever retained: there is no sequence number to
  // repeat, so the marker takes the browser's own next one.
  {
    events.clear();
    auto stream = start();
    static_cast<void>(stream->Take());
    Check(stream->queue->ClaimWithoutPublishingForTesting(), "A producer dies after its claim");
    std::uint64_t pushed = 0;
    while (stream->queue->TryPush(make(stream->Take()))) {
      ++pushed;
    }
    Check(!stream->queue->TryPush(make(stream->Take())), "A full ring refuses a record");
    stream->host->EventsAvailable();
    Check(events.size() == 1 && is_gap(events[0], 2, 42, events[0].header.sequence_number) &&
              events[0].header.process_id == 42 && events[0].header.sequence_number != 0,
          "Drops with no retained record are marked in the browser's own stream");
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(IsStreamEnd(events.back(), reb::NativeStreamEndReason::kCleanStop, 1, pushed + 3, 2, 0, 1,
                      123),
          "The end record still carries the renderer's counts");
  }

  // A new configuration ends the old stream with its own reason, and the
  // renderer begins the new one where its numbering stands.
  {
    events.clear();
    auto stream = start();
    Check(stream->queue->TryPush(make(stream->Take())), "The ring admits a record");
    stream->host->Configure(kSession, kMask, 200, false, true);
    Check(stream->client.configured == 2 && events.size() == 2 &&
              events[0].header.sequence_number == 1 &&
              IsStreamEnd(events[1], reb::NativeStreamEndReason::kReconfigured, 1, 1, 0, 0, 0, 123),
          "A reconfiguration publishes the old stream and ends it as reconfigured");
    auto next_mapping = stream->client.region.Map();
    auto* const next_queue = static_cast<reb::NativeProbeQueue*>(next_mapping.memory());
    Check(next_queue != stream->queue && next_queue->FirstSequence() == 0,
          "The replacing stream is a new queue whose renderer has not bound it");
    Check(stream->Take() == 0, "The closed stream issues no number, so none is lost beyond it");
    stream->counter.Bind(next_queue);
    Check(
        next_queue->FirstSequence() == 2 && stream->Take() == 2 && next_queue->NextSequence() == 3,
        "The renderer continues at the number after the last it issued: spans do not overlap");
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(IsStreamEnd(events.back(), reb::NativeStreamEndReason::kCleanStop, 2, 2, 0, 0, 1, 123),
          "The next span ends with its own numbers, the one it issued being unpublished");
  }
  {
    events.clear();
    auto stream = start();
    stream->host->Configure(kSession, kMask, 200, false, true);
    auto next_mapping = stream->client.region.Map();
    auto* const next_queue = static_cast<reb::NativeProbeQueue*>(next_mapping.memory());
    next_queue->BeginSequences(11);
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(
        events.size() == 2 &&
            IsStreamEnd(events[0], reb::NativeStreamEndReason::kReconfigured, 1, 0, 0, 0, 0, 123) &&
            IsStreamEnd(events[1], reb::NativeStreamEndReason::kCleanStop, 11, 10, 0, 0, 0, 123),
        "A stream that issued nothing ends with last one before first, not with a zero");
  }

  // What admission turned away took a number and is in no store: the end
  // record reports it once, for its own stream only, whether the renderer or
  // the session turned it away.
  {
    events.clear();
    auto stream = start();
    Check(stream->queue->TryPush(make(stream->Take())) &&
              stream->queue->TryPush(make(stream->Take())),
          "The ring admits two of the numbers the renderer issued");
    static_cast<void>(stream->Take());
    stream->queue->NoteNumberUnadmitted();
    static_cast<void>(stream->Take());
    session.refused[123] = 1;
    session.refused[999] = 4;
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(events.size() == 3 &&
              IsStreamEnd(events[2], reb::NativeStreamEndReason::kCleanStop, 1, 4, 0, 2, 1, 123),
          "The end record reports a number the renderer, and one the session, turned away");
    Check(session.refused.count(123) == 0 && session.refused.at(999) == 4,
          "A stream's refusals are reported once and another stream's stay for it");
    session.refused.clear();
  }

  // Numbers that left over the Mojo pipe instead of the queue are handed over
  // once the browser has received them: the renderer counts a send before it
  // makes it, so a claim the browser never saw arrive is not believed.
  {
    events.clear();
    auto stream = start();
    Check(stream->queue->TryPush(make(stream->Take())), "The ring admits a record");
    static_cast<void>(stream->Take());
    static_cast<void>(stream->Take());
    stream->queue->NoteNumbersSentByMojo(2);
    stream->host->CaptureRendererTarget({}, "", "");
    stream->host->CaptureRendererTarget({}, "", "");
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(IsStreamEnd(events.back(), reb::NativeStreamEndReason::kCleanStop, 1, 3, 0, 0, 0, 123),
          "Numbers sent over Mojo and received are not unpublished");
  }
  {
    events.clear();
    auto stream = start();
    Check(stream->queue->TryPush(make(stream->Take())), "The ring admits a record");
    static_cast<void>(stream->Take());
    static_cast<void>(stream->Take());
    stream->queue->NoteNumbersSentByMojo(2);
    stream->host->CaptureRendererTarget({}, "", "");
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(IsStreamEnd(events.back(), reb::NativeStreamEndReason::kCleanStop, 1, 3, 0, 0, 1, 123),
          "A Mojo send the browser never received is unpublished");
  }

  // A page process wrote every word: no claim can make the stream read
  // complete. Counts beyond the numbers issued are cut, a record outside the
  // claimed span widens it, and what no claim explains is unpublished.
  {
    events.clear();
    auto stream = start();
    stream->queue->NoteNumbersSentByMojo(1'000'000);
    for (int index = 0; index < 5; ++index) {
      stream->queue->NoteNumberUnadmitted();
    }
    Check(stream->queue->TryPush(make(stream->Take())), "The ring admits a record");
    static_cast<void>(stream->Take());
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    // The claim of a million Mojo records was never received, so it counts for
    // nothing; the refusals fill the one number left, and the stream reads loss.
    Check(IsStreamEnd(events.back(), reb::NativeStreamEndReason::kCleanStop, 1, 2, 0, 1, 0, 123),
          "A claim of more Mojo records than the browser received is not believed");
  }
  {
    events.clear();
    auto stream = start();
    // The renderer claims one number and sends a record far outside its span.
    static_cast<void>(stream->Take());
    Check(stream->queue->TryPush(make(50)), "The ring admits a record the renderer did not issue");
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(IsStreamEnd(events.back(), reb::NativeStreamEndReason::kCleanStop, 1, 50, 0, 0, 49, 123),
          "A record outside the claimed span widens it, leaving the gap unpublished");
  }
  {
    events.clear();
    auto stream = start();
    static_cast<void>(stream->queue->RetireSequences());
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    Check(IsStreamEnd(events.back(), reb::NativeStreamEndReason::kCleanStop, 1, 0, 0, 0, 0, 123),
          "A word the browser retired before the renderer issued anything is an empty span");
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
    Check(live->client.configured == 1 && live->queue->TryPush(make(live->Take())),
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
    static_cast<void>(stream->Take());
    process.present = false;
    stream->host->Disable(reb::NativeStreamEndReason::kCleanStop);
    process.present = true;
    Check(std::none_of(events.begin(), events.end(),
                       [](const auto& event) {
                         return event.header.type == NativeProbeType::kCaptureStreamEnd;
                       }),
          "A stream with no process id to name writes no end record");
  }

  // Before a capture is stopped by hand the renderer is asked for the counts it
  // still holds while its queue is open, so they are stored in its stream.
  {
    events.clear();
    auto stream = start();
    std::vector<bool> answers;
    const auto ask = [&] {
      stream->host->AwaitStreamEnd(base::OnceCallback<void(bool)>(
          [&answers](const bool write) { answers.push_back(write); }));
    };
    stream->host->RequestLastCounts();
    Check(!stream->host->AwaitsLastCounts(), "A renderer that asked for nothing is not waited for");
    ask();
    ask();
    Check(answers == std::vector<bool>{false}, "A newer ask replaces the one before it");
    Check(stream->queue->TryPush(make(stream->Take())), "A record from before the stop");
    stream->host->RequestLastCounts();
    Check(answers == std::vector<bool>({false, true}), "The renderer is told to write its counts");
    Check(stream->host->AwaitsLastCounts() && events.size() == 1,
          "The wait keeps the queue drained");
    Check(stream->queue->TryPush(make(stream->Take())), "The last count");
    stream->queue->NoteLastCountsWritten();
    Check(!stream->host->AwaitsLastCounts() && !stream->host->AwaitsLastCounts(),
          "The wait ends once the counts are there");
    stream->host->Disable(reb::NativeStreamEndReason::kBrowserShutdown);
    Check(events.size() == 3 && IsStreamEnd(events[2], reb::NativeStreamEndReason::kBrowserShutdown,
                                            1, 2, 0, 0, 0, 123),
          "The last count is a stored record of the stream that ends after it");
    Check(answers.size() == 2, "An ask is answered once");
  }

  // Every other end answers too, and asks for no counts: a stop that does not
  // wait, a renderer that asks after its stream ended, and one that is gone.
  {
    events.clear();
    auto stream = start();
    std::vector<bool> answers;
    const auto ask = [&] {
      stream->host->AwaitStreamEnd(base::OnceCallback<void(bool)>(
          [&answers](const bool write) { answers.push_back(write); }));
    };
    ask();
    stream->host->Disable(reb::NativeStreamEndReason::kSessionExpired);
    ask();
    Check(answers == std::vector<bool>({false, false}), "A stream that ended has no more counts");
    stream->host->RequestLastCounts();
    Check(!stream->host->AwaitsLastCounts(), "A host without a queue waits for nothing");
  }

  session.active = false;
  session.emitted = {};
  std::cout << "PASS production NativeProbeHost closes a renderer's queue: records behind a dead "
               "producer's slot recovered and counted, every number issued stored or counted, "
               "drops reported with nothing popped, the last counts taken before a stop, one end "
               "record per span\n";
}
