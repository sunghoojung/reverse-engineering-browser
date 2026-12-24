// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/renderer/native_console_values.h"

#include <algorithm>
#include <array>
#include <charconv>
#include <cmath>
#include <limits>
#include <memory>
#include <optional>
#include <utility>

#include "base/compiler_specific.h"
#include "base/containers/span.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "brave/components/reverse_engineering_browser/renderer/native_console_runtime.h"
#include "third_party/blink/public/web/web_element.h"

namespace reb {
namespace native_console {
namespace {

// A high surrogate without a low one after it, or a low one without a high one
// before it.
template <typename Units>
int LoneSurrogates(const Units& units) {
  int count = 0;
  bool open = false;
  for (const auto unit : units) {
    const bool low = (unit & 0xFC00) == 0xDC00;
    if (open != low)
      ++count;
    open = (unit & 0xFC00) == 0xD800;
  }
  return count + (open ? 1 : 0);
}

}  // namespace

// Every text a reply carries is whole: a value, a name, a source or a message
// is never cut to fit a record.
ShownText Shown(v8::Isolate* isolate, v8::Local<v8::String> value) {
  ShownText shown;
  if (value.IsEmpty())
    return shown;
  // U+FFFD has the same UTF-8 length as the surrogate it stands for, so the
  // measured size is exact.
  shown.text.resize(value->Utf8Length(isolate));
  shown.text.resize(value->WriteUtf8(isolate, shown.text.data(), shown.text.size(),
                                     v8::String::WriteFlags::kReplaceInvalidUtf8));
  const v8::String::ValueView view(isolate, value);
  if (!view.is_one_byte()) {
    // SAFETY: the view owns `length()` units until it goes out of scope.
    shown.lone_surrogates =
        LoneSurrogates(UNSAFE_BUFFERS(base::span<const uint16_t>(view.data16(), view.length())));
  }
  return shown;
}
ShownText Shown(const blink::WebString& value) {
  return Shown(value.Utf16());
}
ShownText Shown(std::u16string_view value) {
  return {base::UTF16ToUTF8(value), LoneSurrogates(value)};
}

void SetShown(base::DictValue& row,
              ShownText shown,
              std::string_view field,
              std::string_view count_field) {
  row.Set(field, std::move(shown.text));
  if (shown.lone_surrogates != 0)
    row.Set(count_field, shown.lone_surrogates);
}

// base::Value integers are 32 bits; doubles hold every index exactly.
base::Value Count(std::uint64_t value) {
  if (value <= static_cast<std::uint64_t>(std::numeric_limits<int>::max()))
    return base::Value(static_cast<int>(value));
  return base::Value(static_cast<double>(value));
}
v8::Local<v8::String> Key(v8::Isolate* isolate, const char* text) {
  return v8::String::NewFromUtf8(isolate, text).ToLocalChecked();
}
bool Inspectable(v8::Local<v8::Value> value) {
  if (!value->IsObject() || value->IsProxy())
    return false;
  const auto object = value.As<v8::Object>();
  // V8 marks buffers and their views as capable of embedder slots. That
  // classification is not a host callback: native indexed descriptors remain
  // safe. Actual interceptors and proxies stay excluded.
  return !object->HasNamedLookupInterceptor() && !object->HasIndexedLookupInterceptor() &&
         (!object->IsApiWrapper() || value->IsArrayBufferView() || value->IsArrayBuffer() ||
          value->IsSharedArrayBuffer());
}
// Descriptors are read only on ordinary objects. The descriptor itself is an
// engine-created plain object, so reading its data fields cannot call a getter.
v8::Local<v8::Value> Data(v8::Isolate* isolate,
                          v8::Local<v8::Context> context,
                          v8::Local<v8::Object> object,
                          v8::Local<v8::Name> key) {
  if (!Inspectable(object) && !object->StrictEquals(context->Global()->GetPrototype()))
    return {};
  v8::Local<v8::Value> descriptor;
  if (!object->GetOwnPropertyDescriptor(context, key).ToLocal(&descriptor) ||
      !descriptor->IsObject())
    return {};
  auto record = descriptor.As<v8::Object>();
  if (!record->HasOwnProperty(context, Key(isolate, "value")).FromMaybe(false))
    return {};
  v8::Local<v8::Value> result;
  if (!record->Get(context, Key(isolate, "value")).ToLocal(&result))
    return {};
  return result;
}
// V8 REPL evaluation returns an engine-owned promise whose fulfilled result
// is a null-prototype record.
v8::Local<v8::Value> ReplResult(v8::Isolate* isolate,
                                v8::Local<v8::Context> context,
                                v8::Local<v8::Value> value) {
  if (!Inspectable(value) || !value.As<v8::Object>()->GetPrototype()->IsNull())
    return {};
  return Data(isolate, context, value.As<v8::Object>(), Key(isolate, ".repl_result"));
}
base::DictValue Failure(std::string_view text) {
  return base::DictValue().Set("status", "error").Set("text", text);
}
base::DictValue Location(v8::Isolate* isolate,
                         v8::Local<v8::Value> resource,
                         int line,
                         int column) {
  return base::DictValue()
      .Set("url", !resource.IsEmpty() && resource->IsString()
                      ? Shown(isolate, resource.As<v8::String>()).text
                      : "")
      .Set("line", std::max(1, line))
      .Set("column", std::max(1, column));
}

}  // namespace native_console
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
using native_console::ShownText;

ShownText Join(ShownText left, std::string_view between, ShownText right) {
  left.text += between;
  left.text += right.text;
  left.lone_surrogates += right.lone_surrogates;
  return left;
}
ShownText Sized(ShownText name, std::uint64_t size) {
  name.text += "(" + base::NumberToString(size) + ")";
  return name;
}

// V8 reads the class name from the object's map, and `Symbol.toStringTag` only
// where it is plain data, so the page is not called.
ShownText ClassName(v8::Isolate* isolate, v8::Local<v8::Object> object) {
  auto name = Shown(isolate, object->GetConstructorName());
  return name.text.empty() ? ShownText{"Object"} : name;
}

// What reading `key` gives where that runs no page code: plain data of the
// object or of its prototypes. An accessor ends the search, because it hides
// whatever is behind it.
v8::Local<v8::Value> InheritedData(v8::Isolate* isolate,
                                   v8::Local<v8::Context> context,
                                   v8::Local<v8::Object> object,
                                   v8::Local<v8::Name> key) {
  while (Inspectable(object)) {
    const auto data = Data(isolate, context, object, key);
    if (!data.IsEmpty() || object->HasOwnProperty(context, key).FromMaybe(true))
      return data;
    const auto prototype = object->GetPrototype();
    if (prototype.IsEmpty() || !prototype->IsObject())
      break;
    object = prototype.As<v8::Object>();
  }
  return {};
}

// `name: message`, as Error.prototype.toString joins them. A class that
// extends Error without a name of its own inherits "Error", so its class name
// says more.
ShownText ErrorText(v8::Isolate* isolate,
                    v8::Local<v8::Context> context,
                    v8::Local<v8::Object> error) {
  const auto text = [&](const char* key) {
    const auto value = InheritedData(isolate, context, error, Key(isolate, key));
    return !value.IsEmpty() && value->IsString() ? Shown(isolate, value.As<v8::String>())
                                                 : ShownText();
  };
  auto name = text("name");
  if (name.text.empty() || name.text == "Error")
    name = ClassName(isolate, error);
  const auto message = text("message");
  return message.text.empty() ? name : Join(name, ": ", message);
}

ShownText DateText(v8::Isolate* isolate, v8::Local<v8::Date> date) {
  return std::isnan(date->ValueOf()) ? ShownText{"Invalid Date"}
                                     : Shown(isolate, date->ToISOString());
}

ShownText RegExpText(v8::Isolate* isolate, v8::Local<v8::RegExp> expression) {
  static constexpr std::array<std::pair<v8::RegExp::Flags, char>, 9> kLetters{{
      {v8::RegExp::kHasIndices, 'd'},
      {v8::RegExp::kGlobal, 'g'},
      {v8::RegExp::kIgnoreCase, 'i'},
      {v8::RegExp::kLinear, 'l'},
      {v8::RegExp::kMultiline, 'm'},
      {v8::RegExp::kDotAll, 's'},
      {v8::RegExp::kUnicode, 'u'},
      {v8::RegExp::kUnicodeSets, 'v'},
      {v8::RegExp::kSticky, 'y'},
  }};
  ShownText flags;
  for (const auto& [flag, letter] : kLetters)
    if (expression->GetFlags() & flag)
      flags.text += letter;
  return Join(Join({}, "/", Shown(isolate, expression->GetSource())), "/", flags);
}

// A collection V8 can list the entries of, without calling the page's iterator.
bool HasEntries(v8::Local<v8::Value> value) {
  return value->IsMap() || value->IsSet() || value->IsWeakMap() || value->IsWeakSet() ||
         value->IsMapIterator() || value->IsSetIterator();
}
struct Entries {
  v8::Local<v8::Array> list;
  // A key and its value follow each other in `list`.
  bool keyed = false;
  std::uint32_t size() const { return keyed ? list->Length() / 2 : list->Length(); }
};
std::optional<Entries> EntriesOf(v8::Local<v8::Value> value) {
  Entries entries;
  if (!HasEntries(value) ||
      !value.As<v8::Object>()->PreviewEntries(&entries.keyed).ToLocal(&entries.list))
    return std::nullopt;
  return entries;
}

// The value a Number, String, Boolean, Symbol or BigInt object holds.
v8::Local<v8::Value> PrimitiveValue(v8::Isolate* isolate, v8::Local<v8::Value> value) {
  if (value->IsNumberObject())
    return v8::Number::New(isolate, value.As<v8::NumberObject>()->ValueOf());
  if (value->IsStringObject())
    return value.As<v8::StringObject>()->ValueOf();
  if (value->IsBooleanObject())
    return v8::Boolean::New(isolate, value.As<v8::BooleanObject>()->ValueOf());
  if (value->IsSymbolObject())
    return value.As<v8::SymbolObject>()->ValueOf();
  if (value->IsBigIntObject())
    return value.As<v8::BigIntObject>()->ValueOf();
  return {};
}

const char* PromiseState(v8::Local<v8::Promise> promise) {
  switch (promise->State()) {
    case v8::Promise::kPending:
      return "pending";
    case v8::Promise::kFulfilled:
      return "fulfilled";
    case v8::Promise::kRejected:
      return "rejected";
  }
}

ShownText SymbolText(v8::Isolate* isolate, v8::Local<v8::Symbol> symbol) {
  const auto description = symbol->Description(isolate);
  auto text = Join({"Symbol"}, "(",
                   !description.IsEmpty() && description->IsString()
                       ? Shown(isolate, description.As<v8::String>())
                       : ShownText());
  text.text += ")";
  return text;
}

std::string NumberText(double number) {
  if (std::isnan(number))
    return "NaN";
  if (std::isinf(number))
    return number < 0 ? "-Infinity" : "Infinity";
  if (number == 0 && std::signbit(number))
    return "-0";
  std::array<char, 128> buffer{};
  const auto converted = std::to_chars(buffer.data(), std::to_address(buffer.end()), number);
  return std::string(buffer.data(), converted.ptr);
}

}  // namespace

base::DictValue NativeConsoleRuntime::Value(v8::Isolate* isolate,
                                            v8::Local<v8::Context> context,
                                            v8::Local<v8::Value> value,
                                            Kind kind) {
  base::DictValue result;
  std::string type = "object";
  ShownText text;
  if (value->IsUndefined()) {
    type = text.text = "undefined";
  } else if (value->IsNull()) {
    type = text.text = "null";
  } else if (value->IsBoolean()) {
    type = "boolean";
    text.text = value.As<v8::Boolean>()->Value() ? "true" : "false";
  } else if (value->IsString()) {
    type = "string";
    text = Shown(isolate, value.As<v8::String>());
  } else if (value->IsNumber()) {
    type = "number";
    text.text = NumberText(value.As<v8::Number>()->Value());
  } else if (value->IsBigInt()) {
    type = "bigint";
    // BigInt formatting is engine code and calls nothing the page defined.
    v8::Local<v8::String> number;
    if (value->ToString(context).ToLocal(&number))
      text.text = Shown(isolate, number).text + "n";
  } else if (value->IsSymbol()) {
    type = "symbol";
    text = SymbolText(isolate, value.As<v8::Symbol>());
  } else if (value->IsProxy()) {
    text.text = "Proxy (inspection blocked)";
  } else if (value->IsFunction()) {
    type = "function";
    const auto function = value.As<v8::Function>();
    const auto name = function->GetName();
    text = Join({"ƒ"}, " ", name->IsString() ? Shown(isolate, name.As<v8::String>()) : ShownText());
    text.text += "(…)";
    result.Set("location", Location(isolate, function->GetScriptOrigin().ResourceName(),
                                    function->GetScriptLineNumber() + 1,
                                    function->GetScriptColumnNumber() + 1));
  } else if (value->IsPromise()) {
    type = "promise";
    text.text = std::string("Promise {<") + PromiseState(value.As<v8::Promise>()) + ">}";
  } else {
    const auto object = value.As<v8::Object>();
    const auto element = blink::WebElement::FromV8Value(isolate, value);
    if (!element.IsNull()) {
      text = Join({}, "<", Shown(element.TagName()));
      if (!element.GetIdAttribute().IsEmpty())
        text = Join(std::move(text), "#", Shown(element.GetIdAttribute()));
      text.text += ">";
    } else if (value->IsNativeError()) {
      text = ErrorText(isolate, context, object);
    } else if (value->IsDate()) {
      text = DateText(isolate, value.As<v8::Date>());
    } else if (value->IsRegExp()) {
      text = RegExpText(isolate, value.As<v8::RegExp>());
    } else {
      text = ClassName(isolate, object);
      if (value->IsArray())
        text = Sized(std::move(text), value.As<v8::Array>()->Length());
      else if (value->IsTypedArray())
        text = Sized(std::move(text), value.As<v8::TypedArray>()->Length());
      else if (value->IsMap())
        text = Sized(std::move(text), value.As<v8::Map>()->Size());
      else if (value->IsSet())
        text = Sized(std::move(text), value.As<v8::Set>()->Size());
      else if (value->IsArrayBuffer())
        text.text +=
            "(" + base::NumberToString(value.As<v8::ArrayBuffer>()->ByteLength()) + " bytes)";
      else if (value->IsSharedArrayBuffer())
        text.text +=
            "(" + base::NumberToString(value.As<v8::SharedArrayBuffer>()->ByteLength()) + " bytes)";
    }
  }
  if (value->IsObject() || value->IsSymbol()) {
    const auto handle = Retain(isolate, value, kind);
    if (handle)
      result.Set("handle", base::NumberToString(handle));
  }
  // Not a promise that a command returned: the command, at its top-level await.
  if (kind == Kind::kRepl)
    result.Set("top_level_await", true);
  result.Set("type", type);
  SetShown(result, std::move(text));
  return result;
}

void NativeConsoleRuntime::AppendInternal(v8::Isolate* isolate,
                                          v8::Local<v8::Context> context,
                                          v8::Local<v8::Value> value,
                                          Kind kind,
                                          base::ListValue& properties) {
  const auto append = [&](const char* name, base::DictValue shown) {
    properties.Append(
        base::DictValue().Set("name", name).Set("internal", true).Set("value", std::move(shown)));
  };
  if (const auto prototype = value.As<v8::Object>()->GetPrototype();
      !prototype.IsEmpty() && !prototype->IsNull())
    append("[[Prototype]]", Value(isolate, context, prototype));
  if (const auto primitive = PrimitiveValue(isolate, value); !primitive.IsEmpty())
    append("[[PrimitiveValue]]", Value(isolate, context, primitive));
  if (value->IsPromise()) {
    const auto promise = value.As<v8::Promise>();
    append("[[PromiseState]]",
           base::DictValue().Set("type", "string").Set("text", PromiseState(promise)));
    if (promise->State() != v8::Promise::kPending) {
      auto settled = promise->Result();
      if (kind == Kind::kRepl && promise->State() == v8::Promise::kFulfilled)
        settled = ReplResult(isolate, context, settled);
      if (!settled.IsEmpty())
        append("[[PromiseResult]]", Value(isolate, context, settled));
    }
  }
  if (HasEntries(value)) {
    // The size of a Map or a Set needs no copy of its entries.
    std::optional<std::uint64_t> size;
    if (value->IsMap())
      size = value.As<v8::Map>()->Size();
    else if (value->IsSet())
      size = value.As<v8::Set>()->Size();
    else if (const auto entries = EntriesOf(value))
      size = entries->size();
    base::DictValue shown;
    shown.Set("type", "object");
    shown.Set("text", size ? "Array(" + base::NumberToString(*size) + ")" : "Entries");
    // A handle of its own for the same collection, which reads its entries.
    if (const auto handle = Retain(isolate, value, Kind::kEntries))
      shown.Set("handle", base::NumberToString(handle));
    append("[[Entries]]", std::move(shown));
  }
}

base::DictValue NativeConsoleRuntime::Properties(v8::Isolate* isolate,
                                                 v8::Local<v8::Context> context,
                                                 v8::Local<v8::Value> value,
                                                 Kind kind,
                                                 std::uint64_t offset) {
  // A page of 16 members per inspect; the owner pages on to the last one.
  constexpr std::uint64_t kPage = 16;
  const auto element = blink::WebElement::FromV8Value(isolate, value);
  if (!element.IsNull()) {
    base::ListValue properties;
    auto property = [&](const char* name, const blink::WebString& text) {
      auto shown = base::DictValue().Set("type", "string");
      SetShown(shown, Shown(text));
      properties.Append(base::DictValue().Set("name", name).Set("value", std::move(shown)));
    };
    property("tagName", element.TagName());
    property("id", element.GetIdAttribute());
    property("class", element.GetAttribute(blink::WebString::FromUtf8("class")));
    property("textContent", element.TextContent());
    auto child = element.FirstChild();
    if (!child.IsNull())
      properties.Append(base::DictValue()
                            .Set("name", "firstChild")
                            .Set("value", Value(isolate, context, child.ToV8Value(isolate))));
    return base::DictValue()
        .Set("status", "ok")
        .Set("properties", std::move(properties))
        .Set("more", false)
        .Set("offset", 0);
  }
  if (kind == Kind::kEntries) {
    // The collection as it is now: V8 copies its entries, not the page, so the
    // iterator the page may have replaced is not called.
    const auto entries = EntriesOf(value);
    if (!entries)
      return Failure("V8 could not list the entries");
    const std::uint64_t count = entries->size();
    const auto end = offset >= count ? count : std::min(count, offset + kPage);
    base::ListValue properties;
    const auto member = [&](std::uint64_t index) {
      v8::Local<v8::Value> read;
      return entries->list->Get(context, static_cast<std::uint32_t>(index)).ToLocal(&read)
                 ? Value(isolate, context, read)
                 : base::DictValue().Set("type", "undefined").Set("text", "[Unavailable]");
    };
    for (std::uint64_t index = offset; index < end; ++index) {
      auto row = base::DictValue().Set("name", base::NumberToString(index)).Set("internal", true);
      if (entries->keyed) {
        row.Set("key", member(2 * index));
        row.Set("value", member(2 * index + 1));
      } else {
        row.Set("value", member(index));
      }
      properties.Append(std::move(row));
    }
    return base::DictValue()
        .Set("status", "ok")
        .Set("properties", std::move(properties))
        .Set("more", end < count)
        .Set("offset", Count(end));
  }
  if (!Inspectable(value))
    return Failure("Proxy, host interceptor or non-object: automatic property access is blocked");
  const auto object = value.As<v8::Object>();
  if (value->IsArray() || value->IsTypedArray()) {
    const std::uint64_t length =
        value->IsArray() ? value.As<v8::Array>()->Length() : value.As<v8::TypedArray>()->Length();
    const auto end = offset >= length ? length : std::min(length, offset + kPage);
    base::ListValue properties;
    for (std::uint64_t index = offset; index < end; ++index) {
      auto member =
          Data(isolate, context, object, Key(isolate, base::NumberToString(index).c_str()));
      properties.Append(
          base::DictValue()
              .Set("name", base::NumberToString(index))
              .Set("value",
                   member.IsEmpty()
                       ? base::DictValue().Set("type", "accessor").Set("text", "[Empty / Accessor]")
                       : Value(isolate, context, member)));
    }
    return base::DictValue()
        .Set("status", "ok")
        .Set("properties", std::move(properties))
        .Set("more", end < length)
        .Set("offset", Count(end));
  }
  v8::Local<v8::Array> names;
  if (!object
           ->GetOwnPropertyNames(context, v8::ALL_PROPERTIES,
                                 v8::KeyConversionMode::kConvertToString)
           .ToLocal(&names))
    return Failure("Property enumeration failed");
  base::ListValue properties;
  const std::uint64_t count = names->Length();
  const auto end = offset >= count ? count : std::min(count, offset + kPage);
  for (auto i = static_cast<std::uint32_t>(std::min(offset, count)); i < end; ++i) {
    v8::Local<v8::Value> name;
    if (!names->Get(context, i).ToLocal(&name) || !name->IsName())
      continue;
    v8::Local<v8::Value> descriptor;
    if (!object->GetOwnPropertyDescriptor(context, name.As<v8::Name>()).ToLocal(&descriptor) ||
        !descriptor->IsObject())
      continue;
    base::DictValue property;
    SetShown(property,
             name->IsString() ? Shown(isolate, name.As<v8::String>())
                              : SymbolText(isolate, name.As<v8::Symbol>()),
             "name", "name_lone_surrogates");
    if (name->IsSymbol())
      property.Set("symbol", true);
    auto data = Data(isolate, context, object, name.As<v8::Name>());
    if (data.IsEmpty()) {
      property.Set("accessor", true);
      property.Set("value",
                   base::DictValue().Set("type", "accessor").Set("text", "[Getter / Setter]"));
    } else {
      property.Set("accessor", false);
      property.Set("value", Value(isolate, context, data));
    }
    properties.Append(std::move(property));
  }
  if (offset == 0)
    AppendInternal(isolate, context, value, kind, properties);
  return base::DictValue()
      .Set("status", "ok")
      .Set("properties", std::move(properties))
      .Set("more", end < count)
      .Set("offset", Count(end));
}
}  // namespace reb
