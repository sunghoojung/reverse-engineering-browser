#ifndef REB_RECORDING_FAULT_GUARD_HPP_
#define REB_RECORDING_FAULT_GUARD_HPP_

// Survives a page that truncates its ring file.
//
// A ring is a file the recorder maps and also hands to a page process as a
// descriptor opened for writing. macOS has no file seals, and an immutable flag
// would stop the recorder from adopting and removing its own rings, so a
// renderer that is not honest can `ftruncate` the file and the next access to
// a page beyond the new end raises SIGBUS in whichever recorder thread
// touched it. Without a handler that ends the recorder, and with it the
// recording of every other page.
//
// The recorder touches a ring only inside `FaultGuard::Run`. A fault in there
// lands at the end of `Run`, which returns false, and the recorder seals that one
// stream as lost with the reason. The work that was running is abandoned where
// it stopped: it must leave nothing the recorder reads again but the stream it
// gave up on.
//
// THE RULE for the work run in here: it copies words or flags into or out of a
// ring and does nothing else. It takes no lock, allocates nothing, calls nothing
// that hashes or writes a file, and holds nothing with a destructor, because the
// jump out of a fault runs no destructor: a mutex taken in here stays taken for
// every other thread of the recorder, a hash stays half done, a buffer leaks.
// What needs a lock or a file works on a copy made in here, outside. The reason
// this is written down: the first version of the store held `store_mutex_` in
// here, and a page that shortened its ring while the recorder hashed it stopped
// the whole recording (16 of 28 trials of a reviewer's probe).
//
// Not for sanitizer builds, which own SIGSEGV and SIGBUS themselves.

#include <setjmp.h>
#include <signal.h>

// 1 where nothing else owns SIGSEGV and SIGBUS. A sanitizer does, and the guard
// is then absent: its tests are skipped there and say so.
#define REB_FAULT_GUARD_ENABLED 1
#if defined(__SANITIZE_ADDRESS__) || defined(__SANITIZE_THREAD__)
#undef REB_FAULT_GUARD_ENABLED
#define REB_FAULT_GUARD_ENABLED 0
#elif defined(__has_feature)
#if __has_feature(address_sanitizer) || __has_feature(thread_sanitizer)
#undef REB_FAULT_GUARD_ENABLED
#define REB_FAULT_GUARD_ENABLED 0
#endif
#endif

namespace reb::recording::detail {

class FaultGuard final {
 public:
  // Routes SIGBUS and SIGSEGV to the guard of the thread that faulted. Without
  // one the fault is not ours: the default action runs, as before.
  static void Install() noexcept {
    struct sigaction action {};
    action.sa_sigaction = &FaultGuard::OnFault;
    // The handler never returns normally, so the signal must not stay blocked.
    action.sa_flags = SA_SIGINFO | SA_NODEFER;
    sigemptyset(&action.sa_mask);
    sigaction(SIGBUS, &action, nullptr);
    sigaction(SIGSEGV, &action, nullptr);
  }

  // Runs `work`. False when it was cut short by a fault on a mapped ring.
  //
  // Nothing here changes between the setjmp and a jump back to it, so GCC's
  // warning that a local "might be clobbered" is wrong for it; it is silenced
  // for this one function.
#if defined(__GNUC__) && !defined(__clang__)
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wclobbered"
#endif
  template <typename Work>
  static bool Run(Work&& work) noexcept {
    sigjmp_buf environment;
    sigjmp_buf* const outer = active_;
    if (sigsetjmp(environment, 1) == 0) {
      active_ = &environment;
      work();
      active_ = outer;
      return true;
    }
    active_ = outer;
    return false;
  }
#if defined(__GNUC__) && !defined(__clang__)
#pragma GCC diagnostic pop
#endif

 private:
  static void OnFault(const int signal_number, siginfo_t*, void*) noexcept {
    if (active_ != nullptr) {
      siglongjmp(*active_, 1);
    }
    // Not inside a guard: a bug elsewhere, which must still end the process.
    signal(signal_number, SIG_DFL);
    raise(signal_number);
  }

  static inline thread_local sigjmp_buf* active_ = nullptr;
};

}  // namespace reb::recording::detail

#endif  // REB_RECORDING_FAULT_GUARD_HPP_
