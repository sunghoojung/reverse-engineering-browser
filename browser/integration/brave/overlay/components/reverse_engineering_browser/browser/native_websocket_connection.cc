// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/browser/native_websocket_connection.h"

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <optional>
#include <span>
#include <string>
#include <string_view>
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
#include "brave/components/reverse_engineering_browser/browser/native_network_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_websocket_capture.h"
#include "brave/components/reverse_engineering_browser/browser/native_websocket_pump.h"
#include "brave/components/reverse_engineering_browser/common/native_websocket.h"
#include "mojo/public/cpp/bindings/pending_receiver.h"
#include "mojo/public/cpp/bindings/pending_remote.h"
#include "mojo/public/cpp/bindings/receiver.h"
#include "mojo/public/cpp/bindings/remote.h"
#include "mojo/public/cpp/system/data_pipe.h"
#include "mojo/public/cpp/system/simple_watcher.h"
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

using Pump = NativeWebSocketPump;

// As the network service makes its own (services/network/websocket.cc).
constexpr std::uint32_t kPipeBytes = 131000;
// After an end the page closes its pipes and the network service its report.
// One that does neither ends the row without it.
constexpr base::TimeDelta kLastReports = base::Seconds(5);
// How long a page that takes nothing is not told that its connection was lost
// (Relay::AwaitReader).
constexpr base::TimeDelta kUnreadEnd = base::Seconds(5);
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
    dropped_clean_ = was_clean;
    received_.Push(
        {.kind = Pump::Kind::kDropped, .code = code, .clean = was_clean, .reason = reason});
  }

  void OnClosingHandshake() override { received_.Push({.kind = Pump::Kind::kServerClose}); }

  // network::mojom::WebSocket, from the page:
  void SendMessage(const network::mojom::WebSocketMessageType type,
                   const std::uint64_t data_length) override {
    // The network service sends nothing after a close either.
    if (page_closes_ || page_broke_protocol_) {
      return;
    }
    // Blink never sends one. The network service ends the connection for it, and
    // it is no message, so it is passed on, recorded as nothing and the last.
    page_broke_protocol_ = type == network::mojom::WebSocketMessageType::CONTINUATION;
    sent_.Push({.type = static_cast<std::uint8_t>(type), .left = data_length});
  }

  void StartReceiving() override {
    if (network_socket_) {
      network_socket_->StartReceiving();
    }
  }

  void StartClosingHandshake(const std::uint16_t code, const std::string& reason) override {
    // The network service takes one close too.
    if (page_closes_ || page_broke_protocol_) {
      return;
    }
    page_closes_ = true;
    // One byte more than the protocol allows is as wrong as all of them.
    sent_.Push({.kind = Pump::Kind::kPageClose,
                .code = code,
                .reason = reason.substr(0, kNativeWebSocketReasonBytes + 1)});
    received_.OnPageCloses();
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

    void OnRequested() override { heard_ = true; }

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
      // The end of the connection changes what the pump waits for.
      if (!waiting_ || pump_.ending()) {
        Run();
      }
    }

    void Run() {
      if (running_) {
        return;
      }
      running_ = true;
      Pump::Step step = pump_.Run();
      if (pump_.ending() && relay_->page_closes_ &&
          (step == Pump::Step::kWaitSource || step == Pump::Step::kWaitTarget)) {
        // The page asked to close, so it learns of the end as it does without a
        // relay: whatever it left unread.
        pump_.PassEvents();
        step = pump_.Run();
      }
      running_ = false;
      waiting_ = step != Pump::Step::kIdle;
      for_record_ = step == Pump::Step::kWaitRecord;
      switch (step) {
        case Pump::Step::kIdle:
          if (pump_.ending()) {
            relay_->unread_end_.Stop();
          }
          break;
        case Pump::Step::kWaitSource:
          source_watcher_.ArmOrNotify();
          break;
        case Pump::Step::kWaitTarget:
          if (pump_.ending()) {
            relay_->AwaitReader(std::exchange(put_, false));
          }
          target_watcher_.ArmOrNotify();
          break;
        case Pump::Step::kWaitRecord:
          // The recorder runs the closure Record() gave it.
          break;
        case Pump::Step::kYield:
          base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
              FROM_HERE, base::BindOnce(&Side::Run, weak_factory_.GetWeakPtr()));
          break;
      }
      if (pump_.recorded()) {
        relay_->MaybeFinish();
      }
    }

    // The page asked to close: an end that waits for it waits no longer.
    void OnPageCloses() {
      if (pump_.ending()) {
        Run();
      }
    }
    // The end is passed on, and what is in front of it is not.
    void PassEnd() {
      pump_.PassEvents();
      Run();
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
    [[nodiscard]] bool ending() const { return pump_.ending(); }
    [[nodiscard]] bool recorded() const { return pump_.recorded(); }
    [[nodiscard]] bool idle() const { return pump_.idle(); }
    [[nodiscard]] bool waits_for_recorder() const { return for_record_ && !pump_.recorded(); }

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
      put_ = true;
    }
    void CloseTarget() override {
      target_watcher_.Cancel();
      target_.reset();
    }
    void Pass(const Pump::Item& item) override { relay_->Pass(direction_, item); }
    void Note(const Pump::Item& event) override { relay_->Note(event); }
    bool Record(const Pump::Item& item,
                const bool last,
                const std::span<const std::uint8_t> bytes) override {
      if (direction_ == NativeWebSocketDirection::kSent &&
          item.type ==
              static_cast<std::uint8_t>(network::mojom::WebSocketMessageType::CONTINUATION)) {
        return true;
      }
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
    // The reader took something since AwaitReader() was last told.
    bool put_ = false;
    base::WeakPtrFactory<Side> weak_factory_{this};
  };

  // Announces a frame to the other side, or passes an event on.
  void Pass(const NativeWebSocketDirection direction, const Pump::Item& item) {
    const auto code = static_cast<std::uint16_t>(item.code);
    if (direction == NativeWebSocketDirection::kSent) {
      if (!network_socket_) {
        return;
      }
      if (item.kind == Pump::Kind::kData) {
        network_socket_->SendMessage(static_cast<network::mojom::WebSocketMessageType>(item.type),
                                     item.left);
      } else {
        network_socket_->StartClosingHandshake(code, item.reason);
      }
      return;
    }
    if (!page_client_) {
      return;
    }
    switch (item.kind) {
      case Pump::Kind::kData:
        page_client_->OnDataFrame(
            item.last, static_cast<network::mojom::WebSocketMessageType>(item.type), item.left);
        return;
      case Pump::Kind::kServerClose:
        page_client_->OnClosingHandshake();
        return;
      case Pump::Kind::kDropped:
        page_client_->OnDropChannel(item.clean, code, item.reason);
        return;
      case Pump::Kind::kEnded:
        // The page takes a pipe that closes without a drop for a failure.
        page_client_.ResetWithReason(item.code, item.reason);
        return;
      case Pump::Kind::kPageClose:
        return;
    }
  }

  // Records an event, in its place among the messages.
  void Note(const Pump::Item& event) {
    NativeWebSocketCapture& capture = NativeWebSocketCapture::Get();
    const auto code = static_cast<std::uint16_t>(event.code);
    switch (event.kind) {
      case Pump::Kind::kPageClose: {
        const SentClose sent = CloseAsSent(code, event.reason);
        capture.OnPageClose(request_id_, sent.code, sent.reason);
        return;
      }
      case Pump::Kind::kServerClose:
        capture.OnServerClose(request_id_);
        return;
      case Pump::Kind::kDropped:
        capture.OnDropped(request_id_, event.clean, code, event.reason);
        Ended(End::kDropped);
        return;
      case Pump::Kind::kEnded:
        Ended(End::kFailed);
        return;
      case Pump::Kind::kData:
        return;
    }
  }

  // The end waits behind bytes the page has no room for. A page that asked to
  // close does not get here. A close the server began waits for the page to read
  // what came before it without a relay too: net::WebSocketChannel answers it
  // only then. A lost connection does not have to, since a write finds it at
  // once, so a page that took nothing for a while is told of that one. As
  // `reads` says that it did take something, it has that while again.
  void AwaitReader(const bool reads) {
    if (!dropped_clean_ && (reads || !unread_end_.IsRunning())) {
      unread_end_.Start(FROM_HERE, kUnreadEnd,
                        base::BindOnce(&Side::PassEnd, base::Unretained(&received_)));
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

  void OnPageHandshakeGone(const std::uint32_t reason, const std::string& description) {
    page_handshake_.reset();
    NotePageReason(reason, description);
    if (!established_) {
      page_done_ = true;
      network_handshake_.reset();
      Ended(End::kPageGone);
    }
  }

  void OnPageClientGone(const std::uint32_t reason, const std::string& description) {
    page_client_gone_ = true;
    NotePageReason(reason, description);
    MaybeFinish();
  }

  // Everything the page sent came on this pipe, so it is the one that says that
  // no more will.
  void OnPageSocketGone() {
    page_socket_.reset();
    page_done_ = true;
    if (received_.ending()) {
      // The network ended the connection before the page did.
      received_.StopPassing();
    } else if (end_ == End::kNone) {
      sent_.StopPassing();
      received_.Clear();
      network_client_.reset();
      network_socket_.reset();
      Ended(End::kPageGone);
    }
    MaybeFinish();
  }

  void NotePageReason(const std::uint32_t reason, const std::string& description) {
    if (page_reason_ == 0) {
      page_reason_ = reason;
      page_error_ = description.substr(0, kPageErrorBytes);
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

  // The page closed every pipe, so it sends nothing more and has said why.
  [[nodiscard]] bool PageIsDone() const {
    return page_done_ && (!page_client_ || page_client_gone_);
  }

  // The record ends when the connection has, whether or not the page has read
  // what came before. The relay stays until the page has that too.
  void MaybeFinish() {
    if (end_ == End::kNone || deleting_) {
      return;
    }
    if (!finished_) {
      if (!sent_.recorded() || !received_.recorded()) {
        return;
      }
      RecordEnd();
      if (!overdue_ && (!PageIsDone() || !reports_.gone())) {
        return;
      }
      finished_ = true;
      NativeWebSocketCapture::Get().Finish(request_id_);
    }
    if (received_.idle()) {
      deleting_ = true;
      base::SequencedTaskRunner::GetCurrentDefault()->DeleteSoon(FROM_HERE, this);
    }
  }

  // As soon as the side that ended it has said why, so that a capture that stops
  // while the other side's last words are awaited still has the end.
  void RecordEnd() {
    if (end_recorded_) {
      return;
    }
    if (end_ == End::kFailed && (overdue_ || reports_.gone())) {
      end_recorded_ = true;
      RecordFailure();
    } else if (end_ == End::kPageGone && (overdue_ || PageIsDone())) {
      end_recorded_ = true;
      RecordPageGone();
    }
  }

  // The network service's report has what a proxy in front of it keeps from the
  // page.
  void RecordFailure() {
    NativeWebSocketCapture& capture = NativeWebSocketCapture::Get();
    if (refused_by_shields_) {
      capture.OnFailed(request_id_, NativeWebSocketCloser::kBrowser, {}, net::ERR_BLOCKED_BY_CLIENT,
                       0, "blocked_by_shields");
      return;
    }
    Failure failure = reports_.failure().value_or(failure_.value_or(Failure{}));
    // One the network service was never asked for was refused in front of it.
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
    switch (page_reason_) {
      case kNativeWebSocketThrottleReason:
        capture.OnFailed(request_id_, NativeWebSocketCloser::kBrowser, {},
                         net::ERR_BLOCKED_BY_CLIENT, 0, {});
        return;
      case kNativeWebSocketPageErrorReason:
        capture.OnFailed(request_id_, NativeWebSocketCloser::kBrowser, page_error_, net::OK, 0, {});
        return;
      case kNativeWebSocketPageCloseReason:
        if (!page_closes_) {
          capture.OnPageClose(request_id_, 0, {});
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
  // Why the page gave up, when its renderer said so, and Blink's own message.
  std::uint32_t page_reason_ = 0;
  std::string page_error_;
  // The page asked to close, or its process broke the protocol: either is the
  // last thing it says.
  bool page_closes_ = false;
  bool page_broke_protocol_ = false;
  // The server and the browser closed the connection with a closing handshake.
  bool dropped_clean_ = false;
  End end_ = End::kNone;
  // The page sends nothing any more.
  bool page_done_ = false;
  bool page_client_gone_ = false;
  bool overdue_ = false;
  bool end_recorded_ = false;
  bool finished_ = false;
  bool deleting_ = false;
  base::OneShotTimer last_reports_;
  base::OneShotTimer unread_end_;
};

}  // namespace

mojo::PendingRemote<network::mojom::WebSocketObserver> RelayNativeWebSocket(
    const std::uint64_t request_id,
    std::optional<std::string> headers_id,
    mojo::PendingRemote<network::mojom::WebSocketHandshakeClient>& client) {
  // Deletes itself.
  auto* const relay = new Relay(request_id, std::move(headers_id));
  return relay->Start(client);
}

}  // namespace reb
