// Only platform and I/O boundaries are substituted. Both capture sinks and the
// event queue are compiled unchanged. This is not a V8/Blink or Mojo runtime test.
#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <new>
#include <span>
#include <string>
#include <utility>
#include <vector>

#include "brave/components/reverse_engineering_browser/common/native_artifact_header.h"
#include "brave/components/reverse_engineering_browser/common/native_artifact_memory_pool.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"
#include "network_request_body_stub.h"
#include "once_callback_stub.h"

#define COMPONENT_EXPORT(component)
#define UNSAFE_BUFFERS(...) __VA_ARGS__

#ifndef GUARDED_BY
#define GUARDED_BY(x)
#endif

template <class T>
using scoped_refptr = std::shared_ptr<T>;

namespace base {
using OnceClosure = OnceCallback<void()>;
// The pipeline is single-threaded; the stream's lock discipline is unchanged.
class Lock {};
class AutoLock {
 public:
  explicit AutoLock(Lock&) {}
};
template <class T>
class NoDestructor {
 public:
  NoDestructor() { ::new (static_cast<void*>(storage_.data())) T; }
  T& operator*() { return *std::launder(reinterpret_cast<T*>(storage_.data())); }

 private:
  alignas(T) std::array<std::byte, sizeof(T)> storage_;
};
inline std::int64_t test_now_ns = 100;
inline int test_process_id = 101;
struct TestDelta {
  std::int64_t InNanoseconds() const { return test_now_ns; }
};
struct TimeTicks {
  static TimeTicks Now() { return {}; }
  TestDelta since_origin() const { return {}; }
};
inline int GetCurrentProcId() {
  return test_process_id;
}
struct UniqueProcId {
  int value = 0;
  int GetUnsafeValue() const { return value; }
};
inline UniqueProcId GetUniqueIdForProcess() {
  return {GetCurrentProcId()};
}
struct TestThreadId {
  int raw() const { return 1; }
};
struct TimeDelta {
  std::int64_t ns = 0;
};
inline TimeDelta Nanoseconds(std::int64_t value) {
  return {value};
}
inline TimeDelta Milliseconds(std::int64_t value) {
  return {value * 1'000'000};
}
struct PlatformThread {
  static TestThreadId CurrentId() { return {}; }
  // Only a complete recording waits, which this pipeline never starts.
  static void Sleep(TimeDelta) {}
};
// Bindings in this pipeline are never run; any callback type accepts one.
struct NullResult {
  template <class T>
  operator T() const {
    return T{};
  }
};
struct NullBinding {
  template <class... Args>
  NullResult operator()(Args&&...) const {
    return {};
  }
};
template <class... Args>
NullBinding BindOnce(Args&&...) {
  return {};
}
template <class... Args>
NullBinding BindRepeating(Args&&...) {
  return {};
}
template <class Container>
std::span<const std::uint8_t> as_byte_span(const Container& container) {
  return {reinterpret_cast<const std::uint8_t*>(container.data()), container.size()};
}
template <class T>
T* Unretained(T* value) {
  return value;
}
class WritableSharedMemoryMapping {
 public:
  bool IsValid() const { return false; }
  std::size_t size() const { return 0; }
  void* memory() const { return nullptr; }
};
class UnsafeSharedMemoryRegion {
 public:
  bool IsValid() const { return false; }
  std::size_t GetSize() const { return 0; }
  WritableSharedMemoryMapping Map() const { return {}; }
};
template <class T>
class ThreadLocalOwnedPointer {
 public:
  T* Get() { return value_.get(); }
  void Set(std::unique_ptr<T> value) { value_ = std::move(value); }

 private:
  inline static thread_local std::unique_ptr<T> value_;
};
struct Location {};
enum class TaskPriority { USER_VISIBLE };
enum class TaskShutdownBehavior { SKIP_ON_SHUTDOWN };
struct TaskTraits {
  TaskTraits(TaskPriority, TaskShutdownBehavior) {}
};
// This pipeline carries no request content.
struct ThreadPool {
  template <class Task, class Reply>
  static bool PostTaskAndReplyWithResult(const Location&, const TaskTraits&, Task&&, Reply&&) {
    return false;
  }
};
// This pipeline never reaches session expiry, and its artifacts fit the
// in-flight pool, so no task is ever posted.
struct SequencedTaskRunner {
  static bool HasCurrentDefault() { return false; }
  static const std::shared_ptr<SequencedTaskRunner>& GetCurrentDefault() {
    static const std::shared_ptr<SequencedTaskRunner> runner(new SequencedTaskRunner,
                                                             [](SequencedTaskRunner*) {});
    return runner;
  }
  template <class Task>
  void PostDelayedTask(const Location&, Task&&, TimeDelta) {}
  bool PostTask(const Location&, OnceClosure) { return false; }
};
}  // namespace base
#define FROM_HERE ::base::Location()

namespace mojo_base {
class BigBuffer {
 public:
  explicit BigBuffer(std::span<const std::uint8_t> bytes) : bytes_(bytes.begin(), bytes.end()) {}
  std::size_t size() const { return bytes_.size(); }
  const std::uint8_t* data() const { return bytes_.data(); }
  auto begin() const { return bytes_.begin(); }
  auto end() const { return bytes_.end(); }

 private:
  std::vector<std::uint8_t> bytes_;
};
}  // namespace mojo_base
namespace mojo {
struct ScopedDataPipeConsumerHandle {
  bool is_valid() const { return false; }
};
template <class T>
class PendingRemote {
 public:
  bool is_valid() const { return false; }
};
template <class T>
class SharedRemote {
 public:
  bool is_bound() const { return false; }
  explicit operator bool() const { return false; }
};
template <class T>
class Receiver {
 public:
  explicit Receiver(T*) {}
  PendingRemote<T> BindNewPipeAndPassRemote() { return {}; }
};
}  // namespace mojo

class GURL {
 public:
  const std::string& spec() const { return value_; }

 private:
  std::string value_;
};
namespace net {
enum Error { OK = 0, ERR_ABORTED = -3 };
}  // namespace net

namespace network {
struct ResourceRequest {
  int resource_type = 0;
  GURL url;
  std::shared_ptr<ResourceRequestBody> request_body;
};
namespace mojom {
class URLResponseHead {
 public:
  std::string mime_type;
  std::int64_t content_length = 0;
};
}  // namespace mojom
}  // namespace network

namespace reb {
namespace mojom {
class NativeProbeHost {};
class NativeProbeClient {
 public:
  virtual ~NativeProbeClient() = default;
  virtual void Configure(std::uint64_t,
                         std::uint64_t,
                         std::uint64_t,
                         bool,
                         base::UnsafeSharedMemoryRegion,
                         std::uint64_t) = 0;
  virtual void Disable() = 0;
};
}  // namespace mojom
enum class NativeArtifactTransferOp : std::uint8_t { kWhole, kOpen, kStream };
struct NativeArtifactTransfer final {
  NativeArtifactTransferOp op = NativeArtifactTransferOp::kWhole;
  NativeArtifactHeader header;
  std::string url;
  std::string mime_type;
  std::vector<std::uint8_t> content;
  NativeArtifactStreamFrame frame;
  NativeArtifactReservation reservation;
};
class NativeArtifactSocketClient {
 public:
  static NativeArtifactSocketClient& Get() {
    static NativeArtifactSocketClient value;
    return value;
  }
  bool IsConnected() const { return connected; }
  bool Enqueue(std::unique_ptr<NativeArtifactTransfer> transfer) noexcept {
    if (!connected || reject_next) {
      reject_next = false;
      return false;
    }
    transfers.push_back(std::move(transfer));
    return true;
  }
  bool connected = true;
  bool reject_next = false;
  std::vector<std::unique_ptr<NativeArtifactTransfer>> transfers;
};
enum class NativeArtifactBodyEnd : std::uint8_t { kSourceClosed, kSourceFailed, kTargetClosed };
// This pipeline carries no response bodies.
inline constexpr std::int64_t kNativeCompletionWaitNs = 10'000'000'000;
class NativeResponseBodyCapture {
 public:
  static NativeResponseBodyCapture& Get() {
    static NativeResponseBodyCapture value;
    return value;
  }
  template <class... Args>
  void Configure(Args&&...) {}
  template <class Request, class Head>
  mojo::ScopedDataPipeConsumerHandle MaybeCapture(std::uint64_t,
                                                  const Request&,
                                                  const Head&,
                                                  mojo::ScopedDataPipeConsumerHandle body) {
    return body;
  }
  bool IsOpen(std::uint64_t, std::uint64_t) const { return false; }
  void OnTransferCompleted(std::uint64_t, bool) {}
  bool OnStreamRefused(std::uint64_t, NativeArtifactReceiveStatus) { return false; }
  void Flush() {}
};
// Nor any WebSocket.
class NativeWebSocketCapture {
 public:
  static NativeWebSocketCapture& Get() {
    static NativeWebSocketCapture value;
    return value;
  }
  void OnTransferCompleted(std::uint64_t, bool) {}
  bool OnStreamRefused(std::uint64_t, NativeArtifactReceiveStatus) { return false; }
  void Flush() {}
};
// This pipeline carries no header blocks and no deferred request bodies; the
// real network sink runs against the artifact sink in tools/check-native-artifact-capture.py.
class NativeNetworkCaptureSink {
 public:
  static NativeNetworkCaptureSink& Get() {
    static NativeNetworkCaptureSink value;
    return value;
  }
  void FlushDeferredBodies() {}
  void HeaderBlockSettled(std::uint64_t, bool) {}
  void WorkerAnswerClosed(std::uint64_t) {}
};
class NativeArtifactBodyTee {
 public:
  static mojo::ScopedDataPipeConsumerHandle Create(mojo::ScopedDataPipeConsumerHandle body,
                                                   base::NullBinding,
                                                   base::NullBinding,
                                                   bool& started) {
    started = false;
    return body;
  }
};
class NativeProbeSession {
 public:
  static NativeProbeSession& Get() {
    static NativeProbeSession value;
    return value;
  }
  std::uint64_t NextBrowserSequence() { return next_++; }
  // This pipeline carries no Canvas images.
  bool capture_canvas_images() const { return false; }
  // Nor stack script or compiled script source, which need the content
  // capture opt-in.
  bool capture_request_content() const { return false; }

 private:
  std::uint64_t next_ = 1;
};
}  // namespace reb
