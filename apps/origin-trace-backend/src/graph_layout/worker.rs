//! Containment of the `--graph-layout-worker` process: no core dump, and a
//! watchdog that ends it at the resident memory limit.
use super::{MEMORY, MEMORY_EXIT};
use std::{sync::atomic::Ordering::Relaxed, time::Duration};

/// The worker writes no core dump. A crash is this graph's outcome, and a
/// dump would hold an image of the request's graphs. On Linux a piped
/// `core_pattern` (Apport, systemd-coredump) ignores `RLIMIT_CORE` and keeps
/// the crashed process, with its reply pipe open, until the helper returns,
/// so the crash and the graphs after it would wait on the helper. A process
/// that is not dumpable is never dumped, so it ends at once and its signal
/// names the crash.
pub(super) fn no_core_dump() -> std::io::Result<()> {
    let none = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: setrlimit only reads the limit it is given.
    if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &none) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    #[cfg(target_os = "linux")]
    {
        let off: libc::c_ulong = 0;
        // SAFETY: PR_SET_DUMPABLE takes one integer and changes only this process.
        if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, off) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

pub(super) fn watch_memory() -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("memory watchdog".to_owned())
        .spawn(|| {
            loop {
                std::thread::sleep(Duration::from_millis(20));
                if resident_peak() > MEMORY.load(Relaxed) {
                    // SAFETY: _exit ends the process without unwinding or locks.
                    unsafe { libc::_exit(MEMORY_EXIT) };
                }
            }
        })
        .map(drop)
}

fn resident_peak() -> u64 {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: getrusage fills the zeroed struct it is given.
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } != 0 {
        return 0;
    }
    // SAFETY: zeroed and then filled by the kernel.
    let peak = unsafe { usage.assume_init() }.ru_maxrss.max(0) as u64;
    // macOS reports bytes, Linux kibibytes.
    if cfg!(target_os = "macos") {
        peak
    } else {
        peak.saturating_mul(1024)
    }
}
