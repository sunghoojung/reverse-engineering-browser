// Platform/Mojo/socket scheduling adapters only. Capture sinks and receiver are real.
#pragma once

#include <algorithm>
#include <array>
#include <charconv>
#include <cstddef>
#include <cstdint>
#include <functional>
#include <future>
#include <limits>
#include <map>
#include <memory>
#include <new>
#include <optional>
#include <set>
#include <span>
#include <stdexcept>
#include <string>
#include <string_view>
#include <type_traits>
#include <utility>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "brave/components/reverse_engineering_browser/common/native_artifact_header.h"
#include "brave/components/reverse_engineering_browser/common/native_artifact_memory_pool.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_event.h"
#include "brave/components/reverse_engineering_browser/common/native_wasm_guest.h"
#include "brave/components/reverse_engineering_browser/common/native_wasm_sample_budget.h"
#include "network_headers_stub.h"
#include "network_request_body_stub.h"
#include "once_callback_stub.h"

template <class T>
using scoped_refptr = std::shared_ptr<T>;

#ifndef GUARDED_BY
#define GUARDED_BY(x)
#endif

namespace base {
using OnceClosure = OnceCallback<void()>;
template <class T, class... Args>
scoped_refptr<T> MakeRefCounted(Args&&... args) {
  return std::make_shared<T>(std::forward<Args>(args)...);
}
// Chromium 157 counts URLLoaderCompletionStatus lengths as unsigned
// base::ByteSize; the sink converts them with base::saturated_cast.
class ByteSize {
 public:
  constexpr ByteSize() = default;
  constexpr explicit ByteSize(std::uint64_t bytes) : bytes_(bytes) {}
  constexpr std::uint64_t InBytes() const { return bytes_; }

 private:
  std::uint64_t bytes_ = 0;
};
template <class Dst, class Src>
constexpr Dst saturated_cast(Src value) {
  if (std::cmp_greater(value, std::numeric_limits<Dst>::max())) {
    return std::numeric_limits<Dst>::max();
  }
  if (std::cmp_less(value, std::numeric_limits<Dst>::min())) {
    return std::numeric_limits<Dst>::min();
  }
  return static_cast<Dst>(value);
}
template <class T>
class NoDestructor {
 public:
  NoDestructor() { ::new (static_cast<void*>(storage_.data())) T; }
  T& operator*() { return *std::launder(reinterpret_cast<T*>(storage_.data())); }

 private:
  alignas(T) std::array<std::byte, sizeof(T)> storage_;
};
using std::span;
template <class Container>
std::span<const std::uint8_t> as_byte_span(const Container& container) {
  return {reinterpret_cast<const std::uint8_t*>(container.data()), container.size()};
}
inline std::int64_t test_now_ns = 100;
inline unsigned test_clock_reads = 0;
inline unsigned test_yields = 0;
struct TestDelta {
  std::int64_t InNanoseconds() const { return test_now_ns; }
};
struct TimeTicks {
  static TimeTicks Now() {
    ++test_clock_reads;
    return {};
  }
  TestDelta since_origin() const { return {}; }
};
inline int GetCurrentProcId() {
  return 42;
}
struct TestThreadId {
  int raw() const { return 7; }
};
struct PlatformThread {
  static TestThreadId CurrentId() { return {}; }
  static void YieldCurrentThread() { ++test_yields; }
};
class FilePath {
 public:
  FilePath() = default;
  explicit FilePath(std::string value) : value_(std::move(value)) {}
  bool empty() const { return value_.empty(); }
  const std::string& value() const { return value_; }
  bool operator==(const FilePath&) const = default;

 private:
  std::string value_;
};
// A descriptor the test hands around: movable, never closed, never opened.
class File {
 public:
  File() = default;
  explicit File(int descriptor) : descriptor_(descriptor) {}
  File(File&&) = default;
  File& operator=(File&&) = default;
  File(const File&) = delete;
  File& operator=(const File&) = delete;
  bool IsValid() const { return descriptor_ >= 0; }
  int descriptor() const { return descriptor_; }

 private:
  int descriptor_ = -1;
};
template <class T>
T* Unretained(T* value) {
  return value;
}

// Bound arguments are moved into the call, so each result runs once.
template <class Function, class... Bound>
auto BindOnce(Function function, Bound... bound) {
  return [function, ... bound = std::move(bound)](auto&&... rest) mutable -> decltype(auto) {
    return std::invoke(function, std::move(bound)..., std::forward<decltype(rest)>(rest)...);
  };
}
template <class Function, class... Bound>
auto BindRepeating(Function function, Bound... bound) {
  return [function, bound...](auto&&... rest) -> decltype(auto) {
    return std::invoke(function, bound..., std::forward<decltype(rest)>(rest)...);
  };
}
struct Location {};
enum class TaskPriority { USER_VISIBLE };
enum class TaskShutdownBehavior { SKIP_ON_SHUTDOWN };
struct TaskTraits {
  TaskTraits(TaskPriority, TaskShutdownBehavior) {}
};
// Holds background work until a test runs it, so the UI-sequence state between
// admission and the reply is observable.
struct ThreadPool {
  template <class Task, class Reply>
  static bool PostTaskAndReplyWithResult(const Location&,
                                         const TaskTraits&,
                                         Task task,
                                         Reply reply) {
    if (refuse) {
      return false;
    }
    pending.emplace_back(
        [task = std::move(task), reply = std::move(reply)]() mutable { reply(task()); });
    return true;
  }
  static std::size_t RunPending() {
    std::size_t count = 0;
    while (!pending.empty()) {
      auto task = std::move(pending.front());
      pending.erase(pending.begin());
      task();
      ++count;
    }
    return count;
  }
  static inline bool refuse = false;
  static inline std::vector<std::packaged_task<void()>> pending;
};
struct TimeDelta {
  std::int64_t ns = 0;
};
constexpr TimeDelta Nanoseconds(std::int64_t value) {
  return {value};
}
// Records posted work so tests can run the pre-expiry flush deterministically.
struct SequencedTaskRunner {
  static bool HasCurrentDefault() { return true; }
  static const std::shared_ptr<SequencedTaskRunner>& GetCurrentDefault() {
    static const std::shared_ptr<SequencedTaskRunner> runner(new SequencedTaskRunner,
                                                             [](SequencedTaskRunner*) {});
    return runner;
  }
  template <class Task>
  void PostDelayedTask(const Location&, Task&& task, TimeDelta delay) {
    tasks.push_back({delay.ns, std::function<void()>(std::forward<Task>(task)), test_now_ns});
  }
  // Immediate tasks, such as a stream's resume once the pool has room, wait
  // here until a test runs them.
  bool PostTask(const Location&, OnceClosure task) {
    posted.push_back(std::move(task));
    return true;
  }
  template <class T>
  void DeleteSoon(const Location& from, T* object) {
    PostTask(from, [object] { delete object; });
  }
  static std::size_t RunPosted(const std::size_t most = SIZE_MAX) {
    auto& queue = GetCurrentDefault()->posted;
    std::size_t count = 0;
    while (!queue.empty() && count < most) {
      OnceClosure task = std::move(queue.front());
      queue.erase(queue.begin());
      std::move(task).Run();
      ++count;
    }
    return count;
  }
  std::vector<OnceClosure> posted;
  // `first` is the delay and `second` the task, as a pair names them, and
  // `posted` the test clock when it was posted.
  struct Posted {
    std::int64_t first;
    std::function<void()> second;
    std::int64_t posted;
  };
  std::vector<Posted> tasks;
};
// The returned closure posts `task` to the runner, where it waits for
// RunPosted like any other posted task.
template <class Task>
OnceClosure BindPostTask(const std::shared_ptr<SequencedTaskRunner>& runner, Task task) {
  return OnceClosure([runner, posted_task = OnceClosure(std::move(task))]() mutable {
    runner->PostTask(Location(), std::move(posted_task));
  });
}
}  // namespace base
#define FROM_HERE ::base::Location()
namespace base {
struct UnguessableToken {
  std::uint64_t high = 0, low = 0;
  std::uint64_t GetHighForSerialization() const { return high; }
  std::uint64_t GetLowForSerialization() const { return low; }
};
}  // namespace base

namespace content {
class BrowserContext {
 public:
  BrowserContext(base::FilePath path, bool otr) : path_(std::move(path)), otr_(otr) {}
  base::FilePath GetPath() const { return path_; }
  bool IsOffTheRecord() const { return otr_; }
  const base::UnguessableToken& UniqueToken() const { return token_; }

 private:
  base::FilePath path_;
  bool otr_;
  base::UnguessableToken token_{5, 6};
};
}  // namespace content
// Splits an absolute spec into the components the sinks read. The pinned GURL
// returns views; owned copies keep this stub's default copy and move safe.
class GURL {
 public:
  GURL() : GURL("https://fixture.test/stack.js") {}
  explicit GURL(std::string value) : value_(std::move(value)) {
    const std::string_view spec(value_);
    const auto scheme_end = spec.find("://");
    // A URL with no server: a scheme and a path, such as data:.
    if (const auto colon = spec.find(':'); colon < scheme_end) {
      scheme_ = spec.substr(0, colon);
      path_ = spec.substr(colon + 1);
      return;
    }
    if (scheme_end == std::string_view::npos) {
      return;
    }
    scheme_ = spec.substr(0, scheme_end);
    const auto rest = spec.substr(scheme_end + 3);
    const auto path_start = std::min(rest.find('/'), rest.size());
    host_ = rest.substr(0, path_start);
    const auto target = rest.substr(path_start);
    const auto query = target.find('?');
    path_ = target.substr(0, query);
    if (query != std::string_view::npos) {
      query_ = target.substr(query + 1);
      has_query_ = true;
    }
  }
  const std::string& spec() const { return value_; }
  bool is_valid() const { return !scheme_.empty(); }
  bool SchemeIs(std::string_view scheme) const { return scheme_ == scheme; }
  bool SchemeIsHTTPOrHTTPS() const { return scheme_ == "http" || scheme_ == "https"; }
  std::string_view scheme() const { return scheme_; }
  std::string_view host() const { return host_; }
  std::string_view path() const { return path_; }
  bool has_query() const { return has_query_; }
  std::string_view query() const { return query_; }
  int IntPort() const { return -1; }

 private:
  std::string value_, scheme_, host_, path_, query_;
  bool has_query_ = false;
};
namespace net {
class HttpResponseHeaders {
 public:
  HttpResponseHeaders() = default;
  // net::HttpResponseHeaders::raw_headers(): the status line, then a line for
  // each header, each ending in a zero byte, and one more at the end. A status
  // line alone, for example "HTTP/1.1 101", has no headers.
  explicit HttpResponseHeaders(const std::string& raw) {
    std::from_chars(raw.data() + 9, raw.data() + 12, code);
    for (std::size_t at = std::min(raw.find('\0'), raw.size() - 1) + 1;
         at < raw.size() && raw[at] != '\0';) {
      const std::string line(raw.c_str() + at);
      const std::size_t colon = line.find(": ");
      lines.emplace_back(line.substr(0, colon), line.substr(colon + 2));
      if (lines.back().first == "Content-Encoding") {
        content_encoding = lines.back().second;
      }
      at += line.size() + 1;
    }
  }
  void AddHeader(std::string_view name, std::string_view value) { lines.emplace_back(name, value); }
  static bool IsCookieResponseHeader(std::string_view name) {
    return name == "Set-Cookie" || name == "set-cookie";
  }
  int code = 200;
  std::optional<std::string> content_encoding;
  std::vector<std::pair<std::string, std::string>> lines;
  int response_code() const { return code; }
  bool IsRedirect(std::string* /*location*/) const {
    return code >= 301 && code <= 308 && code != 304 &&
           std::ranges::any_of(lines, [](const auto& line) {
             return line.first == "Location" && !line.second.empty();
           });
  }
  std::optional<std::string> GetNormalizedHeader(std::string_view name) const {
    return name == "Content-Encoding" ? content_encoding : std::nullopt;
  }
  bool EnumerateHeaderLines(std::size_t* iterator, std::string* name, std::string* value) const {
    if (*iterator >= lines.size()) {
      return false;
    }
    *name = lines[*iterator].first;
    *value = lines[*iterator].second;
    ++*iterator;
    return true;
  }
};
struct RedirectInfo {
  std::string new_method = "GET";
  GURL new_url;
};
}  // namespace net
#include "cors_preflight_stub.h"
namespace network {
struct ResourceRequest {
  int resource_type = 3;
  bool originated_from_service_worker = false;
  std::string method = "GET";
  GURL url;
  net::ReferrerPolicy referrer_policy = net::ReferrerPolicy::NEVER_CLEAR;
  net::HttpRequestHeaders headers;
  net::HttpRequestHeaders cors_exempt_headers;
  std::shared_ptr<ResourceRequestBody> request_body;
  std::optional<std::string> devtools_request_id;
  mojom::RequestMode mode = mojom::RequestMode::kNoCors;
  mojom::RedirectMode redirect_mode = mojom::RedirectMode::kFollow;
  std::optional<url::Origin> request_initiator;
  bool is_revalidating = false;
};
struct URLLoaderCompletionStatus {
  URLLoaderCompletionStatus() = default;
  explicit URLLoaderCompletionStatus(int error) : error_code(error) {}
  int error_code = 0;
  base::ByteSize encoded_data_length;
  base::ByteSize decoded_body_length;
  bool should_report_orb_blocking = false;
};
namespace mojom {
class URLResponseHead {
 public:
  std::shared_ptr<net::HttpResponseHeaders> headers = std::make_shared<net::HttpResponseHeaders>();
  net::IPEndPoint remote_endpoint;
  bool emitted_extra_info = false;
  std::int64_t content_length = 0;
  std::int64_t encoded_data_length = 0;
  bool was_fetched_via_cache = false;
  bool was_fetched_via_service_worker = false;
  std::string mime_type = "text/javascript";
  std::string alpn_negotiated_protocol = "h2";
  std::vector<int> client_side_content_decoding_types;
};
}  // namespace mojom
}  // namespace network
namespace mojo {
// Most tests hand a number around. The WebSocket tests read the pipe behind it
// (websocket_mojo_stubs.h).
class DataPipeConsumerHandle;
struct ScopedDataPipeConsumerHandle {
  int id = 0;
  std::shared_ptr<DataPipeConsumerHandle> handle{};
  bool is_valid() const { return id != 0; }
  explicit operator bool() const { return is_valid(); }
  DataPipeConsumerHandle* operator->() const { return handle.get(); }
  DataPipeConsumerHandle* get() const { return handle.get(); }
};
// Reads a pipe to its end; a test ends it.
class DataPipeDrainer {
 public:
  class Client {
   public:
    virtual ~Client() = default;
    virtual void OnDataAvailable(base::span<const std::uint8_t> data) = 0;
    virtual void OnDataComplete() = 0;
  };
  DataPipeDrainer(Client* client, ScopedDataPipeConsumerHandle source) {
    reading.insert_or_assign(source.id, client);
  }
  static void Complete(int id) {
    Client* const client = reading.at(id);
    reading.erase(id);
    client->OnDataComplete();
  }
  static inline std::map<int, Client*> reading;
};
}  // namespace mojo
namespace mojo_base {
class BigBuffer {
 public:
  BigBuffer() = default;
  explicit BigBuffer(std::span<const std::uint8_t> bytes) : bytes_(bytes.begin(), bytes.end()) {}
  std::size_t size() const { return bytes_.size(); }
  const std::uint8_t* data() const { return bytes_.data(); }
  auto begin() const { return bytes_.begin(); }
  auto end() const { return bytes_.end(); }

 private:
  std::vector<std::uint8_t> bytes_;
};
}  // namespace mojo_base
// After the base adapters it needs.
#include "brave/components/reverse_engineering_browser/browser/native_artifact_stream.h"
namespace reb {
enum class NativeArtifactTransferOp : std::uint8_t { kWhole, kOpen, kStream };
struct NativeArtifactTransfer final {
  NativeArtifactTransferOp op = NativeArtifactTransferOp::kWhole;
  NativeArtifactHeader header;
  std::string url;
  std::string mime_type;
  std::vector<std::uint8_t> content;
  NativeArtifactStreamFrame frame;
  NativeArtifactReservation reservation;
  // Adapter only. A stream is assembled into one entry that reads like a
  // whole transfer once ended, and keeps the producer's frames in order, with
  // their pool shares, until they are delivered.
  std::vector<std::unique_ptr<NativeArtifactTransfer>> frames;
  std::size_t delivered = 0;
  bool ended = false;
  // How the end frame said the response ended.
  NativeArtifactBodyCompletion completion = NativeArtifactBodyCompletion::kWhole;
  // A checkpoint's stream.
  std::uint64_t stream_id = 0;
};
class NativeArtifactSocketClient {
 public:
  static NativeArtifactSocketClient& Get() {
    static NativeArtifactSocketClient value;
    return value;
  }
  bool IsConnected() const { return connected; }
  bool Enqueue(std::unique_ptr<NativeArtifactTransfer> transfer) noexcept {
    const bool control = transfer->op == NativeArtifactTransferOp::kStream &&
                         transfer->frame.op != NativeArtifactStreamOp::kData;
    if (!connected || (reject_next && !control)) {
      reject_next = false;
      return false;
    }
    if (reject_data && transfer->op == NativeArtifactTransferOp::kStream && !control) {
      return false;
    }
    if (transfer->op == NativeArtifactTransferOp::kWhole) {
      const auto id = transfer->header.artifact_id;
      transfers.emplace(id, std::move(transfer));
      return true;
    }
    if (transfer->op == NativeArtifactTransferOp::kOpen) {
      auto entry = std::make_unique<NativeArtifactTransfer>();
      entry->op = NativeArtifactTransferOp::kOpen;
      entry->header = transfer->header;
      entry->url = transfer->url;
      entry->mime_type = transfer->mime_type;
      const auto id = transfer->header.artifact_id;
      entry->frames.push_back(std::move(transfer));
      transfers[id] = std::move(entry);
      return true;
    }
    const auto found = transfers.find(transfer->frame.artifact_id);
    // A writer drops frames of a stream it no longer has.
    if (found == transfers.end()) {
      return true;
    }
    NativeArtifactTransfer& entry = *found->second;
    switch (transfer->frame.op) {
      case NativeArtifactStreamOp::kData:
        entry.content.insert(entry.content.end(), transfer->content.begin(),
                             transfer->content.end());
        break;
      case NativeArtifactStreamOp::kCheckpoint: {
        auto snapshot = std::make_unique<NativeArtifactTransfer>();
        snapshot->header = entry.header;
        snapshot->header.protocol_version = kNativeArtifactProtocolVersion;
        snapshot->header.artifact_id = transfer->frame.value;
        snapshot->header.content_size = transfer->frame.content_size;
        snapshot->header.expected_sha256 = transfer->frame.expected_sha256;
        snapshot->url = entry.url;
        snapshot->mime_type = entry.mime_type;
        snapshot->content = entry.content;
        snapshot->stream_id = found->first;
        transfers[transfer->frame.value] = std::move(snapshot);
        break;
      }
      case NativeArtifactStreamOp::kEnd:
        entry.ended = true;
        entry.completion = transfer->frame.completion;
        entry.header.protocol_version = kNativeArtifactProtocolVersion;
        entry.header.content_size = transfer->frame.content_size;
        entry.header.expected_sha256 = transfer->frame.expected_sha256;
        if (transfer->frame.value != 0) {
          entry.header.creator_event_id = transfer->frame.value;
        }
        break;
      case NativeArtifactStreamOp::kAbort:
        aborts.push_back(static_cast<NativeArtifactStreamAbortReason>(transfer->frame.value));
        transfers.erase(found);
        return true;
    }
    entry.frames.push_back(std::move(transfer));
    return true;
  }
  bool connected = true;
  bool reject_next = false;
  // Refuses every data frame while open headers and whole items still queue.
  bool reject_data = false;
  std::map<std::uint64_t, std::unique_ptr<NativeArtifactTransfer>> transfers;
  // The reason each aborted stream was given, in order.
  std::vector<NativeArtifactStreamAbortReason> aborts;
};
enum class NativeArtifactBodyEnd : std::uint8_t { kSourceClosed, kSourceFailed, kTargetClosed };
// Feeds the observer in forwarding-pipe-sized chunks and holds what it does not
// take until its resume runs, as the Mojo tee holds the source pipe. The end
// is reported once every byte was taken.
class NativeArtifactBodyTee {
 public:
  using Completion = base::OnceCallback<void(NativeArtifactBodyEnd)>;
  using Observer =
      std::function<std::size_t(std::span<const std::uint8_t>, base::OnceClosure resume)>;
  static mojo::ScopedDataPipeConsumerHandle Create(mojo::ScopedDataPipeConsumerHandle body,
                                                   Completion completion,
                                                   Observer observer,
                                                   bool& started) {
    started = !unavailable;
    if (started) {
      pending.emplace(body.id,
                      Pending{std::move(completion), std::move(observer), {}, false, std::nullopt});
    }
    return body;
  }
  // Forwards part of a body without ending it.
  static void Deliver(int id, std::span<const std::uint8_t> content) {
    auto& entry = pending.at(id);
    entry.backlog.insert(entry.backlog.end(), content.begin(), content.end());
    Pump(id);
  }
  static void End(int id, NativeArtifactBodyEnd end) {
    pending.at(id).end = end;
    Pump(id);
  }
  static void Complete(int id, bool complete, std::span<const std::uint8_t> content) {
    Deliver(id, content);
    End(id, complete ? NativeArtifactBodyEnd::kSourceClosed : NativeArtifactBodyEnd::kSourceFailed);
  }
  // Bytes delivered but not yet taken by the observer.
  static std::size_t Waiting(int id) {
    const auto found = pending.find(id);
    return found == pending.end() ? 0 : found->second.backlog.size();
  }
  struct Pending {
    Completion completion;
    Observer observer;
    std::vector<std::uint8_t> backlog;
    bool waiting = false;
    std::optional<NativeArtifactBodyEnd> end;
  };
  static inline bool unavailable = false;
  static inline std::map<int, Pending> pending;

 private:
  static void Pump(int id) {
    constexpr std::size_t kChunk = 64U * 1024U;
    for (auto found = pending.find(id); found != pending.end() && !found->second.waiting;
         found = pending.find(id)) {
      Pending& entry = found->second;
      if (entry.backlog.empty()) {
        if (entry.end) {
          Completion completion = std::move(entry.completion);
          const NativeArtifactBodyEnd end = *entry.end;
          pending.erase(found);
          std::move(completion).Run(end);
        }
        return;
      }
      const std::size_t size = std::min(kChunk, entry.backlog.size());
      const std::size_t taken = entry.observer(
          std::span<const std::uint8_t>(entry.backlog.data(), size), base::OnceClosure([id] {
            if (const auto again = pending.find(id); again != pending.end()) {
              again->second.waiting = false;
              Pump(id);
            }
          }));
      // The observer may have ended the capture; the entry is still here.
      Pending& after = pending.at(id);
      after.backlog.erase(after.backlog.begin(),
                          after.backlog.begin() + static_cast<std::ptrdiff_t>(taken));
      if (taken < size) {
        after.waiting = true;
      }
    }
  }
};
// Scripted parts stand in for file reads, blob getters and the stream tee; the
// real stream and sink outcome classification run.
struct NativeRequestBodyReadResult final {
  NativeArtifactStream stream;
  enum class End : std::uint8_t { kComplete, kIncomplete } end = End::kIncomplete;
  std::uint64_t body_length = 0;
};
using NativeRequestBodyReadEnd = NativeRequestBodyReadResult::End;
struct NativeBrowserRequestOwner;
class NativeRequestBodyReader {
 public:
  using Done = base::OnceCallback<void(NativeRequestBodyReadResult)>;
  static bool MayReadFiles(const network::ResourceRequestBody&,
                           const NativeBrowserRequestOwner&) noexcept {
    return !refuse_files;
  }
  static bool CanRead(const network::ResourceRequestBody& body) noexcept {
    for (const auto& element : *body.elements()) {
      if (element.TryAs<network::DataElementChunkedDataPipe>() && body.elements()->size() != 1) {
        return false;
      }
      if (!element.TryAs<network::DataElementBytes>() &&
          !element.TryAs<network::DataElementFile>() &&
          !element.TryAs<network::DataElementDataPipe>() &&
          !element.TryAs<network::DataElementChunkedDataPipe>()) {
        return false;
      }
    }
    return !body.elements()->empty();
  }
  // An in-memory body is fed by a worker task, as PartsReader reads it; any
  // other part waits for a test to Finish it.
  static bool Start(network::ResourceRequestBody& body, NativeArtifactStream stream, Done done) {
    if (refuse) {
      return false;
    }
    const std::size_t index = reads.size();
    reads.push_back({std::move(stream), std::move(done)});
    std::vector<std::uint8_t> bytes;
    for (const auto& element : *body.elements()) {
      const auto* part = element.TryAs<network::DataElementBytes>();
      if (!part) {
        return true;
      }
      bytes.insert(bytes.end(), part->bytes().begin(), part->bytes().end());
    }
    base::ThreadPool::pending.emplace_back([index, bytes = std::move(bytes)] {
      Finish(index, bytes, NativeRequestBodyReadEnd::kComplete, bytes.size());
    });
    return true;
  }
  // Feeds `bytes` as PartsReader does: aligned chunks, waiting for the pool
  // when it is full. Ends the read with `end` and the parts' total length once
  // every byte was offered, which may be after a test drains the pool and runs
  // the posted resumes.
  static void Finish(std::size_t index,
                     std::span<const std::uint8_t> bytes,
                     NativeRequestBodyReadEnd end,
                     std::uint64_t body_length) {
    Read& read = reads.at(index);
    read.bytes.assign(bytes.begin(), bytes.end());
    read.end = end;
    read.body_length = body_length;
    Pump(index);
  }
  // Whether the read at `index` still waits for pool space.
  static bool Waiting(std::size_t index) { return static_cast<bool>(reads.at(index).done); }
  struct Read {
    NativeArtifactStream stream;
    Done done;
    std::vector<std::uint8_t> bytes = {};
    std::size_t offset = 0;
    NativeRequestBodyReadEnd end = NativeRequestBodyReadEnd::kIncomplete;
    std::uint64_t body_length = 0;
  };
  static inline bool refuse = false;
  static inline bool refuse_files = false;
  static inline std::vector<Read> reads;

 private:
  static void Pump(std::size_t index) {
    constexpr std::size_t kChunk = 64U * 1024U;
    Read& read = reads.at(index);
    while (read.offset < read.bytes.size() && read.stream.is_open()) {
      const auto chunk =
          std::span<const std::uint8_t>(read.bytes)
              .subspan(read.offset, std::min(kChunk, read.bytes.size() - read.offset));
      const std::size_t taken = read.stream.Offer(chunk);
      read.offset += taken;
      if (taken < chunk.size() && read.stream.is_open()) {
        read.stream.WaitForSpace(base::OnceClosure([index] { Pump(index); }));
        return;
      }
    }
    if (!read.done) {
      return;
    }
    Done done = std::move(read.done);
    std::move(done).Run(NativeRequestBodyReadResult{
        .stream = std::move(read.stream), .end = read.end, .body_length = read.body_length});
  }
};
class NativeProbeHost;
namespace mojom {
// The host forwards the session's debugger watch scope unread.
struct NativeWatchScope {};
// mojo::StructPtr's nullable value with its Clone().
struct NativeWatchScopePtr {
  std::shared_ptr<const NativeWatchScope> value;
  NativeWatchScopePtr Clone() const { return *this; }
};
}  // namespace mojom
// Session boundary seen by NativeProbeHost; the policy is set by each test.
inline constexpr std::uint64_t kNativeExpiryBacklogGraceNs = 5'000'000'000;

class NativeProbeSession {
 public:
  static NativeProbeSession& Get() {
    static NativeProbeSession value;
    return value;
  }
  // A native uint64 sequence beyond JS safe-integer range, never rewritten later.
  std::uint64_t NextBrowserSequence() { return ++sequence_; }
  // A stored session whose numbers a reader checks for gaps starts at 1.
  void StartSequenceAt(std::uint64_t first) { sequence_ = first - 1; }
  bool IsActive() const { return active; }
  std::uint64_t session_id() const { return id; }
  std::uint64_t category_mask() const { return mask; }
  std::uint64_t expires_at_monotonic_ns() const { return expires; }
  bool IsExpiredAt(std::uint64_t record_time_ns, std::uint64_t now_ns) const {
    if (now_ns >= expires && now_ns - expires >= kNativeExpiryBacklogGraceNs)
      return true;
    return (record_time_ns == 0 ? now_ns : std::min(record_time_ns, now_ns)) >= expires;
  }
  bool capture_canvas_images() const { return canvas_images; }
  const std::string& guest_adapter_json() const { return adapter_json; }
  const std::vector<std::uint8_t>& js_dispatch_sites() const { return js_sites; }
  const std::optional<std::vector<std::uint8_t>>& js_invocation_sites() const {
    return invocation_sites;
  }
  bool js_invocation_digests() const { return invocation_digests; }
  const mojom::NativeWatchScopePtr& debugger_watch_scope() const { return watch_scope; }
  bool capture_request_content() const { return request_content; }
  bool capture_browser_internal() const { return browser_internal; }
  bool capture_extension_traffic() const { return extension_traffic; }
  bool complete_recording() const { return recording; }
  void NoteWebUiRendererExcluded() { ++webui_excluded; }
  void EmitNamedGap(NativeProbeCategory category, std::string_view reason) {
    named_gaps.emplace_back(category, std::string(reason));
  }
  void EmitExclusion(std::uint32_t process, std::uint8_t exclusion_class, std::uint64_t count) {
    exclusions.push_back({process, exclusion_class, count});
  }
  // Browser-wide counts name no renderer process.
  void NoteBrowserRequestExcluded(std::uint8_t exclusion_class) {
    exclusions.push_back({0, exclusion_class, 1});
  }
  const NativeWasmSampleBudgetPolicy& wasm_sample_budget() const { return wasm_budget; }
  void Emit(const NativeProbeEvent& event) const {
    if (emitted)
      emitted(event);
  }
  void AddHost(NativeProbeHost&) { ++hosts; }
  void RemoveHost(NativeProbeHost&) { --hosts; }
  // What admission turned away for one page process, which its stream end
  // record reports once, as the production session counts it.
  std::uint64_t TakeRefusedEvents(std::uint32_t process_id) {
    const auto found = refused.find(process_id);
    if (found == refused.end())
      return 0;
    const std::uint64_t count = found->second;
    refused.erase(found);
    return count;
  }
  std::map<std::uint32_t, std::uint64_t> refused;
  int hosts = 0;
  bool active = false, canvas_images = false;
  std::uint64_t id = 0, mask = 0, expires = 0;
  std::string adapter_json;
  std::vector<std::uint8_t> js_sites;
  std::optional<std::vector<std::uint8_t>> invocation_sites;
  bool invocation_digests = false;
  mojom::NativeWatchScopePtr watch_scope;
  // Content capture by default, so script text no response body carried is
  // accepted unless a test opts the session out.
  bool request_content = true, browser_internal = false, extension_traffic = false;
  bool recording = false;
  unsigned webui_excluded = 0;
  struct Exclusion {
    std::uint32_t process;
    std::uint8_t exclusion_class;
    std::uint64_t count;
  };
  std::vector<Exclusion> exclusions;
  std::vector<std::pair<NativeProbeCategory, std::string>> named_gaps;
  NativeWasmSampleBudgetPolicy wasm_budget{};
  std::function<void(const NativeProbeEvent&)> emitted;

 private:
  std::uint64_t sequence_ = 9'007'199'254'740'992ULL;
};
// The real adapter parser needs Chromium JSON; host tests supply the parsed form.
inline std::shared_ptr<const NativeWasmGuestAdapter> test_guest_adapter;
inline std::shared_ptr<const NativeWasmGuestAdapter> ParseNativeWasmGuestAdapter(
    std::string_view json) {
  return test_guest_adapter && test_guest_adapter->json == json ? test_guest_adapter : nullptr;
}
}  // namespace reb

// NativeProbeHost boundaries: ownership, shared memory, Mojo and frames.
template <class T>
class raw_ref {
 public:
  explicit raw_ref(T& value) : value_(&value) {}
  T* operator->() const { return value_; }
  T& operator*() const { return *value_; }

 private:
  T* value_;
};
namespace base {
class WritableSharedMemoryMapping {
 public:
  WritableSharedMemoryMapping() = default;
  explicit WritableSharedMemoryMapping(std::shared_ptr<std::byte[]> storage)
      : storage_(std::move(storage)) {}
  bool IsValid() const { return storage_ != nullptr; }
  void* memory() const { return storage_.get(); }

 private:
  std::shared_ptr<std::byte[]> storage_;
};
class UnsafeSharedMemoryRegion {
 public:
  static UnsafeSharedMemoryRegion Create(std::size_t size) {
    UnsafeSharedMemoryRegion region;
    region.storage_ = std::shared_ptr<std::byte[]>(
        static_cast<std::byte*>(::operator new[](size, std::align_val_t{64})),
        [](std::byte* bytes) { ::operator delete[](bytes, std::align_val_t{64}); });
    return region;
  }
  bool IsValid() const { return storage_ != nullptr; }
  UnsafeSharedMemoryRegion Duplicate() const { return *this; }
  WritableSharedMemoryMapping Map() const { return WritableSharedMemoryMapping(storage_); }

 private:
  std::shared_ptr<std::byte[]> storage_;
};
template <class T>
class WeakPtr {
 public:
  WeakPtr() = default;
  explicit WeakPtr(std::weak_ptr<T*> cell) : cell_(std::move(cell)) {}
  explicit operator bool() const { return !cell_.expired() && *cell_.lock(); }
  T* operator->() const { return *cell_.lock(); }

 private:
  std::weak_ptr<T*> cell_;
};
template <class T>
class WeakPtrFactory {
 public:
  explicit WeakPtrFactory(T* owner) : cell_(std::make_shared<T*>(owner)) {}
  ~WeakPtrFactory() { *cell_ = nullptr; }
  WeakPtr<T> GetWeakPtr() { return WeakPtr<T>(cell_); }

 private:
  std::shared_ptr<T*> cell_;
};
// A method bound to a WeakPtr does nothing once its object is gone.
template <class R, class T, class... Params, class... Bound>
auto BindOnce(R (T::*method)(Params...), WeakPtr<T> target, Bound... bound) {
  return [method, target, ... bound = std::move(bound)](auto&&... rest) mutable {
    if (target) {
      (target.operator->()->*method)(std::move(bound)..., std::forward<decltype(rest)>(rest)...);
    }
  };
}
}  // namespace base
namespace mojo {
template <class T>
struct PendingAssociatedRemote {
  T* target = nullptr;
};
template <class T>
class AssociatedRemote {
 public:
  bool is_bound() const { return target_ != nullptr; }
  void Bind(PendingAssociatedRemote<T> pending) { target_ = pending.target; }
  void reset() { target_ = nullptr; }
  T* operator->() const { return target_; }

 private:
  T* target_ = nullptr;
};
// One message pipe. A test closes it with Disconnect(), as Mojo does once every
// message the remote sent was handled; a reset receiver hears nothing more.
struct TestPipe {
  void Disconnect() {
    if (base::OnceClosure handler = std::move(disconnected))
      std::move(handler).Run();
  }
  base::OnceClosure disconnected;
};
template <class T>
struct PendingReceiver {
  std::shared_ptr<TestPipe> pipe = std::make_shared<TestPipe>();
};
template <class T>
class Receiver {
 public:
  explicit Receiver(T*) {}
  ~Receiver() { reset(); }
  bool is_bound() const { return pipe_ != nullptr; }
  void reset() {
    if (const auto pipe = std::exchange(pipe_, nullptr))
      pipe->disconnected = {};
  }
  void Bind(PendingReceiver<T> pending) { pipe_ = std::move(pending.pipe); }
  void set_disconnect_handler(base::OnceClosure handler) {
    pipe_->disconnected = std::move(handler);
  }

 private:
  std::shared_ptr<TestPipe> pipe_;
};
}  // namespace mojo
#include "native_wasm_records_stub.h"
namespace reb::mojom {
class NativeProbeClient {
 public:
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
struct NativeServiceWorkerAnswer {
  std::string url;
  std::int32_t resource_type = 0;
  std::string mime_type;
  std::vector<std::uint8_t> raw_headers;
  bool has_body = false;
  mojo::ScopedDataPipeConsumerHandle body;
};
using NativeServiceWorkerAnswerPtr = std::unique_ptr<NativeServiceWorkerAnswer>;
class NativeProbeHost {
 public:
  virtual ~NativeProbeHost() = default;
  virtual void EventsAvailable() = 0;
  using AwaitStreamEndCallback = base::OnceCallback<void(bool)>;
  virtual void AwaitStreamEnd(AwaitStreamEndCallback) = 0;
  virtual void CaptureWasmRecords(std::uint64_t, std::vector<NativeWasmRecordPtr>) = 0;
  virtual void CaptureNativeGuest(std::uint64_t,
                                  const std::vector<std::uint8_t>&,
                                  const std::vector<std::uint8_t>&,
                                  std::uint64_t,
                                  std::uint64_t,
                                  std::uint64_t,
                                  const std::string&,
                                  const std::string&,
                                  mojo_base::BigBuffer,
                                  mojo_base::BigBuffer,
                                  std::uint64_t) = 0;
  virtual void CaptureNativeGuestHost(std::uint64_t, const std::vector<std::uint8_t>&) = 0;
  virtual void CaptureRendererTarget(const std::vector<std::uint8_t>&,
                                     const std::string&,
                                     const std::string&) = 0;
  virtual void CaptureServiceWorkerAnswer(std::uint64_t,
                                          std::uint32_t,
                                          std::uint64_t,
                                          NativeServiceWorkerAnswerPtr) = 0;
  virtual void CaptureGeneratedArtifact(std::uint16_t,
                                        std::uint16_t,
                                        std::uint64_t,
                                        std::uint64_t,
                                        std::uint64_t,
                                        const std::string&,
                                        mojo_base::BigBuffer,
                                        std::uint64_t,
                                        bool,
                                        mojo_base::BigBuffer,
                                        std::uint64_t,
                                        std::uint64_t) = 0;
  virtual void RequestRecordingRings(std::uint32_t) = 0;
};
}  // namespace reb::mojom
// The browser's link to the recorder service
// (browser/native_recording_relay.h). The host talks to it only to ask for
// ring files and to give them back; this stands in with a pool of files the
// test sets and a note of every call, so the host's own limits are what the
// test sees.
namespace reb {
class NativeRecordingRelay final {
 public:
  struct Grant final {
    std::vector<base::File> rings;
    std::uint32_t requested = 0;
  };
  struct Call final {
    std::uint64_t owner;
    std::uint32_t main_rings;
    std::uint32_t worker_rings;
  };
  static NativeRecordingRelay& Get() {
    static NativeRecordingRelay value;
    return value;
  }
  // What the browser tells the recorder of a renderer before its first ask. The
  // test sets `announce_ok` false to stand for a recorder that did not list it.
  bool AnnounceProcess(std::uint64_t owner, std::uint32_t process_id) {
    events.push_back("announce:" + std::to_string(owner));
    announced.push_back({owner, process_id});
    return announce_ok;
  }
  Grant GrantRings(std::uint64_t owner, std::uint32_t main_rings, std::uint32_t worker_rings) {
    events.push_back("grant:" + std::to_string(owner));
    calls.push_back({owner, main_rings, worker_rings});
    Grant grant;
    grant.requested = main_rings + worker_rings;
    while (grant.rings.size() < grant.requested && available > 0) {
      --available;
      grant.rings.emplace_back(base::File(static_cast<int>(++files_made)));
    }
    return grant;
  }
  void ReleaseRings(std::uint64_t owner, bool unused) {
    events.push_back("release:" + std::to_string(owner));
    released.push_back(owner);
    if (unused) {
      released_unused.push_back(owner);
    }
  }
  void Reset(std::uint32_t pool) {
    calls.clear();
    released.clear();
    released_unused.clear();
    announced.clear();
    events.clear();
    announce_ok = true;
    available = pool;
  }
  std::vector<Call> calls;
  std::vector<std::uint64_t> released;
  std::vector<std::uint64_t> released_unused;
  std::vector<std::pair<std::uint64_t, std::uint32_t>> announced;
  // Every call in the order it was made.
  std::vector<std::string> events;
  bool announce_ok = true;
  std::uint32_t available = 0;

 private:
  NativeRecordingRelay() = default;
  std::uint32_t files_made = 0;
};
}  // namespace reb
namespace content {
struct FrameTreeNodeId {
  int id = 0;
  int value() const { return id; }
  explicit operator bool() const { return id != 0; }
};
struct TestToken {
  base::UnguessableToken token;
  const base::UnguessableToken& value() const { return token; }
};
class RenderFrameHost;
// Null once its frame is gone, as after a page closes.
class WeakDocumentPtr {
 public:
  WeakDocumentPtr() = default;
  WeakDocumentPtr(RenderFrameHost* frame, std::weak_ptr<int> alive)
      : frame_(frame), alive_(std::move(alive)) {}
  RenderFrameHost* AsRenderFrameHostIfValid() const { return alive_.expired() ? nullptr : frame_; }

 private:
  RenderFrameHost* frame_ = nullptr;
  std::weak_ptr<int> alive_;
};
class RenderFrameHost {
 public:
  bool IsActive() const { return active; }
  // Chromium returns these tokens by reference; so must the adapter.
  const TestToken& GetFrameToken() const {
    frame_token_ = {frame};
    return frame_token_;
  }
  const TestToken& GetDocumentToken() const {
    document_token_ = {document};
    return document_token_;
  }
  struct GlobalFrameToken {
    TestToken frame_token;
  };
  GlobalFrameToken GetGlobalFrameToken() const { return {{frame}}; }
  WeakDocumentPtr GetWeakDocumentPtr() { return WeakDocumentPtr(this, alive_); }
  FrameTreeNodeId GetFrameTreeNodeId() const { return {tree_node}; }
  bool active = true;
  base::UnguessableToken frame, document;
  int tree_node = 1;

 private:
  mutable TestToken frame_token_, document_token_;
  std::shared_ptr<int> alive_ = std::make_shared<int>(0);
};
class WebContents {
 public:
  static WebContents* FromRenderFrameHost(RenderFrameHost* frame) {
    static WebContents contents;
    contents.main_ = frame;
    return &contents;
  }
  RenderFrameHost* GetPrimaryMainFrame() const { return main_; }
  WebContents* GetOutermostWebContents() { return this; }

 private:
  RenderFrameHost* main_ = nullptr;
};
struct TestProcess {
  int pid = 0;
  bool IsValid() const { return pid != 0; }
  int Pid() const { return pid; }
};
class ChildProcessId {
 public:
  static ChildProcessId FromUnsafeValue(int value) { return ChildProcessId(value); }
  int GetUnsafeValue() const { return value_; }

 private:
  explicit ChildProcessId(int value) : value_(value) {}
  int value_;
};
class ChildProcessSecurityPolicy {
 public:
  static ChildProcessSecurityPolicy* GetInstance() {
    static ChildProcessSecurityPolicy policy;
    return &policy;
  }
  bool HasWebUIBindings(ChildProcessId child_id) const {
    return webui.contains(child_id.GetUnsafeValue());
  }
  std::string GetProcessLockScheme(int child_id) const {
    const auto lock = locks.find(child_id);
    return lock == locks.end() ? std::string() : lock->second;
  }
  std::set<int> webui;
  std::map<int, std::string> locks;
};
class RenderProcessHost {
 public:
  static RenderProcessHost* FromID(int id) {
    auto& process = Instance();
    return id == process.id && process.present ? &process : nullptr;
  }
  static RenderProcessHost& Instance() {
    static RenderProcessHost process;
    return process;
  }
  const TestProcess& GetProcess() const { return process_; }
  template <class Callback>
  void ForEachRenderFrameHost(Callback&& callback) {
    for (auto* frame : frames)
      callback(frame);
  }
  bool IsUnused() const { return unused; }
  int id = 1;
  bool present = true;
  bool unused = false;
  std::vector<RenderFrameHost*> frames;
  TestProcess process_{123};
};
}  // namespace content
