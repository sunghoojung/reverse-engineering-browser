// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_NETWORK_CAPTURE_SINK_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_NETWORK_CAPTURE_SINK_H_

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <deque>
#include <functional>
#include <map>
#include <optional>
#include <string>
#include <string_view>
#include <unordered_map>
#include <utility>
#include <vector>

#include "base/files/file_path.h"
#include "base/functional/callback.h"
#include "base/functional/callback_helpers.h"
#include "base/memory/scoped_refptr.h"
#include "base/no_destructor.h"
#include "base/synchronization/lock.h"
#include "mojo/public/cpp/system/data_pipe.h"
#include "net/cookies/canonical_cookie.h"
#include "net/cookies/cookie_access_result.h"
#include "url/gurl.h"
#include "url/origin.h"

#include "brave/components/reverse_engineering_browser/common/native_artifact_header.h"
#include "brave/components/reverse_engineering_browser/common/native_navigation_initiator_hook.h"
#include "brave/components/reverse_engineering_browser/common/native_network_cookies.h"
#include "brave/components/reverse_engineering_browser/common/native_network_headers.h"
#include "brave/components/reverse_engineering_browser/common/native_network_headers_hook.h"
#include "brave/components/reverse_engineering_browser/common/native_network_request.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"
#include "brave/components/reverse_engineering_browser/common/native_tab_link.h"

class GURL;

namespace content {
class BrowserContext;
}

namespace net {
class HttpResponseHeaders;
struct RedirectInfo;
}  // namespace net

namespace network {
class ResourceRequestBody;
struct ResourceRequest;
struct URLLoaderCompletionStatus;
namespace mojom {
class URLResponseHead;
}
}  // namespace network

namespace reb {

struct NativeRequestBodyReadOutcome;

// A page's request its service worker answered: its renderer record.
struct NativeAnsweredRequest final {
  std::uint32_t process_id = 0;
  std::uint32_t request_id = 0;
  std::uint32_t tab_id = 0;
  std::uint64_t frame_id = 0;
};
// The answer (mojom::NativeServiceWorkerAnswer).
struct NativeNetworkAnswer final {
  GURL url;
  std::int32_t resource_type = 0;
  std::string mime_type;
  std::string raw_headers;
  bool has_body = false;
  mojo::ScopedDataPipeConsumerHandle body;
};

// Browser-process observation boundary for Brave's existing URL loader factory
// and client proxies. Registering an emitter explicitly enables capture for one
// authorized session. While no session is armed a proxied request tests
// IsArmed, one atomic load with no call, and each later lifecycle event tests
// only the request's own lifecycle.
class NativeNetworkCaptureSink final {
 public:
  static NativeNetworkCaptureSink& Get();

  NativeNetworkCaptureSink(const NativeNetworkCaptureSink&) = delete;
  NativeNetworkCaptureSink& operator=(const NativeNetworkCaptureSink&) = delete;

  // Whether a session armed the sink, before Get(): IsEnabled adds the
  // category and expiry checks.
  [[nodiscard]] static bool IsArmed() noexcept {
    return emitter_.load(std::memory_order_acquire) != nullptr;
  }
  [[nodiscard]] bool IsEnabled() const noexcept;
  // UI sequence only. Set once from the explicit disposable user-data directory,
  // before activation; never admit OTR/system/other profile contexts.
  void SetOwnedProfilePath(base::FilePath path);
  // False at once in a browser that set no owned profile path.
  [[nodiscard]] bool IsOwnedContext(content::BrowserContext* context) const;
  [[nodiscard]] std::uint64_t generation() const noexcept;
  // capture_content admits raw request targets, body bytes and header blocks
  // for this configuration (--reb-capture-request-content). Metadata-only
  // sessions keep host-only targets and record body length, type and digest
  // without bytes, and no headers.
  void SetEmitter(NativeProbeEmitter emitter,
                  std::uint64_t session_id,
                  std::uint64_t category_mask,
                  std::uint64_t expires_at_monotonic_ns,
                  bool capture_content = false) noexcept;

  // Returns the start record, whose sequence number is 0 when none was written.
  NativeProbeHeader RecordRequestStarted(
      std::uint64_t request_id,
      std::int32_t initiator_request_id,
      std::uint32_t initiator_process_id,
      std::uint32_t tab_id,
      std::uint64_t frame_id,
      std::uint64_t browser_context_id_high,
      std::uint64_t browser_context_id_low,
      const network::ResourceRequest& request,
      NativeLoaderKind loader_kind = NativeLoaderKind::kNotRecorded,
      const NativeBrowserRequestOwner& owner = {}) noexcept;
  // Content sessions only, after RecordRequestStarted: a request without a
  // DevTools ID gets `reb-<request_id>`, so the network service reports the
  // headers it sends (protocol/native-network-v3.md). No request byte changes.
  // The receiver's verdict on a queued header block or cookie list. Only an
  // accepted one can be shared by later requests. A refused block, or a copy of
  // one already accepted, is not shared.
  void HeaderBlockSettled(std::uint64_t artifact_id, bool accepted) noexcept;
  // Records every deferred body while the session can still record them.
  void FlushDeferredBodies() noexcept;
  void AssignNetworkHeadersId(std::uint64_t request_id, network::ResourceRequest& request) noexcept;
  // Content sessions only, right after AssignNetworkHeadersId: reads a body
  // with file, blob or stream parts, whose request_body record then follows
  // when the read ends (protocol/native-network-v3.md). Only a stream part's
  // getter changes, to one that forwards every byte unchanged. In-memory
  // bodies are read as soon as the request starts.
  void TeeRequestBody(std::uint64_t request_id, network::ResourceRequest& request) noexcept;
  // UI sequence, before the request is sent: true while capture still reads
  // or hashes its body apart from the request (in memory, a file or a blob),
  // and `resume` then runs on this sequence once that ends. The request waits
  // to send the body, so capture never holds one longer than its request
  // does, and a page that uploads faster than the receiver stores is slowed
  // to it, as a stream upload is. A stream part is read as it is sent, so it
  // never waits here.
  [[nodiscard]] bool WaitForBodyRead(std::uint64_t request_id, base::OnceClosure resume) noexcept;
  void RecordRequestRedirected(std::uint64_t request_id,
                               std::int32_t initiator_request_id,
                               std::uint32_t initiator_process_id,
                               std::uint32_t tab_id,
                               std::uint64_t frame_id,
                               std::uint64_t browser_context_id_high,
                               std::uint64_t browser_context_id_low,
                               const net::RedirectInfo& redirect_info,
                               const network::mojom::URLResponseHead& response_head) noexcept;
  // `answer_url` names the headers of an answer that has no request of this
  // sink's, as NativeArtifactUrl names it.
  [[nodiscard]] std::uint64_t RecordResponseStarted(
      std::uint64_t request_id,
      std::int32_t initiator_request_id,
      std::uint32_t initiator_process_id,
      std::uint32_t tab_id,
      std::uint64_t frame_id,
      std::uint64_t browser_context_id_high,
      std::uint64_t browser_context_id_low,
      const network::mojom::URLResponseHead& response_head,
      bool synthetic = false,
      const net::HttpResponseHeaders* network_headers = nullptr,
      bool has_body = true,
      std::string_view answer_url = {}) noexcept;
  // `redirect_not_followed` says that nothing asked for the target of the last
  // redirect recorded, so the request that was made is the one before it.
  void RecordRequestCompleted(std::uint64_t request_id,
                              std::int32_t initiator_request_id,
                              std::uint32_t initiator_process_id,
                              std::uint32_t tab_id,
                              std::uint64_t frame_id,
                              std::uint64_t browser_context_id_high,
                              std::uint64_t browser_context_id_low,
                              const network::URLLoaderCompletionStatus& status,
                              std::string_view disposition = {},
                              bool redirect_not_followed = false) noexcept;
  // The network_headers_hook observer while a content session is active:
  // the request and response blocks the network stack reported and the sent
  // and received cookie lists of each hop.
  void RecordNetworkHeaders(NativeNetworkHeadersKind kind,
                            std::string_view devtools_request_id,
                            const std::vector<network::mojom::HttpRawHeaderPairPtr>& headers,
                            NativeNetworkCookies cookies = {},
                            std::int32_t response_code = 0) noexcept;
  // The network_headers_hook preflight observer while a Network session is
  // active: a CORS preflight becomes a request of its own, tied to the one it
  // was sent for, or is counted (native_network_capture_preflights.cc).
  void RecordCorsPreflight(const NativeCorsPreflight& preflight) noexcept;
  // UI sequence, as every call of an answer is. What a service worker answered
  // a page's request with: a response_started, its headers and its body, joined
  // to the renderer's row (native_network_capture_answers.cc).
  void RecordServiceWorkerAnswer(const NativeAnsweredRequest& asked,
                                 NativeNetworkAnswer answer) noexcept;
  // The renderer's own end of a request with such an answer, which says
  // whether its body arrived whole. It can be read before the answer is.
  void EndServiceWorkerAnswer(std::uint32_t process_id,
                              std::uint32_t request_id,
                              std::int32_t error_code) noexcept;
  // The sinks took the last of the copy of the answer whose records have `id`,
  // or gave it up.
  void WorkerAnswerClosed(std::uint64_t id) noexcept;
  // The process ended, so no such end follows: a script or module still waiting
  // for one is not known to be whole.
  void ForgetServiceWorkerAnswers(std::uint32_t process_id) noexcept;
  // What an artifact of an HTTP(S) or WS(S) `url` is named: NativeArtifactUrl,
  // or its origin alone when `whole` is false.
  [[nodiscard]] static std::string ArtifactUrl(const GURL& url, bool whole);
  // Keeps a navigation's renderer stack by DevTools ID until its request starts.
  bool NoteNavigationInitiator(std::string_view devtools_request_id,
                               std::uint32_t renderer_process_id,
                               std::uint64_t renderer_sequence) noexcept;
  // A renderer's request_target child whose target passes its inline prefix
  // (NativeProbeHost::CaptureRendererTarget): keeps the whole target as its
  // artifact, as EmitRequestTarget keeps a browser request's, and sets the
  // record's retention and artifact ID. `target` is the path and query.
  static void RetainRendererTarget(NativeProbeEvent& event,
                                   NativeRequestTarget target,
                                   std::string origin,
                                   std::string text) noexcept;

 private:
  friend class base::NoDestructor<NativeNetworkCaptureSink>;
  NativeNetworkCaptureSink();
  ~NativeNetworkCaptureSink();

  void EmitRequestTarget(NativeProbeEmitter emitter,
                         const NativeProbeHeader& parent,
                         const GURL& url) noexcept;
  void EmitRequestBody(NativeProbeEmitter emitter,
                       const NativeProbeHeader& parent,
                       const network::ResourceRequest& request,
                       bool capture_content,
                       const NativeBrowserRequestOwner& owner) noexcept;
  void EmitNavigationLink(NativeProbeEmitter emitter,
                          const NativeProbeHeader& parent,
                          std::string_view devtools_request_id) noexcept;

  // A body record waiting for its read or digest.
  struct DeferredBody final {
    NativeProbeHeader parent{};
    NativeRequestBodySummary summary;
    // Empty for a Metadata only hash, which keeps no bytes.
    std::string url{};
    std::string mime_type{};
    // Its state if capture ends before the read does.
    NativeRequestBodyState flushed_state = NativeRequestBodyState::kNotCapturedReadIncomplete;
  };
  // Content sessions: reads the body whole off this sequence; its record
  // follows the read.
  void ReadBody(NativeProbeEmitter emitter,
                DeferredBody body,
                network::ResourceRequestBody& request_body) noexcept;
  // Metadata only sessions: hashes an in-memory body off this sequence; its
  // record follows with the digest.
  void HashRequestBody(NativeProbeEmitter emitter,
                       DeferredBody body,
                       scoped_refptr<network::ResourceRequestBody> bytes);
  void EmitDeferredBody(NativeProbeEmitter emitter,
                        const DeferredBody& body,
                        NativeRequestBodyState state) noexcept;
  // The read's recorder: emits the body record and returns its sequence.
  std::uint64_t RecordBodyRead(std::uint64_t generation,
                               std::uint64_t read_id,
                               const NativeRequestBodyReadOutcome& outcome) noexcept;
  // Counts a read the request waits on. The runner ends it on this sequence
  // when it runs or is destroyed, so a read that records nothing, such as one
  // of an earlier session, still lets its request go.
  [[nodiscard]] base::ScopedClosureRunner BeginBodyRead(std::uint64_t request_id);
  void EndBodyRead(std::uint64_t request_id) noexcept;

  // One hop of a tracked request: its start record and URL.
  struct HeaderHop final {
    NativeProbeHeader parent;
    std::uint32_t hop = 0;
    std::string url;
    // A HEAD request, whose answer names the length of a body it never has.
    bool head = false;
  };
  // What the server's own response to one hop says of its body.
  struct RawAnswer final {
    std::uint32_t hop = 0;
    std::optional<std::uint64_t> length;
  };
  // The DevTools pipe is not ordered with the loader pipe, so finished hops
  // whose heads say a raw request was emitted wait for it, oldest first.
  struct TrackedHeaders final {
    HeaderHop open;
    bool open_received = false;
    std::vector<HeaderHop> awaiting;
    std::string devtools_id;
    // The hop of the latest raw request; its raw response follows on one pipe.
    std::optional<HeaderHop> raw_hop;
    bool raw_response_due = false;
    std::optional<RawAnswer> raw_answer;
    // The response head came with no header line, as ORB leaves one.
    bool stripped_head = false;
    // Nor did the server send a body: the status or the method allows none.
    bool no_body = false;
    // The frame of a body ORB blocked, while its raw response is still due.
    std::optional<std::uint64_t> blocked_frame_id;
    // The loader pipe ended the request, whose blocks can still be on the other.
    bool ended = false;
    // What a CORS preflight sent for this request takes from it.
    std::uint64_t start_sequence = 0;
    NativeBrowserRequestOwner owner{};
  };
  // A preflight the network service reported and has not ended.
  struct OpenPreflight final {
    NativeProbeHeader row;
    std::uint64_t asking_request_id = 0;
    std::int64_t received_length = 0;
  };
  // A raw block that came before the notification that names its preflight:
  // the two arrive on pipes that are not ordered with each other.
  struct UnclaimedBlock final {
    NativeNetworkHeadersKind kind = NativeNetworkHeadersKind::kRawRequest;
    std::string devtools_id;
    std::vector<network::mojom::HttpRawHeaderPairPtr> headers;
    std::optional<std::vector<net::CookieWithAccessResult>> sent;
    std::optional<std::vector<net::CookieAndLineWithAccessResult>> received;
    std::int32_t response_code = 0;
  };
  void StartPreflight(const NativeCorsPreflight& preflight);
  // Ends the open preflight `id` names, if any, and records its end.
  void EndPreflight(std::string_view id,
                    const network::URLLoaderCompletionStatus& status,
                    std::string_view disposition);
  // The network service reports nothing more of a preflight once the request it
  // was sent for has ended, so an open one is ended after a wait for a report
  // still on its way.
  void ExpirePreflightsOf(std::uint64_t asking_request_id);
  // A request whose preflights nothing reports to the hook: a shared worker's,
  // whose factory has no DevTools observer, and one that has no DevTools ID, for
  // which the network service attaches none. Each hop that needs a preflight is
  // counted from what the request says.
  struct UnreportedCors final {
    url::Origin initiator;
    std::string method;
    // A header, or the mode, that asks for a preflight whatever the method is.
    bool asks = false;
    // The same of a header that goes with the body when a redirect drops it.
    bool body_asks = false;
    // CorsURLLoader::fetch_cors_flag_: once set, it stays over redirects.
    bool crossed = false;
  };
  void StartUnreportedCors(std::uint64_t request_id,
                           const network::ResourceRequest& request) noexcept;
  void RedirectUnreportedCors(std::uint64_t request_id,
                              const net::RedirectInfo& redirect_info) noexcept;
  // Counts the preflight of the hop to `url`, if it needs one.
  static void CountUnreportedPreflight(UnreportedCors& cors, const GURL& url);
  // Records the provisional headers of a started request. Returns whether the
  // request is tracked, so that AssignNetworkHeadersId gives it a DevTools ID.
  bool TrackRequestHeaders(NativeProbeEmitter emitter,
                           const NativeProbeHeader& start,
                           const network::ResourceRequest& request,
                           const NativeBrowserRequestOwner& owner);
  // Requires header_lock_.
  void KeepUnclaimedBlock(NativeNetworkHeadersKind kind,
                          std::string_view devtools_request_id,
                          const std::vector<network::mojom::HttpRawHeaderPairPtr>& headers,
                          NativeNetworkCookies cookies,
                          std::int32_t response_code);
  void EndHeaderHop(TrackedHeaders& tracked, bool emitted_extra_info);
  // Keeps what the raw response of entry.raw_hop says of its body, for a block
  // that comes or came with the completion (native_network_capture_blocked.cc).
  // Requires header_lock_.
  static void NoteRawResponse(TrackedHeaders& entry,
                              const std::vector<network::mojom::HttpRawHeaderPairPtr>& headers);
  // UI sequence, before the body capture learns of the completion: tells it
  // when ORB blocked the body, and the size the server announced.
  void NoteBlockedBody(std::uint64_t request_id,
                       std::uint64_t frame_id,
                       const network::URLLoaderCompletionStatus& status);
  // The request a block the network service sent under this ID belongs to, or
  // null. Requires header_lock_.
  [[nodiscard]] TrackedHeaders* HeadersOf(std::string_view devtools_request_id,
                                          NativeNetworkHeadersKind kind);
  // Measures, then serializes into an exactly reserved buffer, hashes, shares
  // or retains, and emits one header record. Requires header_lock_.
  template <class ForEach>
  void EmitHeaderBlock(NativeProbeEmitter emitter,
                       NativeProbeType type,
                       const NativeProbeHeader& parent,
                       NativeHeaderBlockSummary summary,
                       std::string_view url,
                       ForEach for_each);
  template <class ForEach>
  void EmitCookieList(NativeProbeEmitter emitter,
                      const NativeProbeHeader& parent,
                      NativeCookieListSummary summary,
                      std::string_view url,
                      ForEach for_each);
  // Shares an identical block or retains this one as an artifact the event
  // creates. Requires header_lock_.
  [[nodiscard]] NativeHeaderState RetainBlock(NativeArtifactKind kind,
                                              std::uint8_t share_kind,
                                              const NativeProbeHeader& parent,
                                              std::string_view url,
                                              std::vector<std::uint8_t> block,
                                              const std::array<std::uint8_t, 32>& sha256,
                                              NativeProbeEvent& event);

  base::FilePath owned_profile_path_;
  std::atomic<std::uint64_t> generation_{0};
  // A static member, so IsArmed needs neither Get() nor its guard load.
  static std::atomic<NativeProbeEmitter> emitter_;
  std::atomic<std::uint64_t> session_id_{0};
  std::atomic<std::uint64_t> category_mask_{0};
  std::atomic<std::uint64_t> expires_at_monotonic_ns_{0};
  std::atomic<bool> capture_content_{false};
  // Header blocks of this configuration; content sessions only.
  base::Lock header_lock_;
  std::unordered_map<std::uint64_t, TrackedHeaders> tracked_headers_;
  // Those of them that ended, oldest first.
  std::deque<std::uint64_t> ended_headers_;
  // Blocks the receiver accepted, by kind, length and digest.
  std::map<std::array<std::uint8_t, 37>, std::uint64_t> shared_header_blocks_;
  // Queued blocks awaiting an ACK, by share key; the in-flight pool bounds
  // their number.
  std::map<std::uint64_t, std::array<std::uint8_t, 37>> in_flight_header_blocks_;
  std::uint32_t unattributed_header_blocks_ = 0;
  std::uint32_t unattributed_cookie_lists_ = 0;
  // By the ID the network service gives each; header_lock_.
  std::map<std::string, OpenPreflight, std::less<>> open_preflights_;
  // Newest kept, oldest first; header_lock_.
  std::deque<UnclaimedBlock> unclaimed_blocks_;
  std::uint64_t preflights_ = 0;
  // Open requests that can still send a preflight nothing reports.
  std::map<std::uint64_t, UnreportedCors> unreported_cors_;
  // The answers of one renderer process whose copy is still open. It has at most
  // kNativeHeaderTrackedRequests; the body of one past them is named not kept.
  struct AnsweredProcess final {
    struct End final {
      std::uint32_t request_id = 0;
      std::int32_t error_code = 0;
    };
    std::size_t open = 0;
    // Those whose request has not ended, by its ID: the ID and frame of the
    // answer's records.
    std::map<std::uint32_t, std::pair<std::uint64_t, std::uint64_t>> awaiting;
    // Ends that found no open answer, oldest first.
    std::deque<End> ends;
  };
  std::map<std::uint32_t, AnsweredProcess> answered_processes_;
  // The process and renderer request of every open one, by the ID of its records.
  std::map<std::uint64_t, std::pair<std::uint32_t, std::uint32_t>> open_answers_;
  std::uint64_t worker_answers_ = 0;
  // Pending navigation links, newest kept.
  struct NavigationInitiator final {
    std::string devtools_id;
    std::uint32_t process_id = 0;
    std::uint64_t sequence = 0;
  };
  base::Lock navigation_lock_;
  std::array<NavigationInitiator, 64> navigation_initiators_;
  std::size_t navigation_initiator_next_ = 0;
  // UI sequence. The latest start's unread body, until TeeRequestBody takes it,
  // and the bodies being read.
  std::optional<DeferredBody> unread_body_;
  std::map<std::uint64_t, DeferredBody> reading_bodies_;
  std::uint64_t next_read_id_ = 1;
  // Requests whose body is still being read or hashed, by request ID.
  struct BodyReadWait final {
    std::uint32_t reads = 0;
    base::OnceClosure resume;
  };
  std::map<std::uint64_t, BodyReadWait> body_read_waits_;
  // The flush before this configuration's expiry has run, so no new read starts.
  bool deferred_bodies_flushed_ = false;
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_NETWORK_CAPTURE_SINK_H_
