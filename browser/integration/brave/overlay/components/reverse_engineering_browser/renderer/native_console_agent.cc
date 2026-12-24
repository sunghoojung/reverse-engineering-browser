// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/renderer/native_console_agent.h"

#include <array>
#include <charconv>
#include <cmath>
#include <limits>
#include <memory>
#include <string>

#include "base/command_line.h"
#include "base/functional/bind.h"
#include "base/memory/shared_memory_mapping.h"
#include "base/strings/string_util.h"
#include "brave/components/reverse_engineering_browser/common/native_console_protocol.h"
#include "brave/components/reverse_engineering_browser/common/native_console_turn.h"
#include "brave/components/reverse_engineering_browser/renderer/native_console_document_start.h"
#include "brave/components/reverse_engineering_browser/renderer/native_console_execution.h"
#include "content/public/renderer/render_frame.h"
#include "third_party/blink/public/common/associated_interfaces/associated_interface_registry.h"
#include "third_party/blink/public/platform/scheduler/web_agent_group_scheduler.h"
#include "third_party/blink/public/web/web_document.h"
#include "third_party/blink/public/web/web_local_frame.h"
#include "v8/include/v8.h"

namespace reb {
namespace {

// The whole string. A lone surrogate becomes U+FFFD, which has the same UTF-8
// length, so the measured size is exact.
std::string CopyString(v8::Isolate* isolate, v8::Local<v8::String> string) {
  std::string text(string->Utf8Length(isolate), '\0');
  text.resize(string->WriteUtf8(isolate, text.data(), text.size(),
                                v8::String::WriteFlags::kReplaceInvalidUtf8));
  return text;
}

NativeConsoleType Preview(v8::Isolate* isolate,
                          v8::Local<v8::Context> context,
                          v8::Local<v8::Value> value,
                          std::string& text) {
  if (value->IsUndefined()) {
    text = "undefined";
    return NativeConsoleType::kUndefined;
  }
  if (value->IsNull()) {
    text = "null";
    return NativeConsoleType::kNull;
  }
  if (value->IsBoolean()) {
    text = value.As<v8::Boolean>()->Value() ? "true" : "false";
    return NativeConsoleType::kBoolean;
  }
  if (value->IsString()) {
    text = CopyString(isolate, value.As<v8::String>());
    return NativeConsoleType::kString;
  }
  if (value->IsNumber()) {
    const double number = value.As<v8::Number>()->Value();
    if (std::isnan(number))
      text = "NaN";
    else if (std::isinf(number))
      text = number < 0 ? "-Infinity" : "Infinity";
    else {
      std::array<char, 128> buffer{};
      const auto result = std::to_chars(buffer.data(), std::to_address(buffer.end()), number);
      if (result.ec == std::errc{})
        text.assign(buffer.data(), result.ptr);
    }
    return NativeConsoleType::kNumber;
  }
  if (value->IsBigInt()) {
    // BigInt formatting is engine code and calls nothing the page defined.
    v8::Local<v8::String> formatted;
    if (value->ToString(context).ToLocal(&formatted))
      text = CopyString(isolate, formatted);
    return NativeConsoleType::kBigInt;
  }
  // Never enumerate objects or coerce them to strings: proxies, accessors,
  // custom formatters, toJSON, and toString can run page code. Keeping no object
  // handles also avoids retaining page heaps across evaluations or navigation.
  if (value->IsSymbol()) {
    text = "[Symbol]";
    return NativeConsoleType::kSymbol;
  }
  if (value->IsFunction()) {
    text = "[Function]";
    return NativeConsoleType::kFunction;
  }
  if (value->IsPromise()) {
    text = "[Promise; asynchronous results are not awaited]";
    return NativeConsoleType::kPromise;
  }
  text = "[Object; evaluate an explicit property to inspect it]";
  return NativeConsoleType::kObject;
}

constexpr char kNoTurn[] = "The page could not be handed the command; nothing ran";

// Names the execution, then takes the command's turn. In this order no Stop is
// lost: the browser either still withdraws the command, and nothing runs, or
// finds that it began, and its Stop finds the execution here. The other way
// round a Stop between the two would find no execution, and end nothing. Every
// true is paired with one Finish.
bool BeginExecution(v8::Isolate* isolate, std::uint64_t request_id, NativeConsoleTurnWord& turn) {
  auto& execution = NativeConsoleExecution::Get();
  execution.Begin(isolate, request_id);
  if (BeginNativeConsoleTurn(turn))
    return true;
  static_cast<void>(execution.Finish());
  return false;
}

}  // namespace

void NativeConsoleAgent::CreateIfEnabled(content::RenderFrame* frame) {
  static const bool enabled =
      base::CommandLine::ForCurrentProcess()->HasSwitch(kNativeConsoleSwitch);
  if (enabled)
    new NativeConsoleAgent(frame);
}

NativeConsoleAgent::NativeConsoleAgent(content::RenderFrame* frame)
    : content::RenderFrameObserver(frame) {
  frame->GetAssociatedInterfaceRegistry()->AddInterface<mojom::NativeConsoleAgent>(
      base::BindRepeating(&NativeConsoleAgent::Bind, base::Unretained(this)));
}
NativeConsoleAgent::~NativeConsoleAgent() = default;
void NativeConsoleAgent::OnDestruct() {
  delete this;
}
void NativeConsoleAgent::Bind(mojo::PendingAssociatedReceiver<mojom::NativeConsoleAgent> receiver) {
  receiver_.reset();
  receiver_.Bind(std::move(receiver));
}
void NativeConsoleAgent::BindControl(mojo::PendingReceiver<mojom::NativeConsoleControl> control) {
  BindNativeConsoleControl(std::move(control));
}

// Blink creates the main-world context before any script can run in it, so a
// matching snippet observes this document before its own scripts. Nothing runs
// here unless the separate document-start experiment is armed.
void NativeConsoleAgent::DidCreateScriptContext(v8::Local<v8::Context> context, int world_id) {
  if (world_id != 0)
    return;
  const base::WeakPtr<NativeConsoleAgent> self = weak_factory_.GetWeakPtr();
  InjectNativeConsoleDocumentStart(render_frame(), context, document_start_);
  // A snippet can take its own frame away.
  if (!self)
    return;
  // After any document-start snippet, so a kept watch scope observes the
  // page's own scripts rather than the researcher's.
  auto* frame = render_frame() ? render_frame()->GetWebFrame() : nullptr;
  if (frame && !frame->IsProvisional())
    runtime_->DocumentStarted(frame->GetAgentGroupScheduler()->Isolate(), frame);
}

// A same-origin commit from the initial empty document keeps that window and
// its existing main-world context (DocumentLoader::InitializeWindow and
// LocalWindowProxy::UpdateDocument), so DidCreateScriptContext never fires for
// the new document. Blink still clears the window object for every commit
// before its parser runs, which is where that document is matched instead.
void NativeConsoleAgent::DidClearWindowObject() {
  const base::WeakPtr<NativeConsoleAgent> self = weak_factory_.GetWeakPtr();
  InjectNativeConsoleDocumentStartIntoReusedWindow(render_frame(), document_start_);
  if (!self)
    return;
  auto* frame = render_frame() ? render_frame()->GetWebFrame() : nullptr;
  if (document_start_.context && frame && !frame->IsProvisional())
    runtime_->WindowCleared(frame->GetAgentGroupScheduler()->Isolate(), frame);
}

void NativeConsoleAgent::WillReleaseScriptContext(v8::Local<v8::Context> context, int world_id) {
  if (world_id == 0) {
    runtime_->Reset();
    runtime_->DocumentEnded();
    document_start_.context = false;
  }
}
void NativeConsoleAgent::DetailedConsoleMessageAdded(const std::u16string& message,
                                                     const std::u16string& source,
                                                     const std::u16string& stack,
                                                     uint32_t line,
                                                     blink::mojom::ConsoleMessageLevel level) {
  runtime_->Message(message, source, stack, line, static_cast<int>(level));
}
void NativeConsoleAgent::Runtime(const base::UnguessableToken& document,
                                 std::uint64_t request_id,
                                 base::UnsafeSharedMemoryRegion turn,
                                 const std::string& command,
                                 RuntimeCallback callback) {
  auto reply = [&callback](NativeConsoleStatus status, const char* text) {
    std::move(callback).Run(static_cast<uint16_t>(status),
                            static_cast<uint16_t>(NativeConsoleType::kUndefined), text);
  };
  auto* frame = render_frame() ? render_frame()->GetWebFrame() : nullptr;
  if (!frame || frame->IsProvisional() || document.is_empty() ||
      frame->GetDocument().Token().value() != document) {
    reply(NativeConsoleStatus::kStaleTarget, "Selected document changed");
    return;
  }
  auto mapping = turn.Map();
  auto* const word = mapping.GetMemoryAs<NativeConsoleTurnWord>();
  if (!word) {
    reply(NativeConsoleStatus::kForbidden, kNoTurn);
    return;
  }
  auto* isolate = frame->GetAgentGroupScheduler()->Isolate();
  v8::HandleScope handles(isolate);
  auto context = frame->MainWorldScriptContext();
  if (context.IsEmpty() || isolate->IsExecutionTerminating()) {
    reply(NativeConsoleStatus::kForbidden, "Page context unavailable");
    return;
  }
  v8::Context::Scope entered(context);
  if (!BeginExecution(isolate, request_id, *word)) {
    reply(NativeConsoleStatus::kStopped, kNativeConsoleNeverBegan);
    return;
  }
  v8::TryCatch terminated(isolate);
  std::string result;
  bool took_messages = false;
  {
    // Explicit commands can schedule promise continuations. Run their checkpoint
    // inside the command, so Stop also ends them.
    v8::MicrotasksScope microtasks(isolate, context->GetMicrotaskQueue(),
                                   v8::MicrotasksScope::kRunMicrotasks);
    // Nothing of this agent is touched once the script has run.
    const std::shared_ptr<NativeConsoleRuntime> runtime = runtime_;
    result = runtime->Run(isolate, context, frame, command, took_messages);
  }
  if (NativeConsoleExecution::Get().Finish() != NativeConsoleExecution::End::kReturned) {
    terminated.Reset();
    // A poll was over before the Stop came. The messages it took are held by
    // nobody else, so they are answered.
    if (!took_messages) {
      reply(NativeConsoleStatus::kStopped, "Stopped; changes are not rolled back");
      return;
    }
  }
  std::move(callback).Run(static_cast<uint16_t>(NativeConsoleStatus::kOk),
                          static_cast<uint16_t>(NativeConsoleType::kRuntime), result);
}

void NativeConsoleAgent::Evaluate(const base::UnguessableToken& document,
                                  std::uint64_t request_id,
                                  base::UnsafeSharedMemoryRegion turn,
                                  const std::string& source,
                                  EvaluateCallback callback) {
  auto reply = [&callback](NativeConsoleStatus status, const char* text) {
    std::move(callback).Run(static_cast<std::uint16_t>(status),
                            static_cast<std::uint16_t>(NativeConsoleType::kUndefined), text);
  };
  auto* frame = render_frame() ? render_frame()->GetWebFrame() : nullptr;
  if (!frame || frame->IsProvisional() || document.is_empty() ||
      frame->GetDocument().Token().value() != document) {
    reply(NativeConsoleStatus::kStaleTarget, "Selected document changed before execution");
    return;
  }
  auto mapping = turn.Map();
  auto* const word = mapping.GetMemoryAs<NativeConsoleTurnWord>();
  if (!word) {
    reply(NativeConsoleStatus::kForbidden, kNoTurn);
    return;
  }
  if (source.empty() || !base::IsStringUTF8(source) || source.find('\0') != std::string::npos) {
    reply(NativeConsoleStatus::kMalformed, "JavaScript must be non-empty valid UTF-8");
    return;
  }
  // V8's own bound: a source string's length is an int.
  if (source.size() > static_cast<std::size_t>(std::numeric_limits<int>::max())) {
    reply(NativeConsoleStatus::kMalformed, "JavaScript is longer than V8 can hold in one string");
    return;
  }
  v8::Isolate* isolate = frame->GetAgentGroupScheduler()->Isolate();
  v8::HandleScope handles(isolate);
  const auto context = frame->MainWorldScriptContext();
  if (context.IsEmpty() || isolate->IsExecutionTerminating()) {
    reply(NativeConsoleStatus::kForbidden, "Page context is not available for execution");
    return;
  }
  v8::Context::Scope entered(context);
  v8::MicrotasksScope microtasks(isolate, context->GetMicrotaskQueue(),
                                 v8::MicrotasksScope::kDoNotRunMicrotasks);
  v8::TryCatch exception(isolate);
  if (!BeginExecution(isolate, request_id, *word)) {
    reply(NativeConsoleStatus::kStopped, kNativeConsoleNeverBegan);
    return;
  }
  v8::Local<v8::String> code;
  v8::Local<v8::Script> script;
  v8::Local<v8::Value> value;
  const bool success = v8::String::NewFromUtf8(isolate, source.data(), v8::NewStringType::kNormal,
                                               static_cast<int>(source.size()))
                           .ToLocal(&code) &&
                       v8::Script::Compile(context, code).ToLocal(&script) &&
                       script->Run(context).ToLocal(&value);
  std::string text;
  NativeConsoleType type = NativeConsoleType::kUndefined;
  if (success)
    type = Preview(isolate, context, value, text);
  if (NativeConsoleExecution::Get().Finish() != NativeConsoleExecution::End::kReturned) {
    exception.Reset();
    reply(NativeConsoleStatus::kStopped, "Stopped; changes are not rolled back");
    return;
  }
  if (!success) {
    // A primitive thrown string is safe to copy. Never format an Error object
    // through page-controlled Error.prepareStackTrace or property accessors.
    if (!exception.Exception().IsEmpty() && exception.Exception()->IsString()) {
      text = CopyString(isolate, exception.Exception().As<v8::String>());
    } else
      text = "JavaScript failed to compile or threw an exception";
    std::move(callback).Run(static_cast<std::uint16_t>(NativeConsoleStatus::kException),
                            static_cast<std::uint16_t>(NativeConsoleType::kUndefined), text);
    return;
  }
  std::move(callback).Run(static_cast<std::uint16_t>(NativeConsoleStatus::kOk),
                          static_cast<std::uint16_t>(type), text);
}

}  // namespace reb
