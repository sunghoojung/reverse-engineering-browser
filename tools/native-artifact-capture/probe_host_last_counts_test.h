// What the production NativeProbeHost does with the counts and reasons a page
// process holds back when its stream ends (protocol/native-stream-end-v1.md, The
// last counts): it asks for them while the queue is open, closes the queue once
// nothing is held, and names what went with the process. The queue and its held
// word are the real ones. Included by probe_host_test.h after
// RecordingProbeClient.
#pragma once

void NativeProbeHostLastCounts() {
  using reb::NativeHeld;
  using reb::NativeProbeCategory;
  using reb::NativeStreamEndReason;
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
  auto& process = content::RenderProcessHost::Instance();
  process.present = true;
  process.process_.pid = 123;
  process.frames.clear();

  // A page process: what it records, what it holds, and what it was told.
  struct Page {
    RecordingProbeClient client;
    std::vector<bool> answers;
    base::WritableSharedMemoryMapping mapping;
    reb::NativeProbeQueue* queue = nullptr;
    reb::NativeSequenceCounter counter;
    // After the client and the answers, which it calls when it goes.
    std::unique_ptr<reb::NativeProbeHost> host;

    void Bind() {
      mapping = client.region.Map();
      queue = static_cast<reb::NativeProbeQueue*>(mapping.memory());
      counter.Bind(queue);
    }
    void Ask() {
      host->AwaitStreamEnd(
          base::OnceCallback<void(bool)>([this](const bool write) { answers.push_back(write); }));
    }
    bool Record() {
      NativeProbeEvent record;
      record.header.category = NativeProbeCategory::kVm;
      record.header.type = NativeProbeType::kApiCall;
      record.header.session_id = kSession;
      record.header.process_id = 123;
      record.header.thread_id = 7;
      record.header.sequence_number = counter.fetch_add(1, std::memory_order_relaxed);
      record.header.monotonic_time_ns = 100;
      return record.header.sequence_number != 0 && queue->TryPush(record);
    }
    void Holds(const NativeHeld kind, const bool holds) {
      queue->SayHeld(kind, [holds] { return holds; }, [] { return true; });
    }
  };
  const auto open = [&](const bool asks = true) {
    events.clear();
    auto page = std::make_unique<Page>();
    page->host = std::make_unique<reb::NativeProbeHost>(session, 1);
    page->host->BindClient({&page->client});
    page->Bind();
    if (asks)
      page->Ask();
    return page;
  };
  const auto is_loss = [](const NativeProbeEvent& event, const std::string_view reason,
                          const NativeProbeCategory category, const std::uint32_t pid,
                          const std::uint64_t sequence) {
    return event.header.type == NativeProbeType::kGap && event.header.category == category &&
           event.header.process_id == pid && event.header.sequence_number == sequence &&
           event.header.session_id == kSession && event.header.monotonic_time_ns < 200 &&
           std::equal(reason.begin(), reason.end(), event.inline_payload.begin(),
                      event.inline_payload.begin() + event.header.payload_size,
                      [](const char text, const std::byte stored) {
                        return static_cast<std::byte>(text) == stored;
                      });
  };
  constexpr std::string_view kReads = "native_script_cookie_reads_unwritten";
  constexpr std::string_view kSteps = "native_vm_step_counts_unwritten";
  constexpr std::string_view kReasons = "native_gap_reasons_unwritten";

  // A page that holds nothing costs nothing: it is neither asked nor waited for,
  // and its stream ends where it stands.
  {
    auto page = open();
    Check(page->Record(), "A record from before the end");
    Check(!page->host->AwaitsLastCounts() && page->answers.empty(),
          "A renderer that holds nothing is not asked");
    Check(!page->Record(), "Its stream ended there");
    page->host->Disable(NativeStreamEndReason::kBrowserShutdown);
    Check(events.size() == 2 && events[0].header.sequence_number == 1 &&
              IsStreamEnd(events[1], NativeStreamEndReason::kBrowserShutdown, 1, 1, 0, 0, 0, 123),
          "Its records are stored, and no gap is claimed");
    Check(page->answers == std::vector<bool>{false}, "Its ask is answered with the end");
  }

  // A page that holds something is asked once while its queue is open and
  // drained. The queue closes with the last count, so nothing is held anew.
  {
    auto page = open();
    page->Ask();
    Check(page->answers == std::vector<bool>{false}, "A newer ask replaces the one before it");
    Check(page->Record(), "A record from before the end");
    page->Holds(NativeHeld::kCookieReads, true);
    page->Holds(NativeHeld::kSteps, true);
    Check(page->host->AwaitsLastCounts() && page->answers == std::vector<bool>({false, true}) &&
              events.size() == 1,
          "The renderer is told to write its counts, and its queue is kept drained");
    Check(page->Record(), "One of two counts");
    page->Holds(NativeHeld::kCookieReads, false);
    Check(page->host->AwaitsLastCounts() && events.size() == 2 && page->answers.size() == 2,
          "The wait goes on for the other, and asks no second time");
    Check(page->Record(), "The last count");
    page->Holds(NativeHeld::kSteps, false);
    Check(!page->host->AwaitsLastCounts() && !page->host->AwaitsLastCounts() && !page->Record(),
          "The stream ends once nothing is held");
    page->Holds(NativeHeld::kCookieReads, true);
    page->host->Disable(NativeStreamEndReason::kBrowserShutdown);
    Check(events.size() == 4 &&
              IsStreamEnd(events[3], NativeStreamEndReason::kBrowserShutdown, 1, 3, 0, 0, 0, 123),
          "Both counts are stored records of the stream, and nothing is named as lost");
  }

  // The process ends after its counts were written: the same stream, ended by
  // the exit.
  {
    auto page = open();
    Check(page->Record(), "A record from before the end");
    page->Holds(NativeHeld::kReasons, true);
    Check(page->host->AwaitsLastCounts() && page->Record(), "The reason is written");
    page->Holds(NativeHeld::kReasons, false);
    Check(!page->host->AwaitsLastCounts(), "Nothing more is waited for");
    reb::NativeProbeHost::FinishAfterExit(std::move(page->host));
    Check(events.size() == 3 &&
              IsStreamEnd(events[2], NativeStreamEndReason::kProcessExit, 1, 2, 0, 0, 0, 123),
          "A page process that was asked first loses nothing by its end");
  }

  // What is still held when the queue closes is lost, whatever closed it: a
  // killed process, a wait that ran out, a renderer that never asked, a new
  // configuration, the deadline. One gap for each kind says so, in the page's
  // own stream and before its end record.
  struct End {
    const char* what;
    NativeStreamEndReason reason;
    std::function<void(Page&)> run;
  };
  const End ends[] = {
      {"a killed process", NativeStreamEndReason::kProcessExit,
       [](Page& page) { reb::NativeProbeHost::FinishAfterExit(std::move(page.host)); }},
      {"a wait that ran out", NativeStreamEndReason::kProcessExit,
       [](Page& page) {
         for (int poll = 0; poll < 3; ++poll)
           Check(page.host->AwaitsLastCounts(), "The renderer does not answer");
         reb::NativeProbeHost::FinishAfterExit(std::move(page.host));
       }},
      {"a stop that waited in vain", NativeStreamEndReason::kBrowserShutdown,
       [](Page& page) {
         Check(page.host->AwaitsLastCounts(), "The renderer does not answer");
         page.host->Disable(NativeStreamEndReason::kBrowserShutdown);
       }},
      {"a new configuration", NativeStreamEndReason::kReconfigured,
       [](Page& page) { page.host->Configure(kSession, kMask, 200, false, true); }},
      {"the deadline", NativeStreamEndReason::kSessionExpired,
       [](Page& page) {
         base::test_now_ns = 100'000;
         page.host->Disable(NativeStreamEndReason::kSessionExpired);
         base::test_now_ns = 100;
       }},
  };
  for (const End& end : ends) {
    auto page = open();
    Check(page->Record() && page->Record(), "Two records from before the end");
    page->Holds(NativeHeld::kCookieReads, true);
    page->Holds(NativeHeld::kReasons, true);
    end.run(*page);
    Check(events.size() == 5 && is_loss(events[2], kReads, NativeProbeCategory::kNetwork, 123, 2) &&
              is_loss(events[3], kReasons, NativeProbeCategory::kVm, 123, 2) &&
              IsStreamEnd(events[4], end.reason, 1, 2, 0, 0, 0, 123),
          end.what);
  }

  // A renderer whose ask has not arrived cannot be told, so no one waits.
  {
    auto page = open(/*asks=*/false);
    Check(page->Record(), "A record from before the end");
    page->Holds(NativeHeld::kSteps, true);
    Check(!page->host->AwaitsLastCounts() && !page->Record(), "It is not waited for");
    page->host->Disable(NativeStreamEndReason::kBrowserShutdown);
    Check(events.size() == 3 && is_loss(events[1], kSteps, NativeProbeCategory::kVm, 123, 1),
          "What it held is named");
    page->Ask();
    Check(page->answers == std::vector<bool>{false}, "A stream that ended has no more counts");
    Check(!page->host->AwaitsLastCounts(), "A host without a queue waits for nothing");
  }

  // The word stays as the close found it: a page thread whose count the closed
  // queue refused holds nothing any more, and the count is lost all the same.
  {
    auto page = open();
    Check(page->Record(), "A record from before the end");
    page->Holds(NativeHeld::kSteps, true);
    page->queue->Close();
    page->Holds(NativeHeld::kSteps, false);
    page->host->Disable(NativeStreamEndReason::kCleanStop);
    Check(events.size() == 3 && is_loss(events[1], kSteps, NativeProbeCategory::kVm, 123, 1) &&
              IsStreamEnd(events[2], NativeStreamEndReason::kCleanStop, 1, 1, 0, 0, 0, 123),
          "A count that the closed queue refused is named");
  }

  // The word is a claim: any value makes at most one gap for each known kind,
  // in a category of the session, and only in a session.
  {
    session.mask = reb::NativeProbeCategoryMask(NativeProbeCategory::kArtifact);
    auto page = open();
    page->queue->SayHeld(static_cast<NativeHeld>(9), [] { return true; }, [] { return true; });
    for (const auto& loss : reb::kNativeHeldLosses)
      page->Holds(loss.held, true);
    base::test_now_ns = 100'000;
    page->host->Disable(NativeStreamEndReason::kSessionExpired);
    base::test_now_ns = 100;
    session.mask = kMask;
    Check(events.size() == 4, "One gap for each kind the browser knows");
    std::size_t at = 0;
    for (const auto& reason : {kReads, kSteps, kReasons}) {
      // Nothing of the stream was stored, so the browser's own stream has it.
      Check(is_loss(events[at], reason, NativeProbeCategory::kArtifact, 42,
                    events[at].header.sequence_number) &&
                events[at].header.sequence_number > 1'000,
            "Each has its reason, a category of the session and a time before its limit");
      ++at;
    }
  }
  {
    auto page = open();
    page->Holds(NativeHeld::kSteps, true);
    session.active = false;
    page->host->Disable(NativeStreamEndReason::kCleanStop);
    session.active = true;
    Check(events.empty(), "A session that is over gets no gap");
  }
  {
    auto page = open();
    page->Holds(NativeHeld::kSteps, true);
    content::ChildProcessSecurityPolicy::GetInstance()->webui.insert(1);
    page->host->Disable(NativeStreamEndReason::kCleanStop);
    content::ChildProcessSecurityPolicy::GetInstance()->webui.clear();
    Check(events.empty(), "A page of the browser's own is no part of the session, nor is its loss");
  }

  // A row of closing pages shares one bound of a second.
  {
    reb::NativeEndingWait wait;
    std::uint64_t now = 7'000'000'000;
    std::uint64_t allowed = 0;
    std::vector<std::uint64_t> each;
    for (int page = 0; page < 5; ++page) {
      each.push_back(wait.Allowed(now) / 1'000'000);
      allowed += each.back();
      wait.Spend(each.back() * 1'000'000);
      now += each.back() * 1'000'000;
    }
    Check(each == std::vector<std::uint64_t>({100, 100, 50, 0, 0}) && allowed == 250,
          "Pages that do not answer hold the browser up for 100 ms each and 250 ms in all");
    Check(wait.Allowed(7'999'999'999) == 0 && wait.Allowed(8'000'000'000) == 100'000'000,
          "The next second has its own");
    wait.Spend(5'000'000'000);
    Check(wait.Allowed(8'500'000'000) == 0, "A wait that overran leaves nothing, not less");
  }

  session.active = false;
  session.emitted = {};
  std::cout << "PASS production NativeProbeHost asks a renderer for what it holds before its "
               "stream ends, closes the queue with the last of it, and names what went with a "
               "process that was killed or did not answer\n";
}
