// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/renderer/native_console_runtime.h"

#include <algorithm>
#include <array>
#include <charconv>
#include <cmath>
#include <limits>
#include <memory>
#include <optional>
#include <set>
#include <string_view>
#include <vector>

#include "base/auto_reset.h"
#include "base/functional/bind.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_util.h"
#include "base/strings/utf_string_conversions.h"
#include "base/time/time.h"
#include "brave/components/reverse_engineering_browser/common/native_console_protocol.h"
#include "brave/components/reverse_engineering_browser/renderer/native_console_values.h"
#include "brave/components/reverse_engineering_browser/renderer/native_debugger_observation.h"
#include "brave/components/reverse_engineering_browser/renderer/native_script_cookie_sink.h"
#include "third_party/blink/public/platform/web_security_origin.h"
#include "third_party/blink/public/platform/web_string.h"
#include "third_party/blink/public/web/web_document.h"
#include "third_party/blink/public/web/web_element.h"
#include "third_party/blink/public/web/web_local_frame.h"
#include "url/origin.h"
#include "v8/include/v8-debug.h"
#include "v8/include/v8-native-console.h"
#include "v8/include/v8-native-stack.h"

namespace reb {
namespace {
using native_console::Count;
using native_console::Data;
using native_console::Failure;
using native_console::Inspectable;
using native_console::Key;
using native_console::Location;
using native_console::ReplResult;
using native_console::SetShown;
using native_console::Shown;

bool Identifier(std::string_view name) {
  if (name.empty())
    return false;
  auto first = [](char c) { return base::IsAsciiAlpha(c) || c == '_' || c == '$'; };
  if (!first(name.front()))
    return false;
  return std::all_of(name.begin(), name.end(),
                     [&](char c) { return first(c) || base::IsAsciiDigit(c); });
}
std::uint64_t FrameId(const blink::WebLocalFrame* frame) {
  if (!frame) {
    return 0;
  }
  // GetLocalFrameToken() returns by value; a reference into it would dangle.
  const base::UnguessableToken token = frame->GetLocalFrameToken().value();
  return NativeFrameIdOf(token.GetHighForSerialization(), token.GetLowForSerialization());
}
// A Console command's own throw is not a page exception.
bool g_running = false;
void ObserveThrow(v8::Isolate* isolate) {
  constexpr std::uint32_t kKinds = kNativeWatchUncaught | kNativeWatchCaught;
  if (g_running || !NativeDebuggerWatch::Armed(kKinds)) {
    return;
  }
  const std::uint64_t frame_id = FrameId(blink::WebLocalFrame::FrameForCurrentContext());
  if (!NativeDebuggerWatch::Wants(frame_id, kKinds)) {
    return;
  }
  const v8::NativeThrow thrown = v8::DescribeNativeThrow(isolate);
  if (thrown.catcher == v8::NativeThrowCatcher::kEmbedder) {
    return;
  }
  NativeStackFrame site;
  if (thrown.site.kind == v8::NativeStackFrameKind::kJavaScript && thrown.site.script_id != 0) {
    site = NativeDebuggerWatch::FunctionFrame(static_cast<int>(thrown.site.script_id),
                                              static_cast<int>(thrown.site.detail),
                                              static_cast<int>(thrown.site.position));
  }
  NativeDebuggerWatch::Exception(frame_id, thrown.catcher == v8::NativeThrowCatcher::kNone ? 1 : 2,
                                 site);
}
// The renderer's main-thread isolate, recorded before its first arm, so the
// observer follows every change of armed kinds, including a kept scope the
// browser replaces while no Console command runs.
v8::Isolate* g_watch_isolate = nullptr;
bool g_throw_observer = false;
void SyncThrowObserver() {
  const bool wanted = NativeDebuggerWatch::Armed(kNativeWatchUncaught | kNativeWatchCaught);
  if (!g_watch_isolate || wanted == g_throw_observer)
    return;
  v8::SetNativeThrowObserver(g_watch_isolate, wanted ? &ObserveThrow : nullptr);
  g_throw_observer = wanted;
}
void UseWatchIsolate(v8::Isolate* isolate) {
  if (g_watch_isolate || !isolate)
    return;
  g_watch_isolate = isolate;
  NativeDebuggerWatch::SetKindsChanged(&SyncThrowObserver);
}
}  // namespace

NativeConsoleRuntime::NativeConsoleRuntime() = default;

NativeConsoleRuntime::~NativeConsoleRuntime() {
  DocumentEnded();
}

void NativeConsoleRuntime::Reset() {
  retained_.clear();
  monitors_.clear();
  last_ = 0;
  messages_.Reset();
}
void NativeConsoleRuntime::Unwatch() {
  // The throw observer follows the armed kinds, so another document's arm
  // keeps it.
  if (watch_frame_ != 0)
    NativeDebuggerWatch::Disarm(watch_frame_);
  watch_frame_ = 0;
}
void NativeConsoleRuntime::DocumentStarted(v8::Isolate* isolate, blink::WebLocalFrame* frame) {
  document_ = frame->GetDocument().Token().value();
  frame_id_ = FrameId(frame);
  if (!NativeDebuggerWatch::HasScope())
    return;
  // The browser serializes the scope's origin with url::Origin, so compare the
  // document's own serialization: an opaque origin is "null" and never equals
  // a scope.
  const url::Origin origin = frame->GetSecurityOrigin();
  UseWatchIsolate(isolate);
  static_cast<void>(
      NativeDebuggerWatch::ArmScope(frame_id_, origin.Serialize(), frame->IsOutermostMainFrame()));
}
void NativeConsoleRuntime::WindowCleared(v8::Isolate* isolate, blink::WebLocalFrame* frame) {
  if (frame->GetDocument().Token().value() == document_)
    return;
  DocumentEnded();
  DocumentStarted(isolate, frame);
}
void NativeConsoleRuntime::DocumentEnded() {
  Unwatch();
  // A document the kept scope armed.
  if (frame_id_ != 0)
    NativeDebuggerWatch::Disarm(frame_id_);
  frame_id_ = 0;
  document_ = base::UnguessableToken();
}
base::DictValue NativeConsoleRuntime::Watch(v8::Isolate* isolate,
                                            blink::WebLocalFrame* frame,
                                            const base::DictValue& command) {
  // A refused watch leaves nothing armed on this document, so the caller
  // never guesses; a kept scope still arms later documents.
  UseWatchIsolate(isolate);
  Unwatch();
  NativeDebuggerWatch::Disarm(FrameId(frame));
  const auto* rules = command.FindDict("rules");
  if (!rules)
    return Failure("Watch rules must be an object");
  static constexpr std::array<std::string_view, 6> kKeys{"requests", "events",     "timers",
                                                         "csp",      "exceptions", "dom"};
  for (const auto [key, value] : *rules) {
    if (std::find(kKeys.begin(), kKeys.end(), key) == kKeys.end())
      return Failure("Watch rules name an unknown rule");
  }
  NativeWatchRules armed;
  const auto* requests = rules->FindList("requests");
  for (std::size_t i = 0; requests && i < requests->size(); ++i) {
    const auto* rule = (*requests)[i].GetIfDict();
    const auto* url = rule ? rule->FindString("url_contains") : nullptr;
    const auto* method = rule ? rule->FindString("method") : nullptr;
    if (!url || !armed.AddRequest(*url, method ? *method : std::string()))
      return Failure(
          "At most 32 request rules, each url_contains of 1 to 256 bytes and an uppercase method");
  }
  const auto* events = rules->FindList("events");
  for (std::size_t i = 0; events && i < events->size(); ++i) {
    if (!(*events)[i].is_string() || !armed.AddEvent((*events)[i].GetString()))
      return Failure("Event rules are 1 to 27 printable ASCII bytes, each once, at most 64");
  }
  armed.timers = rules->FindBool("timers").value_or(false);
  armed.csp = rules->FindBool("csp").value_or(false);
  const auto* exceptions = rules->FindString("exceptions");
  if (exceptions && *exceptions != "off" && *exceptions != "uncaught" && *exceptions != "all")
    return Failure("exceptions must be off, uncaught or all");
  armed.uncaught = exceptions && *exceptions != "off";
  armed.caught = exceptions && *exceptions == "all";
  const auto* dom = rules->FindList("dom");
  for (std::size_t i = 0; dom && i < dom->size(); ++i) {
    const auto* rule = (*dom)[i].GetIfDict();
    const auto* handle = rule ? rule->FindString("handle") : nullptr;
    const auto value = handle ? Lookup(isolate, *handle) : v8::Local<v8::Value>();
    const auto element =
        value.IsEmpty() ? blink::WebElement() : blink::WebElement::FromV8Value(isolate, value);
    if (element.IsNull())
      return Failure("DOM rules need a live Element handle from this document");
    if (!armed.AddDom(element.GetDomNodeId(), rule->FindBool("attributes").value_or(false),
                      rule->FindBool("subtree").value_or(false),
                      rule->FindBool("removal").value_or(false)))
      return Failure("At most 32 distinct elements, each watching attributes, subtree or removal");
  }
  const std::uint64_t frame_id = FrameId(frame);
  if (!NativeDebuggerWatch::Arm(frame_id, armed))
    return Failure("No capture session is active in this renderer; nothing was armed");
  watch_frame_ = frame_id;
  std::vector<std::string> parts;
  if (armed.request_count)
    parts.push_back(base::NumberToString(armed.request_count) + " request rules");
  if (armed.event_count)
    parts.push_back(base::NumberToString(armed.event_count) + " event types");
  if (armed.timers)
    parts.push_back("timers");
  if (armed.csp)
    parts.push_back("CSP violations");
  if (armed.uncaught)
    parts.push_back(armed.caught ? "all exceptions" : "uncaught exceptions");
  if (armed.dom_count)
    parts.push_back(base::NumberToString(armed.dom_count) + " elements");
  return base::DictValue()
      .Set("status", "ok")
      .Set("text", parts.empty() ? std::string("Watch rules cleared; nothing is armed")
                                 : "Watching " + base::JoinString(parts, ", ") +
                                       ". Records arrive through get_events; nothing pauses.");
}
void NativeConsoleRuntime::Message(std::u16string_view text,
                                   std::u16string_view source,
                                   std::u16string_view stack,
                                   unsigned line,
                                   int level) {
  static constexpr std::array levels{"debug", "info", "warning", "error"};
  auto record = base::DictValue()
                    .Set("url", Shown(source).text)
                    .Set("line", static_cast<int>(std::min(line, 2147483647u)))
                    .Set("level", levels[std::clamp(level, 0, 3)])
                    .Set("time", base::Time::Now().InMillisecondsFSinceUnixEpoch());
  SetShown(record, Shown(text));
  SetShown(record, Shown(stack), "stack", "stack_lone_surrogates");
  std::string encoded;
  if (base::JSONWriter::Write(record, &encoded))
    messages_.Push(std::move(encoded));
  else
    messages_.Drop();
}
std::uint64_t NativeConsoleRuntime::Retain(v8::Isolate* isolate,
                                           v8::Local<v8::Value> value,
                                           Kind kind) {
  if (next_handle_ == UINT64_MAX)
    return 0;
  const std::uint64_t id = next_handle_++;
  auto& retained = retained_[id];
  retained.kind = kind;
  retained.value.Reset(isolate, value);
  return id;
}
v8::Local<v8::Value> NativeConsoleRuntime::Lookup(v8::Isolate* isolate,
                                                  const std::string& handle,
                                                  Kind* kind) {
  std::uint64_t id = 0;
  if (!base::StringToUint64(handle, &id) || !id || base::NumberToString(id) != handle)
    return {};
  const auto found = retained_.find(id);
  if (found == retained_.end())
    return {};
  if (kind)
    *kind = found->second.kind;
  return found->second.value.Get(isolate);
}
base::DictValue NativeConsoleRuntime::Complete(v8::Isolate* isolate,
                                               v8::Local<v8::Context> context,
                                               const base::DictValue& command) {
  // Every match, from every object on the chain: a completion list is as long
  // as what the owner and its prototypes actually define.
  const auto* path = command.FindList("path");
  const auto* prefix = command.FindString("prefix");
  if (!path || !prefix)
    return Failure("Invalid completion path");
  std::vector<v8::Global<v8::String>> lexicals;
  v8::debug::GetNativeConsoleLexicalNames(context, &lexicals,
                                          std::numeric_limits<std::uint32_t>::max());
  v8::Local<v8::Value> owner = context->Global()->GetPrototype();
  for (const auto& component : *path) {
    if (owner.IsEmpty())
      return Failure("Completion owner is unavailable");
    if (!component.is_string() || !Identifier(component.GetString()))
      return Failure("Completion accepts identifier chains only");
    if (owner->StrictEquals(context->Global()->GetPrototype()) &&
        (component.GetString() == "window" || component.GetString() == "globalThis" ||
         component.GetString() == "self")) {
      owner = context->Global()->GetPrototype();
      continue;
    }
    if (component.GetString() == "$_") {
      owner = Lookup(isolate, base::NumberToString(last_));
      continue;
    }
    if (owner.IsEmpty() || !owner->IsObject())
      return Failure("Completion owner is unavailable");
    auto object = owner.As<v8::Object>();
    v8::Local<v8::Value> member;
    if (owner->StrictEquals(context->Global()->GetPrototype())) {
      for (const auto& lexical : lexicals)
        if (Shown(isolate, lexical.Get(isolate)).text == component.GetString()) {
          // The name is verified as a lexical binding, so this identifier lookup
          // cannot fall through to a page-global accessor. Side effects are denied.
          if (!v8::debug::EvaluateNativeConsole(isolate, lexical.Get(isolate),
                                                v8::debug::NativeConsoleEvaluationMode::kReadOnly)
                   .ToLocal(&member)) {
            return Failure("Completion lexical binding is unavailable");
          }
          break;
        }
    }
    // A prototype chain is finite and acyclic, and proxies stop the walk.
    while (member.IsEmpty() &&
           (Inspectable(object) || object->StrictEquals(context->Global()->GetPrototype()))) {
      member = Data(isolate, context, object, Key(isolate, component.GetString().c_str()));
      if (!member.IsEmpty())
        break;
      const auto prototype = object->GetPrototype();
      if (prototype.IsEmpty() || !prototype->IsObject())
        break;
      object = prototype.As<v8::Object>();
    }
    if (member.IsEmpty())
      return Failure("Completion stopped at an accessor or unavailable property");
    owner = member;
  }
  base::ListValue items;
  std::set<std::string> seen;
  if (path->empty())
    for (const auto& lexical : lexicals) {
      const auto name = Shown(isolate, lexical.Get(isolate)).text;
      if (Identifier(name) && name.starts_with(*prefix) && seen.insert(name).second)
        items.Append(base::DictValue()
                         .Set("name", name)
                         .Set("kind", "property")
                         .Set("signature", "lexical binding"));
    }
  while (!owner.IsEmpty() &&
         (Inspectable(owner) || owner->StrictEquals(context->Global()->GetPrototype()))) {
    auto object = owner.As<v8::Object>();
    v8::Local<v8::Array> names;
    if (!object
             ->GetOwnPropertyNames(context, static_cast<v8::PropertyFilter>(v8::SKIP_SYMBOLS),
                                   v8::KeyConversionMode::kConvertToString)
             .ToLocal(&names))
      break;
    for (std::uint32_t i = 0; i < names->Length(); ++i) {
      v8::Local<v8::Value> name;
      if (!names->Get(context, i).ToLocal(&name) || !name->IsString())
        continue;
      auto label = Shown(isolate, name.As<v8::String>()).text;
      if (!Identifier(label) || !label.starts_with(*prefix) || !seen.insert(label).second)
        continue;
      const auto data = Data(isolate, context, object, name.As<v8::Name>());
      base::DictValue item;
      item.Set("name", label);
      item.Set("kind", !data.IsEmpty() && data->IsFunction() ? "function" : "property");
      if (!data.IsEmpty() && data->IsFunction()) {
        const auto length = Data(isolate, context, data.As<v8::Object>(), Key(isolate, "length"));
        if (!length.IsEmpty() && length->IsNumber())
          item.Set("signature",
                   "(" + base::NumberToString(length.As<v8::Number>()->Value()) + " arguments)");
      }
      items.Append(std::move(item));
    }
    owner = object->GetPrototype();
  }
  return base::DictValue().Set("status", "ok").Set("items", std::move(items));
}
std::string NativeConsoleRuntime::Run(v8::Isolate* isolate,
                                      v8::Local<v8::Context> context,
                                      blink::WebLocalFrame* frame,
                                      const std::string& command,
                                      bool& took_messages) {
  const base::AutoReset<bool> running(&g_running, true);
  const auto parsed = base::JSONReader::ReadDict(command, base::JSON_PARSE_RFC);
  base::DictValue result;
  const auto* operation = parsed ? parsed->FindString("operation") : nullptr;
  v8::TryCatch exception(isolate);
  if (!operation)
    result = Failure("Malformed runtime command");
  else if (*operation == "poll") {
    took_messages = true;
    return messages_.Poll();
  } else if (*operation == "clear") {
    Reset();
    result.Set("status", "ok");
  } else if (*operation == "complete")
    result = Complete(isolate, context, *parsed);
  else if (*operation == "watch")
    result = Watch(isolate, frame, *parsed);
  else if (*operation == "unwatch") {
    Unwatch();
    result = base::DictValue().Set("status", "ok").Set("text", "Watch rules disarmed");
  } else if (*operation == "evaluate") {
    const auto* source = parsed->FindString("source");
    if (!source || source->empty() || source->find('\0') != std::string::npos)
      result = Failure("JavaScript must be non-empty without NUL");
    // V8's own bound: a source string's length is an int.
    else if (source->size() > static_cast<std::size_t>(std::numeric_limits<int>::max()))
      result = Failure("JavaScript is longer than V8 can hold in one string");
    else {
      v8::Local<v8::Value> value;
      bool success = false;
      auto kind = Kind::kValue;
      if (base::TrimWhitespaceASCII(*source, base::TRIM_ALL) == "$_" ||
          base::TrimWhitespaceASCII(*source, base::TRIM_ALL) == "$_;") {
        value = Lookup(isolate, base::NumberToString(last_), &kind);
        success = !value.IsEmpty();
      } else {
        // Fails, rather than crashing the renderer, when the decoded source
        // passes V8's string length.
        v8::Local<v8::String> text;
        success = v8::String::NewFromUtf8(isolate, source->data(), v8::NewStringType::kNormal,
                                          static_cast<int>(source->size()))
                      .ToLocal(&text);
        if (!success)
          result = Failure("JavaScript is longer than V8 can hold in one string");
        else
          success = v8::debug::EvaluateNativeConsole(isolate, text,
                                                     v8::debug::NativeConsoleEvaluationMode::kRepl)
                        .ToLocal(&value);
        kind = success && value->IsPromise() ? Kind::kRepl : Kind::kValue;
      }
      if (success && kind == Kind::kRepl) {
        const auto promise = value.As<v8::Promise>();
        promise->MarkAsHandled();
        if (promise->State() == v8::Promise::kRejected) {
          isolate->ThrowException(promise->Result());
          success = false;
        } else if (promise->State() == v8::Promise::kFulfilled) {
          value = ReplResult(isolate, context, promise->Result());
          success = !value.IsEmpty();
          kind = Kind::kValue;
        }
      }
      if (success) {
        last_ = Retain(isolate, value, kind);
        result.Set("status", "ok");
        result.Set("value", Value(isolate, context, value, kind));
      } else if (!result.FindString("status"))
        result = Failure("JavaScript failed");
    }
  } else if (*operation == "last") {
    auto kind = Kind::kValue;
    auto value = Lookup(isolate, base::NumberToString(last_), &kind);
    result = value.IsEmpty() ? Failure("Previous result was released or cleared")
                             : base::DictValue()
                                   .Set("status", "ok")
                                   .Set("value", Value(isolate, context, value, kind));
  } else {
    const auto* handle = parsed->FindString("handle");
    auto kind = Kind::kValue;
    auto value = handle ? Lookup(isolate, *handle, &kind) : v8::Local<v8::Value>();
    if (value.IsEmpty())
      result = Failure("Value was released, cleared, or belongs to another document");
    else if (*operation == "release" || *operation == "cancel") {
      std::uint64_t id = 0;
      if (base::StringToUint64(*handle, &id))
        retained_.erase(id);
      result.Set("status", "ok");
      result.Set("text", *operation == "cancel" ? "Stopped waiting; page work is not rolled back"
                                                : "Value released");
    } else if (*operation == "source") {
      if (!value->IsFunction() || value->IsProxy())
        result = Failure("Value is not an inspectable function");
      else {
        v8::Local<v8::String> source;
        if (value.As<v8::Function>()->FunctionProtoToString(context).ToLocal(&source)) {
          result.Set("status", "ok");
          SetShown(result, Shown(isolate, source));
        } else
          result = Failure("Function source unavailable");
      }
    } else if (*operation == "listeners" || *operation == "monitor" || *operation == "unmonitor") {
      auto node = blink::WebElement::FromV8Value(isolate, value);
      auto document = frame->GetDocument();
      const bool window = *operation == "listeners" && value->StrictEquals(context->Global());
      const bool global = window || (*operation == "listeners" && node.IsNull() &&
                                     value->StrictEquals(document.ToV8Value(isolate)));
      if (node.IsNull() && !global)
        result = Failure(*operation == "listeners"
                             ? "Select an Element, document or window to inspect its listeners"
                             : "Select an Element to monitor its events");
      else if (*operation == "listeners") {
        base::ListValue properties;
        // Every registered listener.
        constexpr unsigned kAll = std::numeric_limits<unsigned>::max();
        auto listeners = window   ? document.ConsoleWindowEventListeners(isolate, kAll)
                         : global ? document.ConsoleEventListeners(isolate, kAll)
                                  : node.ConsoleEventListeners(isolate, kAll);
        for (const auto& listener : listeners) {
          auto label = Shown(listener.type);
          label.text += std::string(listener.capture ? " capture" : "") +
                        (listener.passive ? " passive" : "") + (listener.once ? " once" : "");
          base::DictValue property;
          SetShown(property, std::move(label), "name", "name_lone_surrogates");
          properties.Append(std::move(property).Set(
              "value", listener.callback->IsUndefined()
                           ? base::DictValue()
                                 .Set("type", "accessor")
                                 .Set("text", "[Inline / Native callback: not inspected]")
                           : Value(isolate, context, listener.callback)));
        }
        result.Set("status", "ok");
        result.Set("properties", std::move(properties));
        result.Set("more", false);
        result.Set("offset", 0);
      } else if (*operation == "unmonitor") {
        std::erase_if(monitors_,
                      [&](const Monitor& monitor) { return monitor.element.Equals(node); });
        result.Set("status", "ok");
        result.Set("text", "Event monitoring stopped");
      } else {
        std::erase_if(monitors_,
                      [&](const Monitor& monitor) { return monitor.element.Equals(node); });
        Monitor monitor{node, {}};
        for (const char* type : {"click", "input", "keydown", "submit"}) {
          monitor.removals.push_back(node.AddConsoleEventListener(
              blink::WebString::FromUtf8(type),
              base::BindRepeating(
                  [](NativeConsoleRuntime* runtime, std::string type, blink::WebDOMEvent) {
                    runtime->Message(u"event: " + base::ASCIIToUTF16(type), u"", u"", 0, 1);
                  },
                  base::Unretained(this), std::string(type))));
        }
        monitors_.push_back(std::move(monitor));
        result.Set("status", "ok");
        result.Set("text",
                   "Monitoring click, input, keydown and submit until unmonitorEvents or the "
                   "page navigates");
      }
    } else if (*operation == "inspect") {
      // Any member position a JavaScript array or typed array can have, up to
      // 2^53 - 1, which a JSON number and a double both hold exactly.
      const auto offset = parsed->FindDouble("offset");
      result =
          !offset || *offset < 0 || *offset > 9007199254740991.0 || *offset != std::floor(*offset)
              ? Failure("Invalid property offset")
              : Properties(isolate, context, value, kind, static_cast<std::uint64_t>(*offset));
    } else if (*operation == "await") {
      if (!value->IsPromise())
        result = Failure("Value is not a promise");
      else {
        const auto promise = value.As<v8::Promise>();
        if (promise->State() == v8::Promise::kPending)
          result.Set("status", "pending");
        else {
          const bool rejected = promise->State() == v8::Promise::kRejected;
          auto settled = promise->Result();
          if (kind == Kind::kRepl && !rejected)
            settled = ReplResult(isolate, context, settled);
          if (settled.IsEmpty())
            result = Failure("Malformed engine REPL result");
          else {
            last_ = Retain(isolate, settled);
            result.Set("status", rejected ? "rejected" : "ok");
            result.Set("value", Value(isolate, context, settled));
          }
        }
      }
    } else if (*operation == "store" && kind == Kind::kRepl) {
      result = Failure("Await this REPL evaluation before storing its result");
    } else if (*operation == "store" && kind == Kind::kEntries) {
      result = Failure("These are the entries of a collection; store the collection itself");
    } else if (*operation == "store") {
      // The first free tempN. A page defines finitely many, so this ends; a
      // failed lookup stops it rather than guessing.
      std::string name;
      for (;;) {
        name = "temp" + base::NumberToString(next_temp_++);
        const auto taken = context->Global()->HasOwnProperty(context, Key(isolate, name.c_str()));
        if (taken.IsNothing()) {
          name.clear();
          break;
        }
        if (!taken.FromJust())
          break;
      }
      // CreateDataProperty defines an own data property without invoking a
      // setter. Storing is an explicit, visible mutation in the experiment.
      if (!name.empty() && context->Global()
                               ->CreateDataProperty(context, Key(isolate, name.c_str()), value)
                               .FromMaybe(false)) {
        result.Set("status", "ok");
        result.Set("text", "window." + name);
      } else
        result = Failure("Could not store temporary value");
    } else
      result = Failure("Unknown runtime operation");
  }
  if (exception.HasCaught() && !exception.HasTerminated()) {
    const auto message = exception.Message();
    result.Set("status", "exception");
    if (!message.IsEmpty()) {
      SetShown(result, Shown(isolate, message->Get()));
      result.Set("location", Location(isolate, message->GetScriptResourceName(),
                                      message->GetLineNumber(context).FromMaybe(1),
                                      message->GetStartColumn(context).FromMaybe(0) + 1));
      base::ListValue stack;
      auto trace = message->GetStackTrace();
      if (trace.IsEmpty() && !exception.Exception().IsEmpty())
        trace = v8::Exception::GetStackTrace(exception.Exception());
      // Every frame V8 captured.
      if (!trace.IsEmpty())
        for (int i = 0; i < trace->GetFrameCount(); ++i) {
          auto entry = trace->GetFrame(isolate, i);
          auto row = Location(isolate, entry->GetScriptNameOrSourceURL(), entry->GetLineNumber(),
                              entry->GetColumn());
          SetShown(row, Shown(isolate, entry->GetFunctionName()), "function",
                   "function_lone_surrogates");
          stack.Append(std::move(row));
        }
      result.Set("stack", std::move(stack));
    }
  }
  std::string encoded;
  if (!base::JSONWriter::Write(result, &encoded))
    return "{\"status\":\"error\",\"text\":\"Result could not be serialized\"}";
  return encoded;
}
}  // namespace reb
