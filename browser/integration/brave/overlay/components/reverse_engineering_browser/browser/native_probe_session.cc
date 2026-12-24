// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/browser/native_probe_session.h"

#include <algorithm>
#include <memory>
#include <utility>

#include "base/command_line.h"
#include "base/files/file_util.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/process/process_handle.h"
#include "base/strings/string_number_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "base/task/thread_pool.h"
#include "base/threading/platform_thread.h"
#include "base/time/time.h"
#include "brave/components/reverse_engineering_browser/browser/native_artifact_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_capture_scope.h"
#include "brave/components/reverse_engineering_browser/browser/native_network_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_probe_host.h"
#include "brave/components/reverse_engineering_browser/browser/native_recording_relay.h"
#include "brave/components/reverse_engineering_browser/browser/native_tab_resolver.h"
#include "brave/components/reverse_engineering_browser/browser/native_websocket_capture.h"
#include "brave/components/reverse_engineering_browser/browser/native_websocket_relay.h"
#include "brave/components/reverse_engineering_browser/common/native_emit_admission.h"
#include "brave/components/reverse_engineering_browser/common/native_js_dispatch_sites.h"
#include "brave/components/reverse_engineering_browser/common/native_js_invocation_sites.h"
#include "brave/components/reverse_engineering_browser/common/native_network_scope.h"
#include "brave/components/reverse_engineering_browser/common/native_session_expiry.h"
#include "brave/components/reverse_engineering_browser/common/native_wasm_guest_adapter.h"
#include "content/public/browser/render_process_host.h"
#include "ipc/ipc_channel_proxy.h"
#include "mojo/public/cpp/bindings/pending_associated_remote.h"

namespace reb {

namespace {

bool ReadNativeWasmSampleBudget(const base::CommandLine& command_line,
                                const std::uint64_t category_mask,
                                NativeWasmSampleBudgetPolicy& policy) {
  policy = {};
  // Every record removes the pacing, so it takes no per-key count either.
  policy.every_record = command_line.HasSwitch("reb-wasm-every-record");
  // Paced by default: one hot function keeps at most this many full samples
  // per window, so the rest of the page still gets the window's budget.
  policy.samples_per_function = policy.every_record ? 0 : kNativeWasmDefaultSamplesPerFunction;
  const bool present = policy.every_record ||
                       command_line.HasSwitch("reb-wasm-samples-per-function") ||
                       command_line.HasSwitch("reb-wasm-samples-per-indirect-site") ||
                       command_line.HasSwitch("reb-wasm-function-allow") ||
                       command_line.HasSwitch("reb-wasm-function-deny") ||
                       command_line.HasSwitch("reb-wasm-module-allowlist");
  if (!present)
    return true;
  constexpr auto required = NativeProbeCategoryMask(NativeProbeCategory::kVm) |
                            NativeProbeCategoryMask(NativeProbeCategory::kArtifact);
  if ((category_mask & required) != required)
    return false;
  if (command_line.HasSwitch("reb-wasm-samples-per-function")) {
    unsigned value = 0;
    if (!base::StringToUint(command_line.GetSwitchValueASCII("reb-wasm-samples-per-function"),
                            &value) ||
        value < 1 || value > kNativeWasmDispatchSampleBudget)
      return false;
    policy.samples_per_function = value;
  }
  if (command_line.HasSwitch("reb-wasm-samples-per-indirect-site")) {
    unsigned value = 0;
    if (!base::StringToUint(command_line.GetSwitchValueASCII("reb-wasm-samples-per-indirect-site"),
                            &value) ||
        value < 1 || value > kNativeWasmIndirectSampleBudget)
      return false;
    policy.samples_per_indirect_site = value;
  }
  if (command_line.HasSwitch("reb-wasm-function-allow") &&
      !ParseNativeWasmFunctionList(command_line.GetSwitchValueASCII("reb-wasm-function-allow"),
                                   policy.function_allow, policy.function_allow_count))
    return false;
  if (command_line.HasSwitch("reb-wasm-function-deny") &&
      !ParseNativeWasmFunctionList(command_line.GetSwitchValueASCII("reb-wasm-function-deny"),
                                   policy.function_deny, policy.function_deny_count))
    return false;
  if (command_line.HasSwitch("reb-wasm-module-allowlist")) {
    const auto path = command_line.GetSwitchValuePath("reb-wasm-module-allowlist");
    std::string text;
    if (path.empty() || !base::ReadFileToStringWithMaxSize(path, &text, 1024) || text.empty() ||
        text.size() > 1024 || !ParseNativeWasmModuleAllowlist(text, policy))
      return false;
  }
  return IsValidNativeWasmSampleBudgetPolicy(policy);
}

// Until `awaits` is false or `timeout` is over. `awaits` runs at least once.
template <class Awaits>
void PollLastCounts(const base::TimeDelta timeout, const Awaits& awaits) {
  constexpr base::TimeDelta kPollInterval = base::Microseconds(250);
  const base::TimeTicks deadline = base::TimeTicks::Now() + timeout;
  while (awaits() && base::TimeTicks::Now() < deadline) {
    base::PlatformThread::Sleep(kPollInterval);
  }
}

}  // namespace

NativeProbeSession& NativeProbeSession::Get() {
  static base::NoDestructor<NativeProbeSession> session;
  return *session;
}

NativeProbeSession::NativeProbeSession() = default;

NativeProbeSession::~NativeProbeSession() = default;

void NativeProbeSession::RenderProcessWillLaunch(content::RenderProcessHost& process) {
  const int renderer_process_id = process.GetID().GetUnsafeValue();
  // A relaunched process has a new channel, so it gets a new host.
  launched_hosts_.erase(renderer_process_id);
  if (!NativeNetworkCaptureSink::Get().IsOwnedContext(process.GetBrowserContext())) {
    return;
  }
  // Native Console targets do not depend on admission.
  if (!base::CommandLine::ForCurrentProcess()->HasSwitch(kNativeCaptureBrowserInternalSwitch) &&
      IsNativeBrowserInternalProcess(renderer_process_id)) {
    NoteWebUiRendererExcluded();
    return;
  }
  IPC::ChannelProxy* const channel = process.GetChannel();
  if (!channel) {
    // No probe can reach this process, so no host exists for it and no ring will
    // ever be sent. In a complete recording that is a page process the recording
    // would not know of: tell the recorder, which lists it with no ring and says
    // so. The browser's own count and event say it too if the recorder cannot be
    // reached.
    if (complete_recording()) {
      if (!NativeRecordingRelay::Get().AnnounceProcess(
              static_cast<std::uint64_t>(renderer_process_id), 0)) {
        EmitNamedGap(NativeProbeCategory::kArtifact, "recording_rings_unavailable");
      }
      EmitNamedGap(NativeProbeCategory::kArtifact, "recording_process_without_probe");
    }
    return;
  }
  mojo::PendingAssociatedRemote<mojom::NativeProbeClient> client;
  channel->GetRemoteAssociatedInterface(client.InitWithNewEndpointAndPassReceiver());
  auto host = std::make_unique<NativeProbeHost>(*this, renderer_process_id);
  host->BindClient(std::move(client));
  launched_hosts_.emplace(renderer_process_id, std::move(host));
  if (!observed_processes_.IsObservingSource(&process)) {
    observed_processes_.AddObservation(&process);
  }
}

void NativeProbeSession::BindHost(const int renderer_process_id,
                                  mojo::PendingReceiver<mojom::NativeProbeHost> receiver) {
  // A process the session did not admit at launch has no host to bind.
  const auto host = launched_hosts_.find(renderer_process_id);
  if (host != launched_hosts_.end()) {
    host->second->BindReceiver(std::move(receiver));
  }
}

void NativeProbeSession::RenderProcessWillEnd(content::RenderProcessHost* const process) {
  const auto launched = launched_hosts_.find(process->GetID().GetUnsafeValue());
  if (launched == launched_hosts_.end()) {
    return;
  }
  const auto now = [] {
    return static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  };
  const std::uint64_t began = now();
  PollLastCounts(base::Nanoseconds(static_cast<std::int64_t>(ending_wait_.Allowed(began))),
                 [&host = *launched->second] { return host.AwaitsLastCounts(); });
  ending_wait_.Spend(now() - began);
}

void NativeProbeSession::RenderProcessExited(content::RenderProcessHost* const process,
                                             const content::ChildProcessTerminationInfo&) {
  FinishHost(process->GetID().GetUnsafeValue());
}

void NativeProbeSession::RenderProcessHostDestroyed(content::RenderProcessHost* const process) {
  FinishHost(process->GetID().GetUnsafeValue());
  observed_processes_.RemoveObservation(process);
}

void NativeProbeSession::FinishHost(const int renderer_process_id) {
  if (auto launched = launched_hosts_.extract(renderer_process_id)) {
    NativeProbeHost::FinishAfterExit(std::move(launched.mapped()));
  }
}

bool NativeProbeSession::StartSession(const std::uint64_t session_id,
                                      const std::uint64_t category_mask,
                                      const std::uint64_t expires_at_monotonic_ns,
                                      const bool capture_canvas_images,
                                      const NativeProbeEmitter downstream,
                                      const bool capture_request_content) noexcept {
  const std::uint64_t now =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  if (session_id == 0 || !IsValidNativeProbeCategoryMask(category_mask) ||
      expires_at_monotonic_ns <= now || !downstream || IsActive()) {
    return false;
  }

  guest_adapter_json_.clear();
  const auto* command_line = base::CommandLine::ForCurrentProcess();
  if (command_line->HasSwitch("reb-wasm-guest-adapter")) {
    const auto path = command_line->GetSwitchValuePath("reb-wasm-guest-adapter");
    if (path.empty() ||
        !base::ReadFileToStringWithMaxSize(path, &guest_adapter_json_, kNativeGuestAdapterLimit) ||
        !ParseNativeWasmGuestAdapter(guest_adapter_json_)) {
      guest_adapter_json_.clear();
      return false;
    }
    if (!guest_startup_adapter_json_.empty() &&
        guest_startup_adapter_json_ != guest_adapter_json_) {
      guest_adapter_json_.clear();
      return false;
    }
    guest_startup_adapter_json_ = guest_adapter_json_;
    constexpr auto required = NativeProbeCategoryMask(NativeProbeCategory::kVm) |
                              NativeProbeCategoryMask(NativeProbeCategory::kArtifact);
    if ((category_mask & required) != required) {
      guest_adapter_json_.clear();
      return false;
    }
  }
  js_dispatch_sites_.clear();
  if (command_line->HasSwitch("reb-js-dispatch-sites")) {
    // Armed bytecode cannot be retargeted, so the file is fixed for the
    // browser lifetime and a changed or invalid file refuses the session.
    const auto path = command_line->GetSwitchValuePath("reb-js-dispatch-sites");
    std::string json;
    if (path.empty() ||
        !base::ReadFileToStringWithMaxSize(path, &json, kNativeJsDispatchSitesFileLimit) ||
        (!js_dispatch_startup_sites_json_.empty() && js_dispatch_startup_sites_json_ != json) ||
        (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kVm)) == 0) {
      guest_adapter_json_.clear();
      return false;
    }
    js_dispatch_sites_ = ParseNativeJsDispatchSites(json);
    if (js_dispatch_sites_.empty()) {
      // The launcher looks for the shape list and for the realm list to learn
      // which shapes a build knows and whether it records workers
      // (scripts/live-session/preflight.sh); change both together.
      LOG(ERROR) << "Refused the JavaScript dispatch site file. Known shapes: "
                    "switch, indexed-call, indexed-read, compare-chain. Known realms: "
                    "document, dedicated-worker, shared-worker, service-worker, worklet, "
                    "audio-worklet";
      guest_adapter_json_.clear();
      return false;
    }
    js_dispatch_startup_sites_json_ = std::move(json);
  }
  js_invocation_sites_.reset();
  js_invocation_digests_ = false;
  std::optional<std::vector<NativeJsInvocationSite>> invocation_sites;
  if (command_line->HasSwitch("reb-js-invocation-sites")) {
    // Records name sites by slot and renderers keep their slots, so a file
    // that renumbers a slot this browser has sent, or is invalid, refuses the
    // session. Its armed flags and appended slots may change.
    const auto path = command_line->GetSwitchValuePath("reb-js-invocation-sites");
    std::string json;
    if (path.empty() || !base::ReadFileToString(path, &json) ||
        (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kVm)) == 0 ||
        !(invocation_sites = ParseNativeJsInvocationSiteList(json)) ||
        !KeepsJsInvocationSlots(*invocation_sites)) {
      guest_adapter_json_.clear();
      js_dispatch_sites_.clear();
      return false;
    }
    // Digests are a sensitive capture path; the launcher passes this switch
    // only with a visible sensitive-capture label.
    js_invocation_digests_ = command_line->HasSwitch("reb-js-invocation-digests");
  }
  NativeWasmSampleBudgetPolicy budget;
  if (!ReadNativeWasmSampleBudget(*command_line, category_mask, budget)) {
    guest_adapter_json_.clear();
    js_dispatch_sites_.clear();
    js_invocation_digests_ = false;
    return false;
  }
  if (invocation_sites) {
    AdoptJsInvocationSlots(*invocation_sites);
    js_invocation_sites_ = EncodeNativeJsInvocationSites(*invocation_sites);
  }
  wasm_sample_budget_ = budget;
  category_mask_.store(category_mask, std::memory_order_relaxed);
  expires_at_monotonic_ns_.store(expires_at_monotonic_ns, std::memory_order_relaxed);
  capture_canvas_images_.store(capture_canvas_images, std::memory_order_relaxed);
  // Raw request targets and bodies need both the Network category and an
  // artifact channel; without the latter the body records say so explicitly.
  capture_request_content_.store(
      capture_request_content &&
          (category_mask & NativeProbeCategoryMask(NativeProbeCategory::kNetwork)) != 0,
      std::memory_order_relaxed);
  capture_browser_internal_.store(command_line->HasSwitch(kNativeCaptureBrowserInternalSwitch),
                                  std::memory_order_relaxed);
  // A complete recording needs its recorder: a session whose launcher passed
  // no recorder socket records the ordinary way and says so by having none.
  complete_recording_.store(capture_request_content_.load() &&
                                command_line->HasSwitch(kNativeCompleteRecordingSwitch) &&
                                NativeRecordingRelay::Get().StartSession(session_id),
                            std::memory_order_relaxed);
  capture_extension_traffic_.store(command_line->HasSwitch(kNativeCaptureExtensionTrafficSwitch),
                                   std::memory_order_relaxed);
  webui_renderers_excluded_ = 0;
  browser_requests_excluded_.clear();
  refused_.Clear();
  NativeTabResolver::Get().ResetSharedDecisions();
  next_browser_sequence_.store(1, std::memory_order_relaxed);
  browser_end_written_.store(false, std::memory_order_release);
  browser_sent_.store(0, std::memory_order_relaxed);
  browser_dropped_.store(0, std::memory_order_relaxed);
  downstream_.store(downstream, std::memory_order_release);
  session_id_.store(session_id, std::memory_order_release);
  NativeNetworkCaptureSink::Get().SetEmitter(&NativeProbeSession::EmitBrowserEvent, session_id,
                                             category_mask, expires_at_monotonic_ns,
                                             capture_request_content_.load());
  // Response bodies, media and fonts included, follow the same content gate as
  // request content.
  const NativeResponseBodyPolicy response_bodies{.enabled = capture_request_content_.load()};
  NativeArtifactCaptureSink::Get().SetEmitter(&NativeProbeSession::EmitBrowserEvent, session_id,
                                              category_mask, expires_at_monotonic_ns,
                                              response_bodies);
  // After the artifact sink, whose channel the message logs use. That sink
  // flushes this capture before it stops.
  NativeWebSocketCapture::Get().Configure(&NativeProbeSession::EmitBrowserEvent, session_id,
                                          category_mask, expires_at_monotonic_ns,
                                          capture_request_content_.load());
  StartNativeWebSocketRelay();
  // SetEmitter restores the unrestricted policy. Publish this session's copy.
  NativeArtifactCaptureSink::Get().SetWasmSampleBudgetPolicy(wasm_sample_budget_);
  for (NativeProbeHost* const host : hosts_) {
    host->Configure(session_id, category_mask, expires_at_monotonic_ns, capture_canvas_images,
                    capture_request_content_.load());
  }
  // The deadline ends the session here too: the broker stops reading shortly
  // after it while this browser runs on, so every stream says it ended.
  if (const auto delay = NativeSessionExpiryDelayNs(now, expires_at_monotonic_ns);
      delay && base::SequencedTaskRunner::HasCurrentDefault()) {
    base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
        FROM_HERE,
        base::BindOnce([](const std::uint64_t id) { NativeProbeSession::Get().ExpireSession(id); },
                       session_id),
        base::Nanoseconds(static_cast<std::int64_t>(*delay)));
  }
  return true;
}

void NativeProbeSession::ExpireSession(const std::uint64_t session_id) noexcept {
  if (!IsActive() || this->session_id() != session_id) {
    return;
  }
  StopSession(NativeStreamEndReason::kSessionExpired);
}

bool NativeProbeSession::KeepsJsInvocationSlots(
    const std::vector<NativeJsInvocationSite>& sites) const noexcept {
  const std::size_t kept = std::min(sites.size(), js_invocation_slots_.size());
  for (std::size_t slot = 0; slot < kept; ++slot) {
    if (!IsSameNativeJsInvocationSite(sites[slot], js_invocation_slots_[slot]))
      return false;
  }
  return true;
}

void NativeProbeSession::AdoptJsInvocationSlots(
    const std::vector<NativeJsInvocationSite>& sites) noexcept {
  for (std::size_t slot = js_invocation_slots_.size(); slot < sites.size(); ++slot)
    js_invocation_slots_.push_back(sites[slot]);
}

void NativeProbeSession::UpdateJsInvocationSites(const std::string& json) noexcept {
  if (!IsActive() || !js_invocation_sites_)
    return;
  if (!js_invocation_parser_) {
    js_invocation_parser_ =
        base::ThreadPool::CreateSequencedTaskRunner({base::TaskPriority::USER_VISIBLE});
  }
  js_invocation_parser_->PostTaskAndReplyWithResult(
      FROM_HERE,
      base::BindOnce(
          [](const std::string& revision) { return ParseNativeJsInvocationSiteList(revision); },
          json),
      base::BindOnce(&NativeProbeSession::ApplyJsInvocationSites, base::Unretained(this),
                     session_id()));
}

void NativeProbeSession::ApplyJsInvocationSites(
    const std::uint64_t session_id,
    const std::optional<std::vector<NativeJsInvocationSite>> sites) noexcept {
  // NoDestructor: the session outlives every reply.
  if (!IsActive() || !js_invocation_sites_ || session_id != this->session_id())
    return;
  if (!sites || !KeepsJsInvocationSlots(*sites)) {
    EmitNamedGap(NativeProbeCategory::kVm, "native_js_invocation_sites_revision_refused");
    return;
  }
  AdoptJsInvocationSlots(*sites);
  js_invocation_sites_ = EncodeNativeJsInvocationSites(*sites);
  for (NativeProbeHost* const host : hosts_)
    host->UpdateJsInvocationSites(*js_invocation_sites_);
}

void NativeProbeSession::ResetWasmSampleBudgets() noexcept {
  if (!IsActive())
    return;
  for (NativeProbeHost* const host : hosts_)
    host->ResetWasmSampleBudgets();
}

void NativeProbeSession::CollectLastCounts(const base::TimeDelta timeout) noexcept {
  PollLastCounts(timeout, [this] {
    bool waiting = false;
    for (NativeProbeHost* const host : hosts_) {
      waiting |= host->AwaitsLastCounts();
    }
    return waiting;
  });
}

void NativeProbeSession::StopSession(const NativeStreamEndReason reason,
                                     const bool write_browser_end) noexcept {
  guest_adapter_json_.clear();
  js_dispatch_sites_.clear();
  js_invocation_sites_.reset();
  js_invocation_digests_ = false;
  wasm_sample_budget_ = {};
  // Hosts drain records their renderers already queued, and the artifact sink
  // turns unresolved work into gaps, while the session can still record them.
  for (NativeProbeHost* const host : hosts_) {
    host->Disable(reason);
    // The recorder releases what a closed connection leaves, but only the browser
    // knows which of these renderers never got a page.
    host->ReleaseRecordingRings();
  }
  StopNativeWebSocketRelay();
  NativeArtifactCaptureSink::Get().SetEmitter(nullptr, 0, 0, 0);
  NativeWebSocketCapture::Get().Configure(nullptr, 0, 0, 0, false);
  NativeNetworkCaptureSink::Get().SetEmitter(nullptr, 0, 0, 0);
  // Last: the browser's own stream ends after every record this session wrote,
  // including the page processes' end records, which the hosts wrote above.
  if (write_browser_end && IsActive()) {
    Emit(MakeBrowserStreamEnd(session_id(), reason));
  }
  session_id_.store(0, std::memory_order_release);
  category_mask_.store(0, std::memory_order_release);
  expires_at_monotonic_ns_.store(0, std::memory_order_release);
  capture_canvas_images_.store(false, std::memory_order_release);
  capture_request_content_.store(false, std::memory_order_release);
  capture_browser_internal_.store(false, std::memory_order_release);
  complete_recording_.store(false, std::memory_order_release);
  NativeRecordingRelay::Get().StopSession();
  capture_extension_traffic_.store(false, std::memory_order_release);
  downstream_.store(nullptr, std::memory_order_release);
}

bool NativeProbeSession::IsActive() const noexcept {
  return downstream_.load(std::memory_order_acquire) != nullptr && session_id() != 0;
}

std::uint64_t NativeProbeSession::session_id() const noexcept {
  return session_id_.load(std::memory_order_acquire);
}

std::uint64_t NativeProbeSession::category_mask() const noexcept {
  return category_mask_.load(std::memory_order_acquire);
}

std::uint64_t NativeProbeSession::expires_at_monotonic_ns() const noexcept {
  return expires_at_monotonic_ns_.load(std::memory_order_acquire);
}

bool NativeProbeSession::IsExpiredAt(const std::uint64_t record_time_ns,
                                     const std::uint64_t now_ns) const noexcept {
  const std::uint64_t expires = expires_at_monotonic_ns_.load(std::memory_order_acquire);
  // Whatever time a record claims, nothing is admitted once the grace for a
  // backlog has run out.
  if (now_ns >= expires && now_ns - expires >= kNativeExpiryBacklogGraceNs) {
    return true;
  }
  // A record without a time, or one that claims the future, is judged now.
  const std::uint64_t judged = record_time_ns == 0 ? now_ns : std::min(record_time_ns, now_ns);
  return judged >= expires;
}

bool NativeProbeSession::capture_canvas_images() const noexcept {
  return capture_canvas_images_.load(std::memory_order_acquire);
}

bool NativeProbeSession::capture_request_content() const noexcept {
  return capture_request_content_.load(std::memory_order_acquire);
}

bool NativeProbeSession::capture_browser_internal() const noexcept {
  return capture_browser_internal_.load(std::memory_order_acquire);
}

bool NativeProbeSession::complete_recording() const noexcept {
  return complete_recording_.load(std::memory_order_acquire);
}

bool NativeProbeSession::capture_extension_traffic() const noexcept {
  return capture_extension_traffic_.load(std::memory_order_acquire);
}

void NativeProbeSession::NoteWebUiRendererExcluded() noexcept {
  if (!IsActive()) {
    return;
  }
  EmitExclusion(0, kNativeWebUiRendererExclusion, ++webui_renderers_excluded_);
}

void NativeProbeSession::NoteBrowserRequestExcluded(const std::uint8_t exclusion_class) noexcept {
  if (!IsActive()) {
    return;
  }
  EmitExclusion(0, exclusion_class, ++browser_requests_excluded_[exclusion_class]);
}

void NativeProbeSession::EmitExclusion(const std::uint32_t excluded_process_id,
                                       const std::uint8_t exclusion_class,
                                       const std::uint64_t count) noexcept {
  if (!IsActive() || count == 0) {
    return;
  }
  Emit(MakeNativeCaptureExclusionEvent(
      session_id(), NextBrowserSequence(),
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds()),
      static_cast<std::uint32_t>(base::GetCurrentProcId()),
      static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw()), excluded_process_id,
      exclusion_class, count));
}

void NativeProbeSession::EmitNamedGap(const NativeProbeCategory category,
                                      const std::string_view reason) noexcept {
  if (!IsActive()) {
    return;
  }
  NativeProbeEvent gap;
  gap.header.category = category;
  gap.header.type = NativeProbeType::kGap;
  gap.header.session_id = session_id();
  gap.header.sequence_number = NextBrowserSequence();
  gap.header.monotonic_time_ns =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  gap.header.process_id = static_cast<std::uint32_t>(base::GetCurrentProcId());
  gap.header.thread_id = static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw());
  const std::size_t size = std::min(reason.size(), gap.inline_payload.size());
  for (std::size_t index = 0; index < size; ++index) {
    gap.inline_payload[index] = static_cast<std::byte>(static_cast<unsigned char>(reason[index]));
  }
  gap.header.payload_size = static_cast<std::uint32_t>(size);
  Emit(gap);
}

std::uint64_t NativeProbeSession::NextBrowserSequence() noexcept {
  return next_browser_sequence_.fetch_add(1, std::memory_order_relaxed);
}

void NativeProbeSession::Emit(const NativeProbeEvent& event) const noexcept {
  const NativeProbeEmitter downstream = downstream_.load(std::memory_order_acquire);
  if (!downstream) {
    return;
  }
  const std::uint64_t now =
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds());
  switch (AdmitNativeEvent(event,
                           event.header.session_id == session_id_.load(std::memory_order_acquire),
                           category_mask_.load(std::memory_order_relaxed),
                           IsExpiredAt(event.header.monotonic_time_ns, now))) {
    case NativeEmitAdmission::kForward:
      if (event.header.process_id == static_cast<std::uint32_t>(base::GetCurrentProcId())) {
        NoteBrowserRecordSent();
      }
      downstream(event);
      return;
    case NativeEmitAdmission::kRefused:
      refused_.Add(event.header.process_id);
      return;
    case NativeEmitAdmission::kOtherSession:
      return;
  }
}

std::uint64_t NativeProbeSession::TakeRefusedEvents(const std::uint32_t process_id) noexcept {
  return refused_.Take(process_id);
}

void NativeProbeSession::NoteBrowserRecordSent() const noexcept {
  static_cast<void>(browser_sent_.fetch_add(1, std::memory_order_relaxed));
}

void NativeProbeSession::NoteBrowserRecordDropped() noexcept {
  static_cast<void>(browser_dropped_.fetch_add(1, std::memory_order_relaxed));
}

NativeProbeEvent NativeProbeSession::MakeBrowserStreamEnd(
    const std::uint64_t session_id,
    const NativeStreamEndReason reason) noexcept {
  const auto process_id = static_cast<std::uint32_t>(base::GetCurrentProcId());
  // A stream ends once; this record's number is the one after the last the
  // stream issued.
  browser_end_written_.store(true, std::memory_order_release);
  const std::uint64_t sequence = NextBrowserSequence();
  const NativeStreamEndCounts counts = BrowserStreamEndCounts(
      1, sequence, browser_sent_.load(std::memory_order_relaxed),
      browser_dropped_.load(std::memory_order_relaxed), refused_.Peek(process_id));
  return MakeNativeCaptureStreamEndEvent(
      session_id, sequence,
      static_cast<std::uint64_t>(base::TimeTicks::Now().since_origin().InNanoseconds()), process_id,
      static_cast<std::uint32_t>(base::PlatformThread::CurrentId().raw()), process_id, reason,
      counts);
}

void NativeProbeSession::SetDebuggerWatchScope(mojom::NativeWatchScopePtr scope) {
  debugger_watch_scope_ = std::move(scope);
  for (NativeProbeHost* const host : hosts_)
    host->SendDebuggerWatchScope();
}

void NativeProbeSession::AddHost(NativeProbeHost& host) {
  hosts_.push_back(&host);
}

void NativeProbeSession::RemoveHost(NativeProbeHost& host) {
  std::erase(hosts_, &host);
}

void NativeProbeSession::EmitBrowserEvent(const NativeProbeEvent& event) noexcept {
  Get().Emit(event);
}

}  // namespace reb
