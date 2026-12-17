// What a record may say about a text it did not send, and what a thread does
// when the browser has not returned the credit for one it did.
#pragma once

#include <chrono>
#include <cstdlib>
#include <functional>
#include <thread>

#include "compiled_script_tests.h"
#include "refused_compile_tests.h"
#include "wasm_module_record_tests.h"

namespace {
reb::CompiledScriptPayload LastScriptRecord() {
  for (auto event = compiled_events.rbegin(); event != compiled_events.rend(); ++event) {
    if (event->header.type == reb::NativeProbeType::kScriptCompiled) {
      reb::CompiledScriptPayload payload;
      assert(reb::DecodeCompiledScriptPayload(event->inline_payload, payload));
      return payload;
    }
  }
  assert(false);
  return {};
}
std::size_t GapsNamed(std::string_view reason) {
  return static_cast<std::size_t>(std::count_if(
      compiled_events.begin(), compiled_events.end(), [reason](const NativeProbeEvent& event) {
        return event.header.type == reb::NativeProbeType::kArtifactCaptureFailed &&
               PayloadText(event) == reason;
      }));
}
// A text that takes all the credit: one allocation for the whole run, read in
// place, because the sink admits any one text when none is held.
NativeCompiledScript CreditHog(std::uint32_t script_id) {
  static const std::vector<std::uint8_t> bytes(kCredit, 'b');
  auto script = CompiledScript(NativeCompiledScriptKind::kScript, script_id, ScriptBytes(1));
  script.lazy_source = nullptr;
  script.source = bytes;
  script.source_length = bytes.size();
  return script;
}
// The sink ends a wait by the clock it reads, which here is the fake clock that
// each sleep moves on, so a wait is measured on that clock and not on the wall
// clock of a runner that may be slow. While a scope is open a sleep costs no
// wall time, a hook may act at a reading of the clock (`at`, nanoseconds past
// the scope's start), and a thread that sleeps the clock more than `limit` past
// the start fails the run, so a wait that never ends cannot hang it.
class VirtualSleepScope final {
 public:
  explicit VirtualSleepScope(std::chrono::milliseconds limit,
                             std::function<void(std::int64_t)> hook = {})
      : start_ns_(base::test_now_ns.load()), hook_(std::move(hook)) {
    base::test_sleep_limit_ns.store(start_ns_ + std::chrono::nanoseconds(limit).count());
    base::test_sleep_hook = [this] {
      if (hook_) {
        hook_(base::test_now_ns.load() - start_ns_);
      }
    };
    base::test_sleep_virtual.store(true);
  }
  ~VirtualSleepScope() {
    base::test_sleep_virtual.store(false);
    base::test_sleep_hook = nullptr;
    base::test_sleep_limit_ns.store(0);
  }
  VirtualSleepScope(const VirtualSleepScope&) = delete;
  VirtualSleepScope& operator=(const VirtualSleepScope&) = delete;
  // How far the sink's clock has moved since the scope opened.
  std::chrono::milliseconds Elapsed() const {
    return std::chrono::duration_cast<std::chrono::milliseconds>(
        std::chrono::nanoseconds(base::test_now_ns.load() - start_ns_));
  }

 private:
  std::int64_t start_ns_;
  std::function<void(std::int64_t)> hook_;
};
// Records one text on another thread, as a worker's compile does, and says how
// long the sink waited on its own clock and what it was told.
struct ThreadedRecord final {
  std::uint8_t retention = 0;
  std::chrono::milliseconds waited{0};
};
// `limit` is the longest the thread may wait before the run is stopped; `hook`
// runs on the worker after each of its sleeps with the nanoseconds waited so far.
ThreadedRecord RecordOnWorker(std::uint32_t script_id,
                              std::span<const std::uint8_t> source,
                              std::function<void(std::int64_t)> hook = {},
                              std::chrono::milliseconds limit = std::chrono::seconds(10)) {
  ThreadedRecord result;
  VirtualSleepScope scope(limit, std::move(hook));
  std::thread worker([&] {
    base::test_thread_id = 2;
    sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, script_id, source));
  });
  worker.join();
  result.waited = scope.Elapsed();
  result.retention = RetentionOf(LastScriptRecord());
  return result;
}
}  // namespace

// `duplicate` names bytes the store holds. A text that was sent is stored only
// when the browser says so, so until then a repeat is sent again, a refused
// text is sent again, and an answer for nothing this renderer sent changes
// nothing.
void SourceDuplicateNeedsTheBrowsersAnswer() {
  ConfigureCompiledScripts(true);
  answer_compiled_sources_stored = false;
  const auto text = ScriptBytes(41);
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 700, text));
  assert(RetentionOf(LastScriptRecord()) == Value(Retention::kQueued));
  // Sent, not answered: the same text is sent again, not called a duplicate.
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 701, text));
  assert(RetentionOf(LastScriptRecord()) == Value(Retention::kQueued));
  assert(compiled_sources.size() == 2);
  // The first one is refused: nothing is stored yet.
  sink.SourceArtifactSettled(compiled_sources[0].creator_event_id, false);
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 702, text));
  assert(RetentionOf(LastScriptRecord()) == Value(Retention::kQueued));
  assert(compiled_sources.size() == 3);
  // An answer for a record this renderer never sent, or for one already
  // answered, is nothing.
  sink.SourceArtifactSettled(0xFFFFFFFFULL, true);
  sink.SourceArtifactSettled(compiled_sources[0].creator_event_id, true);
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 703, text));
  assert(RetentionOf(LastScriptRecord()) == Value(Retention::kQueued));
  assert(compiled_sources.size() == 4);
  // The second is stored: now a repeat is a duplicate and sends nothing.
  sink.SourceArtifactSettled(compiled_sources[1].creator_event_id, true);
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 704, text));
  assert(RetentionOf(LastScriptRecord()) == Value(Retention::kDuplicate));
  assert(compiled_sources.size() == 4);
  // Another text is not the stored one.
  const auto other = ScriptBytes(42);
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 705, other));
  assert(RetentionOf(LastScriptRecord()) == Value(Retention::kQueued));
  // A text the transport dropped is not waiting for an answer.
  refuse_compiled_sources = true;
  const auto dropped = ScriptBytes(43);
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 706, dropped));
  refuse_compiled_sources = false;
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 707, dropped));
  assert(RetentionOf(LastScriptRecord()) == Value(Retention::kQueued));
  // A new capture knows nothing the old one was told.
  ReconfigureCompiledScripts(true);
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 708, text));
  assert(RetentionOf(LastScriptRecord()) == Value(Retention::kQueued));
}

// A complete recording uses the same rule, so a module of 30 MiB is sent once,
// not every time, and is never called a duplicate before it is stored.
void SourceCompleteRecordingSendsAStoredTextOnce() {
  ConfigureCompiledScripts(true, true);
  answer_compiled_sources_stored = false;
  const auto text = ScriptBytes(51);
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 710, text));
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 711, text));
  assert(compiled_sources.size() == 2);
  assert(RetentionOf(LastScriptRecord()) == Value(Retention::kQueued));
  sink.SourceArtifactSettled(compiled_sources[0].creator_event_id, true);
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 712, text));
  assert(RetentionOf(LastScriptRecord()) == Value(Retention::kDuplicate));
  assert(compiled_sources.size() == 2);
}

// The table compares the whole digest, and never takes a slot another thread is
// writing for a match.
void SourceStoredTableComparesTheWholeDigest() {
  static reb::NativeStoredSources table;
  reb::NativeStoredSources::Digest a{};
  for (std::size_t i = 0; i < a.size(); ++i) {
    a[i] = static_cast<std::uint8_t>(i + 1);
  }
  assert(!table.IsStored(2, a));
  table.Sent(2, 9, a);
  assert(!table.IsStored(2, a));
  table.Stored(2, 9);
  assert(table.IsStored(2, a));
  // Same first word, so the same slot, and any later byte different.
  for (std::size_t i = 8; i < a.size(); ++i) {
    auto b = a;
    b[i] = static_cast<std::uint8_t>(b[i] ^ 0x80U);
    assert(!table.IsStored(2, b));
  }
  // Another configuration, and another answer for the same record.
  assert(!table.IsStored(4, a));
  table.Stored(2, 9);
  table.Forget(2, 9);
  assert(table.IsStored(2, a));
  // An answer under another generation is not this entry's.
  reb::NativeStoredSources::Digest c = a;
  c[31] = 0;
  table.Sent(2, 10, c);
  table.Stored(4, 10);
  assert(!table.IsStored(2, c) && !table.IsStored(4, c));
  table.Stored(2, 10);
  assert(table.IsStored(2, c));
}

// Writers, answers and readers at once: a digest nobody stored is never found.
void SourceStoredTableNeverClaimsAnUnstoredDigest() {
  static reb::NativeStoredSources table;
  std::atomic<bool> stop{false};
  std::atomic<std::uint64_t> false_claims{0};
  const auto digest_of = [](std::uint64_t value, std::uint8_t tail) {
    reb::NativeStoredSources::Digest digest{};
    for (std::size_t i = 0; i < 8; ++i) {
      digest[i] = static_cast<std::uint8_t>(value >> (8 * i));
    }
    digest[31] = tail;
    return digest;
  };
  std::vector<std::thread> threads;
  for (std::uint64_t writer = 0; writer < 3; ++writer) {
    threads.emplace_back([&, writer] {
      for (std::uint64_t i = 0; i < 20000; ++i) {
        // Only tail 7 is ever stored; the same first words are stored with it.
        const auto digest = digest_of(i % 64, 7);
        const std::uint64_t sequence = writer * 100000 + i;
        table.Sent(2, sequence, digest);
        table.Stored(2, sequence);
      }
    });
  }
  threads.emplace_back([&] {
    while (!stop.load()) {
      for (std::uint64_t i = 0; i < 64; ++i) {
        if (table.IsStored(2, digest_of(i, 9))) {
          false_claims.fetch_add(1);
        }
      }
    }
  });
  for (std::size_t i = 0; i + 1 < threads.size(); ++i) {
    threads[i].join();
  }
  stop.store(true);
  threads.back().join();
  assert(false_claims.load() == 0);
  // What was stored is found, in the end.
  assert(table.IsStored(2, digest_of(63, 7)) || table.IsStored(2, digest_of(0, 7)));
}

// In a complete recording a thread that is allowed to wait waits for the browser
// to return credit, and gets it, instead of dropping the text. The browser is
// played at a reading of the sink's clock, not at a wall-clock time, so a slow
// runner cannot return the credit before the thread started waiting or after
// the wait ended.
void SourceCompleteRecordingWaitsForCredit() {
  ConfigureCompiledScripts(true, true);
  answer_compiled_sources_stored = false;
  // One text takes all the credit: the harness holds it, as a browser that has
  // not copied it out yet does.
  sink.RecordCompiledScript(CreditHog(720));
  assert(RetentionOf(LastScriptRecord()) == Value(Retention::kQueued));
  constexpr std::int64_t kReturnsAfterNs = 50'000'000;
  bool returned = false;
  const auto text = ScriptBytes(61, 1000);
  const ThreadedRecord record = RecordOnWorker(721, text, [&](const std::int64_t waited_ns) {
    if (!returned && waited_ns >= kReturnsAfterNs) {
      returned = true;
      sink.ReleaseArtifactCredit(kCredit);
    }
  });
  assert(returned);
  assert(record.retention == Value(Retention::kQueued));
  // It waited until the credit came back, and no longer than that.
  assert(record.waited >= std::chrono::milliseconds(50));
  assert(record.waited < std::chrono::milliseconds(1000));
  assert(GapsNamed("compiled_script_source_backlog") == 0);
}

// The thread that handles the browser's answers is the one that returns credit,
// so it never waits. A passive session never waits either, and a configuration
// that ends the capture ends the wait. Not waiting is "the sink's clock did not
// move": the sink sleeps only to wait, so a thread that waited at all moves it.
void SourceNoWaitWhereItCouldNotEnd() {
  const auto text = ScriptBytes(62, 1000);
  const auto backlog = Value(Retention::kTransferBacklog);
  // The receiver thread, complete recording.
  ConfigureCompiledScripts(true, true);
  answer_compiled_sources_stored = false;
  sink.RecordCompiledScript(CreditHog(730));
  {
    VirtualSleepScope scope(std::chrono::seconds(10));
    sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 731, text));
    assert(scope.Elapsed() == std::chrono::milliseconds(0));
  }
  assert(RetentionOf(LastScriptRecord()) == backlog);
  assert(GapsNamed("compiled_script_source_backlog") == 1);
  // A worker in a passive session.
  ConfigureCompiledScripts(true, false);
  answer_compiled_sources_stored = false;
  sink.RecordCompiledScript(CreditHog(732));
  ThreadedRecord record = RecordOnWorker(733, text);
  assert(record.retention == backlog && record.waited == std::chrono::milliseconds(0));
  // A worker when the receiver thread is not known.
  ConfigureCompiledScripts(true, true);
  answer_compiled_sources_stored = false;
  sink.SetCreditReceiverThread(0);
  sink.RecordCompiledScript(CreditHog(734));
  record = RecordOnWorker(735, text);
  assert(record.retention == backlog && record.waited == std::chrono::milliseconds(0));
  sink.SetCreditReceiverThread(1);
  // A worker whose capture is replaced while it waits stops waiting. The
  // configuration is replaced at a reading of the sink's clock, on the waiting
  // thread, so the thread is certainly waiting when it happens.
  ConfigureCompiledScripts(true, true);
  answer_compiled_sources_stored = false;
  sink.RecordCompiledScript(CreditHog(736));
  bool replaced = false;
  record = RecordOnWorker(737, text, [&](const std::int64_t waited_ns) {
    if (!replaced && waited_ns >= 100'000'000) {
      replaced = true;
      ReconfigureCompiledScripts(true, false);
    }
  });
  assert(replaced);
  // The record belongs to the capture that ended, so none is made for it; what
  // matters is that the thread was not held for the whole wait.
  assert(record.waited >= std::chrono::milliseconds(100));
  assert(record.waited < std::chrono::milliseconds(1000));
}

// A browser that never returns the credit does not hold a thread forever, or
// for every text: one wait runs out, the session is told, and no thread waits
// again in that capture. The wait is the sink's, on its own clock, so the test
// asks for the whole of it and sets no wall-clock bound: a slow runner takes
// longer to get there and still gets there.
void SourceCreditWaitEndsAndSaysSo() {
  ConfigureCompiledScripts(true, true);
  answer_compiled_sources_stored = false;
  sink.RecordCompiledScript(CreditHog(740));
  const auto text = ScriptBytes(63, 1000);
  const std::chrono::milliseconds wait(reb::kNativeCompleteRecordingCreditWaitNs / 1'000'000);
  ThreadedRecord record = RecordOnWorker(741, text);
  assert(record.retention == Value(Retention::kTransferBacklog));
  // It waited the whole of the wait, and stopped at its end: the sink sleeps in
  // steps of 1 ms, so the end is within a few steps of it.
  assert(record.waited >= wait);
  assert(record.waited < wait + std::chrono::milliseconds(10));
  assert(GapsNamed("complete_recording_credit_wait_expired") == 1);
  record = RecordOnWorker(742, text);
  assert(record.retention == Value(Retention::kTransferBacklog));
  assert(record.waited == std::chrono::milliseconds(0));
  assert(GapsNamed("complete_recording_credit_wait_expired") == 1);
  // The next capture may wait again.
  ConfigureCompiledScripts(true, true);
  answer_compiled_sources_stored = false;
  sink.RecordCompiledScript(CreditHog(743));
  bool returned = false;
  record = RecordOnWorker(744, text, [&](const std::int64_t waited_ns) {
    if (!returned && waited_ns >= 100'000'000) {
      returned = true;
      sink.ReleaseArtifactCredit(kCredit);
    }
  });
  assert(returned);
  assert(record.retention == Value(Retention::kQueued));
}

// A page that retries the same refused text in a loop costs a few full reads,
// not one each: after four, the same thread's refusals of a text of that length
// and sample are recorded unread, and say so.
void RefusedRepeatedTextIsReadOnlyAFewTimes() {
  ConfigureCompiledScripts(true);
  CountingText same(std::u16string(40000, u'x'));
  const auto refuse = [&](CountingText& text) {
    const auto before = text.reads;
    sink.RecordCompiledScript(RefusedEvalOf(text, 5, 9));
    return text.reads - before;
  };
  for (int i = 0; i < 4; ++i) {
    assert(refuse(same) > 8);
    const auto payload = LastScriptRecord();
    assert(payload.flags == 0 && RetentionOf(payload) != Value(Retention::kUnavailable));
    assert(payload.source_length == 40000);
  }
  // From the fifth on: eight small reads of a sample, nothing else.
  for (int i = 0; i < 3; ++i) {
    assert(refuse(same) == 8);
    const auto payload = LastScriptRecord();
    assert((payload.flags & reb::kCompiledScriptFlagTextNotRead) != 0);
    assert(RetentionOf(payload) == Value(Retention::kUnavailable));
    assert(payload.source_length == 40000 && payload.lone_surrogate_count == 0);
    assert(std::all_of(payload.source_sha256.begin(), payload.source_sha256.end(),
                       [](std::byte b) { return b == std::byte{0}; }));
  }
  // Another text of the same length, told apart by its sample, is read again.
  CountingText other(std::u16string(40000, u'x'));
  other.text_[0] = u'y';
  assert(refuse(other) > 8);
  assert((LastScriptRecord().flags & reb::kCompiledScriptFlagTextNotRead) == 0);
  // A text that is short enough to be cheap is always read.
  CountingText shorter(std::u16string(30000, u'x'));
  for (int i = 0; i < 8; ++i) {
    // Read whole each time: eight chunks at least, never a sample.
    assert(refuse(shorter) >= 8);
    assert((LastScriptRecord().flags & reb::kCompiledScriptFlagTextNotRead) == 0);
  }
  // A complete recording reads every text, every time.
  ConfigureCompiledScripts(true, true);
  for (int i = 0; i < 10; ++i) {
    assert(refuse(same) > 8);
    const auto payload = LastScriptRecord();
    assert((payload.flags & reb::kCompiledScriptFlagTextNotRead) == 0);
    assert(payload.source_length == 40000);
  }
}

// A text too long for a V8 string never reaches V8, so Blink fills the record
// itself, for a classic script and for a module alike.
void OversizedScriptAndModuleAreRecords() {
  ConfigureCompiledScripts(true);
  CountingText text(std::u16string(100, u'a'));
  for (const auto kind : {NativeCompiledScriptKind::kScript, NativeCompiledScriptKind::kModule}) {
    NativeCompiledScript script;
    std::string attribute;
    reb::NativeFillOversizedScript(script, text, "https://owned.test/big.js", 3, 4,
                                   TestCompileFacts(), reb::NativeCompiledScriptOriginInfo{},
                                   attribute, kind);
    sink.RecordCompiledScript(script);
    const auto payload = LastScriptRecord();
    assert(payload.kind == static_cast<std::uint8_t>(kind));
    assert(payload.outcome == static_cast<std::uint8_t>(reb::CompiledScriptOutcome::kFailed));
    assert(payload.start_line == 3 && payload.start_column == 4 && payload.script_id == 0);
    assert(payload.source_length == 100);
  }
}

// Every number a source or module record takes ends as a record its stream
// carries or a count, and a stream the browser has ended issues none: the
// record is not made, no text is sent, the credit it would have held is not
// kept, and the closed queue counts the refused take.
void SourceRecordsTakeTheNumbersOfTheirStream() {
  ConfigureCompiledScripts(true);
  const auto first = std::make_unique<NativeProbeQueue>();
  sink.BindSequenceQueue(first.get());
  const std::uint64_t begin = first->FirstSequence();
  // A control: with the numbering open a text and a module each take one
  // number, carry it in their record and send their bytes.
  sink.RecordCompiledScript(CompiledScript(NativeCompiledScriptKind::kScript, 1, ScriptBytes(1)));
  sink.RecordCompiledScript(WasmReport(NativeCompiledScriptOrigin::kWasmCompile,
                                       NativeCompiledScriptOutcome::kCompiled, 30, ValidModule()));
  assert(compiled_events.size() == 2 && compiled_sources.size() == 2);
  assert(compiled_events[0].header.sequence_number == begin);
  assert(compiled_events[1].header.sequence_number == begin + 1);
  assert(first->NextSequence() == begin + 2 && first->ClosedTakes() == 0);
  sink.ReleaseArtifactCredit(std::numeric_limits<std::uint64_t>::max());

  // The browser ends the stream. Nothing is sent for the text that would have
  // held all the credit, nor for a module, and each take is counted once.
  const std::uint64_t at_close = first->Close();
  sink.RecordCompiledScript(CreditHog(2));
  sink.RecordCompiledScript(WasmReport(NativeCompiledScriptOrigin::kWasmCompile,
                                       NativeCompiledScriptOutcome::kSyntaxError, 0,
                                       MalformedModule(), "bad module"));
  assert(compiled_events.size() == 2 && compiled_sources.size() == 2);
  assert(first->ClosedTakes() == 2);
  // The refused takes moved the retired queue's own word, which is why the
  // next stream continues from the number the close returned and not from it.

  // The next stream continues from the number the close returned, and the
  // credit the refused text would have held was never kept: a text that takes
  // all of it is still sent.
  const auto second = std::make_unique<NativeProbeQueue>();
  second->SetStartHint(at_close);
  sink.BindSequenceQueue(second.get());
  assert(second->FirstSequence() == at_close);
  sink.RecordCompiledScript(CreditHog(3));
  assert(RetentionOf(LastScriptRecord()) == Value(Retention::kQueued));
  assert(compiled_events.back().header.sequence_number == at_close);
  assert(second->NextSequence() == at_close + 1 && second->ClosedTakes() == 0);
  sink.ForgetSequenceQueueForTesting();
  first->ReopenSequencesForTesting();
}
