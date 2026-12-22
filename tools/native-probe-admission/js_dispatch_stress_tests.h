// Native JavaScript dispatch under real contention: threads that keep
// dispatching, short-lived ones that come and go, and sessions that are
// replaced and ended under all of them. `make sanitize` runs it alone under
// ThreadSanitizer and AddressSanitizer; js_dispatch_tests.h, whose threads run
// one at a time, says what each call does.
#pragma once

#include <deque>
#include <map>
#include <set>
#include <utility>

#include "js_dispatch_tests.h"

namespace {
// How long one wait of the stress may take before it is a hang, sanitizers and
// a loaded machine included.
inline constexpr std::chrono::seconds kJsStressPatience{120};

struct JsStressSession {
  // Kept until every thread has ended: a late writer may still hold it.
  std::unique_ptr<NativeProbeQueue> queue = std::make_unique<NativeProbeQueue>();
  std::vector<NativeProbeEvent> events;
  std::uint64_t epoch = 0;
  bool drained = false;
};

// One thread's life as a worker. It asks for the running configuration before
// each dispatch, and when that was replaced it goes on for a few dispatches with
// the ended one, as a dispatch that was under way would. Each record says which
// configuration it was made for.
void JsStressWorker(const int thread, const std::uint32_t rounds, const std::atomic<bool>& stop) {
  base::test_thread_id = thread;
  JsSiteTable copied{};
  std::uint64_t epoch = 0;
  unsigned late = 0;
  for (std::uint32_t n = 1; n <= rounds && !stop.load(std::memory_order_relaxed); ++n) {
    const auto current = sink.NativeJsDispatchEpoch();
    if (epoch == 0 || epoch == current || late == 8) {
      epoch = current;
      late = 0;
    } else if (current != 0) {
      ++late;
    }
    if (epoch == 0) {
      std::this_thread::yield();
      continue;
    }
    if (n % 64 == 1) {
      const auto count = sink.CopyNativeJsDispatchSites(epoch, copied);
      assert(count == 0 || (count == kJsSites.size() && std::ranges::equal(copied, kJsSites)));
      sink.NoteNativeJsDispatchStatus(epoch, 3,
                                      reb::NativeJsDispatchSiteStatus::kCompiledBeforeArming);
      sink.NoteNativeJsDispatchInputUnavailable(epoch, static_cast<std::uint64_t>(thread));
    }
    auto payload = JsPayload(n % 3, n);
    payload.realm = static_cast<std::uint8_t>(reb::NativeJsDispatchRealm::kDedicatedWorker);
    payload.owner_context_id = 8;
    payload.selector_low32 = static_cast<std::uint32_t>(epoch);
    sink.RecordNativeJsDispatch(epoch, static_cast<std::uint64_t>(thread), payload);
  }
}

// Every record of one ring is of its session, and what each thread left there
// is in order: ordinals only rise, each gap is there once, and every ordinal
// missing before a thread's last record is one the ring counted as dropped.
void CheckJsStressSession(const JsStressSession& session,
                          const std::uint64_t session_id,
                          std::set<int>& threads) {
  std::map<std::pair<std::uint32_t, std::uint8_t>, std::uint32_t> next;
  std::map<std::uint32_t, std::uint32_t> last_round;
  std::set<std::pair<std::uint32_t, std::string>> gaps;
  std::uint64_t missing = 0;
  for (const auto& event : session.events) {
    assert(event.header.session_id == session_id);
    const auto thread = event.header.thread_id;
    if (event.header.type == reb::NativeProbeType::kGap) {
      const bool fresh = gaps.emplace(thread, JsGapReason(event)).second;
      assert(fresh);
      continue;
    }
    const auto payload = JsDecoded(event);
    // Written under this session's configuration, not only stamped with it.
    assert(payload.selector_low32 == static_cast<std::uint32_t>(session.epoch));
    assert(event.header.frame_id == thread);
    auto& expected = next[{thread, payload.site_slot}];
    assert(payload.site_ordinal >= expected);
    missing += payload.site_ordinal - expected;
    expected = payload.site_ordinal + 1;
    auto& round = last_round[thread];
    assert(payload.activation_id > round);
    round = payload.activation_id;
    threads.insert(static_cast<int>(thread));
  }
  assert(!next.empty() && !gaps.empty());
  assert(missing <= session.queue->DroppedCount());
}

[[gnu::noinline]] void NativeJsDispatchThreads() {
  constexpr std::size_t kSessions = 12;
  constexpr std::uint64_t kFirstSession = 1000;
  constexpr int kSteady = 4;
  constexpr int kShortLived = 100;
  std::deque<JsStressSession> sessions(kSessions);
  for (std::size_t index = 0; index < kSessions; ++index) {
    // Two of three are read as they fill, one is left to fill up.
    sessions[index].drained = index % 3 != 1;
  }
  const auto pop_all = [](JsStressSession& session) {
    NativeProbeEvent event;
    while (session.queue->TryPop(event)) {
      session.events.push_back(event);
    }
  };

  std::atomic<bool> stop{false};
  std::atomic<std::size_t> reading{0};
  std::atomic<std::size_t> read{0};
  std::atomic<int> ended{0};
  std::vector<std::thread> threads;
  for (int thread = 1; thread <= kSteady; ++thread) {
    threads.emplace_back(
        [&, thread] { JsStressWorker(thread, std::numeric_limits<std::uint32_t>::max(), stop); });
  }
  // Workers that end: two always overlap, and each frees its counts at exit.
  threads.emplace_back([&] {
    std::deque<std::thread> alive;
    for (int next = kShortLived; !stop.load(); ++next) {
      alive.emplace_back([&, next] {
        JsStressWorker(next, 1 + static_cast<std::uint32_t>(next % 200), stop);
        ended.fetch_add(1);
      });
      if (alive.size() > 2) {
        alive.front().join();
        alive.pop_front();
      }
    }
    for (auto& thread : alive) {
      thread.join();
    }
  });
  // The browser's side of the ring, one consumer.
  threads.emplace_back([&] {
    while (!stop.load()) {
      auto& session = sessions[reading.load()];
      if (session.drained) {
        const auto before = session.events.size();
        pop_all(session);
        read.fetch_add(session.events.size() - before);
      }
      std::this_thread::yield();
    }
  });

  const auto wait = [](const auto& done) {
    const auto deadline = std::chrono::steady_clock::now() + kJsStressPatience;
    while (!done()) {
      assert(std::chrono::steady_clock::now() < deadline);
      std::this_thread::yield();
    }
  };
  for (std::size_t index = 0; index < kSessions; ++index) {
    auto& session = sessions[index];
    ConfigureJs(*session.queue, kFirstSession + index);
    session.epoch = sink.NativeJsDispatchEpoch();
    assert(session.epoch != 0);
    reading.store(index);
    const auto ended_before = ended.load();
    if (session.drained) {
      const auto before = read.load();
      wait([&] { return read.load() >= before + 2000 && ended.load() >= ended_before + 3; });
    } else {
      wait(
          [&] { return session.queue->DroppedCount() > 1000 && ended.load() >= ended_before + 3; });
    }
    // Every other session ends before the next begins; the rest are replaced.
    if (index % 2 == 0) {
      transport.Disable();
    }
  }
  transport.Disable();
  stop.store(true);
  for (auto& thread : threads) {
    thread.join();
  }

  std::set<int> seen;
  std::size_t records = 0;
  std::uint64_t dropped = 0;
  for (std::size_t index = 0; index < kSessions; ++index) {
    pop_all(sessions[index]);
    CheckJsStressSession(sessions[index], kFirstSession + index, seen);
    records += sessions[index].events.size();
    dropped += sessions[index].queue->DroppedCount();
  }
  assert(seen.size() > kSteady + 3 * kSessions / 2);
  std::cout << "PASS native JS dispatch threads: " << records << " records and gaps of "
            << seen.size() << " threads in " << kSessions << " sessions replaced or ended under "
            << "them, " << dropped << " dropped by full rings: every record in its session, "
            << "ordinals in order, no gap twice in a thread\n";
}
}  // namespace
