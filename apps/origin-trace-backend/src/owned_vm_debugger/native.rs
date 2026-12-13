//! The native helper process and its wire protocol: spawning a verified helper,
//! exchanging fixed-header requests, bounded diagnostics and strict reply decoding.
use super::{
    Disposal, EXCHANGE_TIMEOUT, Exchange, Factory, MAGIC, NativeChild, REPLY_LIMIT, START_TIMEOUT,
    STDERR_LIMIT, dependency,
    model::{Decimal, Diagnostics, Fixture, Record, RecorderStats, Snapshot},
    uncertain,
};
use crate::{
    error::{Cause, Code, Error, Result},
    worker,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex as StdMutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::Mutex,
    task::JoinHandle,
};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum RecorderResult {
    Recorded,
    Disabled,
    StaleGeneration,
    WrongDocument,
    Expired,
    Malformed,
    Full,
    Exhausted,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum NativeState {
    Paused,
    Halted,
    Expired,
    Stopped,
    Failed,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NativeView {
    pub(super) schema: String,
    pub(super) fixture: Fixture,
    pub(super) program_id: String,
    pub(super) fixture_revision: u32,
    pub(super) session_id: Decimal,
    pub(super) document_id: Decimal,
    pub(super) invocation_id: Decimal,
    pub(super) run_generation: Decimal,
    pub(super) state: NativeState,
    pub(super) executed_count: Decimal,
    pub(super) retained_count: Decimal,
    pub(super) snapshot: Snapshot,
    pub(super) transition: Option<Record>,
    pub(super) recorder_result: Option<RecorderResult>,
    pub(super) stats: RecorderStats,
    pub(super) tick_units: String,
}
#[derive(Clone, Debug)]
pub(super) struct NativeReply {
    pub(super) status: u16,
    pub(super) view: NativeView,
}
#[derive(Clone, Copy, Debug)]
pub(super) struct WireRequest {
    pub(super) id: u64,
    pub(super) generation: u64,
    pub(super) count: u64,
    pub(super) operation: u16,
}
#[derive(Clone, Debug)]
pub(super) struct SpawnSpec {
    pub(super) fixture: Fixture,
    pub(super) session: u64,
    pub(super) generation: u64,
}

pub(super) struct ProcessFactory {
    pub(super) path: PathBuf,
}
struct Pipe {
    input: tokio::process::ChildStdin,
    output: tokio::process::ChildStdout,
}
#[derive(Default)]
struct CapturedDiagnostics {
    view: Diagnostics,
    retained: Vec<u8>,
}
struct ProcessChild {
    child: Child,
    group: i32,
    pipe: Arc<Mutex<Pipe>>,
    diagnostics: Arc<StdMutex<CapturedDiagnostics>>,
    stderr: JoinHandle<()>,
}
impl Factory for ProcessFactory {
    fn available(&self) -> bool {
        worker::executable(&self.path)
    }
    fn spawn(&self, spec: &SpawnSpec) -> Result<(Box<dyn NativeChild>, String)> {
        if !self.available() {
            return Err(dependency());
        }
        let mut file = std::fs::File::open(&self.path).map_err(|_| dependency())?;
        let before = file.metadata().map_err(|_| dependency())?;
        if before.len() > 64 * 1024 * 1024 {
            return Err(Error::new(503, "Configured VM helper exceeds 64 MiB")
                .with_code(Code::ResourceLimit));
        }
        let mut hash = Sha256::new();
        let mut total = 0u64;
        let mut chunk = [0u8; 32768];
        loop {
            let n = file.read(&mut chunk).map_err(|_| dependency())?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > 64 * 1024 * 1024 {
                return Err(dependency());
            }
            hash.update(&chunk[..n]);
        }
        let after = file.metadata().map_err(|_| dependency())?;
        let admission = self.path.metadata().map_err(|_| dependency())?;
        if total != before.len() || !same_file(&before, &after) || !same_file(&before, &admission) {
            return Err(dependency());
        }
        let build = hex::encode(hash.finalize());
        let mut command = Command::new(&self.path);
        command
            .args([
                "--control-owned-fixture-v1",
                "--fixture",
                spec.fixture.name(),
                "--session-id",
            ])
            .arg(spec.session.to_string())
            .args(["--document-id", "1", "--invocation-id"])
            .arg(spec.generation.to_string())
            .arg("--run-generation")
            .arg(spec.generation.to_string())
            .args(["--lifetime-ms", "60000"])
            .env_clear()
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        {
            command.process_group(0);
            unsafe {
                command.pre_exec(|| {
                    for (resource, limit) in [
                        (libc::RLIMIT_CORE, 0),
                        (libc::RLIMIT_CPU, 3),
                        (libc::RLIMIT_FSIZE, 0),
                        (libc::RLIMIT_NOFILE, 32),
                    ] {
                        let limit = libc::rlimit {
                            rlim_cur: limit,
                            rlim_max: limit,
                        };
                        if libc::setrlimit(resource, &limit) != 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                    }
                    Ok(())
                });
            }
        }
        let mut child = command.spawn().map_err(|_| dependency())?;
        let group = i32::try_from(child.id().ok_or_else(dependency)?).map_err(|_| dependency())?;
        let input = child.stdin.take().ok_or_else(dependency)?;
        let output = child.stdout.take().ok_or_else(dependency)?;
        let mut stderr = child.stderr.take().ok_or_else(dependency)?;
        let diagnostics = Arc::new(StdMutex::new(CapturedDiagnostics::default()));
        let captured = diagnostics.clone();
        let task = tokio::spawn(async move {
            // Drain all bytes so stderr cannot block stdout. No raw diagnostics
            // escape this owner; only a capped byte count and truncation flag do.
            let mut buffer = [0u8; 1024];
            loop {
                match stderr.read(&mut buffer).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut state = captured.lock().unwrap();
                        let count = state.view.stderr_bytes.0.saturating_add(n as u64);
                        let retain = n.min(STDERR_LIMIT as usize - state.retained.len());
                        state.retained.extend_from_slice(&buffer[..retain]);
                        state.view.stderr_truncated |= count > STDERR_LIMIT;
                        state.view.stderr_bytes = Decimal(count.min(STDERR_LIMIT));
                    }
                }
            }
        });
        Ok((
            Box::new(ProcessChild {
                child,
                group,
                pipe: Arc::new(Mutex::new(Pipe { input, output })),
                diagnostics,
                stderr: task,
            }),
            build,
        ))
    }
}
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        a.dev() == b.dev()
            && a.ino() == b.ino()
            && a.len() == b.len()
            && a.mtime() == b.mtime()
            && a.mtime_nsec() == b.mtime_nsec()
            && a.ctime() == b.ctime()
            && a.ctime_nsec() == b.ctime_nsec()
    }
    #[cfg(not(unix))]
    {
        a.len() == b.len() && a.modified().ok() == b.modified().ok()
    }
}

impl NativeChild for ProcessChild {
    fn exchange(&self, request: WireRequest) -> Exchange {
        let pipe = self.pipe.clone();
        Box::pin(async move {
            let duration = if request.operation == 0 {
                START_TIMEOUT
            } else {
                EXCHANGE_TIMEOUT
            };
            tokio::time::timeout(duration, async {
                let mut pipe = pipe.lock().await;
                if request.operation != 0 {
                    let mut header = [0u8; 40];
                    header[0..4].copy_from_slice(&MAGIC.to_le_bytes());
                    header[4..6].copy_from_slice(&1u16.to_le_bytes());
                    header[6..8].copy_from_slice(&request.operation.to_le_bytes());
                    header[8..16].copy_from_slice(&request.id.to_le_bytes());
                    header[16..24].copy_from_slice(&request.generation.to_le_bytes());
                    header[24..32].copy_from_slice(&request.count.to_le_bytes());
                    pipe.input
                        .write_all(&header)
                        .await
                        .map_err(|_| uncertain(Cause::TransportFailure))?;
                    pipe.input
                        .flush()
                        .await
                        .map_err(|_| uncertain(Cause::TransportFailure))?;
                }
                let mut header = [0u8; 24];
                pipe.output
                    .read_exact(&mut header)
                    .await
                    .map_err(|_| uncertain(Cause::Disconnected))?;
                let (status, bytes) = parse_header(&header, request.id)?;
                let mut payload = vec![0; bytes];
                pipe.output
                    .read_exact(&mut payload)
                    .await
                    .map_err(|_| uncertain(Cause::Disconnected))?;
                require_nullable_fields(&payload)?;
                let view: NativeView =
                    serde_json::from_slice(&payload).map_err(|_| uncertain(Cause::InvalidReply))?;
                Ok(NativeReply { status, view })
            })
            .await
            .map_err(|_| uncertain(Cause::Timeout))?
        })
    }
    fn dispose(&mut self) -> Disposal<'_> {
        Box::pin(async move {
            if self.group == 0 {
                return Ok(());
            }
            // Signal only the group created by this owner. Keep ownership after
            // a failed reap: a replacement cannot start while it is unresolved.
            #[cfg(unix)]
            unsafe {
                libc::kill(-self.group, libc::SIGKILL);
            }
            let _ = self.child.start_kill();
            tokio::time::timeout(EXCHANGE_TIMEOUT, self.child.wait())
                .await
                .map_err(|_| {
                    Error::new(503, "Owned VM helper could not be reaped")
                        .with_code(Code::ResourceLimit)
                })?
                .map_err(|_| {
                    Error::new(503, "Owned VM helper disposal failed")
                        .with_code(Code::ApplicationFailed)
                })?;
            self.group = 0;
            // Once the exact group is gone, allow its last buffered diagnostics
            // to drain. A stuck inherited pipe still cannot delay disposal.
            if tokio::time::timeout(Duration::from_millis(100), &mut self.stderr)
                .await
                .is_err()
            {
                self.diagnostics.lock().unwrap().view.stderr_truncated = true;
                self.stderr.abort();
            }
            Ok(())
        })
    }
    fn diagnostics(&self) -> Diagnostics {
        self.diagnostics.lock().unwrap().view.clone()
    }
}
impl Drop for ProcessChild {
    fn drop(&mut self) {
        if self.group > 0 {
            #[cfg(unix)]
            unsafe {
                libc::kill(-self.group, libc::SIGKILL);
            }
        }
        self.stderr.abort();
    }
}
pub(super) fn require_nullable_fields(payload: &[u8]) -> Result<()> {
    // Option fields in a derived struct accept absent keys. Check presence
    // separately, without converting the input used by the strict typed parser:
    // duplicate fields are still rejected from the original bytes below.
    let fields: std::collections::BTreeMap<String, Box<serde_json::value::RawValue>> =
        serde_json::from_slice(payload).map_err(|_| uncertain(Cause::InvalidReply))?;
    if !fields.contains_key("transition") || !fields.contains_key("recorder_result") {
        return Err(uncertain(Cause::InvalidReply));
    }
    Ok(())
}
pub(super) fn parse_header(bytes: &[u8; 24], request: u64) -> Result<(u16, usize)> {
    let u16_at = |i| u16::from_le_bytes(bytes[i..i + 2].try_into().unwrap());
    let u32_at = |i| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
    let status = u16_at(6);
    let length = u32_at(16) as usize;
    if u32_at(0) != MAGIC
        || u16_at(4) != 1
        || status > 9
        || u64::from_le_bytes(bytes[8..16].try_into().unwrap()) != request
        || u32_at(20) != 0
        || length == 0
        || length > REPLY_LIMIT
    {
        return Err(uncertain(Cause::InvalidReply));
    }
    Ok((status, length))
}
