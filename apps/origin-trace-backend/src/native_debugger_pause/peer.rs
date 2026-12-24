//! The contract peer's socket server: one request and one reply per
//! connection, the peer's own framing guard, and the same-user check.

use super::{
    ACTIVE_INDICATION,
    engine::{Engine, Lease},
    wire::{
        MAGIC, MAX_REQUEST_PAYLOAD, OP_GET_PROPERTIES, OP_STATE, REQUEST_HEADER, RESPONSE_HEADER,
        Status, VERSION, operation, silence_sigpipe, write_all,
    },
};
use serde_json::{Value, json};
use std::{
    io::Read,
    os::unix::{
        fs::PermissionsExt,
        io::AsRawFd,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

/// The contract peer. One request and one reply per connection, with the same
/// private-socket permissions a browser peer must publish.
pub struct Peer {
    socket: PathBuf,
    engine: Arc<Mutex<Engine>>,
    shutdown: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// The browser's own clock: it runs the page on after a resume and
    /// expires a lease whether or not any client is still there.
    clock: Option<JoinHandle<()>>,
    _directory: tempfile::TempDir,
}

impl Peer {
    pub fn spawn(engine: Engine) -> std::io::Result<Self> {
        let directory = tempfile::tempdir()?;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))?;
        let socket = directory.path().join("native-debugger.sock");
        let listener = UnixListener::bind(&socket)?;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
        let engine = Arc::new(Mutex::new(engine));
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_engine = Arc::clone(&engine);
        let thread_shutdown = Arc::clone(&shutdown);
        let thread = std::thread::Builder::new()
            .name("native-debugger-peer".into())
            .spawn(move || serve(listener, thread_shutdown, thread_engine))?;
        let clock_engine = Arc::clone(&engine);
        let clock_shutdown = Arc::clone(&shutdown);
        let clock = std::thread::Builder::new()
            .name("native-debugger-clock".into())
            .spawn(move || {
                while !clock_shutdown.load(Ordering::SeqCst) {
                    {
                        let mut engine = clock_engine
                            .lock()
                            .unwrap_or_else(|error| error.into_inner());
                        engine.pump();
                        engine.enforce_lease();
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            })?;
        Ok(Self {
            socket,
            engine,
            shutdown,
            thread: Some(thread),
            clock: Some(clock),
            _directory: directory,
        })
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    pub fn with_engine<T>(&self, body: impl FnOnce(&mut Engine) -> T) -> T {
        let mut engine = self
            .engine
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        body(&mut engine)
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let _ = UnixStream::connect(&self.socket);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if let Some(clock) = self.clock.take() {
            let _ = clock.join();
        }
    }
}

fn serve(listener: UnixListener, shutdown: Arc<AtomicBool>, engine: Arc<Mutex<Engine>>) {
    loop {
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        let Ok((stream, _)) = listener.accept() else {
            break;
        };
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        let _ = handle_connection(stream, &engine);
    }
}

pub(super) struct RequestHeader {
    operation: u16,
    pub(super) id: u64,
    target: u64,
    lease: u64,
    pub(super) payload_len: usize,
}

pub(super) fn decode_request(bytes: &[u8; REQUEST_HEADER]) -> Option<RequestHeader> {
    let magic = u32::from_le_bytes(bytes[0..4].try_into().ok()?);
    let version = u16::from_le_bytes(bytes[4..6].try_into().ok()?);
    let operation = u16::from_le_bytes(bytes[6..8].try_into().ok()?);
    let id = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let payload_len = u32::from_le_bytes(bytes[40..44].try_into().ok()?) as usize;
    let tail = u32::from_le_bytes(bytes[44..48].try_into().ok()?);
    let reserved = u64::from_le_bytes(bytes[24..32].try_into().ok()?);
    if magic != MAGIC
        || version != VERSION
        || id == 0
        || tail != 0
        || reserved != 0
        || operation == 0
        || operation > OP_GET_PROPERTIES
        || payload_len > MAX_REQUEST_PAYLOAD
    {
        return None;
    }
    Some(RequestHeader {
        operation,
        id,
        target: u64::from_le_bytes(bytes[16..24].try_into().ok()?),
        lease: u64::from_le_bytes(bytes[32..40].try_into().ok()?),
        payload_len,
    })
}

pub(super) fn encode_reply(
    id: u64,
    status: Status,
    paused: bool,
    resumed: bool,
    body: &[u8],
) -> Vec<u8> {
    let mut reply = Vec::with_capacity(RESPONSE_HEADER + body.len());
    reply.extend_from_slice(&MAGIC.to_le_bytes());
    reply.extend_from_slice(&VERSION.to_le_bytes());
    reply.extend_from_slice(&status.code().to_le_bytes());
    reply.extend_from_slice(&id.to_le_bytes());
    reply.push(u8::from(paused));
    reply.push(0);
    reply.extend_from_slice(&u16::from(resumed).to_le_bytes());
    reply.extend_from_slice(&(body.len() as u32).to_le_bytes());
    reply.extend_from_slice(&0u64.to_le_bytes());
    reply.extend_from_slice(body);
    reply
}

fn handle_connection(mut stream: UnixStream, engine: &Mutex<Engine>) -> std::io::Result<()> {
    silence_sigpipe(&stream);
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    if !same_user(&stream) {
        return Ok(());
    }
    let mut header = [0u8; REQUEST_HEADER];
    stream.read_exact(&mut header)?;
    let Some(request) = decode_request(&header) else {
        return write_all(
            &mut stream,
            &encode_reply(1, Status::Malformed, false, false, b"{}"),
        );
    };
    let mut payload = vec![0u8; request.payload_len];
    if request.payload_len > 0 {
        stream.read_exact(&mut payload)?;
    }
    let body: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    let mut engine = engine.lock().unwrap_or_else(|error| error.into_inner());
    if request.operation == OP_STATE {
        let mut state = engine.state_value();
        if let Some(object) = state.as_object_mut() {
            object.insert("action".into(), json!("state"));
            object.insert("status".into(), json!(Status::Ok.as_str()));
            object.insert("resumed".into(), json!(false));
        }
        let paused = engine.is_paused();
        let encoded = serde_json::to_vec(&state).unwrap_or_default();
        return write_all(
            &mut stream,
            &encode_reply(request.id, Status::Ok, paused, false, &encoded),
        );
    }
    let Some(action) = body["action"].as_str().map(str::to_owned) else {
        return write_all(
            &mut stream,
            &encode_reply(
                request.id,
                Status::Malformed,
                engine.is_paused(),
                false,
                b"{}",
            ),
        );
    };
    if operation(&action) != Some(request.operation) {
        return write_all(
            &mut stream,
            &encode_reply(
                request.id,
                Status::Malformed,
                engine.is_paused(),
                false,
                b"{}",
            ),
        );
    }
    let outcome = engine.command(request.operation, request.target, request.lease, &body);
    let paused = engine.is_paused();
    let reply = json!({
        "action": action,
        "status": outcome.status.as_str(),
        "reason": outcome.reason,
        "active_indication": if engine.authorized.is_some() {
            json!(ACTIVE_INDICATION)
        } else {
            Value::Null
        },
        "paused": paused,
        "resumed": outcome.resumed,
        "lease": engine.lease.as_ref().map(Lease::value),
        // No command reply carries a pause: a step cannot know the next one,
        // and the current one is read from the state. The browser answers the
        // same way.
        "pause": Value::Null,
        "breakpoint": outcome.breakpoint,
        "value": outcome.value,
        "properties": outcome.properties,
    });
    let encoded = serde_json::to_vec(&reply).unwrap_or_default();
    write_all(
        &mut stream,
        &encode_reply(
            request.id,
            outcome.status,
            paused,
            outcome.resumed,
            &encoded,
        ),
    )
}

fn same_user(stream: &UnixStream) -> bool {
    peer_uid(stream) == Some(unsafe { libc::getuid() })
}

/// The same peer check the live Wasm socket makes, with the same platform
/// split: Linux reads SO_PEERCRED, the BSDs read getpeereid, and anything
/// else refuses rather than guessing.
fn peer_uid(stream: &UnixStream) -> Option<libc::uid_t> {
    let fd = stream.as_raw_fd();
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let mut cred = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut len = libc::socklen_t::try_from(std::mem::size_of::<libc::ucred>()).unwrap_or(0);
        // SAFETY: a live socket descriptor and correctly sized out parameters.
        let ok = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                std::ptr::from_mut(&mut cred).cast(),
                &mut len,
            )
        };
        (ok == 0).then_some(cred.uid)
    }
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
    {
        let mut uid: libc::uid_t = 0;
        let mut gid: libc::gid_t = 0;
        // SAFETY: a live socket descriptor and two owned out parameters.
        let ok = unsafe { libc::getpeereid(fd, &mut uid, &mut gid) };
        let _ = gid;
        (ok == 0).then_some(uid)
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd"
    )))]
    {
        let _ = fd;
        None
    }
}
