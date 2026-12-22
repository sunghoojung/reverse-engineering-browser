//! A stored session with the secret planted in each kind of captured content:
//! scripts, modules, bytecode, bodies, header blocks, cookies and payloads.
use super::detector::SECRET;
use crate::support::Server;
use base64::Engine;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub(super) const SCRIPT: &str = "10";
pub(super) const DATA_SCRIPT: &str = "12";
pub(super) const MODULE: &str = "20";
pub(super) const REBUILT_MODULE: &str = "21";
pub(super) const BYTECODE: &str = "30";
pub(super) const REQUEST: &str = "17";
pub(super) const COOKIE: &str = "sid";

/// The secret as little-endian words, the way a module or a typed array
/// holds it.
fn words() -> Vec<u32> {
    SECRET
        .as_bytes()
        .chunks(4)
        .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
        .collect()
}

fn listed<T: std::fmt::Display>(values: impl IntoIterator<Item = T>) -> String {
    let values = values.into_iter().map(|value| value.to_string());
    values.collect::<Vec<_>>().join(", ")
}

/// A script that holds the secret in a comment, strings, a string table, char
/// codes, typed array initializers and the dispatch of a small interpreter.
pub(super) fn script() -> String {
    let codes = listed(SECRET.bytes());
    let escaped = SECRET
        .bytes()
        .map(|byte| format!("\\x{byte:02x}"))
        .collect::<String>();
    let encoded = base64::engine::general_purpose::STANDARD.encode(SECRET);
    format!(
        r#"/* {SECRET} */
const table = ["{SECRET}", "log", "length", "push", "{escaped}", "charCodeAt", "{encoded}", "join", "slice", "apply"];
function lookup(index) {{ return table[index - 0]; }}
const codes = [{codes}];
const packed = new Uint8Array([{codes}]);
const wide = new Uint32Array([{wide}]);
function greet(name) {{ return "{SECRET}" + name; }}
function decode() {{ return String.fromCharCode({codes}); }}
function run(code) {{
  let pc = 0;
  const stack = [];
  while (pc < code.length) {{
    switch (code[pc++] ^ "{SECRET}".charCodeAt(0)) {{
      case 1: stack.push("{SECRET}"); break;
      case 2: stack.push(stack.pop() + stack.pop()); break;
      case 3: stack.push(code[pc++]); break;
      case 4: pc = code[pc]; break;
      default: return stack.pop();
    }}
  }}
}}
window.greet = greet;
console[lookup(0x1)](greet(lookup(0x0)), decode(), run(packed), wide.length, codes.length);
fetch("/collect", {{method: "POST", body: "k={SECRET}"}});
"#,
        wide = listed(words()),
    )
}

/// A module that holds the secret in a data segment, a custom section and
/// constants of each type. `build` changes one constant, so two builds differ.
fn module(build: u32) -> Vec<u8> {
    let words = words();
    let long = u64::from_le_bytes(SECRET.as_bytes()[..8].try_into().unwrap());
    let stores = words
        .iter()
        .enumerate()
        .map(|(index, word)| format!("(i32.store (i32.const {}) (i32.const {word}))\n", index * 4))
        .collect::<String>();
    let text = format!(
        r#"(module
  (@custom "note" "{SECRET}")
  (import "env" "log" (func $log (param i32)))
  (memory (export "memory") 1)
  (global $key i64 (i64.const {long}))
  (data (i32.const 64) "{SECRET}")
  (func $build (export "build") (result i32) (i32.const {build}))
  (func $fill (export "fill") (param i32) (result i32)
    {stores}
    (i64.store (i32.const 32) (i64.const {long}))
    (f32.store (i32.const 40) (f32.const {single:?}))
    (f64.store (i32.const 48) (f64.const {double:?}))
    (call $log (i32.const {first}))
    (i32.add (local.get 0) (i32.const {first})))
  (func $run (export "run") (param i32 i32) (result i32)
    (loop $next
      (block $halt (block $two (block $one (block $zero
        (br_table $zero $one $two $halt
          (i32.xor (i32.load8_u (local.get 0)) (i32.const {first}))))
        (local.set 1 (i32.const {first})))
        (local.set 1 (i32.add (local.get 1) (i32.const 1))))
        (local.set 0 (i32.add (local.get 0) (i32.const 1)))
        (br $next)))
    (local.get 1)))"#,
        first = words[0],
        single = f32::from_bits(words[1]),
        double = f64::from_bits(long),
    );
    wat::parse_str(&text).unwrap()
}

/// One cookie, as protocol/native-network-v3.md lays a list out.
fn cookie_list(sent: bool) -> Vec<u8> {
    let mut out = b"RBCK".to_vec();
    out.extend_from_slice(&[1, 0, if sent { 1 } else { 2 }, 0]);
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    let strings: [&[u8]; 6] = [
        COOKIE.as_bytes(),
        SECRET.as_bytes(),
        b".owned.test",
        b"/",
        b"",
        b"",
    ];
    let mut fixed = [0u8; 64];
    fixed[16..24].copy_from_slice(&1_700_000_000_000i64.to_le_bytes());
    (fixed[24], fixed[25], fixed[26], fixed[27], fixed[28]) = (1, 3, 2, 2, 2);
    fixed[32..36].copy_from_slice(&443i32.to_le_bytes());
    for (index, string) in strings.iter().enumerate() {
        fixed[36 + 4 * index..40 + 4 * index].copy_from_slice(&(string.len() as u32).to_le_bytes());
    }
    out.extend_from_slice(&fixed);
    for string in strings {
        out.extend_from_slice(string);
    }
    out
}

struct Capture {
    events: Vec<Value>,
    manifest: Vec<Value>,
    artifacts: std::path::PathBuf,
}

impl Capture {
    fn event(&mut self, category: &str, kind: &str, artifact: &str, payload: &[u8]) -> u64 {
        let sequence = self.events.len() as u64 + 1;
        let network = category == "network" && kind != "script_cookie";
        let parent = u64::from(network && sequence > 1);
        self.events
            .push(json!({"protocol_version": 3, "session_id": "1",
            "sequence_number": sequence.to_string(),
            "monotonic_time_ns": (1_000_000 * sequence).to_string(), "navigation_id": "0",
            "frame_id": "9", "artifact_id": artifact, "parent_event_id": parent.to_string(),
            "request_id": if network { REQUEST } else { "0" }, "process_id": 7, "thread_id": 1,
            "tab_id": 1, "category": category, "type": kind, "flags": 0,
            "status_code": if kind == "response_started" { 200 } else { 0 }, "error_code": 0,
            "encoded_data_length": "0", "decoded_body_length": "0", "resource_type": 0,
            "initiator_process_id": 0, "initiator_request_id": 0, "payload_encoding": "hex",
            "payload": hex::encode(payload), "payload_size": payload.len(),
            "payload_truncated": false}));
        sequence
    }

    fn artifact(&mut self, id: &str, kind: &str, origin: &str, creator: u64, bytes: &[u8]) {
        let hash = hex::encode(Sha256::digest(bytes));
        std::fs::write(self.artifacts.join(format!("blobs/{hash}.bin")), bytes).unwrap();
        let sensitive = !matches!(
            kind,
            "javascript" | "wasm" | "bytecode_buffer" | "source_map" | "wasm_error"
        );
        let context = !matches!(
            origin,
            "network_response" | "network_request" | "canvas_to_data_url"
        );
        self.manifest.push(
            json!({"protocol_version": 1, "artifact_id": id, "session_id": "1",
            "navigation_id": "0", "frame_id": "9",
            "parent_artifact_id": if kind == "bytecode_buffer" { SCRIPT } else { "0" },
            "creator_event_id": creator.to_string(),
            "execution_context_id": if context { "9" } else { "0" }, "capture_origin": origin,
            "kind": kind, "url": format!("https://owned.test/{id}"),
            "mime_type": match kind {
                "javascript" => "text/javascript",
                "wasm" => "application/wasm",
                "response_body" | "request_body" => "application/json",
                _ => "text/plain",
            },
            "byte_size": bytes.len(), "sha256": hash, "sensitive": sensitive,
            "content_path": format!("blobs/{hash}.bin")}),
        );
    }

    /// A header block and its record: protocol/native-network-v3.md, hop 0.
    fn headers(&mut self, id: &str, kind: &str, block: &str) {
        let response = kind == "response_headers";
        let mut record = [0u8; 128];
        (record[0], record[2], record[4], record[5]) = (1, 128, if response { 1 } else { 2 }, 1);
        record[8..12].copy_from_slice(&(block.lines().count() as u32).to_le_bytes());
        record[12..16].copy_from_slice(&(block.len() as u32).to_le_bytes());
        if response {
            record[20..22].copy_from_slice(&200u16.to_le_bytes());
        }
        record[48..80].copy_from_slice(&Sha256::digest(block));
        let creator = self.event("network", kind, id, &record);
        self.artifact(id, kind, "network_request", creator, block.as_bytes());
    }

    fn cookies(&mut self, id: &str, sent: bool) {
        let bytes = cookie_list(sent);
        let mut record = [0u8; 128];
        (record[0], record[2], record[4], record[5]) = (1, 128, if sent { 1 } else { 2 }, 1);
        record[8..12].copy_from_slice(&1u32.to_le_bytes());
        record[16..20].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        record[32..64].copy_from_slice(&Sha256::digest(&bytes));
        let creator = self.event("network", "cookie_list", id, &record);
        self.artifact(id, "cookie_list", "network_request", creator, &bytes);
    }
}

/// A complete recording of one thread, protocol/native-recording-stream-v1.md:
/// a script's text and name, a value the page read, a module and a copy of an
/// event.
fn recording(folder: &std::path::Path, module: &[u8]) {
    let header =
        |kind: u64, count: u64, payload: u64| 1u64 << 63 | kind << 56 | count << 48 | payload;
    let packed = |bytes: &[u8]| {
        let mut bytes = bytes.to_vec();
        bytes.resize(bytes.len().next_multiple_of(8), 0);
        bytes
            .chunks(8)
            .map(|word| u64::from_le_bytes(word.try_into().unwrap()))
            .collect::<Vec<_>>()
    };
    let secret = SECRET.as_bytes();
    let mut words = vec![header(0x01, 4, 1), 1_000, 0x000f_0007_0001_0002, 0xabcd, 3];
    // Source, name, input value and module.
    for (number, kind, bytes) in [
        (1, 4, secret),
        (2, 4, secret),
        (3, 5, secret),
        (4, 3, module),
    ] {
        let length = bytes.len() as u64;
        words.extend([header(0x04, 2, kind), number, length]);
        words.push(header(0x05, length.div_ceil(8), length));
        words.extend(packed(bytes));
        words.push(header(0x06, 0, 0));
    }
    words.extend([header(0x17, 5, 1), 1, secret.len() as u64, 2, 0, 0]);
    words.push(header(0x20, 6, 1));
    words.extend(packed(&Sha256::digest(module)));
    words.extend([module.len() as u64, 4]);
    // Process 7, thread 1, sequence 12, and the secret as its payload.
    let mut event = [0u64; 40];
    (event[2], event[3], event[5]) = (12, 1_000, 1 << 32 | 7);
    event[20..23].copy_from_slice(&packed(secret));
    words.push(header(0x03, 40, 0));
    words.extend(event);
    words.extend([header(0x08, 1, 2), words.len() as u64]);
    let body = words
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect::<Vec<_>>();
    let mut chunk = b"REBCHNK1".to_vec();
    chunk.extend_from_slice(&1u32.to_le_bytes());
    chunk.extend_from_slice(&0u32.to_le_bytes());
    for field in [1, 0, 0, words.len() as u64] {
        chunk.extend_from_slice(&u64::to_le_bytes(field));
    }
    chunk.resize(64, 0);
    chunk.extend_from_slice(&body);
    std::fs::create_dir_all(folder.join("streams/1")).unwrap();
    std::fs::write(folder.join("streams/1/0.rebr"), &chunk).unwrap();
    let manifest = json!({"schema": "reb-recording-manifest-v1", "session_id": "1", "closed": true,
        "incomplete": [], "streams": [{"stream": 1, "process_id": 7, "thread_id": 1,
            "thread_kind": 1, "state": "ended", "words": words.len(), "discarded_words": 0,
            "chunks": [{"words": words.len(), "sha256": hex::encode(Sha256::digest(&body))}]}]});
    std::fs::write(folder.join("manifest.json"), manifest.to_string()).unwrap();
}

/// What the evidence export and the signal profile read need beside the stores.
fn sidecars(root: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    for guard in ["events.jsonl.reb-lock-v1", "artifacts/evidence.reb-lock-v1"] {
        let guard = root.join(guard);
        std::fs::write(&guard, b"REB_EVIDENCE_GUARD_V1\n").unwrap();
        std::fs::set_permissions(&guard, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let event = |sequence: &str| json!({"process_id": 7, "sequence_number": sequence});
    let profile = json!({"protocol_version": 1, "document_kind": "request-signal-profile",
        "session_id": "1", "request_id": REQUEST, "root_event": event("1"),
        "initiator_event": null, "navigation_id": "0", "frame_id": "9",
        "signals": [{"category": "canvas", "relation": "same_context", "confidence": "correlated",
            "event_count": "1", "first_event": event("12"), "last_event": event("12")}],
        "coverage": {"parent_depth": 0, "parent_depth_limit": 32, "copied_from_initiator": false,
            "retention_truncated": false, "parent_depth_limited": false, "count_saturated": false}});
    std::fs::write(root.join("signals.jsonl"), format!("{profile}\n")).unwrap();
}

/// Writes the session into the stores of `server`.
pub(super) fn plant(server: &Server) {
    let root = server._root.path();
    let artifacts = root.join("artifacts");
    std::fs::create_dir_all(artifacts.join("blobs")).unwrap();
    let mut capture = Capture {
        events: Vec::new(),
        manifest: Vec::new(),
        artifacts: artifacts.clone(),
    };
    let secret = SECRET.as_bytes();
    let json_body = format!(
        r#"{{"token": "{SECRET}", "codes": [{}]}}"#,
        listed(SECRET.bytes())
    );

    capture.event("network", "request_started", "0", b"POST owned.test");
    let mut target = [0u8; 128];
    (target[0], target[2], target[4], target[8]) = (2, 128, 8, 2);
    target[12..20].copy_from_slice(b"/collect");
    capture.event("network", "request_target", "0", &target);
    let mut body = [0u8; 128];
    (body[0], body[2], body[4], body[5], body[6]) = (2, 128, 1, 4, 0b1_0011);
    body[7] = 16;
    body[8..16].copy_from_slice(&(json_body.len() as u64).to_le_bytes());
    body[16..24].copy_from_slice(&(json_body.len() as u64).to_le_bytes());
    body[24] = 1;
    body[32..64].copy_from_slice(&Sha256::digest(&json_body));
    body[64..80].copy_from_slice(b"application/json");
    let creator = capture.event("network", "request_body", "40", &body);
    capture.artifact(
        "40",
        "request_body",
        "network_request",
        creator,
        json_body.as_bytes(),
    );
    capture.headers(
        "41",
        "request_headers",
        &format!("X-Build: {SECRET}\r\nAuthorization: Bearer {SECRET}\r\nCookie: sid={SECRET}\r\n"),
    );
    capture.cookies("42", true);
    let started = capture.event(
        "network",
        "response_started",
        "0",
        b"application/json; protocol=h2",
    );
    capture.headers(
        "43",
        "response_headers",
        &format!(
            "Server: nginx/{SECRET}\r\nX-Vercel-Id: iad1::{SECRET}\r\nSet-Cookie: sid={SECRET}\r\n"
        ),
    );
    capture.cookies("44", false);
    capture.event("network", "response_body", "45", b"");
    capture.artifact(
        "45",
        "response_body",
        "network_response",
        started,
        json_body.as_bytes(),
    );
    capture.event("network", "request_completed", "0", b"");

    // `document.cookie = "sid=SECRET"`, with the digest of its value.
    let mut write = [0u8; 128];
    (write[0], write[2], write[4], write[8]) = (1, 128, 1, 1);
    write[12] = COOKIE.len() as u8;
    write[16] = secret.len() as u8;
    write[20] = (COOKIE.len() + secret.len() + 1) as u8;
    write[72..104].copy_from_slice(&Sha256::digest(secret));
    write[104..104 + COOKIE.len()].copy_from_slice(COOKIE.as_bytes());
    capture.event("network", "script_cookie", "0", &write);
    // A probe names an API call itself; what other records carry is the page's.
    capture.event("canvas", "api_call", SCRIPT, b"canvas.toDataURL");
    for (category, kind) in [
        ("runtime", "exception_observation"),
        ("runtime", "csp_violation"),
        ("runtime", "js_invocation_settle"),
        ("vm", "wasm_dispatch_observation"),
    ] {
        capture.event(category, kind, SCRIPT, secret);
    }

    capture.artifact(
        SCRIPT,
        "javascript",
        "network_response",
        started,
        script().as_bytes(),
    );
    capture.artifact(
        "11",
        "javascript",
        "dynamic_javascript",
        1,
        format!("const broken = \"{SECRET}\"; \"{SECRET}\" {SECRET} (").as_bytes(),
    );
    let inline = format!("/* {SECRET} */ run();");
    capture.artifact(
        DATA_SCRIPT,
        "javascript",
        "network_response",
        started,
        inline.as_bytes(),
    );
    capture.manifest.last_mut().unwrap()["url"] = json!(format!("data:text/javascript,{inline}"));
    capture.artifact(MODULE, "wasm", "webassembly_compile", 1, &module(1));
    capture.artifact(REBUILT_MODULE, "wasm", "webassembly_compile", 1, &module(2));
    let mut damaged = module(3);
    let middle = damaged.len() / 2;
    damaged.splice(middle..middle, *b"\xff\xff\xff");
    capture.artifact("22", "wasm", "webassembly_compile", 1, &damaged);
    capture.artifact("23", "wasm", "webassembly_compile", 1, secret);
    capture.artifact(
        "24",
        "wasm_error",
        "webassembly_compile",
        1,
        format!("CompileError: expected 4 bytes, found {SECRET}").as_bytes(),
    );
    capture.artifact(
        BYTECODE,
        "bytecode_buffer",
        "runtime_typed_array",
        1,
        secret,
    );
    capture.artifact("31", "source_map", "unknown", 1,
        format!(r#"{{"version": 3, "sources": ["a.ts"], "sourcesContent": ["{SECRET}"], "mappings": ""}}"#).as_bytes());
    capture.artifact(
        "32",
        "canvas_data_url",
        "canvas_to_data_url",
        1,
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(secret)
        )
        .as_bytes(),
    );

    recording(&root.join("recording"), &module(1));
    sidecars(root);
    let lines = |records: &[Value]| {
        records
            .iter()
            .map(|record| format!("{record}\n"))
            .collect::<String>()
    };
    std::fs::write(artifacts.join("manifest.jsonl"), lines(&capture.manifest)).unwrap();
    std::fs::write(root.join("events.jsonl"), lines(&capture.events)).unwrap();
}
