// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// The browser's half of the Console, compiled and run without a browser: the
// real session on its real socket, over pages that answer, do not answer, and
// go away. The browser connects its Console once, so whatever a page does the
// owner must get an answer and the connection must stay.
#include <fcntl.h>
#include <poll.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

#include <algorithm>
#include <chrono>
#include <future>
#include <memory>
#include <string>
#include <string_view>
#include <vector>

#include "brave/components/reverse_engineering_browser/browser/native_console_session.h"
#include "brave/components/reverse_engineering_browser/common/native_console_io.h"
#include "brave/components/reverse_engineering_browser/common/native_console_protocol.h"
#include "brave/components/reverse_engineering_browser/common/native_console_turn.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_ipc.h"
#include "case_runner.h"
#include "console_stubs.h"

namespace stand_in {
namespace {

using std::chrono::milliseconds;
using Clock = std::chrono::steady_clock;
using Operation = reb::NativeConsoleOperation;
using Status = reb::NativeConsoleStatus;
using Type = reb::NativeConsoleType;

// The renderer's end: what a page does with a command.
class PageAgent final : public reb::mojom::NativeConsoleAgent,
                        public reb::mojom::NativeConsoleControl {
 public:
  explicit PageAgent(content::RenderFrame* frame) {
    frame->GetAssociatedInterfaceRegistry()->AddInterface<reb::mojom::NativeConsoleAgent>(
        base::BindRepeating(&PageAgent::Bind, base::Unretained(this)));
  }
  ~PageAgent() override {
    control_.reset();
    receiver_.reset();
  }

  // Ends the oldest command the page still holds.
  void Finish(Status status, Type type, const std::string& text) {
    EvaluateCallback answer = std::move(held.front());
    held.erase(held.begin());
    std::move(answer).Run(static_cast<std::uint16_t>(status), static_cast<std::uint16_t>(type),
                          text);
  }

  std::vector<EvaluateCallback> held;
  bool keeps_runtime = false;
  std::vector<std::uint64_t> stops;
  int asked = 0;
  // Commands that ran, and those that found their turn gone.
  std::vector<std::uint64_t> ran;
  std::vector<std::uint64_t> refused;

 private:
  void Bind(mojo::PendingAssociatedReceiver<reb::mojom::NativeConsoleAgent> receiver) {
    ++asked;
    receiver_.reset();
    receiver_.Bind(std::move(receiver));
  }
  void BindControl(mojo::PendingReceiver<reb::mojom::NativeConsoleControl> control) override {
    control_.reset();
    control_.Bind(std::move(control), nullptr);
  }
  // What renderer/native_console_agent.cc does before anything of a command
  // runs.
  bool Begins(std::uint64_t request_id,
              const base::UnsafeSharedMemoryRegion& turn,
              RuntimeCallback& callback) {
    auto mapping = turn.Map();
    auto* const word = mapping.GetMemoryAs<reb::NativeConsoleTurnWord>();
    Check(word != nullptr, "a command that comes with its word");
    if (reb::BeginNativeConsoleTurn(*word)) {
      ran.push_back(request_id);
      return true;
    }
    refused.push_back(request_id);
    std::move(callback).Run(static_cast<std::uint16_t>(Status::kStopped),
                            static_cast<std::uint16_t>(Type::kUndefined),
                            reb::kNativeConsoleNeverBegan);
    return false;
  }
  void Runtime(const base::UnguessableToken&,
               std::uint64_t request_id,
               base::UnsafeSharedMemoryRegion turn,
               const std::string&,
               RuntimeCallback callback) override {
    if (!Begins(request_id, turn, callback)) {
      return;
    }
    held.push_back(std::move(callback));
    if (!keeps_runtime) {
      Finish(Status::kOk, Type::kRuntime, R"({"status":"ok"})");
    }
  }
  void Evaluate(const base::UnguessableToken&,
                std::uint64_t request_id,
                base::UnsafeSharedMemoryRegion turn,
                const std::string& source,
                EvaluateCallback callback) override {
    if (source == "for another document") {
      // The renderer looks at the document before it takes the turn.
      std::move(callback).Run(static_cast<std::uint16_t>(Status::kStaleTarget),
                              static_cast<std::uint16_t>(Type::kUndefined), "changed before it");
      return;
    }
    if (!Begins(request_id, turn, callback)) {
      return;
    }
    held.push_back(std::move(callback));
    if (source != "hold") {
      Finish(Status::kOk, Type::kString, source);
    }
  }
  void Stop(std::uint64_t request_id) override { stops.push_back(request_id); }

  mojo::AssociatedReceiver<reb::mojom::NativeConsoleAgent> receiver_{this};
  mojo::Receiver<reb::mojom::NativeConsoleControl> control_{this};
};

struct Frame {
  content::RenderFrameHost host;
  blink::WebLocalFrame web;
  std::shared_ptr<content::RenderFrame> render;
  std::unique_ptr<PageAgent> agent;
};

struct Answer {
  bool arrived = false;
  reb::NativeConsoleResponse header;
  std::string text;
  // Of a listing.
  std::vector<std::uint64_t> targets;
};

class Browser {
 public:
  Browser() : folder_(MakeCaseFolder()) {
    context_.path = base::FilePath(folder_ + "/profile/Default");
    contents_.title = u"Owned page";
  }

  // The owner is there before the browser starts, as the back end's bridge is.
  void Start() {
    listener_ = base::ScopedFD(socket(AF_UNIX, SOCK_STREAM, 0));
    sockaddr_un address{};
    address.sun_family = AF_UNIX;
    const std::string path = folder_ + "/s";
    std::ranges::copy(path, address.sun_path);
    Check(
        bind(listener_.get(), reinterpret_cast<const sockaddr*>(&address), sizeof(address)) == 0 &&
            chmod(path.c_str(), 0600) == 0 && listen(listener_.get(), 1) == 0,
        "a socket for the owner");
    const std::string token = folder_ + "/t";
    const base::ScopedFD file(open(token.c_str(), O_WRONLY | O_CREAT, 0600));
    const std::string secret(reb::kNativeProbeLocalIpcTokenSize * 2, 'a');
    Check(write(file.get(), secret.data(), secret.size()) == static_cast<ssize_t>(secret.size()),
          "a token file");
    auto* const line = base::CommandLine::ForCurrentProcess();
    line->AppendSwitchASCII(reb::kNativeConsoleSwitch, "");
    line->AppendSwitchASCII(reb::kNativeConsoleLiveBindingSwitch, "");
    line->AppendSwitchASCII("reb-native-console-socket", path);
    line->AppendSwitchASCII("reb-native-console-token-file", token);
    line->AppendSwitchASCII("reb-native-console-session-id", "7");
    line->AppendSwitchASCII("user-data-dir", folder_ + "/profile");
    top = &Add("http://owned.test/");
    child = &Add("http://owned.test/child", top);
    reb::StartNativeConsoleSession(base::BindOnce([](bool* told) { *told = true; }, &retired));
  }
  void Accept() {
    owner_ = base::ScopedFD(accept(listener_.get(), nullptr, nullptr));
    reb::NativeProbeLocalIpcHello hello;
    Check(reb::NativeConsoleRead(owner_.get(), reb::NativeConsoleBytes(hello),
                                 Clock::now() + std::chrono::seconds(5)) &&
              hello.session_id == 7,
          "the browser connects to its owner");
  }
  void CloseOwner() { owner_ = base::ScopedFD(); }

  // Main thread.
  Frame& Add(const std::string& url, Frame* parent = nullptr) {
    frames_.push_back(std::make_unique<Frame>());
    Frame& added = *frames_.back();
    added.host.url = GURL(url);
    added.host.contents = &contents_;
    added.host.context = &context_;
    added.host.parent = parent ? &parent->host : nullptr;
    content::RenderProcessHost::frames.push_back(&added.host);
    Commit(added);
    return added;
  }
  // A new document in the frame, on both sides.
  void Commit(Frame& frame) {
    LoseRenderer(frame);
    frame.web.document = blink::DocumentToken(base::UnguessableToken::Create());
    frame.host.document = frame.web.document;
    frame.host.document_data = std::make_shared<content::RenderFrameHost*>(&frame.host);
    frame.render = std::make_shared<content::RenderFrame>(&frame.web);
    frame.agent = std::make_unique<PageAgent>(frame.render.get());
    frame.host.interfaces = blink::AssociatedInterfaceProvider(frame.render);
  }
  // A resource of the frame's page has loaded.
  void Loads(Frame& frame) {
    blink::mojom::ResourceLoadInfo info;
    info.final_url = GURL("http://owned.test/resource");
    info.method = "GET";
    for (content::WebContentsObserver* const observer : std::vector(contents_.observers)) {
      observer->ResourceLoadComplete(&frame.host, content::GlobalRequestID(), info.final_url, info);
    }
  }
  // The renderer's half of a removed frame, before the browser hears of it.
  void LoseRenderer(Frame& frame) {
    frame.agent.reset();
    frame.render.reset();
  }

  void Do(std::function<void()> step) {
    std::promise<void> done;
    World::Get().Post(Queue::kUi, base::BindOnce(
                                      [](std::function<void()> run, std::promise<void>* told) {
                                        run();
                                        told->set_value();
                                      },
                                      std::move(step), &done));
    done.get_future().wait();
  }
  void Eventually(const std::function<bool()>& done, const std::string_view what) {
    const auto limit = Clock::now() + std::chrono::seconds(5);
    for (bool holds = false; !holds; std::this_thread::sleep_for(milliseconds(1))) {
      Do([&] { holds = done(); });
      Check(holds || Clock::now() < limit, what);
    }
  }

  std::uint64_t Send(const Operation operation,
                     const std::uint64_t target = 0,
                     const std::string& source = std::string()) {
    reb::NativeConsoleRequest request;
    request.operation = operation;
    request.request_id = operation == Operation::kStop ? last_request_ : ++last_request_;
    request.target_id = target;
    request.source_bytes = static_cast<std::uint32_t>(source.size());
    const auto deadline = Clock::now() + std::chrono::seconds(5);
    Check(reb::NativeConsoleWrite(owner_.get(), reb::NativeConsoleBytes(request), deadline) &&
              reb::NativeConsoleWrite(owner_.get(), std::as_bytes(std::span(source)), deadline),
          "the browser takes a request");
    return request.request_id;
  }
  // Whether the browser has begun to write an answer. Reads nothing of it, so
  // what a test does next is ordered after no read of the browser's own.
  bool Answering(const milliseconds within) {
    pollfd owner{owner_.get(), POLLIN, 0};
    return poll(&owner, 1, static_cast<int>(within.count())) == 1;
  }
  Answer Read(const milliseconds within) {
    Answer answer;
    if (!reb::NativeConsoleRead(owner_.get(), reb::NativeConsoleBytes(answer.header),
                                Clock::now() + within)) {
      return answer;
    }
    answer.arrived = true;
    Check(reb::NativeConsoleReadPayload(owner_.get(), answer.header.payload_bytes,
                                        milliseconds(2000), answer.text),
          "an answer that is whole");
    Check(reb::IsNativeConsoleResponse(answer.header, last_request_),
          "an answer to the request that was sent");
    if (answer.header.type == Type::kTargets) {
      const auto bytes = std::as_bytes(std::span(answer.text));
      for (std::size_t offset = 0; offset < bytes.size();) {
        reb::NativeConsoleTarget target;
        std::string_view origin;
        std::string_view label;
        std::string_view url;
        Check(reb::ReadNativeConsoleTarget(bytes, offset, target, origin, label, url),
              "a listing that is whole");
        answer.targets.push_back(target.id);
      }
    }
    return answer;
  }
  // Sends one request and waits for its answer for as long as a page needs.
  Answer List() {
    Send(Operation::kTargets);
    Answer answer = Read(kSoon);
    Check(answer.arrived && answer.header.type == Type::kTargets, "a listing, soon");
    return answer;
  }
  Answer Evaluate(const std::uint64_t target, const std::string& source) {
    Send(Operation::kEvaluate, target, source);
    Answer answer = Read(kSoon);
    Check(answer.arrived, "an answer, soon");
    return answer;
  }

  static constexpr milliseconds kSoon{1500};

  Frame* top = nullptr;
  Frame* child = nullptr;
  bool retired = false;

 private:
  const std::string folder_;
  base::ScopedFD listener_;
  base::ScopedFD owner_;
  content::BrowserContext context_;
  content::WebContents contents_;
  std::vector<std::unique_ptr<Frame>> frames_;
  std::uint64_t last_request_ = 0;
};

void CheckAnswer(const Answer& answer, const Status status, const std::string_view text) {
  Check(answer.arrived, "an answer");
  Check(answer.header.status == status && answer.text.find(text) != std::string::npos,
        "status " + std::to_string(static_cast<int>(status)) + " and \"" + std::string(text) +
            "\", not " + std::to_string(static_cast<int>(answer.header.status)) + " and \"" +
            answer.text + "\"");
}

// The connection is as good as it was.
void CheckGoesOn(Browser& browser) {
  const Answer listing = browser.List();
  Check(!listing.targets.empty(), "a page in the listing");
  CheckAnswer(browser.Evaluate(listing.targets.front(), "still here"), Status::kOk, "still here");
  Check(!browser.retired, "a session that goes on");
}

// A listing is the browser's own knowledge.

void ListingAsksNoPage(Browser& browser) {
  // A page in a dialog or a long loop, and a frame the renderer has not any
  // more while the browser still shows it.
  browser.Do([&] {
    World::Get().renderer_blocked = true;
    browser.LoseRenderer(*browser.child);
  });
  const Answer listing = browser.List();
  Check(listing.targets.size() == 2, "every page of the browser in the listing");
  Check(listing.header.flags == reb::kNativeConsoleStopAnswered,
        "a listing that is whole and says that a Stop is always answered");
  browser.Do([] { World::Get().renderer_blocked = false; });
  browser.Eventually([&] { return browser.top->agent->asked == 0; }, "a page that was not asked");
  CheckGoesOn(browser);
}

void ListingWhilePagesNavigate(Browser& browser) {
  std::uint64_t last = 0;
  for (int round = 0; round < 200; ++round) {
    // Every step of a navigation in turn.
    browser.Do([&] {
      switch (round % 4) {
        case 0:
          browser.LoseRenderer(*browser.top);
          break;
        case 1:
          browser.top->host.live = false;
          break;
        case 2:
          browser.top->host.live = true;
          browser.Commit(*browser.top);
          break;
        default:
          break;
      }
    });
    const Answer listing = browser.List();
    Check(listing.targets.size() == (round % 4 == 1 ? 1U : 2U), "the pages that are there");
    if (round % 4 == 2) {
      Check(listing.targets.front() > last, "a new document with a number of its own");
      last = listing.targets.front();
    } else if (round % 4 == 3) {
      Check(listing.targets.front() == last, "a document that keeps its number");
    }
  }
  CheckGoesOn(browser);
}

// A command waits for its page for as long as it runs, and never for a page
// that has gone.

void SlowCommandIsWaitedFor(Browser& browser) {
  browser.Send(Operation::kEvaluate, browser.List().targets.front(), "hold");
  Check(!browser.Read(milliseconds(2500)).arrived, "no answer while the page works");
  browser.Do([&] { browser.top->agent->Finish(Status::kOk, Type::kString, "worked"); });
  CheckAnswer(browser.Read(Browser::kSoon), Status::kOk, "worked");
  CheckGoesOn(browser);
}

void FrameWithoutARenderer(Browser& browser) {
  const std::uint64_t target = browser.List().targets.front();
  browser.Do([&] { browser.LoseRenderer(*browser.top); });
  browser.Send(Operation::kEvaluate, target, "1");
  Check(!browser.Read(milliseconds(600)).arrived, "no answer from a page that is not there");
  // The browser hears of it, and the owner does.
  browser.Do([&] { browser.Commit(*browser.top); });
  CheckAnswer(browser.Read(milliseconds(4000)), Status::kStaleTarget, "Document changed");
  CheckGoesOn(browser);
}

void DocumentGoesUnderACommand(Browser& browser) {
  browser.Send(Operation::kEvaluate, browser.List().targets.front(), "hold");
  browser.Eventually([&] { return browser.top->agent->held.size() == 1; }, "the command runs");
  // Kept for the back button: the renderer still has it and says nothing.
  browser.Do([&] {
    browser.top->host.lifecycle = content::RenderFrameHost::LifecycleState::kInBackForwardCache;
  });
  CheckAnswer(browser.Read(milliseconds(4000)), Status::kStaleTarget, "Document changed");
  // What the page says later goes nowhere.
  browser.Do([&] {
    browser.top->agent->Finish(Status::kOk, Type::kString, "late");
    browser.top->host.lifecycle = content::RenderFrameHost::LifecycleState::kActive;
  });
  CheckGoesOn(browser);
}

void AnswerOnItsWayIsTheAnswer(Browser& browser) {
  browser.Send(Operation::kEvaluate, browser.List().targets.front(), "hold");
  browser.Eventually([&] { return browser.top->agent->held.size() == 1; }, "the command runs");
  browser.Do([&] {
    browser.top->host.lifecycle = content::RenderFrameHost::LifecycleState::kPendingDeletion;
  });
  std::this_thread::sleep_for(milliseconds(400));
  browser.Do([&] { browser.top->agent->Finish(Status::kOk, Type::kString, "in time"); });
  CheckAnswer(browser.Read(Browser::kSoon), Status::kOk, "in time");
}

void RendererDisconnects(Browser& browser) {
  browser.Send(Operation::kEvaluate, browser.List().targets.front(), "hold");
  browser.Eventually([&] { return browser.top->agent->held.size() == 1; }, "the command runs");
  browser.Do([&] { browser.LoseRenderer(*browser.top); });
  CheckAnswer(browser.Read(Browser::kSoon), Status::kDisconnected, "Renderer disconnected");
  browser.Do([&] { browser.Commit(*browser.top); });
  CheckGoesOn(browser);
}

// Stop.

void StopIsAnswered(Browser& browser) {
  const std::uint64_t request =
      browser.Send(Operation::kEvaluate, browser.List().targets.front(), "hold");
  browser.Eventually([&] { return browser.top->agent->held.size() == 1; }, "the command runs");
  browser.Send(Operation::kStop);
  browser.Eventually([&] { return !browser.top->agent->stops.empty(); }, "the page is stopped");
  browser.Do([&] {
    Check(browser.top->agent->stops.front() == request, "a Stop of the command that runs");
    browser.top->agent->Finish(Status::kStopped, Type::kUndefined, "Stopped");
  });
  CheckAnswer(browser.Read(Browser::kSoon), Status::kStopped, "Stopped");
  CheckGoesOn(browser);
}

void StopIsNotAnswered(Browser& browser) {
  browser.Send(Operation::kEvaluate, browser.List().targets.front(), "hold");
  browser.Eventually([&] { return browser.top->agent->held.size() == 1; }, "the command runs");
  browser.Do([] { World::Get().renderer_blocked = true; });
  browser.Send(Operation::kStop);
  CheckAnswer(browser.Read(milliseconds(reb::kNativeConsoleStopMillis + 2000)), Status::kTimeout,
              "did not answer the Stop");
  // The connection is there for everything that needs no page.
  Check(browser.List().targets.size() == 2, "a listing while the page still works");
  browser.Do([&] {
    World::Get().renderer_blocked = false;
    browser.top->agent->Finish(Status::kOk, Type::kString, "late");
  });
  CheckGoesOn(browser);
}

// The page answers while the browser's own answer is on its way out: the owner
// reads that one whole, and nothing of the page's.
void PageAnswersUnderTheBrowsersAnswer(Browser& browser) {
  browser.Send(Operation::kEvaluate, browser.List().targets.front(), "hold");
  browser.Eventually([&] { return browser.top->agent->held.size() == 1; }, "the command runs");
  browser.Send(Operation::kStop);
  Check(browser.Answering(milliseconds(reb::kNativeConsoleStopMillis + 2000)),
        "an answer without the page");
  browser.Do(
      [&] { browser.top->agent->Finish(Status::kOk, Type::kString, std::string(1 << 20, 'x')); });
  CheckAnswer(browser.Read(Browser::kSoon), Status::kTimeout, "did not answer the Stop");
  CheckGoesOn(browser);
}

// Rules that are armed after the owner was told that nobody knows are kept for
// no later document, and what was kept stays.
void LateWatchKeepsNothing(Browser& browser) {
  const std::uint64_t target = browser.List().targets.front();
  const std::string watch = R"({"operation":"watch","keep":true,"rules":{"events":["click"]}})";
  const auto kept = [&] {
    const auto& scope = reb::NativeProbeSession::Get().kept;
    return scope ? scope->serial : 0;
  };
  browser.Send(Operation::kRuntime, target, watch);
  CheckAnswer(browser.Read(Browser::kSoon), Status::kOk, "top-frame");
  std::uint64_t first = 0;
  browser.Do([&] {
    first = kept();
    browser.top->agent->keeps_runtime = true;
  });
  Check(first != 0, "rules that are kept");
  browser.Send(Operation::kRuntime, target, watch);
  browser.Eventually([&] { return browser.top->agent->held.size() == 1; }, "the command runs");
  browser.Send(Operation::kStop);
  CheckAnswer(browser.Read(milliseconds(reb::kNativeConsoleStopMillis + 2000)), Status::kTimeout,
              "did not answer the Stop");
  browser.Do([&] {
    browser.top->agent->Finish(Status::kOk, Type::kRuntime, R"({"status":"ok"})");
    browser.top->agent->keeps_runtime = false;
  });
  // The page's answer has reached the browser before this one has.
  CheckGoesOn(browser);
  browser.Do([&] { Check(kept() == first, "the rules that were kept before"); });
}

// A command waits for a page that is busy, and until it began it can be taken
// back.

void BusyPage(Browser& browser, const bool busy) {
  browser.Do([busy] { World::Get().renderer_blocked = busy; });
}

void CommandWaitsForABusyPage(Browser& browser) {
  const std::uint64_t target = browser.List().targets.front();
  // Past every limit there is on the way to a page.
  constexpr milliseconds kLong{reb::kNativeConsoleStopMillis + 1000};
  for (const Operation operation : {Operation::kEvaluate, Operation::kRuntime}) {
    BusyPage(browser, true);
    const std::uint64_t request =
        browser.Send(operation, target, R"({"operation":"evaluate","source":"1"})");
    Check(!browser.Read(kLong).arrived, "no answer while the page is busy");
    browser.Do([&] { Check(browser.top->agent->ran.empty(), "nothing that ran"); });
    BusyPage(browser, false);
    CheckAnswer(browser.Read(Browser::kSoon), Status::kOk, "");
    browser.Do([&] {
      Check(std::exchange(browser.top->agent->ran, {}) == std::vector{request},
            "the command, once");
    });
  }
  CheckGoesOn(browser);
}

void StopBeforeItBegan(Browser& browser) {
  const std::uint64_t target = browser.List().targets.front();
  for (const Operation operation : {Operation::kEvaluate, Operation::kRuntime}) {
    BusyPage(browser, true);
    const std::uint64_t request =
        browser.Send(operation, target, R"({"operation":"evaluate","source":"1"})");
    Check(!browser.Read(milliseconds(700)).arrived, "no answer while the page is busy");
    browser.Send(Operation::kStop);
    const Answer answer = browser.Read(milliseconds(500));
    CheckAnswer(answer, Status::kStopped, "Stopped before it began");
    Check(answer.text == reb::kNativeConsoleNeverBegan, "the words of its own");
    // Everything that needs no page goes on, with the page still busy.
    Check(browser.List().targets.size() == 2, "a listing while the page is busy");
    BusyPage(browser, false);
    CheckGoesOn(browser);
    browser.Do([&] {
      auto& agent = *browser.top->agent;
      Check(std::ranges::find(agent.ran, request) == agent.ran.end(), "a command that never ran");
      Check(agent.refused == std::vector{request} && agent.stops.empty(),
            "one that found its turn gone, and no Stop for the page");
      agent.refused.clear();
    });
  }
}

// The browser's own thread is busy past its limit: a command waits for that as
// well, and what only the browser does is refused, to be asked for again.
void BrowserIsBusy(Browser& browser) {
  const std::uint64_t target = browser.List().targets.front();
  const auto busy = [] {
    World::Get().Post(
        Queue::kUi, base::BindOnce([] {
          std::this_thread::sleep_for(milliseconds(2 * reb::kNativeConsoleDispatchMillis));
        }));
  };
  busy();
  const std::uint64_t request = browser.Send(Operation::kEvaluate, target, "1");
  CheckAnswer(browser.Read(milliseconds(3000)), Status::kOk, "1");
  browser.Do([&] { Check(browser.top->agent->ran == std::vector{request}, "the command, once"); });
  for (const Operation operation : {Operation::kTargets, Operation::kDocumentStart}) {
    busy();
    browser.Send(operation, 0, operation == Operation::kTargets ? "" : R"({"operation":"clear"})");
    CheckAnswer(browser.Read(milliseconds(3000)), Status::kTimeout, "nothing was done");
  }
  CheckGoesOn(browser);
}

// The Stop is answered from the socket's own thread, and the browser's thread
// finds the command withdrawn when it gets to it.
void StopWhileTheBrowserIsBusy(Browser& browser) {
  const std::uint64_t target = browser.List().targets.front();
  std::promise<void> free;
  World::Get().Post(
      Queue::kUi,
      base::BindOnce([](std::promise<void>* until) { until->get_future().wait(); }, &free));
  browser.Send(Operation::kEvaluate, target, "1");
  browser.Send(Operation::kStop);
  CheckAnswer(browser.Read(milliseconds(500)), Status::kStopped, reb::kNativeConsoleNeverBegan);
  free.set_value();
  CheckGoesOn(browser);
  browser.Do([&] {
    Check(browser.top->agent->ran.size() == 1, "only what came after it");
    Check(browser.top->agent->refused.empty(), "a page that was not even asked");
  });
}

// Whatever a Stop and a page do at the same time, one of them wins: the answer
// says that nothing ran exactly when nothing did.
void StopRacesTheBeginning(Browser& browser) {
  const std::uint64_t target = browser.List().targets.front();
  int stopped = 0;
  int answered = 0;
  for (int round = 0; round < 60; ++round) {
    BusyPage(browser, true);
    const std::uint64_t request = browser.Send(Operation::kEvaluate, target, "1");
    browser.Send(Operation::kStop);
    // The socket's thread looks for a Stop every 50 ms, so the page is free
    // about when it does.
    std::this_thread::sleep_for(std::chrono::microseconds(round * 1200));
    BusyPage(browser, false);
    const Answer answer = browser.Read(Browser::kSoon);
    Check(answer.arrived, "an answer");
    const bool never = answer.header.status == Status::kStopped;
    Check(never ? answer.text == reb::kNativeConsoleNeverBegan : answer.text == "1",
          "the words of one of the two");
    ++(never ? stopped : answered);
    // Its own answer has gone through the page's queue after the command.
    CheckAnswer(browser.Evaluate(target, "after"), Status::kOk, "after");
    browser.Do([&] {
      const auto& ran = browser.top->agent->ran;
      Check((std::ranges::find(ran, request) == ran.end()) == never, "what the answer said");
    });
  }
  Check(stopped > 0 && answered > 0, "rounds that went each way");
}

void DocumentGoesBeforeItBegan(Browser& browser) {
  const std::uint64_t target = browser.List().targets.front();
  BusyPage(browser, true);
  const std::uint64_t request = browser.Send(Operation::kEvaluate, target, "1");
  Check(!browser.Read(milliseconds(700)).arrived, "no answer while the page is busy");
  browser.Do([&] {
    browser.top->host.lifecycle = content::RenderFrameHost::LifecycleState::kInBackForwardCache;
  });
  const Answer answer = browser.Read(milliseconds(4000));
  CheckAnswer(answer, Status::kStaleTarget, "before the command began; nothing ran");
  Check(answer.text.find("side effects") == std::string::npos, "no word of effects");
  // Back again: a command that was answered for does not begin after all.
  browser.Do([&] {
    browser.top->host.lifecycle = content::RenderFrameHost::LifecycleState::kActive;
    World::Get().renderer_blocked = false;
  });
  CheckGoesOn(browser);
  browser.Do([&] {
    Check(browser.top->agent->refused == std::vector{request}, "a command that never ran");
  });
}

void RendererGoesBeforeItBegan(Browser& browser) {
  const std::uint64_t target = browser.List().targets.front();
  BusyPage(browser, true);
  browser.Send(Operation::kEvaluate, target, "1");
  Check(!browser.Read(milliseconds(700)).arrived, "no answer while the page is busy");
  // The browser has bound its end, and the process ends before the page looked.
  browser.Do([&] {
    mojo::internal::PipeEnds::LoseRenderer();
    browser.LoseRenderer(*browser.top);
    World::Get().renderer_blocked = false;
  });
  CheckAnswer(browser.Read(Browser::kSoon), Status::kStaleTarget,
              "before the command began; nothing ran");
  browser.Do([&] { browser.Commit(*browser.top); });
  CheckGoesOn(browser);
}

void OwnerLeavesBeforeItBegan(Browser& browser) {
  const std::uint64_t target = browser.List().targets.front();
  BusyPage(browser, true);
  const std::uint64_t request = browser.Send(Operation::kEvaluate, target, "1");
  Check(!browser.Read(milliseconds(700)).arrived, "no answer while the page is busy");
  browser.CloseOwner();
  browser.Eventually([&] { return browser.retired; }, "a session that ends with its owner");
  BusyPage(browser, false);
  browser.Eventually([&] { return browser.top->agent->refused == std::vector{request}; },
                     "a command that finds its turn gone");
  browser.Do([&] { Check(browser.top->agent->ran.empty(), "nothing that ran"); });
}

void NoSharedMemory(Browser& browser) {
  const std::uint64_t target = browser.List().targets.front();
  base::UnsafeSharedMemoryRegion::none_left = true;
  CheckAnswer(browser.Evaluate(target, "1"), Status::kForbidden, "nothing ran");
  base::UnsafeSharedMemoryRegion::none_left = false;
  browser.Do([&] { Check(browser.top->agent->ran.empty(), "nothing that ran"); });
  CheckGoesOn(browser);
}

// An unwatch that was stopped before it began forgets nothing, and one that ran,
// or whose document is gone, forgets what is kept.
void StoppedUnwatchForgetsNothing(Browser& browser) {
  const std::uint64_t target = browser.List().targets.front();
  const std::string unwatch = R"({"operation":"unwatch"})";
  const auto keep = [&] {
    browser.Send(Operation::kRuntime, target,
                 R"({"operation":"watch","keep":true,"rules":{"events":["click"]}})");
    CheckAnswer(browser.Read(Browser::kSoon), Status::kOk, "top-frame");
  };
  const auto check = [&](const bool kept, const std::string_view what) {
    browser.Do([&] { Check((reb::NativeProbeSession::Get().kept != nullptr) == kept, what); });
  };
  keep();
  BusyPage(browser, true);
  browser.Send(Operation::kRuntime, target, unwatch);
  Check(!browser.Read(milliseconds(300)).arrived, "no answer while the page is busy");
  browser.Send(Operation::kStop);
  CheckAnswer(browser.Read(milliseconds(500)), Status::kStopped, reb::kNativeConsoleNeverBegan);
  check(true, "rules that are still kept");
  BusyPage(browser, false);
  browser.Send(Operation::kRuntime, target, unwatch);
  CheckAnswer(browser.Read(Browser::kSoon), Status::kOk, "ok");
  check(false, "rules that are forgotten");
  keep();
  browser.Do([&] { browser.Commit(*browser.top); });
  browser.Send(Operation::kRuntime, target, unwatch);
  CheckAnswer(browser.Read(Browser::kSoon), Status::kStaleTarget, "navigated");
  check(false, "rules that are forgotten without their document");
}

// Activity names the last evaluation that a page began with. One that never
// began is not what a resource was loaded after.
void ActivityNamesWhatBegan(Browser& browser) {
  const std::uint64_t target = browser.List().targets.front();
  // What the oldest event that nobody has read names, and that it is the only
  // one.
  const auto named = [&](const std::uint64_t request, const std::string_view what) {
    browser.Send(Operation::kRuntime, target, R"({"operation":"traffic"})");
    const Answer answer = browser.Read(Browser::kSoon);
    const std::string id = R"("after_request_id":")" + std::to_string(request) + '"';
    const std::size_t found = answer.text.find("after_request_id");
    Check(answer.arrived && answer.text.find(id) != std::string::npos &&
              answer.text.find("after_request_id", found + 1) == std::string::npos,
          std::string(what) + ", not " + answer.text);
  };
  const auto load = [&] { browser.Do([&] { browser.Loads(*browser.top); }); };
  load();
  named(0, "nothing before the first evaluation");
  const std::uint64_t first = browser.Send(Operation::kEvaluate, target, "1");
  CheckAnswer(browser.Read(Browser::kSoon), Status::kOk, "1");
  load();
  named(first, "the evaluation that ran");
  // It waits for a busy page and is stopped there.
  BusyPage(browser, true);
  browser.Send(Operation::kEvaluate, target, "2");
  Check(!browser.Read(milliseconds(300)).arrived, "no answer while the page is busy");
  load();
  browser.Send(Operation::kStop);
  CheckAnswer(browser.Read(milliseconds(500)), Status::kStopped, reb::kNativeConsoleNeverBegan);
  named(first, "the evaluation before the one that waits");
  load();
  named(first, "the evaluation before the one that was stopped");
  BusyPage(browser, false);
  // Refused: by the page, whose document had changed, and by the browser.
  CheckAnswer(browser.Evaluate(target, "for another document"), Status::kStaleTarget, "changed");
  CheckAnswer(browser.Evaluate(target + 1000, "3"), Status::kStaleTarget, "");
  load();
  named(first, "the evaluation before the refused ones");
  // One counts while it runs.
  const std::uint64_t held = browser.Send(Operation::kEvaluate, target, "hold");
  browser.Eventually([&] { return browser.top->agent->held.size() == 1; }, "the command runs");
  load();
  browser.Do([&] { browser.top->agent->Finish(Status::kOk, Type::kString, "done"); });
  CheckAnswer(browser.Read(Browser::kSoon), Status::kOk, "done");
  named(held, "the evaluation that was running");
  const std::uint64_t runtime =
      browser.Send(Operation::kRuntime, target, R"({"operation":"evaluate","source":"4"})");
  CheckAnswer(browser.Read(Browser::kSoon), Status::kOk, "ok");
  load();
  named(runtime, "an evaluation of the runtime");
}

void OwnerLeaves(Browser& browser) {
  browser.Send(Operation::kEvaluate, browser.List().targets.front(), "hold");
  browser.Eventually([&] { return browser.top->agent->held.size() == 1; }, "the command runs");
  browser.CloseOwner();
  browser.Eventually([&] { return browser.retired; }, "a session that ends with its owner");
  browser.Do([&] { browser.top->agent->Finish(Status::kOk, Type::kString, "late"); });
}

}  // namespace
}  // namespace stand_in

int main(int count, char** arguments) {
  using stand_in::Browser;
  // Never taken apart: a case ends in the middle of what it does.
  static Browser* browser = nullptr;
  const std::vector<std::pair<std::string, void (*)(Browser&)>> cases = {
      {"a listing asks no page", &stand_in::ListingAsksNoPage},
      {"a listing while pages navigate", &stand_in::ListingWhilePagesNavigate},
      {"a slow command is waited for", &stand_in::SlowCommandIsWaitedFor},
      {"a frame without a renderer", &stand_in::FrameWithoutARenderer},
      {"a document goes under a command", &stand_in::DocumentGoesUnderACommand},
      {"an answer on its way is the answer", &stand_in::AnswerOnItsWayIsTheAnswer},
      {"a renderer disconnects", &stand_in::RendererDisconnects},
      {"a Stop is answered", &stand_in::StopIsAnswered},
      {"a Stop is not answered", &stand_in::StopIsNotAnswered},
      {"a page answers under the browser's answer", &stand_in::PageAnswersUnderTheBrowsersAnswer},
      {"a late watch keeps nothing", &stand_in::LateWatchKeepsNothing},
      {"the owner leaves", &stand_in::OwnerLeaves},
      {"a command waits for a busy page", &stand_in::CommandWaitsForABusyPage},
      {"the browser itself is busy", &stand_in::BrowserIsBusy},
      {"a Stop before the command began", &stand_in::StopBeforeItBegan},
      {"a Stop while the browser is busy", &stand_in::StopWhileTheBrowserIsBusy},
      {"a Stop races the beginning", &stand_in::StopRacesTheBeginning},
      {"a document goes before the command began", &stand_in::DocumentGoesBeforeItBegan},
      {"a renderer goes before the command began", &stand_in::RendererGoesBeforeItBegan},
      {"the owner leaves before the command began", &stand_in::OwnerLeavesBeforeItBegan},
      {"no shared memory for a command", &stand_in::NoSharedMemory},
      {"a stopped unwatch forgets nothing", &stand_in::StoppedUnwatchForgetsNothing},
      {"activity names what began", &stand_in::ActivityNamesWhatBegan},
  };
  std::vector<stand_in::NamedCase> named;
  for (const auto& each : cases) {
    named.push_back({each.first, [&each] {
                       browser->Accept();
                       each.second(*browser);
                     }});
  }
  const auto prepare = [] {
    browser = new Browser();
    browser->Start();
  };
  return stand_in::RunCases(count, arguments, named, prepare, "native console session");
}
