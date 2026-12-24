// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "value_stubs.h"

#include <cmath>

namespace base {
namespace {

void WriteString(const std::string& text, std::string& out) {
  out += '"';
  for (std::size_t at = 0; at < text.size(); ++at) {
    const char unit = text[at];
    switch (unit) {
      case '"':
        out += "\\\"";
        break;
      case '\\':
        out += "\\\\";
        break;
      case '<':
        out += "\\u003C";
        break;
      default:
        if (static_cast<unsigned char>(unit) < 0x20) {
          char escaped[8];
          std::snprintf(escaped, sizeof(escaped), "\\u%04X", static_cast<unsigned>(unit));
          out += escaped;
        } else {
          out += unit;
        }
    }
  }
  out += '"';
}

struct Writer {
  bool omit_doubles;
  std::string& out;

  void Write(const DictValue& dict) {
    out += '{';
    bool first = true;
    for (const auto& [key, value] : dict.entries()) {
      if (!std::exchange(first, false)) {
        out += ',';
      }
      WriteString(key, out);
      out += ':';
      Write(value);
    }
    out += '}';
  }
  void Write(const ListValue& list) {
    out += '[';
    bool first = true;
    for (const Value& value : list) {
      if (!std::exchange(first, false)) {
        out += ',';
      }
      Write(value);
    }
    out += ']';
  }
  void Write(const Value& value) {
    if (const auto flag = value.GetIfBool()) {
      out += *flag ? "true" : "false";
    } else if (const auto number = value.GetIfInt()) {
      out += std::to_string(*number);
    } else if (const auto real = value.GetIfDouble()) {
      if (omit_doubles && std::floor(*real) == *real && std::abs(*real) < 9e18) {
        out += std::to_string(static_cast<long long>(*real));
      } else {
        char text[40];
        std::snprintf(text, sizeof(text), "%.17g", *real);
        out += text;
        if (out.find_first_of(".e", out.size() - std::string_view(text).size()) ==
            std::string::npos) {
          out += ".0";
        }
      }
    } else if (const std::string* text = value.GetIfString()) {
      WriteString(*text, out);
    } else if (const DictValue* dict = value.GetIfDict()) {
      Write(*dict);
    } else if (const ListValue* list = value.GetIfList()) {
      Write(*list);
    } else {
      out += "null";
    }
  }
};

struct Reader {
  std::string_view json;
  std::size_t at = 0;
  int depth = 0;

  bool Take(const std::string_view token) {
    Space();
    if (json.substr(at, token.size()) != token) {
      return false;
    }
    at += token.size();
    return true;
  }
  void Space() {
    while (at < json.size() && (json[at] == ' ' || (json[at] >= '\t' && json[at] <= '\r'))) {
      ++at;
    }
  }
  std::optional<unsigned> Unit() {
    if (at + 4 > json.size()) {
      return std::nullopt;
    }
    unsigned unit = 0;
    for (int index = 0; index < 4; ++index) {
      const std::size_t digit = std::string_view("0123456789abcdef")
                                    .find(static_cast<char>(json[at] | (json[at] >= 'A' ? 32 : 0)));
      if (digit == std::string_view::npos) {
        return std::nullopt;
      }
      unit = unit * 16 + static_cast<unsigned>(digit);
      ++at;
    }
    return unit;
  }
  static void Append(const unsigned code, std::string& out) {
    const auto put = [&out](const unsigned byte) { out += static_cast<char>(byte); };
    if (code < 0x80) {
      put(code);
    } else if (code < 0x800) {
      put(0xC0 | (code >> 6));
      put(0x80 | (code & 0x3F));
    } else if (code < 0x10000) {
      put(0xE0 | (code >> 12));
      put(0x80 | ((code >> 6) & 0x3F));
      put(0x80 | (code & 0x3F));
    } else {
      put(0xF0 | (code >> 18));
      put(0x80 | ((code >> 12) & 0x3F));
      put(0x80 | ((code >> 6) & 0x3F));
      put(0x80 | (code & 0x3F));
    }
  }
  std::optional<std::string> String() {
    if (!Take("\"")) {
      return std::nullopt;
    }
    std::string out;
    while (at < json.size() && json[at] != '"') {
      if (static_cast<unsigned char>(json[at]) < 0x20) {
        return std::nullopt;
      }
      if (json[at] != '\\') {
        out += json[at++];
        continue;
      }
      ++at;
      const char escape = at < json.size() ? json[at++] : '\0';
      const std::size_t simple = std::string_view("\"\\/bfnrt").find(escape);
      if (escape != '\0' && simple != std::string_view::npos) {
        out += "\"\\/\b\f\n\r\t"[simple];
        continue;
      }
      std::optional<unsigned> unit = escape == 'u' ? Unit() : std::nullopt;
      if (!unit || (*unit >= 0xDC00 && *unit < 0xE000)) {
        return std::nullopt;
      }
      unsigned code = *unit;
      if (code >= 0xD800 && code < 0xDC00) {
        if (json.substr(at, 2) != "\\u") {
          return std::nullopt;
        }
        at += 2;
        const std::optional<unsigned> low = Unit();
        if (!low || *low < 0xDC00 || *low > 0xDFFF) {
          return std::nullopt;
        }
        code = 0x10000 + ((code - 0xD800) << 10) + (*low - 0xDC00);
      }
      Append(code, out);
    }
    return Take("\"") ? std::optional(std::move(out)) : std::nullopt;
  }
  std::optional<Value> Any() {
    Space();
    if (at >= json.size() || depth > 200) {
      return std::nullopt;
    }
    if (json[at] == '"') {
      std::optional<std::string> text = String();
      return text ? std::optional<Value>(std::in_place, std::move(*text)) : std::nullopt;
    }
    if (json[at] == '{') {
      std::optional<DictValue> dict = Dict();
      return dict ? std::optional<Value>(std::in_place, std::move(*dict)) : std::nullopt;
    }
    if (Take("[")) {
      ++depth;
      ListValue list;
      if (!Take("]")) {
        do {
          std::optional<Value> item = Any();
          if (!item) {
            return std::nullopt;
          }
          list.Append(std::move(*item));
        } while (Take(","));
        if (!Take("]")) {
          return std::nullopt;
        }
      }
      --depth;
      return std::optional<Value>(std::in_place, std::move(list));
    }
    if (Take("true")) {
      return std::optional<Value>(std::in_place, true);
    }
    if (Take("false")) {
      return std::optional<Value>(std::in_place, false);
    }
    if (Take("null")) {
      return std::optional<Value>(std::in_place);
    }
    const std::size_t end = std::min(json.find_first_not_of("+-.0123456789eE", at), json.size());
    const std::string number(json.substr(at, end - at));
    if (number.empty()) {
      return std::nullopt;
    }
    at = end;
    const double value = std::strtod(number.c_str(), nullptr);
    if (number.find_first_of(".eE") == std::string::npos && value >= -2147483648.0 &&
        value <= 2147483647.0) {
      return std::optional<Value>(std::in_place, static_cast<int>(value));
    }
    return std::optional<Value>(std::in_place, value);
  }
  std::optional<DictValue> Dict() {
    if (!Take("{") || ++depth > 200) {
      return std::nullopt;
    }
    DictValue dict;
    if (!Take("}")) {
      do {
        std::optional<std::string> key = String();
        std::optional<Value> value = key && Take(":") ? Any() : std::nullopt;
        if (!value) {
          return std::nullopt;
        }
        dict.Set(*key, std::move(*value));
      } while (Take(","));
      if (!Take("}")) {
        return std::nullopt;
      }
    }
    --depth;
    return dict;
  }
};

}  // namespace

Value::Value() noexcept = default;
Value::Value(Value&&) noexcept = default;
Value& Value::operator=(Value&&) noexcept = default;
Value::~Value() = default;
Value::Value(const bool value) : data_(value) {}
Value::Value(const int value) : data_(value) {}
Value::Value(const double value) : data_(value) {}
Value::Value(const std::string_view value) : data_(std::string(value)) {}
Value::Value(const char* value) : data_(std::string(value)) {}
Value::Value(std::string&& value) noexcept : data_(std::move(value)) {}
Value::Value(DictValue&& value) noexcept : data_(std::make_unique<DictValue>(std::move(value))) {}
Value::Value(ListValue&& value) noexcept : data_(std::make_unique<ListValue>(std::move(value))) {}

std::optional<bool> Value::GetIfBool() const {
  const bool* value = std::get_if<bool>(&data_);
  return value ? std::optional(*value) : std::nullopt;
}
std::optional<int> Value::GetIfInt() const {
  const int* value = std::get_if<int>(&data_);
  return value ? std::optional(*value) : std::nullopt;
}
std::optional<double> Value::GetIfDouble() const {
  if (const std::optional<int> whole = GetIfInt()) {
    return *whole;
  }
  const double* value = std::get_if<double>(&data_);
  return value ? std::optional(*value) : std::nullopt;
}
const std::string* Value::GetIfString() const {
  return std::get_if<std::string>(&data_);
}
std::string* Value::GetIfString() {
  return std::get_if<std::string>(&data_);
}
const DictValue* Value::GetIfDict() const {
  const auto* value = std::get_if<std::unique_ptr<DictValue>>(&data_);
  return value ? value->get() : nullptr;
}
DictValue* Value::GetIfDict() {
  auto* value = std::get_if<std::unique_ptr<DictValue>>(&data_);
  return value ? value->get() : nullptr;
}
const ListValue* Value::GetIfList() const {
  const auto* value = std::get_if<std::unique_ptr<ListValue>>(&data_);
  return value ? value->get() : nullptr;
}
ListValue* Value::GetIfList() {
  auto* value = std::get_if<std::unique_ptr<ListValue>>(&data_);
  return value ? value->get() : nullptr;
}
Value Value::Clone() const {
  if (const auto flag = GetIfBool()) {
    return Value(*flag);
  }
  if (const auto whole = GetIfInt()) {
    return Value(*whole);
  }
  if (const auto real = GetIfDouble()) {
    return Value(*real);
  }
  if (const std::string* text = GetIfString()) {
    return Value(std::string_view(*text));
  }
  if (const DictValue* dict = GetIfDict()) {
    return Value(dict->Clone());
  }
  if (const ListValue* list = GetIfList()) {
    return Value(list->Clone());
  }
  return Value();
}

ListValue::ListValue() = default;
ListValue::ListValue(ListValue&&) noexcept = default;
ListValue& ListValue::operator=(ListValue&&) noexcept = default;
ListValue::~ListValue() = default;
void ListValue::Append(Value&& value) & {
  items_.push_back(std::move(value));
}
void ListValue::Append(const bool value) & {
  items_.emplace_back(value);
}
void ListValue::Append(const int value) & {
  items_.emplace_back(value);
}
void ListValue::Append(const std::string_view value) & {
  items_.emplace_back(value);
}
void ListValue::Append(std::string&& value) & {
  items_.emplace_back(std::move(value));
}
void ListValue::Append(DictValue&& value) & {
  items_.emplace_back(std::move(value));
}
ListValue ListValue::Clone() const {
  ListValue copy;
  for (const Value& value : items_) {
    copy.Append(value.Clone());
  }
  return copy;
}

DictValue::DictValue() = default;
DictValue::DictValue(DictValue&&) noexcept = default;
DictValue& DictValue::operator=(DictValue&&) noexcept = default;
DictValue::~DictValue() = default;
bool DictValue::Remove(const std::string_view key) {
  const auto found = entries_.find(key);
  if (found == entries_.end()) {
    return false;
  }
  entries_.erase(found);
  return true;
}
const Value* DictValue::Find(const std::string_view key) const {
  const auto found = entries_.find(key);
  return found == entries_.end() ? nullptr : &found->second;
}
Value* DictValue::Find(const std::string_view key) {
  const auto found = entries_.find(key);
  return found == entries_.end() ? nullptr : &found->second;
}
std::optional<bool> DictValue::FindBool(const std::string_view key) const {
  const Value* value = Find(key);
  return value ? value->GetIfBool() : std::nullopt;
}
std::optional<int> DictValue::FindInt(const std::string_view key) const {
  const Value* value = Find(key);
  return value ? value->GetIfInt() : std::nullopt;
}
std::optional<double> DictValue::FindDouble(const std::string_view key) const {
  const Value* value = Find(key);
  return value ? value->GetIfDouble() : std::nullopt;
}
const std::string* DictValue::FindString(const std::string_view key) const {
  const Value* value = Find(key);
  return value ? value->GetIfString() : nullptr;
}
std::string* DictValue::FindString(const std::string_view key) {
  Value* value = Find(key);
  return value ? value->GetIfString() : nullptr;
}
const DictValue* DictValue::FindDict(const std::string_view key) const {
  const Value* value = Find(key);
  return value ? value->GetIfDict() : nullptr;
}
DictValue* DictValue::FindDict(const std::string_view key) {
  Value* value = Find(key);
  return value ? value->GetIfDict() : nullptr;
}
const ListValue* DictValue::FindList(const std::string_view key) const {
  const Value* value = Find(key);
  return value ? value->GetIfList() : nullptr;
}
ListValue* DictValue::FindList(const std::string_view key) {
  Value* value = Find(key);
  return value ? value->GetIfList() : nullptr;
}
Value* DictValue::Set(const std::string_view key, Value&& value) & {
  return &entries_.insert_or_assign(std::string(key), std::move(value)).first->second;
}
Value* DictValue::Set(const std::string_view key, const bool value) & {
  return Set(key, Value(value));
}
Value* DictValue::Set(const std::string_view key, const int value) & {
  return Set(key, Value(value));
}
Value* DictValue::Set(const std::string_view key, const double value) & {
  return Set(key, Value(value));
}
Value* DictValue::Set(const std::string_view key, const std::string_view value) & {
  return Set(key, Value(value));
}
Value* DictValue::Set(const std::string_view key, const char* value) & {
  return Set(key, Value(value));
}
Value* DictValue::Set(const std::string_view key, std::string&& value) & {
  return Set(key, Value(std::move(value)));
}
Value* DictValue::Set(const std::string_view key, DictValue&& value) & {
  return Set(key, Value(std::move(value)));
}
Value* DictValue::Set(const std::string_view key, ListValue&& value) & {
  return Set(key, Value(std::move(value)));
}
DictValue DictValue::Clone() const {
  DictValue copy;
  for (const auto& [key, value] : entries_) {
    copy.Set(key, value.Clone());
  }
  return copy;
}

std::optional<DictValue> JSONReader::ReadDict(const std::string_view json, int) {
  Reader reader{.json = json};
  std::optional<DictValue> dict = reader.Dict();
  reader.Space();
  return reader.at == json.size() ? std::move(dict) : std::nullopt;
}

bool JSONWriter::WriteWithOptions(const ValueView node, const int options, std::string* json) {
  json->clear();
  Writer writer{.omit_doubles = (options & OPTIONS_OMIT_DOUBLE_TYPE_PRESERVATION) != 0,
                .out = *json};
  std::visit([&writer](const auto* value) { writer.Write(*value); }, node.value);
  return true;
}

}  // namespace base
