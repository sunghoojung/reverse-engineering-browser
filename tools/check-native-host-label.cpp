// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// Compiles the browser-side labelling header against the real, patched V8
// public header and checks what it hands to V8. The two V8 entry points are
// defined here, so no V8 library is linked: the check covers the header's own
// logic, not the stream (the cctests cover that).

#include "components/reverse_engineering_browser/renderer/native_host_label.h"

#include <cstdlib>
#include <iostream>
#include <string>
#include <string_view>
#include <vector>

namespace {

struct Label {
  int kind;
  std::string name;
};

bool g_recording = false;
int g_active_queries = 0;
std::vector<Label> g_labels;

void Check(bool condition, std::string_view message) {
  if (!condition) {
    std::cerr << "Native host label failure: " << message << '\n';
    std::exit(1);
  }
}

}  // namespace

namespace v8 {

bool IsNativeRecording(Isolate*) {
  ++g_active_queries;
  return g_recording;
}

void AppendNativeHostLabel(Isolate*, int kind, const char* name, size_t length) {
  g_labels.push_back({kind, std::string(name, length)});
}

}  // namespace v8

int main() {
  // Any non-null address stands for the isolate: the stubs never look at it.
  auto* isolate = reinterpret_cast<v8::Isolate*>(0x1000);

  // Inactive: nothing is written, nothing is built.
  g_recording = false;
  reb::LabelNativeHost(isolate, reb::NativeHostLabelKind::kEvent, "click");
  reb::LabelNativePromise(isolate, "Response", "json");
  Check(g_labels.empty(), "an inactive isolate got a label");
  Check(g_active_queries == 2, "each inactive label asks once");

  g_recording = true;
  reb::LabelNativeHost(isolate, reb::NativeHostLabelKind::kEvent, "click");
  Check(g_labels.size() == 1 && g_labels[0].kind == 2 && g_labels[0].name == "click",
        "an event label keeps its kind and name");

  g_labels.clear();
  reb::LabelNativeHost(isolate, reb::NativeHostLabelKind::kTask, "");
  reb::LabelNativeHost(nullptr, reb::NativeHostLabelKind::kTask, "task");
  Check(g_labels.empty(), "an empty name or a null isolate got a label");

  // A long name is cut at the limit, never refused.
  const std::string long_name(reb::kNativeHostLabelMaxBytes * 3, 'a');
  reb::LabelNativeHost(isolate, reb::NativeHostLabelKind::kMessage, long_name);
  Check(g_labels.size() == 1 && g_labels[0].kind == 4 &&
            g_labels[0].name.size() == reb::kNativeHostLabelMaxBytes,
        "a long name is cut at the limit");

  // Embedded NUL bytes survive, since the length is explicit.
  g_labels.clear();
  const std::string with_nul("a\0b", 3);
  reb::LabelNativeHost(isolate, reb::NativeHostLabelKind::kTimer, with_nul);
  Check(g_labels.size() == 1 && g_labels[0].name == with_nul,
        "a name with a NUL byte is cut short");

  // A promise settled by a web API is named Class.property.
  g_labels.clear();
  reb::LabelNativePromise(isolate, "Response", "json");
  Check(g_labels.size() == 1 && g_labels[0].kind == 5 && g_labels[0].name == "Response.json",
        "a promise label is Class.property");
  g_labels.clear();
  reb::LabelNativePromise(isolate, "Window", nullptr);
  reb::LabelNativePromise(isolate, nullptr, "fetch");
  reb::LabelNativePromise(isolate, "Window", "");
  Check(g_labels.size() == 3 && g_labels[0].name == "Window" && g_labels[1].name == "fetch" &&
            g_labels[2].name == "Window",
        "a promise label with one name missing");
  g_labels.clear();
  reb::LabelNativePromise(isolate, nullptr, nullptr);
  reb::LabelNativePromise(isolate, "", "");
  Check(g_labels.empty(), "a promise label with no name got a label");

  std::cout << "Native host label check passed\n";
  return 0;
}
