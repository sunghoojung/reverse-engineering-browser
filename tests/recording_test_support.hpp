#ifndef REB_TESTS_RECORDING_TEST_SUPPORT_HPP_
#define REB_TESTS_RECORDING_TEST_SUPPORT_HPP_

// What the recording tests share: a model of the V8 writer's mechanics
// (src/execution/reb-recorder.cc in V8 patch 0028) over any sink with V8's
// `finished_words()` and `MoreWords(word)` shape, a deterministic stream
// generator, and a decoder to atoms that tells a stored prefix from a stream.
//
// The model keeps the order of V8's stores that the transport relies on: a word
// is stored before `finished` counts it, and the new in-progress word holds
// `kEmptyBits` before it is published.

#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

#include <atomic>
#include <bit>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <functional>
#include <iostream>
#include <memory>
#include <string>
#include <vector>

#include "components/reverse_engineering_browser/common/native_recording_ring.h"

namespace reb::recording::test {

inline int failures = 0;

inline void Check(const bool condition, const std::string& message) {
  if (!condition) {
    std::cerr << "FAIL " << message << '\n';
    ++failures;
  }
}

constexpr std::uint64_t kEmptyBits = 1;
constexpr std::uint64_t kRecordBit = std::uint64_t{1} << 63;
constexpr std::uint64_t kJsEntryBit = std::uint64_t{1} << 62;

constexpr std::uint64_t Header(const std::uint8_t kind,
                               const std::uint64_t payload,
                               const std::size_t count) {
  return kRecordBit | (static_cast<std::uint64_t>(kind) << 56) |
         (static_cast<std::uint64_t>(count) << 48) | payload;
}

// A sink backed by memory, for the stream a generator should have made.
class VectorSink final {
 public:
  explicit VectorSink(const std::size_t words)
      : words_(std::make_unique<std::atomic<std::uint64_t>[]>(words)), size_(words) {}
  [[nodiscard]] std::atomic<std::uint64_t>* finished_words() { return &finished_; }
  [[nodiscard]] RingWords MoreWords(const std::uint64_t word) {
    if (word >= size_) {
      return {};
    }
    return {words_.get() + word, words_.get() + size_};
  }
  [[nodiscard]] std::uint64_t finished() const { return finished_.load(); }
  [[nodiscard]] std::uint64_t Word(const std::uint64_t index) const { return words_[index].load(); }

 private:
  std::unique_ptr<std::atomic<std::uint64_t>[]> words_;
  std::size_t size_;
  std::atomic<std::uint64_t> finished_{0};
};

// V8's RebRecorder, reduced to the paths a stream's words take. `Sink` is a
// RingProducer or a VectorSink.
template <typename Sink>
class ModelRecorder final {
 public:
  using Word = std::atomic<std::uint64_t>;

  explicit ModelRecorder(Sink& sink) : sink_(sink) {}

  // SetSink(sink) of V8: the stream starts at word 0.
  void Begin() {
    finished_ = sink_.finished_words();
    finished_->store(0, std::memory_order_relaxed);
    slot_ = MoreWords(0);
    slot_->store(kEmptyBits, std::memory_order_relaxed);
    Stored();
  }

  void AppendBits(std::uint64_t value, int width) {
    while (width > 0) {
      std::uint64_t word = Load(slot_);
      int room = 62 - (63 - std::countl_zero(word));
      if (room == 0) {
        NextWord();
        word = kEmptyBits;
        room = 62;
      }
      const int taken = room < width ? room : width;
      width -= taken;
      const std::uint64_t bits = (value >> width) & ((std::uint64_t{1} << taken) - 1);
      slot_->store((word << taken) | bits, std::memory_order_relaxed);
      Stored();
    }
  }

  // Calls `hook` after every store V8's writer makes to the ring: a branch word
  // updated in place, a record or entry word stored, the next word prepared as
  // 1, and `finished` released. A test that throws from it leaves the ring
  // exactly as a producer killed at that store would.
  void OnStore(std::function<void()> hook) { hook_ = std::move(hook); }

  void AppendRecord(const std::uint8_t kind,
                    const std::uint64_t payload,
                    const std::uint64_t* words,
                    const std::size_t count) {
    if (Load(slot_) != kEmptyBits) {
      NextWord();
    }
    const std::uint64_t index = Load(finished_);
    const bool names_itself = kind == 0x07 || kind == 0x08;
    Put(Header(kind, payload, count));
    for (std::size_t i = 0; i < count; ++i) {
      Put(i == 0 && names_itself ? index : words[i]);
    }
  }

  void AppendJsEntry(const std::uint64_t route,
                     const std::uint64_t function,
                     const std::uint32_t caller_offset) {
    if (Load(slot_) != kEmptyBits) {
      NextWord();
    }
    Put(kRecordBit | kJsEntryBit | (route << 60) | (function << 32) | caller_offset);
  }

  // SetSink(nullptr) of V8: the word in progress joins the stream and the
  // stream ends with the words it has.
  void End() {
    if (Load(slot_) != kEmptyBits) {
      NextWord();
    }
    if (ended_) {
      return;
    }
    const std::uint64_t index = Load(finished_);
    slot_ = EndAt(index);
    slot_->store(kEmptyBits, std::memory_order_relaxed);
  }

  [[nodiscard]] bool ended() const { return ended_; }
  // Words the isolate went on to produce after the stream ended.
  [[nodiscard]] std::uint64_t discarded() const {
    return ended_ ? Load(&own_finished_) - ended_at_ : 0;
  }
  [[nodiscard]] std::uint64_t position() const { return Load(finished_); }

 private:
  static std::uint64_t Load(const Word* word) { return word->load(std::memory_order_relaxed); }

  void Stored() {
    if (hook_) {
      hook_();
    }
  }

  void Put(const std::uint64_t word) {
    slot_->store(word, std::memory_order_relaxed);
    Stored();
    NextWord();
  }

  void NextWord() {
    const std::uint64_t index = Load(finished_) + 1;
    Word* slot = slot_ + 1;
    if (slot == limit_) {
      slot = MoreWords(index);
    }
    slot->store(kEmptyBits, std::memory_order_relaxed);
    Stored();
    slot_ = slot;
    finished_->store(index, std::memory_order_release);
    Stored();
  }

  Word* MoreWords(const std::uint64_t index) {
    if (ended_) {
      return Adopt({scratch_.get(), scratch_.get() + kScratchWords});
    }
    const RingWords words = sink_.MoreWords(index);
    return words.begin == words.end ? EndAt(index) : Adopt(words);
  }

  Word* EndAt(const std::uint64_t index) {
    if (!ended_) {
      finished_->store(index, std::memory_order_release);
      ended_at_ = index;
    }
    ended_ = true;
    own_finished_.store(index, std::memory_order_relaxed);
    finished_ = &own_finished_;
    scratch_ = std::make_unique<Word[]>(kScratchWords);
    return Adopt({scratch_.get(), scratch_.get() + kScratchWords});
  }

  Word* Adopt(const RingWords words) {
    limit_ = words.end;
    return words.begin;
  }

  static constexpr std::size_t kScratchWords = 4096;
  Sink& sink_;
  Word* slot_ = nullptr;
  Word* limit_ = nullptr;
  Word* finished_ = nullptr;
  bool ended_ = false;
  std::uint64_t ended_at_ = 0;
  Word own_finished_{0};
  std::unique_ptr<Word[]> scratch_;
  std::function<void()> hook_;
};

class Rng final {
 public:
  explicit Rng(const std::uint64_t seed) : state_(seed) {}
  std::uint64_t Next() {
    std::uint64_t z = (state_ += 0x9e3779b97f4a7c15ULL);
    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9ULL;
    z = (z ^ (z >> 27)) * 0x94d049bb133111ebULL;
    return z ^ (z >> 31);
  }
  std::uint64_t Below(const std::uint64_t limit) { return Next() % limit; }

 private:
  std::uint64_t state_;
};

// Item `index` of the deterministic stream with `seed`. Item 0 is stream_begin.
// Items are few words each and most are decisions, as in a real stream.
template <typename Recorder>
void ApplyItem(Recorder& recorder, Rng& rng, const std::uint64_t index) {
  if (index == 0) {
    // t, V8 version, flag hash, coverage: JavaScript and Wasm (bits 0 and 1).
    const std::uint64_t words[] = {1234, 0x0015000700000000ULL, 0xfeedULL, 3};
    recorder.AppendRecord(0x01, 1, words, 4);
    return;
  }
  const std::uint64_t pick = rng.Below(100);
  if (pick < 60) {
    const int width = 1 + static_cast<int>(rng.Below(62));
    recorder.AppendBits(rng.Next(), width);
  } else if (pick < 85) {
    recorder.AppendJsEntry(rng.Below(4), rng.Below(1u << 28),
                           static_cast<std::uint32_t>(rng.Below(1u << 20)));
  } else if (pick < 90) {
    const std::uint64_t words[] = {rng.Next() | 1};
    recorder.AppendRecord(0x02, 0, words, 1);
  } else if (pick < 93) {
    std::uint64_t words[40];
    for (std::uint64_t& word : words) {
      word = rng.Next() | 1;
    }
    recorder.AppendRecord(0x03, 0, words, 40);
  } else if (pick < 96) {
    const std::uint64_t words[] = {0, rng.Next() | 1};
    recorder.AppendRecord(0x07, 0, words, 2);
  } else if (pick < 98) {
    const std::uint64_t words[] = {rng.Next() | 1};
    recorder.AppendRecord(0x09, 1 + rng.Below(10), words, 1);
  } else {
    // A kind this repository does not define, with up to eight words.
    const std::size_t count = static_cast<std::size_t>(rng.Below(9));
    std::uint64_t words[8];
    for (std::uint64_t& word : words) {
      word = rng.Next() | 1;
    }
    recorder.AppendRecord(0x10, rng.Below(1000), words, count);
  }
}

// One thing a reader sees in a stream.
struct Atom {
  std::uint8_t type;  // 0 decision, 1 JS entry word, 2 record header, 3 record body word
  std::uint64_t value;
  bool operator==(const Atom&) const = default;
};

// Decodes words, the last of which may be a branch word still in progress and
// the stream may end inside a record.
inline std::vector<Atom> Decode(const std::vector<std::uint64_t>& words) {
  std::vector<Atom> atoms;
  std::uint64_t owed = 0;
  for (const std::uint64_t word : words) {
    if (owed > 0) {
      atoms.push_back({3, word});
      --owed;
    } else if ((word & kRecordBit) == 0) {
      const int marker = 63 - std::countl_zero(word);
      for (int bit = marker - 1; bit >= 0; --bit) {
        atoms.push_back({0, (word >> bit) & 1});
      }
    } else if ((word & kJsEntryBit) != 0) {
      atoms.push_back({1, word});
    } else {
      atoms.push_back({2, word});
      owed = (word >> 48) & 0xff;
    }
  }
  return atoms;
}

// What a stream of `items` items holds, as a model without any ring makes it.
// With `end`, the stream is ended the way a normal teardown ends it, with a
// stream_end record first.
inline std::vector<std::uint64_t> ExpectedWords(const std::uint64_t seed,
                                                const std::uint64_t items,
                                                const bool end) {
  // An item is at most 42 words (a 40 word event, its header, a branch word).
  VectorSink sink(static_cast<std::size_t>(items) * 44 + 4096);
  ModelRecorder<VectorSink> recorder(sink);
  recorder.Begin();
  Rng rng(seed);
  for (std::uint64_t index = 0; index < items; ++index) {
    ApplyItem(recorder, rng, index);
  }
  if (end) {
    const std::uint64_t words[] = {0};
    recorder.AppendRecord(0x08, 1, words, 1);
  }
  recorder.End();
  const std::uint64_t count = sink.finished();
  std::vector<std::uint64_t> result;
  result.reserve(count);
  for (std::uint64_t index = 0; index < count; ++index) {
    result.push_back(sink.Word(index));
  }
  return result;
}

// Maps a ring file. The mapping stays until the program ends or `Unmap`.
struct MappedRing {
  void* base = nullptr;
  std::size_t bytes = 0;
  RingView view;
  ~MappedRing() { Unmap(); }
  void Unmap() {
    if (base != nullptr) {
      munmap(base, bytes);
      base = nullptr;
    }
  }
  [[nodiscard]] bool Map(const int descriptor) {
    struct stat info {};
    if (fstat(descriptor, &info) != 0) {
      return false;
    }
    bytes = static_cast<std::size_t>(info.st_size);
    base = mmap(nullptr, bytes, PROT_READ | PROT_WRITE, MAP_SHARED, descriptor, 0);
    if (base == MAP_FAILED) {
      base = nullptr;
      return false;
    }
    return view.Attach(base, bytes);
  }
};

}  // namespace reb::recording::test

#endif  // REB_TESTS_RECORDING_TEST_SUPPORT_HPP_
