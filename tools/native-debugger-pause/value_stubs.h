// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// base::Value and its JSON, working. The reader is as strict as the pinned one
// in the ways these files depend on: a lone surrogate escape makes the whole
// text unreadable, and nesting stops at 200.
#ifndef REB_TOOLS_NATIVE_DEBUGGER_PAUSE_VALUE_STUBS_H_
#define REB_TOOLS_NATIVE_DEBUGGER_PAUSE_VALUE_STUBS_H_

#include <functional>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <variant>
#include <vector>

#include "base_stubs.h"

namespace base {

class DictValue;
class ListValue;

class Value {
 public:
  Value() noexcept;
  Value(Value&&) noexcept;
  Value& operator=(Value&&) noexcept;
  Value(const Value&) = delete;
  Value& operator=(const Value&) = delete;
  ~Value();
  explicit Value(bool value);
  explicit Value(int value);
  explicit Value(double value);
  explicit Value(std::string_view value);
  explicit Value(const char* value);
  explicit Value(std::string&& value) noexcept;
  explicit Value(DictValue&& value) noexcept;
  explicit Value(ListValue&& value) noexcept;
  template <typename T>
  explicit Value(const T*) = delete;
  bool is_none() const { return data_.index() == 0; }
  bool is_string() const { return GetIfString() != nullptr; }
  const std::string& GetString() const { return *GetIfString(); }
  std::optional<bool> GetIfBool() const;
  std::optional<int> GetIfInt() const;
  std::optional<double> GetIfDouble() const;
  const std::string* GetIfString() const;
  std::string* GetIfString();
  const DictValue* GetIfDict() const;
  DictValue* GetIfDict();
  const ListValue* GetIfList() const;
  ListValue* GetIfList();
  Value Clone() const;

 private:
  std::variant<std::monostate,
               bool,
               int,
               double,
               std::string,
               std::unique_ptr<DictValue>,
               std::unique_ptr<ListValue>>
      data_;
};

class ListValue {
 public:
  ListValue();
  ListValue(ListValue&&) noexcept;
  ListValue& operator=(ListValue&&) noexcept;
  ListValue(const ListValue&) = delete;
  ListValue& operator=(const ListValue&) = delete;
  ~ListValue();
  std::size_t size() const { return items_.size(); }
  bool empty() const { return items_.empty(); }
  const Value* begin() const { return items_.data(); }
  const Value* end() const { return items_.data() + items_.size(); }
  const Value& operator[](std::size_t index) const { return items_[index]; }
  void Append(Value&& value) &;
  void Append(bool value) &;
  void Append(int value) &;
  void Append(std::string_view value) &;
  void Append(std::string&& value) &;
  void Append(DictValue&& value) &;
  ListValue Clone() const;

 private:
  std::vector<Value> items_;
};

class DictValue {
 public:
  using Entries = std::map<std::string, Value, std::less<>>;
  DictValue();
  DictValue(DictValue&&) noexcept;
  DictValue& operator=(DictValue&&) noexcept;
  DictValue(const DictValue&) = delete;
  DictValue& operator=(const DictValue&) = delete;
  ~DictValue();
  bool contains(std::string_view key) const { return entries_.contains(key); }
  bool empty() const { return entries_.empty(); }
  bool Remove(std::string_view key);
  const Value* Find(std::string_view key) const;
  Value* Find(std::string_view key);
  std::optional<bool> FindBool(std::string_view key) const;
  std::optional<int> FindInt(std::string_view key) const;
  std::optional<double> FindDouble(std::string_view key) const;
  const std::string* FindString(std::string_view key) const;
  std::string* FindString(std::string_view key);
  const DictValue* FindDict(std::string_view key) const;
  DictValue* FindDict(std::string_view key);
  const ListValue* FindList(std::string_view key) const;
  ListValue* FindList(std::string_view key);
  Value* Set(std::string_view key, Value&& value) &;
  Value* Set(std::string_view key, bool value) &;
  Value* Set(std::string_view key, int value) &;
  Value* Set(std::string_view key, double value) &;
  Value* Set(std::string_view key, std::string_view value) &;
  Value* Set(std::string_view key, const char* value) &;
  Value* Set(std::string_view key, std::string&& value) &;
  Value* Set(std::string_view key, DictValue&& value) &;
  Value* Set(std::string_view key, ListValue&& value) &;
  template <typename T>
  Value* Set(std::string_view, const T*) & = delete;
  // The builder form, on a dictionary that is still being made.
  template <typename T>
  DictValue&& Set(std::string_view key, T&& value) && {
    Set(key, std::forward<T>(value));
    return std::move(*this);
  }
  DictValue Clone() const;
  std::size_t size() const { return entries_.size(); }
  const Entries& entries() const { return entries_; }

 private:
  Entries entries_;
};

class ValueView {
 public:
  ValueView(const DictValue& given) : value(&given) {}  // NOLINT(runtime/explicit)
  ValueView(const ListValue& given) : value(&given) {}  // NOLINT(runtime/explicit)
  ValueView(const Value& given) : value(&given) {}      // NOLINT(runtime/explicit)
  std::variant<const Value*, const DictValue*, const ListValue*> value;
};

// base/json/*.h
inline constexpr int JSON_PARSE_RFC = 0;
class JSONReader {
 public:
  static std::optional<DictValue> ReadDict(std::string_view json, int options = 0);
};
class JSONWriter {
 public:
  enum Options { OPTIONS_OMIT_DOUBLE_TYPE_PRESERVATION = 1 << 1 };
  static bool Write(ValueView node, std::string* json) { return WriteWithOptions(node, 0, json); }
  static bool WriteWithOptions(ValueView node, int options, std::string* json);
};

}  // namespace base

#endif  // REB_TOOLS_NATIVE_DEBUGGER_PAUSE_VALUE_STUBS_H_
