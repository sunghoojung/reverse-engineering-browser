// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_CONSOLE_VALUES_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_CONSOLE_VALUES_H_

#include <cstdint>
#include <string>
#include <string_view>

#include "base/values.h"
#include "third_party/blink/public/platform/web_string.h"
#include "v8/include/v8.h"

// Reading a page's values for the Console. Nothing here runs page code: a
// getter, a proxy and a host interceptor are named, never called.
namespace reb::native_console {

// A page text as the Console shows it: whole, with each lone surrogate, which
// UTF-8 cannot hold, as one U+FFFD and counted, as the evidence store and the
// pausing debugger show them.
struct ShownText {
  std::string text;
  int lone_surrogates = 0;
};
ShownText Shown(v8::Isolate* isolate, v8::Local<v8::String> value);
ShownText Shown(const blink::WebString& value);
ShownText Shown(std::u16string_view value);

// Sets `field`, and `count_field` to the lone surrogates when there are any.
void SetShown(base::DictValue& row,
              ShownText shown,
              std::string_view field = "text",
              std::string_view count_field = "lone_surrogates");

// A JSON number for a count or position that may pass 2^31.
base::Value Count(std::uint64_t value);

v8::Local<v8::String> Key(v8::Isolate* isolate, const char* text);

// An ordinary object, whose descriptors V8 answers itself.
bool Inspectable(v8::Local<v8::Value> value);

// The value of an own data property, or nothing for a getter, a missing
// property and an object that is not Inspectable (or the global object).
v8::Local<v8::Value> Data(v8::Isolate* isolate,
                          v8::Local<v8::Context> context,
                          v8::Local<v8::Object> object,
                          v8::Local<v8::Name> key);

// The value inside V8's own REPL result record. Only for a promise that REPL
// evaluation returned, never for one the page supplied.
v8::Local<v8::Value> ReplResult(v8::Isolate* isolate,
                                v8::Local<v8::Context> context,
                                v8::Local<v8::Value> value);

base::DictValue Failure(std::string_view text);

base::DictValue Location(v8::Isolate* isolate, v8::Local<v8::Value> resource, int line, int column);

}  // namespace reb::native_console
#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_CONSOLE_VALUES_H_
