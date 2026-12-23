#ifndef REB_RECORDING_INPUTS_HPP_
#define REB_RECORDING_INPUTS_HPP_

// Finds what a stream says it did not keep: the marks of "When a stream holds
// every input" in protocol/native-recording-stream-v1.md. It is not a decoder.
// It knows which words of an outside input record are raw, so that every other
// word is a cell, and nothing about what the cells mean.

#include <cstdint>
#include <map>
#include <utility>

namespace reb::recording {

// What is missing, as the report names it. The first ten are the reasons of a
// `not kept` cell in the contract's order.
enum class NotHeld : std::uint8_t {
  kTooLarge = 1,
  kTooDeep,
  kTooMany,
  kAccessor,
  kProxy,
  kUnsupported,
  kInternal,
  kBudget,
  kUnreadable,
  kNotWatched,
  kContentNotDescribed,
  kSharedMemory,
  kCrossingsDropped,
  kOwnPropertiesNotKept,
};

[[nodiscard]] const char* NotHeldName(NotHeld what) noexcept;
// The name of an outside input record's kind, 0x30 to 0x3c.
[[nodiscard]] const char* InputRecordName(std::uint8_t kind) noexcept;

struct NotHeldCount final {
  // How many marks; for crossings_dropped, how many crossings.
  std::uint64_t count = 0;
  // The word the first of them stands in.
  std::uint64_t first_word = 0;
};

// Keyed by what is missing and the kind of record that says so.
using NotHeldMarks = std::map<std::pair<NotHeld, std::uint8_t>, NotHeldCount>;

class InputScan final {
 public:
  // A record header at `index`. Returns why the stream is cut here, or null.
  const char* Header(std::uint8_t kind,
                     std::uint8_t count,
                     std::uint64_t payload,
                     std::uint64_t index);
  // A word of the record whose header came last. Returns why it cannot be a
  // cell, or null.
  const char* Word(std::uint64_t word, std::uint64_t index);
  // A branch word or a JavaScript entry word: no record can go on past it.
  void Loose() noexcept { open_ = false; }
  [[nodiscard]] const NotHeldMarks& marks() const noexcept { return marks_; }
  // Entries of the browser into page code that have not come back. More than 0
  // at the end of a stream: the thread stopped inside one.
  [[nodiscard]] std::uint64_t entries_open() const noexcept { return entries_open_; }

 private:
  void Note(NotHeld what, std::uint64_t index, std::uint64_t count = 1);

  NotHeldMarks marks_;
  // The kind of the outside input record that a host_more may continue.
  std::uint8_t kind_ = 0;
  bool open_ = false;
  // Its last piece had 255 words, so a host_more may follow.
  bool full_ = false;
  // Whether the words of the current record are read at all.
  bool reading_ = false;
  // One letter for each of the first words, 'C' a cell and 'R' a raw word;
  // after them every word is `rest_`.
  const char* plan_ = "";
  char rest_ = 'C';
  // The last cell was a double: the next word holds its bits.
  bool bits_next_ = false;
  // The words so far are those of a microtask callback of the embedder.
  bool embedders_task_ = false;
  std::uint64_t payload_ = 0;
  std::uint64_t position_ = 0;
  std::uint64_t entries_open_ = 0;
};

}  // namespace reb::recording

#endif  // REB_RECORDING_INPUTS_HPP_
