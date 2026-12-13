//! The contained analysis worker: its pipe protocol, process entry, command
//! construction and the parent side that charges and checks each reply.
use super::{Classified, Memory, Meter, Proofs, Refusal, Role, Site, classify_local, unavailable};
#[cfg(test)]
use super::{PARSER_ARENA, parser_arena_bytes};
use std::rc::Rc;

// The upstream parser and semantic builder use infallible allocations. Keep
// them unmodified, but isolate their allocations behind a hard, pre-allocation
// ceiling: the machine's, so a source of any size is parsed whole and a
// refusal says the machine cannot hold it. Only compact site/proof records
// return; source never goes to disk. Oxc addresses source with 32-bit
// offsets, the parser's own representation rather than a size chosen here.
const MAX_OXC_SOURCE: u64 = u32::MAX as u64;
const REPLY_MAGIC: &[u8; 8] = b"REBJS001";
pub(super) const WORKER_FAILED: &str = "JavaScript analysis worker unavailable or refused its resource boundary; recovered handlers have no binding proof.";

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkerReply {
    sites: Vec<Site>,
    omissions: Vec<serde_json::Value>,
    handlers: Vec<(usize, bool, Option<Role>, Option<Refusal>)>,
    positions: Vec<(usize, u32)>,
    failure: Option<String>,
    work: u64,
    retained_peak: u64,
    unclassified: u64,
    unexamined: u64,
    limited: u64,
    exhausted: bool,
    arena: usize,
}

/// Internal pipe protocol used by the analyzer's isolated worker mode.
/// This is not an API, does not execute JavaScript, and writes no source files.
#[doc(hidden)]
pub fn worker_main() -> std::io::Result<()> {
    use std::io::{Read, Write};
    let mut input = std::io::stdin().lock();
    let mut header = [0u8; 40];
    input.read_exact(&mut header)?;
    let number =
        |offset: usize| u64::from_le_bytes(header[offset + 8..offset + 16].try_into().unwrap());
    let (work, retained, heap, length) = (number(0), number(8), number(16), number(24));
    if &header[..8] != REPLY_MAGIC
        || length > MAX_OXC_SOURCE
        || heap > crate::js_worker_alloc::machine_ceiling()
    {
        return Err(std::io::Error::other("Invalid JavaScript worker limits"));
    }
    crate::js_worker_alloc::start(heap);
    let mut source = String::new();
    input.take(length).read_to_string(&mut source)?;
    if source.len() as u64 != length {
        return Err(std::io::Error::other("Incomplete JavaScript worker source"));
    }
    let meter = Meter::with_limits(work, retained);
    let result = classify_local(&source, &meter);
    let proofs = result.javascript.as_ref().unwrap();
    let reply = WorkerReply {
        sites: result.sites,
        omissions: result.omissions,
        handlers: proofs
            .handlers
            .iter()
            .map(|(&(offset, table), verdict)| {
                (offset, table, verdict.ok().flatten(), verdict.err())
            })
            .collect(),
        positions: proofs
            .positions
            .iter()
            .map(|(&offset, &position)| (offset, position))
            .collect(),
        failure: proofs.failure.clone(),
        work: meter.used.get(),
        retained_peak: meter.peak.get(),
        unclassified: meter.unclassified.get(),
        unexamined: meter.unexamined.get(),
        limited: meter.limited.get(),
        exhausted: meter.exhausted(),
        arena: {
            #[cfg(test)]
            {
                parser_arena_bytes()
            }
            #[cfg(not(test))]
            {
                0
            }
        },
    };
    // Serialize before the success marker: allocation refusal must not leave a
    // partial reply that could be mistaken for complete binding proof.
    let mut bytes = serde_json::to_vec(&reply)?;
    let peak = crate::js_worker_alloc::peak();
    let mut output = std::io::stdout().lock();
    output.write_all(REPLY_MAGIC)?;
    output.write_all(&peak.to_le_bytes())?;
    output.write_all(&bytes)?;
    bytes.clear();
    output.flush()
}

/// Enter before an application runtime or libtest worker starts analysis.
#[doc(hidden)]
pub fn worker_entry() {
    // The graph layout worker shares this hidden entry and its test harness.
    if std::env::args().nth(1).as_deref() == Some(crate::graph_layout::WORKER_FLAG)
        || std::env::var("REB_JS_TEST_WORKER").as_deref()
            == Ok(crate::graph_layout::WORKER_TEST_VALUE)
    {
        std::process::exit(crate::graph_layout::worker_main());
    }
    let format = std::env::args().nth(1).as_deref() == Some(crate::source_format::WORKER_FLAG)
        || std::env::var("REB_JS_TEST_WORKER").as_deref()
            == Ok(crate::source_format::WORKER_TEST_VALUE);
    if !format
        && std::env::args().nth(1).as_deref() != Some("--classify-javascript-worker")
        && std::env::var_os("REB_JS_TEST_WORKER").is_none()
    {
        return;
    }
    let result = crate::js_worker_alloc::contain().and_then(|()| {
        if format {
            return crate::source_format::worker_main();
        }
        #[cfg(test)]
        match std::env::var("REB_JS_TEST_FAULT").as_deref() {
            Ok("timeout") => {
                unsafe { libc::raise(libc::SIGSTOP) };
            }
            Ok("crash") => {
                unsafe { libc::raise(libc::SIGKILL) };
            }
            Ok("protocol") => {
                // Read the whole request first, as a real worker does. Exiting
                // with input unread races the parent's write into a broken
                // pipe, which is reported as a crash instead.
                let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
                print!("invalid worker reply");
                std::process::exit(0);
            }
            Ok("capabilities") => {
                assert!(
                    std::env::vars_os()
                        .all(|(key, _)| key == "REB_JS_TEST_WORKER" || key == "REB_JS_TEST_FAULT")
                );
                assert_eq!(unsafe { libc::fcntl(198, libc::F_GETFD) }, -1);
                assert_eq!(
                    std::net::TcpStream::connect("127.0.0.1:9")
                        .unwrap_err()
                        .kind(),
                    std::io::ErrorKind::PermissionDenied
                );
            }
            _ => (),
        }
        worker_main()
    });
    std::process::exit(if result.is_ok() { 0 } else { 74 });
}

fn worker_command() -> std::io::Result<tokio::process::Command> {
    worker_command_for("--classify-javascript-worker", "1")
}

/// The contained worker for one JavaScript operation, selected by `flag`
/// (or `test_value` when a test harness re-executes itself).
pub(crate) fn worker_command_for(
    flag: &'static str,
    test_value: &'static str,
) -> std::io::Result<tokio::process::Command> {
    let current = std::env::current_exe()?;
    let harness = test_harness(&current);
    let mut command = tokio::process::Command::new(current);
    command.env_clear();
    #[cfg(test)]
    if let Some(fault) = WORKER_FAULT.get() {
        if fault == "spawn" {
            return Err(std::io::Error::other("fixture spawn failure"));
        }
        command.env("REB_JS_TEST_FAULT", fault);
        if fault == "capabilities" {
            // SAFETY: this fixture hook uses only async-signal-safe syscalls.
            unsafe {
                command.pre_exec(|| {
                    let fd = libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY);
                    if fd < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    let copied = libc::dup2(fd, 198);
                    libc::close(fd);
                    if copied < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
    }
    if harness {
        command
            .args([
                "--ignored",
                "--exact",
                "__reb_javascript_worker",
                "--nocapture",
            ])
            .env("REB_JS_TEST_WORKER", test_value);
    } else {
        command.arg(flag);
    }
    Ok(command)
}

/// Whether `executable` is a libtest harness, which runs a worker through its
/// ignored `__reb_javascript_worker` entry rather than a flag. Cargo names a
/// harness `<crate>-<16 hex digit hash>` and never copies it out under a plain
/// name, both in `deps/` and in the `build/<package>/<hash>/out/` layout of
/// newer releases, so the name says so where the directory no longer does. A
/// built program, the app's bundled copy included, has no hash in its name.
pub(super) fn test_harness(executable: &std::path::Path) -> bool {
    executable
        .file_stem()
        .and_then(std::ffi::OsStr::to_str)
        .and_then(|name| name.rsplit_once('-'))
        .is_some_and(|(_, hash)| hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn worker_deadline(source_bytes: usize) -> std::time::Duration {
    #[cfg(test)]
    if WORKER_FAULT.get() == Some("timeout") {
        return std::time::Duration::from_millis(100);
    }
    // Deterministic metering owns admission. This is only a hang backstop,
    // far past any real parse: five minutes plus one minute per started MiB.
    // The analysis is shared by every reader of one store, so no single
    // request can cancel it; a parser that never returns must still end.
    std::time::Duration::from_secs(300 + 60 * source_bytes.div_ceil(1 << 20) as u64)
}

fn worker_failure(meter: &Meter, work: u64, detail: &'static str) -> Classified {
    meter.charge(work);
    unavailable(meter, "analysis-worker-failed", detail)
}

pub(crate) fn classify(source: &str, meter: &Meter) -> Classified {
    classify_with_heap(source, meter, crate::js_worker_alloc::machine_ceiling())
}

pub(super) fn classify_with_heap(source: &str, meter: &Meter, heap: u64) -> Classified {
    #[cfg(test)]
    PARSER_ARENA.set(0);
    if source.len() as u64 > MAX_OXC_SOURCE {
        meter.count_unexamined(1);
        return unavailable(
            meter,
            "classification-unavailable",
            "JavaScript source is larger than the 4 GiB that Oxc can address.",
        );
    }
    if meter.exhausted() {
        meter.count_unexamined(1);
        return unavailable(
            meter,
            "classification-work-limit",
            "The artifact's classification work budget was spent before the parser ran.",
        );
    }
    // Include IPC copies in the shared work meter; the worker receives only
    // the remainder, not a second artifact budget. Its peak heap is separate
    // from the 128 MiB of records retained by the caller.
    if !meter.charge(source.len() as u64 * 2) {
        meter.count_unexamined(1);
        return unavailable(meter, "classification-work-limit", WORKER_FAILED);
    }
    let work = meter.remaining_work();
    let retained = meter.remaining_memory();
    #[cfg(test)]
    let fault = WORKER_FAULT.get();
    let output = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .spawn_scoped(scope, || {
                #[cfg(test)]
                WORKER_FAULT.set(fault);
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| "spawn")?;
                let mut command = worker_command().map_err(|_| "spawn")?;
                let mut input = Vec::with_capacity(40 + source.len());
                input.extend_from_slice(REPLY_MAGIC);
                for number in [work, retained, heap, source.len() as u64] {
                    input.extend_from_slice(&number.to_le_bytes());
                }
                input.extend_from_slice(source.as_bytes());
                runtime
                    .block_on(crate::worker::run(
                        &mut command,
                        &input,
                        None,
                        Some(worker_deadline(source.len())),
                    ))
                    .map_err(|error| match error.reason.code {
                        crate::error::Code::Timeout => "timeout",
                        crate::error::Code::DependencyUnavailable => "spawn",
                        crate::error::Code::ResourceLimit | crate::error::Code::ProtocolError => {
                            "protocol"
                        }
                        _ => "crash",
                    })
            })
            .map_err(|_| "spawn")?
            .join()
            .map_err(|_| "crash")?
    });
    let output = match output {
        Ok(output) => output,
        Err(detail) => return worker_failure(meter, work, detail),
    };
    if !meter.charge(output.bytes.len() as u64) {
        meter.count_unexamined(1);
        return unavailable(meter, "classification-work-limit", WORKER_FAILED);
    }
    let marker = if output.bytes.starts_with(REPLY_MAGIC)
        || output.bytes.starts_with(crate::js_worker_alloc::REFUSED)
    {
        Some(0)
    } else if output.bytes.starts_with(b"\nrunning 1 test\n") {
        Some(b"\nrunning 1 test\n".len())
    } else {
        None
    };
    if let Some(at) = marker {
        let bytes = &output.bytes[at..];
        if bytes.len() >= 16 {
            meter.record_parser_peak(u64::from_le_bytes(bytes[8..16].try_into().unwrap()));
        }
        if bytes.starts_with(REPLY_MAGIC)
            && output.success
            && bytes.len() >= 16
            && let Ok(reply) = serde_json::from_slice::<WorkerReply>(&bytes[16..])
            && reply.work <= work
            && reply.retained_peak <= retained
            && u64::from_le_bytes(bytes[8..16].try_into().unwrap()) <= heap
            && reply
                .handlers
                .iter()
                .all(|handler| handler.0 < source.len())
        {
            meter.charge(reply.work);
            meter.peak.set(
                meter
                    .peak
                    .get()
                    .max(meter.retained.get() + reply.retained_peak),
            );
            meter.count_unclassified(reply.unclassified);
            meter.count_unexamined(reply.unexamined);
            meter.limited.set(meter.limited.get() + reply.limited);
            #[cfg(test)]
            PARSER_ARENA.set(reply.arena);
            let memory = Memory::new(meter);
            if !memory.keep(reply.handlers.len() as u64 * 96 + reply.positions.len() as u64 * 32) {
                meter.count_unexamined(1);
                return unavailable(meter, "classification-work-limit", WORKER_FAILED);
            }
            for site in &reply.sites {
                if !meter.retain(site.retained_bytes()) {
                    meter.count_unexamined(1);
                    return unavailable(meter, "classification-work-limit", WORKER_FAILED);
                }
            }
            meter.exhausted.set(reply.exhausted);
            return Classified {
                sites: reply.sites,
                omissions: reply.omissions,
                javascript: Some(Rc::new(Proofs {
                    handlers: reply
                        .handlers
                        .into_iter()
                        .map(|(at, table, role, ambiguous)| {
                            ((at, table), ambiguous.map_or(Ok(role), Err))
                        })
                        .collect(),
                    positions: reply.positions.into_iter().collect(),
                    failure: reply.failure,
                    _memory: memory,
                })),
            };
        }
        if bytes.starts_with(crate::js_worker_alloc::REFUSED)
            && bytes.len() == 24
            && output.exit_code == Some(75)
            && u64::from_le_bytes(bytes[8..16].try_into().unwrap()) <= heap
            && u64::from_le_bytes(bytes[16..24].try_into().unwrap()) <= work
        {
            meter.charge(u64::from_le_bytes(bytes[16..24].try_into().unwrap()));
            meter.count_unexamined(1);
            return unavailable(
                meter,
                "classification-work-limit",
                "JavaScript parser/semantic allocation ceiling reached before allocation; binding proof omitted.",
            );
        }
    }
    worker_failure(
        meter,
        work,
        if output.success { "protocol" } else { "crash" },
    )
}

#[cfg(test)]
thread_local! { pub(super) static WORKER_FAULT: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) }; }
