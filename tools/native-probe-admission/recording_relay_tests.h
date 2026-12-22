// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// The complete recording from the browser to the disk, end to end: the real
// recorder service as a separate process, the browser's relay
// (browser/native_recording_relay.cc) asking it for rings over its socket, the
// renderer's sink claiming them, V8's own stream writer filling them, and the
// real verifier reading what reached the disk. Chromium's process model, Mojo
// and the sandbox are the only parts that are not real here.

#pragma once

#ifdef NDEBUG
#error "These checks run their effects inside assert: build without NDEBUG."
#endif

#include <netinet/in.h>
#include <sys/un.h>

#include <poll.h>

#include <condition_variable>
#include <fstream>
#include <functional>

#include "brave/components/reverse_engineering_browser/browser/native_recording_relay.h"
#include "reb/local_ipc.hpp"
#include "reb/recording_format.hpp"
#include "reb/recording_verify.hpp"
#include "recording_process_support.hpp"
#include "recording_sink_tests.h"

namespace {
namespace recording_tests {

namespace rt = reb::recording::test;
using reb::NativeRecordingRelay;

void SetSwitches(const std::string& socket, const std::string& token) {
  base::CommandLine::ForCurrentProcess()->Set(
      {{"reb-recorder-socket", socket}, {"reb-broker-token-file", token}});
}

// Where the recorder binary is: a sibling of the folder the test binary would
// sit in (tests/recording_process_support.hpp finds programs that way).
void LocateRecorder() {
  const char* const path = std::getenv("REB_RECORDER_BINARY");
  assert(path != nullptr && "set REB_RECORDER_BINARY to the built reb-recorder");
  rt::self_path = rt::DirectoryOf(path) + "/tests/native-probe-admission";
  assert(rt::SiblingBinary("reb-recorder") == path);
}

std::string ReadTextFile(const std::string& path) {
  std::ifstream file(path, std::ios::binary);
  return std::string((std::istreambuf_iterator<char>(file)), std::istreambuf_iterator<char>());
}

// A recorder that is not the real one: it takes one connection, reads the hello
// and runs `serve` on it. It stands for a recorder that answers wrongly.
class FakeRecorder final {
 public:
  FakeRecorder(const std::string& directory, std::function<void(int)> serve)
      : socket_path_(directory + "/fake.sock"), token_path_(directory + "/fake-token") {
    reb::LocalIpcToken token{};
    std::string error;
    assert(reb::LoadOrCreateLocalIpcToken(token_path_, token, error));
    listener_ = reb::ListenOnLocalSocket(socket_path_, error);
    assert(listener_ >= 0);
    thread_ = std::thread([this, serve = std::move(serve)] {
      pollfd wait{listener_, POLLIN, 0};
      if (::poll(&wait, 1, 15000) <= 0) {
        return;
      }
      const int connection = ::accept(listener_, nullptr, nullptr);
      if (connection < 0) {
        return;
      }
      reb::LocalIpcHello hello;
      std::string read_error;
      if (reb::ReadExact(connection, std::as_writable_bytes(std::span(&hello, 1)), read_error)) {
        serve(connection);
      }
      ::close(connection);
    });
  }
  ~FakeRecorder() {
    thread_.join();
    ::close(listener_);
  }
  FakeRecorder(const FakeRecorder&) = delete;
  FakeRecorder& operator=(const FakeRecorder&) = delete;
  const std::string& socket_path() const { return socket_path_; }
  const std::string& token_path() const { return token_path_; }

 private:
  std::string socket_path_;
  std::string token_path_;
  int listener_ = -1;
  std::thread thread_;
};

reb::recording::RecorderRequest ReadRequest(const int connection) {
  reb::recording::RecorderRequest request;
  std::string error;
  assert(reb::ReadExact(connection, std::as_writable_bytes(std::span(&request, 1)), error));
  return request;
}

// Sends `reply` with `descriptors` open files in the same message, as the
// recorder sends rings.
void SendReply(const int connection,
               const reb::recording::RecorderReply& reply,
               const std::size_t descriptors) {
  std::vector<int> files;
  for (std::size_t index = 0; index < descriptors; ++index) {
    files.push_back(::open("/dev/null", O_RDONLY));
  }
  ::iovec vector{const_cast<reb::recording::RecorderReply*>(&reply), sizeof(reply)};
  alignas(::cmsghdr) char control[CMSG_SPACE(sizeof(int) * 8)] = {};
  ::msghdr message{};
  message.msg_iov = &vector;
  message.msg_iovlen = 1;
  if (!files.empty()) {
    message.msg_control = control;
    message.msg_controllen =
        static_cast<decltype(message.msg_controllen)>(CMSG_SPACE(sizeof(int) * files.size()));
    ::cmsghdr* const header = CMSG_FIRSTHDR(&message);
    header->cmsg_level = SOL_SOCKET;
    header->cmsg_type = SCM_RIGHTS;
    header->cmsg_len =
        static_cast<decltype(header->cmsg_len)>(CMSG_LEN(sizeof(int) * files.size()));
    std::memcpy(CMSG_DATA(header), files.data(), sizeof(int) * files.size());
  }
  assert(::sendmsg(connection, &message, 0) == static_cast<::ssize_t>(sizeof(reply)));
  for (const int file : files) {
    ::close(file);
  }
}

// The browser tells the recorder of a renderer before it asks for rings, and
// when it cannot, the recording must still learn that from the browser: the
// count of what failed goes to a file beside the recorder's socket, written
// after the failure by a task that may block and never by the thread that failed.
void RecordingRelayAnnouncesAndSaysWhenItCannot() {
  base::test_posted_tasks.clear();
  NativeRecordingRelay& relay = NativeRecordingRelay::Get();
  const rt::TempDirectory directory("announce-failure");
  const std::string socket_path = directory.path() + "/recorder.sock";
  const std::string status_path = socket_path + reb::recording::kBrowserStatusFileSuffix;
  const std::string token_path = directory.path() + "/token";
  reb::LocalIpcToken token{};
  std::string error;
  assert(reb::LoadOrCreateLocalIpcToken(token_path, token, error));
  SetSwitches(socket_path, token_path);
  assert(relay.StartSession(rt::kSessionId));

  // Nothing listens: the announce fails, is counted, and writes nothing yet.
  assert(!relay.AnnounceProcess(5, 4100));
  assert(relay.counters().announces == 0 && relay.counters().announces_failed == 1);
  assert(!std::filesystem::exists(status_path));
  base::RunPostedTasks();
  reb::recording::BrowserStatus status;
  assert(reb::recording::ParseBrowserStatus(ReadTextFile(status_path), status, error));
  assert(status.announces_failed == 1 && status.grants_failed == 0 && status.grants_short == 0);

  // A grant that cannot be made is counted and written in its turn.
  assert(relay.GrantRings(5, 1, 1).rings.empty());
  base::RunPostedTasks();
  assert(reb::recording::ParseBrowserStatus(ReadTextFile(status_path), status, error));
  assert(status.announces_failed == 1 && status.grants_failed == 1 && status.grants_short == 0);
  relay.StopSession();
  assert(!relay.AnnounceProcess(6, 0) && relay.counters().announces == 0);
  std::cout << "PASS recording relay announce: a failed announce or grant is counted, and the "
               "count reaches the status file from a task that may block\n";
}

// A reply that does not agree with itself is not acted on, and a recorder that
// answers an announce with anything but ok did not list the process.
void RecordingRelayRefusesAReplyThatDisagreesWithItself() {
  base::test_posted_tasks.clear();
  NativeRecordingRelay& relay = NativeRecordingRelay::Get();
  using reb::recording::RecorderReply;
  using reb::recording::RecorderRequestKind;
  using reb::recording::RecorderStatus;

  // Two rings said, one descriptor sent; then one said and two sent.
  for (const std::pair<std::uint32_t, std::size_t> shape :
       {std::pair<std::uint32_t, std::size_t>{2, 1}, std::pair<std::uint32_t, std::size_t>{1, 2}}) {
    const rt::TempDirectory directory("reply-disagrees");
    FakeRecorder recorder(directory.path(), [&](const int connection) {
      const auto request = ReadRequest(connection);
      assert(request.kind == RecorderRequestKind::kGrant);
      RecorderReply reply;
      reply.ring_count = shape.first;
      SendReply(connection, reply, shape.second);
    });
    SetSwitches(recorder.socket_path(), recorder.token_path());
    assert(relay.StartSession(rt::kSessionId));
    const auto grant = relay.GrantRings(1, 1, 1);
    assert(grant.rings.empty());
    assert(relay.counters().grants == 0 && relay.counters().grants_failed == 1);
    assert(relay.counters().rings_granted == 0);
    // The browser says so in the status file, from the task that may block.
    base::RunPostedTasks();
    reb::recording::BrowserStatus status;
    std::string error;
    assert(reb::recording::ParseBrowserStatus(
        ReadTextFile(recorder.socket_path() + reb::recording::kBrowserStatusFileSuffix), status,
        error));
    assert(status.grants_failed == 1 && status.announces_failed == 0);
    relay.StopSession();
  }

  // An announce the recorder refuses is not an announce that happened.
  {
    const rt::TempDirectory directory("announce-refused");
    FakeRecorder recorder(directory.path(), [&](const int connection) {
      const auto request = ReadRequest(connection);
      assert(request.kind == RecorderRequestKind::kAnnounce && request.owner == 9 &&
             request.process_id == 4300);
      RecorderReply reply;
      reply.status = RecorderStatus::kStopped;
      SendReply(connection, reply, 0);
    });
    SetSwitches(recorder.socket_path(), recorder.token_path());
    assert(relay.StartSession(rt::kSessionId));
    assert(!relay.AnnounceProcess(9, 4300));
    assert(relay.counters().announces == 0 && relay.counters().announces_failed == 1);
    base::RunPostedTasks();
    reb::recording::BrowserStatus status;
    std::string error;
    assert(reb::recording::ParseBrowserStatus(
        ReadTextFile(recorder.socket_path() + reb::recording::kBrowserStatusFileSuffix), status,
        error));
    assert(status.announces_failed == 1 && status.grants_failed == 0);
    relay.StopSession();
  }

  // An announce the recorder lists, and no file for a recording that had no
  // trouble.
  {
    const rt::TempDirectory directory("announce-listed");
    FakeRecorder recorder(directory.path(), [&](const int connection) {
      const auto request = ReadRequest(connection);
      assert(request.kind == RecorderRequestKind::kAnnounce);
      SendReply(connection, RecorderReply{}, 0);
    });
    SetSwitches(recorder.socket_path(), recorder.token_path());
    assert(relay.StartSession(rt::kSessionId));
    assert(relay.AnnounceProcess(9, 4300));
    assert(relay.counters().announces == 1 && relay.counters().announces_failed == 0);
    base::RunPostedTasks();
    assert(!std::filesystem::exists(recorder.socket_path() +
                                    reb::recording::kBrowserStatusFileSuffix));
    relay.StopSession();
  }
  base::test_posted_tasks.clear();
  std::cout << "PASS recording relay replies: a reply whose descriptors differ from its rings is "
               "refused, and an announce the recorder refuses is counted\n";
}

// The relay starts a complete recording only with both switches the launcher
// passes, answers an invalid request without asking anyone, and never grants
// when it did not start.
void RecordingRelayNeedsItsSwitches() {
  NativeRecordingRelay& relay = NativeRecordingRelay::Get();
  base::CommandLine::ForCurrentProcess()->Set({});
  assert(!relay.StartSession(7) && !relay.active());
  base::CommandLine::ForCurrentProcess()->Set({{"reb-recorder-socket", "/nonexistent"}});
  assert(!relay.StartSession(7) && !relay.active());
  base::CommandLine::ForCurrentProcess()->Set({{"reb-broker-token-file", "/nonexistent"}});
  assert(!relay.StartSession(7) && !relay.active());

  const auto grant = relay.GrantRings(1, 1, 1);
  assert(grant.rings.empty() && grant.requested == 2);
  assert(relay.counters().grants_failed == 1 && relay.counters().grants == 0);

  // A recorder that is not there fails at once and is not asked again at once.
  SetSwitches("/nonexistent/recorder.sock", "/nonexistent/token");
  assert(relay.StartSession(7) && relay.active());
  const auto start = std::chrono::steady_clock::now();
  assert(relay.GrantRings(1, 1, 1).rings.empty());
  assert(relay.GrantRings(1, 1, 1).rings.empty());
  assert(std::chrono::steady_clock::now() - start < std::chrono::seconds(1));
  assert(relay.counters().grants_failed == 2);
  assert(relay.GrantRings(1, 0, 0).status == reb::recording::RecorderStatus::kInvalid);
  assert(relay.GrantRings(1, reb::recording::kMaxRingsPerGrant, 1).status ==
         reb::recording::RecorderStatus::kInvalid);
  relay.StopSession();
  assert(!relay.active() && relay.GrantRings(1, 1, 0).rings.empty());
  std::cout << "PASS recording relay: starts only with both switches, refuses an invalid request, "
               "and fails at once, once, when the recorder is not there\n";
}

// A recorder that takes the request and never answers costs the browser thread
// one bounded wait, then the relay stops asking until the session is started
// again; it never hangs the thread for good.
void RecordingRelayDoesNotWaitForeverForAStalledRecorder() {
  const rt::TempDirectory directory("stall");
  const std::string socket_path = directory.path() + "/stall.sock";
  const std::string token_path = directory.path() + "/token";
  reb::LocalIpcToken token{};
  std::string error;
  assert(reb::LoadOrCreateLocalIpcToken(token_path, token, error));
  const int listener = ::socket(AF_UNIX, SOCK_STREAM, 0);
  sockaddr_un address{};
  address.sun_family = AF_UNIX;
  std::copy(socket_path.begin(), socket_path.end(), address.sun_path);
  assert(::bind(listener, reinterpret_cast<const sockaddr*>(&address),
                static_cast<socklen_t>(sizeof(address))) == 0);
  assert(::listen(listener, 4) == 0);
  std::atomic<int> accepted{-1};
  std::thread server([&] { accepted = ::accept(listener, nullptr, nullptr); });

  NativeRecordingRelay& relay = NativeRecordingRelay::Get();
  SetSwitches(socket_path, token_path);
  assert(relay.StartSession(rt::kSessionId));
  auto start = std::chrono::steady_clock::now();
  assert(relay.GrantRings(1, 1, 1).rings.empty());
  const auto waited = std::chrono::steady_clock::now() - start;
  assert(waited > std::chrono::milliseconds(4000) && waited < std::chrono::seconds(8));
  start = std::chrono::steady_clock::now();
  assert(relay.GrantRings(1, 1, 1).rings.empty());
  assert(std::chrono::steady_clock::now() - start < std::chrono::milliseconds(500));
  assert(relay.counters().grants_failed == 2);
  server.join();
  if (accepted.load() >= 0) {
    ::close(accepted.load());
  }
  ::close(listener);
  relay.StopSession();
  std::cout << "PASS recording relay: a recorder that never answers costs one bounded wait\n";
}

// A release is sent and never answered, and a connection that cannot take it
// now does not make the browser thread wait: the request is counted as not sent
// and the connection is kept for the requests that follow. A recorder that
// never reads again fills the connection's buffer; a release that waited for
// room would then hang until the alarm below ends the test.
void RecordingRelayReleaseNeverWaits() {
  using reb::recording::RecorderReply;
  using reb::recording::RecorderRequestKind;
  const rt::TempDirectory directory("release-stall");
  std::atomic<bool> finished{false};
  FakeRecorder recorder(directory.path(), [&](const int connection) {
    const auto request = ReadRequest(connection);
    assert(request.kind == RecorderRequestKind::kAnnounce);
    SendReply(connection, RecorderReply{}, 0);
    while (!finished.load()) {
      ::usleep(10'000);
    }
  });
  NativeRecordingRelay& relay = NativeRecordingRelay::Get();
  SetSwitches(recorder.socket_path(), recorder.token_path());
  assert(relay.StartSession(rt::kSessionId));
  ::alarm(30);
  assert(relay.AnnounceProcess(3, 4200));
  std::chrono::steady_clock::duration slowest{};
  std::uint32_t sent = 0;
  while (relay.counters().releases_failed == 0 && sent < 1'000'000) {
    const auto start = std::chrono::steady_clock::now();
    relay.ReleaseRings(3, false);
    slowest = std::max(slowest, std::chrono::steady_clock::now() - start);
    ++sent;
  }
  ::alarm(0);
  // The buffer filled, and no release waited for room.
  assert(relay.counters().releases_failed > 0 && sent > 1);
  assert(slowest < std::chrono::milliseconds(200));
  // The connection was kept: a full buffer is not a broken connection.
  assert(relay.counters().announces == 1 && relay.counters().announces_failed == 0);
  finished = true;
  relay.StopSession();
  base::test_posted_tasks.clear();
  std::cout << "PASS recording relay release: sent without an answer, and never waits for a "
               "connection that is full\n";
}

// Two threads of one renderer record through rings the relay brought from the
// real recorder; the recorder stops; the verifier finds the recording whole.
void RecordingChainReachesTheDisk() {
  LocateRecorder();
  reb_test::SetRecordingFlag(true);
  const rt::TempDirectory directory("chain");
  const std::string recording = directory.path() + "/recording";
  rt::RecorderProcess recorder(recording, directory.path());
  NativeRecordingRelay& relay = NativeRecordingRelay::Get();
  SetSwitches(directory.path() + "/recorder.sock", directory.path() + "/token");
  assert(relay.StartSession(rt::kSessionId));

  assert(relay.AnnounceProcess(7, 4242));
  NativeRecordingRelay::Grant grant = relay.GrantRings(7, 1, 1);
  assert(grant.status == reb::recording::RecorderStatus::kOk && grant.rings.size() == 2);
  assert(relay.counters().grants == 1 && relay.counters().rings_granted == 2);
  assert(relay.counters().announces == 1 && relay.counters().announces_failed == 0);

  // The renderer is configured for the session the rings belong to.
  NativeProbeQueue queue;
  transport.Configure(rt::kSessionId, reb::kAllNativeProbeCategoryMask, kForever, false,
                      {&queue, sizeof(queue)}, 0, {}, {}, {}, false, true, false, true);
  transport.GrantRecordingRings(rt::kSessionId, std::move(grant.rings));

  // The main thread records events through the real sink. Its stream holds
  // the isolate's own words (the stream_begin and the entries below), the
  // copies of the events, and its end.
  constexpr int kMainEvents = 40;
  constexpr int kWorkerEvents = 25;
  v8::Isolate* const isolate = reb_test::NewIsolate(true, /*coverage=*/3);
  NativeRecording::Get().AttachIsolate(isolate, NativeRecordingThreadKind::kMain);
  assert(v8::IsNativeRecording(isolate));
  std::thread worker([&] {
    v8::Isolate* const worker_isolate = reb_test::NewIsolate(true, /*coverage=*/3);
    NativeRecording::Get().AttachIsolate(worker_isolate,
                                         NativeRecordingThreadKind::kDedicatedWorker);
    std::atomic<std::uint64_t> observed{0};
    for (int index = 0; index < kWorkerEvents; ++index) {
      observed = 0;
      Record(observed);
      const std::uint64_t entry[] = {static_cast<std::uint64_t>(index)};
      v8::AppendNativeRecord(worker_isolate, v8::NativeRecordKind::kJsFunction, 2, entry, 1);
    }
    NativeRecording::Get().DetachIsolate(worker_isolate);
    reb_test::DeleteIsolate(worker_isolate);
  });
  std::atomic<std::uint64_t> observed{0};
  std::vector<NativeProbeEvent> emitted;
  for (int index = 0; index < kMainEvents; ++index) {
    observed = 0;
    Record(observed);
    const std::uint64_t entry[] = {static_cast<std::uint64_t>(index), 1, 2, 3};
    v8::AppendNativeRecord(isolate, v8::NativeRecordKind::kJsFunction, 1, entry, 4);
    NativeProbeEvent event;
    while (queue.TryPop(event)) {
      // The worker's events come through the same queue; the main thread's carry
      // its own thread id in the real browser. Here keep every event in order.
      emitted.push_back(event);
    }
  }
  worker.join();
  NativeRecording::Get().DetachIsolate(isolate);
  reb_test::DeleteIsolate(isolate);
  NativeProbeEvent rest;
  while (queue.TryPop(rest)) {
    emitted.push_back(rest);
  }
  assert(emitted.size() == kMainEvents + kWorkerEvents);

  // The browser's spare renderer ends too, with rings no thread took. The
  // browser says it never got a page, so the recording is still whole.
  assert(relay.AnnounceProcess(9, 0));
  assert(relay.GrantRings(9, 1, 1).rings.size() == 2);
  relay.ReleaseRings(9, true);

  // The recorder sends no answer to a release, so the browser waits for none.
  const auto release_start = std::chrono::steady_clock::now();
  relay.ReleaseRings(7, false);
  assert(std::chrono::steady_clock::now() - release_start < std::chrono::milliseconds(100));
  assert(relay.counters().releases_failed == 0);
  base::RunPostedTasks();
  assert(!std::filesystem::exists(directory.path() + "/recorder.sock" +
                                  reb::recording::kBrowserStatusFileSuffix));
  relay.StopSession();
  transport.Disable();
  const int status = recorder.Stop();
  assert(status == 0);

  const reb::recording::VerifyReport report = reb::recording::VerifyRecording(recording);
  if (!report.complete()) {
    std::cerr << reb::recording::FormatReport(report);
  }
  assert(report.complete() && report.streams.size() == 2);
  const reb::recording::Manifest manifest = rt::ReadManifestFile(recording);
  assert(manifest.closed && manifest.streams.size() == 2);
  assert(manifest.processes.size() == 2 && manifest.processes[0].owner == 7 &&
         manifest.processes[0].process_id == 4242 && manifest.processes[0].rings == 2 &&
         !manifest.processes[0].unused);
  assert(manifest.processes[1].owner == 9 && manifest.processes[1].unused);
  std::size_t main_events = 0;
  std::size_t worker_events = 0;
  for (const auto& stream : manifest.streams) {
    assert(stream.state == reb::recording::StreamState::kEnded && stream.discarded_words == 0);
    const Words words = rt::ReadStreamWords(recording, stream.stream);
    assert(words.size() == stream.words);
    std::size_t events = 0;
    std::size_t entries = 0;
    const std::vector<StreamRecord> records = Records(words);
    assert(!records.empty() && records.front().kind == kStreamBeginRecord &&
           records.back().kind == kStreamEndRecord);
    for (const StreamRecord& record : records) {
      if (record.kind == kEventRecord) {
        ++events;
        // Each copy is one of the events the queue carried, whole.
        bool found = false;
        for (const NativeProbeEvent& event : emitted) {
          found = found || record.body == EventWords(event);
        }
        assert(found);
      } else if (record.kind == kJsFunctionRecord) {
        ++entries;
      }
    }
    if (stream.thread_kind == static_cast<std::uint32_t>(rec::kThreadMain)) {
      main_events = events;
      assert(entries == kMainEvents);
    } else {
      assert(stream.thread_kind == static_cast<std::uint32_t>(rec::kThreadDedicatedWorker));
      worker_events = events;
      assert(entries == kWorkerEvents);
    }
  }
  assert(main_events == kMainEvents && worker_events == kWorkerEvents);
  std::cout << "PASS recording chain: relay, recorder process, sink, V8's writer and the verifier "
               "agree on two whole streams and every event\n";
}

// A second isolate on a thread that already has a stream has no stream of its
// own (one stream is one isolate). The recording the real recorder closes says
// so: the first isolate's stream is whole, and the recording is not complete,
// with a reason that names the process.
void RecordingChainNamesASecondIsolate() {
  LocateRecorder();
  reb_test::SetRecordingFlag(true);
  const rt::TempDirectory directory("second-isolate");
  const std::string recording = directory.path() + "/recording";
  rt::RecorderProcess recorder(recording, directory.path());
  NativeRecordingRelay& relay = NativeRecordingRelay::Get();
  SetSwitches(directory.path() + "/recorder.sock", directory.path() + "/token");
  assert(relay.StartSession(rt::kSessionId));
  assert(relay.AnnounceProcess(8, 4343));
  NativeRecordingRelay::Grant grant = relay.GrantRings(8, 1, 0);
  assert(grant.status == reb::recording::RecorderStatus::kOk && grant.rings.size() == 1);

  NativeProbeQueue queue;
  transport.Configure(rt::kSessionId, reb::kAllNativeProbeCategoryMask, kForever, false,
                      {&queue, sizeof(queue)}, 0, {}, {}, {}, false, true, false, true);
  transport.GrantRecordingRings(rt::kSessionId, std::move(grant.rings));
  v8::Isolate* const first = reb_test::NewIsolate(true, /*coverage=*/3);
  NativeRecording::Get().AttachIsolate(first, NativeRecordingThreadKind::kMain);
  assert(v8::IsNativeRecording(first));
  const std::uint32_t unserved_before = NativeRecording::Get().stats().unserved;
  v8::Isolate* const second = reb_test::NewIsolate(true, /*coverage=*/3);
  NativeRecording::Get().AttachIsolate(second, NativeRecordingThreadKind::kMain);
  assert(NativeRecording::Get().stats().unserved == unserved_before + 1);
  NativeRecording::Get().DetachIsolate(second);
  reb_test::DeleteIsolate(second);
  const std::uint64_t entry[] = {1};
  v8::AppendNativeRecord(first, v8::NativeRecordKind::kJsFunction, 1, entry, 1);
  NativeRecording::Get().DetachIsolate(first);
  reb_test::DeleteIsolate(first);
  relay.ReleaseRings(8, false);
  relay.StopSession();
  transport.Disable();
  assert(recorder.Stop() == 0);

  const reb::recording::Manifest manifest = rt::ReadManifestFile(recording);
  assert(manifest.closed && manifest.streams.size() == 1 &&
         manifest.streams[0].state == reb::recording::StreamState::kEnded);
  bool named = false;
  for (const std::string& reason : manifest.incomplete) {
    named = named || reason.find("1 thread found no free ring") != std::string::npos;
  }
  if (!named) {
    for (const std::string& reason : manifest.incomplete) {
      std::cerr << "reason: " << reason << "\n";
    }
  }
  assert(named);
  const reb::recording::VerifyReport report = reb::recording::VerifyRecording(recording);
  assert(!report.complete());
  assert(report.streams.size() == 1 && report.streams[0].whole());
  std::cout << "PASS recording chain: a second isolate on a thread makes the recording not "
               "complete, with the process named, and leaves the first isolate's stream whole\n";
}

}  // namespace recording_tests
}  // namespace
