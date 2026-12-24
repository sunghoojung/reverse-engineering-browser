// What browser/native_websocket_connection.cc, native_websocket_relay.cc and the
// pages and network services of their tests use of Mojo and //services/network,
// in one process and in memory. As in Chromium,
// a message arrives in a task of its own after those sent on its pipe before
// it, a closed pipe is noticed after the last of them, and a watcher is told of
// a data pipe in a task. Tasks wait for SequencedTaskRunner::RunPosted(). They
// run in the order of what caused them, unless a test sets TestPipeOrder::random.
#pragma once

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <deque>
#include <functional>
#include <iterator>
#include <list>
#include <memory>
#include <optional>
#include <random>
#include <span>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "chromium_stubs.h"

#define STACK_ALLOCATED() static_assert(true)

namespace base {
constexpr TimeDelta Seconds(std::int64_t value) {
  return {value * 1'000'000'000};
}
// Runs its task from SequencedTaskRunner::tasks, once the test clock is there.
class OneShotTimer {
 public:
  ~OneShotTimer() { Stop(); }
  void Start(const Location& from, TimeDelta delay, OnceClosure task) {
    Stop();
    task_ = std::make_shared<OnceClosure>(std::move(task));
    SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
        from,
        [this, weak = std::weak_ptr<OnceClosure>(task_)] {
          if (const auto due = weak.lock()) {
            task_.reset();
            std::move(*due).Run();
          }
        },
        delay);
  }
  void Stop() { task_.reset(); }
  bool IsRunning() const { return task_ != nullptr; }

 private:
  std::shared_ptr<OnceClosure> task_;
};
inline std::string NumberToString(int value) {
  return std::to_string(value);
}
inline std::string JoinString(const std::vector<std::string>& parts, std::string_view between) {
  std::string joined;
  for (const std::string& part : parts) {
    joined.append(joined.empty() ? "" : between).append(part);
  }
  return joined;
}
inline bool IsStringUTF8AllowingNoncharacters(std::string_view text) {
  for (std::size_t at = 0; at < text.size();) {
    const auto byte = [&](std::size_t index) {
      return index < text.size() ? static_cast<unsigned char>(text[index]) : 0U;
    };
    const unsigned first = byte(at);
    const std::size_t size = first < 0x80                     ? 1U
                             : first >= 0xc2 && first <= 0xdf ? 2U
                             : (first & 0xf0U) == 0xe0        ? 3U
                             : first >= 0xf0 && first <= 0xf4 ? 4U
                                                              : 0U;
    if (size == 0) {
      return false;
    }
    for (std::size_t next = 1; next < size; ++next) {
      if ((byte(at + next) & 0xc0U) != 0x80) {
        return false;
      }
    }
    if ((first == 0xe0 && byte(at + 1) < 0xa0) || (first == 0xed && byte(at + 1) > 0x9f) ||
        (first == 0xf0 && byte(at + 1) < 0x90) || (first == 0xf4 && byte(at + 1) > 0x8f)) {
      return false;
    }
    at += size;
  }
  return true;
}
}  // namespace base

using MojoResult = std::uint32_t;
using MojoHandleSignals = std::uint32_t;
inline constexpr MojoResult MOJO_RESULT_OK = 0;
inline constexpr MojoResult MOJO_RESULT_FAILED_PRECONDITION = 9;
inline constexpr MojoResult MOJO_RESULT_SHOULD_WAIT = 17;
inline constexpr std::uint32_t MOJO_READ_DATA_FLAG_NONE = 0;
inline constexpr std::uint32_t MOJO_BEGIN_WRITE_DATA_FLAG_NONE = 0;
inline constexpr std::uint32_t MOJO_CREATE_DATA_PIPE_FLAG_NONE = 0;
inline constexpr MojoHandleSignals MOJO_HANDLE_SIGNAL_READABLE = 1;
inline constexpr MojoHandleSignals MOJO_HANDLE_SIGNAL_WRITABLE = 2;
inline constexpr MojoHandleSignals MOJO_HANDLE_SIGNAL_PEER_CLOSED = 4;
enum MojoTriggerCondition { MOJO_TRIGGER_CONDITION_SIGNALS_SATISFIED };
struct MojoCreateDataPipeOptions {
  std::uint32_t struct_size = 0;
  std::uint32_t flags = 0;
  std::uint32_t element_num_bytes = 0;
  std::uint32_t capacity_num_bytes = 0;
};

namespace mojo {
struct HandleSignalsState {
  bool closed = false;
  bool peer_closed() const { return closed; }
};

// A pipe keeps its own order, and between two of them there is none. With
// `random` a test gets that too: tasks of different pipes run in any order, what
// a producer writes and its closing reach the consumer later and in parts, and
// free room is offered in parts.
struct TestPipeOrder {
  using Lane = std::pair<const void*, std::deque<base::OnceClosure>>;
  static inline std::mt19937* random = nullptr;
  // In the order the pipes came up, since their addresses differ between runs. A
  // list, as libstdc++ copies a pair with a deque when a vector grows.
  static inline std::list<Lane> lanes;

  static std::size_t Below(const std::size_t limit) { return random ? (*random)() % limit : 0; }
  static void Post(const void* pipe, base::OnceClosure task) {
    auto& runner = *base::SequencedTaskRunner::GetCurrentDefault();
    if (!random) {
      runner.PostTask(base::Location(), std::move(task));
      return;
    }
    auto lane = std::find_if(lanes.begin(), lanes.end(),
                             [pipe](const Lane& other) { return other.first == pipe; });
    if (lane == lanes.end()) {
      lane = lanes.emplace(lanes.end(), pipe, std::deque<base::OnceClosure>());
    }
    lane->second.push_back(std::move(task));
    runner.PostTask(base::Location(), &RunOne);
  }
  static void RunOne() {
    const auto lane = std::next(lanes.begin(), static_cast<std::ptrdiff_t>(Below(lanes.size())));
    base::OnceClosure task = std::move(lane->second.front());
    lane->second.pop_front();
    if (lane->second.empty()) {
      lanes.erase(lane);
    }
    std::move(task).Run();
  }
};

// Both ends of a data pipe. A watcher is a closure its pipe runs at a change. As
// in mojo/core/ipcz_driver/data_pipe.cc the bytes are a ring, so what either end
// is offered in one piece stops at the ring's end.
struct TestDataPipe : std::enable_shared_from_this<TestDataPipe> {
  explicit TestDataPipe(std::size_t size) : capacity(size) {}
  [[nodiscard]] std::size_t Room() const { return capacity - bytes.size() - on_way; }
  [[nodiscard]] std::size_t RoomInOnePiece() const {
    return std::min(Room(), static_cast<std::size_t>(capacity - written % capacity));
  }
  [[nodiscard]] std::size_t BytesInOnePiece() const {
    return std::min(bytes.size(), static_cast<std::size_t>(capacity - taken % capacity));
  }
  void Write(std::span<const std::uint8_t> more) {
    written += more.size();
    while (TestPipeOrder::random && !more.empty()) {
      const auto part = more.first(1 + TestPipeOrder::Below(more.size()));
      more = more.subspan(part.size());
      on_way += part.size();
      TestPipeOrder::Post(this, [pipe = shared_from_this(),
                                 part = std::vector<std::uint8_t>(part.begin(), part.end())] {
        pipe->on_way -= part.size();
        pipe->Arrive(part);
      });
    }
    if (!more.empty()) {
      Arrive(more);
    }
  }
  void Arrive(const std::span<const std::uint8_t> more) {
    bytes.insert(bytes.end(), more.begin(), more.end());
    Changed();
  }
  void Take(const std::size_t size) {
    bytes.erase(bytes.begin(), bytes.begin() + static_cast<std::ptrdiff_t>(size));
    taken += size;
    Changed();
  }
  void CloseProducer() {
    if (TestPipeOrder::random) {
      TestPipeOrder::Post(this, [pipe = shared_from_this()] {
        pipe->producer_open = false;
        pipe->Changed();
      });
      return;
    }
    producer_open = false;
    Changed();
  }
  void Changed() {
    for (const auto& watcher : std::vector(watchers)) {
      watcher.second();
    }
  }
  std::vector<std::uint8_t> bytes;
  std::size_t on_way = 0;
  std::size_t capacity;
  std::uint64_t written = 0;
  std::uint64_t taken = 0;
  bool producer_open = true;
  bool consumer_open = true;
  std::vector<std::pair<const void*, std::function<void()>>> watchers;
};

class DataPipeConsumerHandle {
 public:
  explicit DataPipeConsumerHandle(std::shared_ptr<TestDataPipe> pipe) : pipe_(std::move(pipe)) {}
  ~DataPipeConsumerHandle() {
    pipe_->consumer_open = false;
    pipe_->Changed();
  }
  MojoResult ReadData(std::uint32_t, std::span<std::uint8_t> into, std::size_t& size) {
    if (pipe_->bytes.empty()) {
      return pipe_->producer_open ? MOJO_RESULT_SHOULD_WAIT : MOJO_RESULT_FAILED_PRECONDITION;
    }
    size = std::min(into.size(), pipe_->bytes.size());
    std::copy_n(pipe_->bytes.begin(), size, into.begin());
    pipe_->Take(size);
    return MOJO_RESULT_OK;
  }
  MojoResult BeginReadData(std::uint32_t, std::span<const std::uint8_t>& buffer) {
    if (pipe_->bytes.empty()) {
      return pipe_->producer_open ? MOJO_RESULT_SHOULD_WAIT : MOJO_RESULT_FAILED_PRECONDITION;
    }
    buffer = std::span<const std::uint8_t>(pipe_->bytes).first(pipe_->BytesInOnePiece());
    return MOJO_RESULT_OK;
  }
  MojoResult EndReadData(std::size_t size) {
    pipe_->Take(size);
    return MOJO_RESULT_OK;
  }
  HandleSignalsState QuerySignalsState() const { return {.closed = !pipe_->producer_open}; }
  MojoHandleSignals Signals() const {
    return (pipe_->bytes.empty() ? 0U : MOJO_HANDLE_SIGNAL_READABLE) |
           (pipe_->producer_open ? 0U : MOJO_HANDLE_SIGNAL_PEER_CLOSED);
  }
  const std::shared_ptr<TestDataPipe>& pipe() const { return pipe_; }

 private:
  std::shared_ptr<TestDataPipe> pipe_;
};

class DataPipeProducerHandle {
 public:
  static constexpr std::size_t kNoSizeHint = 0;
  explicit DataPipeProducerHandle(std::shared_ptr<TestDataPipe> pipe) : pipe_(std::move(pipe)) {}
  ~DataPipeProducerHandle() { pipe_->CloseProducer(); }
  MojoResult BeginWriteData(std::size_t, std::uint32_t, std::span<std::uint8_t>& buffer) {
    if (!pipe_->consumer_open) {
      return MOJO_RESULT_FAILED_PRECONDITION;
    }
    room_.resize(pipe_->RoomInOnePiece());
    if (TestPipeOrder::random && !room_.empty()) {
      room_.resize(1 + TestPipeOrder::Below(room_.size()));
    }
    buffer = room_;
    return room_.empty() ? MOJO_RESULT_SHOULD_WAIT : MOJO_RESULT_OK;
  }
  MojoResult EndWriteData(std::size_t size) {
    return WriteAllData(std::span<const std::uint8_t>(room_).first(size));
  }
  MojoResult WriteAllData(std::span<const std::uint8_t> bytes) {
    if (!pipe_->consumer_open) {
      return MOJO_RESULT_FAILED_PRECONDITION;
    }
    if (bytes.size() > pipe_->Room()) {
      return MOJO_RESULT_SHOULD_WAIT;
    }
    pipe_->Write(bytes);
    return MOJO_RESULT_OK;
  }
  MojoHandleSignals Signals() const {
    return (pipe_->Room() != 0 ? MOJO_HANDLE_SIGNAL_WRITABLE : 0U) |
           (pipe_->consumer_open ? 0U : MOJO_HANDLE_SIGNAL_PEER_CLOSED);
  }
  const std::shared_ptr<TestDataPipe>& pipe() const { return pipe_; }

 private:
  std::shared_ptr<TestDataPipe> pipe_;
  std::vector<std::uint8_t> room_;
};
using ScopedDataPipeProducerHandle = std::unique_ptr<DataPipeProducerHandle>;

inline MojoResult CreateDataPipe(const MojoCreateDataPipeOptions* options,
                                 ScopedDataPipeProducerHandle& producer,
                                 ScopedDataPipeConsumerHandle& consumer) {
  const auto pipe = std::make_shared<TestDataPipe>(options->capacity_num_bytes);
  producer = std::make_unique<DataPipeProducerHandle>(pipe);
  consumer = {.id = 1, .handle = std::make_shared<DataPipeConsumerHandle>(pipe)};
  return MOJO_RESULT_OK;
}

class SimpleWatcher {
 public:
  enum class ArmingPolicy { MANUAL };
  using ReadyCallback = std::function<void(MojoResult, const HandleSignalsState&)>;
  SimpleWatcher(const base::Location&,
                ArmingPolicy,
                const std::shared_ptr<base::SequencedTaskRunner>&) {}
  ~SimpleWatcher() { Cancel(); }
  template <class Handle>
  MojoResult Watch(Handle* handle,
                   MojoHandleSignals signals,
                   MojoTriggerCondition,
                   ReadyCallback ready) {
    ready_ = std::make_shared<ReadyCallback>(std::move(ready));
    pipe_ = handle->pipe();
    satisfied_ = [handle, signals] { return (handle->Signals() & signals) != 0; };
    handle->pipe()->watchers.emplace_back(this, [this] { NotifyIfArmed(); });
    return MOJO_RESULT_OK;
  }
  void ArmOrNotify() {
    armed_ = ready_ != nullptr;
    NotifyIfArmed();
  }
  void Cancel() {
    ready_.reset();
    armed_ = false;
    if (const auto pipe = std::exchange(pipe_, {}).lock()) {
      std::erase_if(pipe->watchers, [this](const auto& watcher) { return watcher.first == this; });
    }
  }

 private:
  void NotifyIfArmed() {
    if (!armed_ || !satisfied_()) {
      return;
    }
    armed_ = false;
    TestPipeOrder::Post(this, [weak = std::weak_ptr<ReadyCallback>(ready_)] {
      if (const auto ready = weak.lock()) {
        (*ready)(MOJO_RESULT_OK, {});
      }
    });
  }
  std::shared_ptr<ReadyCallback> ready_;
  std::function<bool()> satisfied_;
  std::weak_ptr<TestDataPipe> pipe_;
  bool armed_ = false;
};

// One message pipe of an interface: what its remote sent and the receiver has
// not handled, and what either end said as it closed.
template <class T>
struct TestInterfacePipe : std::enable_shared_from_this<TestInterfacePipe<T>> {
  using GoneCallback = base::OnceCallback<void(std::uint32_t, const std::string&)>;
  struct End {
    bool open = true;
    std::uint32_t reason = 0;
    std::string description;
    // Runs when the other end is gone.
    GoneCallback peer_gone;
  };
  void Send(base::OnceCallback<void(T&)> message) {
    if (receiver.open) {
      messages.push_back(std::move(message));
      Post();
    }
  }
  void Close(End& end, std::uint32_t reason, std::string description) {
    end = {.open = false, .reason = reason, .description = std::move(description), .peer_gone = {}};
    if (&end == &receiver) {
      implementation = nullptr;
      messages.clear();
    }
    Post();
  }
  void Bind(T* target) {
    implementation = target;
    PostAll();
  }
  void PostAll() {
    for (std::size_t index = 0; index <= messages.size(); ++index) {
      Post();
    }
  }
  void Post() {
    TestPipeOrder::Post(this, [pipe = this->shared_from_this()] { pipe->Step(); });
  }
  // What a message with a reply hands to its receiver. The answer is a task at
  // the remote, unless that is gone.
  template <class... Params>
  base::OnceCallback<void(Params...)> Reply(base::OnceCallback<void(Params...)> reply) {
    struct Unanswered {
      std::shared_ptr<TestInterfacePipe> pipe;
      // Mojo's own DCHECK: a receiver that still listens has to answer.
      ~Unanswered() {
        if (pipe && pipe->receiver.open && pipe->remote.open) {
          std::abort();
        }
      }
    };
    auto pending = std::make_unique<Unanswered>(this->shared_from_this());
    return [pending = std::move(pending), reply = std::move(reply)](Params... params) mutable {
      const auto pipe = std::exchange(pending->pipe, nullptr);
      TestPipeOrder::Post(pipe.get(), [pipe, reply = std::move(reply), params...]() mutable {
        if (pipe->remote.open) {
          std::move(reply).Run(params...);
        }
      });
    };
  }
  void Step() {
    if (receiver_paused) {
      return;
    }
    if (implementation && !messages.empty()) {
      auto message = std::move(messages.front());
      messages.pop_front();
      std::move(message).Run(*implementation);
    } else if (implementation && !remote.open && receiver.peer_gone) {
      auto handler = std::move(receiver.peer_gone);
      std::move(handler).Run(remote.reason, remote.description);
    } else if (!receiver.open && remote.open && remote.peer_gone) {
      auto handler = std::move(remote.peer_gone);
      std::move(handler).Run(receiver.reason, receiver.description);
    }
  }
  std::deque<base::OnceCallback<void(T&)>> messages;
  T* implementation = nullptr;
  // Messages and the end wait.
  bool receiver_paused = false;
  End remote, receiver;
};
// The calls of an interface as messages on a pipe; one for each interface below.
template <class T>
class TestProxy;
// Interfaces that carry messages here. Other receivers are those of
// chromium_stubs.h, which only close.
template <class T>
inline constexpr bool kTestCarriesMessages = false;

template <class T>
class PendingRemote {
 public:
  using Pipe = TestInterfacePipe<T>;
  PendingRemote() = default;
  explicit PendingRemote(std::shared_ptr<Pipe> pipe) : pipe_(std::move(pipe)) {}
  PendingRemote(PendingRemote&&) = default;
  PendingRemote& operator=(PendingRemote&& other) {
    reset();
    pipe_ = std::move(other.pipe_);
    return *this;
  }
  ~PendingRemote() { reset(); }
  void reset() {
    if (const auto pipe = Take()) {
      pipe->Close(pipe->remote, 0, {});
    }
  }
  explicit operator bool() const { return pipe_ != nullptr; }
  std::shared_ptr<Pipe> Take() { return std::exchange(pipe_, nullptr); }

 private:
  std::shared_ptr<Pipe> pipe_;
};

template <class T>
  requires kTestCarriesMessages<T>
struct PendingReceiver<T> {
 public:
  using Pipe = TestInterfacePipe<T>;
  PendingReceiver() = default;
  explicit PendingReceiver(std::shared_ptr<Pipe> pipe) : pipe_(std::move(pipe)) {}
  PendingReceiver(PendingReceiver&&) = default;
  PendingReceiver& operator=(PendingReceiver&& other) {
    reset();
    pipe_ = std::move(other.pipe_);
    return *this;
  }
  ~PendingReceiver() { reset(); }
  void reset() {
    if (const auto pipe = Take()) {
      pipe->Close(pipe->receiver, 0, {});
    }
  }
  std::shared_ptr<Pipe> Take() { return std::exchange(pipe_, nullptr); }

 private:
  std::shared_ptr<Pipe> pipe_;
};

template <class T>
class Remote {
 public:
  using Pipe = TestInterfacePipe<T>;
  Remote() = default;
  explicit Remote(PendingRemote<T> pending) { Bind(std::move(pending)); }
  ~Remote() { reset(); }
  void Bind(PendingRemote<T> pending) {
    pipe_ = pending.Take();
    proxy_.pipe = pipe_;
  }
  PendingReceiver<T> BindNewPipeAndPassReceiver() {
    const auto pipe = std::make_shared<Pipe>();
    Bind(PendingRemote<T>(pipe));
    return PendingReceiver<T>(pipe);
  }
  PendingRemote<T> Unbind() {
    pipe_->remote.peer_gone = {};
    return PendingRemote<T>(std::exchange(pipe_, nullptr));
  }
  void reset() { ResetWithReason(0, {}); }
  void ResetWithReason(std::uint32_t reason, const std::string& description) {
    if (const auto pipe = std::exchange(pipe_, nullptr)) {
      pipe->Close(pipe->remote, reason, description);
    }
  }
  void set_disconnect_with_reason_handler(typename Pipe::GoneCallback handler) {
    pipe_->remote.peer_gone = std::move(handler);
    // The other end may be gone since before this one was bound.
    pipe_->Post();
  }
  void set_disconnect_handler(base::OnceClosure handler) {
    set_disconnect_with_reason_handler(
        [handler = std::move(handler)](std::uint32_t, const std::string&) mutable {
          std::move(handler).Run();
        });
  }
  explicit operator bool() const { return pipe_ != nullptr; }
  T* operator->() {
    if (!pipe_) {
      std::abort();
    }
    return &proxy_;
  }

 private:
  std::shared_ptr<Pipe> pipe_;
  TestProxy<T> proxy_;
};

template <class T>
  requires kTestCarriesMessages<T>
class Receiver<T> {
 public:
  using Pipe = TestInterfacePipe<T>;
  explicit Receiver(T* target) : target_(target) {}
  ~Receiver() { reset(); }
  void Bind(PendingReceiver<T> pending) {
    pipe_ = pending.Take();
    pipe_->Bind(target_);
  }
  PendingRemote<T> BindNewPipeAndPassRemote() {
    const auto pipe = std::make_shared<Pipe>();
    Bind(PendingReceiver<T>(pipe));
    return PendingRemote<T>(pipe);
  }
  // What was sent and not handled goes with the pipe.
  PendingReceiver<T> Unbind() {
    pipe_->implementation = nullptr;
    pipe_->receiver.peer_gone = {};
    return PendingReceiver<T>(std::exchange(pipe_, nullptr));
  }
  bool is_bound() const { return pipe_ != nullptr; }
  void Pause() { pipe_->receiver_paused = true; }
  void Resume() {
    pipe_->receiver_paused = false;
    pipe_->PostAll();
  }
  void reset() { ResetWithReason(0, {}); }
  void ResetWithReason(std::uint32_t reason, const std::string& description) {
    if (const auto pipe = std::exchange(pipe_, nullptr)) {
      pipe->receiver_paused = false;
      pipe->Close(pipe->receiver, reason, description);
    }
  }
  void set_disconnect_handler(base::OnceClosure handler) {
    set_disconnect_with_reason_handler(
        [handler = std::move(handler)](std::uint32_t, const std::string&) mutable {
          std::move(handler).Run();
        });
  }
  void set_disconnect_with_reason_handler(typename Pipe::GoneCallback handler) {
    pipe_->receiver.peer_gone = std::move(handler);
  }

 private:
  T* target_;
  std::shared_ptr<Pipe> pipe_;
};
}  // namespace mojo

namespace net {
// net/websockets/websocket_errors.h, as used.
enum WebSocketError : std::uint16_t {
  kWebSocketErrorNoStatusReceived = 1005,
  kWebSocketErrorInternalServerError = 1011,
};
}  // namespace net

namespace network::mojom {
enum class WebSocketMessageType { CONTINUATION, TEXT, BINARY };
struct WebSocketHandshakeRequest {
  std::string headers_text;
};
using WebSocketHandshakeRequestPtr = std::unique_ptr<WebSocketHandshakeRequest>;
struct WebSocketHandshakeResponse {
  std::string selected_protocol;
  std::string extensions;
};
using WebSocketHandshakeResponsePtr = std::unique_ptr<WebSocketHandshakeResponse>;

class WebSocketClient {
 public:
  virtual ~WebSocketClient() = default;
  virtual void OnDataFrame(bool fin, WebSocketMessageType type, std::uint64_t data_length) = 0;
  virtual void OnDropChannel(bool was_clean, std::uint16_t code, const std::string& reason) = 0;
  virtual void OnClosingHandshake() = 0;
};
class WebSocket {
 public:
  virtual ~WebSocket() = default;
  virtual void SendMessage(WebSocketMessageType type, std::uint64_t data_length) = 0;
  virtual void StartReceiving() = 0;
  virtual void StartClosingHandshake(std::uint16_t code, const std::string& reason) = 0;
};
class WebSocketHandshakeClient;
class WebSocketObserver;
}  // namespace network::mojom
namespace mojo {
template <>
inline constexpr bool kTestCarriesMessages<network::mojom::WebSocketClient> = true;
template <>
inline constexpr bool kTestCarriesMessages<network::mojom::WebSocket> = true;
template <>
inline constexpr bool kTestCarriesMessages<network::mojom::WebSocketObserver> = true;
template <>
inline constexpr bool kTestCarriesMessages<network::mojom::WebSocketHandshakeClient> = true;
}  // namespace mojo
namespace network::mojom {
enum class WebSocketObservedPart { kSent, kUnsent, kReceived };
struct WebSocketObservedClient {
  mojo::PendingRemote<WebSocketClient> client;
  mojo::PendingReceiver<WebSocket> calls;
  mojo_base::BigBuffer bytes;
};
using WebSocketObservedClientPtr = std::unique_ptr<WebSocketObservedClient>;
class WebSocketObserver {
 public:
  virtual ~WebSocketObserver() = default;
  virtual void OnRequested() = 0;
  virtual void OnHandshakeRequest(const std::vector<net::CookieWithAccessResult>& cookies,
                                  std::vector<HttpRawHeaderPairPtr> headers) = 0;
  virtual void OnHandshakeResponse(const std::vector<net::CookieAndLineWithAccessResult>& cookies,
                                   std::vector<HttpRawHeaderPairPtr> headers,
                                   std::int32_t http_status_code,
                                   const std::string& protocol,
                                   const net::IPEndPoint& remote_endpoint) = 0;
  virtual void OnFailed(const std::string& message,
                        std::int32_t net_error,
                        std::int32_t response_code,
                        WebSocketObservedClientPtr client) = 0;
  virtual void OnMessagePart(WebSocketObservedPart part,
                             WebSocketMessageType type,
                             bool fin,
                             mojo_base::BigBuffer bytes) = 0;
  using WaitForPartsCallback = base::OnceClosure;
  virtual void WaitForParts(WaitForPartsCallback done) = 0;
  virtual void OnClientClose(std::uint16_t code, const std::string& reason) = 0;
  virtual void OnServerClose() = 0;
  virtual void OnDropped(bool was_clean,
                         std::uint16_t code,
                         const std::string& reason,
                         WebSocketObservedClientPtr client) = 0;
  virtual void OnClientGone(std::uint32_t reason,
                            const std::string& description,
                            WebSocketObservedClientPtr client) = 0;
  virtual void OnMessageWireSizes(bool sent, const std::vector<std::uint64_t>& payload_bytes) = 0;
  virtual void OnPingOrPong(std::uint64_t count) = 0;
};
class WebSocketHandshakeClient {
 public:
  virtual ~WebSocketHandshakeClient() = default;
  virtual void OnOpeningHandshakeStarted(WebSocketHandshakeRequestPtr request) = 0;
  virtual void OnFailure(const std::string& message,
                         std::int32_t net_error,
                         std::int32_t response_code) = 0;
  virtual void OnConnectionEstablished(mojo::PendingRemote<WebSocket> socket,
                                       mojo::PendingReceiver<WebSocketClient> client_receiver,
                                       WebSocketHandshakeResponsePtr response,
                                       mojo::ScopedDataPipeConsumerHandle readable,
                                       mojo::ScopedDataPipeProducerHandle writable) = 0;
};
}  // namespace network::mojom

namespace mojo {
template <class T>
struct TestProxyBase : T {
  // Moves the arguments into a message that makes the same call.
  template <class... Params, class... Args>
  void Call(void (T::*method)(Params...), Args... args) {
    pipe->Send([method, ... bound = std::move(args)](T& target) mutable {
      (target.*method)(std::move(bound)...);
    });
  }
  std::shared_ptr<TestInterfacePipe<T>> pipe;
};
using network::mojom::WebSocketMessageType;
template <>
class TestProxy<network::mojom::WebSocketClient> final
    : public TestProxyBase<network::mojom::WebSocketClient> {
  using I = network::mojom::WebSocketClient;
  void OnDataFrame(bool fin, WebSocketMessageType type, std::uint64_t length) override {
    Call(&I::OnDataFrame, fin, type, length);
  }
  void OnDropChannel(bool clean, std::uint16_t code, const std::string& reason) override {
    Call(&I::OnDropChannel, clean, code, reason);
  }
  void OnClosingHandshake() override { Call(&I::OnClosingHandshake); }
};
template <>
class TestProxy<network::mojom::WebSocket> final : public TestProxyBase<network::mojom::WebSocket> {
  using I = network::mojom::WebSocket;
  void SendMessage(WebSocketMessageType type, std::uint64_t length) override {
    Call(&I::SendMessage, type, length);
  }
  void StartReceiving() override { Call(&I::StartReceiving); }
  void StartClosingHandshake(std::uint16_t code, const std::string& reason) override {
    Call(&I::StartClosingHandshake, code, reason);
  }
};
template <>
class TestProxy<network::mojom::WebSocketObserver> final
    : public TestProxyBase<network::mojom::WebSocketObserver> {
  using I = network::mojom::WebSocketObserver;
  using Headers = std::vector<network::mojom::HttpRawHeaderPairPtr>;
  void OnRequested() override { Call(&I::OnRequested); }
  void OnHandshakeRequest(const std::vector<net::CookieWithAccessResult>& cookies,
                          Headers headers) override {
    Call(&I::OnHandshakeRequest, cookies, std::move(headers));
  }
  void OnHandshakeResponse(const std::vector<net::CookieAndLineWithAccessResult>& cookies,
                           Headers headers,
                           std::int32_t status,
                           const std::string& protocol,
                           const net::IPEndPoint& endpoint) override {
    Call(&I::OnHandshakeResponse, cookies, std::move(headers), status, protocol, endpoint);
  }
  using Client = network::mojom::WebSocketObservedClientPtr;
  void OnFailed(const std::string& message,
                std::int32_t error,
                std::int32_t code,
                Client client) override {
    Call(&I::OnFailed, message, error, code, std::move(client));
  }
  void OnMessagePart(network::mojom::WebSocketObservedPart part,
                     WebSocketMessageType type,
                     bool fin,
                     mojo_base::BigBuffer bytes) override {
    Call(&I::OnMessagePart, part, type, fin, std::move(bytes));
  }
  void WaitForParts(I::WaitForPartsCallback done) override {
    Call(&I::WaitForParts, pipe->Reply(std::move(done)));
  }
  void OnClientClose(std::uint16_t code, const std::string& reason) override {
    Call(&I::OnClientClose, code, reason);
  }
  void OnServerClose() override { Call(&I::OnServerClose); }
  void OnDropped(bool clean,
                 std::uint16_t code,
                 const std::string& reason,
                 Client client) override {
    Call(&I::OnDropped, clean, code, reason, std::move(client));
  }
  void OnClientGone(std::uint32_t reason, const std::string& text, Client client) override {
    Call(&I::OnClientGone, reason, text, std::move(client));
  }
  void OnMessageWireSizes(bool sent, const std::vector<std::uint64_t>& sizes) override {
    Call(&I::OnMessageWireSizes, sent, sizes);
  }
  void OnPingOrPong(std::uint64_t count) override { Call(&I::OnPingOrPong, count); }
};
template <>
class TestProxy<network::mojom::WebSocketHandshakeClient> final
    : public TestProxyBase<network::mojom::WebSocketHandshakeClient> {
  using I = network::mojom::WebSocketHandshakeClient;
  void OnOpeningHandshakeStarted(network::mojom::WebSocketHandshakeRequestPtr request) override {
    Call(&I::OnOpeningHandshakeStarted, std::move(request));
  }
  void OnFailure(const std::string& message, std::int32_t error, std::int32_t code) override {
    Call(&I::OnFailure, message, error, code);
  }
  void OnConnectionEstablished(PendingRemote<network::mojom::WebSocket> socket,
                               PendingReceiver<network::mojom::WebSocketClient> client,
                               network::mojom::WebSocketHandshakeResponsePtr response,
                               ScopedDataPipeConsumerHandle readable,
                               ScopedDataPipeProducerHandle writable) override {
    Call(&I::OnConnectionEstablished, std::move(socket), std::move(client), std::move(response),
         std::move(readable), std::move(writable));
  }
};
}  // namespace mojo
