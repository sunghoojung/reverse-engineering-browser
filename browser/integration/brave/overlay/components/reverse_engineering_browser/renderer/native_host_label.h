// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_HOST_LABEL_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_HOST_LABEL_H_

#include <algorithm>
#include <cstddef>
#include <string>
#include <string_view>

#include "v8/include/v8-native-recording.h"

// Names what the browser is doing for the reader of a complete recording: a
// `host_label` record in the isolate's stream (protocol/native-recording-stream-v1.md).
// The page's code and the browser's calls do not change; a label stands directly
// before the entry or settlement it describes. Inactive, a label costs one call
// that finds no stream to write to and allocates nothing.
namespace reb {

// The kinds of `host_label`.
enum class NativeHostLabelKind : int {
  kTask = 1,
  kEvent = 2,
  kTimer = 3,
  kMessage = 4,
  kPromise = 5,
};

// A name is for a person to read: longer ones are cut. Neither this nor any
// label is a captured value.
inline constexpr std::size_t kNativeHostLabelMaxBytes = 1024;

inline void LabelNativeHost(v8::Isolate* isolate, NativeHostLabelKind kind, std::string_view name) {
  if (isolate == nullptr || name.empty() || !v8::IsNativeRecording(isolate)) [[unlikely]] {
    return;
  }
  v8::AppendNativeHostLabel(isolate, static_cast<int>(kind), name.data(),
                            std::min(name.size(), kNativeHostLabelMaxBytes));
}

// The promise a web API settles, named as `Class.property` by the exception
// context the resolver was made with. Either name may be null.
inline void LabelNativePromise(v8::Isolate* isolate,
                               const char* class_name,
                               const char* property_name) {
  if (isolate == nullptr || !v8::IsNativeRecording(isolate)) [[unlikely]] {
    return;
  }
  std::string name = class_name != nullptr ? class_name : "";
  if (property_name != nullptr && *property_name != '\0') {
    if (!name.empty()) {
      name += '.';
    }
    name += property_name;
  }
  LabelNativeHost(isolate, NativeHostLabelKind::kPromise, name);
}

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_HOST_LABEL_H_
