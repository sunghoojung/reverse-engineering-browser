// How a session's deadline ends its streams (protocol/native-stream-end-v1.md,
// "What the browser writes"). The timer itself is armed by
// NativeProbeSession::StartSession, which only a Brave build compiles; what is
// checked here is the delay it asks for and the end record a stream writes
// when the session expires. Included by probe_host_test.h after
// probe_host_hostile_test.h.
#pragma once

void SessionDeadlineEndsStreams() {
  record_corpus = false;
  using reb::kNativeLongestExpiryTimerNs;
  using reb::NativeSessionExpiryDelayNs;
  Check(!NativeSessionExpiryDelayNs(100, 100) && !NativeSessionExpiryDelayNs(100, 50),
        "A deadline already past gets no timer");
  Check(NativeSessionExpiryDelayNs(100, 101) == 1U, "A deadline a nanosecond away gets its delay");
  Check(NativeSessionExpiryDelayNs(5'000'000'000ULL, 65'000'000'000ULL) == 60'000'000'000ULL,
        "A deadline a minute away waits a minute");
  Check(NativeSessionExpiryDelayNs(0, kNativeLongestExpiryTimerNs) == kNativeLongestExpiryTimerNs,
        "The longest deadline that gets a timer gets it");
  Check(!NativeSessionExpiryDelayNs(0, kNativeLongestExpiryTimerNs + 1) &&
            !NativeSessionExpiryDelayNs(1, std::numeric_limits<std::uint64_t>::max()),
        "A deadline too far off to be one is the no-deadline value and gets no timer");

  // A stream whose session expired ends with the reason the broker waits for,
  // after the session's time: the end record is the session's accounting, not
  // an observation.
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
  RecordingProbeClient client;
  reb::NativeProbeHost host(session, 1);
  host.BindClient({&client});
  auto mapping = client.region.Map();
  auto* const queue = static_cast<reb::NativeProbeQueue*>(mapping.memory());
  reb::NativeSequenceCounter counter;
  counter.Bind(queue);
  NativeProbeEvent record;
  record.header.category = reb::NativeProbeCategory::kVm;
  record.header.type = NativeProbeType::kApiCall;
  record.header.session_id = kSession;
  record.header.process_id = 123;
  record.header.thread_id = 7;
  record.header.sequence_number = counter.fetch_add(1, std::memory_order_relaxed);
  record.header.monotonic_time_ns = 100;
  Check(queue->TryPush(record), "The ring admits a record before the deadline");
  base::test_now_ns = 100'000;
  host.Disable(reb::NativeStreamEndReason::kSessionExpired);
  base::test_now_ns = 100;
  Check(events.size() == 2 && events[0].header.sequence_number == 1 &&
            IsStreamEnd(events[1], reb::NativeStreamEndReason::kSessionExpired, 1, 1, 0, 0, 0, 123),
        "A stream whose session expired publishes its records and ends as session_expired");
  session.active = false;
  session.emitted = {};
  std::cout << "PASS a session's deadline: the timer's delay is refused for a past or absent "
               "deadline, and a stream the expiry ends carries the session_expired reason\n";
}
