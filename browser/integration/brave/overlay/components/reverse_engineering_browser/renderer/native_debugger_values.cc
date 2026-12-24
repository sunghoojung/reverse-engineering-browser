// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/renderer/native_debugger_values.h"

#include <algorithm>
#include <initializer_list>
#include <optional>
#include <utility>

#include "base/json/json_writer.h"
#include "base/strings/string_number_conversions.h"
#include "brave/components/reverse_engineering_browser/common/native_debugger_pause_reply.h"
#include "brave/components/reverse_engineering_browser/common/native_inspector_text.h"

namespace reb {
namespace {

std::string Id(const std::uint64_t value) {
  return base::NumberToString(value);
}

std::uint32_t Number32(const base::DictValue& dict, const std::string_view key) {
  const std::optional<int> value = dict.FindInt(key);
  return value && *value >= 0 ? static_cast<std::uint32_t>(*value) : 0;
}

// V8 numbers lines and columns from 0 and this contract numbers lines from 1.
// A position V8 did not give is line 0.
void SetPosition(base::DictValue& row, const base::DictValue* location) {
  std::uint32_t script = 0;
  if (location) {
    base::StringToUint(NativeDebuggerWord(*location, "scriptId"), &script);
  }
  const bool known = location && location->FindInt("lineNumber");
  row.Set("script_id", static_cast<int>(script));
  row.Set("line", static_cast<int>(known ? Number32(*location, "lineNumber") + 1 : 0));
  row.Set("column", static_cast<int>(known ? Number32(*location, "columnNumber") : 0));
}

// This contract's words for V8's scope types. An unnamed one is "other"
// rather than a word the schema does not know.
std::string_view ScopeType(const std::string_view type) {
  static constexpr std::string_view kKnown[] = {"global", "local",  "with", "closure", "catch",
                                                "block",  "script", "eval", "module"};
  for (const std::string_view known : kKnown) {
    if (type == known) {
      return known;
    }
  }
  // V8 spells this one with dashes; every other word matches already.
  return type == "wasm-expression-stack" ? "wasm_expression_stack" : "other";
}

void SetFunctionName(base::DictValue& row, const base::DictValue& frame) {
  NativeDebuggerSetText(row, "function_name", "function_name_truncated",
                        "function_name_lone_surrogates", NativeDebuggerWord(frame, "functionName"),
                        kNativeDebuggerPauseNameBytes);
}

// What an error V8 threw says, without the frames below it.
std::string Thrown(const base::DictValue& error) {
  const std::string text = NativeDebuggerWord(error, "description");
  return text.substr(0, text.find("\n    at "));
}

// The data V8 adds to one of the causes of a stop, null when it adds none, and
// nothing when the stop has another cause. A stop with several is "ambiguous"
// and lists them.
std::optional<const base::DictValue*> FindCause(
    const base::DictValue& params,
    const std::initializer_list<std::string_view> words) {
  const std::string reason = NativeDebuggerWord(params, "reason");
  const base::DictValue* data = params.FindDict("data");
  if (std::ranges::find(words, reason) != words.end()) {
    return data;
  }
  const base::ListValue* reasons =
      reason == "ambiguous" && data ? data->FindList("reasons") : nullptr;
  if (reasons) {
    for (const base::Value& entry : *reasons) {
      const base::DictValue* cause = entry.GetIfDict();
      if (cause && std::ranges::find(words, NativeDebuggerWord(*cause, "reason")) != words.end()) {
        return cause->FindDict("auxData");
      }
    }
  }
  return std::nullopt;
}

}  // namespace

std::string NativeDebuggerWord(const base::DictValue& dict, const std::string_view key) {
  const std::string* value = dict.FindString(key);
  return value ? *value : std::string();
}

void NativeDebuggerSetText(base::DictValue& row,
                           const std::string_view field,
                           const std::string_view cut_field,
                           const std::string_view lone_field,
                           const std::string_view marked,
                           const std::size_t limit) {
  NativeShownText shown = NativeShowMarked(marked, limit);
  if (shown.truncated) {
    row.Set(cut_field, true);
  }
  if (shown.lone_surrogates != 0) {
    row.Set(lone_field, static_cast<int>(shown.lone_surrogates));
  }
  row.Set(field, std::move(shown.text));
}

NativeDebuggerObjects::NativeDebuggerObjects() = default;
NativeDebuggerObjects::~NativeDebuggerObjects() = default;

std::uint64_t NativeDebuggerObjects::IdFor(const std::string& inspector_id) {
  if (inspector_id.empty()) {
    return 0;
  }
  if (const auto known = by_inspector_id_.find(inspector_id); known != by_inspector_id_.end()) {
    return known->second;
  }
  if (room() == 0) {
    return 0;
  }
  const std::uint64_t id = next_++;
  by_id_.emplace(id, inspector_id);
  by_inspector_id_.emplace(inspector_id, id);
  return id;
}

const std::string* NativeDebuggerObjects::Find(const std::uint64_t id) const {
  const auto known = by_id_.find(id);
  return known == by_id_.end() ? nullptr : &known->second;
}

std::size_t NativeDebuggerObjects::room() const {
  return kNativeDebuggerPauseObjectLimit - by_id_.size();
}

void NativeDebuggerObjects::Clear() {
  by_id_.clear();
  by_inspector_id_.clear();
}

NativeDebuggerStop::NativeDebuggerStop() = default;
NativeDebuggerStop::NativeDebuggerStop(NativeDebuggerStop&&) noexcept = default;
NativeDebuggerStop& NativeDebuggerStop::operator=(NativeDebuggerStop&&) noexcept = default;
NativeDebuggerStop::~NativeDebuggerStop() = default;

NativeDebuggerValues::NativeDebuggerValues(NativeDebuggerInspector& inspector)
    : inspector_(inspector) {}
NativeDebuggerValues::~NativeDebuggerValues() = default;

// ---------------------------------------------------------------------------
// A stop
// ---------------------------------------------------------------------------

NativeDebuggerStop NativeDebuggerValues::ReadStop(const base::DictValue* params,
                                                  const bool requested) {
  NativeDebuggerStop stop;
  if (!params) {
    stop.note =
        "V8 stopped the page and its message could not be read: no reason, frames or "
        "values. The page is stopped and resume works.";
    return stop;
  }
  if (const base::ListValue* hits = params->FindList("hitBreakpoints")) {
    for (const base::Value& hit : *hits) {
      if (const std::string* id = hit.GetIfString()) {
        stop.hits.push_back(*id);
      }
    }
  }
  const std::optional<const base::DictValue*> thrown =
      FindCause(*params, {"exception", "promiseRejection"});
  if (thrown) {
    stop.reason = kNativeDebuggerPauseReasonException;
  } else if (FindCause(*params, {"step"})) {
    stop.reason = kNativeDebuggerPauseReasonStep;
  } else if (FindCause(*params, {"other"})) {
    // V8's word for a pause this session asked for, for a page's own
    // `debugger;`, and for a breakpoint, which the caller knows by `hits`.
    // Quiet mode makes the second unreachable.
    stop.reason =
        requested ? kNativeDebuggerPauseReasonPause : kNativeDebuggerPauseReasonDebuggerStatement;
  } else {
    stop.note =
        "V8 stopped the page for a reason this debugger has no word for: " +
        NativeShowMarked(NativeDebuggerWord(*params, "reason"), kNativeDebuggerPauseNameBytes).text;
  }
  if (const base::DictValue* data = thrown.value_or(nullptr)) {
    base::DictValue value = Value(*data, true);
    value.Set("uncaught", data->FindBool("uncaught").value_or(false));
    stop.exception = base::Value(std::move(value));
  }

  std::size_t bytes = 0;
  bool fits = true;
  if (const base::ListValue* call_frames = params->FindList("callFrames")) {
    stop.frames_total = call_frames->size();
    for (const base::Value& entry : *call_frames) {
      if (stop.frames.size() >= kNativeDebuggerPauseFrameLimit) {
        break;
      }
      const base::DictValue* call_frame = entry.GetIfDict();
      if (!call_frame) {
        continue;
      }
      stop.call_frames.push_back(NativeDebuggerWord(*call_frame, "callFrameId"));
      base::DictValue row = Frame(*call_frame, stop.frames.size());
      bytes += NativeDebuggerPauseJson(row).size() + 1;
      fits = fits && bytes <= kNativeDebuggerPauseRowBytes;
      stop.frames_that_fit += fits ? 1 : 0;
      stop.frames.Append(std::move(row));
    }
  }
  if (const base::DictValue* trace = params->FindDict("asyncStackTrace")) {
    ReadAsyncFrames(*trace, stop);
  }
  return stop;
}

base::DictValue NativeDebuggerValues::Frame(const base::DictValue& call_frame,
                                            const std::size_t index) {
  base::ListValue scopes;
  std::size_t scopes_total = 0;
  if (const base::ListValue* chain = call_frame.FindList("scopeChain")) {
    scopes_total = chain->size();
    for (const base::Value& entry : *chain) {
      // Only a scope that is shown takes an id, so every stop has ids left.
      if (scopes.size() >= kNativeDebuggerPauseScopeLimit) {
        break;
      }
      const base::DictValue* scope = entry.GetIfDict();
      const base::DictValue* object = scope ? scope->FindDict("object") : nullptr;
      const std::uint64_t id = object ? objects_.IdFor(NativeDebuggerWord(*object, "objectId")) : 0;
      if (id == 0) {
        continue;
      }
      base::DictValue row;
      row.Set("type", ScopeType(NativeDebuggerWord(*scope, "type")));
      if (const std::string name = NativeDebuggerWord(*scope, "name"); !name.empty()) {
        NativeDebuggerSetText(row, "name", "name_truncated", "name_lone_surrogates", name,
                              kNativeDebuggerPauseNameBytes);
      }
      row.Set("object_id", Id(id));
      scopes.Append(std::move(row));
    }
  }
  const base::DictValue* receiver = call_frame.FindDict("this");
  const std::uint64_t self =
      receiver ? objects_.IdFor(NativeDebuggerWord(*receiver, "objectId")) : 0;
  base::DictValue row;
  row.Set("index", static_cast<int>(index));
  SetFunctionName(row, call_frame);
  SetPosition(row, call_frame.FindDict("location"));
  row.Set("this_object_id", self == 0 ? base::Value() : base::Value(Id(self)));
  if (scopes_total > scopes.size()) {
    row.Set("scopes_total", static_cast<int>(scopes_total));
  }
  row.Set("scopes", std::move(scopes));
  return row;
}

void NativeDebuggerValues::ReadAsyncFrames(const base::DictValue& trace, NativeDebuggerStop& stop) {
  // One trace per asynchronous step back, each with the frames that were on
  // the stack when the step was scheduled.
  std::size_t bytes = 0;
  for (const base::DictValue* step = &trace; step; step = step->FindDict("parent")) {
    const base::ListValue* frames = step->FindList("callFrames");
    for (std::size_t index = 0; frames && index < frames->size(); ++index) {
      const base::DictValue* frame = (*frames)[index].GetIfDict();
      if (!frame) {
        continue;
      }
      if (stop.async_frames.size() >= kNativeDebuggerPauseAsyncRowLimit) {
        stop.async_truncated = true;
        return;
      }
      base::DictValue row;
      NativeDebuggerSetText(row, "cause", "cause_truncated", "cause_lone_surrogates",
                            NativeDebuggerWord(*step, "description"),
                            kNativeDebuggerPauseNameBytes);
      SetFunctionName(row, *frame);
      SetPosition(row, frame);
      bytes += NativeDebuggerPauseJson(row).size() + 1;
      if (bytes > kNativeDebuggerPauseAsyncRowBytes) {
        stop.async_truncated = true;
        return;
      }
      stop.async_frames.Append(std::move(row));
    }
    if (step->FindDict("parentId")) {
      // The rest of the chain is in another isolate or context group.
      stop.async_truncated = true;
    }
  }
}

// ---------------------------------------------------------------------------
// Values
// ---------------------------------------------------------------------------

base::DictValue NativeDebuggerValues::Describe(const base::DictValue& remote) {
  const std::string kind = NativeDebuggerWord(remote, "type");
  std::string text;
  if (const std::string* description = remote.FindString("description")) {
    text = *description;
  } else if (const std::string* unserializable = remote.FindString("unserializableValue")) {
    text = *unserializable;
  } else if (const base::Value* value = remote.Find("value")) {
    // A string is shown as the JSON literal it is.
    base::JSONWriter::WriteWithOptions(
        *value, base::JSONWriter::OPTIONS_OMIT_DOUBLE_TYPE_PRESERVATION, &text);
  } else {
    text = kind;
  }
  const std::string inspector_id = NativeDebuggerWord(remote, "objectId");
  const std::uint64_t id = objects_.IdFor(inspector_id);
  base::DictValue out;
  out.Set("kind", kind);
  out.Set("truncated", false);
  NativeDebuggerSetText(out, "text", "truncated", "lone_surrogates", text,
                        kNativeDebuggerPauseValueBytes);
  out.Set("object_id", id == 0 ? base::Value() : base::Value(Id(id)));
  if (NativeDebuggerWord(remote, "subtype") == "wasmvalue") {
    ReadWasmValue(inspector_id, out);
  }
  return out;
}

void NativeDebuggerValues::ReadWasmValue(const std::string& inspector_id, base::DictValue& out) {
  if (inspector_id.empty() || inspector_->is_calling()) {
    return;
  }
  base::DictValue params;
  params.Set("objectId", inspector_id);
  params.Set("ownProperties", true);
  const NativeDebuggerInspector::Reply reply =
      inspector_->Call("Runtime.getProperties", std::move(params));
  const base::ListValue* rows = reply.ok() ? reply.result.FindList("result") : nullptr;
  if (!rows) {
    return;
  }
  for (const base::Value& entry : *rows) {
    const base::DictValue* row = entry.GetIfDict();
    const base::DictValue* inner =
        row && NativeDebuggerWord(*row, "name") == "value" ? row->FindDict("value") : nullptr;
    if (!inner || NativeDebuggerWord(*inner, "subtype") == "wasmvalue") {
      continue;
    }
    std::string type;
    if (const std::string* text = out.FindString("text")) {
      type = *text;
    }
    base::DictValue value = Describe(*inner);
    value.Set("wasm_type", type);
    out = std::move(value);
    return;
  }
}

base::DictValue NativeDebuggerValues::Value(const base::DictValue& remote, const bool threw) {
  base::DictValue out = Describe(remote);
  out.Set("threw", threw);
  return out;
}

base::DictValue NativeDebuggerValues::Row(const base::DictValue& property,
                                          const std::string_view slot) {
  base::DictValue row;
  const base::DictValue* remote = property.FindDict("value");
  const bool threw = property.FindBool("wasThrown").value_or(false);
  if (remote && !threw) {
    row = Describe(*remote);
  } else {
    // An accessor has no value until it is called, which this contract never
    // does. A row with neither is a variable V8 cannot read here: one the
    // compiler dropped, or one whose declaration has not run yet. For the
    // export of a module V8 says which with what the read threw.
    const base::DictValue* get = property.FindDict("get");
    const base::DictValue* set = property.FindDict("set");
    const bool getter = get && NativeDebuggerWord(*get, "type") == "function";
    const bool accessor = !threw && (get || set);
    const std::string reason = threw && remote ? Thrown(*remote) : std::string();
    row.Set("kind", accessor ? "accessor" : "unavailable");
    row.Set("truncated", false);
    NativeDebuggerSetText(row, "text", "truncated", "lone_surrogates",
                          accessor         ? (getter ? "(getter)" : "(setter)")
                          : reason.empty() ? "(not available)"
                                           : "(not available: " + reason + ")",
                          kNativeDebuggerPauseValueBytes);
    row.Set("object_id", base::Value());
  }
  row.Set("slot", slot);
  NativeDebuggerSetText(row, "name", "name_truncated", "name_lone_surrogates",
                        NativeDebuggerWord(property, "name"), kNativeDebuggerPauseNameBytes);
  return row;
}

NativeDebuggerValues::Page NativeDebuggerValues::Properties(const std::uint64_t id,
                                                            const double offset,
                                                            const std::size_t limit) {
  Page page;
  const std::string* inspector_id = objects_.Find(id);
  if (!inspector_id) {
    page.status = NativeDebuggerPauseStatus::kUnknownObject;
    page.reason = "No object of this pause has that id. Ids end with the pause they came from.";
    return page;
  }
  if (objects_.room() < limit) {
    page.status = NativeDebuggerPauseStatus::kLimit;
    page.reason = "This pause already holds " + Id(kNativeDebuggerPauseObjectLimit) +
                  " open objects. Resume and stop again to open more.";
    return page;
  }
  base::DictValue params;
  params.Set("objectId", *inspector_id);
  params.Set("ownProperties", true);
  params.Set("generatePreview", false);
  params.Set("offset", offset);
  params.Set("limit", static_cast<int>(limit));
  const NativeDebuggerInspector::Reply reply =
      inspector_->Call("Runtime.getProperties", std::move(params));
  if (!reply.ok()) {
    page.status = NativeDebuggerPauseStatus::kUnknownObject;
    page.reason = reply.kind == NativeDebuggerInspector::Reply::Kind::kError
                      ? NativeShowMarked(reply.error, kNativeDebuggerPauseValueBytes).text
                      : "V8 answered with properties that could not be read.";
    return page;
  }
  if (const base::DictValue* details = reply.result.FindDict("exceptionDetails")) {
    // The rows beside it are none, and an empty object would be wrong.
    const base::DictValue* exception = details->FindDict("exception");
    std::string why = exception ? Thrown(*exception) : std::string();
    if (why.empty()) {
      why = NativeDebuggerWord(*details, "text");
    }
    page.status = NativeDebuggerPauseStatus::kUnknownObject;
    // The error can name what the page holds. A reason is told at every
    // permission level, so the error goes where the contract keeps values.
    page.reason = "V8 could not list the object. value holds its error.";
    page.body.Set("kind", "error");
    page.body.Set("truncated", false);
    NativeDebuggerSetText(page.body, "text", "truncated", "lone_surrogates", why,
                          kNativeDebuggerPauseValueBytes);
    page.body.Set("object_id", base::Value());
    page.body.Set("threw", true);
    return page;
  }
  // V8 lists the page in this order and the offset counts along it.
  static constexpr struct {
    const char* field;
    const char* slot;
  } kParts[] = {
      {"result", "own"}, {"privateProperties", "private"}, {"internalProperties", "internal"}};
  base::ListValue items;
  std::size_t taken = 0;
  std::size_t bytes = 0;
  bool full = false;
  for (const auto& part : kParts) {
    const base::ListValue* rows = reply.result.FindList(part.field);
    for (std::size_t at = 0; rows && at < rows->size() && !full; ++at) {
      const base::DictValue* property = (*rows)[at].GetIfDict();
      if (!property) {
        ++taken;
        continue;
      }
      base::DictValue row = Row(*property, part.slot);
      bytes += NativeDebuggerPauseJson(row).size() + 1;
      if (bytes > kNativeDebuggerPauseRowBytes && !items.empty()) {
        full = true;
        break;
      }
      items.Append(std::move(row));
      ++taken;
    }
  }
  const double total = reply.result.FindDouble("total").value_or(0);
  const double start = std::min(offset, total);
  const double next = start + static_cast<double>(taken);
  page.body.Set("object_id", Id(id));
  page.body.Set("offset", start);
  page.body.Set("next_offset", taken != 0 && next < total
                                   ? base::Value(Id(static_cast<std::uint64_t>(next)))
                                   : base::Value());
  page.body.Set("total", total);
  page.body.Set("items", std::move(items));
  return page;
}

}  // namespace reb
