// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_CONSOLE_AGENT_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_CONSOLE_AGENT_H_

#include <cstdint>
#include <memory>
#include <string>

#include "base/memory/unsafe_shared_memory_region.h"
#include "base/memory/weak_ptr.h"
#include "brave/components/reverse_engineering_browser/common/native_console.mojom.h"
#include "brave/components/reverse_engineering_browser/renderer/native_console_document_start.h"
#include "brave/components/reverse_engineering_browser/renderer/native_console_runtime.h"
#include "content/public/renderer/render_frame_observer.h"
#include "mojo/public/cpp/bindings/associated_receiver.h"
#include "mojo/public/cpp/bindings/pending_receiver.h"

namespace reb {

class NativeConsoleAgent final : public content::RenderFrameObserver,
                                 public mojom::NativeConsoleAgent {
 public:
  static void CreateIfEnabled(content::RenderFrame* frame);
  NativeConsoleAgent(const NativeConsoleAgent&) = delete;
  NativeConsoleAgent& operator=(const NativeConsoleAgent&) = delete;
  ~NativeConsoleAgent() override;

 private:
  explicit NativeConsoleAgent(content::RenderFrame* frame);
  void OnDestruct() override;
  void Bind(mojo::PendingAssociatedReceiver<mojom::NativeConsoleAgent> receiver);
  void BindControl(mojo::PendingReceiver<mojom::NativeConsoleControl> control) override;
  void DidCreateScriptContext(v8::Local<v8::Context> context, int world_id) override;
  void DidClearWindowObject() override;
  void WillReleaseScriptContext(v8::Local<v8::Context> context, int world_id) override;
  void DetailedConsoleMessageAdded(const std::u16string& message,
                                   const std::u16string& source,
                                   const std::u16string& stack,
                                   uint32_t line,
                                   blink::mojom::ConsoleMessageLevel level) override;
  void Runtime(const base::UnguessableToken& document,
               std::uint64_t request_id,
               base::UnsafeSharedMemoryRegion turn,
               const std::string& command,
               RuntimeCallback callback) override;
  void Evaluate(const base::UnguessableToken& document,
                std::uint64_t request_id,
                base::UnsafeSharedMemoryRegion turn,
                const std::string& source,
                EvaluateCallback callback) override;
  // Shared with the command that is running: its script can take this frame
  // away, and this agent goes with the frame.
  std::shared_ptr<NativeConsoleRuntime> runtime_ = std::make_shared<NativeConsoleRuntime>();
  NativeConsoleDocumentStartFrame document_start_;
  mojo::AssociatedReceiver<mojom::NativeConsoleAgent> receiver_{this};
  base::WeakPtrFactory<NativeConsoleAgent> weak_factory_{this};
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_CONSOLE_AGENT_H_
