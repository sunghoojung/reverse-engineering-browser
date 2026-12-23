//! Newline-delimited JSON-RPC over stdio: bounded frames, request decoding,
//! responses, and retiring a connection.
use serde_json::{Value, json};
use std::io::{BufRead, Write};

pub(super) fn rpc_result(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

pub(super) fn rpc_error(id: Value, code: i32, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message.into()}
    })
}

pub(super) enum Frame {
    Eof,
    Empty,
    Rejected(&'static str),
    Message(Vec<u8>),
}

pub(super) fn read_frame(reader: &mut impl BufRead, limit: usize) -> std::io::Result<Frame> {
    let mut buf = Vec::new();
    let mut exceeded = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if buf.is_empty() && !exceeded {
                return Ok(Frame::Eof);
            }
            if exceeded {
                return Ok(Frame::Rejected("Message exceeds the MCP stdio line limit"));
            }
            return Ok(Frame::Message(buf));
        }
        if let Some(pos) = available.iter().position(|byte| *byte == b'\n') {
            if exceeded || buf.len().saturating_add(pos) > limit {
                reader.consume(pos + 1);
                return Ok(Frame::Rejected("Message exceeds the MCP stdio line limit"));
            }
            buf.extend_from_slice(&available[..pos]);
            reader.consume(pos + 1);
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
            if buf.iter().all(|byte| byte.is_ascii_whitespace()) {
                return Ok(Frame::Empty);
            }
            return Ok(Frame::Message(buf));
        }
        if buf.len().saturating_add(available.len()) > limit {
            exceeded = true;
            buf.clear();
        } else {
            buf.extend_from_slice(available);
        }
        let count = available.len();
        reader.consume(count);
    }
}

/// Reads messages on a thread of its own, so one that stops a call is seen
/// while that call runs. One message waits here at most: a client that sends
/// faster than calls may start is held up by its pipe.
pub(super) fn read_frames(limit: usize) -> tokio::sync::mpsc::Receiver<std::io::Result<Frame>> {
    let (sender, frames) = tokio::sync::mpsc::channel(1);
    std::thread::spawn(move || {
        let mut reader = std::io::BufReader::new(std::io::stdin().lock());
        loop {
            let frame = read_frame(&mut reader, limit);
            let last = !matches!(
                frame,
                Ok(Frame::Empty | Frame::Rejected(_) | Frame::Message(_))
            );
            if sender.blocking_send(frame).is_err() || last {
                return;
            }
        }
    });
    frames
}

pub(super) fn decode_request(bytes: &[u8]) -> Result<Value, &'static str> {
    let text = std::str::from_utf8(bytes).map_err(|_| "Parse error")?;
    let value: Value = serde_json::from_str(text).map_err(|_| "Parse error")?;
    if value.is_array() {
        return Err("JSON-RPC batches are not supported");
    }
    if !value.is_object() {
        return Err("Parse error");
    }
    Ok(value)
}

pub(super) fn request_id(message: &Value) -> Result<Value, ()> {
    match message.get("id") {
        Some(Value::Null | Value::String(_) | Value::Number(_)) => Ok(message["id"].clone()),
        Some(_) => Err(()),
        None => Ok(Value::Null),
    }
}

// A retired connection can never serve another call, so it exits after its
// refusal. Staying alive made clients report a connected server whose every
// call failed. Exiting lets the client show the disconnect, and a restart
// resolves the current endpoint again.
const RETIRED_EXIT: i32 = 3;

pub(super) fn retired() -> i32 {
    eprintln!(
        "reb-api mcp: this connection was retired because its endpoint or backend instance changed, became unavailable, or its session ended. Restart the MCP server to connect to the current endpoint."
    );
    RETIRED_EXIT
}

pub(super) fn write_message(message: &Value) -> std::io::Result<()> {
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(&mut stdout, message)?;
    stdout.write_all(b"\n")?;
    stdout.flush()
}
