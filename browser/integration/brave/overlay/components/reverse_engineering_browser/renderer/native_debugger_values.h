// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_DEBUGGER_VALUES_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_DEBUGGER_VALUES_H_

#include <cstddef>
#include <cstdint>
#include <map>
#include <string>
#include <string_view>
#include <vector>

#include "base/memory/raw_ref.h"
#include "base/values.h"
#include "brave/components/reverse_engineering_browser/common/native_debugger_pause.h"
#include "brave/components/reverse_engineering_browser/renderer/native_debugger_inspector.h"

namespace reb {

// A string of an inspector message as it is, marks included. For ids and words
// V8 makes itself; a text the page made is shown with NativeDebuggerSetText.
[[nodiscard]] std::string NativeDebuggerWord(const base::DictValue& dict, std::string_view key);

// Sets `field` to `marked` as it is shown, at most `limit` bytes. A cut sets
// `cut_field`; lone surrogates set `lone_field` to how many are shown as
// U+FFFD. Both are left out when there is nothing to say.
void NativeDebuggerSetText(base::DictValue& row,
                           std::string_view field,
                           std::string_view cut_field,
                           std::string_view lone_field,
                           std::string_view marked,
                           std::size_t limit);

// The numeric ids this contract gives the inspector objects of one pause. An
// id is never used twice, so one from an earlier pause names nothing.
class NativeDebuggerObjects final {
 public:
  NativeDebuggerObjects();
  ~NativeDebuggerObjects();

  // 0 when `inspector_id` is empty or the bound is reached.
  std::uint64_t IdFor(const std::string& inspector_id);
  [[nodiscard]] const std::string* Find(std::uint64_t id) const;
  // How many more ids this pause can hand out.
  [[nodiscard]] std::size_t room() const;
  void Clear();

 private:
  std::map<std::uint64_t, std::string> by_id_;
  std::map<std::string, std::uint64_t> by_inspector_id_;
  std::uint64_t next_ = 1;
};

// Why and where the page stopped, read from one Debugger.paused.
struct NativeDebuggerStop final {
  NativeDebuggerStop();
  NativeDebuggerStop(NativeDebuggerStop&&) noexcept;
  NativeDebuggerStop& operator=(NativeDebuggerStop&&) noexcept;
  ~NativeDebuggerStop();

  std::uint8_t reason = kNativeDebuggerPauseReasonOther;
  // What the reason and the frames cannot say in this contract's words: what
  // could not be read, or V8's own word for the stop.
  std::string note;
  // Inspector ids of the breakpoints V8 says were hit.
  std::vector<std::string> hits;
  // Rows of protocol/native-debugger-pause-v1.md, innermost first.
  base::ListValue frames;
  // How many of `frames`, from the innermost, fit one state reply.
  std::size_t frames_that_fit = 0;
  std::size_t frames_total = 0;
  // Inspector call frame ids of `frames`, by index.
  std::vector<std::string> call_frames;
  base::ListValue async_frames;
  bool async_truncated = false;
  // The thrown value of an exception stop, or null.
  base::Value exception;
};

// Reads inspector objects as this contract's bounded values and rows. Nothing
// it returns is retained anywhere, and every object belongs to one group that
// is released when the page resumes.
class NativeDebuggerValues final {
 public:
  explicit NativeDebuggerValues(NativeDebuggerInspector& inspector);
  NativeDebuggerValues(const NativeDebuggerValues&) = delete;
  NativeDebuggerValues& operator=(const NativeDebuggerValues&) = delete;
  ~NativeDebuggerValues();

  [[nodiscard]] NativeDebuggerObjects& objects() { return objects_; }

  // `requested` is true when this session asked V8 to pause, which V8 reports
  // with the same word it has for a page's own `debugger;`.
  [[nodiscard]] NativeDebuggerStop ReadStop(const base::DictValue* params, bool requested);
  [[nodiscard]] base::DictValue Value(const base::DictValue& remote, bool threw);

  struct Page {
    NativeDebuggerPauseStatus status = NativeDebuggerPauseStatus::kOk;
    std::string reason;
    // The rows; of a listing that threw, the value that holds V8's error.
    base::DictValue body;
  };
  // One page of an object's own properties, private members, internal slots
  // and collection entries, from V8's side: only the rows asked for are made.
  [[nodiscard]] Page Properties(std::uint64_t id, double offset, std::size_t limit);

 private:
  base::DictValue Describe(const base::DictValue& remote);
  base::DictValue Row(const base::DictValue& property, std::string_view slot);
  // The number a Wasm value object holds; V8 describes the object by its type.
  void ReadWasmValue(const std::string& inspector_id, base::DictValue& out);
  base::DictValue Frame(const base::DictValue& call_frame, std::size_t index);
  void ReadAsyncFrames(const base::DictValue& trace, NativeDebuggerStop& stop);

  const base::raw_ref<NativeDebuggerInspector> inspector_;
  NativeDebuggerObjects objects_;
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_DEBUGGER_VALUES_H_
