// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_INSPECTOR_TEXT_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_INSPECTOR_TEXT_H_

#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>
#include <string_view>

// How page text crosses from V8's inspector into this project's JSON.
//
// A JavaScript string is UTF-16 and may hold half of a surrogate pair. V8
// writes such a half as a lone `\ud800` escape, which is not JSON a strict
// reader accepts: one of them anywhere made a whole message unreadable. So a
// message is rewritten before it is parsed: each lone surrogate becomes the
// private mark U+F8FE '1', and a real U+F8FE becomes U+F8FE '0', so no text is
// mistaken for a mark. Every text is decoded again where it is shown: a lone
// surrogate reads as one U+FFFD and is counted, which is what every other
// answer of this project does with one (`lone_surrogates`,
// protocol/http-api.md).
//
// Standard library only: tools/native-debugger-pause compiles it on the host.
namespace reb {

// U+F8FE in UTF-8, and U+FFFD, what a lone surrogate is shown as.
inline constexpr std::string_view kNativeInspectorMark = "\xEF\xA3\xBE";
inline constexpr std::string_view kNativeReplacementCharacter = "\xEF\xBF\xBD";

namespace internal {

// The code unit a `\uXXXX` escape at `at` names, or nothing.
[[nodiscard]] inline std::optional<std::uint32_t> NativeEscapedUnit(const std::string_view json,
                                                                    const std::size_t at) {
  if (at + 6 > json.size() || json[at] != '\\' || json[at + 1] != 'u') {
    return std::nullopt;
  }
  std::uint32_t unit = 0;
  for (std::size_t index = at + 2; index < at + 6; ++index) {
    const char digit = json[index];
    std::uint32_t value = 0;
    if (digit >= '0' && digit <= '9') {
      value = static_cast<std::uint32_t>(digit - '0');
    } else if (digit >= 'a' && digit <= 'f') {
      value = static_cast<std::uint32_t>(digit - 'a') + 10;
    } else if (digit >= 'A' && digit <= 'F') {
      value = static_cast<std::uint32_t>(digit - 'A') + 10;
    } else {
      return std::nullopt;
    }
    unit = unit * 16 + value;
  }
  return unit;
}

[[nodiscard]] constexpr bool NativeIsHighSurrogate(const std::uint32_t unit) {
  return unit >= 0xD800 && unit <= 0xDBFF;
}
[[nodiscard]] constexpr bool NativeIsLowSurrogate(const std::uint32_t unit) {
  return unit >= 0xDC00 && unit <= 0xDFFF;
}

}  // namespace internal

// `json` with every lone surrogate escape and every real U+F8FE marked, which
// a strict JSON reader then accepts. Everything else is copied as it is.
[[nodiscard]] inline std::string NativeMarkInspectorJson(const std::string_view json) {
  std::string marked;
  marked.reserve(json.size() + 16);
  std::size_t at = 0;
  while (at < json.size()) {
    if (json[at] == '\\') {
      const std::optional<std::uint32_t> unit = internal::NativeEscapedUnit(json, at);
      if (!unit) {
        // A two-character escape. Copied whole, so `\\u` is never read as one.
        const std::size_t length = at + 1 < json.size() ? 2 : 1;
        marked.append(json.substr(at, length));
        at += length;
        continue;
      }
      if (internal::NativeIsHighSurrogate(*unit)) {
        const std::optional<std::uint32_t> next = internal::NativeEscapedUnit(json, at + 6);
        if (next && internal::NativeIsLowSurrogate(*next)) {
          marked.append(json.substr(at, 12));
          at += 12;
          continue;
        }
      }
      if (internal::NativeIsHighSurrogate(*unit) || internal::NativeIsLowSurrogate(*unit)) {
        marked.append(kNativeInspectorMark).push_back('1');
      } else if (*unit == 0xF8FE) {
        marked.append(kNativeInspectorMark).push_back('0');
      } else {
        marked.append(json.substr(at, 6));
      }
      at += 6;
      continue;
    }
    if (json.substr(at, kNativeInspectorMark.size()) == kNativeInspectorMark) {
      marked.append(kNativeInspectorMark).push_back('0');
      at += kNativeInspectorMark.size();
      continue;
    }
    marked.push_back(json[at]);
    ++at;
  }
  return marked;
}

struct NativeShownText final {
  std::string text;
  // Lone surrogates in `text`, each shown as one U+FFFD.
  std::uint32_t lone_surrogates = 0;
  // `text` is the start of a longer one.
  bool truncated = false;
};

// A string of a marked message as it is shown, at most `limit` bytes of UTF-8
// and never part of a character. The input is UTF-8, because a JSON reader
// made it, so a character's first byte says how long it is.
[[nodiscard]] inline NativeShownText NativeShowMarked(const std::string_view marked,
                                                      const std::size_t limit) {
  NativeShownText shown;
  std::size_t at = 0;
  while (at < marked.size()) {
    std::string_view character;
    std::size_t length = 1;
    bool lone = false;
    if (marked.substr(at, kNativeInspectorMark.size()) == kNativeInspectorMark &&
        at + kNativeInspectorMark.size() < marked.size()) {
      lone = marked[at + kNativeInspectorMark.size()] == '1';
      character = lone ? kNativeReplacementCharacter : kNativeInspectorMark;
      length = kNativeInspectorMark.size() + 1;
    } else {
      const auto first = static_cast<unsigned char>(marked[at]);
      length = first < 0xC0 ? 1 : first < 0xE0 ? 2 : first < 0xF0 ? 3 : 4;
      if (length > marked.size() - at) {
        length = marked.size() - at;
      }
      character = marked.substr(at, length);
    }
    if (shown.text.size() + character.size() > limit) {
      shown.truncated = true;
      break;
    }
    shown.text.append(character);
    shown.lone_surrogates += lone ? 1U : 0U;
    at += length;
  }
  return shown;
}

// What a message is, read from its first bytes, so a message whose rest cannot
// be read is still known to be a stop or the answer to a call. V8 writes `id`
// or `method` first; a message that starts with neither has no head.
struct NativeInspectorHead final {
  std::optional<int> id;
  std::string_view method;
};

[[nodiscard]] inline NativeInspectorHead NativeReadInspectorHead(const std::string_view json) {
  constexpr std::string_view kId = "{\"id\":";
  constexpr std::string_view kMethod = "{\"method\":\"";
  NativeInspectorHead head;
  if (json.starts_with(kId)) {
    int id = 0;
    std::size_t at = kId.size();
    while (at < json.size() && at < kId.size() + 9 && json[at] >= '0' && json[at] <= '9') {
      id = id * 10 + (json[at] - '0');
      ++at;
    }
    if (at > kId.size()) {
      head.id = id;
    }
  } else if (json.starts_with(kMethod)) {
    const std::size_t end = json.find('"', kMethod.size());
    if (end != std::string_view::npos) {
      head.method = json.substr(kMethod.size(), end - kMethod.size());
    }
  }
  return head;
}

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_INSPECTOR_TEXT_H_
