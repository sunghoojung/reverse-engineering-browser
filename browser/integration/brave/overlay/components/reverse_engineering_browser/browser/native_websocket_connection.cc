// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/browser/native_websocket_connection.h"

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <deque>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/containers/span.h"
#include "base/functional/bind.h"
#include "base/functional/callback.h"
#include "base/location.h"
#include "base/memory/scoped_refptr.h"
#include "base/memory/weak_ptr.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_util.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "brave/components/reverse_engineering_browser/browser/native_network_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_websocket_capture.h"
#include "brave/components/reverse_engineering_browser/common/native_websocket.h"
#include "mojo/public/cpp/base/big_buffer.h"
#include "mojo/public/cpp/bindings/pending_receiver.h"
#include "mojo/public/cpp/bindings/pending_remote.h"
#include "mojo/public/cpp/bindings/receiver.h"
#include "mojo/public/cpp/bindings/remote.h"
#include "mojo/public/cpp/system/data_pipe.h"
#include "net/base/ip_endpoint.h"
#include "net/base/net_errors.h"
#include "net/cookies/canonical_cookie.h"
#include "net/http/http_response_headers.h"
#include "net/websockets/websocket_errors.h"
#include "services/network/public/mojom/http_raw_headers.mojom.h"
#include "services/network/public/mojom/url_response_head.mojom.h"
#include "services/network/public/mojom/websocket.mojom.h"
#include "services/network/public/mojom/websocket_observer.mojom.h"

namespace reb {
namespace {

using network::mojom::WebSocketMessageType;
using network::mojom::WebSocketObservedPart;

// After an end the page says what it makes of it and the network service closes
// its report. When one of them does not, the row ends with what is known.
constexpr base::TimeDelta kLastReports = base::Seconds(5);
// What a page's process says of its own errors is its word, so its length is
// bounded here. Blink's messages are far shorter.
constexpr std::size_t kPageErrorBytes = 512;

// Errors the browser's own rules give a handshake, as opposed to a server or a
// broken network.
bool IsBrowserRefusal(const int net_error) {
  switch (net_error) {
    case net::ERR_INSUFFICIENT_RESOURCES:
    case net::ERR_BLOCKED_BY_CLIENT:
    case net::ERR_BLOCKED_BY_ADMINISTRATOR:
    case net::ERR_NETWORK_ACCESS_REVOKED:
    case net::ERR_BLOCKED_BY_FINGERPRINTING_PROTECTION:
    case net::ERR_LOCAL_NETWORK_PERMISSION_MISSING:
    case net::ERR_CACHED_IP_ADDRESS_SPACE_BLOCKED_BY_LOCAL_NETWORK_ACCESS_POLICY:
    case net::ERR_BLOCKED_BY_LOCAL_NETWORK_ACCESS_CHECKS:
      return true;
    default:
      return false;
  }
}

// What goes to the server when the page closes with `code` and `reason`: the
// network service checks both as net::WebSocketChannel::StartClosingHandshake()
// does, and a page's process that is not Blink can ask for anything.
struct SentClose final {
  std::uint16_t code = 0;
  std::string_view reason{};
};
SentClose CloseAsSent(const std::uint16_t code, const std::string_view reason) {
  const bool code_valid = (code >= 1000 && code < 1006) || (code >= 1007 && code < 1014) ||
                          (code >= 3000 && code < 5000);
  if (!code_valid || reason.size() > kNativeWebSocketReasonBytes) {
    return {.code = net::kWebSocketErrorInternalServerError};
  }
  if (code == net::kWebSocketErrorNoStatusReceived) {
    return {};
  }
  return {.code = code,
          .reason = base::IsStringUTF8AllowingNoncharacters(reason) ? reason : std::string_view()};
}

// One connection. Lives until it is recorded, and deletes itself in a task of
// its own, so no call on it ends it.
class Connection final : public network::mojom::WebSocketHandshakeClient,
                         public network::mojom::WebSocketObserver,
                         public network::mojom::WebSocket {
 public:
  Connection(const std::uint64_t request_id, std::optional<std::string> headers_id)
      : request_id_(request_id), headers_id_(std::move(headers_id)) {}
  Connection(const Connection&) = delete;
  Connection& operator=(const Connection&) = delete;
  ~Connection() override = default;

  mojo::PendingRemote<network::mojom::WebSocketObserver> Start(
      mojo::PendingRemote<network::mojom::WebSocketHandshakeClient>& client) {
    page_handshake_.Bind(std::move(client));
    page_handshake_.set_disconnect_with_reason_handler(
        base::BindOnce(&Connection::OnPageHandshakeGone, base::Unretained(this)));
    NativeWebSocketCapture::Get().OnFollowed(
        request_id_, base::BindOnce(&Connection::HandOver, weak_factory_.GetWeakPtr()));
    client = network_handshake_.BindNewPipeAndPassRemote();
    network_handshake_.set_disconnect_with_reason_handler(
        base::BindOnce(&Connection::OnNetworkHandshakeGone, base::Unretained(this)));
    auto observer = observer_.BindNewPipeAndPassRemote();
    observer_.set_disconnect_handler(
        base::BindOnce(&Connection::OnObserverGone, base::Unretained(this)));
    return observer;
  }

  // network::mojom::WebSocketHandshakeClient, from the network service or a
  // proxy in front of it:
  void OnOpeningHandshakeStarted(network::mojom::WebSocketHandshakeRequestPtr request) override {
    if (page_handshake_) {
      page_handshake_->OnOpeningHandshakeStarted(std::move(request));
    }
  }

  void OnFailure(const std::string& message,
                 const std::int32_t net_error,
                 const std::int32_t response_code) override {
    failure_ = {message, net_error, response_code};
    // The page fails the connection when the pipe closes, which follows.
    if (page_handshake_) {
      page_handshake_->OnFailure(message, net_error, response_code);
    }
  }

  void OnConnectionEstablished(
      mojo::PendingRemote<network::mojom::WebSocket> socket,
      mojo::PendingReceiver<network::mojom::WebSocketClient> client_receiver,
      network::mojom::WebSocketHandshakeResponsePtr response,
      mojo::ScopedDataPipeConsumerHandle readable,
      mojo::ScopedDataPipeProducerHandle writable) override {
    established_ = true;
    NativeWebSocketCapture::Get().OnOpened(request_id_, response->selected_protocol,
                                           response->extensions, /*wire_observed=*/true);
    // The page and the network service have each other from here on, with the
    // pipes they would have without this.
    if (page_handshake_) {
      page_handshake_->OnConnectionEstablished(std::move(socket), std::move(client_receiver),
                                               std::move(response), std::move(readable),
                                               std::move(writable));
    }
    Run();
  }

  // network::mojom::WebSocketObserver, from the network service:
  void OnRequested() override { heard_ = true; }

  void OnHandshakeRequest(
      const std::vector<net::CookieWithAccessResult>& cookies_with_access_result,
      std::vector<network::mojom::HttpRawHeaderPairPtr> headers) override {
    heard_ = true;
    if (headers_id_) {
      NativeNetworkCaptureSink::Get().RecordNetworkHeaders(NativeNetworkHeadersKind::kRawRequest,
                                                           *headers_id_, headers,
                                                           {.sent = &cookies_with_access_result});
    }
  }

  void OnHandshakeResponse(
      const std::vector<net::CookieAndLineWithAccessResult>& cookies_with_access_result,
      std::vector<network::mojom::HttpRawHeaderPairPtr> headers,
      const std::int32_t http_status_code,
      const std::string& protocol,
      const net::IPEndPoint& remote_endpoint) override {
    if (headers_id_) {
      NativeNetworkCaptureSink::Get().RecordNetworkHeaders(
          NativeNetworkHeadersKind::kRawResponse, *headers_id_, headers,
          {.received = &cookies_with_access_result}, http_status_code);
    }
    // The response a request's client gets, which has no cookie lines.
    network::mojom::URLResponseHead head;
    head.headers = base::MakeRefCounted<net::HttpResponseHeaders>(
        "HTTP/1.1 " + base::NumberToString(http_status_code));
    for (const auto& header : headers) {
      if (header && !net::HttpResponseHeaders::IsCookieResponseHeader(header->key)) {
        head.headers->AddHeader(header->key, header->value);
      }
    }
    head.remote_endpoint = remote_endpoint;
    head.alpn_negotiated_protocol = protocol;
    head.emitted_extra_info = true;
    NativeWebSocketCapture::Get().OnResponse(request_id_, head);
  }

  void OnFailed(const std::string& message,
                const std::int32_t net_error,
                const std::int32_t response_code,
                network::mojom::WebSocketObservedClientPtr client) override {
    heard_ = true;
    reported_failure_ = {message, net_error, response_code};
    if (client) {
      Push({.kind = Event::Kind::kFailed});
      TakeOver(std::move(client));
    }
  }

  void OnMessagePart(const WebSocketObservedPart part,
                     const WebSocketMessageType type,
                     const bool fin,
                     mojo_base::BigBuffer bytes) override {
    if (part != WebSocketObservedPart::kReceived) {
      // Blink sends nothing after its close, and the network service neither.
      if (page_closes_) {
        return;
      }
      sent_open_ = !fin;
    }
    Push({.kind = Event::Kind::kPart,
          .part = part,
          .type = type,
          .fin = fin,
          .bytes = std::move(bytes)});
  }

  void WaitForParts(WaitForPartsCallback done) override {
    Push({.kind = Event::Kind::kDone, .done = std::move(done)});
  }

  void OnClientClose(const std::uint16_t code, const std::string& reason) override {
    if (!std::exchange(page_closes_, true)) {
      Push({.kind = Event::Kind::kPageClose, .code = code, .text = reason});
    }
  }

  void OnServerClose() override { Push({.kind = Event::Kind::kServerClose}); }

  void OnDropped(const bool was_clean,
                 const std::uint16_t code,
                 const std::string& reason,
                 network::mojom::WebSocketObservedClientPtr client) override {
    Push({.kind = Event::Kind::kDropped, .fin = was_clean, .code = code, .text = reason});
    TakeOver(std::move(client));
  }

  void OnClientGone(const std::uint32_t reason,
                    const std::string& description,
                    network::mojom::WebSocketObservedClientPtr client) override {
    NotePageReason(reason, description);
    Push({.kind = Event::Kind::kPageGone});
    TakeOver(std::move(client));
  }

  void OnMessageWireSizes(const bool sent, const std::vector<std::uint64_t>& sizes) override {
    NativeWebSocketCapture::Get().OnWireSizes(
        request_id_, sent ? NativeWebSocketDirection::kSent : NativeWebSocketDirection::kReceived,
        sizes);
  }

  void OnPingOrPong(const std::uint64_t count) override {
    NativeWebSocketCapture::Get().OnControlFrames(request_id_, count);
  }

  // network::mojom::WebSocket, for what the page said that the network service
  // had not come to when the connection ended:
  void SendMessage(const WebSocketMessageType type, const std::uint64_t data_length) override {
    const auto left = base::span(page_bytes_).subspan(page_bytes_taken_);
    const auto bytes =
        left.first(static_cast<std::size_t>(std::min<std::uint64_t>(left.size(), data_length)));
    // Nothing can follow a message that is not whole.
    if (sent_open_ || type == WebSocketMessageType::CONTINUATION) {
      return;
    }
    page_bytes_taken_ += bytes.size();
    OnMessagePart(WebSocketObservedPart::kUnsent, type, bytes.size() == data_length,
                  mojo_base::BigBuffer(bytes));
  }

  void StartReceiving() override {}

  void StartClosingHandshake(const std::uint16_t code, const std::string& reason) override {
    // One byte more than the protocol allows is as wrong as all of them.
    OnClientClose(code, reason.substr(0, kNativeWebSocketReasonBytes + 1));
  }

 private:
  enum class End : std::uint8_t { kNone, kFailed, kDropped, kPageGone };

  // What the network service said and the recorder has not had yet.
  struct Event final {
    enum class Kind : std::uint8_t {
      kPart,
      kDone,
      kPageClose,
      kServerClose,
      kFailed,
      kDropped,
      kPageGone,
      kNoMore
    };
    Kind kind = Kind::kPart;
    WebSocketObservedPart part = WebSocketObservedPart::kSent;
    WebSocketMessageType type = WebSocketMessageType::TEXT;
    // The last part of its message, or a whole closing handshake.
    bool fin = false;
    std::uint16_t code = 0;
    std::string text{};
    std::uint64_t time_ns = 0;
    mojo_base::BigBuffer bytes{};
    WaitForPartsCallback done{};
  };

  struct Failure final {
    std::string message;
    std::int32_t net_error = net::OK;
    std::int32_t response_code = -1;
  };

  struct Drop final {
    bool clean = false;
    std::uint16_t code = 0;
    std::string reason;
  };

  void Push(Event event) {
    event.time_ns = NativeWebSocketCapture::Now();
    events_.push_back(std::move(event));
    Run();
  }

  // Hands the recorder what it has room for. The network service stops sending
  // more while much of it waits here (WaitForParts), so this stays small. The
  // handshake's answer comes on another pipe and is always first.
  void Run() {
    while (established_ && !events_.empty() && !waits_for_room_ && Record(events_.front())) {
      events_.pop_front();
    }
    MaybeFinish();
  }

  // False when the recorder has no room, and then it says when it has.
  [[nodiscard]] bool Record(Event& event) {
    NativeWebSocketCapture& capture = NativeWebSocketCapture::Get();
    switch (event.kind) {
      case Event::Kind::kPart:
        return RecordPart(event);
      case Event::Kind::kDone:
        std::move(event.done).Run();
        return true;
      case Event::Kind::kPageClose: {
        const SentClose sent = CloseAsSent(event.code, event.text);
        capture.OnPageClose(request_id_, sent.code, sent.reason, event.time_ns);
        return true;
      }
      case Event::Kind::kServerClose:
        capture.OnServerClose(request_id_, event.time_ns);
        return true;
      case Event::Kind::kDropped:
        drop_ = {.clean = event.fin, .code = event.code, .reason = std::move(event.text)};
        Ended(End::kDropped, event.time_ns);
        return true;
      case Event::Kind::kPageGone:
        Ended(End::kPageGone, event.time_ns);
        return true;
      case Event::Kind::kFailed:
      case Event::Kind::kNoMore:
        Ended(End::kFailed, event.time_ns);
        return true;
    }
  }

  [[nodiscard]] bool RecordPart(const Event& event) {
    NativeWebSocketCapture& capture = NativeWebSocketCapture::Get();
    if (event.part == WebSocketObservedPart::kUnsent) {
      capture.OnNetworkGone(request_id_);
    }
    waits_for_room_ = !capture.OnMessage(
        request_id_,
        event.part == WebSocketObservedPart::kReceived ? NativeWebSocketDirection::kReceived
                                                       : NativeWebSocketDirection::kSent,
        // A CONTINUATION has the opcode of its message, which the recorder keeps.
        event.type == WebSocketMessageType::BINARY ? NativeWebSocketOpcode::kBinary
                                                   : NativeWebSocketOpcode::kText,
        event.fin, event.bytes, event.time_ns,
        base::BindOnce(&Connection::OnRecorderReady, weak_factory_.GetWeakPtr()));
    return !waits_for_room_;
  }

  void OnRecorderReady() {
    waits_for_room_ = false;
    Run();
  }

  // The capture ends. What came here before now is part of it, the end of the
  // connection too. The page and the network service go on by themselves.
  void HandOver() {
    waits_for_room_ = false;
    Run();
    if (end_ != End::kNone) {
      RecordEnd();
    }
    over_ = true;
    observer_.reset();
    MaybeFinish();
  }

  void OnObserverGone() {
    observer_.reset();
    Push({.kind = Event::Kind::kNoMore});
  }

  // What the network service still had of the page, which closes both pipes when
  // it is told of the end.
  void TakeOver(network::mojom::WebSocketObservedClientPtr client) {
    page_bytes_ = std::move(client->bytes);
    page_calls_.Bind(std::move(client->calls));
    page_calls_.set_disconnect_handler(
        base::BindOnce(&Connection::OnPageCallsGone, base::Unretained(this)));
    if (client->client) {
      page_client_.Bind(std::move(client->client));
      page_client_.set_disconnect_with_reason_handler(
          base::BindOnce(&Connection::OnPageClientGone, base::Unretained(this)));
    }
  }

  void OnPageCallsGone() {
    page_calls_.reset();
    MaybeFinish();
  }

  void OnPageClientGone(const std::uint32_t reason, const std::string& description) {
    page_client_.reset();
    NotePageReason(reason, description);
    MaybeFinish();
  }

  void OnNetworkHandshakeGone(const std::uint32_t reason, const std::string& description) {
    network_handshake_.reset();
    if (established_ || !page_handshake_) {
      return;
    }
    // A page learns of a refusal what it always did.
    refused_by_shields_ = reason == kNativeWebSocketShieldsReason;
    if (refused_by_shields_) {
      page_handshake_.reset();
    } else {
      page_handshake_.ResetWithReason(reason, description);
    }
    Ended(End::kFailed, NativeWebSocketCapture::Now());
    MaybeFinish();
  }

  void OnPageHandshakeGone(const std::uint32_t reason, const std::string& description) {
    page_handshake_.reset();
    NotePageReason(reason, description);
    if (!established_) {
      network_handshake_.reset();
      Ended(End::kPageGone, NativeWebSocketCapture::Now());
      MaybeFinish();
    }
  }

  void NotePageReason(const std::uint32_t reason, const std::string& description) {
    if (page_reason_ == 0) {
      page_reason_ = reason;
      page_error_ = description.substr(0, kPageErrorBytes);
    }
  }

  void Ended(const End end, const std::uint64_t time_ns) {
    if (end_ != End::kNone) {
      return;
    }
    end_ = end;
    ended_ns_ = time_ns;
    if (established_) {
      NativeWebSocketCapture::Get().OnNetworkGone(request_id_);
    }
    last_reports_.Start(FROM_HERE, kLastReports,
                        base::BindOnce(&Connection::OnLastReportsDue, base::Unretained(this)));
  }

  void OnLastReportsDue() {
    overdue_ = true;
    MaybeFinish();
  }

  void MaybeFinish() {
    if (deleting_) {
      return;
    }
    if (!over_) {
      if (end_ == End::kNone || (established_ && !events_.empty()) ||
          (!overdue_ && (page_calls_.is_bound() || page_client_ || observer_.is_bound()))) {
        return;
      }
      RecordEnd();
      NativeWebSocketCapture::Get().Finish(request_id_);
      over_ = true;
    }
    // Until the handshake has an answer it goes through here.
    if (established_ || end_ != End::kNone) {
      deleting_ = true;
      base::SequencedTaskRunner::GetCurrentDefault()->DeleteSoon(FROM_HERE, this);
    }
  }

  void RecordEnd() {
    switch (end_) {
      case End::kNone:
        return;
      case End::kFailed:
        RecordFailure();
        return;
      case End::kDropped:
        NativeWebSocketCapture::Get().OnDropped(
            request_id_, drop_.clean,
            drop_.clean && page_reason_ != kNativeWebSocketPageUncleanReason, drop_.code,
            drop_.reason, ended_ns_);
        return;
      case End::kPageGone:
        RecordPageGone();
        return;
    }
  }

  // The network service's report has what a proxy in front of it keeps from the
  // page.
  void RecordFailure() {
    NativeWebSocketCapture& capture = NativeWebSocketCapture::Get();
    if (refused_by_shields_) {
      capture.OnFailed(request_id_, NativeWebSocketCloser::kBrowser, {}, net::ERR_BLOCKED_BY_CLIENT,
                       0, "blocked_by_shields", ended_ns_);
      return;
    }
    Failure failure = reported_failure_.value_or(failure_.value_or(Failure{}));
    // One the network service was never asked for was refused in front of it. It
    // may still say that it was.
    const bool refused = !heard_ && (overdue_ || !observer_.is_bound());
    if (refused && failure.net_error == net::OK) {
      failure.net_error = net::ERR_BLOCKED_BY_CLIENT;
    }
    capture.OnFailed(
        request_id_,
        refused || IsBrowserRefusal(failure.net_error) ? NativeWebSocketCloser::kBrowser
                                                       : NativeWebSocketCloser::kNetwork,
        failure.message, failure.net_error,
        static_cast<std::uint16_t>(failure.response_code >= 100 && failure.response_code <= 999
                                       ? failure.response_code
                                       : 0),
        {}, ended_ns_);
  }

  void RecordPageGone() {
    NativeWebSocketCapture& capture = NativeWebSocketCapture::Get();
    switch (page_reason_) {
      case kNativeWebSocketThrottleReason:
        capture.OnFailed(request_id_, NativeWebSocketCloser::kBrowser, {},
                         net::ERR_BLOCKED_BY_CLIENT, 0, {}, ended_ns_);
        return;
      case kNativeWebSocketPageErrorReason:
        capture.OnFailed(request_id_, NativeWebSocketCloser::kBrowser, page_error_, net::OK, 0, {},
                         ended_ns_);
        return;
      case kNativeWebSocketPageCloseReason:
        if (!page_closes_) {
          capture.OnPageClose(request_id_, 0, {}, ended_ns_);
        }
        break;
      default:
        break;
    }
    capture.OnPageGone(request_id_);
  }

  const std::uint64_t request_id_;
  // How the recorder names the request's header blocks; none without content.
  const std::optional<std::string> headers_id_;

  mojo::Remote<network::mojom::WebSocketHandshakeClient> page_handshake_;
  mojo::Receiver<network::mojom::WebSocketHandshakeClient> network_handshake_{this};
  // Before the receiver, which goes first: Mojo wants every call answered while
  // it is there.
  std::deque<Event> events_;
  mojo::Receiver<network::mojom::WebSocketObserver> observer_{this};
  // The page's end of an ended connection, for what it had said and for what it
  // says as it closes.
  mojo::Receiver<network::mojom::WebSocket> page_calls_{this};
  mojo::Remote<network::mojom::WebSocketClient> page_client_;
  mojo_base::BigBuffer page_bytes_;
  std::size_t page_bytes_taken_ = 0;

  bool established_ = false;
  // The network service was asked at all.
  bool heard_ = false;
  bool refused_by_shields_ = false;
  // Of the handshake as the page is told, and as the network service says.
  std::optional<Failure> failure_;
  std::optional<Failure> reported_failure_;
  Drop drop_;
  // Why the page gave up, when its renderer said so, and Blink's own message.
  std::uint32_t page_reason_ = 0;
  std::string page_error_;
  bool page_closes_ = false;
  // The page's last message misses its end.
  bool sent_open_ = false;
  bool waits_for_room_ = false;
  End end_ = End::kNone;
  std::uint64_t ended_ns_ = 0;
  bool overdue_ = false;
  // The recorder takes nothing more of this connection.
  bool over_ = false;
  bool deleting_ = false;
  base::OneShotTimer last_reports_;
  base::WeakPtrFactory<Connection> weak_factory_{this};
};

}  // namespace

mojo::PendingRemote<network::mojom::WebSocketObserver> FollowNativeWebSocket(
    const std::uint64_t request_id,
    std::optional<std::string> headers_id,
    mojo::PendingRemote<network::mojom::WebSocketHandshakeClient>& client) {
  // Deletes itself.
  auto* const connection = new Connection(request_id, std::move(headers_id));
  return connection->Start(client);
}

}  // namespace reb
