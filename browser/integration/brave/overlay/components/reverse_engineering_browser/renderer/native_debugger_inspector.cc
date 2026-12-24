// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/renderer/native_debugger_inspector.h"

#include <optional>
#include <utility>

#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "brave/components/reverse_engineering_browser/common/native_inspector_text.h"
#include "third_party/blink/public/web/web_local_frame.h"

namespace reb {

NativeDebuggerInspector::NativeDebuggerInspector(Listener* listener) : listener_(listener) {}

NativeDebuggerInspector::~NativeDebuggerInspector() = default;

bool NativeDebuggerInspector::Open(blink::WebLocalFrame* frame) {
  if (!debugger_) {
    debugger_ = blink::WebNativeDebugger::Attach(frame, this);
  }
  return is_open();
}

void NativeDebuggerInspector::Close() {
  closing_ = true;
  if (depth_ == 0) {
    debugger_.reset();
  }
}

NativeDebuggerInspector::Reply NativeDebuggerInspector::Call(const std::string_view method,
                                                             base::DictValue params) {
  if (!is_open() || is_calling()) {
    return Reply();
  }
  const int id = next_id_++;
  awaited_ = id;
  reply_ = Reply();
  // Synchronous for every command this contract sends: none of them awaits a
  // promise, so the channel has already answered when the dispatch returns.
  Dispatch(id, method, std::move(params));
  awaited_ = 0;
  Reply reply = std::move(reply_);
  reply_ = Reply();
  if (reply.kind == Reply::Kind::kNotSent) {
    // The command was sent, so it is not reported as one that was not.
    reply.kind = Reply::Kind::kUnreadable;
  }
  return reply;
}

void NativeDebuggerInspector::Send(const std::string_view method, base::DictValue params) {
  if (is_open()) {
    Dispatch(next_id_++, method, std::move(params));
  }
}

void NativeDebuggerInspector::Dispatch(const int id,
                                       const std::string_view method,
                                       base::DictValue params) {
  base::DictValue message;
  message.Set("id", id);
  message.Set("method", method);
  message.Set("params", std::move(params));
  std::string encoded;
  base::JSONWriter::WriteWithOptions(
      message, base::JSONWriter::OPTIONS_OMIT_DOUBLE_TYPE_PRESERVATION, &encoded);
  ++depth_;
  debugger_->Dispatch(encoded);
  --depth_;
  if (closing_ && depth_ == 0) {
    debugger_.reset();
  }
}

void NativeDebuggerInspector::OnInspectorMessage(const std::string_view message) {
  const NativeInspectorHead head = NativeReadInspectorHead(message);
  if (head.method == "Debugger.scriptParsed" || head.method == "Debugger.scriptFailedToParse") {
    // One for every script of the group, whenever the domain is enabled.
    return;
  }
  std::optional<base::DictValue> parsed =
      base::JSONReader::ReadDict(NativeMarkInspectorJson(message), base::JSON_PARSE_RFC);
  if (!parsed) {
    if (head.id && *head.id == awaited_ && awaited_ != 0) {
      reply_.kind = Reply::Kind::kUnreadable;
    } else if (!head.method.empty()) {
      listener_->OnInspectorEvent(head.method, nullptr);
    }
    return;
  }
  if (const std::optional<int> id = parsed->FindInt("id")) {
    if (*id != awaited_ || awaited_ == 0) {
      return;
    }
    if (const base::DictValue* error = parsed->FindDict("error")) {
      const std::string* text = error->FindString("message");
      reply_.kind = Reply::Kind::kError;
      reply_.error = text ? *text : std::string();
    } else if (base::DictValue* result = parsed->FindDict("result")) {
      reply_.kind = Reply::Kind::kResult;
      reply_.result = std::move(*result);
    } else {
      reply_.kind = Reply::Kind::kUnreadable;
    }
    return;
  }
  if (const std::string* method = parsed->FindString("method")) {
    listener_->OnInspectorEvent(*method, parsed->FindDict("params"));
  }
}

bool NativeDebuggerInspector::AcceptsPauseIn(const blink::WebLocalFrame* frame) {
  return !closing_ && listener_->AcceptsPauseIn(frame);
}

void NativeDebuggerInspector::WillUnload(const blink::WebLocalFrame* leaving) {
  if (!closing_) {
    // This can end the session and with it this object.
    listener_->WillUnload(leaving);
  }
}

}  // namespace reb
