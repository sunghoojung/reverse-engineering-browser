//! The API's side of the socket: an action encoded into a request payload, one
//! bounded exchange with a trusted socket, and the response header checked
//! before its body is read.
use super::{
    MAGIC, MAX_ARGS, MAX_NAME_BYTES, MAX_PAYLOAD, MEMORY_SLICE, NEXT_REQUEST, OP_CALL_EXPORT,
    OP_CALL_FUNCTION, OP_LIST, OP_READ, OP_WRITE, REQUEST_HEADER, RESPONSE_HEADER, Status, VERSION,
    silence_sigpipe, unavailable, uncertain, write_msg,
};
use crate::{
    error::{Cause, Error, Result},
    validation,
};
use serde_json::{Value, json};
use std::{
    io::Read,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::UnixStream,
    },
    path::Path,
    sync::atomic::Ordering,
    time::Duration,
};

pub(super) fn encode_action(action: &str, value: &Value) -> Result<(u16, Vec<u8>)> {
    match action {
        "read_memory" => {
            let mut payload = Vec::new();
            push_name(&mut payload, value["memory"].as_str().unwrap_or(""))?;
            push_u32(&mut payload, field_u32(value, "offset")?);
            let length = field_u32(value, "length")?;
            if length == 0 || length > MEMORY_SLICE {
                return Err(Error::bad("Memory length must be 1 to 4096"));
            }
            push_u32(&mut payload, length);
            Ok((OP_READ, payload))
        }
        "write_memory" => {
            let bytes = value["bytes"]
                .as_array()
                .ok_or_else(|| Error::bad("Memory bytes must be an array"))?;
            if bytes.is_empty() || bytes.len() > MEMORY_SLICE as usize {
                return Err(Error::bad("Memory length must be 1 to 4096"));
            }
            let mut raw = Vec::with_capacity(bytes.len());
            for byte in bytes {
                let byte = byte
                    .as_u64()
                    .filter(|byte| *byte <= 255)
                    .ok_or_else(|| Error::bad("Memory bytes must be integers from 0 to 255"))?;
                raw.push(byte as u8);
            }
            let mut payload = Vec::new();
            push_name(&mut payload, value["memory"].as_str().unwrap_or(""))?;
            push_u32(&mut payload, field_u32(value, "offset")?);
            let len = u32::try_from(raw.len())
                .map_err(|_| Error::bad("Memory length must be 1 to 4096"))?;
            push_u32(&mut payload, len);
            payload.extend_from_slice(&raw);
            Ok((OP_WRITE, payload))
        }
        "call_export" => {
            let mut payload = Vec::new();
            push_name(&mut payload, value["export"].as_str().unwrap_or(""))?;
            push_args(&mut payload, &value["arguments"])?;
            Ok((OP_CALL_EXPORT, payload))
        }
        "call_function" => {
            let mut payload = Vec::new();
            push_u32(&mut payload, field_u32(value, "function_index")?);
            push_args(&mut payload, &value["arguments"])?;
            Ok((OP_CALL_FUNCTION, payload))
        }
        _ => Err(Error::bad("Live Wasm action is invalid")),
    }
}

fn field_u32(value: &Value, name: &str) -> Result<u32> {
    value[name]
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| Error::bad(format!("{name} is outside its range")))
}

pub(super) fn push_name(payload: &mut Vec<u8>, name: &str) -> Result<()> {
    if name.is_empty() || name.len() > MAX_NAME_BYTES {
        return Err(Error::bad("Wasm name is empty or longer than 64 bytes"));
    }
    let len = u16::try_from(name.len()).map_err(|_| Error::bad("Wasm name is too long"))?;
    payload.extend_from_slice(&len.to_le_bytes());
    payload.extend_from_slice(name.as_bytes());
    Ok(())
}

pub(super) fn push_u32(payload: &mut Vec<u8>, value: u32) {
    payload.extend_from_slice(&value.to_le_bytes());
}

fn push_args(payload: &mut Vec<u8>, value: &Value) -> Result<()> {
    let args = value
        .as_array()
        .ok_or_else(|| Error::bad("Wasm arguments must be an array"))?;
    if args.len() > MAX_ARGS {
        return Err(Error::bad("Wasm calls accept at most 16 arguments"));
    }
    let count = u16::try_from(args.len())
        .map_err(|_| Error::bad("Wasm calls accept at most 16 arguments"))?;
    payload.extend_from_slice(&count.to_le_bytes());
    payload.extend_from_slice(&0u16.to_le_bytes());
    for arg in args {
        let tag = match arg["type"].as_str() {
            Some("i32") => 1u8,
            Some("i64") => 2,
            Some("f32") => 3,
            Some("f64") => 4,
            _ => return Err(Error::bad("Wasm argument type is invalid")),
        };
        let bits = validation::canonical(&arg["bits"], 64, false, "Argument bits")?;
        if matches!(tag, 1 | 3) && bits > u64::from(u32::MAX) {
            return Err(Error::bad("Argument bits do not fit the argument type"));
        }
        payload.push(tag);
        payload.extend_from_slice(&bits.to_le_bytes());
    }
    Ok(())
}

pub(super) fn exchange(
    socket: &Path,
    op: u16,
    instance: u64,
    high: u64,
    low: u64,
    epoch: u64,
    payload: &[u8],
) -> Result<Value> {
    trusted_socket(socket)?;
    let mut stream = UnixStream::connect(socket).map_err(|_| {
        unavailable(
            "The live Wasm command peer is not available. No memory was read or written and no function was entered.",
        )
    })?;
    silence_sigpipe(&stream);
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|_| unavailable("The live Wasm command peer could not be timed."))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(|_| unavailable("The live Wasm command peer could not be timed."))?;
    let id = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
    let mut request = Vec::with_capacity(REQUEST_HEADER + payload.len());
    request.extend_from_slice(&MAGIC.to_le_bytes());
    request.extend_from_slice(&VERSION.to_le_bytes());
    request.extend_from_slice(&op.to_le_bytes());
    request.extend_from_slice(&id.to_le_bytes());
    request.extend_from_slice(&instance.to_le_bytes());
    request.extend_from_slice(&high.to_le_bytes());
    request.extend_from_slice(&low.to_le_bytes());
    request.extend_from_slice(&epoch.to_le_bytes());
    let len = u32::try_from(payload.len()).map_err(|_| Error::bad("Wasm command is too large"))?;
    request.extend_from_slice(&len.to_le_bytes());
    request.extend_from_slice(&0u32.to_le_bytes());
    request.extend_from_slice(payload);
    write_msg(&mut stream, &request).map_err(|_| {
        uncertain(
            Cause::Disconnected,
            "The live Wasm command peer disconnected after the command was sent. Whether it ran is unknown.",
        )
    })?;
    let mut header = [0u8; RESPONSE_HEADER];
    stream.read_exact(&mut header).map_err(|error| {
        let cause = if error.kind() == std::io::ErrorKind::TimedOut || error.kind() == std::io::ErrorKind::WouldBlock
        {
            Cause::Timeout
        } else {
            Cause::Disconnected
        };
        uncertain(
            cause,
            "The live Wasm command peer did not finish its reply. Whether the command ran is unknown.",
        )
    })?;
    let response = decode_response(&header).ok_or_else(|| {
        uncertain(
            Cause::InvalidReply,
            "The live Wasm command peer reply was malformed. Whether the command ran is unknown.",
        )
    })?;
    if response.id != id || response.payload_len > MAX_PAYLOAD {
        return Err(uncertain(
            Cause::InvalidReply,
            "The live Wasm command peer reply was malformed. Whether the command ran is unknown.",
        ));
    }
    let mut body = vec![0u8; response.payload_len];
    if response.payload_len > 0 {
        stream.read_exact(&mut body).map_err(|_| {
            uncertain(
                Cause::Disconnected,
                "The live Wasm command peer reply was truncated. Whether the command ran is unknown.",
            )
        })?;
    }
    if response.status == Status::Malformed {
        return Err(uncertain(
            Cause::InvalidReply,
            "The live Wasm command peer rejected the command framing. Whether a previous command ran is unchanged.",
        ));
    }
    let value: Value = serde_json::from_slice(&body).map_err(|_| {
        uncertain(
            Cause::InvalidReply,
            "The live Wasm command peer reply was not JSON. Whether the command ran is unknown.",
        )
    })?;
    if op == OP_LIST {
        // A list does not enter a function or consume a sample. A header that
        // says otherwise is not an attachment inventory.
        if response.status != Status::Ok
            || response.entered
            || response.gap
            || response.samples != 0
        {
            return Err(uncertain(
                Cause::InvalidReply,
                "The live Wasm command peer reply did not match the list command. Whether it ran is unknown.",
            ));
        }
        return Ok(value);
    }
    if value["status"] != response.status.as_str()
        || value["entered"] != json!(response.entered)
        || value["budget_gap"] != json!(response.gap)
        || value["samples_consumed"] != json!(response.samples)
    {
        return Err(uncertain(
            Cause::InvalidReply,
            "The live Wasm command peer reply disagreed with its header. Whether the command ran is unknown.",
        ));
    }
    Ok(value)
}

struct ResponseHeader {
    id: u64,
    status: Status,
    entered: bool,
    samples: u64,
    gap: bool,
    payload_len: usize,
}

fn decode_response(bytes: &[u8]) -> Option<ResponseHeader> {
    if bytes.len() != RESPONSE_HEADER {
        return None;
    }
    let magic = u32::from_le_bytes(bytes[0..4].try_into().ok()?);
    let version = u16::from_le_bytes(bytes[4..6].try_into().ok()?);
    let status = Status::from_code(u16::from_le_bytes(bytes[6..8].try_into().ok()?))?;
    let id = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let entered = match bytes[16] {
        0 => false,
        1 => true,
        _ => return None,
    };
    let samples = u64::from(bytes[17]);
    let flags = u16::from_le_bytes(bytes[18..20].try_into().ok()?);
    let payload_len = u32::from_le_bytes(bytes[20..24].try_into().ok()?) as usize;
    let reserved = u32::from_le_bytes(bytes[24..28].try_into().ok()?);
    let pad = u32::from_le_bytes(bytes[28..32].try_into().ok()?);
    if magic != MAGIC || version != VERSION || id == 0 || reserved != 0 || pad != 0 || flags > 1 {
        return None;
    }
    Some(ResponseHeader {
        id,
        status,
        entered,
        samples,
        gap: flags == 1,
        payload_len,
    })
}

fn trusted_socket(path: &Path) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| {
            unavailable("The live Wasm command socket is not in a private directory.")
        })?;
    let directory = std::fs::symlink_metadata(parent)
        .map_err(|_| unavailable("The live Wasm command socket is not available."))?;
    let socket = std::fs::symlink_metadata(path)
        .map_err(|_| unavailable("The live Wasm command socket is not available."))?;
    let uid = unsafe { libc::geteuid() };
    if directory.file_type().is_symlink()
        || !directory.is_dir()
        || directory.uid() != uid
        || directory.permissions().mode() & 0o777 != 0o700
        || socket.file_type().is_symlink()
        || !socket.file_type().is_socket()
        || socket.uid() != uid
        || socket.permissions().mode() & 0o777 != 0o600
    {
        return Err(unavailable(
            "The live Wasm command socket is not a private user socket. No command was sent.",
        ));
    }
    Ok(())
}
