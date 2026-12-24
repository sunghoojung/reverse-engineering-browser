// Offline check of the word that decides whether a Console command begins. It
// compiles the exact header that the browser and the renderer use, and has many
// threads, and then two processes over shared memory, take it at once: one side
// wins every time, and both know which. What a page does with it is shown by
// tools/check-native-console-session.sh and by the live acceptance.

#include "components/reverse_engineering_browser/common/native_console_turn.h"

#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>

#include <array>
#include <atomic>
#include <cstdint>
#include <cstdlib>
#include <iostream>
#include <memory>
#include <string_view>
#include <thread>
#include <vector>

namespace {

using namespace reb;

constexpr auto kWaiting = static_cast<std::uint32_t>(NativeConsoleTurn::kWaiting);
constexpr auto kBegun = static_cast<std::uint32_t>(NativeConsoleTurn::kBegun);
constexpr auto kWithdrawn = static_cast<std::uint32_t>(NativeConsoleTurn::kWithdrawn);

void Check(bool condition, std::string_view message) {
  if (!condition) {
    std::cerr << "Console turn failure: " << message << '\n';
    std::exit(1);
  }
}

void CheckOneSideAtATime() {
  // Fresh shared memory is zeros.
  Check(kWaiting == 0, "a new word waits");
  NativeConsoleTurnWord word{0};
  Check(!IsNativeConsoleTurnTaken(word), "a waiting command is nobody's yet");
  Check(BeginNativeConsoleTurn(word) && word == kBegun, "a waiting command begins");
  Check(IsNativeConsoleTurnTaken(word), "one that began is taken");
  Check(!BeginNativeConsoleTurn(word), "a command begins once");
  Check(!WithdrawNativeConsoleTurn(word) && word == kBegun, "one that began is not withdrawn");
  word = kWaiting;
  Check(WithdrawNativeConsoleTurn(word) && word == kWithdrawn, "a waiting command is withdrawn");
  Check(!WithdrawNativeConsoleTurn(word), "a command is withdrawn once");
  Check(!BeginNativeConsoleTurn(word) && word == kWithdrawn, "one that was withdrawn never begins");
  // A renderer can write anything. The browser takes it as begun and leaves it.
  for (const std::uint32_t other : {3U, 0x80000000U, 0xffffffffU}) {
    word = other;
    Check(!WithdrawNativeConsoleTurn(word) && !BeginNativeConsoleTurn(word) && word == other &&
              IsNativeConsoleTurnTaken(word),
          "an unknown value reads as begun");
  }
}

// Both sides of one round, on any number of threads.
struct Round {
  NativeConsoleTurnWord word{0};
  // Written before the command begins, by whoever may begin it. Not atomic: a
  // browser that lost reads it, which only the order of the word allows.
  std::array<std::uint32_t, 4> named{};
  std::atomic<int> begun{0};
  std::atomic<int> withdrawn{0};
};

void CheckThreads() {
  constexpr std::size_t kRounds = 20'000;
  constexpr std::size_t kSides = 4;
  const auto rounds = std::make_unique<std::array<Round, kRounds>>();
  std::atomic<std::size_t> ready{0};
  std::vector<std::thread> threads;
  for (std::size_t side = 0; side < kSides; ++side) {
    threads.emplace_back([&, side] {
      ++ready;
      while (ready < 2 * kSides)
        std::this_thread::yield();
      for (Round& round : *rounds) {
        round.named[side] = 1;
        if (BeginNativeConsoleTurn(round.word))
          ++round.begun;
      }
    });
    threads.emplace_back([&] {
      ++ready;
      while (ready < 2 * kSides)
        std::this_thread::yield();
      for (Round& round : *rounds) {
        if (WithdrawNativeConsoleTurn(round.word))
          ++round.withdrawn;
      }
    });
  }
  for (std::thread& thread : threads)
    thread.join();
  for (const Round& round : *rounds) {
    Check(round.begun + round.withdrawn == 1, "exactly one side wins");
    Check(round.word == (round.begun == 1 ? kBegun : kWithdrawn), "the word says which");
  }
}

// What a Stop relies on: a browser that comes too late finds what the renderer
// did before the command began. Under a thread sanitizer a weaker order fails.
void CheckOrder() {
  constexpr std::size_t kRounds = 20'000;
  const auto rounds = std::make_unique<std::array<Round, kRounds>>();
  std::atomic<std::size_t> at{0};
  std::thread renderer([&] {
    for (std::size_t index = 0; index < kRounds; ++index) {
      while (at.load(std::memory_order_relaxed) < index)
        std::this_thread::yield();
      Round& round = (*rounds)[index];
      round.named[0] = 7;
      if (BeginNativeConsoleTurn(round.word))
        ++round.begun;
    }
  });
  std::size_t late = 0;
  for (std::size_t index = 0; index < kRounds; ++index) {
    Round& round = (*rounds)[index];
    at.store(index, std::memory_order_relaxed);
    // Every other round is late for certain, and learns nothing by waiting.
    while (index % 2 == 1 && round.word.load(std::memory_order_relaxed) == kWaiting)
      std::this_thread::yield();
    if (!WithdrawNativeConsoleTurn(round.word)) {
      Check(round.named[0] == 7, "a Stop that came late finds the execution it names");
      ++late;
    }
  }
  renderer.join();
  Check(late >= kRounds / 2, "rounds in which the command had begun");
}

void CheckProcesses() {
  constexpr std::size_t kRounds = 20'000;
  struct Shared {
    std::atomic<std::uint32_t> ready;
    std::array<NativeConsoleTurnWord, kRounds> words;
    std::array<std::uint8_t, kRounds> begun;
  };
  void* const memory =
      mmap(nullptr, sizeof(Shared), PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANON, -1, 0);
  Check(memory != MAP_FAILED, "memory for two processes");
  auto& shared = *static_cast<Shared*>(memory);
  const auto meet = [&shared] {
    ++shared.ready;
    while (shared.ready < 2)
      std::this_thread::yield();
  };
  const pid_t child = fork();
  Check(child >= 0, "a second process");
  if (child == 0) {
    meet();
    for (std::size_t index = 0; index < kRounds; ++index)
      shared.begun[index] = BeginNativeConsoleTurn(shared.words[index]) ? 1 : 0;
    _exit(0);
  }
  std::vector<bool> withdrawn(kRounds);
  meet();
  for (std::size_t index = 0; index < kRounds; ++index)
    withdrawn[index] = WithdrawNativeConsoleTurn(shared.words[index]);
  int status = 0;
  Check(waitpid(child, &status, 0) == child && WIFEXITED(status) && WEXITSTATUS(status) == 0,
        "a second process that ends well");
  for (std::size_t index = 0; index < kRounds; ++index) {
    Check(withdrawn[index] != (shared.begun[index] == 1), "exactly one process wins");
    Check(shared.words[index] == (withdrawn[index] ? kWithdrawn : kBegun),
          "the word says which process");
  }
  munmap(memory, sizeof(Shared));
}

}  // namespace

int main() {
  CheckOneSideAtATime();
  CheckThreads();
  CheckOrder();
  CheckProcesses();
  std::cout << "PASS Console turn: one side wins, between threads and between processes\n";
}
