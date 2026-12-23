#ifndef REB_RECORDING_VERIFY_HPP_
#define REB_RECORDING_VERIFY_HPP_

// Checks conditions 1 to 4 of "Complete" in protocol/native-recording-stream-v1.md
// from the recording's files alone. Condition 5 (the decoder consumes every
// word) belongs to the reader that decodes, and is never claimed here.

#include <cstdint>
#include <string>
#include <vector>

#include "reb/recording_format.hpp"
#include "reb/recording_inputs.hpp"

namespace reb::recording {

struct StreamVerdict final {
  std::uint64_t stream = 0;
  std::uint32_t process_id = 0;
  std::uint32_t thread_id = 0;
  std::uint32_t thread_kind = 0;
  StreamState state = StreamState::kWriting;
  std::uint64_t words = 0;
  // Records stepped over while checking condition 4.
  std::uint64_t records = 0;
  // Index 1 to 4 say whether that condition holds; index 0 is unused.
  bool condition[5] = {false, true, true, true, true};
  // The stream says it is a light one (stream_begin of version 2 or 3): it
  // holds the outside inputs and no step.
  bool light = false;
  // At most a few per stream, each starting with the condition it breaks.
  std::vector<std::string> failures;

  // What the stream says it did not keep. Empty when it holds every input.
  NotHeldMarks not_held;

  // The process went away while the browser was in the page's code on this
  // thread: it crashed, or was ended in the middle of a task. What the stream
  // holds up to there is judged like any other.
  bool ended_in_page_code = false;

  // Conditions 1 to 4 hold for what the stream says it holds.
  [[nodiscard]] bool sound() const noexcept {
    return condition[1] && condition[2] && condition[3] && condition[4];
  }
  // The same, and what it holds is the control flow: never a light stream.
  [[nodiscard]] bool whole() const noexcept { return sound() && !light; }
  // Decides a light recording only, which is nothing but its inputs.
  [[nodiscard]] bool inputs_held() const noexcept { return !light || not_held.empty(); }
};

struct VerifyReport final {
  std::string directory;
  bool manifest_readable = false;
  std::string manifest_error;
  bool closed = false;
  std::uint64_t session_id = 0;
  // The manifest's own reasons that the recording as a whole is incomplete.
  std::vector<std::string> incomplete;
  // Stream folders on disk that the manifest does not list.
  std::vector<std::string> unlisted_streams;
  // What the browser's own status file says went wrong (BrowserStatus), or that
  // the file is damaged. Empty when it says nothing did, or when there is none.
  std::vector<std::string> browser_reasons;
  std::vector<StreamVerdict> streams;
  std::uint64_t words = 0;

  [[nodiscard]] std::uint64_t whole_streams() const noexcept;
  // Every stream whole and nothing missing from the recording as a whole.
  [[nodiscard]] bool complete() const noexcept;
  [[nodiscard]] std::uint64_t light_streams() const noexcept;
  // Nothing missing, every stream sound and none of them marked as not holding
  // an input, with at least one light stream: the outside inputs are recorded
  // and the steps are not.
  [[nodiscard]] bool inputs_only() const noexcept;

 private:
  // What `complete` and `inputs_only` share.
  [[nodiscard]] bool nothing_missing() const noexcept;
};

// `browser_status_path` is the file the browser writes (BrowserStatus), or empty.
// A file that does not exist says the browser reported nothing wrong; one that
// exists and cannot be read makes the recording not complete.
[[nodiscard]] VerifyReport VerifyRecording(const std::string& directory,
                                           const std::string& browser_status_path = {});
[[nodiscard]] std::string FormatReport(const VerifyReport& report);
[[nodiscard]] std::string ReportToJson(const VerifyReport& report);

}  // namespace reb::recording

#endif  // REB_RECORDING_VERIFY_HPP_
