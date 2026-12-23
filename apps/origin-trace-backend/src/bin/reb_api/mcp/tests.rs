//! Tests of the MCP projection. The fake loopback servers and the connection
//! the tests share live here; each child module holds the tests of one topic.
use super::super::{operations, read_only_eligible, specification};
use super::call::call_tool;
use super::content::{Boundary, content_number_name, content_string_name, hidden_parameters};
use super::fields::Field;
use super::guide::instructions;
use super::listing::tools;
use super::paging::{oversized, pin_pages, shrunk_pages};
use super::results::{
    Inline, image_policy, project_completed, project_image, project_success_body,
};
use super::schema::{client_schema, schema_violation};
use super::session::{START_TOOL, session_start_tool};
use super::transport::{Frame, decode_request, read_frame};
use super::{Admission, Connection, dispatch};
use serde_json::json;
use std::collections::BTreeMap;
use std::io::Cursor;

#[path = "tests/content.rs"]
mod content;
#[path = "tests/guide.rs"]
mod guide;
#[path = "tests/listing.rs"]
mod listing;
#[path = "tests/omission.rs"]
mod omission;
#[path = "tests/paging.rs"]
mod paging;
#[path = "tests/protocol.rs"]
mod protocol;
#[path = "tests/summary.rs"]
mod summary;

fn test_connection(allow_effects: bool) -> Connection<'static> {
    Connection {
        base: "http://127.0.0.1:1/",
        admission: Admission::flags(allow_effects, false, false),
        timeout: 1.0,
        expected_instance: None,
    }
}

/// `document` as the answer of `operation` reaches a connection that has no
/// content admission.
fn withheld(operation: &str, document: &serde_json::Value) -> serde_json::Value {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let (_, _, definition) = &ops[operation];
    Boundary::new(&spec, operation, definition, 200, 160).withhold(document)
}

/// `body` as a successful answer of an operation the contract does not
/// describe, with content still in it, under an inline limit.
fn inlined(body: &[u8], limit: usize) -> serde_json::Value {
    let nothing = json!({});
    let boundary = Boundary::new(&nothing, "undeclared", &nothing, 200, 160);
    project_success_body(
        body,
        Inline {
            limit,
            string_chars: 160,
            withhold: Some(&boundary),
            lower: &["limit"],
        },
    )
}

/// Answers one request, then closes. Only used to prove what MCP returns.
fn serve_once(body: serde_json::Value) -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 4096];
        let _ = stream.read(&mut request);
        let body = body.to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    format!("http://{address}/")
}

/// Like `serve_once`, and also hands back the request line it received.
fn serve_once_recording(body: serde_json::Value) -> (String, std::sync::mpsc::Receiver<String>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 4096];
        let read = stream.read(&mut request).unwrap_or(0);
        let text = String::from_utf8_lossy(&request[..read]).into_owned();
        let _ = sender.send(text.lines().next().unwrap_or("").to_owned());
        let body = body.to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    (format!("http://{address}/"), receiver)
}

/// Answers one request per body in order, each on its own connection, and
/// hands back every request line it received.
fn serve_recording(bodies: Vec<serde_json::Value>) -> (String, std::sync::mpsc::Receiver<String>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for body in bodies {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            let read = stream.read(&mut request).unwrap_or(0);
            let text = String::from_utf8_lossy(&request[..read]).into_owned();
            let _ = sender.send(text.lines().next().unwrap_or("").to_owned());
            let body = body.to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    (format!("http://{address}/"), receiver)
}
