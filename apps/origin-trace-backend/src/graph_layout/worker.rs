//! The contained `--graph-layout-worker` process: its containment, its
//! memory watchdog, and one reply line per graph.
use super::{Graph, MEMORY, MEMORY_EXIT, REPLY, drawing::lay_out};
use std::{
    io::{Read, Write},
    sync::atomic::Ordering::Relaxed,
    time::Duration,
};

/// Entry for the contained worker process: one request on stdin, then one
/// reply line per graph, flushed as each layout finishes.
pub(crate) fn worker_main() -> i32 {
    use std::os::fd::FromRawFd;
    if crate::js_worker_alloc::contain().is_err() {
        return 70;
    }
    if no_core_dump().is_err() {
        return 71;
    }
    // Triskel's debug paths print to stdout. Keep the reply on a private
    // descriptor and send stray output to stderr, which the server discards.
    // SAFETY: dup and dup2 only duplicate descriptors this process owns.
    let reply = unsafe { libc::dup(libc::STDOUT_FILENO) };
    if reply < 0 || unsafe { libc::dup2(libc::STDERR_FILENO, libc::STDOUT_FILENO) } < 0 {
        return 71;
    }
    // SAFETY: reply is a fresh descriptor that nothing else owns.
    let mut reply = std::io::BufWriter::new(unsafe { std::fs::File::from_raw_fd(reply) });
    if watch_memory().is_err() {
        return 71;
    }
    let mut input = Vec::new();
    if std::io::stdin().lock().read_to_end(&mut input).is_err() {
        return 72;
    }
    let Ok(graphs) = serde_json::from_slice::<Vec<Graph>>(&input) else {
        return 72;
    };
    drop(input);
    for graph in &graphs {
        #[cfg(test)]
        super::tests::fault();
        let Ok(json) = serde_json::to_vec(&lay_out(graph)) else {
            return 73;
        };
        let written = reply
            .write_all(REPLY)
            .and_then(|()| reply.write_all(&json))
            .and_then(|()| reply.write_all(b"\n"))
            .and_then(|()| reply.flush());
        if written.is_err() {
            return 74;
        }
    }
    0
}

/// The worker writes no core dump. A crash is this graph's outcome, and a
/// dump would hold an image of the request's graphs. On Linux a piped
/// `core_pattern` (Apport, systemd-coredump) ignores `RLIMIT_CORE` and keeps
/// the crashed process, with its reply pipe open, until the helper returns,
/// so the crash and the graphs after it would wait on the helper. A process
/// that is not dumpable is never dumped, so it ends at once and its signal
/// names the crash.
fn no_core_dump() -> std::io::Result<()> {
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

fn watch_memory() -> std::io::Result<()> {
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
