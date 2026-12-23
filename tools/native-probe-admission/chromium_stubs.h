// Test-only Chromium/Mojo boundaries. The sink, transport and queue under test
// are compiled from the real overlay sources, without replacing their logic.
#pragma once

#include <fcntl.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/uio.h>
#include <unistd.h>

#include <atomic>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <functional>
#include <iostream>
#include <memory>
#include <mutex>
#include <new>
#include <optional>
#include <span>
#include <string>
#include <string_view>
#include <thread>
#include <utility>
#include <vector>

#define COMPONENT_EXPORT(component)
#define GUARDED_BY(lock)
#define EXCLUSIVE_LOCKS_REQUIRED(...)
#define UNSAFE_BUFFERS(...) __VA_ARGS__
#if defined(__has_cpp_attribute) && __has_cpp_attribute(clang::lifetimebound)
#define REB_STUB_LIFETIME_BOUND [[clang::lifetimebound]]
#else
#define REB_STUB_LIFETIME_BOUND
#endif

// Chromium's scoped_refptr is in no namespace. A task runner here is one object
// that lives as long as the process, so a plain pointer stands for it.
template <class T>
using scoped_refptr = T*;

namespace base {
inline std::atomic<std::int64_t> test_now_ns{100};
inline std::atomic<unsigned> test_clock_reads{0};
struct TestDelta {
  std::int64_t InNanoseconds() const { return test_now_ns.load(); }
};
struct TimeTicks {
  // Milliseconds past a clock that stands still, for the relay's retry gate.
  std::int64_t milliseconds = 0;
  static TimeTicks Now() {
    ++test_clock_reads;
    return {};
  }
  TestDelta since_origin() const { return {}; }
  friend bool operator<(const TimeTicks& left, const TimeTicks& right) {
    return left.milliseconds < right.milliseconds;
  }
};
inline int GetCurrentProcId() {
  return 1;
}
struct TimeDelta {
  std::int64_t milliseconds = 0;
  constexpr std::int64_t InMilliseconds() const { return milliseconds; }
};
constexpr TimeDelta Milliseconds(const std::int64_t value) {
  return {value};
}
// Rounded up: a task never runs before its time.
// The exact value stays readable for a test that keeps nanoseconds.
inline std::atomic<std::int64_t> test_nanoseconds{0};
inline thread_local std::int64_t test_thread_nanoseconds{0};
inline TimeDelta Nanoseconds(const std::int64_t value) {
  test_nanoseconds = value;
  test_thread_nanoseconds = value;
  return {(value + 999'999) / 1'000'000};
}
// A thread's id is 1 unless a test says otherwise, so one test can play both
// the thread that handles the browser's answers and the threads that compile.
inline thread_local int test_thread_id = 1;
struct TestThreadId {
  int raw() const { return test_thread_id; }
};
// A test may make sleeping virtual, so a wait the sink measures on its own clock
// costs no wall time and a slow runner cannot change what it proves. The clock
// still moves on by what was slept, `test_sleep_hook` runs on the sleeping
// thread after each sleep (a test's way to do something "while the thread
// waits", at a clock reading instead of a wall-clock one), and a thread that
// sleeps the clock past `test_sleep_limit_ns` stops the run: a wait that never
// ends fails the test instead of hanging it.
inline std::atomic<bool> test_sleep_virtual{false};
inline std::atomic<std::int64_t> test_sleep_limit_ns{0};
inline std::function<void()> test_sleep_hook;
struct PlatformThread {
  static TestThreadId CurrentId() { return {}; }
  // The test clock is fixed, so a sleeping thread moves it on by what it slept.
  static void Sleep(TimeDelta delay) {
    if (!test_sleep_virtual.load()) {
      std::this_thread::sleep_for(std::chrono::milliseconds(delay.InMilliseconds()));
    }
    const std::int64_t now = test_now_ns.fetch_add(delay.InMilliseconds() * 1'000'000) +
                             delay.InMilliseconds() * 1'000'000;
    const std::int64_t limit = test_sleep_limit_ns.load();
    if (limit != 0 && now > limit) {
      std::cerr << "a thread slept past the fake clock's limit: a wait that never ends\n";
      std::abort();
    }
    if (test_sleep_hook) {
      test_sleep_hook();
    }
  }
};
class WritableSharedMemoryMapping {
 public:
  WritableSharedMemoryMapping(void* data, std::size_t size) : data_(data), size_(size) {}
  bool IsValid() const { return data_ != nullptr; }
  std::size_t size() const { return size_; }
  void* memory() const { return data_; }

 private:
  void* data_;
  std::size_t size_;
};
class UnsafeSharedMemoryRegion {
 public:
  UnsafeSharedMemoryRegion(void* data, std::size_t size) : data_(data), size_(size) {}
  bool IsValid() const { return data_ != nullptr; }
  std::size_t GetSize() const { return size_; }
  WritableSharedMemoryMapping Map() const { return {data_, size_}; }

 private:
  void* data_;
  std::size_t size_;
};
template <class T>
class NoDestructor {
 public:
  NoDestructor() { new (storage_) T; }
  T& operator*() { return *reinterpret_cast<T*>(storage_); }

 private:
  alignas(T) std::byte storage_[sizeof(T)];
};
template <class T>
class ThreadLocalOwnedPointer {
 public:
  T* Get() { return value_.get(); }
  void Set(std::unique_ptr<T> value) { value_ = std::move(value); }

 private:
  inline static thread_local std::unique_ptr<T> value_;
};
// What the recording relay and its local IPC client take from Chromium.
#define BUILDFLAG(flag) (BUILDFLAG_INTERNAL_##flag())
#define BUILDFLAG_INTERNAL_IS_POSIX() (1)
#define LOG(severity) std::cerr
class ScopedFD final {
 public:
  ScopedFD() = default;
  explicit ScopedFD(const int descriptor) : descriptor_(descriptor) {}
  ScopedFD(ScopedFD&& other) noexcept : descriptor_(std::exchange(other.descriptor_, -1)) {}
  ScopedFD& operator=(ScopedFD&& other) noexcept {
    if (this != &other) {
      reset();
      descriptor_ = std::exchange(other.descriptor_, -1);
    }
    return *this;
  }
  ~ScopedFD() { reset(); }
  int get() const { return descriptor_; }
  int release() { return std::exchange(descriptor_, -1); }
  void reset() {
    if (descriptor_ >= 0) {
      ::close(descriptor_);
      descriptor_ = -1;
    }
  }

 private:
  int descriptor_ = -1;
};
using std::span;
template <class T>
std::span<const std::uint8_t> byte_span_from_ref(const T& value) {
  return {reinterpret_cast<const std::uint8_t*>(&value), sizeof(T)};
}
template <class T>
std::span<std::uint8_t> byte_span_from_ref(T& value) {
  return {reinterpret_cast<std::uint8_t*>(&value), sizeof(T)};
}
class FilePath {
 public:
  FilePath() = default;
  explicit FilePath(std::string value) : value_(std::move(value)) {}
  const std::string& value() const { return value_; }

 private:
  std::string value_;
};
// The switches of the browser process, set by the test.
class CommandLine {
 public:
  static CommandLine* ForCurrentProcess() {
    static CommandLine line;
    return &line;
  }
  void Set(std::vector<std::pair<std::string, std::string>> switches) {
    switches_ = std::move(switches);
  }
  bool HasSwitch(const std::string_view name) const {
    for (const auto& entry : switches_) {
      if (entry.first == name) {
        return true;
      }
    }
    return false;
  }
  std::string GetSwitchValueASCII(const std::string_view name) const {
    for (const auto& entry : switches_) {
      if (entry.first == name) {
        return entry.second;
      }
    }
    return {};
  }
  FilePath GetSwitchValuePath(const std::string_view name) const {
    return FilePath(GetSwitchValueASCII(name));
  }

 private:
  std::vector<std::pair<std::string, std::string>> switches_;
};
// Receives into `buffer` and appends the descriptors that came with it.
struct UnixDomainSocket {
  static ::ssize_t RecvMsg(const int descriptor,
                           std::span<std::uint8_t> buffer,
                           std::vector<ScopedFD>* fds) {
    ::iovec vector{buffer.data(), buffer.size()};
    alignas(::cmsghdr) char control[CMSG_SPACE(sizeof(int) * 16)];
    ::msghdr message{};
    message.msg_iov = &vector;
    message.msg_iovlen = 1;
    message.msg_control = control;
    message.msg_controllen = sizeof(control);
    const ::ssize_t count = ::recvmsg(descriptor, &message, 0);
    if (count < 0) {
      return count;
    }
    for (::cmsghdr* header = CMSG_FIRSTHDR(&message); header != nullptr;
         header = CMSG_NXTHDR(&message, header)) {
      if (header->cmsg_level == SOL_SOCKET && header->cmsg_type == SCM_RIGHTS) {
        const std::size_t bytes = header->cmsg_len - CMSG_LEN(0);
        for (std::size_t offset = 0; offset + sizeof(int) <= bytes; offset += sizeof(int)) {
          int received = -1;
          std::memcpy(&received, CMSG_DATA(header) + offset, sizeof(int));
          fds->emplace_back(received);
        }
      }
    }
    return count;
  }
};
// A file descriptor and its mapping, as Chromium's base::File and
// base::MemoryMappedFile give them to the recording sink: the descriptor
// arrives over Mojo, is mapped read and write and shared with the recorder.
class File {
 public:
  File() = default;
  explicit File(const int descriptor) : descriptor_(descriptor) {}
  explicit File(ScopedFD descriptor) : descriptor_(descriptor.release()) {}
  File(File&& other) noexcept : descriptor_(std::exchange(other.descriptor_, -1)) {}
  File& operator=(File&& other) noexcept {
    if (this != &other) {
      Close();
      descriptor_ = std::exchange(other.descriptor_, -1);
    }
    return *this;
  }
  ~File() { Close(); }
  bool IsValid() const { return descriptor_ >= 0; }
  int GetPlatformFile() const { return descriptor_; }

 private:
  void Close() {
    if (descriptor_ >= 0) {
      ::close(descriptor_);
      descriptor_ = -1;
    }
  }
  int descriptor_ = -1;
};
class MemoryMappedFile {
 public:
  enum Access { READ_ONLY, READ_WRITE };
  MemoryMappedFile() = default;
  MemoryMappedFile(const MemoryMappedFile&) = delete;
  MemoryMappedFile& operator=(const MemoryMappedFile&) = delete;
  ~MemoryMappedFile() {
    if (data_ != nullptr) {
      ::munmap(data_, length_);
    }
  }
  bool Initialize(File file, const Access access) {
    struct stat info {};
    if (!file.IsValid() || ::fstat(file.GetPlatformFile(), &info) != 0 || info.st_size <= 0) {
      return false;
    }
    void* const base = ::mmap(nullptr, static_cast<std::size_t>(info.st_size),
                              access == READ_WRITE ? PROT_READ | PROT_WRITE : PROT_READ, MAP_SHARED,
                              file.GetPlatformFile(), 0);
    if (base == MAP_FAILED) {
      return false;
    }
    data_ = static_cast<std::uint8_t*>(base);
    length_ = static_cast<std::size_t>(info.st_size);
    return true;
  }
  bool IsValid() const { return data_ != nullptr; }
  std::uint8_t* data() { return data_; }
  std::size_t length() const { return length_; }

 private:
  std::uint8_t* data_ = nullptr;
  std::size_t length_ = 0;
};
struct Location {};
#define FROM_HERE ::base::Location()
using OnceClosure = std::function<void()>;
// A thread's posted tasks wait until the test runs them, as they would wait
// for the task that posted them to end.
inline thread_local std::vector<OnceClosure> test_posted_tasks;
inline thread_local bool test_has_task_runner = true;
struct SequencedTaskRunner {
  static bool HasCurrentDefault() { return test_has_task_runner; }
  static SequencedTaskRunner* GetCurrentDefault() {
    static SequencedTaskRunner runner;
    return &runner;
  }
  void PostTask(Location, OnceClosure task) { test_posted_tasks.push_back(std::move(task)); }
};
// The renderer's threads each have their own runner, so the test's is both.
using SingleThreadTaskRunner = SequencedTaskRunner;
inline void RunPostedTasks() {
  auto tasks = std::move(test_posted_tasks);
  test_posted_tasks.clear();
  for (auto& task : tasks)
    task();
}
constexpr TimeDelta Seconds(const std::int64_t value) {
  return {value * 1000};
}
inline TimeTicks operator+(TimeTicks ticks, const TimeDelta delta) {
  ticks.milliseconds += delta.milliseconds;
  return ticks;
}
// The process's IO thread: its delayed tasks wait until the test runs them, on
// the thread that runs them, whatever the posting thread is doing.
struct TestIoTaskRunner {
  inline static std::mutex lock;
  struct Task {
    std::int64_t delay_ms;
    // In exact nanoseconds: the delay was made on this thread just before.
    std::int64_t due_ns;
    OnceClosure run;
  };
  inline static std::vector<Task> tasks;
  const TestIoTaskRunner* operator->() const { return this; }
  bool PostTask(Location where, OnceClosure task) const {
    return PostDelayedTask(where, std::move(task), Nanoseconds(0));
  }
  bool PostDelayedTask(Location, OnceClosure task, const TimeDelta delay) const {
    const std::lock_guard<std::mutex> hold(lock);
    tasks.push_back(
        {delay.InMilliseconds(), test_now_ns.load() + test_thread_nanoseconds, std::move(task)});
    return true;
  }
};
// Runs every task, or those whose time has come. Returns the delay of each.
inline std::vector<std::int64_t> RunIoTasks(const bool only_due = false) {
  std::vector<TestIoTaskRunner::Task> due;
  {
    const std::lock_guard<std::mutex> hold(TestIoTaskRunner::lock);
    auto& tasks = TestIoTaskRunner::tasks;
    const auto waiting = std::stable_partition(tasks.begin(), tasks.end(), [&](const auto& task) {
      return only_due && task.due_ns > test_now_ns.load();
    });
    due.assign(std::make_move_iterator(waiting), std::make_move_iterator(tasks.end()));
    tasks.erase(waiting, tasks.end());
  }
  std::vector<std::int64_t> delays;
  for (auto& task : due) {
    delays.push_back(task.delay_ms);
    task.run();
  }
  return delays;
}
// Becomes the callback of whatever it is given to: a closure, or an answer that
// takes arguments.
template <class... Args>
auto BindOnce(Args&&... args) {
  return std::bind_front(std::forward<Args>(args)...);
}
template <class T>
T* Unretained(T* value) {
  return value;
}
class Lock {
 public:
  void Acquire() { mutex_.lock(); }
  void Release() { mutex_.unlock(); }
  [[nodiscard]] bool Try() { return mutex_.try_lock(); }

 private:
  std::mutex mutex_;
};
class AutoLock {
 public:
  explicit AutoLock(Lock& lock) : lock_(lock) { lock_.Acquire(); }
  ~AutoLock() { lock_.Release(); }

 private:
  Lock& lock_;
};
class AutoTryLock {
 public:
  explicit AutoTryLock(Lock& lock) : lock_(lock), acquired_(lock.Try()) {}
  ~AutoTryLock() {
    if (acquired_) {
      lock_.Release();
    }
  }
  [[nodiscard]] bool is_acquired() const { return acquired_; }

 private:
  Lock& lock_;
  const bool acquired_;
};
// The thread pool the relay writes its status file on: the task waits in the
// posting thread's queue until the test runs it with RunPostedTasks, which is
// when a pool thread would have run it.
struct MayBlockTrait {};
inline MayBlockTrait MayBlock() {
  return {};
}
enum class TaskShutdownBehavior { CONTINUE_ON_SHUTDOWN, SKIP_ON_SHUTDOWN, BLOCK_SHUTDOWN };
struct TaskTraits {
  template <class... Traits>
  TaskTraits(Traits...) {}
};
struct ThreadPool {
  static scoped_refptr<SequencedTaskRunner> CreateSequencedTaskRunner(const TaskTraits&) {
    return SequencedTaskRunner::GetCurrentDefault();
  }
};
// Writes the file whole or not at all, as Chromium's does.
struct ImportantFileWriter {
  static bool WriteFileAtomically(const FilePath& path,
                                  const std::string_view data,
                                  const std::string_view = {}) {
    const std::string temporary = path.value() + ".tmp";
    const int descriptor = ::open(temporary.c_str(), O_WRONLY | O_CREAT | O_TRUNC, 0600);
    if (descriptor < 0) {
      return false;
    }
    std::size_t done = 0;
    while (done < data.size()) {
      const ::ssize_t count = ::write(descriptor, data.data() + done, data.size() - done);
      if (count <= 0) {
        ::close(descriptor);
        return false;
      }
      done += static_cast<std::size_t>(count);
    }
    ::close(descriptor);
    return ::rename(temporary.c_str(), path.value().c_str()) == 0;
  }
};
struct UnguessableToken {
  std::uint64_t high = 1;
  std::uint64_t low = 2;
  std::uint64_t GetHighForSerialization() const { return high; }
  std::uint64_t GetLowForSerialization() const { return low; }
};
}  // namespace base

namespace mojo_base {
struct BigBuffer {
  enum class StorageType { kBytes, kSharedMemory, kInvalidBuffer };
  explicit BigBuffer(std::span<const std::uint8_t> content)
      : bytes(content.begin(), content.end()) {}
  // Converts like the real BigBuffer, so tests pass record vectors directly.
  BigBuffer(const std::vector<std::uint8_t>& content) : bytes(content) {}
  BigBuffer(std::vector<std::uint8_t>&& content) : bytes(std::move(content)) {}
  StorageType storage_type() const { return storage; }
  const std::uint8_t* data() const { return bytes.data(); }
  std::size_t size() const { return bytes.size(); }
  // A contiguous range, as the real one is, so it converts to a span.
  const std::uint8_t* begin() const { return bytes.data(); }
  const std::uint8_t* end() const { return bytes.data() + bytes.size(); }
  std::vector<std::uint8_t> bytes;
  StorageType storage = StorageType::kBytes;
};
}  // namespace mojo_base

#include "native_wasm_records_stub.h"

namespace reb::mojom {
struct NativeWatchRequestRule {
  std::string url_contains;
  std::string method;
};
struct NativeWatchScope {
  std::uint64_t serial = 0;
  std::string origin;
  bool top_frame = false;
  std::vector<std::unique_ptr<NativeWatchRequestRule>> requests;
  std::vector<std::string> events;
  bool timers = false;
  bool csp = false;
  bool uncaught = false;
  bool caught = false;
};
using NativeWatchScopePtr = std::unique_ptr<NativeWatchScope>;
struct NativeProbeClient {
  virtual ~NativeProbeClient() = default;
  virtual void Configure(std::uint64_t,
                         std::uint64_t,
                         std::uint64_t,
                         bool,
                         base::UnsafeSharedMemoryRegion,
                         std::uint64_t,
                         const std::string&,
                         const std::vector<std::uint8_t>&,
                         std::optional<mojo_base::BigBuffer>,
                         bool,
                         bool,
                         bool,
                         bool) = 0;
  virtual void SetWasmSampleBudget(const std::vector<std::uint8_t>&) = 0;
  virtual void ResetWasmSampleBudgets() = 0;
  virtual void UpdateJsInvocationSites(mojo_base::BigBuffer) = 0;
  virtual void SetDebuggerWatchScope(NativeWatchScopePtr) = 0;
  virtual void Disable() = 0;
  virtual void NativeGuestModuleStatus(std::uint64_t, std::uint64_t, bool) = 0;
  virtual void NativeStackArtifactRefused(std::uint64_t) = 0;
  virtual void ReleaseArtifactCredit(std::uint64_t) = 0;
  virtual void NativeSourceArtifactSettled(std::uint64_t, bool) = 0;
  virtual void GrantRecordingRings(std::uint64_t, std::vector<base::File>) = 0;
};
struct NativeProbeHost {
  inline static std::atomic<unsigned> notifications{0};
  inline static std::atomic<unsigned> artifacts{0};
  // Each message in the order it was sent: a CaptureWasmRecords batch as its
  // records' sequence numbers, any other message as an empty entry.
  inline static std::mutex sent_lock;
  inline static std::vector<std::vector<std::uint64_t>> sent;
  // Runs on the thread that sent a wake-up, which may hold a lock of a sink.
  inline static thread_local void (*events_available_hook)() = nullptr;
  void EventsAvailable() {
    ++notifications;
    if (events_available_hook) {
      events_available_hook();
    }
  }
  // The renderer's open asks for the end of its stream, oldest first. The test
  // answers them as the browser does.
  using AwaitStreamEndCallback = std::function<void(bool)>;
  inline static std::vector<AwaitStreamEndCallback> stream_end_waiters;
  void AwaitStreamEnd(AwaitStreamEndCallback callback) {
    const std::lock_guard<std::mutex> hold(sent_lock);
    stream_end_waiters.push_back(std::move(callback));
  }
  // How many rings each request asked for, in order.
  inline static std::mutex ring_request_lock;
  inline static std::vector<std::uint32_t> ring_requests;
  void RequestRecordingRings(const std::uint32_t count) {
    const std::lock_guard<std::mutex> hold(ring_request_lock);
    ring_requests.push_back(count);
  }
  void CaptureWasmRecords(std::uint64_t, std::vector<NativeWasmRecordPtr> records) {
    std::vector<std::uint64_t> batch;
    for (auto& record : records) {
      switch (record->which()) {
        case NativeWasmRecord::Tag::kDispatch:
          batch.push_back(record->get_dispatch()->sequence_number);
          break;
        case NativeWasmRecord::Tag::kIndirect:
          batch.push_back(record->get_indirect()->sequence_number);
          break;
        case NativeWasmRecord::Tag::kExecution:
          batch.push_back(record->get_execution()->sequence_number);
          break;
      }
    }
    artifacts += static_cast<unsigned>(batch.size());
    const std::lock_guard<std::mutex> hold(sent_lock);
    sent.push_back(std::move(batch));
  }
  static void Sent() {
    const std::lock_guard<std::mutex> hold(sent_lock);
    sent.emplace_back();
  }
  template <class... Args>
  void CaptureNativeGuest(Args&&...) {
    ++artifacts;
    Sent();
  }
  template <class... Args>
  void CaptureNativeGuestHost(Args&&...) {
    ++artifacts;
    Sent();
  }
  // The newest request_target child sent with its whole target.
  inline static std::vector<std::uint8_t> target_record;
  inline static std::string target_origin;
  inline static std::string target_text;
  inline static std::atomic<unsigned> targets{0};
  void CaptureRendererTarget(std::vector<std::uint8_t> record,
                             std::string origin,
                             std::string text) {
    ++targets;
    Sent();
    target_record = std::move(record);
    target_origin = std::move(origin);
    target_text = std::move(text);
  }
  // The newest stack artifact (capture origin 12), for content checks.
  inline static std::vector<std::uint8_t> generated;
  inline static std::uint64_t generated_creator = 0;
  template <class... Args>
  void CaptureGeneratedArtifact(std::uint16_t,
                                std::uint16_t origin,
                                std::uint64_t creator,
                                std::uint64_t,
                                std::uint64_t,
                                std::string,
                                mojo_base::BigBuffer content,
                                Args&&...) {
    ++artifacts;
    Sent();
    if (origin == 12) {
      generated = std::move(content.bytes);
      generated_creator = creator;
    }
  }
};
}  // namespace reb::mojom

namespace mojo {
template <class T>
class PendingRemote {
 public:
  explicit PendingRemote(T* value) : value_(value) {}
  bool is_valid() const { return value_ != nullptr; }
  T* value_;
};
template <class T>
class SharedRemote {
 public:
  bool is_bound() const { return value_ != nullptr; }
  void Bind(PendingRemote<T> pending, base::TestIoTaskRunner) { value_ = pending.value_; }
  template <class... Args>
  void set_disconnect_handler(Args&&...) {}
  T* operator->() const { return value_; }
  explicit operator bool() const { return value_ != nullptr; }

 private:
  T* value_ = nullptr;
};
template <class T>
struct PendingAssociatedReceiver {};
template <class T>
struct AssociatedReceiver {
  explicit AssociatedReceiver(T*) {}
  void reset() {}
  void Bind(PendingAssociatedReceiver<T>) {}
};
}  // namespace mojo

namespace blink {
// Only test threads opt into a deterministic pause between sink claim and
// transport admission. Production frame lookup is not replaced in the sources.
inline thread_local void (*test_frame_hook)() = nullptr;
// Default absence keeps every unrelated case at an unattributed frame. A test
// opts in to model a caller that runs with an entered script context.
inline thread_local bool test_frame_present = false;
// Blink returns the frame token by value and value() refers into it, so a
// reference kept past the full expression dangles. Chromium leaves value()
// unannotated; marking it here makes Clang reject that reference (-Wdangling).
struct FrameToken {
  base::UnguessableToken token;
  const base::UnguessableToken& value() const REB_STUB_LIFETIME_BOUND { return token; }
};
struct WebLocalFrame {
  static WebLocalFrame* FrameForCurrentContext() {
    if (test_frame_hook) {
      test_frame_hook();
    }
    if (!test_frame_present) {
      return nullptr;
    }
    static WebLocalFrame frame;
    return &frame;
  }
  FrameToken GetLocalFrameToken() const { return {}; }
};
// The transport binds its host remote to the IO thread's runner and posts its
// batch deadlines there.
struct Platform {
  static Platform* Current() {
    static Platform platform;
    return &platform;
  }
  base::TestIoTaskRunner GetIOTaskRunner() const { return {}; }
};
}  // namespace blink
