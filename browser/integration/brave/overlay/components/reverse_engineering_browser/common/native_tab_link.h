// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_TAB_LINK_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_TAB_LINK_H_

#include <algorithm>
#include <array>
#include <bit>
#include <cstddef>
#include <cstdint>
#include <optional>
#include <span>
#include <string_view>

#if __has_include("brave/components/reverse_engineering_browser/common/native_probe_event.h")
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"
#else
#include "native_probe_event.h"
#endif

namespace reb {

// Producer half of protocol/native-network-v3.md "Request owners and tabs";
// include/reb/tab_link.hpp is the consumer half.
enum class NativeLoaderKind : std::uint8_t {
  kNotRecorded = 0,
  kNavigation = 1,
  kDownload = 2,
  kDocumentSubresource = 3,
  kWorkerMainResource = 4,
  kWorkerSubresource = 5,
  kServiceWorkerScript = 6,
  kServiceWorkerSubresource = 7,
  kPrefetch = 8,
  kDevTools = 9,
  kEarlyHints = 10,
  // No factory of the proxy: the network service sends it on its own before
  // the request its record's parent names.
  kCorsPreflight = 11,
  // protocol/native-websocket-v1.md
  kWebSocket = 12,
  kDocument = 16,
  kDedicatedWorker = 17,
  kSharedWorker = 18,
  kServiceWorker = 19,
  kOtherContext = 20,
  kScriptContext = 21,
  kWorklet = 22,
};

enum class NativeTabLinkKind : std::uint8_t {
  kDedicatedWorker = 1,
  kSharedWorkerClients = 2,
  kServiceWorkerClients = 3,
  kServiceWorkerLastClients = 4,
  kServiceWorkerRegistrant = 5,
};

inline constexpr std::uint8_t kNativeExtensionWorkerExclusion = 65;
inline constexpr std::uint8_t kNativeDevToolsLoadExclusion = 66;
inline constexpr std::uint8_t kNativeServiceWorkerNoPageExclusion = 68;
inline constexpr std::uint8_t kNativeBrowserPrefetchExclusion = 69;
// A class 68 answer evicted before its other half asked; that half then
// decided alone (protocol/native-network-v3.md).
inline constexpr char kNativeSharedDecisionEvictedGap[] = "service_worker_page_decision_unshared";
inline constexpr std::uint16_t kNativeTabSetPayloadVersion = 1;
inline constexpr std::uint32_t kNativeTabSetPayloadSize = 128;
inline constexpr std::size_t kNativeTabSetPartTabs = 26;
inline constexpr std::uint8_t kNativeTabSetLastClients = 1;
inline constexpr std::uint16_t kNativeRequestTabLinkPayloadVersion = 1;
inline constexpr std::uint32_t kNativeRequestTabLinkPayloadSize = 24;
inline constexpr std::uint16_t kNativeRequestExtensionLinkPayloadVersion = 1;
inline constexpr std::uint32_t kNativeRequestExtensionLinkPayloadSize = 40;

// A Chromium extension id: 32 letters a to p.
using NativeExtensionId = std::array<char, 32>;

[[nodiscard]] constexpr bool ParseNativeExtensionId(const std::string_view host,
                                                    NativeExtensionId& id) noexcept {
  if (host.size() != id.size()) {
    return false;
  }
  for (std::size_t index = 0; index < id.size(); ++index) {
    if (host[index] < 'a' || host[index] > 'p') {
      return false;
    }
    id[index] = host[index];
  }
  return true;
}

// Who answers for the file paths in a request body the browser would read. A
// renderer names those paths, so the browser never reads one on its word alone.
enum class NativeBodyFileAccess : std::uint8_t {
  // Nothing vouches for the paths: the parts are not read.
  kRefused,
  // CanReadRequestBody already checked them when the navigation began.
  kNavigationValidated,
  // Checked path by path with CanReadFile for `body_file_process_id`.
  kRendererChecked,
};

// A frameless browser record's link: a service-worker version's clients or an
// extension, and whose access a file body is read under.
struct NativeBrowserRequestOwner final {
  std::int64_t service_worker_version = -1;
  // A service-worker job or worker start that named no caller frame: with no
  // tab for its version, no page caused the request (class 68).
  bool service_worker_without_caller = false;
  std::optional<NativeExtensionId> extension{};
  // The extension of a worker's renderer-issued request, whose own link its
  // renderer record carries. A CORS preflight sent for it has no such record.
  std::optional<NativeExtensionId> renderer_extension{};
  // A CORS preflight's: the request_started of the request it was sent for.
  std::uint64_t asking_start = 0;
  NativeBodyFileAccess body_files = NativeBodyFileAccess::kRefused;
  int body_file_process_id = 0;
};

// Frame ids and worker context ids share this fold of a 128-bit token.
[[nodiscard]] constexpr std::uint64_t NativeContextFold(const std::uint64_t high,
                                                        const std::uint64_t low) noexcept {
  return std::rotl(high, 17) ^ low;
}

// URLLoaderFactoryType ordinal (common/native_request_namespace.h) + 1.
[[nodiscard]] constexpr NativeLoaderKind NativeBrowserLoaderKind(const int factory_type) noexcept {
  return factory_type >= 0 && factory_type <= 9 ? static_cast<NativeLoaderKind>(factory_type + 1)
                                                : NativeLoaderKind::kNotRecorded;
}

[[nodiscard]] constexpr bool IsNativeWorkerOwner(const NativeLoaderKind kind) noexcept {
  return kind == NativeLoaderKind::kDedicatedWorker || kind == NativeLoaderKind::kSharedWorker ||
         kind == NativeLoaderKind::kServiceWorker;
}

namespace native_tab_link_detail {
inline void Put(NativeProbeEvent& event,
                const std::size_t offset,
                const std::uint64_t value,
                const std::size_t size) noexcept {
  for (std::size_t index = 0; index < size; ++index)
    event.inline_payload[offset + index] = static_cast<std::byte>((value >> (8U * index)) & 0xffU);
}

// A renderer record by process and request id, a browser record by request id and context.
[[nodiscard]] inline NativeProbeEvent LinkTo(const NativeProbeHeader& linked,
                                             const bool browser_record,
                                             const NativeProbeHeader& identity,
                                             const NativeProbeType type,
                                             const std::uint32_t payload_size) noexcept {
  NativeProbeEvent event;
  event.header.category = NativeProbeCategory::kNetwork;
  event.header.type = type;
  event.header.session_id = identity.session_id;
  event.header.sequence_number = identity.sequence_number;
  event.header.monotonic_time_ns = linked.monotonic_time_ns;
  event.header.process_id = identity.process_id;
  event.header.thread_id = identity.thread_id;
  event.header.frame_id = linked.frame_id;
  event.header.parent_event_id = linked.sequence_number;
  if (browser_record) {
    event.header.request_id = linked.request_id;
    event.header.browser_context_id_high = linked.browser_context_id_high;
    event.header.browser_context_id_low = linked.browser_context_id_low;
  } else {
    event.header.initiator_process_id = linked.process_id;
    event.header.initiator_request_id = static_cast<std::uint32_t>(linked.request_id);
  }
  event.header.payload_size = payload_size;
  return event;
}
}  // namespace native_tab_link_detail

[[nodiscard]] constexpr std::size_t NativeTabSetParts(const std::size_t tab_count) noexcept {
  return (tab_count + kNativeTabSetPartTabs - 1) / kNativeTabSetPartTabs;
}

// One part of a complete, ascending, distinct tab list. The caller assigns the
// browser sequence and passes the previous part's sequence for parts after 0.
[[nodiscard]] inline NativeProbeEvent MakeNativeTabSetPart(
    const NativeProbeHeader& identity,
    const NativeLoaderKind owner_kind,
    const std::uint64_t owner_fold,
    const bool last_clients,
    const std::uint64_t set_id,
    const std::span<const std::uint32_t> tabs,
    const std::size_t part_index,
    const std::uint64_t previous_sequence) noexcept {
  using native_tab_link_detail::Put;
  NativeProbeEvent event;
  event.header.category = NativeProbeCategory::kNetwork;
  event.header.type = NativeProbeType::kTabSet;
  event.header.session_id = identity.session_id;
  event.header.sequence_number = identity.sequence_number;
  event.header.monotonic_time_ns = identity.monotonic_time_ns;
  event.header.process_id = identity.process_id;
  event.header.thread_id = identity.thread_id;
  event.header.frame_id = owner_fold;
  event.header.parent_event_id = part_index == 0 ? 0 : previous_sequence;
  event.header.payload_size = kNativeTabSetPayloadSize;
  const std::size_t first = part_index * kNativeTabSetPartTabs;
  const std::size_t count =
      std::min(kNativeTabSetPartTabs, tabs.size() - std::min(first, tabs.size()));
  Put(event, 0, kNativeTabSetPayloadVersion, 2);
  Put(event, 2, kNativeTabSetPayloadSize, 2);
  Put(event, 4, static_cast<std::uint8_t>(owner_kind), 1);
  Put(event, 5, last_clients ? kNativeTabSetLastClients : 0, 1);
  Put(event, 6, part_index, 2);
  Put(event, 8, set_id, 8);
  Put(event, 16, tabs.size(), 4);
  Put(event, 20, count, 2);
  for (std::size_t index = 0; index < count; ++index)
    Put(event, 24 + 4 * index, tabs[first + index], 4);
  event.header.tab_id = count != 0 ? tabs[first] : 0;
  return event;
}

// Names one request record; see protocol/native-network-v3.md.
[[nodiscard]] inline NativeProbeEvent MakeNativeRequestTabLink(
    const NativeProbeHeader& linked,
    const NativeProbeHeader& identity,
    const NativeTabLinkKind kind,
    const std::uint64_t set_id,
    const std::span<const std::uint32_t> tabs,
    const bool browser_record = false) noexcept {
  using native_tab_link_detail::Put;
  NativeProbeEvent event = native_tab_link_detail::LinkTo(linked, browser_record, identity,
                                                          NativeProbeType::kRequestTabLink,
                                                          kNativeRequestTabLinkPayloadSize);
  event.header.tab_id = tabs.size() == 1 ? tabs[0] : 0;
  Put(event, 0, kNativeRequestTabLinkPayloadVersion, 2);
  Put(event, 2, kNativeRequestTabLinkPayloadSize, 2);
  Put(event, 4, static_cast<std::uint8_t>(kind), 1);
  Put(event, 8, set_id, 8);
  Put(event, 16, tabs.size(), 4);
  return event;
}

// `loader_kind` is the linked record's: 4, 6 or 11 for a browser record, else 17 to 19.
[[nodiscard]] inline NativeProbeEvent MakeNativeRequestExtensionLink(
    const NativeProbeHeader& linked,
    const NativeProbeHeader& identity,
    const NativeLoaderKind loader_kind,
    const NativeExtensionId& extension,
    const bool browser_record = false) noexcept {
  using native_tab_link_detail::Put;
  NativeProbeEvent event = native_tab_link_detail::LinkTo(linked, browser_record, identity,
                                                          NativeProbeType::kRequestExtensionLink,
                                                          kNativeRequestExtensionLinkPayloadSize);
  Put(event, 0, kNativeRequestExtensionLinkPayloadVersion, 2);
  Put(event, 2, kNativeRequestExtensionLinkPayloadSize, 2);
  Put(event, 4, static_cast<std::uint8_t>(loader_kind), 1);
  for (std::size_t index = 0; index < extension.size(); ++index)
    Put(event, 8 + index, static_cast<std::uint8_t>(extension[index]), 1);
  return event;
}

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_TAB_LINK_H_
