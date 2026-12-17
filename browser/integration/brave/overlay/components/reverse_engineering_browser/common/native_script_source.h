// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_SCRIPT_SOURCE_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_SCRIPT_SOURCE_H_

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <span>
#include <string>

#include "brave/components/reverse_engineering_browser/common/native_compiled_script.h"
#include "crypto/hash.h"

namespace reb {

// What the sink needs to know of a script's text before it decides whether to
// keep a copy: its exact UTF-8 length, digest and lone surrogates.
struct NativeSourceSummary final {
  std::array<std::uint8_t, 32> digest{};
  std::uint64_t length = 0;
  std::uint32_t lone_surrogate_count = 0;
  std::uint32_t first_lone_surrogate_index = 0;
};

// A script's text is read from V8 in chunks this long, so hashing or copying a
// string of any length holds about 20 KiB at a time.
inline constexpr std::size_t kNativeSourceChunkUnits = 4096;

// The exact UTF-8 length, digest and lone surrogates of `units` UTF-16 code
// units, without keeping a copy. `read(offset, out)` fills the span `out` with
// the units at `offset`; the units are what V8 holds, so a lone surrogate is
// kept as itself (NativeExactUtf8Encoder) and the digest is over the bytes
// NativeAppendUtf16AsUtf8 appends.
template <typename Read>
[[nodiscard]] NativeSourceSummary NativeSummarizeUtf16(const std::uint32_t units, Read&& read) {
  NativeExactUtf8Encoder encoder;
  crypto::hash::Hasher hasher(crypto::hash::HashKind::kSha256);
  std::array<char16_t, kNativeSourceChunkUnits> chunk;
  std::array<std::uint8_t, NativeExactUtf8Encoder::MaxBytes(kNativeSourceChunkUnits)> bytes;
  std::uint64_t length = 0;
  for (std::uint64_t offset = 0; offset < units;) {
    const std::size_t count =
        static_cast<std::size_t>(std::min<std::uint64_t>(chunk.size(), units - offset));
    read(static_cast<std::uint32_t>(offset), std::span<char16_t>(chunk.data(), count));
    const std::size_t written =
        encoder.Append(std::span<const char16_t>(chunk.data(), count), bytes.data());
    hasher.Update(std::span<const std::uint8_t>(bytes.data(), written));
    length += written;
    offset += count;
  }
  const std::size_t tail = encoder.Finish(bytes.data());
  hasher.Update(std::span<const std::uint8_t>(bytes.data(), tail));
  length += tail;
  NativeSourceSummary summary;
  hasher.Finish(summary.digest);
  summary.length = length;
  summary.lone_surrogate_count = encoder.lone_surrogate_count();
  summary.first_lone_surrogate_index = encoder.first_lone_surrogate_index();
  return summary;
}

// Appends the same bytes NativeSummarizeUtf16 hashed to `out`. The caller
// reserves the summary's length first, so the copy is made once.
template <typename Read>
void NativeAppendUtf16AsUtf8(const std::uint32_t units, Read&& read, std::string& out) {
  NativeExactUtf8Encoder encoder;
  std::array<char16_t, kNativeSourceChunkUnits> chunk;
  std::array<std::uint8_t, NativeExactUtf8Encoder::MaxBytes(kNativeSourceChunkUnits)> bytes;
  const auto append = [&out, &bytes](const std::size_t written) {
    out.append(reinterpret_cast<const char*>(bytes.data()), written);
  };
  for (std::uint64_t offset = 0; offset < units;) {
    const std::size_t count =
        static_cast<std::size_t>(std::min<std::uint64_t>(chunk.size(), units - offset));
    read(static_cast<std::uint32_t>(offset), std::span<char16_t>(chunk.data(), count));
    append(encoder.Append(std::span<const char16_t>(chunk.data(), count), bytes.data()));
    offset += count;
  }
  append(encoder.Finish(bytes.data()));
}

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_SCRIPT_SOURCE_H_
