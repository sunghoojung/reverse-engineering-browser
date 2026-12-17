// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// The renderer half of the complete recording: the real recording sink
// (renderer/native_recording_sink.cc) and the transport hooks around it, over
// ring files the test makes as the recorder service makes them and isolates
// that write with the real V8 stream writer (recording_v8_shim.cc). The test
// plays the recorder by reading the ring files; the recorder process itself is
// checked by `make check` (recording-transport-test).
//
// Rings a test grants are all claimed by the end of it: the sink never frees
// one, so a ring left free would belong to a later test's thread.

#pragma once

#ifdef NDEBUG
#error "These checks run their effects inside assert: build without NDEBUG."
#endif

#include <fcntl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

#include <chrono>
#include <filesystem>
#include <memory>

#include "brave/components/reverse_engineering_browser/common/native_recording_ring.h"
#include "brave/components/reverse_engineering_browser/renderer/native_recording_sink.h"
#include "recording_test_support.hpp"
#include "recording_v8_shim.h"
#include "v8/include/v8-native-recording.h"

namespace {
namespace recording_tests {

namespace rec = reb::recording;
using reb::NativeRecording;
using reb::NativeRecordingThreadKind;
using Words = std::vector<std::uint64_t>;

constexpr std::uint64_t kRecordingSession = 91;
constexpr std::uint8_t kEventRecord = 0x03;
constexpr std::uint8_t kStreamBeginRecord = 0x01;
constexpr std::uint8_t kStreamEndRecord = 0x08;
constexpr std::uint8_t kJsFunctionRecord = 0x10;

// A ring file as the recorder makes it: a zeroed file with the recorder's part
// of the header filled in. The test keeps its own mapping to read it.
class RingFile final {
 public:
  RingFile(const std::uint64_t capacity_words,
           const std::uint64_t number,
           const std::uint64_t session = kRecordingSession,
           const bool valid = true) {
    std::string path = (std::filesystem::temp_directory_path() / "reb-ring-XXXXXX").string();
    descriptor_ = ::mkstemp(path.data());
    assert(descriptor_ >= 0);
    ::unlink(path.c_str());
    const std::uint64_t bytes = rec::RingView::FileBytes(capacity_words);
    const int sized = ::ftruncate(descriptor_, static_cast<off_t>(bytes));
    assert(sized == 0);
    void* const base = ::mmap(nullptr, bytes, PROT_READ | PROT_WRITE, MAP_SHARED, descriptor_, 0);
    assert(base != MAP_FAILED);
    if (valid) {
      rec::RingView::Initialize(base, capacity_words, number, session, rec::RingClockNs());
    }
    ::munmap(base, bytes);
    if (valid) {
      const bool mapped = mapped_.Map(descriptor_);
      assert(mapped);
    }
  }
  RingFile(const RingFile&) = delete;
  RingFile& operator=(const RingFile&) = delete;
  ~RingFile() { ::close(descriptor_); }

  // A descriptor for the browser to send, as a Mojo file handle carries one.
  base::File Grant() const { return base::File(::dup(descriptor_)); }
  rec::RingHeader& header() { return mapped_.view.header(); }

  // Every word the stream finished, as the recorder reads them.
  Words Finished() {
    const std::uint64_t finished = header().finished.load(std::memory_order_acquire);
    assert(finished <= mapped_.view.capacity());
    Words words;
    for (std::uint64_t index = 0; index < finished; ++index) {
      words.push_back(mapped_.view.Slot(index)->load(std::memory_order_acquire));
    }
    return words;
  }

  // Shrinks the file below its header, which a sink must refuse.
  void Truncate(const std::uint64_t bytes) {
    const int sized = ::ftruncate(descriptor_, static_cast<off_t>(bytes));
    assert(sized == 0);
  }

 private:
  int descriptor_ = -1;
  rec::test::MappedRing mapped_;
};

// One record of a stream.
struct StreamRecord {
  std::uint8_t kind = 0;
  std::uint64_t payload = 0;
  Words body;
};

// Splits a stream into its records. Branch words and JS entry words carry no
// record. A stream a thread gave up may end inside a record, which has no
// record here; any other stream must not.
std::vector<StreamRecord> Records(const Words& words, const bool may_be_cut = false) {
  std::vector<StreamRecord> records;
  for (std::size_t at = 0; at < words.size();) {
    const std::uint64_t word = words[at++];
    if ((word >> 63) == 0 || ((word >> 62) & 1) != 0) {
      continue;
    }
    StreamRecord record;
    record.kind = static_cast<std::uint8_t>((word >> 56) & 0x3f);
    record.payload = word & ((std::uint64_t{1} << 48) - 1);
    const std::size_t count = (word >> 48) & 0xff;
    if (at + count > words.size()) {
      assert(may_be_cut);
      break;
    }
    record.body.assign(words.begin() + static_cast<std::ptrdiff_t>(at),
                       words.begin() + static_cast<std::ptrdiff_t>(at + count));
    at += count;
    records.push_back(std::move(record));
  }
  return records;
}

NativeProbeEvent EventNumber(const std::uint64_t number) {
  NativeProbeEvent event{};
  event.header.session_id = kRecordingSession;
  event.header.sequence_number = number;
  event.header.monotonic_time_ns = 1000 + number;
  return event;
}

// The 40 words one event takes in a stream.
Words EventWords(const NativeProbeEvent& event) {
  const auto words = std::bit_cast<std::array<std::uint64_t, 40>>(event);
  return Words(words.begin(), words.end());
}

// A configuration that keeps a complete recording, on a queue the test reads.
void ConfigureRecording(NativeProbeQueue& queue, const bool recording = true) {
  transport.Configure(kRecordingSession, reb::kAllNativeProbeCategoryMask, kForever, false,
                      {&queue, sizeof(queue)}, 0, {}, {}, {}, false, true, false, recording);
}

std::vector<std::uint32_t> RingRequests() {
  const std::lock_guard<std::mutex> hold(reb::mojom::NativeProbeHost::ring_request_lock);
  return reb::mojom::NativeProbeHost::ring_requests;
}

void Grant(const std::vector<RingFile*>& files) {
  std::vector<base::File> granted;
  for (RingFile* const file : files) {
    granted.push_back(file->Grant());
  }
  transport.GrantRecordingRings(kRecordingSession, std::move(granted));
}

// A renderer thread of the kind given: an isolate with its writer, attached to
// the sink as Blink attaches it, running `body`, then torn down. Joined before
// it returns.
template <typename Body>
void OnThread(const NativeRecordingThreadKind kind, Body body) {
  std::thread worker([&] {
    v8::Isolate* const isolate = reb_test::NewIsolate(true);
    NativeRecording::Get().AttachIsolate(isolate, kind);
    body(isolate);
    NativeRecording::Get().DetachIsolate(isolate);
    reb_test::DeleteIsolate(isolate);
  });
  worker.join();
}

template <typename Predicate>
bool WaitUntil(Predicate done, const std::chrono::milliseconds limit = std::chrono::seconds(5)) {
  const auto end = std::chrono::steady_clock::now() + limit;
  while (std::chrono::steady_clock::now() < end) {
    if (done()) {
      return true;
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(1));
  }
  return done();
}

// The first ring any thread of this process claims; unserved threads leave
// their count there.
std::unique_ptr<RingFile> first_claimed_ring;

// A renderer whose V8 is not recording holds none of the sink's state: it is a
// pool of a thousand pointers, and every renderer would carry it. The first
// event, a worker that starts, and a thread that ends make none of it.
void RecordingStateIsNotMadeWhereNothingRecords() {
  reb_test::SetRecordingFlag(false);
  assert(!NativeRecording::HasState());
  NativeProbeQueue queue;
  ConfigureRecording(queue, /*recording=*/false);
  NativeRecording::NoteEvent(EventNumber(1));
  NativeRecording::Get().NoteThreadKind(NativeRecordingThreadKind::kMain);
  OnThread(NativeRecordingThreadKind::kDedicatedWorker, [](v8::Isolate*) {});
  OnThread(NativeRecordingThreadKind::kMain, [](v8::Isolate*) {});
  const auto stats = NativeRecording::Get().stats();
  assert(stats.rings == 0 && stats.claimed == 0 && stats.unserved == 0 && stats.refused == 0);
  assert(!NativeRecording::HasState());
  transport.Disable();
  reb_test::SetRecordingFlag(true);
  std::cout << "PASS recording state: a renderer whose V8 does not record makes none of the "
               "sink's state\n";
}

// Rings reach the sink only in a configuration that keeps a complete
// recording, and a ring that is not this session's, not a ring or not whole is
// refused and counted, never mapped as one.
void RecordingRingsAreRefusedUnlessWhole() {
  reb_test::SetRecordingFlag(true);
  NativeProbeQueue queue;
  transport.Disable();
  RingFile good(1024, 1);
  const auto before = NativeRecording::Get().stats();

  Grant({&good});
  assert(NativeRecording::Get().stats().rings == before.rings);  // no configuration

  ConfigureRecording(queue, /*recording=*/false);
  Grant({&good});
  assert(NativeRecording::Get().stats().rings == before.rings);  // recording off

  ConfigureRecording(queue);
  RingFile other_session(1024, 2, kRecordingSession + 1);
  RingFile not_a_ring(1024, 3, kRecordingSession, /*valid=*/false);
  RingFile cut(1024, 4);
  cut.Truncate(rec::kRingHeaderBytes + 64);
  const auto at_start = NativeRecording::Get().stats();
  {
    std::vector<base::File> granted;
    granted.push_back(other_session.Grant());
    granted.push_back(not_a_ring.Grant());
    granted.push_back(cut.Grant());
    granted.emplace_back();  // a handle that did not arrive
    transport.GrantRecordingRings(kRecordingSession, std::move(granted));
  }
  const auto after = NativeRecording::Get().stats();
  assert(after.rings == at_start.rings);
  assert(after.refused == at_start.refused + 4);
  assert(good.header().process_id.load() == 0 && other_session.header().process_id.load() == 0);
  transport.Disable();
  std::cout << "PASS recording rings: refused outside a complete recording, and when another "
               "session's, not a ring, cut short or missing\n";
}

// The renderer's main thread and its workers claim a ring each, the main thread
// the largest and a worker the smallest; V8's own stream goes through it.
void RecordingStreamReachesItsRing() {
  reb_test::SetRecordingFlag(true);
  NativeProbeQueue queue;
  ConfigureRecording(queue);
  // A worker that starts before the browser's first grant arrives finds no ring,
  // and no thread of the process holds one to say so in. Its count waits, and is
  // written into the first ring a thread claims.
  const auto before_any_ring = NativeRecording::Get().stats();
  assert(before_any_ring.rings == 0 && before_any_ring.claimed == 0);
  OnThread(NativeRecordingThreadKind::kDedicatedWorker, [](v8::Isolate*) {});
  assert(NativeRecording::Get().stats().unserved == before_any_ring.unserved + 1);
  first_claimed_ring = std::make_unique<RingFile>(16384, 10);
  RingFile& big = *first_claimed_ring;
  Grant({&big});
  assert(big.header().unserved_threads.load() == 0);  // granted, not yet claimed by a thread
  const auto stats_before = NativeRecording::Get().stats();
  assert(stats_before.rings >= 1);

  v8::Isolate* const isolate = reb_test::NewIsolate(true);
  // What the isolate recorded before a ring existed is kept and moved in.
  const std::uint64_t early[] = {7, 8};
  v8::AppendNativeRecord(isolate, v8::NativeRecordKind::kJsFunction, 5, early, 2);
  NativeRecording::Get().AttachIsolate(isolate, NativeRecordingThreadKind::kMain);
  assert(big.header().process_id.load() != 0);
  assert(big.header().thread_kind.load() == static_cast<std::uint32_t>(rec::kThreadMain));
  assert(big.header().producer_state.load() == rec::kProducerWriting);
  assert(v8::IsNativeRecording(isolate));
  assert(big.header().unserved_threads.load() == 1);  // the worker that came first

  // The events a thread emits are copied into its stream, in order among the
  // decisions it recorded.
  NativeRecording::NoteEvent(EventNumber(1));
  const std::uint64_t late[] = {9};
  v8::AppendNativeRecord(isolate, v8::NativeRecordKind::kJsFunction, 6, late, 1);
  NativeRecording::NoteEvent(EventNumber(2));
  assert(NativeRecording::Get().stats().events_copied == stats_before.events_copied + 2);

  NativeRecording::Get().DetachIsolate(isolate);
  assert(big.header().producer_state.load() == rec::kProducerEnded);
  assert(big.header().discarded.load() == 0);
  assert(!v8::IsNativeRecording(isolate));
  const Words words = big.Finished();
  assert(words.size() == big.header().finished.load());
  const std::vector<StreamRecord> records = Records(words);
  assert(records.size() == 6);
  assert(records[0].kind == kStreamBeginRecord && records[0].body.size() == 4);
  assert(records[1].kind == kJsFunctionRecord && records[1].payload == 5 &&
         records[1].body == Words(early, early + 2));
  assert(records[2].kind == kEventRecord && records[2].body.size() == 40);
  assert(records[2].body == EventWords(EventNumber(1)));
  assert(records[3].kind == kJsFunctionRecord && records[3].payload == 6);
  assert(records[4].kind == kEventRecord && records[4].body == EventWords(EventNumber(2)));
  // V8 ends the stream with its own record: reason 1, the isolate is gone, and
  // the index of the record's own header.
  assert(records[5].kind == kStreamEndRecord && records[5].payload == 1);
  assert(records[5].body.size() == 1);
  reb_test::DeleteIsolate(isolate);
  transport.Disable();
  std::cout << "PASS recording stream: the main thread takes the ring, V8's own stream and the "
               "events it emits reach it in order, and detaching ends it\n";
}

// A thread that finds no ring leaves a count and asks once for more; the
// largest ring is for the main thread and the smallest for a worker.
void RecordingRingsGoToTheirThreads() {
  reb_test::SetRecordingFlag(true);
  NativeProbeQueue queue;
  ConfigureRecording(queue);
  RingFile small(2048, 20);
  RingFile large(8192, 21);
  RingFile middle(4096, 22);
  Grant({&small, &large, &middle});
  const std::size_t asked_before = RingRequests().size();
  const std::uint32_t unserved_before = first_claimed_ring->header().unserved_threads.load();

  OnThread(NativeRecordingThreadKind::kDedicatedWorker, [&](v8::Isolate*) {
    assert(small.header().process_id.load() != 0);
    assert(small.header().thread_kind.load() ==
           static_cast<std::uint32_t>(rec::kThreadDedicatedWorker));
    assert(large.header().process_id.load() == 0 && middle.header().process_id.load() == 0);
  });
  assert(small.header().producer_state.load() == rec::kProducerEnded);

  // A worker learns what it is after its isolate exists: the header follows.
  v8::Isolate* const main_isolate = reb_test::NewIsolate(true);
  NativeRecording::Get().AttachIsolate(main_isolate, NativeRecordingThreadKind::kMain);
  assert(large.header().process_id.load() != 0 && middle.header().process_id.load() == 0);
  NativeRecording::Get().NoteThreadKind(NativeRecordingThreadKind::kMain);
  assert(large.header().thread_kind.load() == static_cast<std::uint32_t>(rec::kThreadMain));
  NativeRecording::Get().DetachIsolate(main_isolate);
  reb_test::DeleteIsolate(main_isolate);

  OnThread(NativeRecordingThreadKind::kSharedWorker, [&](v8::Isolate*) {
    assert(middle.header().process_id.load() != 0);
    NativeRecording::Get().NoteThreadKind(NativeRecordingThreadKind::kServiceWorker);
    assert(middle.header().thread_kind.load() ==
           static_cast<std::uint32_t>(rec::kThreadServiceWorker));
  });

  // No ring is free now: two threads find none and say so once each, in the
  // first ring the process claimed; the browser is asked for more only once.
  const auto stats = NativeRecording::Get().stats();
  for (int thread = 0; thread < 2; ++thread) {
    OnThread(NativeRecordingThreadKind::kDedicatedWorker, [](v8::Isolate*) {});
  }
  assert(NativeRecording::Get().stats().unserved == stats.unserved + 2);
  assert(first_claimed_ring->header().unserved_threads.load() == unserved_before + 2);
  const std::vector<std::uint32_t> asked = RingRequests();
  assert(asked.size() == asked_before + 1);
  assert(asked.back() == 8);
  for (RingFile* const file : {&small, &large, &middle}) {
    assert(file->header().producer_state.load() == rec::kProducerEnded);
  }
  transport.Disable();
  std::cout << "PASS recording rings go to threads: main takes the largest, a worker the smallest, "
               "a thread with none is counted and the browser asked once\n";
}

// A ring the recorder retired (its process ID is 0xFFFFFFFF, set by the recorder
// when it freed a ring nobody had claimed) is not free, whatever else it holds:
// a thread that would take it finds none, is counted, and the ring is left as the
// recorder set it.
void RecordingRetiredRingIsNotClaimed() {
  reb_test::SetRecordingFlag(true);
  NativeProbeQueue queue;
  ConfigureRecording(queue);
  RingFile retired(4096, 30);
  RingFile free_ring(2048, 31);
  retired.header().process_id.store(rec::kProcessRetired);
  Grant({&retired, &free_ring});
  const std::uint32_t unserved_before = first_claimed_ring->header().unserved_threads.load();
  const auto stats = NativeRecording::Get().stats();
  // The retired ring is the larger one, which the main thread would take first: it
  // gets the other, and the worker after it finds none.
  v8::Isolate* const main_isolate = reb_test::NewIsolate(true);
  NativeRecording::Get().AttachIsolate(main_isolate, NativeRecordingThreadKind::kMain);
  assert(free_ring.header().process_id.load() != 0);
  NativeRecording::Get().DetachIsolate(main_isolate);
  reb_test::DeleteIsolate(main_isolate);
  OnThread(NativeRecordingThreadKind::kDedicatedWorker, [](v8::Isolate*) {});
  assert(retired.header().process_id.load() == rec::kProcessRetired);
  assert(retired.header().producer_state.load() == rec::kProducerFree);
  assert(retired.header().finished.load() == 0);
  assert(NativeRecording::Get().stats().unserved == stats.unserved + 1);
  assert(first_claimed_ring->header().unserved_threads.load() == unserved_before + 1);
  transport.Disable();
  std::cout << "PASS recording retired ring: a ring the recorder retired is never claimed, "
               "and a thread that finds only that is counted\n";
}

// One stream is one isolate. A second isolate on a thread that already has a
// stream cannot have one of its own, so it is counted like a thread that found
// no ring, and the first isolate's stream is left alone.
void RecordingSecondIsolateOnAThreadIsCounted() {
  reb_test::SetRecordingFlag(true);
  NativeProbeQueue queue;
  ConfigureRecording(queue);
  RingFile ring(4096, 35);
  Grant({&ring});
  const std::uint32_t unserved_before = first_claimed_ring->header().unserved_threads.load();
  const auto stats = NativeRecording::Get().stats();
  OnThread(NativeRecordingThreadKind::kDedicatedWorker, [&](v8::Isolate* first) {
    assert(ring.header().process_id.load() != 0 && v8::IsNativeRecording(first));
    v8::Isolate* const second = reb_test::NewIsolate(true);
    NativeRecording::Get().AttachIsolate(second, NativeRecordingThreadKind::kDedicatedWorker);
    // V8 started the second isolate's writer, which holds its words for a sink
    // and never gets one: whatever it appends goes nowhere, and V8 counts it.
    const std::uint64_t second_entry[] = {9};
    v8::AppendNativeRecord(second, v8::NativeRecordKind::kJsFunction, 99, second_entry, 1);
    assert(NativeRecording::Get().stats().unserved == stats.unserved + 1);
    assert(first_claimed_ring->header().unserved_threads.load() == unserved_before + 1);
    // The same isolate again is nothing, and the second one going away does not
    // end the first one's stream.
    NativeRecording::Get().AttachIsolate(first, NativeRecordingThreadKind::kDedicatedWorker);
    assert(NativeRecording::Get().stats().unserved == stats.unserved + 1);
    NativeRecording::Get().DetachIsolate(second);
    reb_test::DeleteIsolate(second);
    assert(ring.header().producer_state.load() == rec::kProducerWriting &&
           v8::IsNativeRecording(first));
    const std::uint64_t entry[] = {5};
    v8::AppendNativeRecord(first, v8::NativeRecordKind::kJsFunction, 3, entry, 1);
  });
  assert(ring.header().producer_state.load() == rec::kProducerEnded);
  bool recorded = false;
  for (const StreamRecord& record : Records(ring.Finished())) {
    recorded = recorded || (record.kind == kJsFunctionRecord && record.payload == 3);
    assert(!(record.kind == kJsFunctionRecord && record.payload == 99));
  }
  assert(recorded);
  transport.Disable();
  std::cout << "PASS recording second isolate: a thread's second isolate is counted as one that "
               "has no stream, and the first isolate's stream is untouched\n";
}

// A page waits for the recorder only while the session is a complete
// recording: a thread blocked for room gives up within a wait slice when the
// configuration ends, V8 counts what it could not store, and the ring says so.
void RecordingWaitEndsWithTheRecording() {
  reb_test::SetRecordingFlag(true);
  NativeProbeQueue queue;
  ConfigureRecording(queue);
  RingFile tiny(512, 30);
  Grant({&tiny});
  std::atomic<bool> finished_appending{false};
  std::thread worker([&] {
    v8::Isolate* const isolate = reb_test::NewIsolate(true);
    NativeRecording::Get().AttachIsolate(isolate, NativeRecordingThreadKind::kDedicatedWorker);
    Words payload(200, 0x1234);
    for (int record = 0; record < 20; ++record) {
      v8::AppendNativeRecord(isolate, v8::NativeRecordKind::kJsFunction, 1, payload.data(),
                             payload.size());
    }
    finished_appending = true;
    NativeRecording::Get().DetachIsolate(isolate);
    reb_test::DeleteIsolate(isolate);
  });
  // The ring is never drained: the thread waits for room in a complete recording.
  assert(WaitUntil([&] { return tiny.header().producer_waiting.load() != 0; }));
  assert(!finished_appending.load());
  std::this_thread::sleep_for(std::chrono::milliseconds(150));
  assert(!finished_appending.load() &&
         tiny.header().producer_state.load() == rec::kProducerWriting);
  // The recording ends: the wait ends at the next slice, with a give-up.
  const auto ended_at = std::chrono::steady_clock::now();
  transport.Disable();
  worker.join();
  assert(std::chrono::steady_clock::now() - ended_at < std::chrono::seconds(2));
  assert(tiny.header().producer_state.load() == rec::kProducerGaveUp);
  assert(tiny.header().discarded.load() > 0);
  const Words kept = tiny.Finished();
  assert(kept.size() <= 512 &&
         Records(kept, /*may_be_cut=*/true).front().kind == kStreamBeginRecord);
  std::cout << "PASS recording wait: a thread waits for room while the recording lasts, gives up "
               "within a slice when it ends, and the ring counts what V8 discarded\n";
}

// Events are copied before the queue takes them, so the copy survives a full
// queue, and a thread with no stream copies nothing.
void RecordingCopiesEventsBeforeTheQueue() {
  reb_test::SetRecordingFlag(true);
  NativeProbeQueue queue;
  ConfigureRecording(queue);
  RingFile ring(8192, 40);
  Grant({&ring});
  std::atomic<std::uint64_t> observed{0};
  v8::Isolate* const isolate = reb_test::NewIsolate(true);
  NativeRecording::Get().AttachIsolate(isolate, NativeRecordingThreadKind::kMain);
  assert(ring.header().process_id.load() != 0);

  for (int call = 0; call < 3; ++call) {
    observed = 0;
    Record(observed);
  }
  std::vector<NativeProbeEvent> queued;
  NativeProbeEvent event;
  while (queue.TryPop(event)) {
    queued.push_back(event);
  }
  assert(queued.size() == 3);
  // The queue is full: the event is dropped and counted, and still recorded.
  Fill(queue);
  const std::uint64_t dropped = queue.DroppedCount();
  observed = 0;
  Record(observed);
  assert(queue.DroppedCount() == dropped + 1);
  const auto copied = NativeRecording::Get().stats().events_copied;

  // Another thread has no stream: nothing is copied for it.
  std::thread other([&] {
    std::atomic<std::uint64_t> other_observed{0};
    Record(other_observed);
  });
  other.join();
  assert(NativeRecording::Get().stats().events_copied == copied);

  NativeRecording::Get().DetachIsolate(isolate);
  std::vector<StreamRecord> events;
  for (StreamRecord& record : Records(ring.Finished())) {
    if (record.kind == kEventRecord) {
      events.push_back(std::move(record));
    }
  }
  assert(events.size() == 4);
  for (std::size_t index = 0; index < queued.size(); ++index) {
    assert(events[index].body == EventWords(queued[index]));
  }
  reb_test::DeleteIsolate(isolate);
  transport.Disable();
  std::cout << "PASS recording events: copied in order before the queue, kept when the queue is "
               "full, and nothing is copied on a thread without a stream\n";
}

// V8 that refuses a stream leaves the ring abandoned and counted, and V8 that
// is not recording asks nothing of the sink.
void RecordingRefusalsAreVisible() {
  NativeProbeQueue queue;
  ConfigureRecording(queue);
  RingFile refused_ring(1024, 50);
  RingFile idle_ring(1024, 51);
  Grant({&refused_ring, &idle_ring});

  // An isolate created without --reb-recording has no stream to move.
  reb_test::SetRecordingFlag(true);
  const auto before = NativeRecording::Get().stats();
  std::thread worker([&] {
    v8::Isolate* const isolate = reb_test::NewIsolate(false);
    NativeRecording::Get().AttachIsolate(isolate, NativeRecordingThreadKind::kDedicatedWorker);
    NativeRecording::Get().DetachIsolate(isolate);
    reb_test::DeleteIsolate(isolate);
  });
  worker.join();
  assert(NativeRecording::Get().stats().refused == before.refused + 1);
  assert(refused_ring.header().process_id.load() != 0);
  assert(refused_ring.header().producer_state.load() == rec::kProducerGaveUp);
  assert(refused_ring.header().finished.load() == 0);

  // With the flag off, a thread never touches the ring.
  reb_test::SetRecordingFlag(false);
  OnThread(NativeRecordingThreadKind::kDedicatedWorker,
           [&](v8::Isolate*) { assert(idle_ring.header().process_id.load() == 0); });
  assert(idle_ring.header().process_id.load() == 0);
  reb_test::SetRecordingFlag(true);
  OnThread(NativeRecordingThreadKind::kDedicatedWorker, [&](v8::Isolate*) {});
  assert(idle_ring.header().producer_state.load() == rec::kProducerEnded);
  transport.Disable();
  std::cout << "PASS recording refusals: a stream V8 refuses abandons its ring and is counted; "
               "with V8's flag off no thread claims a ring\n";
}

}  // namespace recording_tests
}  // namespace
