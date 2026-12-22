// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// The production NativeProbeHost's part in a complete recording: which
// renderers get ring files, how many, and when they go back. The recorder
// service itself is the fake relay in chromium_stubs.h; the real relay and
// recorder are checked by the native probe admission check. Included by
// probe_host_test.h after RecordingProbeClient.
#pragma once

void NativeProbeHostRecordingRings() {
  record_corpus = false;
  auto& session = reb::NativeProbeSession::Get();
  auto& relay = reb::NativeRecordingRelay::Get();
  session.active = true;
  session.id = kSession;
  session.mask = kMask;
  session.expires = 200;
  session.emitted = [](const NativeProbeEvent& event) { Emit(event); };
  session.named_gaps.clear();
  Configure(kSession, kMask);

  const auto granted = [](const RecordingProbeClient& client) {
    std::size_t total = 0;
    for (const auto& grant : client.ring_grants) {
      total += grant.rings;
    }
    return total;
  };
  const auto gaps_named = [&](const std::string& reason) {
    return std::count_if(
        session.named_gaps.begin(), session.named_gaps.end(), [&](const auto& gap) {
          return gap.first == reb::NativeProbeCategory::kArtifact && gap.second == reason;
        });
  };
  const auto recording_gaps = [&] { return gaps_named("recording_rings_unavailable"); };
  // A renderer's requests are spaced by the host against the monotonic clock,
  // which stands still in this harness. `ask` sets it one interval past the last
  // ask (or leaves it where it was) for the length of the call.
  const std::int64_t clock_before = base::test_now_ns;
  std::int64_t clock_now = clock_before;
  constexpr std::int64_t kInterval = 50'000'000;
  const auto ask = [&](reb::NativeProbeHost& host, const std::uint32_t count,
                       const bool after_interval = true) {
    if (after_interval) {
      clock_now += kInterval + 10'000'000;
    }
    base::test_now_ns = clock_now;
    host.RequestRecordingRings(count);
    base::test_now_ns = clock_before;
  };
  auto& runner = *base::SequencedTaskRunner::GetCurrentDefault();

  // An ordinary session never asks the recorder for anything.
  session.recording = false;
  relay.Reset(1000);
  {
    RecordingProbeClient client;
    reb::NativeProbeHost host(session, 1);
    host.BindClient({&client});
    host.RequestRecordingRings(4);
    Check(!client.recording && client.ring_grants.empty() && relay.calls.empty(),
          "A session that is not a complete recording asks for no rings");
  }
  Check(relay.released.empty(), "A host that held no rings gives none back");

  // A complete recording sends one main ring and fifteen worker rings right
  // behind Configure, and only once.
  session.recording = true;
  relay.Reset(1000);
  {
    RecordingProbeClient client;
    auto host = std::make_unique<reb::NativeProbeHost>(session, 1);
    host->BindClient({&client});
    Check(client.recording && client.ring_grants.size() == 1 &&
              client.ring_grants[0].session_id == kSession && granted(client) == 16 &&
              relay.calls.size() == 1 && relay.calls[0].owner == 1 &&
              relay.calls[0].main_rings == 1 && relay.calls[0].worker_rings == 15,
          "A complete recording sends the renderer its first sixteen rings with Configure");
    Check(relay.events == std::vector<std::string>{"announce:1", "grant:1"},
          "The recorder is told of the renderer before the first request for its rings");
    host->Configure(kSession, kMask, 200, false, false);
    Check(relay.calls.size() == 1 && granted(client) == 16 && relay.announced.size() == 1,
          "A second configuration of a renderer that holds rings asks for no more and "
          "announces nothing again");

    // The renderer asks for more as it runs low: a size, never a file.
    ask(*host, 0);
    Check(relay.calls.size() == 1, "A request for no rings is ignored");
    ask(*host, 8);
    Check(relay.calls.size() == 2 && relay.calls[1].main_rings == 0 &&
              relay.calls[1].worker_rings == 8 && granted(client) == 24,
          "A renderer's request for eight rings gets eight worker rings");
    ask(*host, 1000);
    Check(relay.calls.size() == 3 && relay.calls[2].worker_rings == 15 && granted(client) == 39,
          "A request for more than the limit per request is cut to fifteen");
    // The renderer keeps asking: it stops at 256 rings in all.
    session.named_gaps.clear();
    for (int round = 0; round < 40; ++round) {
      ask(*host, 15);
    }
    Check(granted(client) == 256, "A renderer is never sent more than 256 rings");
    const auto calls = relay.calls.size();
    ask(*host, 1);
    ask(*host, 1);
    Check(relay.calls.size() == calls && granted(client) == 256,
          "A request past the limit asks the recorder for nothing");
    Check(gaps_named("recording_ring_limit_reached") == 1,
          "and says once, in the browser's own events, that the limit was reached");
    Check(relay.released.empty(), "A renderer that is still running keeps its rings");
    host.reset();
    Check(relay.released == std::vector<std::uint64_t>{1},
          "A host that goes away gives its rings back once, under its own name");
  }

  // A renderer that asks again before the interval has passed is not asked for
  // again at once: its requests are joined into one that is sent when the
  // interval is over, and none is dropped.
  relay.Reset(1000);
  {
    RecordingProbeClient client;
    auto host = std::make_unique<reb::NativeProbeHost>(session, 5);
    host->BindClient({&client});
    runner.tasks.clear();
    ask(*host, 4);
    Check(relay.calls.size() == 2 && relay.calls[1].worker_rings == 4 && runner.tasks.empty(),
          "A renderer's first request is sent at once");
    ask(*host, 3, false);
    ask(*host, 6, false);
    Check(relay.calls.size() == 2 && runner.tasks.size() == 1 && runner.tasks[0].first > 0 &&
              runner.tasks[0].first <= kInterval,
          "Requests within the interval wait for one task, which is posted once");
    base::test_now_ns = clock_now + kInterval;
    runner.tasks.back().second();
    base::test_now_ns = clock_before;
    Check(relay.calls.size() == 3 && relay.calls[2].worker_rings == 6 && granted(client) == 26,
          "The joined request is sent once, for the largest count asked");
    ask(*host, 2, false);
    Check(runner.tasks.size() == 2, "A request after that waits for its own task");
    host.reset();
    const auto calls = relay.calls.size();
    runner.tasks.back().second();
    Check(relay.calls.size() == calls, "A task that outlives its host asks for nothing");
    runner.tasks.clear();
  }

  // A renderer that ended before its host was destroyed gives them back then,
  // and the destructor does not give them back a second time.
  relay.Reset(1000);
  {
    RecordingProbeClient client;
    auto host = std::make_unique<reb::NativeProbeHost>(session, 7);
    host->BindClient({&client});
    Check(granted(client) == 16, "A second renderer holds its own sixteen rings");
    reb::NativeProbeHost::FinishAfterExit(std::move(host));
    Check(relay.released == std::vector<std::uint64_t>{7} && relay.released_unused.empty(),
          "A renderer that exited gives its rings back exactly once, and one the browser no "
          "longer knows is not called unused");
  }

  // The browser's spare renderer: it never got a page, and the recorder is told.
  auto& process = content::RenderProcessHost::Instance();
  for (const bool unused : {true, false}) {
    relay.Reset(1000);
    process.unused = unused;
    RecordingProbeClient client;
    auto host = std::make_unique<reb::NativeProbeHost>(session, process.id);
    host->BindClient({&client});
    host->ReleaseRecordingRings();
    Check(relay.released.size() == 1 && relay.released_unused.size() == (unused ? 1 : 0),
          unused ? "A renderer that never got a page is released as unused"
                 : "A renderer that got a page is not released as unused");
    host->ReleaseRecordingRings();
    host.reset();
    Check(relay.released.size() == 1, "and only once, also when the session ended before it did");
  }
  process.unused = false;

  // A recorder that has fewer rings than asked, or none, is a visible gap
  // once per renderer, never a silent shortfall.
  relay.Reset(5);
  session.named_gaps.clear();
  {
    RecordingProbeClient client;
    auto host = std::make_unique<reb::NativeProbeHost>(session, 3);
    host->BindClient({&client});
    Check(granted(client) == 5 && recording_gaps() == 1,
          "A short grant is sent and counted as one named gap on a category the recording needs");
    relay.Reset(0);
    ask(*host, 4);
    Check(granted(client) == 5 && recording_gaps() == 1,
          "A second shortfall on the same renderer does not repeat the gap");
    host.reset();
    Check(relay.released == std::vector<std::uint64_t>{3},
          "A renderer that held only some of its rings gives those back");
  }

  relay.Reset(0);
  session.named_gaps.clear();
  {
    RecordingProbeClient client;
    auto host = std::make_unique<reb::NativeProbeHost>(session, 4);
    host->BindClient({&client});
    Check(client.ring_grants.empty() && recording_gaps() == 1 && relay.calls.size() == 1,
          "A recorder that grants nothing leaves one gap and sends no empty grant");
    host->RequestRecordingRings(4);
    Check(relay.calls.size() == 1 && client.ring_grants.empty(),
          "A renderer that holds no rings cannot ask for more");
    // The next configuration asks again: the recorder may be back.
    relay.Reset(100);
    host->Configure(kSession, kMask, 200, false, false);
    Check(relay.calls.size() == 1 && granted(client) == 16 && recording_gaps() == 1,
          "A later configuration asks again, and the gap is not repeated");
    host.reset();
    Check(relay.released == std::vector<std::uint64_t>{4}, "Those rings go back at the end");
  }
  // A recorder that did not list the renderer is a visible gap even when it
  // grants the rings; the renderer is still released at its end.
  relay.Reset(100);
  relay.announce_ok = false;
  session.named_gaps.clear();
  {
    RecordingProbeClient client;
    auto host = std::make_unique<reb::NativeProbeHost>(session, 8);
    host->BindClient({&client});
    Check(recording_gaps() == 1 && granted(client) == 16 &&
              relay.events == std::vector<std::string>{"announce:8", "grant:8"},
          "A recorder that does not list a renderer leaves one gap, and the rings are "
          "still asked for");
    relay.announce_ok = true;
    host->Configure(kSession, kMask, 200, false, false);
    Check(recording_gaps() == 1 && relay.announced.size() == 1,
          "The announce is made once, and its gap is not repeated");
    host.reset();
    Check(relay.released == std::vector<std::uint64_t>{8}, "and it is released at its end");
  }

  // A renderer the recorder granted nothing is released too: the recorder keeps
  // the reason of a process that ended without a ring.
  relay.Reset(0);
  session.named_gaps.clear();
  {
    RecordingProbeClient client;
    auto host = std::make_unique<reb::NativeProbeHost>(session, 9);
    host->BindClient({&client});
    Check(client.ring_grants.empty() && relay.released.empty(),
          "A renderer without rings is not released while it runs");
    host.reset();
    Check(relay.released == std::vector<std::uint64_t>{9},
          "A renderer that was announced and granted nothing is released at its end");
  }
  base::test_now_ns = clock_before;
  runner.tasks.clear();
  relay.Reset(0);
  session.recording = false;
  session.named_gaps.clear();
  std::cout << "PASS production NativeProbeHost complete-recording rings: none outside the mode, "
               "announced before the first grant, sixteen with Configure, requests spaced and "
               "joined, cut to fifteen and 256 in all with the limit named, a visible gap for a "
               "short, refused or unlisted renderer, and every renderer released once\n";
}
