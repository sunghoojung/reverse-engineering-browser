// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_DEBUGGER_INSPECTOR_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_DEBUGGER_INSPECTOR_H_

#include <memory>
#include <string>
#include <string_view>

#include "base/memory/raw_ptr.h"
#include "base/values.h"
#include "third_party/blink/public/web/web_native_debugger.h"

namespace blink {
class WebLocalFrame;
}

namespace reb {

// The conversation with V8's in-process inspector session: one call at a time,
// each answered before it returns, and the notifications in between.
// Every text in a result or a notification is marked the way
// common/native_inspector_text.h describes; whoever shows one decodes it.
class NativeDebuggerInspector final : public blink::WebNativeDebugger::Client {
 public:
  class Listener {
   public:
    // `params` is null when the notification arrived and could not be read. It
    // still happened, so the listener is told rather than left believing that
    // nothing did.
    virtual void OnInspectorEvent(std::string_view method, const base::DictValue* params) = 0;
    // Whether a stop in script of `frame`, null for script of no document, is
    // one for this listener. V8 asks before it stops, and at every call while a
    // pause or a step waits, so this reads the identity of a frame and no more.
    [[nodiscard]] virtual bool AcceptsPauseIn(const blink::WebLocalFrame* frame) const = 0;
    // The document of `leaving` is about to say its goodbyes, and Blink runs none
    // of them in a stopped page.
    virtual void WillUnload(const blink::WebLocalFrame* leaving) = 0;

   protected:
    virtual ~Listener() = default;
  };

  struct Reply {
    enum class Kind {
      kResult,
      // V8 refused or failed the call; `error` is its own text.
      kError,
      // V8 answered and the answer could not be read. The call ran.
      kUnreadable,
      // Nothing was sent: there is no session, or a call is already waiting.
      kNotSent,
    };
    Kind kind = Kind::kNotSent;
    base::DictValue result;
    std::string error;

    [[nodiscard]] bool ok() const { return kind == Kind::kResult; }
  };

  // `listener` outlives this object.
  explicit NativeDebuggerInspector(Listener* listener);
  NativeDebuggerInspector(const NativeDebuggerInspector&) = delete;
  NativeDebuggerInspector& operator=(const NativeDebuggerInspector&) = delete;
  ~NativeDebuggerInspector() override;

  // False when the frame has no main thread debugger.
  [[nodiscard]] bool Open(blink::WebLocalFrame* frame);
  [[nodiscard]] bool is_open() const { return debugger_ != nullptr && !closing_; }
  // A call is waiting for its answer, so page script may be on this stack.
  [[nodiscard]] bool is_calling() const { return awaited_ != 0; }

  Reply Call(std::string_view method, base::DictValue params = base::DictValue());
  // Sends a command whose answer nobody reads. Allowed while a call waits: V8
  // takes a command inside the one it is serving, which is how a stop is ended
  // when the page takes its own frame away from inside an evaluation.
  void Send(std::string_view method, base::DictValue params = base::DictValue());

  // Ends the session. V8 may be inside a dispatch of this very object, so the
  // session is then disposed when that dispatch returns.
  void Close();

 private:
  // blink::WebNativeDebugger::Client:
  void OnInspectorMessage(std::string_view message) override;
  bool AcceptsPauseIn(const blink::WebLocalFrame* frame) override;
  void WillUnload(const blink::WebLocalFrame* leaving) override;

  void Dispatch(int id, std::string_view method, base::DictValue params);

  const base::raw_ptr<Listener> listener_;
  std::unique_ptr<blink::WebNativeDebugger> debugger_;
  int next_id_ = 1;
  int awaited_ = 0;
  int depth_ = 0;
  bool closing_ = false;
  Reply reply_;
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_DEBUGGER_INSPECTOR_H_
