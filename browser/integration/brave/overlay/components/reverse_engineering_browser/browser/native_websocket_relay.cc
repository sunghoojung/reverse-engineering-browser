// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/browser/native_websocket_relay.h"

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <optional>
#include <span>
#include <string>
#include <tuple>
#include <utility>
#include <vector>

#include "base/check_op.h"
#include "base/containers/span.h"
#include "base/functional/bind.h"
#include "base/location.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/scoped_refptr.h"
#include "base/memory/weak_ptr.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_util.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "brave/components/reverse_engineering_browser/browser/native_factory_scope.h"
#include "brave/components/reverse_engineering_browser/browser/native_network_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_probe_session.h"
#include "brave/components/reverse_engineering_browser/browser/native_tab_of.h"
#include "brave/components/reverse_engineering_browser/browser/native_tab_resolver.h"
#include "brave/components/reverse_engineering_browser/browser/native_websocket_capture.h"
#include "brave/components/reverse_engineering_browser/browser/native_websocket_pump.h"
#include "brave/components/reverse_engineering_browser/common/native_request_namespace.h"
#include "brave/components/reverse_engineering_browser/common/native_tab_link.h"
#include "brave/components/reverse_engineering_browser/common/native_websocket.h"
#include "brave/components/reverse_engineering_browser/common/native_websocket_hook.h"
#include "content/public/browser/browser_context.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/render_process_host.h"
#include "mojo/public/cpp/bindings/pending_receiver.h"
#include "mojo/public/cpp/bindings/pending_remote.h"
#include "mojo/public/cpp/bindings/receiver.h"
#include "mojo/public/cpp/bindings/remote.h"
#include "mojo/public/cpp/system/data_pipe.h"
#include "mojo/public/cpp/system/simple_watcher.h"
#include "net/base/ip_endpoint.h"
#include "net/base/net_errors.h"
#include "net/cookies/canonical_cookie.h"
#include "net/http/http_request_headers.h"
#include "net/http/http_response_headers.h"
#include "net/websockets/websocket_errors.h"
#include "services/network/public/cpp/resource_request.h"
#include "services/network/public/mojom/http_raw_headers.mojom.h"
#include "services/network/public/mojom/url_response_head.mojom.h"
#include "services/network/public/mojom/websocket.mojom.h"
#include "services/network/public/mojom/websocket_observer.mojom.h"
#include "url/gurl.h"
#include "url/origin.h"

namespace reb {
namespace {

using Pump = NativeWebSocketPump;

// As the network service makes its own (services/network/websocket.cc).
constexpr std::uint32_t kPipeBytes = 131000;
// blink::mojom::ResourceType::kSubResource; Chromium has no type for a socket.
constexpr int kResourceType = 6;
// After an end the page closes its pipes and the network service its report.
// One that does neither ends the row without it.
constexpr base::TimeDelta kLastReports = base::Seconds(5);

std::uint64_t NextRequestId() {
  // Never reset, so a relay that outlives its session joins no later one.
  static std::uint64_t next = kNativeWebSocketRequestIdBase;
  return next++;
}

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

NativeUrlLoaderFactoryKind FactoryKindOf(const NativeWebSocketOwner owner) {
  switch (owner) {
    case NativeWebSocketOwner::kDocument:
      return NativeUrlLoaderFactoryKind::kDocumentSubResource;
    case NativeWebSocketOwner::kDedicatedWorker:
    case NativeWebSocketOwner::kSharedWorker:
      return NativeUrlLoaderFactoryKind::kWorkerSubResource;
    case NativeWebSocketOwner::kServiceWorker:
      return NativeUrlLoaderFactoryKind::kServiceWorkerSubResource;
  }
}

// The identity BraveProxyingURLLoaderFactory gives a request of the same page.
NativeWebSocketIdentity IdentityOf(const NativeWebSocketAttempt& attempt,
                                   const NativeFactoryScope& scope) {
  NativeWebSocketIdentity identity;
  identity.request_id = NextRequestId();
  if (attempt.renderer_request_id > 0) {
    content::RenderProcessHost* const process =
        content::RenderProcessHost::FromID(attempt.render_process_id);
    if (process && process->GetProcess().IsValid()) {
      identity.initiator_process_id = static_cast<std::uint32_t>(process->GetProcess().Pid());
      identity.initiator_request_id = attempt.renderer_request_id;
    }
  }
  if (attempt.frame) {
    const base::UnguessableToken& token = attempt.frame->GetGlobalFrameToken().frame_token.value();
    identity.frame_id =
        NativeContextFold(token.GetHighForSerialization(), token.GetLowForSerialization());
  }
  identity.tab_id = scope.tab_id ? scope.tab_id : NativeTabOf(attempt.frame);
  if (identity.tab_id == 0 && identity.frame_id != 0) {
    identity.tab_id =
        NativeTabResolver::Get().FrameTab(attempt.render_process_id, identity.frame_id);
  }
  const base::UnguessableToken& context = attempt.context->UniqueToken();
  identity.browser_context_id_high = context.GetHighForSerialization();
  identity.browser_context_id_low = context.GetLowForSerialization();
  return identity;
}

// What the page and the browser give the network service, which adds the rest.
network::ResourceRequest RequestOf(const NativeWebSocketAttempt& attempt) {
  network::ResourceRequest request;
  request.url = *attempt.url;
  request.request_initiator = *attempt.origin;
  request.resource_type = kResourceType;
  if (attempt.user_agent) {
    request.headers.SetHeader(net::HttpRequestHeaders::kUserAgent, *attempt.user_agent);
  }
  request.headers.SetHeader(net::HttpRequestHeaders::kOrigin, attempt.origin->Serialize());
  if (!attempt.requested_protocols->empty()) {
    request.headers.SetHeader("Sec-WebSocket-Protocol",
                              base::JoinString(*attempt.requested_protocols, ", "));
  }
  return request;
}

// One connection. Lives until both sides are done with it, and deletes itself
// in a task of its own, so no call on it ends it.
class Relay final : public network::mojom::WebSocketHandshakeClient,
                    public network::mojom::WebSocketClient,
                    public network::mojom::WebSocket {
 public:
  Relay(const std::uint64_t request_id, std::optional<std::string> headers_id)
      : request_id_(request_id),
        headers_id_(std::move(headers_id)),
        reports_(*this),
        sent_(*this, NativeWebSocketDirection::kSent),
        received_(*this, NativeWebSocketDirection::kReceived) {}
  Relay(const Relay&) = delete;
  Relay& operator=(const Relay&) = delete;
  ~Relay() override = default;

  mojo::PendingRemote<network::mojom::WebSocketObserver> Start(
      mojo::PendingRemote<network::mojom::WebSocketHandshakeClient>& client) {
    page_handshake_.Bind(std::move(client));
    page_handshake_.set_disconnect_with_reason_handler(
        base::BindOnce(&Relay::OnPageHandshakeGone, base::Unretained(this)));
    client = network_handshake_.BindNewPipeAndPassRemote();
    network_handshake_.set_disconnect_with_reason_handler(
        base::BindOnce(&Relay::OnNetworkHandshakeGone, base::Unretained(this)));
    return reports_.Bind();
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
    mojo::ScopedDataPipeConsumerHandle page_readable;
    mojo::ScopedDataPipeProducerHandle page_writable;
    if (!received_.Open(std::move(readable), page_readable) ||
        !sent_.Open(page_writable, std::move(writable))) {
      // As the network service does when it gets no pipe.
      failure_ = {std::string(), net::ERR_INSUFFICIENT_RESOURCES, -1};
      page_handshake_.reset();
      page_done_ = true;
      Ended(End::kFailed);
      return;
    }
    established_ = true;
    network_socket_.Bind(std::move(socket));
    network_client_.Bind(std::move(client_receiver));
    network_client_.set_disconnect_with_reason_handler(
        base::BindOnce(&Relay::OnNetworkClientGone, base::Unretained(this)));
    NativeWebSocketCapture::Get().OnOpened(request_id_, response->selected_protocol,
                                           response->extensions, /*wire_observed=*/true);
    auto page_socket = page_socket_.BindNewPipeAndPassRemote();
    page_socket_.set_disconnect_handler(
        base::BindOnce(&Relay::OnPageSocketGone, base::Unretained(this)));
    auto page_client = page_client_.BindNewPipeAndPassReceiver();
    page_client_.set_disconnect_with_reason_handler(
        base::BindOnce(&Relay::OnPageClientGone, base::Unretained(this)));
    page_handshake_->OnConnectionEstablished(std::move(page_socket), std::move(page_client),
                                             std::move(response), std::move(page_readable),
                                             std::move(page_writable));
  }

  // network::mojom::WebSocketClient, from the network service:
  void OnDataFrame(const bool fin,
                   const network::mojom::WebSocketMessageType type,
                   const std::uint64_t data_length) override {
    received_.Push({.type = static_cast<std::uint8_t>(type), .last = fin, .left = data_length});
  }

  void OnDropChannel(const bool was_clean,
                     const std::uint16_t code,
                     const std::string& reason) override {
    received_.Push(
        {.kind = Pump::Kind::kDropped, .code = code, .clean = was_clean, .reason = reason});
  }

  void OnClosingHandshake() override { received_.Push({.kind = Pump::Kind::kServerClose}); }

  // network::mojom::WebSocket, from the page:
  void SendMessage(const network::mojom::WebSocketMessageType type,
                   const std::uint64_t data_length) override {
    sent_.Push({.type = static_cast<std::uint8_t>(type), .left = data_length});
  }

  void StartReceiving() override {
    if (network_socket_) {
      network_socket_->StartReceiving();
    }
  }

  void StartClosingHandshake(const std::uint16_t code, const std::string& reason) override {
    sent_.Push({.kind = Pump::Kind::kPageClose, .code = code, .reason = reason});
  }

 private:
  enum class End : std::uint8_t { kNone, kFailed, kDropped, kPageGone };

  struct Failure final {
    std::string message;
    std::int32_t net_error = net::OK;
    std::int32_t response_code = -1;
  };

  // What the network service says of the handshake and the frames.
  class Reports final : public network::mojom::WebSocketObserver {
   public:
    explicit Reports(Relay& relay) : relay_(&relay) {}

    mojo::PendingRemote<network::mojom::WebSocketObserver> Bind() {
      auto remote = receiver_.BindNewPipeAndPassRemote();
      receiver_.set_disconnect_handler(base::BindOnce(&Reports::OnGone, base::Unretained(this)));
      return remote;
    }
    [[nodiscard]] bool gone() const { return !receiver_.is_bound(); }
    // The network service was asked at all.
    [[nodiscard]] bool heard() const { return heard_; }
    [[nodiscard]] const std::optional<Failure>& failure() const { return failure_; }

    void OnHandshakeRequest(
        const std::vector<net::CookieWithAccessResult>& cookies_with_access_result,
        std::vector<network::mojom::HttpRawHeaderPairPtr> headers) override {
      heard_ = true;
      if (relay_->headers_id_) {
        NativeNetworkCaptureSink::Get().RecordNetworkHeaders(NativeNetworkHeadersKind::kRawRequest,
                                                             *relay_->headers_id_, headers,
                                                             {.sent = &cookies_with_access_result});
      }
    }

    void OnHandshakeResponse(
        const std::vector<net::CookieAndLineWithAccessResult>& cookies_with_access_result,
        std::vector<network::mojom::HttpRawHeaderPairPtr> headers,
        const std::int32_t http_status_code,
        const std::string& protocol,
        const net::IPEndPoint& remote_endpoint) override {
      if (relay_->headers_id_) {
        NativeNetworkCaptureSink::Get().RecordNetworkHeaders(
            NativeNetworkHeadersKind::kRawResponse, *relay_->headers_id_, headers,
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
      NativeWebSocketCapture::Get().OnResponse(relay_->request_id_, head);
    }

    void OnFailure(const std::string& message,
                   const std::int32_t net_error,
                   const std::int32_t response_code) override {
      heard_ = true;
      failure_ = {message, net_error, response_code};
    }

    void OnMessageWireSizes(const bool sent, const std::vector<std::uint64_t>& sizes) override {
      NativeWebSocketCapture::Get().OnWireSizes(
          relay_->request_id_,
          sent ? NativeWebSocketDirection::kSent : NativeWebSocketDirection::kReceived, sizes);
    }

    void OnPingOrPong(const std::uint64_t count) override {
      NativeWebSocketCapture::Get().OnControlFrames(relay_->request_id_, count);
    }

   private:
    void OnGone() {
      receiver_.reset();
      relay_->MaybeFinish();
    }

    const raw_ptr<Relay> relay_;
    mojo::Receiver<network::mojom::WebSocketObserver> receiver_{this};
    bool heard_ = false;
    std::optional<Failure> failure_;
  };

  // One direction: its pump and the two data pipes it moves bytes between.
  class Side final : public Pump::Ends {
   public:
    Side(Relay& relay, const NativeWebSocketDirection direction)
        : relay_(&relay),
          direction_(direction),
          source_watcher_(FROM_HERE,
                          mojo::SimpleWatcher::ArmingPolicy::MANUAL,
                          base::SequencedTaskRunner::GetCurrentDefault()),
          target_watcher_(FROM_HERE,
                          mojo::SimpleWatcher::ArmingPolicy::MANUAL,
                          base::SequencedTaskRunner::GetCurrentDefault()),
          pump_(*this) {}

    [[nodiscard]] bool Open(mojo::ScopedDataPipeConsumerHandle source,
                            mojo::ScopedDataPipeConsumerHandle& for_reader) {
      return Create(target_, for_reader) && Attach(std::move(source), std::move(target_));
    }
    [[nodiscard]] bool Open(mojo::ScopedDataPipeProducerHandle& for_writer,
                            mojo::ScopedDataPipeProducerHandle target) {
      return Create(for_writer, source_) && Attach(std::move(source_), std::move(target));
    }

    void Push(Pump::Item item) {
      pump_.Push(std::move(item));
      if (!waiting_) {
        Run();
      }
    }

    void Run() {
      if (running_) {
        return;
      }
      running_ = true;
      const Pump::Step step = pump_.Run();
      running_ = false;
      waiting_ = step != Pump::Step::kIdle;
      for_record_ = step == Pump::Step::kWaitRecord;
      switch (step) {
        case Pump::Step::kIdle:
          relay_->MaybeFinish();
          return;
        case Pump::Step::kWaitSource:
          source_watcher_.ArmOrNotify();
          return;
        case Pump::Step::kWaitTarget:
          target_watcher_.ArmOrNotify();
          return;
        case Pump::Step::kWaitRecord:
          // The recorder runs the closure Record() gave it.
          return;
        case Pump::Step::kYield:
          base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
              FROM_HERE, base::BindOnce(&Side::Run, weak_factory_.GetWeakPtr()));
          return;
      }
    }

    // The network's or the page's end of the target is not to get more. What
    // the source still holds is recorded.
    void StopPassing() {
      pump_.Discard();
      target_watcher_.Cancel();
      target_.reset();
      if (waiting_ && !for_record_) {
        Run();
      }
    }

    void Clear() {
      pump_.Clear();
      waiting_ = false;
    }
    [[nodiscard]] bool idle() const { return pump_.idle(); }
    [[nodiscard]] bool waits_for_recorder() const { return for_record_ && !pump_.idle(); }

    // NativeWebSocketPump::Ends:
    Pump::State Peek(const std::span<std::uint8_t> into, std::size_t& size) override {
      if (!source_) {
        return Pump::State::kClosed;
      }
      return StateOf(source_->ReadData(MOJO_READ_DATA_FLAG_PEEK, into, size), size);
    }
    void Take(const std::size_t size) override {
      std::size_t taken = 0;
      const MojoResult result = source_->DiscardData(size, taken);
      CHECK_EQ(result, MOJO_RESULT_OK);
      CHECK_EQ(taken, size);
    }
    Pump::State Room(std::size_t& size) override {
      base::span<std::uint8_t> buffer;
      const MojoResult result =
          target_ ? target_->BeginWriteData(mojo::DataPipeProducerHandle::kNoSizeHint,
                                            MOJO_BEGIN_WRITE_DATA_FLAG_NONE, buffer)
                  : MOJO_RESULT_FAILED_PRECONDITION;
      if (result == MOJO_RESULT_OK) {
        target_->EndWriteData(0);
      }
      size = buffer.size();
      return StateOf(result, size);
    }
    void Put(const std::span<const std::uint8_t> bytes) override {
      // Room() said so and nobody else writes here, unless the reader closed its
      // end since, which the next Room() says.
      std::ignore = target_->WriteAllData(bytes);
    }
    void CloseTarget() override {
      target_watcher_.Cancel();
      target_.reset();
    }
    void Forward(const Pump::Item& item) override { relay_->Forward(direction_, item); }
    bool Record(const Pump::Item& item,
                const bool last,
                const std::span<const std::uint8_t> bytes) override {
      // A continuation has the opcode of the message it goes on with, which the
      // recorder keeps.
      const auto opcode =
          item.type == static_cast<std::uint8_t>(network::mojom::WebSocketMessageType::BINARY)
              ? NativeWebSocketOpcode::kBinary
              : NativeWebSocketOpcode::kText;
      return NativeWebSocketCapture::Get().OnMessage(
          relay_->request_id_, direction_, opcode, last, bytes,
          base::BindOnce(&Side::Run, weak_factory_.GetWeakPtr()));
    }

   private:
    static bool Create(mojo::ScopedDataPipeProducerHandle& producer,
                       mojo::ScopedDataPipeConsumerHandle& consumer) {
      MojoCreateDataPipeOptions options;
      options.struct_size = sizeof(options);
      options.flags = MOJO_CREATE_DATA_PIPE_FLAG_NONE;
      options.element_num_bytes = 1;
      options.capacity_num_bytes = kPipeBytes;
      return mojo::CreateDataPipe(&options, producer, consumer) == MOJO_RESULT_OK;
    }
    static Pump::State StateOf(const MojoResult result, const std::size_t size) {
      if (result == MOJO_RESULT_OK && size != 0) {
        return Pump::State::kReady;
      }
      return result == MOJO_RESULT_OK || result == MOJO_RESULT_SHOULD_WAIT ? Pump::State::kWait
                                                                           : Pump::State::kClosed;
    }

    bool Attach(mojo::ScopedDataPipeConsumerHandle source,
                mojo::ScopedDataPipeProducerHandle target) {
      source_ = std::move(source);
      target_ = std::move(target);
      return source_ && target_ &&
             source_watcher_.Watch(
                 source_.get(), MOJO_HANDLE_SIGNAL_READABLE | MOJO_HANDLE_SIGNAL_PEER_CLOSED,
                 MOJO_TRIGGER_CONDITION_SIGNALS_SATISFIED,
                 base::BindRepeating(&Side::OnSignal, base::Unretained(this))) == MOJO_RESULT_OK &&
             target_watcher_.Watch(
                 target_.get(), MOJO_HANDLE_SIGNAL_WRITABLE | MOJO_HANDLE_SIGNAL_PEER_CLOSED,
                 MOJO_TRIGGER_CONDITION_SIGNALS_SATISFIED,
                 base::BindRepeating(&Side::OnSignal, base::Unretained(this))) == MOJO_RESULT_OK;
    }

    void OnSignal(MojoResult, const mojo::HandleSignalsState&) {
      // One the recorder holds up goes on when the recorder says so.
      if (!for_record_) {
        Run();
      }
    }

    const raw_ptr<Relay> relay_;
    const NativeWebSocketDirection direction_;
    mojo::ScopedDataPipeConsumerHandle source_;
    mojo::ScopedDataPipeProducerHandle target_;
    // After the handles they watch, so they stop first.
    mojo::SimpleWatcher source_watcher_;
    mojo::SimpleWatcher target_watcher_;
    Pump pump_;
    bool running_ = false;
    bool waiting_ = false;
    bool for_record_ = false;
    base::WeakPtrFactory<Side> weak_factory_{this};
  };

  // The front of a direction's queue: announces a frame to the other side, or
  // records an event and passes it on.
  void Forward(const NativeWebSocketDirection direction, const Pump::Item& item) {
    NativeWebSocketCapture& capture = NativeWebSocketCapture::Get();
    const auto code = static_cast<std::uint16_t>(item.code);
    switch (item.kind) {
      case Pump::Kind::kData: {
        const auto type = static_cast<network::mojom::WebSocketMessageType>(item.type);
        if (direction == NativeWebSocketDirection::kReceived) {
          page_client_->OnDataFrame(item.last, type, item.left);
        } else if (network_socket_) {
          network_socket_->SendMessage(type, item.left);
        }
        return;
      }
      case Pump::Kind::kPageClose:
        capture.OnPageClose(request_id_, code == net::kWebSocketErrorNoStatusReceived ? 0 : code,
                            item.reason);
        if (network_socket_) {
          network_socket_->StartClosingHandshake(code, item.reason);
        }
        return;
      case Pump::Kind::kServerClose:
        capture.OnServerClose(request_id_);
        page_client_->OnClosingHandshake();
        return;
      case Pump::Kind::kDropped:
        capture.OnDropped(request_id_, item.clean, code, item.reason);
        page_client_->OnDropChannel(item.clean, code, item.reason);
        Ended(End::kDropped);
        return;
      case Pump::Kind::kEnded:
        // The page takes a pipe that closes without a drop for a failure.
        page_client_.ResetWithReason(item.code, item.reason);
        Ended(End::kFailed);
        return;
    }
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
    page_done_ = true;
    Ended(End::kFailed);
  }

  void OnNetworkClientGone(const std::uint32_t reason, const std::string& description) {
    network_client_.reset();
    received_.Push({.kind = Pump::Kind::kEnded, .code = reason, .reason = description});
  }

  void OnPageHandshakeGone(const std::uint32_t reason, const std::string&) {
    page_handshake_.reset();
    NotePageReason(reason);
    if (!established_) {
      page_done_ = true;
      network_handshake_.reset();
      Ended(End::kPageGone);
    }
  }

  void OnPageClientGone(const std::uint32_t reason, const std::string&) { NotePageReason(reason); }

  // Everything the page sent came on this pipe, so it is the one that says that
  // no more will.
  void OnPageSocketGone() {
    page_socket_.reset();
    page_done_ = true;
    if (end_ == End::kNone) {
      sent_.StopPassing();
      received_.Clear();
      network_client_.reset();
      network_socket_.reset();
      Ended(End::kPageGone);
    }
    MaybeFinish();
  }

  void NotePageReason(const std::uint32_t reason) {
    if (page_reason_ == 0) {
      page_reason_ = reason;
    }
  }

  void Ended(const End end) {
    if (end_ != End::kNone) {
      return;
    }
    end_ = end;
    last_reports_.Start(FROM_HERE, kLastReports,
                        base::BindOnce(&Relay::OnLastReportsDue, base::Unretained(this)));
    MaybeFinish();
  }

  void OnLastReportsDue() {
    overdue_ = true;
    if (!sent_.waits_for_recorder()) {
      sent_.Clear();
    }
    MaybeFinish();
  }

  void MaybeFinish() {
    if (end_ == End::kNone || finished_ || !sent_.idle() ||
        (!overdue_ && (!page_done_ || !reports_.gone()))) {
      return;
    }
    finished_ = true;
    if (end_ == End::kFailed) {
      RecordFailure();
    } else if (end_ == End::kPageGone) {
      RecordPageGone();
    }
    NativeWebSocketCapture::Get().Finish(request_id_);
    base::SequencedTaskRunner::GetCurrentDefault()->DeleteSoon(FROM_HERE, this);
  }

  // Told late, since the network service's report has what a proxy in front of
  // it keeps from the page.
  void RecordFailure() {
    NativeWebSocketCapture& capture = NativeWebSocketCapture::Get();
    if (refused_by_shields_) {
      capture.OnFailed(request_id_, NativeWebSocketCloser::kBrowser, {}, net::ERR_BLOCKED_BY_CLIENT,
                       0, "blocked_by_shields");
      return;
    }
    Failure failure = reports_.failure().value_or(failure_.value_or(Failure{}));
    // One the network service never heard of was refused in front of it.
    const bool refused = !reports_.heard();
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
        {});
  }

  void RecordPageGone() {
    NativeWebSocketCapture& capture = NativeWebSocketCapture::Get();
    if (page_reason_ == kNativeWebSocketThrottleReason) {
      capture.OnFailed(request_id_, NativeWebSocketCloser::kBrowser, {}, net::ERR_BLOCKED_BY_CLIENT,
                       0, {});
      return;
    }
    if (page_reason_ == kNativeWebSocketPageCloseReason) {
      capture.OnPageClose(request_id_, 0, {});
    }
    capture.OnPageGone(request_id_);
  }

  const std::uint64_t request_id_;
  // How the recorder names the request's header blocks; none without content.
  const std::optional<std::string> headers_id_;

  mojo::Remote<network::mojom::WebSocketHandshakeClient> page_handshake_;
  mojo::Receiver<network::mojom::WebSocketHandshakeClient> network_handshake_{this};
  Reports reports_;
  mojo::Receiver<network::mojom::WebSocket> page_socket_{this};
  mojo::Remote<network::mojom::WebSocketClient> page_client_;
  mojo::Remote<network::mojom::WebSocket> network_socket_;
  mojo::Receiver<network::mojom::WebSocketClient> network_client_{this};
  Side sent_;
  Side received_;

  bool established_ = false;
  bool refused_by_shields_ = false;
  std::optional<Failure> failure_;
  // Why the page gave up, when its renderer said so.
  std::uint32_t page_reason_ = 0;
  End end_ = End::kNone;
  // The page sends nothing any more.
  bool page_done_ = false;
  bool overdue_ = false;
  bool finished_ = false;
  base::OneShotTimer last_reports_;
};

bool RecordsFor(content::BrowserContext* const context) {
  return NativeWebSocketCapture::Get().IsEnabled() && NativeNetworkCaptureSink::Get().IsEnabled() &&
         NativeNetworkCaptureSink::Get().IsOwnedContext(context);
}

mojo::PendingRemote<network::mojom::WebSocketObserver> ObserveAttempt(
    const NativeWebSocketAttempt& attempt,
    mojo::PendingRemote<network::mojom::WebSocketHandshakeClient>& client) {
  if (!RecordsFor(attempt.context)) {
    return {};
  }
  const int factory_kind = static_cast<int>(FactoryKindOf(attempt.owner));
  const NativeFactoryScope scope = NativeFactoryScopeOf(
      attempt.context, attempt.frame, attempt.render_process_id, factory_kind, *attempt.origin);
  const NativeRequestExclusion exclusion = NativeProxyRequestExclusion(
      scope, factory_kind, attempt.url->scheme(),
      {.child_id = attempt.render_process_id,
       .request_id = static_cast<std::uint32_t>(attempt.renderer_request_id)});
  if (exclusion.exclusion_class != 0) {
    if (exclusion.counted_here) {
      NativeProbeSession::Get().NoteBrowserRequestExcluded(exclusion.exclusion_class);
    }
    return {};
  }
  const NativeWebSocketIdentity identity = IdentityOf(attempt, scope);
  network::ResourceRequest request = RequestOf(attempt);
  if (!NativeWebSocketCapture::Get().Connect(identity, request,
                                             static_cast<std::uint16_t>(std::min<std::size_t>(
                                                 attempt.requested_protocols->size(), 65535)))) {
    return {};
  }
  NativeNetworkCaptureSink::Get().AssignNetworkHeadersId(identity.request_id, request);
  // Deletes itself.
  auto* const relay = new Relay(identity.request_id, std::move(request.devtools_request_id));
  return relay->Start(client);
}

void NoteUnrecordedConnection(content::BrowserContext* const context,
                              const std::uint8_t exclusion_class) {
  if (RecordsFor(context)) {
    NativeProbeSession::Get().NoteBrowserRequestExcluded(exclusion_class);
  }
}

}  // namespace

void StartNativeWebSocketRelay() noexcept {
  SetNativeWebSocketObservers(&ObserveAttempt, &NoteUnrecordedConnection);
}

void StopNativeWebSocketRelay() noexcept {
  SetNativeWebSocketObservers(nullptr, nullptr);
}

}  // namespace reb
