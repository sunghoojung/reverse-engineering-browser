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
  const auto recording_gaps = [&] {
    return std::count_if(session.named_gaps.begin(), session.named_gaps.end(), [](const auto& gap) {
      return gap.first == reb::NativeProbeCategory::kArtifact &&
             gap.second == "recording_rings_unavailable";
    });
  };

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
    host->Configure(kSession, kMask, 200, false, false);
    Check(relay.calls.size() == 1 && granted(client) == 16,
          "A second configuration of a renderer that holds rings asks for no more");

    // The renderer asks for more as it runs low: a size, never a file.
    host->RequestRecordingRings(0);
    Check(relay.calls.size() == 1, "A request for no rings is ignored");
    host->RequestRecordingRings(8);
    Check(relay.calls.size() == 2 && relay.calls[1].main_rings == 0 &&
              relay.calls[1].worker_rings == 8 && granted(client) == 24,
          "A renderer's request for eight rings gets eight worker rings");
    host->RequestRecordingRings(1000);
    Check(relay.calls.size() == 3 && relay.calls[2].worker_rings == 15 && granted(client) == 39,
          "A request for more than the limit per request is cut to fifteen");
    // The renderer keeps asking: it stops at 256 rings in all.
    for (int round = 0; round < 40; ++round) {
      host->RequestRecordingRings(15);
    }
    Check(granted(client) == 256, "A renderer is never sent more than 256 rings");
    const auto calls = relay.calls.size();
    host->RequestRecordingRings(1);
    Check(relay.calls.size() == calls && granted(client) == 256,
          "A request past the limit asks the recorder for nothing");
    Check(relay.released.empty(), "A renderer that is still running keeps its rings");
    host.reset();
    Check(relay.released == std::vector<std::uint64_t>{1},
          "A host that goes away gives its rings back once, under its own name");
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
    Check(relay.released == std::vector<std::uint64_t>{7},
          "A renderer that exited gives its rings back exactly once");
  }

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
    host->RequestRecordingRings(4);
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
  relay.Reset(0);
  session.recording = false;
  session.named_gaps.clear();
  std::cout << "PASS production NativeProbeHost complete-recording rings: none outside the mode, "
               "sixteen with Configure, requests cut to fifteen and 256 in all, a visible gap "
               "for a short or refused grant, and every ring set given back once\n";
}
