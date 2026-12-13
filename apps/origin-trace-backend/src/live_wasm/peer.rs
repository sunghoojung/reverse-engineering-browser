//! The socket peer tests drive: a same-user Unix socket served on its own
//! thread, request framing and payload parsing, and the command each request
//! performs against the engine, answered with a framed reply.
use super::{
    MAGIC, MAX_ARGS, MAX_NAME_BYTES, MAX_PAYLOAD, MEMORY_SLICE, OP_CALL_EXPORT, OP_CALL_FUNCTION,
    OP_LIST, OP_READ, OP_WRITE, REQUEST_HEADER, RESPONSE_HEADER, Source, Status, VERSION, Val, dec,
    engine::{Engine, Outcome, Recorded, empty_record},
    num_name, same_user, silence_sigpipe, write_msg,
};
use serde_json::{Value, json};
use std::{
    io::Read,
    os::unix::{
        fs::PermissionsExt,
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

pub struct Peer {
    socket: PathBuf,
    engine: Arc<Mutex<Engine>>,
    shutdown: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    _dir: tempfile::TempDir,
}

impl Peer {
    pub fn spawn(engine: Engine) -> std::io::Result<Self> {
        let dir = tempfile::tempdir()?;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
        let socket = dir.path().join("live-wasm.sock");
        let listener = UnixListener::bind(&socket)?;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
        let engine = Arc::new(Mutex::new(engine));
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_engine = Arc::clone(&engine);
        let thread_shutdown = Arc::clone(&shutdown);
        let thread = std::thread::Builder::new()
            .name("live-wasm-peer".into())
            .spawn(move || serve(listener, thread_shutdown, thread_engine))?;
        Ok(Self {
            socket,
            engine,
            shutdown,
            thread: Some(thread),
            _dir: dir,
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

fn handle_connection(mut stream: UnixStream, engine: &Mutex<Engine>) -> std::io::Result<()> {
    silence_sigpipe(&stream);
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    if !same_user(&stream) {
        return Ok(());
    }
    let mut header = [0u8; REQUEST_HEADER];
    stream.read_exact(&mut header)?;
    let request = match decode_request(&header) {
        Some(request) => request,
        None => {
            let _ = write_reply(
                &mut stream,
                &reply(0, Status::Malformed, false, &empty_record(), b""),
            );
            return Ok(());
        }
    };
    if request.payload_len > MAX_PAYLOAD {
        let _ = write_reply(
            &mut stream,
            &reply(request.id, Status::Malformed, false, &empty_record(), b""),
        );
        return Ok(());
    }
    let mut payload = vec![0u8; request.payload_len];
    if request.payload_len > 0 {
        stream.read_exact(&mut payload)?;
    }
    let mut engine = engine.lock().unwrap_or_else(|error| error.into_inner());
    let (status, entered, recorded, body) = dispatch(&mut engine, &request, &payload);
    write_reply(
        &mut stream,
        &reply(request.id, status, entered, &recorded, body.as_bytes()),
    )
}

pub(super) struct Request {
    pub(super) id: u64,
    pub(super) op: u16,
    pub(super) instance: u64,
    pub(super) high: u64,
    pub(super) low: u64,
    pub(super) epoch: u64,
    pub(super) payload_len: usize,
}

fn decode_request(bytes: &[u8]) -> Option<Request> {
    if bytes.len() != REQUEST_HEADER {
        return None;
    }
    let magic = u32::from_le_bytes(bytes[0..4].try_into().ok()?);
    let version = u16::from_le_bytes(bytes[4..6].try_into().ok()?);
    let op = u16::from_le_bytes(bytes[6..8].try_into().ok()?);
    let id = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let instance = u64::from_le_bytes(bytes[16..24].try_into().ok()?);
    let high = u64::from_le_bytes(bytes[24..32].try_into().ok()?);
    let low = u64::from_le_bytes(bytes[32..40].try_into().ok()?);
    let epoch = u64::from_le_bytes(bytes[40..48].try_into().ok()?);
    let payload_len = u32::from_le_bytes(bytes[48..52].try_into().ok()?) as usize;
    let reserved = u32::from_le_bytes(bytes[52..56].try_into().ok()?);
    if magic != MAGIC || version != VERSION || id == 0 || reserved != 0 {
        return None;
    }
    if !matches!(
        op,
        OP_LIST | OP_READ | OP_WRITE | OP_CALL_EXPORT | OP_CALL_FUNCTION
    ) {
        return None;
    }
    Some(Request {
        id,
        op,
        instance,
        high,
        low,
        epoch,
        payload_len,
    })
}

pub(super) fn dispatch(
    engine: &mut Engine,
    request: &Request,
    payload: &[u8],
) -> (Status, bool, Recorded, String) {
    if request.op == OP_LIST {
        if request.instance != 0
            || request.high != 0
            || request.low != 0
            || request.epoch != 0
            || !payload.is_empty()
        {
            return (Status::Malformed, false, empty_record(), String::new());
        }
        engine.note_command();
        let body = engine.state_json().to_string();
        return (Status::Ok, false, empty_record(), body);
    }
    let action = match request.op {
        OP_READ => "read_memory",
        OP_WRITE => "write_memory",
        OP_CALL_EXPORT => "call_export",
        OP_CALL_FUNCTION => "call_function",
        _ => return (Status::Malformed, false, empty_record(), String::new()),
    };
    let identity = (request.instance, request.high, request.low, request.epoch);
    let parsed = parse_payload(request.op, payload);
    let parsed = match parsed {
        Ok(parsed) => parsed,
        Err(()) => return (Status::Malformed, false, empty_record(), String::new()),
    };
    engine.note_command();
    if let Some(status) = engine.admit(request.instance, request.high, request.low, request.epoch) {
        let body = engine.refusal(action, identity, status).to_string();
        return (status, false, empty_record(), body);
    }
    let (status, entered, recorded, memory, results, export, function_index) =
        perform(engine, parsed);
    let body = engine
        .outcome(Outcome {
            action,
            identity,
            status,
            entered,
            recorded: &recorded,
            memory,
            results,
            export,
            function_index,
        })
        .to_string();
    (status, entered, recorded, body)
}

pub(super) enum Parsed {
    Read {
        name: String,
        offset: u32,
        length: u32,
    },
    Write {
        name: String,
        offset: u32,
        bytes: Vec<u8>,
    },
    Export {
        name: String,
        args: Vec<Val>,
    },
    Function {
        index: u32,
        args: Vec<Val>,
    },
}

fn parse_payload(op: u16, mut payload: &[u8]) -> std::result::Result<Parsed, ()> {
    match op {
        OP_READ => {
            let name = take_name(&mut payload)?;
            let offset = take_u32(&mut payload)?;
            let length = take_u32(&mut payload)?;
            if length == 0 || length > MEMORY_SLICE || !payload.is_empty() {
                return Err(());
            }
            Ok(Parsed::Read {
                name,
                offset,
                length,
            })
        }
        OP_WRITE => {
            let name = take_name(&mut payload)?;
            let offset = take_u32(&mut payload)?;
            let length = take_u32(&mut payload)?;
            if length == 0 || length > MEMORY_SLICE || payload.len() != length as usize {
                return Err(());
            }
            Ok(Parsed::Write {
                name,
                offset,
                bytes: payload.to_vec(),
            })
        }
        OP_CALL_EXPORT => {
            let name = take_name(&mut payload)?;
            let args = take_args(&mut payload)?;
            if !payload.is_empty() {
                return Err(());
            }
            Ok(Parsed::Export { name, args })
        }
        OP_CALL_FUNCTION => {
            let index = take_u32(&mut payload)?;
            let args = take_args(&mut payload)?;
            if !payload.is_empty() {
                return Err(());
            }
            Ok(Parsed::Function { index, args })
        }
        _ => Err(()),
    }
}

fn take_name(payload: &mut &[u8]) -> std::result::Result<String, ()> {
    if payload.len() < 2 {
        return Err(());
    }
    let len = u16::from_le_bytes(payload[..2].try_into().unwrap()) as usize;
    *payload = &payload[2..];
    if len == 0 || len > MAX_NAME_BYTES || payload.len() < len {
        return Err(());
    }
    let name = std::str::from_utf8(&payload[..len])
        .map_err(|_| ())?
        .to_owned();
    *payload = &payload[len..];
    if name.len() != len {
        return Err(());
    }
    Ok(name)
}

fn take_u32(payload: &mut &[u8]) -> std::result::Result<u32, ()> {
    if payload.len() < 4 {
        return Err(());
    }
    let value = u32::from_le_bytes(payload[..4].try_into().unwrap());
    *payload = &payload[4..];
    Ok(value)
}

fn take_args(payload: &mut &[u8]) -> std::result::Result<Vec<Val>, ()> {
    if payload.len() < 4 {
        return Err(());
    }
    let count = u16::from_le_bytes(payload[..2].try_into().unwrap()) as usize;
    let reserved = u16::from_le_bytes(payload[2..4].try_into().unwrap());
    *payload = &payload[4..];
    if reserved != 0 || count > MAX_ARGS {
        return Err(());
    }
    let mut args = Vec::with_capacity(count);
    for _ in 0..count {
        if payload.len() < 9 {
            return Err(());
        }
        let tag = payload[0];
        let bits = u64::from_le_bytes(payload[1..9].try_into().unwrap());
        *payload = &payload[9..];
        let value = match tag {
            1 if bits <= u64::from(u32::MAX) => Val::I32(bits as u32),
            2 => Val::I64(bits),
            3 if bits <= u64::from(u32::MAX) => Val::F32(bits as u32),
            4 => Val::F64(bits),
            _ => return Err(()),
        };
        args.push(value);
    }
    Ok(args)
}

pub(super) fn perform(
    engine: &mut Engine,
    parsed: Parsed,
) -> (Status, bool, Recorded, Value, Value, Value, Value) {
    match parsed {
        Parsed::Read {
            name,
            offset,
            length,
        } => {
            let Some(memory) = engine
                .memories
                .iter()
                .find(|memory| memory.name.as_deref() == Some(name.as_str()))
            else {
                return refuse_fields(Status::UnknownMemory);
            };
            if memory.shared {
                return refuse_fields(Status::Unsupported);
            }
            let end = offset as u64 + length as u64;
            if end > memory.bytes.len() as u64 {
                return refuse_fields(Status::OutOfBounds);
            }
            let start = offset as usize;
            let bytes = memory.bytes[start..start + length as usize].to_vec();
            let body = memory_json(&name, offset, &bytes, memory.bytes.len());
            (
                Status::Ok,
                false,
                empty_record(),
                body,
                Value::Null,
                Value::Null,
                Value::Null,
            )
        }
        Parsed::Write {
            name,
            offset,
            bytes,
        } => {
            let Some(memory) = engine
                .memories
                .iter_mut()
                .find(|memory| memory.name.as_deref() == Some(name.as_str()))
            else {
                return refuse_fields(Status::UnknownMemory);
            };
            if memory.shared {
                return refuse_fields(Status::Unsupported);
            }
            let end = offset as u64 + bytes.len() as u64;
            if end > memory.bytes.len() as u64 {
                return refuse_fields(Status::OutOfBounds);
            }
            let start = offset as usize;
            memory.bytes[start..start + bytes.len()].copy_from_slice(&bytes);
            let len = memory.bytes.len();
            let stored = memory.bytes[start..start + bytes.len()].to_vec();
            engine.writes = engine.writes.saturating_add(1);
            (
                Status::Ok,
                false,
                empty_record(),
                memory_json(&name, offset, &stored, len),
                Value::Null,
                Value::Null,
                Value::Null,
            )
        }
        Parsed::Export { name, args } => {
            let Some(index) = engine
                .functions
                .iter()
                .position(|func| func.export_name.as_deref() == Some(name.as_str()))
            else {
                return (
                    Status::UnknownExport,
                    false,
                    empty_record(),
                    Value::Null,
                    Value::Null,
                    json!(name),
                    Value::Null,
                );
            };
            let (status, entered, results, recorded) =
                engine.call(index as u32, &args, Source::LiveCall);
            (
                status,
                entered,
                recorded,
                Value::Null,
                results_json(results),
                json!(name),
                json!(index),
            )
        }
        Parsed::Function { index, args } => {
            let (status, entered, results, recorded) = engine.call(index, &args, Source::LiveCall);
            (
                status,
                entered,
                recorded,
                Value::Null,
                results_json(results),
                Value::Null,
                json!(index),
            )
        }
    }
}

fn refuse_fields(status: Status) -> (Status, bool, Recorded, Value, Value, Value, Value) {
    (
        status,
        false,
        empty_record(),
        Value::Null,
        Value::Null,
        Value::Null,
        Value::Null,
    )
}

fn memory_json(name: &str, offset: u32, bytes: &[u8], byte_length: usize) -> Value {
    json!({
        "name": name,
        "offset": offset,
        "length": bytes.len(),
        "byte_length": byte_length,
        "shared": false,
        "bytes": bytes,
    })
}

fn results_json(results: Option<Vec<Val>>) -> Value {
    let Some(results) = results else {
        return Value::Null;
    };
    Value::Array(
        results
            .into_iter()
            .map(|value| json!({"type": num_name(value.ty()), "bits": dec(value.bits())}))
            .collect(),
    )
}

fn reply(id: u64, status: Status, entered: bool, recorded: &Recorded, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(RESPONSE_HEADER + body.len());
    out.extend_from_slice(&MAGIC.to_le_bytes());
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&status.code().to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.push(u8::from(entered));
    out.push(u8::try_from(recorded.samples.len()).unwrap_or(255));
    let flags: u16 = u16::from(recorded.gap);
    out.extend_from_slice(&flags.to_le_bytes());
    let len = u32::try_from(body.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    debug_assert_eq!(out.len(), RESPONSE_HEADER);
    out.extend_from_slice(body);
    out
}

fn write_reply(stream: &mut UnixStream, bytes: &[u8]) -> std::io::Result<()> {
    write_msg(stream, bytes)
}
