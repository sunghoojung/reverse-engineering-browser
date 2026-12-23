// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/browser/native_probe_host.h"

#include <algorithm>
#include <array>
#include <bit>
#include <functional>
#include <limits>
#include <memory>
#include <span>
#include <string_view>
#include <unordered_map>
#include <utility>
#include "base/functional/callback_helpers.h"
#include "base/process/process_handle.h"
#include "base/task/sequenced_task_runner.h"
#include "base/threading/platform_thread.h"
#include "base/time/time.h"
#include "content/public/browser/weak_document_ptr.h"

#include "brave/components/reverse_engineering_browser/browser/native_artifact_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_capture_scope.h"
#include "brave/components/reverse_engineering_browser/browser/native_network_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_probe_session.h"
#include "brave/components/reverse_engineering_browser/browser/native_recording_relay.h"
#include "brave/components/reverse_engineering_browser/browser/native_tab_of.h"
#include "brave/components/reverse_engineering_browser/browser/native_tab_resolver.h"
#include "brave/components/reverse_engineering_browser/common/native_network_request.h"
#include "brave/components/reverse_engineering_browser/common/native_network_scope.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_queue.h"
#include "brave/components/reverse_engineering_browser/common/native_stream_ledger.h"
#include "brave/components/reverse_engineering_browser/common/native_wasm_guest_adapter.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/render_process_host.h"
#include "content/public/browser/web_contents.h"

namespace reb {

namespace {

// Callers have checked that the record holds exactly one fixed-layout event.
NativeProbeEvent EventFromRecord(std::span<const std::uint8_t> record) {
  std::array<std::uint8_t, sizeof(NativeProbeEvent)> bytes{};
  std::ranges::copy(record.first(bytes.size()), bytes.begin());
  return std::bit_cast<NativeProbeEvent>(bytes);
}

// Live frames of the process, also kept by the resolver for later drains.
std::unordered_map<std::uint64_t, std::uint32_t> CurrentFrameTabs(const int renderer_process_id) {
  std::unordered_map<std::uint64_t, std::uint32_t> tabs;
  content::RenderProcessHost* const process =
      content::RenderProcessHost::FromID(renderer_process_id);
  if (!process) {
    return tabs;
  }
  process->ForEachRenderFrameHost([&tabs, renderer_process_id](content::RenderFrameHost* frame) {
    const std::uint32_t tab_id = NativeTabOf(frame);
    if (tab_id == 0) {
      return;
    }
    const base::UnguessableToken& token = frame->GetFrameToken().value();
    const NativeToken128 full{token.GetHighForSerialization(), token.GetLowForSerialization()};
    NativeTabResolver::Get().NoteFrame(renderer_process_id, full, tab_id);
    if (full.fold() != 0) {
      const auto [entry, inserted] = tabs.emplace(full.fold(), tab_id);
      if (!inserted && entry->second != tab_id) {
        entry->second = 0;
      }
    }
  });
  return tabs;
}

// A gap that takes the refused record's own renderer sequence slot, so the
// broker sees an explicit omission instead of a provisional hole. Callers
// have checked the record's session, process and nonzero sequence; a time
// the record could not have had is replaced by the refusal time.
NativeProbeEvent RendererGap(const NativeProbeEvent& source, const std::string_view reason) {
  const auto now =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  NativeProbeEvent gap;
  gap.header.category = NativeProbeCategory::kVm;
  gap.header.type = NativeProbeType::kGap;
  gap.header.session_id = source.header.session_id;
  gap.header.process_id = source.header.process_id;
  gap.header.thread_id = source.header.thread_id;
  gap.header.frame_id = source.header.frame_id;
  gap.header.sequence_number = source.header.sequence_number;
  gap.header.monotonic_time_ns =
      source.header.monotonic_time_ns && source.header.monotonic_time_ns <= now
          ? source.header.monotonic_time_ns
          : now;
  const auto size = std::min(reason.size(), gap.inline_payload.size());
  for (std::size_t i = 0; i < size; ++i)
    gap.inline_payload[i] = static_cast<std::byte>(static_cast<unsigned char>(reason[i]));
  gap.header.payload_size = static_cast<std::uint32_t>(size);
  return gap;
}

// The active frame whose live document a renderer observation names, if any.
content::RenderFrameHost* ActiveDocumentOwner(content::RenderProcessHost& process,
                                              const std::uint64_t frame_id,
                                              const std::uint64_t document_token_high,
                                              const std::uint64_t document_token_low) {
  content::RenderFrameHost* owner = nullptr;
  process.ForEachRenderFrameHost([&](content::RenderFrameHost* frame) {
    if (!frame->IsActive())
      return;
    const auto& token = frame->GetFrameToken().value();
    const auto& document = frame->GetDocumentToken().value();
    if ((std::rotl(token.GetHighForSerialization(), 17) ^ token.GetLowForSerialization()) ==
            frame_id &&
        document.GetHighForSerialization() == document_token_high &&
        document.GetLowForSerialization() == document_token_low)
      owner = frame;
  });
  return owner;
}

// How many times the browser yields to a producer that claimed a slot and has
// not published it, before it takes the producer for dead. A live producer
// publishes within a few instructions of its claim, so this only matters for
// one preempted between the two. A count, not a time, so the bound is the same
// on a loaded machine and the browser thread never waits on a clock.
constexpr std::uint32_t kUnpublishedSlotYields = 256;
// All the yields one closing drain may spend on slots whose producers have not
// published, however many such slots the page claims. A page can claim every
// slot of its queue and publish none; without this the drain would yield
// kUnpublishedSlotYields times for each of them. A handful of producers
// preempted mid-publish need a few yields each, so this leaves them what they
// need and no more.
constexpr std::uint32_t kClosedDrainYieldBudget = 4096;
// The most records one Drain call pops before it hands the thread back and
// continues on a later task. A page that publishes as fast as the browser pops
// would otherwise decide how long this loop runs.
constexpr std::uint64_t kDrainPopLimit = 2 * kNativeProbeQueueCapacity;

// The category an end record and an anchorless gap use: one the session
// admits, so the record is not refused for its category.
NativeProbeCategory AdmittedCategory(const NativeProbeCategory preferred,
                                     const std::uint64_t mask) {
  if ((NativeProbeCategoryMask(preferred) & mask) != 0) {
    return preferred;
  }
  return mask == 0 ? preferred : static_cast<NativeProbeCategory>(std::countr_zero(mask) + 1);
}

std::uint64_t NowNs() {
  return static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
}

}  // namespace

NativeProbeHost::NativeProbeHost(NativeProbeSession& session, const int renderer_process_id)
    : session_(session), renderer_process_id_(renderer_process_id) {
  session_->AddHost(*this);
}

NativeProbeHost::~NativeProbeHost() {
  Disable();
  ReleaseRecordingRings();
  NativeNetworkCaptureSink::Get().ForgetServiceWorkerAnswers(StreamProcessId());
  session_->RemoveHost(*this);
}

void NativeProbeHost::BindClient(mojo::PendingAssociatedRemote<mojom::NativeProbeClient> client) {
  client_.Bind(std::move(client));
  if (session_->IsActive()) {
    Configure(session_->session_id(), session_->category_mask(),
              session_->expires_at_monotonic_ns(), session_->capture_canvas_images(),
              session_->capture_request_content());
  }
}

void NativeProbeHost::BindReceiver(mojo::PendingReceiver<mojom::NativeProbeHost> receiver) {
  receiver_.reset();
  stream_end_waiter_.Reset();
  receiver_.Bind(std::move(receiver));
  // An unbound receiver means nothing more can arrive.
  receiver_.set_disconnect_handler(
      base::BindOnce(&mojo::Receiver<mojom::NativeProbeHost>::reset, base::Unretained(&receiver_)));
  // The process runs now, so its pid is known for the rest of the host's life.
  static_cast<void>(RendererOsPid());
}

// static
void NativeProbeHost::FinishAfterExit(std::unique_ptr<NativeProbeHost> host) {
  *host->renderer_exited_ = true;
  // The recorder seals each ring a thread of this process claimed from the
  // ring itself and removes the rest.
  host->ReleaseRecordingRings();
  // No one is left to answer. Nothing of this renderer can publish a slot any
  // more, so the stream closes at once and a slot its dead producer claimed is
  // counted without waiting.
  host->client_.reset();
  host->CloseStream();
  host->Drain();
  if (!host->receiver_.is_bound()) {
    return;
  }
  // Mojo runs this after every message the renderer sent was handled. The
  // handler owns the host until then.
  auto& receiver = host->receiver_;
  receiver.set_disconnect_handler(
      base::BindOnce([](std::unique_ptr<NativeProbeHost>) {}, std::move(host)));
}

void NativeProbeHost::EventsAvailable() {
  Drain();
}

void NativeProbeHost::AwaitStreamEnd(AwaitStreamEndCallback callback) {
  // The one it replaces is of an earlier configuration.
  AnswerStreamEnd(/*write_counts=*/false);
  stream_end_waiter_ = std::move(callback);
  if (!queue_) {
    AnswerStreamEnd(/*write_counts=*/false);
  }
}

void NativeProbeHost::AnswerStreamEnd(const bool write_counts) {
  if (stream_end_waiter_) {
    std::move(stream_end_waiter_).Run(write_counts);
  }
}

bool NativeProbeHost::HoldsLastCounts() const {
  return queue_ && !closing_ && queue_->Held() != 0;
}

bool NativeProbeHost::AwaitsLastCounts() {
  if (HoldsLastCounts()) {
    if (stream_end_waiter_) {
      last_counts_requested_ = true;
      AnswerStreamEnd(/*write_counts=*/true);
    }
    // The page runs on while its counts are on the way: keep room for them.
    Drain();
    if (last_counts_requested_ && HoldsLastCounts()) {
      return true;
    }
  }
  CloseStream();
  return false;
}

void NativeProbeHost::AdvanceWasmWindow(const std::uint64_t now) {
  if (now >= wasm_window_started_ns_ && now - wasm_window_started_ns_ < kNativeWasmSampleWindowNs)
    return;
  wasm_window_started_ns_ = now;
  wasm_capture_count_ = 0;
  wasm_indirect_capture_count_ = 0;
  wasm_execution_capture_count_ = 0;
}

std::optional<NativeWasmModuleTransfer> NativeProbeHost::ResolveWasmModule(
    const std::uint64_t module_token,
    mojo_base::BigBuffer& content,
    const std::uint64_t frame_id,
    const std::uint64_t execution_context_id,
    const std::uint64_t document_token_high,
    const std::uint64_t document_token_low) const {
  NativeWasmModuleTransfer module;
  if (!module_token) {
    if (content.size() == 0)
      return module;
    // Renderer shared memory remains writable: every check reads this copy.
    module.bytes.assign(content.begin(), content.end());
    module.known = true;
    module.size = module.bytes.size();
    module.digest = NativeGuestDigest(module.bytes);
    return module;
  }
  const auto bound = wasm_modules_.find(module_token);
  if (content.size() != 0 || bound == wasm_modules_.end() || bound->second.frame_id != frame_id ||
      bound->second.execution_context_id != execution_context_id ||
      bound->second.document_token_high != document_token_high ||
      bound->second.document_token_low != document_token_low)
    return std::nullopt;
  module.known = true;
  module.size = bound->second.size;
  module.digest = bound->second.digest;
  return module;
}

void NativeProbeHost::BindWasmModule(const std::uint64_t token,
                                     const NativeWasmModuleTransfer& module,
                                     const std::uint64_t frame_id,
                                     const std::uint64_t execution_context_id,
                                     const std::uint64_t document_token_high,
                                     const std::uint64_t document_token_low,
                                     const std::uint32_t tab_id) {
  if (!token || module.bytes.empty())
    return;
  // Tokens are this renderer's sequence numbers, so the smallest is the
  // oldest binding. Its thread sends the module again in its next window.
  wasm_modules_[token] = {frame_id, execution_context_id, document_token_high, document_token_low,
                          tab_id,   module.size,          module.digest};
  while (wasm_modules_.size() > kWasmModuleBindingLimit)
    wasm_modules_.erase(wasm_modules_.begin());
}

std::optional<NativeProbeHost::WasmRecordDocument> NativeProbeHost::FindWasmRecordDocument(
    const std::uint64_t frame_id,
    const std::uint64_t document_token_high,
    const std::uint64_t document_token_low) const {
  WasmRecordDocument found;
  auto* const process = content::RenderProcessHost::FromID(renderer_process_id_);
  content::RenderFrameHost* const owner =
      process ? ActiveDocumentOwner(*process, frame_id, document_token_high, document_token_low)
              : nullptr;
  if (owner) {
    auto* contents = content::WebContents::FromRenderFrameHost(owner);
    auto* main_frame = contents ? contents->GetPrimaryMainFrame() : nullptr;
    if (main_frame)
      found.tab_id = static_cast<std::uint32_t>(main_frame->GetFrameTreeNodeId().value());
    const auto document = owner->GetWeakDocumentPtr();
    const std::weak_ptr<const std::uint64_t> lifetime = wasm_epoch_lifetime_;
    // An exit ends the document and then this host, not the capture. The sink
    // itself drops what a capture that ended left behind.
    found.is_current = [document, lifetime, exited = renderer_exited_]() {
      return *exited || (!lifetime.expired() && document.AsRenderFrameHostIfValid() != nullptr);
    };
    return found;
  }
  if (!*renderer_exited_)
    return std::nullopt;
  const auto known = std::ranges::find_if(wasm_modules_, [&](const auto& entry) {
    const WasmModuleBinding& binding = entry.second;
    return binding.frame_id == frame_id && binding.document_token_high == document_token_high &&
           binding.document_token_low == document_token_low;
  });
  if (known == wasm_modules_.end())
    return std::nullopt;
  found.tab_id = known->second.tab_id;
  found.is_current = [] { return true; };
  return found;
}

void NativeProbeHost::CaptureWasmRecords(const std::uint64_t capture_epoch,
                                         std::vector<mojom::NativeWasmRecordPtr> records) {
  NoteMojoNumbersReceived(capture_epoch, records.size());
  for (auto& record : records) {
    switch (record->which()) {
      case mojom::NativeWasmRecord::Tag::kDispatch: {
        auto& r = *record->get_dispatch();
        CaptureWasmDispatch(capture_epoch, r.session_id, r.sequence_number, r.monotonic_time_ns,
                            r.process_id, r.thread_id, r.frame_id, r.execution_context_id,
                            r.document_token_high, r.document_token_low, r.function_index,
                            r.module_byte_offset, r.selector, r.table_count, r.caller_observed,
                            r.caller_kind, r.caller_function_index, r.sample_index,
                            r.js_invocation_state, r.js_invocation_id, r.source_url, r.module_token,
                            std::move(r.content), r.credit_bytes);
        break;
      }
      case mojom::NativeWasmRecord::Tag::kIndirect: {
        auto& r = *record->get_indirect();
        CaptureWasmIndirect(capture_epoch, r.session_id, r.sequence_number, r.monotonic_time_ns,
                            r.process_id, r.thread_id, r.frame_id, r.execution_context_id,
                            r.document_token_high, r.document_token_low, r.function_index,
                            r.module_byte_offset, r.table_index, r.slot, r.callee_function_index,
                            r.resolution, r.sample_index, r.js_invocation_state, r.js_invocation_id,
                            r.source_url, r.module_token, std::move(r.content), r.credit_bytes);
        break;
      }
      case mojom::NativeWasmRecord::Tag::kExecution: {
        auto& r = *record->get_execution();
        CaptureWasmExecution(capture_epoch, r.session_id, r.sequence_number, r.monotonic_time_ns,
                             r.process_id, r.thread_id, r.frame_id, r.execution_context_id,
                             r.document_token_high, r.document_token_low, r.invocation_id,
                             r.function_index, r.module_byte_offset, r.related_sample_index, r.kind,
                             r.reason, r.bounds, r.known, r.related_stream, r.js_invocation_state,
                             r.js_invocation_id, r.source_url, r.module_token, std::move(r.content),
                             r.credit_bytes);
        break;
      }
    }
  }
}

void NativeProbeHost::CaptureWasmDispatch(const std::uint64_t capture_epoch,
                                          const std::uint64_t session_id,
                                          const std::uint64_t sequence_number,
                                          const std::uint64_t monotonic_time_ns,
                                          const std::uint32_t process_id,
                                          const std::uint32_t thread_id,
                                          const std::uint64_t frame_id,
                                          const std::uint64_t execution_context_id,
                                          const std::uint64_t document_token_high,
                                          const std::uint64_t document_token_low,
                                          const std::uint32_t function_index,
                                          const std::uint32_t module_byte_offset,
                                          const std::uint32_t selector,
                                          const std::uint32_t table_count,
                                          const bool caller_observed,
                                          const std::uint8_t caller_kind,
                                          const std::uint32_t caller_function_index,
                                          const std::uint32_t sample_index,
                                          const std::uint8_t js_invocation_state,
                                          const std::uint32_t js_invocation_id,
                                          const std::string& source_url,
                                          const std::uint64_t module_token,
                                          mojo_base::BigBuffer content,
                                          const std::uint64_t credit_bytes) {
  // The renderer gets its credit back once the browser no longer holds the
  // buffer: every path below copies the bytes out before returning.
  base::ScopedClosureRunner content_released(ArtifactCreditRelease(credit_bytes));
  constexpr auto mask = NativeProbeCategoryMask(NativeProbeCategory::kVm) |
                        NativeProbeCategoryMask(NativeProbeCategory::kArtifact);
  const auto now =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  // A retired configuration or another session has nothing to record into.
  if (!queue_ || !wasm_epoch_lifetime_ || capture_epoch != wasm_capture_epoch_ ||
      !session_->IsActive() || session_id != session_->session_id() ||
      (session_->category_mask() & mask) != mask || session_->IsExpiredAt(monotonic_time_ns, now))
    return;
  // Another identity's slot is not this renderer's to fill.
  if (!process_id || process_id != RendererOsPid() || !sequence_number)
    return;
  NativeWasmDispatchObservation observation;
  observation.header.category = NativeProbeCategory::kVm;
  observation.header.type = NativeProbeType::kWasmDispatchObservation;
  observation.header.session_id = session_id;
  observation.header.sequence_number = sequence_number;
  observation.header.monotonic_time_ns = monotonic_time_ns;
  observation.header.process_id = process_id;
  observation.header.thread_id = thread_id;
  observation.header.frame_id = frame_id;
  // This renderer's own sequence slot: every refusal fills it with a gap.
  const auto refuse = [&](std::string_view reason) {
    session_->Emit(RendererGap(NativeProbeEvent{.header = observation.header}, reason));
  };
  // Kind 0 with an index would publish a guessed function. An unwalked
  // record stays version 2: zero caller bytes are not an observed host.
  const bool caller_clear = caller_kind == kWasmDirectCallerUnknown && caller_function_index == 0;
  const bool caller_named =
      caller_kind == kWasmDirectCallerSameInstance && caller_function_index < 16U * 1024U * 1024U;
  const bool caller_ok = caller_observed ? (caller_clear || caller_named) : caller_clear;
  if (!monotonic_time_ns || monotonic_time_ns > now || !thread_id || !frame_id ||
      !execution_context_id || sample_index > kNativeWasmLastSampleIndex || !caller_ok ||
      function_index >= kNativeWasmFunctionIndexLimit ||
      table_count >= kNativeWasmFunctionIndexLimit) {
    refuse("native_wasm_dispatch_limit_or_invalid");
    return;
  }
  observation.execution_context_id = execution_context_id;
  observation.document_token_high = document_token_high;
  observation.document_token_low = document_token_low;
  observation.function_index = function_index;
  observation.module_byte_offset = module_byte_offset;
  observation.selector = selector;
  observation.table_count = table_count;
  observation.caller_observed = caller_observed;
  observation.caller_kind = caller_kind;
  observation.caller_function_index = caller_function_index;
  observation.sample_index = sample_index;
  observation.js_invocation_state = js_invocation_state;
  observation.js_invocation_id = js_invocation_id;
  observation.source_url = source_url;
  observation.module_token = module_token;
  auto module = ResolveWasmModule(module_token, content, frame_id, execution_context_id,
                                  document_token_high, document_token_low);
  if (!module) {
    refuse(module_token ? "native_wasm_dispatch_module_unbound"
                        : "native_wasm_dispatch_limit_or_invalid");
    return;
  }
  // Rejected before the window count is spent.
  observation.module_bytes = module->bytes;
  if (!module->known ||
      (module->bytes.empty() ? !IsValidNativeWasmDispatchFields(observation, module->size)
                             : !IsValidNativeWasmDispatchInput(observation))) {
    refuse("native_wasm_dispatch_module_invalid");
    return;
  }
  observation.module_bytes = {};
  auto document = FindWasmRecordDocument(frame_id, document_token_high, document_token_low);
  if (!document) {
    refuse("native_wasm_dispatch_document_unavailable");
    return;
  }
  const auto& policy = session_->wasm_sample_budget();
  if (!NativeWasmFunctionAllowed(policy, function_index) ||
      !NativeWasmModuleAllowed(policy, module->digest.data())) {
    refuse("native_wasm_dispatch_browser_filtered");
    return;
  }
  AdvanceWasmWindow(now);
  // Every record has no renderer window, so it has no ceiling here either.
  if (!policy.every_record && wasm_capture_count_ >= kWasmBrowserWindowLimit) {
    refuse("native_wasm_dispatch_browser_budget_incomplete");
    return;
  }
  ++wasm_capture_count_;
  BindWasmModule(sequence_number, *module, frame_id, execution_context_id, document_token_high,
                 document_token_low, document->tab_id);
  observation.header.tab_id = document->tab_id;
  NativeArtifactCaptureSink::Get().CaptureWasmDispatch(observation, std::move(*module),
                                                       std::move(document->is_current));
}

void NativeProbeHost::CaptureWasmIndirect(const std::uint64_t capture_epoch,
                                          const std::uint64_t session_id,
                                          const std::uint64_t sequence_number,
                                          const std::uint64_t monotonic_time_ns,
                                          const std::uint32_t process_id,
                                          const std::uint32_t thread_id,
                                          const std::uint64_t frame_id,
                                          const std::uint64_t execution_context_id,
                                          const std::uint64_t document_token_high,
                                          const std::uint64_t document_token_low,
                                          const std::uint32_t function_index,
                                          const std::uint32_t module_byte_offset,
                                          const std::uint32_t table_index,
                                          const std::uint32_t slot,
                                          const std::uint32_t callee_function_index,
                                          const std::uint32_t resolution,
                                          const std::uint32_t sample_index,
                                          const std::uint8_t js_invocation_state,
                                          const std::uint32_t js_invocation_id,
                                          const std::string& source_url,
                                          const std::uint64_t module_token,
                                          mojo_base::BigBuffer content,
                                          const std::uint64_t credit_bytes) {
  // The renderer gets its credit back once the browser no longer holds the
  // buffer: every path below copies the bytes out before returning.
  base::ScopedClosureRunner content_released(ArtifactCreditRelease(credit_bytes));
  constexpr auto mask = NativeProbeCategoryMask(NativeProbeCategory::kVm) |
                        NativeProbeCategoryMask(NativeProbeCategory::kArtifact);
  const auto now =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  // A retired configuration or another session has nothing to record into.
  if (!queue_ || !wasm_epoch_lifetime_ || capture_epoch != wasm_capture_epoch_ ||
      !session_->IsActive() || session_id != session_->session_id() ||
      (session_->category_mask() & mask) != mask || session_->IsExpiredAt(monotonic_time_ns, now))
    return;
  // Another identity's slot is not this renderer's to fill.
  if (!process_id || process_id != RendererOsPid() || !sequence_number)
    return;
  NativeWasmIndirectObservation observation;
  observation.header.category = NativeProbeCategory::kVm;
  observation.header.type = NativeProbeType::kWasmIndirectObservation;
  observation.header.session_id = session_id;
  observation.header.sequence_number = sequence_number;
  observation.header.monotonic_time_ns = monotonic_time_ns;
  observation.header.process_id = process_id;
  observation.header.thread_id = thread_id;
  observation.header.frame_id = frame_id;
  // This renderer's own sequence slot: every refusal fills it with a gap.
  const auto refuse = [&](std::string_view reason) {
    session_->Emit(RendererGap(NativeProbeEvent{.header = observation.header}, reason));
  };
  if (!monotonic_time_ns || monotonic_time_ns > now || !thread_id || !frame_id ||
      !execution_context_id || sample_index > kNativeWasmLastSampleIndex ||
      resolution >= kNativeWasmIndirectResolutionCount ||
      function_index >= kNativeWasmFunctionIndexLimit ||
      table_index >= kNativeWasmFunctionIndexLimit || slot >= kNativeWasmFunctionIndexLimit ||
      callee_function_index >= kNativeWasmFunctionIndexLimit) {
    refuse("native_wasm_indirect_limit_or_invalid");
    return;
  }
  observation.execution_context_id = execution_context_id;
  observation.document_token_high = document_token_high;
  observation.document_token_low = document_token_low;
  observation.function_index = function_index;
  observation.module_byte_offset = module_byte_offset;
  observation.table_index = table_index;
  observation.slot = slot;
  observation.callee_function_index = callee_function_index;
  observation.resolution = static_cast<NativeWasmIndirectResolution>(resolution);
  observation.sample_index = sample_index;
  observation.js_invocation_state = js_invocation_state;
  observation.js_invocation_id = js_invocation_id;
  observation.source_url = source_url;
  observation.module_token = module_token;
  auto module = ResolveWasmModule(module_token, content, frame_id, execution_context_id,
                                  document_token_high, document_token_low);
  if (!module) {
    refuse(module_token ? "native_wasm_indirect_module_unbound"
                        : "native_wasm_indirect_limit_or_invalid");
    return;
  }
  observation.module_bytes = module->bytes;
  if (!module->known ||
      (module->bytes.empty() ? !IsValidNativeWasmIndirectFields(observation, module->size)
                             : !IsValidNativeWasmIndirectInput(observation))) {
    refuse("native_wasm_indirect_module_invalid");
    return;
  }
  observation.module_bytes = {};
  auto document = FindWasmRecordDocument(frame_id, document_token_high, document_token_low);
  if (!document) {
    refuse("native_wasm_indirect_document_unavailable");
    return;
  }
  const auto& policy = session_->wasm_sample_budget();
  if (!NativeWasmFunctionAllowed(policy, function_index) ||
      !NativeWasmModuleAllowed(policy, module->digest.data())) {
    refuse("native_wasm_indirect_browser_filtered");
    return;
  }
  AdvanceWasmWindow(now);
  if (!policy.every_record && wasm_indirect_capture_count_ >= kWasmBrowserWindowLimit) {
    refuse("native_wasm_indirect_browser_budget_incomplete");
    return;
  }
  ++wasm_indirect_capture_count_;
  BindWasmModule(sequence_number, *module, frame_id, execution_context_id, document_token_high,
                 document_token_low, document->tab_id);
  observation.header.tab_id = document->tab_id;
  NativeArtifactCaptureSink::Get().CaptureWasmIndirect(observation, std::move(*module),
                                                       std::move(document->is_current));
}

void NativeProbeHost::CaptureWasmExecution(const std::uint64_t capture_epoch,
                                           const std::uint64_t session_id,
                                           const std::uint64_t sequence_number,
                                           const std::uint64_t monotonic_time_ns,
                                           const std::uint32_t process_id,
                                           const std::uint32_t thread_id,
                                           const std::uint64_t frame_id,
                                           const std::uint64_t execution_context_id,
                                           const std::uint64_t document_token_high,
                                           const std::uint64_t document_token_low,
                                           const std::uint32_t invocation_id,
                                           const std::uint32_t function_index,
                                           const std::uint32_t module_byte_offset,
                                           const std::uint32_t related_sample_index,
                                           const std::uint8_t kind,
                                           const std::uint8_t reason,
                                           const std::uint8_t bounds,
                                           const std::uint8_t known,
                                           const std::uint8_t related_stream,
                                           const std::uint8_t js_invocation_state,
                                           const std::uint32_t js_invocation_id,
                                           const std::string& source_url,
                                           const std::uint64_t module_token,
                                           mojo_base::BigBuffer content,
                                           const std::uint64_t credit_bytes) {
  // The renderer gets its credit back once the browser no longer holds the
  // buffer: every path below copies the bytes out before returning.
  base::ScopedClosureRunner content_released(ArtifactCreditRelease(credit_bytes));
  constexpr auto mask = NativeProbeCategoryMask(NativeProbeCategory::kVm) |
                        NativeProbeCategoryMask(NativeProbeCategory::kArtifact);
  const auto now =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  if (!queue_ || !wasm_epoch_lifetime_ || capture_epoch != wasm_capture_epoch_ ||
      !session_->IsActive() || session_id != session_->session_id() ||
      (session_->category_mask() & mask) != mask || session_->IsExpiredAt(monotonic_time_ns, now))
    return;
  // Another identity's slot is not this renderer's to fill.
  if (!process_id || process_id != RendererOsPid() || !sequence_number)
    return;
  NativeWasmExecutionObservation observation;
  observation.header.category = NativeProbeCategory::kVm;
  observation.header.type = NativeProbeType::kWasmExecutionOutcome;
  observation.header.session_id = session_id;
  observation.header.sequence_number = sequence_number;
  observation.header.monotonic_time_ns = monotonic_time_ns;
  observation.header.process_id = process_id;
  observation.header.thread_id = thread_id;
  observation.header.frame_id = frame_id;
  const auto refuse = [&](std::string_view reason_name) {
    session_->Emit(RendererGap(NativeProbeEvent{.header = observation.header}, reason_name));
  };
  if (!monotonic_time_ns || monotonic_time_ns > now || !thread_id || !frame_id ||
      !execution_context_id || !invocation_id || kind > 1 ||
      reason >= kNativeWasmExecutionReasonCount) {
    refuse("native_wasm_execution_limit_or_invalid");
    return;
  }
  auto module = ResolveWasmModule(module_token, content, frame_id, execution_context_id,
                                  document_token_high, document_token_low);
  if (!module) {
    refuse(module_token ? "native_wasm_execution_module_unbound"
                        : "native_wasm_execution_limit_or_invalid");
    return;
  }
  AdvanceWasmWindow(now);
  if (!session_->wasm_sample_budget().every_record &&
      wasm_execution_capture_count_ >= kWasmBrowserWindowLimit) {
    refuse("native_wasm_execution_browser_budget_incomplete");
    return;
  }
  ++wasm_execution_capture_count_;
  auto document = FindWasmRecordDocument(frame_id, document_token_high, document_token_low);
  if (!document) {
    refuse("native_wasm_execution_document_unavailable");
    return;
  }
  observation.header.tab_id = document->tab_id;
  observation.execution_context_id = execution_context_id;
  observation.document_token_high = document_token_high;
  observation.document_token_low = document_token_low;
  observation.invocation_id = invocation_id;
  observation.function_index = function_index;
  observation.module_byte_offset = module_byte_offset;
  observation.related_sample_index = related_sample_index;
  observation.kind = static_cast<NativeWasmExecutionKind>(kind);
  observation.reason = static_cast<NativeWasmExecutionReason>(reason);
  observation.bounds = static_cast<NativeWasmExecutionBounds>(bounds);
  observation.known = known;
  observation.related_stream = static_cast<NativeWasmExecutionStream>(related_stream);
  observation.js_invocation_state = js_invocation_state;
  observation.js_invocation_id = js_invocation_id;
  observation.source_url = source_url;
  observation.module_token = module_token;
  // The sink checks the record against these bytes, or this bound size.
  BindWasmModule(sequence_number, *module, frame_id, execution_context_id, document_token_high,
                 document_token_low, document->tab_id);
  NativeArtifactCaptureSink::Get().CaptureWasmExecution(observation, std::move(*module),
                                                        std::move(document->is_current));
}

void NativeProbeHost::CaptureNativeGuest(const std::uint64_t capture_epoch,
                                         const std::vector<std::uint8_t>& invocation_record,
                                         const std::vector<std::uint8_t>& dispatch_record,
                                         const std::uint64_t execution_context_id,
                                         const std::uint64_t document_token_high,
                                         const std::uint64_t document_token_low,
                                         const std::string& source_url,
                                         const std::string& adapter_json,
                                         mojo_base::BigBuffer wasm_module,
                                         mojo_base::BigBuffer bytecode,
                                         const std::uint64_t credit_bytes) {
  // The renderer gets its credit back once the browser no longer holds the
  // module: it is copied out below or dropped.
  base::ScopedClosureRunner module_released(ArtifactCreditRelease(credit_bytes));
  // The dispatch record is a new number each time; the invocation marker repeats
  // its number in each sample of an activation, which only overcounts, and the
  // renderer's own count caps what is believed.
  NoteMojoNumbersReceived(capture_epoch, 2);
  const auto mask = NativeProbeCategoryMask(NativeProbeCategory::kVm) |
                    NativeProbeCategoryMask(NativeProbeCategory::kArtifact);
  // A retired configuration's records are discarded like its queue records.
  if (!queue_ || !capture_epoch || capture_epoch != wasm_capture_epoch_ || !session_->IsActive() ||
      (session_->category_mask() & mask) != mask ||
      invocation_record.size() != sizeof(NativeProbeEvent) ||
      dispatch_record.size() != sizeof(NativeProbeEvent))
    return;
  NativeGuestCapture capture;
  capture.invocation = EventFromRecord(invocation_record);
  capture.dispatch = EventFromRecord(dispatch_record);
  const auto& h = capture.dispatch.header;
  const bool own_identity = h.session_id == session_->session_id() && h.sequence_number &&
                            h.process_id && h.process_id == RendererOsPid();
  const bool carries_module = wasm_module.size() != 0;
  // Every refusal is explicit: the dispatch slot becomes a gap and a refused
  // module transfer is reported so the renderer can resend those bytes.
  const auto refuse = [&](std::string_view reason) {
    if (own_identity)
      session_->Emit(RendererGap(capture.dispatch, reason));
    if (carries_module && own_identity)
      SendNativeGuestModuleStatus(capture_epoch, h.sequence_number, false);
  };
  // Counted before any check, so a renderer cannot spend past the recipe's
  // budget with refused captures either.
  ++guest_capture_count_;
  const auto now =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  if (!own_identity || !h.monotonic_time_ns || h.monotonic_time_ns > now ||
      capture.invocation.header.monotonic_time_ns > h.monotonic_time_ns ||
      (carries_module && wasm_module.size() < 8) || bytecode.size() == 0 ||
      bytecode.size() > kNativeGuestSnapshotLimit) {
    refuse("native_guest_capture_invalid");
    return;
  }
  if (adapter_json.empty() || adapter_json != session_->guest_adapter_json()) {
    refuse("native_guest_adapter_mismatch");
    return;
  }
  auto* process = content::RenderProcessHost::FromID(renderer_process_id_);
  content::RenderFrameHost* owner =
      process ? ActiveDocumentOwner(*process, h.frame_id, document_token_high, document_token_low)
              : nullptr;
  if (!owner) {
    refuse("native_guest_document_unavailable");
    return;
  }
  auto* contents = content::WebContents::FromRenderFrameHost(owner);
  auto* main_frame = contents ? contents->GetPrimaryMainFrame() : nullptr;
  const auto tab =
      main_frame ? static_cast<std::uint32_t>(main_frame->GetFrameTreeNodeId().value()) : 0;
  capture.invocation.header.tab_id = tab;
  capture.dispatch.header.tab_id = tab;
  // Private copies defeat shared BigBuffer mutation between hashing and transfer.
  const std::vector<std::uint8_t> module_copy(wasm_module.begin(), wasm_module.end());
  const std::vector<std::uint8_t> bytecode_copy(bytecode.begin(), bytecode.end());
  // adapter_json equals the session's recipe, so it is parsed once per
  // capture configuration rather than once per sample.
  if (!guest_adapter_ || guest_adapter_->json != adapter_json)
    guest_adapter_ = ParseNativeWasmGuestAdapter(adapter_json);
  const auto& adapter = guest_adapter_;
  if (!adapter ||
      (!module_copy.empty() && NativeGuestDigest(module_copy) != adapter->module_sha256)) {
    refuse("native_guest_module_mismatch");
    return;
  }
  // The recipe's own budget is the only one: no browser ceiling below it.
  if (guest_capture_count_ > adapter->sample_limit) {
    refuse("native_guest_browser_sample_budget");
    return;
  }
  const auto field = [&](std::size_t offset, std::size_t width) {
    std::uint64_t value = 0;
    for (std::size_t n = 0; n < width; ++n)
      value |= std::to_integer<std::uint64_t>(capture.dispatch.inline_payload[offset + n])
               << (n * 8U);
    return value;
  };
  // The dispatch must be at the configured site its invocation marker names.
  // All sites count against the one sample budget above.
  std::uint32_t site_index = 0;
  const auto* site = FindNativeGuestSite(*adapter, static_cast<std::uint32_t>(field(4, 4)),
                                         static_cast<std::uint32_t>(field(8, 4)), &site_index);
  std::uint64_t marker_site = 0;
  for (std::size_t n = 0; n < 4; ++n)
    marker_site |= std::to_integer<std::uint64_t>(capture.invocation.inline_payload[80 + n])
                   << (n * 8U);
  if (!site || marker_site != site_index || field(20, 4) >= adapter->sample_limit ||
      field(76, 4) != site->pc_local_index || field(88, 4) != site->memory_index ||
      field(80, 8) != static_cast<std::uint64_t>(site->pc_adjustment) ||
      bytecode_copy.size() < site->opcode_width ||
      field(40, 8) > bytecode_copy.size() - site->opcode_width) {
    refuse("native_guest_capture_invalid");
    return;
  }
  std::uint32_t opcode = 0;
  for (std::uint32_t n = 0; n < site->opcode_width; ++n) {
    const auto shift = site->opcode_big_endian ? 8U * (site->opcode_width - n - 1U) : 8U * n;
    opcode |= static_cast<std::uint32_t>(bytecode_copy[static_cast<std::size_t>(field(40, 8)) + n])
              << shift;
  }
  if (field(92, 4) != opcode) {
    refuse("native_guest_capture_invalid");
    return;
  }
  capture.execution_context_id = execution_context_id;
  capture.document_token_high = document_token_high;
  capture.document_token_low = document_token_low;
  capture.source_url = source_url;
  capture.adapter_json = adapter_json;
  capture.module_bytes = module_copy;
  capture.bytecode_bytes = bytecode_copy;
  const auto document = owner->GetWeakDocumentPtr();
  const std::weak_ptr<const std::uint64_t> lifetime = wasm_epoch_lifetime_;
  std::function<void(bool)> module_status;
  if (carries_module) {
    module_status = [host = weak_factory_.GetWeakPtr(), capture_epoch,
                     token = h.sequence_number](bool accepted) {
      if (host)
        host->SendNativeGuestModuleStatus(capture_epoch, token, accepted);
    };
  }
  NativeArtifactCaptureSink::Get().CaptureNativeGuest(
      capture, capture_epoch,
      [document, lifetime]() {
        auto* current = document.AsRenderFrameHostIfValid();
        return !lifetime.expired() && current && current->IsActive();
      },
      std::move(module_status));
}

void NativeProbeHost::SendNativeGuestModuleStatus(const std::uint64_t capture_epoch,
                                                  const std::uint64_t module_token,
                                                  const bool accepted) {
  if (client_.is_bound() && capture_epoch && capture_epoch == wasm_capture_epoch_)
    client_->NativeGuestModuleStatus(capture_epoch, module_token, accepted);
}

void NativeProbeHost::CaptureNativeGuestHost(const std::uint64_t capture_epoch,
                                             const std::vector<std::uint8_t>& event_record) {
  // The renderer bounds parent-routed hosts per configuration and the sink
  // bounds what it holds; every admitted host is published, with or without
  // its parent link.
  NoteMojoNumbersReceived(capture_epoch, 1);
  if (!queue_ || !capture_epoch || capture_epoch != wasm_capture_epoch_ || !session_->IsActive() ||
      event_record.size() != sizeof(NativeProbeEvent))
    return;
  NativeProbeEvent event = EventFromRecord(event_record);
  const auto now =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  const bool own_identity = event.header.session_id == session_->session_id() &&
                            event.header.sequence_number && event.header.process_id &&
                            event.header.process_id == RendererOsPid();
  if (own_identity && (!event.header.monotonic_time_ns || event.header.monotonic_time_ns > now)) {
    session_->Emit(RendererGap(event, "native_guest_host_malformed"));
    return;
  }
  if (!own_identity) {
    // Another identity's slot is not this renderer's to fill.
    if (!guest_host_malformed_gap_emitted_) {
      guest_host_malformed_gap_emitted_ = true;
      NativeProbeEvent gap;
      gap.header.category = NativeProbeCategory::kVm;
      gap.header.type = NativeProbeType::kGap;
      gap.header.session_id = session_->session_id();
      gap.header.sequence_number = NativeProbeSession::Get().NextBrowserSequence();
      gap.header.monotonic_time_ns = now;
      gap.header.process_id = static_cast<std::uint32_t>(base::GetCurrentProcId());
      gap.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
      constexpr std::string_view reason = "native_guest_host_malformed";
      gap.header.payload_size = reason.size();
      for (std::size_t i = 0; i < reason.size(); ++i)
        gap.inline_payload[i] = static_cast<std::byte>(reason[i]);
      session_->Emit(gap);
    }
    return;
  }
  event.header.tab_id = FrameTab(CurrentFrameTabs(renderer_process_id_), event.header.frame_id);
  NativeArtifactCaptureSink::Get().CaptureNativeGuestHost(event, capture_epoch);
}

// Whether a renderer's request_target child names this target: version 2,
// complete as sent, its length and inline prefix those of `target`, and an
// origin of its own scheme. The browser fills in what it retained.
bool IsRendererTargetChild(const NativeProbeEvent& event,
                           const std::string_view origin,
                           const std::string_view target) {
  const auto byte = [&](const std::size_t at) {
    return static_cast<std::uint8_t>(event.inline_payload[at]);
  };
  const auto read = [&](const std::size_t at, const std::size_t width) {
    std::uint64_t value = 0;
    for (std::size_t i = 0; i < width; ++i) {
      value |= std::uint64_t{byte(at + i)} << (8U * i);
    }
    return value;
  };
  const auto scheme = static_cast<NativeRequestScheme>(byte(8));
  const std::string_view prefix = scheme == NativeRequestScheme::kHttps  ? "https://"
                                  : scheme == NativeRequestScheme::kHttp ? "http://"
                                  : scheme == NativeRequestScheme::kWss  ? "wss://"
                                  : scheme == NativeRequestScheme::kWs   ? "ws://"
                                                                         : "";
  if (event.header.category != NativeProbeCategory::kNetwork ||
      event.header.type != NativeProbeType::kRequestTarget ||
      event.header.payload_size != kNativeRequestPayloadSize || !event.header.parent_event_id ||
      !event.header.request_id || event.header.artifact_id != 0 ||
      read(0, 2) != kNativeRequestTargetPayloadVersion || read(2, 2) != kNativeRequestPayloadSize ||
      read(4, 4) != target.size() || byte(9) != 0 || prefix.empty() ||
      target.size() <= kNativeRequestTargetPrefixBytes ||
      target.size() > kNativeRequestTargetMaxBytes || origin.size() <= prefix.size() ||
      origin.size() > kNativeArtifactMaxUrlBytes || !origin.starts_with(prefix)) {
    return false;
  }
  for (std::size_t i = 0; i < kNativeRequestTargetPrefixBytes; ++i) {
    if (byte(12 + i) != static_cast<std::uint8_t>(target[i])) {
      return false;
    }
  }
  return true;
}

void NativeProbeHost::CaptureRendererTarget(const std::vector<std::uint8_t>& event_record,
                                            const std::string& origin,
                                            const std::string& target) {
  // The renderer pushed the parent before sending this, so draining first
  // emits it, and its exclusion decision, ahead of its child.
  Drain();
  if (queue_)
    ++mojo_received_;
  if (!queue_ || browser_internal_ || IsBrowserInternal() || !session_->IsActive() ||
      event_record.size() != sizeof(NativeProbeEvent)) {
    return;
  }
  NativeProbeEvent event = EventFromRecord(event_record);
  if (event.header.session_id != session_->session_id() || !event.header.sequence_number ||
      !event.header.process_id || event.header.process_id != RendererOsPid()) {
    // Another identity's slot is not this renderer's to fill.
    return;
  }
  const auto now =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  // Only a content capture keeps targets; a child the renderer could not have
  // sent leaves an explicit gap in its slot.
  if (!session_->capture_request_content() || !event.header.monotonic_time_ns ||
      event.header.monotonic_time_ns > now || !IsRendererTargetChild(event, origin, target)) {
    NativeProbeEvent gap = RendererGap(event, "renderer_target_malformed");
    gap.header.category = NativeProbeCategory::kNetwork;
    session_->Emit(gap);
    return;
  }
  if (IsExcludedRequestRecord(event)) {
    return;
  }
  if (const std::uint32_t tab =
          FrameTab(CurrentFrameTabs(renderer_process_id_), event.header.frame_id)) {
    event.header.tab_id = tab;
  }
  NativeRequestTarget kept;
  kept.target_length = static_cast<std::uint32_t>(target.size());
  kept.scheme = static_cast<NativeRequestScheme>(event.inline_payload[8]);
  kept.port = static_cast<std::uint16_t>(static_cast<std::uint8_t>(event.inline_payload[10]) |
                                         static_cast<std::uint8_t>(event.inline_payload[11]) << 8U);
  std::copy_n(target.begin(), kept.prefix.size(), kept.prefix.begin());
  NativeNetworkCaptureSink::RetainRendererTarget(event, kept, origin, target);
  session_->Emit(event);
}

void NativeProbeHost::CaptureServiceWorkerAnswer(const std::uint64_t session_id,
                                                 const std::uint32_t request_id,
                                                 const std::uint64_t frame_id,
                                                 mojom::NativeServiceWorkerAnswerPtr answer) {
  Drain();
  if (!queue_ || browser_internal_ || IsBrowserInternal() || !session_->IsActive() || !answer ||
      session_id != session_->session_id() || request_id == 0 ||
      // No renderer of ours sends a body it says is not there.
      (!answer->has_body && answer->body.is_valid()) ||
      std::ranges::find(excluded_requests_, request_id) != excluded_requests_.end()) {
    return;
  }
  // An extension's worker answers for the extension's own files, whose
  // requests are left out as extension traffic is.
  GURL url(answer->url);
  if (!url.SchemeIsHTTPOrHTTPS() && !session_->capture_extension_traffic()) {
    return;
  }
  NativeNetworkCaptureSink::Get().RecordServiceWorkerAnswer(
      {.process_id = StreamProcessId(),
       .request_id = request_id,
       .tab_id = FrameTab(CurrentFrameTabs(renderer_process_id_), frame_id),
       .frame_id = frame_id},
      {.url = std::move(url),
       .resource_type = answer->resource_type,
       .mime_type = std::move(answer->mime_type),
       .raw_headers = std::string(answer->raw_headers.begin(), answer->raw_headers.end()),
       .has_body = answer->has_body,
       .body = std::move(answer->body)});
}

void NativeProbeHost::NoteServiceWorkerEnd(const NativeProbeEvent& event) {
  if ((event.header.type != NativeProbeType::kRequestCompleted &&
       event.header.type != NativeProbeType::kRequestFailed) ||
      (event.header.flags & static_cast<std::uint16_t>(NativeProbeFlag::kFromServiceWorker)) == 0) {
    return;
  }
  NativeNetworkCaptureSink::Get().EndServiceWorkerAnswer(
      event.header.process_id, static_cast<std::uint32_t>(event.header.request_id),
      event.header.error_code);
}

void NativeProbeHost::CaptureGeneratedArtifact(const std::uint16_t kind,
                                               const std::uint16_t capture_origin,
                                               const std::uint64_t creator_event_id,
                                               const std::uint64_t execution_context_id,
                                               const std::uint64_t frame_id,
                                               const std::string& source_url,
                                               mojo_base::BigBuffer content,
                                               std::uint64_t allocating_script_id,
                                               bool allocating_script_is_eval,
                                               mojo_base::BigBuffer allocating_script_source,
                                               std::uint64_t allocating_script_session_id,
                                               const std::uint64_t credit_bytes) {
  // Whatever happens to the content, the renderer gets its credit back once
  // the browser no longer holds the buffer. A runtime typed array's charge
  // covers its allocating script source too; each part is released with the
  // buffer that holds it.
  const std::uint64_t source_credit =
      std::min<std::uint64_t>(credit_bytes, allocating_script_source.size());
  base::ScopedClosureRunner source_released(ArtifactCreditRelease(source_credit));
  base::ScopedClosureRunner content_released(ArtifactCreditRelease(credit_bytes - source_credit));
  // Content does not pass through Drain, which refuses a renderer that became
  // browser-internal after admission (a spare given a WebUI page).
  if (browser_internal_ || IsBrowserInternal()) {
    return;
  }
  if (kind == static_cast<std::uint16_t>(NativeArtifactKind::kBytecodeBuffer) &&
      capture_origin ==
          static_cast<std::uint16_t>(NativeArtifactCaptureOrigin::kRuntimeTypedArray)) {
    NativeArtifactCaptureSink::Get().CaptureRuntimeTypedArray(
        renderer_process_id_, allocating_script_session_id, allocating_script_id,
        allocating_script_is_eval, creator_event_id, execution_context_id, frame_id, source_url,
        std::move(allocating_script_source), std::move(source_released), std::move(content),
        std::move(content_released));
    return;
  }
  const bool stack_artifact =
      kind == static_cast<std::uint16_t>(NativeArtifactKind::kStack) &&
      capture_origin == static_cast<std::uint16_t>(NativeArtifactCaptureOrigin::kRequestStack);
  // The text of a compiled script or a Wasm module is answered once the
  // receiver has settled it: the renderer calls a later repeat a duplicate only
  // after the answer says the store holds the bytes.
  const bool source_artifact =
      (kind == static_cast<std::uint16_t>(NativeArtifactKind::kJavaScript) &&
       (capture_origin ==
            static_cast<std::uint16_t>(NativeArtifactCaptureOrigin::kCompiledScript) ||
        capture_origin ==
            static_cast<std::uint16_t>(NativeArtifactCaptureOrigin::kDynamicJavaScript) ||
        capture_origin ==
            static_cast<std::uint16_t>(NativeArtifactCaptureOrigin::kShieldsInjected))) ||
      kind == static_cast<std::uint16_t>(NativeArtifactKind::kWasm);
  std::function<void()> on_refused;
  std::function<void()> on_stored;
  if (stack_artifact) {
    on_refused = [host = weak_factory_.GetWeakPtr(), creator_event_id] {
      if (host) {
        host->SendNativeStackArtifactRefused(creator_event_id);
      }
    };
  } else if (source_artifact) {
    on_refused = [host = weak_factory_.GetWeakPtr(), creator_event_id] {
      if (host) {
        host->SendNativeSourceArtifactSettled(creator_event_id, false);
      }
    };
    on_stored = [host = weak_factory_.GetWeakPtr(), creator_event_id] {
      if (host) {
        host->SendNativeSourceArtifactSettled(creator_event_id, true);
      }
    };
  }
  NativeArtifactCaptureSink::Get().CaptureGeneratedArtifact(
      static_cast<NativeArtifactKind>(kind),
      static_cast<NativeArtifactCaptureOrigin>(capture_origin), creator_event_id,
      execution_context_id, frame_id, source_url, std::move(content), 0, std::move(on_refused),
      std::move(content_released), RendererOsPid(), std::move(on_stored));
}

void NativeProbeHost::SendNativeSourceArtifactSettled(const std::uint64_t creator_event_id,
                                                      const bool stored) {
  if (client_.is_bound()) {
    client_->NativeSourceArtifactSettled(creator_event_id, stored);
  }
}

void NativeProbeHost::SendNativeStackArtifactRefused(const std::uint64_t creator_event_id) {
  if (client_.is_bound()) {
    client_->NativeStackArtifactRefused(creator_event_id);
  }
}

base::OnceClosure NativeProbeHost::ArtifactCreditRelease(const std::uint64_t bytes) {
  return bytes != 0 ? base::BindOnce(&NativeProbeHost::SendReleaseArtifactCredit,
                                     weak_factory_.GetWeakPtr(), bytes)
                    : base::OnceClosure();
}

void NativeProbeHost::SendReleaseArtifactCredit(const std::uint64_t bytes) {
  if (client_.is_bound()) {
    client_->ReleaseArtifactCredit(bytes);
  }
}

void NativeProbeHost::Configure(const std::uint64_t session_id,
                                const std::uint64_t category_mask,
                                const std::uint64_t expires_at_monotonic_ns,
                                const bool capture_canvas_images,
                                const bool capture_request_content) {
  // The queue this configuration replaces ends a span; the stream goes on in
  // the next one (protocol/capture-completeness-v1.md).
  Disable(NativeStreamEndReason::kReconfigured);
  if (!client_.is_bound() || session_id == 0 ||
      wasm_capture_epoch_ == std::numeric_limits<std::uint64_t>::max() || IsBrowserInternal()) {
    return;
  }
  reported_exclusions_ = {};
  extension_requests_excluded_ = 0;
  no_page_requests_excluded_ = 0;

  queue_region_ = base::UnsafeSharedMemoryRegion::Create(sizeof(NativeProbeQueue));
  if (!queue_region_.IsValid()) {
    return;
  }
  queue_mapping_ = queue_region_.Map();
  if (!queue_mapping_.IsValid()) {
    queue_region_ = base::UnsafeSharedMemoryRegion();
    return;
  }

  queue_ = std::construct_at(static_cast<NativeProbeQueue*>(queue_mapping_.memory()));
  // The span this queue carries starts where the last one ended: the browser
  // is the only one that can read that number exactly (NativeRetireSequences).
  queue_->SetStartHint(next_span_start_);
  reported_dropped_events_ = 0;
  anchor_ = {};
  unpublished_total_ = 0;
  popped_records_ = 0;
  excluded_records_ = 0;
  foreign_records_ = 0;
  mojo_received_ = 0;
  lowest_number_seen_ = 0;
  highest_number_seen_ = 0;
  first_sequence_seen_ = 0;
  next_sequence_seen_ = 0;
  closed_next_ = 0;
  closed_slots_left_ = 0;
  closing_ = false;
  base::UnsafeSharedMemoryRegion renderer_region = queue_region_.Duplicate();
  if (!renderer_region.IsValid()) {
    Disable();
    return;
  }
  wasm_epoch_lifetime_ = std::make_shared<const std::uint64_t>(wasm_capture_epoch_);
  const auto encoded = EncodeNativeWasmSampleBudgetPolicy(session_->wasm_sample_budget());
  client_->SetWasmSampleBudget(std::vector<std::uint8_t>(encoded.begin(), encoded.end()));
  // Before the configuration, so this renderer's first armed document already
  // has the scope (protocol/native-debugger-observation-v1.md).
  SendDebuggerWatchScope();
  client_->Configure(
      session_id, category_mask, expires_at_monotonic_ns, capture_canvas_images,
      std::move(renderer_region), wasm_capture_epoch_, session_->guest_adapter_json(),
      session_->js_dispatch_sites(),
      session_->js_invocation_sites()
          ? std::make_optional<mojo_base::BigBuffer>(base::span(*session_->js_invocation_sites()))
          : std::nullopt,
      session_->js_invocation_digests(), capture_request_content,
      session_->capture_browser_internal(), session_->complete_recording());
  // On the same channel and right behind Configure, so the main isolate has its
  // ring before any document the browser commits later runs script.
  if (session_->complete_recording() && !recording_rings_held_) {
    SendRecordingRings(/*main_rings=*/1, /*worker_rings=*/15);
  }
}

namespace {
// Rings one renderer may hold in all. A renderer that wants more has more
// threads than any page has, and says it lost them: its own count of threads
// that found no ring is written into a ring it holds, and the browser's own
// event names the limit.
constexpr std::uint32_t kRecordingRingLimitPerRenderer = 256;
constexpr std::uint32_t kRecordingRingRequestLimit = 15;
// The shortest time between two requests of one renderer for rings that reach
// the recorder. Each request is a round trip the browser's UI thread waits for,
// and a renderer that spawns threads in a loop would otherwise make a round
// trip for each batch. Requests that come sooner are joined and sent once the
// interval has passed.
constexpr std::int64_t kRecordingRequestIntervalNs = 50'000'000;
}  // namespace

void NativeProbeHost::NoteRecordingGap(const std::string_view reason, bool& emitted) {
  if (emitted) {
    return;
  }
  emitted = true;
  // The Artifact category is one a complete recording requires, so this gap
  // cannot be filtered away by the session's own mask.
  session_->EmitNamedGap(NativeProbeCategory::kArtifact, reason);
}

void NativeProbeHost::AnnounceRecordingProcess() {
  if (recording_announced_) {
    return;
  }
  recording_announced_ = true;
  // Before the first ask for rings, so that a renderer whose grant is lost on
  // the way is still a process the recorder lists. The operating system's id may
  // not exist yet: the browser's own name for the process is what the recorder
  // keys on.
  if (!NativeRecordingRelay::Get().AnnounceProcess(static_cast<std::uint64_t>(renderer_process_id_),
                                                   RendererOsPid())) {
    // The recorder's list does not hold this renderer, and the browser's count
    // of such renderers is in its status file. This says it in the timeline too.
    NoteRecordingGap("recording_rings_unavailable", recording_gap_emitted_);
  }
}

void NativeProbeHost::SendRecordingRings(const std::uint32_t main_rings,
                                         const std::uint32_t worker_rings) {
  if (!client_.is_bound() || !session_->complete_recording()) {
    return;
  }
  AnnounceRecordingProcess();
  auto grant = NativeRecordingRelay::Get().GrantRings(
      static_cast<std::uint64_t>(renderer_process_id_), main_rings, worker_rings);
  if (grant.rings.size() < grant.requested) {
    // The recording lists what the recorder knew it could not grant; this says
    // what the browser saw, which includes a recorder it could not reach.
    NoteRecordingGap("recording_rings_unavailable", recording_gap_emitted_);
  }
  if (grant.rings.empty()) {
    return;
  }
  recording_rings_held_ = true;
  recording_rings_total_ += static_cast<std::uint32_t>(grant.rings.size());
  client_->GrantRecordingRings(session_->session_id(), std::move(grant.rings));
}

void NativeProbeHost::RequestRecordingRings(const std::uint32_t count) {
  // The renderer's request is untrusted: it names a size, never a file.
  if (!recording_rings_held_ || count == 0) {
    return;
  }
  if (recording_rings_total_ >= kRecordingRingLimitPerRenderer) {
    // The renderer has every ring it may have and still asks: some of its
    // threads have no stream. They count themselves in a ring they hold; this is
    // the browser saying why they could not be served.
    NoteRecordingGap("recording_ring_limit_reached", recording_limit_gap_emitted_);
    return;
  }
  recording_request_pending_ = std::max(recording_request_pending_, count);
  const auto now = static_cast<std::int64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  const std::int64_t waited = now - last_recording_request_ns_;
  if (last_recording_request_ns_ == 0 || waited >= kRecordingRequestIntervalNs) {
    RunPendingRecordingRequest();
    return;
  }
  if (recording_request_scheduled_) {
    return;
  }
  if (!base::SequencedTaskRunner::HasCurrentDefault()) {
    // Nothing to wait on: ask now rather than lose the request.
    RunPendingRecordingRequest();
    return;
  }
  recording_request_scheduled_ = true;
  base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE,
      base::BindOnce(&NativeProbeHost::RunPendingRecordingRequest, weak_factory_.GetWeakPtr()),
      base::Nanoseconds(kRecordingRequestIntervalNs - waited));
}

void NativeProbeHost::RunPendingRecordingRequest() {
  recording_request_scheduled_ = false;
  const std::uint32_t count = std::exchange(recording_request_pending_, std::uint32_t{0});
  if (count == 0 || !recording_rings_held_ ||
      recording_rings_total_ >= kRecordingRingLimitPerRenderer) {
    if (count != 0 && recording_rings_total_ >= kRecordingRingLimitPerRenderer) {
      NoteRecordingGap("recording_ring_limit_reached", recording_limit_gap_emitted_);
    }
    return;
  }
  last_recording_request_ns_ =
      static_cast<std::int64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  SendRecordingRings(0, std::min({count, kRecordingRingRequestLimit,
                                  kRecordingRingLimitPerRenderer - recording_rings_total_}));
}

void NativeProbeHost::ReleaseRecordingRings() {
  // A renderer that was announced is released even when it was granted nothing:
  // the recorder keeps the reason of a process that ended without a ring for
  // good, and the process launched next under this name must not hide it.
  if (!recording_rings_held_ && !recording_announced_) {
    return;
  }
  recording_rings_held_ = false;
  recording_announced_ = false;
  // Chromium keeps a spare renderer ready for the next navigation. One that ends
  // before V8 exists in it has claimed no ring, which is how a renderer that ran
  // a page and could not use its rings looks too. Only the browser can tell them
  // apart. A process it no longer knows is not called unused.
  auto* const process = content::RenderProcessHost::FromID(renderer_process_id_);
  NativeRecordingRelay::Get().ReleaseRings(static_cast<std::uint64_t>(renderer_process_id_),
                                           process && process->IsUnused());
}

void NativeProbeHost::CloseStream() {
  if (!queue_ || closing_) {
    return;
  }
  // The last live reading of the page's words, before they can stop moving.
  ReadQueueClaims();
  // After this no producer claims a slot: a push is refused and counted, so
  // the slots the drain below must reach are exactly those claimed before it,
  // and a record pushed after it is a counted drop instead of a write into a
  // mapping nobody reads. The number it returns is the only exact end of the
  // stream's numbers.
  closed_next_ = queue_->Close();
  closing_ = true;
  // How many slots the page says it claimed. An honest producer is never more
  // than a queue's capacity ahead of the browser, so the drain looks at no more
  // than that however large the page's words say the backlog is, and counts
  // the rest as unpublished slots.
  const std::uint64_t claimed = queue_->ClaimedSlots();
  closed_slots_left_ = std::min<std::uint64_t>(claimed, kNativeProbeQueueCapacity);
  const std::uint64_t excess = claimed - closed_slots_left_;
  unpublished_total_ = excess > std::numeric_limits<std::uint64_t>::max() - unpublished_total_
                           ? std::numeric_limits<std::uint64_t>::max()
                           : unpublished_total_ + excess;
  closed_yields_left_ = kClosedDrainYieldBudget;
}

void NativeProbeHost::Disable(const NativeStreamEndReason reason) {
  // Records the renderer already queued, and drops it has not reported, are
  // this configuration's evidence: publish them before the mapping goes.
  disabling_ = true;
  // Records the previous span's closed queue refused a number: reported if the
  // renderer got as far as the queue this one replaces, and then let go.
  ReportClosedTakes(/*final=*/true);
  CloseStream();
  Drain();
  NameHeldCounts();
  disabling_ = false;
  // Answers evicted since this renderer's last worker record, while the
  // session that StopSession is ending can still record them.
  ReportUnsharedDecisions();
  // Last, so it counts everything this configuration's stream carried. A
  // browser-internal renderer's host cleared its queue in the drain above.
  EmitStreamEnd(*renderer_exited_ ? NativeStreamEndReason::kProcessExit : reason);
  // The queue this host just ended keeps its mapping when the stream goes on
  // in another span (the renderer takes its new queue some time after the
  // browser made it, and the records it takes numbers for in between are
  // counted only in this header).
  if (queue_ && reason == NativeStreamEndReason::kReconfigured && !*renderer_exited_ &&
      closed_next_ != 0 && queue_mapping_.IsValid()) {
    retired_mapping_ = std::move(queue_mapping_);
    retired_queue_ = queue_;
  }
  wasm_epoch_lifetime_.reset();
  if (wasm_capture_epoch_ != std::numeric_limits<std::uint64_t>::max())
    ++wasm_capture_epoch_;
  wasm_capture_count_ = 0;
  wasm_indirect_capture_count_ = 0;
  wasm_execution_capture_count_ = 0;
  wasm_window_started_ns_ = 0;
  wasm_modules_.clear();
  guest_capture_count_ = 0;
  guest_adapter_.reset();
  guest_host_malformed_gap_emitted_ = false;
  if (client_.is_bound()) {
    client_->Disable();
  }
  AnswerStreamEnd(/*write_counts=*/false);
  last_counts_requested_ = false;
  queue_ = nullptr;
  reported_dropped_events_ = 0;
  anchor_ = {};
  unpublished_total_ = 0;
  popped_records_ = 0;
  excluded_records_ = 0;
  foreign_records_ = 0;
  mojo_received_ = 0;
  lowest_number_seen_ = 0;
  highest_number_seen_ = 0;
  first_sequence_seen_ = 0;
  next_sequence_seen_ = 0;
  closed_next_ = 0;
  closed_slots_left_ = 0;
  closed_yields_left_ = 0;
  closing_ = false;
  queue_mapping_ = base::WritableSharedMemoryMapping();
  queue_region_ = base::UnsafeSharedMemoryRegion();
}

void NativeProbeHost::ResetWasmSampleBudgets() {
  // The renderer starts its window when this arrives. Records of its closing
  // window may still be on the way, which the doubled browser limit covers.
  wasm_window_started_ns_ =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  wasm_capture_count_ = 0;
  wasm_indirect_capture_count_ = 0;
  wasm_execution_capture_count_ = 0;
  if (client_.is_bound())
    client_->ResetWasmSampleBudgets();
}

void NativeProbeHost::UpdateJsInvocationSites(const base::span<const std::uint8_t> records) {
  if (client_.is_bound() && queue_)
    client_->UpdateJsInvocationSites(mojo_base::BigBuffer(records));
}

void NativeProbeHost::SendDebuggerWatchScope() {
  if (client_.is_bound())
    client_->SetDebuggerWatchScope(session_->debugger_watch_scope().Clone());
}

std::uint32_t NativeProbeHost::RendererOsPid() {
  // The session configures a host at launch, before its process has a pid.
  if (renderer_os_pid_ == 0) {
    auto* const process = content::RenderProcessHost::FromID(renderer_process_id_);
    if (process && process->GetProcess().IsValid()) {
      renderer_os_pid_ = static_cast<std::uint32_t>(process->GetProcess().Pid());
    }
  }
  return renderer_os_pid_;
}

std::uint32_t NativeProbeHost::StreamProcessId() {
  const std::uint32_t pid = RendererOsPid();
  return pid ? pid : anchor_.process_id;
}

bool NativeProbeHost::IsBrowserInternal() {
  if (!browser_internal_ && !session_->capture_browser_internal() &&
      IsNativeBrowserInternalProcess(renderer_process_id_)) {
    browser_internal_ = true;
    session_->NoteWebUiRendererExcluded();
  }
  return browser_internal_;
}

void NativeProbeHost::ReportExclusions() {
  for (std::size_t slot = 0; slot < reported_exclusions_.size(); ++slot) {
    const std::uint64_t count = queue_->ExclusionCount(slot);
    if (count > reported_exclusions_[slot]) {
      reported_exclusions_[slot] = count;
      session_->EmitExclusion(StreamProcessId(), NativeRendererExclusionClass(slot), count);
    }
  }
}

std::uint32_t NativeProbeHost::FrameTab(
    const std::unordered_map<std::uint64_t, std::uint32_t>& live,
    const std::uint64_t frame_id) const {
  if (frame_id == 0) {
    return 0;
  }
  if (const auto tab = live.find(frame_id); tab != live.end()) {
    return tab->second;
  }
  return NativeTabResolver::Get().FrameTab(renderer_process_id_, frame_id);
}

bool NativeProbeHost::IsWorkerRequestStart(const NativeProbeEvent& event) {
  // A memory-cache reuse starts its own row, so it links like a start.
  return event.header.category == NativeProbeCategory::kNetwork &&
         (event.header.type == NativeProbeType::kRequestInitiated ||
          event.header.type == NativeProbeType::kMemoryCacheReuse) &&
         IsNativeWorkerOwner(static_cast<NativeLoaderKind>(event.header.loader_kind));
}

bool NativeProbeHost::IsExcludedRequestRecord(const NativeProbeEvent& event) const {
  return event.header.category == NativeProbeCategory::kNetwork && event.header.request_id != 0 &&
         std::ranges::find(excluded_requests_, event.header.request_id) != excluded_requests_.end();
}

// protocol/native-network-v3.md: the record, its tab set the first time this
// session names it, then the link.
void NativeProbeHost::EmitWorkerRequest(NativeProbeEvent& event) {
  const auto kind = static_cast<NativeLoaderKind>(event.header.loader_kind);
  // A service worker's http(s) request starts reach the URL loader proxy,
  // whose browser half takes the same class 68 answer as this record. Every
  // other record is decided here alone: a memory-cache reuse or a local scheme
  // never reaches the proxy, and a WebSocket uses neither the proxy nor the
  // SendAsync path the renderer records.
  const NativeTabResolver::RendererRequest request{
      renderer_process_id_, static_cast<std::uint32_t>(event.header.request_id)};
  const auto scheme = static_cast<NativeSchemeClass>(event.header.scheme_class);
  const bool shared = event.header.type == NativeProbeType::kRequestInitiated &&
                      kind == NativeLoaderKind::kServiceWorker &&
                      (scheme == NativeSchemeClass::kHttp || scheme == NativeSchemeClass::kHttps);
  const NativeTabResolution resolution = NativeTabResolver::Get().Resolve(
      kind, event.header.frame_id, event.header.session_id, shared ? &request : nullptr);
  const bool extension = resolution.status == NativeTabResolution::Status::kExtension;
  if (extension && !(session_->capture_extension_traffic() && resolution.extension)) {
    excluded_requests_[excluded_next_++ % excluded_requests_.size()] = event.header.request_id;
    session_->EmitExclusion(StreamProcessId(), kNativeExtensionWorkerExclusion,
                            ++extension_requests_excluded_);
    CountExcluded(event);
    return;
  }
  if (resolution.status == NativeTabResolution::Status::kNoPage) {
    excluded_requests_[excluded_next_++ % excluded_requests_.size()] = event.header.request_id;
    session_->EmitExclusion(StreamProcessId(), kNativeServiceWorkerNoPageExclusion,
                            ++no_page_requests_excluded_);
    CountExcluded(event);
    return;
  }
  if (!extension && resolution.status != NativeTabResolution::Status::kLinked) {
    session_->Emit(event);
    return;
  }
  if (!extension && resolution.tabs.size() == 1) {
    event.header.tab_id = resolution.tabs[0];
  }
  session_->Emit(event);
  NativeProbeHeader identity;
  identity.session_id = event.header.session_id;
  identity.monotonic_time_ns = event.header.monotonic_time_ns;
  identity.process_id = static_cast<std::uint32_t>(base::GetCurrentProcId());
  identity.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  if (extension) {
    identity.sequence_number = session_->NextBrowserSequence();
    session_->Emit(MakeNativeRequestExtensionLink(
        event.header, identity, static_cast<NativeLoaderKind>(event.header.loader_kind),
        *resolution.extension));
    return;
  }
  EmitNativeTabLink(
      resolution, event.header, false, identity, [this] { return session_->NextBrowserSequence(); },
      [this](const NativeProbeEvent& record) { session_->Emit(record); });
}

// Shared class 68 answers the resolver evicted before their other half asked,
// whichever side inserted the newer answer.
void NativeProbeHost::ReportUnsharedDecisions() {
  // Taken only when the session can record the gaps, so a drain after it
  // ended leaves the count to be cleared when the next session starts.
  if (!session_->IsActive()) {
    return;
  }
  for (std::uint64_t evicted = NativeTabResolver::Get().TakeEvictedSharedDecisions(); evicted;
       --evicted) {
    session_->EmitNamedGap(NativeProbeCategory::kNetwork, kNativeSharedDecisionEvictedGap);
  }
}

void NativeProbeHost::Drain() {
  if (!queue_) {
    return;
  }
  ReportClosedTakes(/*final=*/false);
  // The renderer is counted once as excluded; what it queued leaves with it.
  if (browser_internal_ || IsBrowserInternal()) {
    NativeProbeEvent discarded;
    for (std::uint64_t popped = 0; popped < kDrainPopLimit && queue_->TryPop(discarded); ++popped) {
    }
    queue_->ClearNotificationPending();
    if (!disabling_) {
      Disable();
    }
    return;
  }

  const auto frame_tabs = CurrentFrameTabs(renderer_process_id_);
  std::uint64_t popped = 0;
  for (;;) {
    ReadQueueClaims();
    NativeProbeEvent event;
    while (popped < kDrainPopLimit && PopNext(event)) {
      ++popped;
      anchor_ = {.valid = true,
                 .category = event.header.category,
                 .sequence_number = event.header.sequence_number,
                 .monotonic_time_ns = event.header.monotonic_time_ns,
                 .process_id = event.header.process_id,
                 .thread_id = event.header.thread_id};
      if (IsWorkerRequestStart(event)) {
        EmitWorkerRequest(event);
        ReportUnsharedDecisions();
        continue;
      }
      if (IsExcludedRequestRecord(event)) {
        CountExcluded(event);
        continue;
      }
      if (const std::uint32_t tab = FrameTab(frame_tabs, event.header.frame_id)) {
        event.header.tab_id = tab;
      }
      session_->Emit(event);
      NoteServiceWorkerEnd(event);
    }

    ReportQueueDrops();

    queue_->ClearNotificationPending();
    // After the clear, so a later count either is read here or wakes again.
    ReportExclusions();
    // A closed stream has no later pass, and the page's words say nothing
    // about whether it is empty: its drain ended at its own budget.
    if (closing_) {
      return;
    }
    if (popped >= kDrainPopLimit) {
      // The page kept the queue full for as long as this call was allowed to
      // run: go on in a task of its own, after whatever else is waiting.
      if (!queue_->Empty()) {
        base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
            FROM_HERE, base::BindOnce(
                           [](const base::WeakPtr<NativeProbeHost>& host) {
                             if (host) {
                               host->Drain();
                             }
                           },
                           weak_factory_.GetWeakPtr()));
      }
      return;
    }
    if (queue_->Empty() || !queue_->MarkNotificationPending()) {
      return;
    }
  }
}

bool NativeProbeHost::PopNext(NativeProbeEvent& event) {
  while (PopFromQueue(event)) {
    NoteNumberReceived(event);
    if (IsOwnRecord(event)) {
      return true;
    }
    // Counted as popped and refused; it is not emitted, and its number is not
    // part of any range this stream reports.
    ++foreign_records_;
  }
  return false;
}

bool NativeProbeHost::IsOwnRecord(const NativeProbeEvent& event) {
  const std::uint32_t expected = StreamProcessId();
  return expected == 0 ? event.header.process_id != 0 : event.header.process_id == expected;
}

void NativeProbeHost::NoteNumberReceived(const NativeProbeEvent& event) {
  ++popped_records_;
  const std::uint64_t number = event.header.sequence_number;
  // A record that names another process says nothing about this stream's
  // numbers (PopNext counts it apart), and neither does one without a number.
  if (number == 0 || !IsOwnRecord(event)) {
    return;
  }
  lowest_number_seen_ = lowest_number_seen_ ? std::min(lowest_number_seen_, number) : number;
  highest_number_seen_ = std::max(highest_number_seen_, number);
}

void NativeProbeHost::NoteMojoNumbersReceived(const std::uint64_t capture_epoch,
                                              const std::uint64_t count) {
  if (queue_ && capture_epoch && capture_epoch == wasm_capture_epoch_) {
    mojo_received_ += count;
  }
}

void NativeProbeHost::CountExcluded(const NativeProbeEvent& event) {
  // A marker repeats the number of a record, which has its own count.
  if (event.header.type != NativeProbeType::kGap) {
    ++excluded_records_;
  }
}

bool NativeProbeHost::PopFromQueue(NativeProbeEvent& event) {
  if (!closing_) {
    return queue_->TryPop(event);
  }
  // A renderer that exited has no producer left that could still publish.
  for (;;) {
    // The browser's own count of slots left to look at, not the page's words:
    // whatever they say, the drain ends here.
    if (closed_slots_left_ == 0) {
      return false;
    }
    std::uint32_t waited = 0;
    const std::uint32_t patience =
        *renderer_exited_ ? 0 : std::min(kUnpublishedSlotYields, closed_yields_left_);
    for (;;) {
      switch (queue_->TryPopClosed(event)) {
        case NativeProbeQueue::ClosedPop::kPopped:
          --closed_slots_left_;
          return true;
        case NativeProbeQueue::ClosedPop::kDone:
          closed_slots_left_ = 0;
          return false;
        case NativeProbeQueue::ClosedPop::kUnpublished:
          if (waited < patience) {
            ++waited;
            --closed_yields_left_;
            base::PlatformThread::YieldCurrentThread();
            continue;
          }
          // Its producer claimed it and never published it. The records behind
          // it are published; the slot's own record is lost, and counted.
          queue_->SkipUnpublished();
          ++unpublished_total_;
          --closed_slots_left_;
          break;
      }
      break;
    }
  }
}

void NativeProbeHost::ReadQueueClaims() {
  const std::uint64_t first = queue_->FirstSequence();
  if (first != 0 && (first_sequence_seen_ == 0 || first < first_sequence_seen_)) {
    first_sequence_seen_ = first;
  }
  // A retired word keeps growing with the takes it refuses, so only a live
  // reading says how far numbering had got.
  if (!queue_->SequencesRetired()) {
    next_sequence_seen_ = std::max(next_sequence_seen_, queue_->NextSequence());
  }
}

void NativeProbeHost::ReportQueueDrops() {
  const std::uint64_t dropped = queue_->DroppedCount();
  const std::uint64_t lost =
      dropped > std::numeric_limits<std::uint64_t>::max() - unpublished_total_
          ? std::numeric_limits<std::uint64_t>::max()
          : dropped + unpublished_total_;
  if (lost <= reported_dropped_events_ || !session_->IsActive()) {
    return;
  }
  EmitQueueDropGap(lost - reported_dropped_events_);
  reported_dropped_events_ = lost;
}

NativeProbeEvent NativeProbeHost::GapReference() {
  NativeProbeEvent reference;
  if (anchor_.valid) {
    // The renderer's own stream: the gap repeats the last sequence number it
    // retained, so a trace through this process reads partial.
    reference.header.category = anchor_.category;
    reference.header.sequence_number = anchor_.sequence_number;
    reference.header.monotonic_time_ns = anchor_.monotonic_time_ns;
    reference.header.process_id = anchor_.process_id;
    reference.header.thread_id = anchor_.thread_id;
  } else {
    // Nothing of this stream was ever retained, so no sequence number is
    // there to repeat: the marker takes the browser's own next one instead of
    // a number a real record could hold.
    reference.header.category =
        AdmittedCategory(NativeProbeCategory::kUnknown, session_->category_mask());
    reference.header.sequence_number = session_->NextBrowserSequence();
    // A stream that ends at the session's deadline is named after it.
    reference.header.monotonic_time_ns = std::min(NowNs(), session_->expires_at_monotonic_ns() - 1);
    reference.header.process_id = static_cast<std::uint32_t>(base::GetCurrentProcId());
    reference.header.thread_id =
        static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  }
  reference.header.session_id = session_->session_id();
  return reference;
}

void NativeProbeHost::EmitQueueDropGap(const std::uint64_t weight) {
  session_->Emit(MakeNativeProbeGapEvent(GapReference(), weight));
}

void NativeProbeHost::NameHeldCounts() {
  if (!queue_ || browser_internal_ || !session_->IsActive()) {
    return;
  }
  const std::uint64_t held = queue_->Held();
  for (const NativeHeldLoss& loss : kNativeHeldLosses) {
    if ((held & NativeHeldBit(loss.held)) != 0) {
      NativeProbeEvent gap = RendererGap(GapReference(), loss.reason);
      gap.header.category = AdmittedCategory(loss.category, session_->category_mask());
      session_->Emit(gap);
    }
  }
}

// The producer's takes the closed queue refused have no number, so no span
// accounts for them: they are records that happened between this stream's
// previous span and its new one. They are reported only once the renderer has
// bound the new queue, which is when the stream went on and the interval
// closed; a stream that never went on has no such interval to report.
void NativeProbeHost::ReportClosedTakes(const bool final) {
  if (!retired_queue_) {
    return;
  }
  const bool continued = queue_ && queue_->FirstSequence() != 0;
  if (!continued && !final) {
    return;
  }
  if (continued && session_->IsActive()) {
    const std::uint64_t unnumbered = retired_queue_->ClosedTakes();
    if (unnumbered != 0) {
      EmitQueueDropGap(unnumbered);
    }
  }
  retired_queue_ = nullptr;
  retired_mapping_ = base::WritableSharedMemoryMapping();
}

// What a stream end record says (protocol/native-stream-end-v1.md): the
// renderer's shared words, each a claim, against what this host saw popped.
// RendererStreamEndCounts holds the arithmetic.
void NativeProbeHost::EmitStreamEnd(const NativeStreamEndReason reason) {
  if (!queue_ || browser_internal_) {
    return;
  }
  // The stream this record ends is named by the pid its records carry. A host
  // that never saw one cannot name its stream.
  const std::uint32_t stream_process_id = StreamProcessId();
  // After the closing drain, and after Close() retired the number word.
  NativeStreamObserved observed;
  observed.popped_records = popped_records_;
  observed.mojo_received = mojo_received_;
  observed.excluded_records = excluded_records_;
  observed.foreign_records = foreign_records_;
  observed.session_refused =
      session_->IsActive() ? session_->TakeRefusedEvents(stream_process_id) : 0;
  observed.lowest_number = lowest_number_seen_;
  observed.highest_number = highest_number_seen_;
  observed.first_sequence_seen = first_sequence_seen_;
  observed.next_sequence_seen = next_sequence_seen_;
  observed.closed_next = closed_next_;
  const NativeStreamEndCounts counts = RendererStreamEndCounts(*queue_, observed);
  if (!stream_process_id || counts.first_sequence == 0) {
    // The renderer never bound this queue, so it issued no number against it.
    return;
  }
  // The next span of this stream starts right after this one, whether or not
  // a session is there to be told.
  next_span_start_ = std::min(counts.last_sequence + 1, kNativeSequenceLimit);
  if (!session_->IsActive()) {
    return;
  }
  session_->Emit(MakeNativeCaptureStreamEndEvent(
      session_->session_id(), session_->NextBrowserSequence(), NowNs(),
      static_cast<std::uint32_t>(base::GetCurrentProcId()),
      static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw()), stream_process_id,
      reason, counts));
}

}  // namespace reb
