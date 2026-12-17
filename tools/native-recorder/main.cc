// Kills and ends the real recording stream writer at every store and word.
#include <algorithm>
#include <bit>
#include <cstdint>
#include <cstdio>
#include <iterator>
#include <random>
#include <vector>

#include "src/execution/reb-recorder.h"
#include "v8_stubs.h"

namespace {

using reb_test::g_kill_after;
using reb_test::g_stores;
using Recorder = v8::internal::RebRecorder;
using Cursor = v8::internal::RebRecordingCursor;
using Kind = v8::NativeRecordKind;
using Word = reb_test::atomic<uint64_t>;
using Words = std::vector<uint64_t>;

constexpr uint64_t kNever = ~uint64_t{0};

// The recorder of the contract: stores finished words only, and only when the
// writer asks for room.
class Ring final : public v8::NativeRecordingSink {
 public:
  Ring(size_t capacity, bool short_windows, uint64_t stop_at = kNever)
      : ring_(capacity), short_windows_(short_windows), stop_at_(stop_at) {}

  Word* finished_words() override { return &finished_; }
  v8::NativeRecordingWords MoreWords(uint64_t word) override {
    asked_ = true;
    if (word >= stop_at_)
      return {};
    Drain();
    const size_t at = word % ring_.size();
    // The writer may store word i only while i < drained + capacity.
    const uint64_t free = stored_.size() + ring_.size() - word;
    CHECK(word < stored_.size() + ring_.size());
    uint64_t room = std::min({free, uint64_t{ring_.size() - at}, stop_at_ - word});
    if (short_windows_ && word % 2 == 0)
      room = 1;
    return {&ring_[at], &ring_[at] + room};
  }

  bool asked() const { return asked_; }
  // What the recorder stores once the writer ended by itself.
  Words Ended() {
    Drain();
    return stored_;
  }
  // What it stores once the writer is gone: the word in progress too.
  Words Killed() {
    Words words = Ended();
    words.push_back(ring_[words.size() % ring_.size()].load());
    return words;
  }

 private:
  void Drain() {
    while (stored_.size() < finished_.load()) {
      stored_.push_back(ring_[stored_.size() % ring_.size()].load());
    }
  }

  std::vector<Word> ring_;
  const bool short_windows_;
  const uint64_t stop_at_;
  Word finished_{0};
  Words stored_;
  bool asked_ = false;
};

// One entry per decision, function entry and whole record.
using Items = std::vector<Words>;

// Reads |words| by the contract. In a killed writer's stream the last word was
// in progress: it is not evidence inside a record.
Items Read(const Words& words, bool killed) {
  Items items;
  for (size_t at = 0; at < words.size();) {
    const uint64_t word = words[at];
    if ((word >> 63) == 0) {
      CHECK(word != 0 || (killed && words.size() == 1));
      for (int bit = 62 - std::countl_zero(word); bit >= 0; --bit) {
        items.push_back({(word >> bit) & 1});
      }
      ++at;
      continue;
    }
    const bool entry = ((word >> 62) & 1) != 0;
    const size_t count = entry ? 0 : (word >> 48) & 0xff;
    const size_t last = words.size() - 1;
    if (at + count > last || (killed && count != 0 && at + count == last)) {
      CHECK(killed);
      break;
    }
    const auto begin = words.begin() + static_cast<std::ptrdiff_t>(at);
    items.emplace_back(begin, begin + static_cast<std::ptrdiff_t>(count + 1));
    at += 1 + count;
  }
  return items;
}

bool IsPrefix(const Items& part, const Items& whole) {
  return part.size() <= whole.size() && std::equal(part.begin(), part.end(), whole.begin());
}

// A random stream. The sink arrives before or after it.
struct Program {
  explicit Program(uint64_t seed) : seed(seed) {
    std::mt19937_64 random(seed);
    capacity = 2 + random() % 14;
    short_windows = (random() & 1) != 0;
    sink_first = (random() & 1) != 0;
  }

  // Appends everything and returns what should be read back.
  Items Append(Recorder& recorder) const {
    std::mt19937_64 random(~seed);
    Items items;
    const uint64_t steps = 25 + random() % 25;
    for (uint64_t step = 0; step < steps; ++step) {
      switch (random() % 4) {
        case 0: {
          const int width = 1 + static_cast<int>(random() % 64);
          const uint64_t bits = random();
          recorder.AppendBits(bits, width);
          for (int bit = width - 1; bit >= 0; --bit) {
            items.push_back({(bits >> bit) & 1});
          }
          break;
        }
        case 1: {
          // 0 and 1 are the words a reader could mistake for something else.
          Words words(random() % 6);
          for (uint64_t& word : words) {
            word = random() % 2 == 0 ? random() % 2 : random();
          }
          const uint64_t payload = random() & Recorder::kMaxPayload;
          recorder.AppendRecord(Kind::kWasmTrap, payload, words.data(), words.size());
          words.insert(words.begin(), Recorder::Header(Kind::kWasmTrap, payload, words.size()));
          items.push_back(words);
          break;
        }
        case 2: {
          const auto route = static_cast<uint32_t>(random() % 4);
          const uint64_t function = random() & Recorder::kMaxJsEntryFunction;
          const auto offset = static_cast<uint32_t>(random());
          recorder.AppendJsEntry(route, function, offset);
          items.push_back({Recorder::JsEntry(route, function, offset)});
          break;
        }
        default: {
          const uint64_t bit = random() & 1;
          recorder.AppendBits(bit, 1);
          items.push_back({bit});
        }
      }
    }
    return items;
  }

  // Runs the whole stream into |ring|. False when the ring had no room.
  bool Run(Recorder& recorder, Ring& ring, Items* items = nullptr) const {
    recorder.Start(1, 2, 3, 4);
    bool sunk = sink_first && recorder.SetSink(&ring);
    Items appended = Append(recorder);
    if (!sink_first)
      sunk = recorder.SetSink(&ring);
    sunk = sunk && recorder.SetSink(nullptr);
    if (items != nullptr) {
      items->push_back({Recorder::Header(Kind::kStreamBegin, 1, 4), 1, 2, 3, 4});
      items->insert(items->end(), appended.begin(), appended.end());
    }
    return sunk;
  }

  const uint64_t seed;
  size_t capacity;
  bool short_windows;
  bool sink_first;
};

uint64_t KillAtEveryStore(const Program& program) {
  Items whole;
  g_kill_after = kNever;
  g_stores = 0;
  {
    Cursor cursor;
    Recorder recorder(&cursor);
    Ring ring(program.capacity, program.short_windows);
    CHECK(program.Run(recorder, ring, &whole));
    CHECK(Read(ring.Ended(), false) == whole);
    CHECK(recorder.lost_words() == 0);
  }
  const uint64_t stores = g_stores;
  uint64_t kills = 0;
  size_t longest = 0;
  for (uint64_t store = 1; store <= stores; ++store) {
    Cursor cursor;
    Recorder recorder(&cursor);
    Ring ring(program.capacity, program.short_windows);
    g_stores = 0;
    g_kill_after = store;
    bool killed = false;
    try {
      program.Run(recorder, ring);
    } catch (const reb_test::Killed&) {
      killed = true;
    }
    g_kill_after = kNever;
    CHECK(killed);
    if (!ring.asked())
      continue;
    const Items items = Read(ring.Killed(), true);
    CHECK(IsPrefix(items, whole));
    // A later kill never leaves less.
    CHECK(items.size() >= longest);
    longest = items.size();
    ++kills;
  }
  CHECK(longest == whole.size());
  return kills;
}

uint64_t EndAtEveryWord(const Program& program) {
  Cursor whole_cursor;
  Recorder whole_recorder(&whole_cursor);
  Ring whole_ring(program.capacity, program.short_windows);
  CHECK(program.Run(whole_recorder, whole_ring));
  const Words whole = whole_ring.Ended();
  for (uint64_t stop = 0; stop < whole.size(); ++stop) {
    Cursor cursor;
    Recorder recorder(&cursor);
    Ring ring(program.capacity, program.short_windows, stop);
    CHECK(!program.Run(recorder, ring));
    CHECK(!recorder.recording());
    const Words words = ring.Ended();
    CHECK(words.size() == stop);
    CHECK(std::equal(words.begin(), words.end(), whole.begin()));
    // Finish the word in progress, which lost_words() does not count yet.
    if (recorder.position().bits != 0)
      recorder.NextWord();
    CHECK(stop + recorder.lost_words() == whole.size());
  }
  return whole.size();
}

}  // namespace

int main() {
  uint64_t kills = 0;
  uint64_t ends = 0;
  for (uint64_t seed = 1; seed <= 300; ++seed) {
    const Program program(seed);
    kills += KillAtEveryStore(program);
    ends += EndAtEveryWord(program);
  }
  CHECK(kills > 10000);
  std::printf(
      "Recording stream writer: %llu kills left an exact prefix, %llu early "
      "ends lost no word uncounted\n",
      static_cast<unsigned long long>(kills), static_cast<unsigned long long>(ends));
}
