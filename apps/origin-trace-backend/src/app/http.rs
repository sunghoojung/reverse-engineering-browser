//! The HTTP entry point: the loopback trust and instance checks, request
//! body admission and parsing, and dispatch by method to `App::get`,
//! `App::post` and the routes that parse their body as it arrives.

use super::{App, PackageOperation, api_calls};
use crate::{
    error::{Code, Error, Phase, Reason, Result},
    float32, index_db, validation,
};
use axum::{
    body::{Body, Bytes, HttpBody, to_bytes},
    extract::State,
    http::{HeaderMap, HeaderValue, Method, Request},
    response::{IntoResponse, Response},
};
use serde_json::Value;
use std::{sync::Arc, time::Duration};

impl App {
    fn trusted(&self, headers: &HeaderMap) -> bool {
        if headers.get_all("host").iter().count() != 1
            || headers.get_all("origin").iter().count() > 1
            || headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) == Some("cross-site")
        {
            return false;
        }
        let valid = |raw: &str, host: bool| {
            let candidate = if host {
                format!("http://{raw}")
            } else {
                raw.into()
            };
            url::Url::parse(&candidate).is_ok_and(|u| {
                u.scheme() == "http"
                    && ["localhost", "127.0.0.1", "::1", "[::1]"]
                        .contains(&u.host_str().unwrap_or(""))
                    && u.port_or_known_default() == Some(self.port)
                    && u.username().is_empty()
                    && u.password().is_none()
                    && u.path() == "/"
                    && u.query().is_none()
                    && u.fragment().is_none()
            })
        };
        headers
            .get("host")
            .and_then(|h| h.to_str().ok())
            .is_some_and(|h| valid(h, true))
            && headers
                .get("origin")
                .is_none_or(|h| h.to_str().is_ok_and(|h| valid(h, false)))
    }
}

/// The deadline only stops a stalled client from holding admission. It
/// grows by a second per declared 16 MiB, so a large body on a busy machine
/// is never refused for its size.
fn body_deadline(length: usize) -> Duration {
    Duration::from_secs(5 + (length >> 24) as u64)
}
fn body_timeout() -> Error {
    Error::new(408, "The request body deadline was exceeded")
        .with_reason(Reason::at(Code::Timeout, Phase::RequestBody))
}
fn json_content_type(headers: &axum::http::HeaderMap) -> Result<()> {
    let content_type = headers
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let mut fields = content_type.split(';').map(str::trim);
    let media = fields.next().unwrap_or("");
    let charset = fields.next();
    if headers.get_all("content-type").iter().count() != 1
        || !media.eq_ignore_ascii_case("application/json")
        || fields.next().is_some()
        || charset.is_some_and(|value| {
            !value.eq_ignore_ascii_case("charset=utf-8")
                && !value.eq_ignore_ascii_case("charset=\"utf-8\"")
        })
    {
        return Err(Error::new(
            415,
            "Owned VM controls require application/json with optional UTF-8 charset",
        ));
    }
    Ok(())
}
/// Parses a request body of exactly `length` bytes while it arrives, so the
/// body is never also held whole as text and its size needs no bound.
/// `parse` runs on a blocking thread and reads the body in order, with
/// backpressure on the connection. It sees the end of the body only once all
/// `length` bytes arrived in time; a body that is cut off, too long or late
/// reads as an error instead, so work after the parse never starts on part
/// of a body.
///
/// The deadline follows what arrived, not what was declared: five seconds
/// plus one per 16 MiB received, not counting time spent waiting for the
/// parser. A client that keeps sending is never refused for its size, and
/// one that stalls releases its admission within seconds, whatever length
/// it declared.
async fn streamed<T: Send + 'static>(
    mut body: Body,
    length: usize,
    parse: impl FnOnce(std::io::BufReader<BodyReader>) -> Result<T> + Send + 'static,
) -> Result<T> {
    let (sender, chunks) = tokio::sync::mpsc::channel(16);
    let parser = tokio::task::spawn_blocking(move || {
        parse(std::io::BufReader::with_capacity(
            64 * 1024,
            BodyReader {
                chunks,
                current: Bytes::new(),
                position: 0,
                ended: false,
            },
        ))
    });
    let pump = async move {
        let started = tokio::time::Instant::now();
        let mut waited = Duration::ZERO;
        let mut received = 0usize;
        while let Some(frame) = tokio::time::timeout_at(
            started + body_deadline(received) + waited,
            std::future::poll_fn(|context| std::pin::Pin::new(&mut body).poll_frame(context)),
        )
        .await
        .map_err(|_| body_timeout())?
        {
            let frame = frame.map_err(|_| Error::bad("The request body exceeds its size limit"))?;
            let Ok(chunk) = frame.into_data() else {
                continue;
            };
            if chunk.is_empty() {
                continue;
            }
            received = received.saturating_add(chunk.len());
            if received > length {
                return Err(Error::bad("The request body length is invalid"));
            }
            let waiting = tokio::time::Instant::now();
            if sender.send(chunk).await.is_err() {
                // The parser stopped early and its error is the answer.
                return Ok(());
            }
            waited += waiting.elapsed();
        }
        if received != length {
            return Err(Error::bad("The request body length is invalid"));
        }
        let _ = sender.send(Bytes::new()).await;
        Ok(())
    };
    let pumped = pump.await;
    let parsed = parser
        .await
        .map_err(|_| Error::new(500, "Request body parsing failed"))?;
    pumped.and(parsed)
}
/// The blocking side of [`streamed`]: body chunks in arrival order, ending
/// at the empty chunk sent once the whole body arrived. A channel closed
/// without it is a body that never completed.
struct BodyReader {
    chunks: tokio::sync::mpsc::Receiver<Bytes>,
    current: Bytes,
    position: usize,
    ended: bool,
}
impl std::io::Read for BodyReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        while self.position == self.current.len() {
            if self.ended {
                return Ok(0);
            }
            match self.chunks.blocking_recv() {
                Some(chunk) if chunk.is_empty() => self.ended = true,
                Some(chunk) => {
                    self.current = chunk;
                    self.position = 0;
                }
                None => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            }
        }
        let count = buffer.len().min(self.current.len() - self.position);
        buffer[..count].copy_from_slice(&self.current[self.position..self.position + count]);
        self.position += count;
        Ok(count)
    }
}
pub(super) async fn handle(State(app): State<Arc<App>>, request: Request<Body>) -> Response {
    let (parts, body) = request.into_parts();
    let path = parts.uri.path();
    // Health reports the calls that are not answered yet, but not itself.
    let mut call = None;
    let waits = api_calls::waits(parts.method.as_str(), path, parts.uri.query().unwrap_or(""));
    let work = async {
        if (path.starts_with("/api/") || parts.method == Method::POST)
            && !app.trusted(&parts.headers)
        {
            return Err(Error::new(403, "Local request origin rejected"));
        }
        if path.starts_with("/api/") && path != "/api/health" {
            call = Some(app.api_calls.open(
                parts.method.as_str(),
                path,
                parts.uri.query().unwrap_or(""),
            ));
        }
        if path == "/api/debugger" || path.starts_with("/api/debugger/") {
            return Err(Error::new(
                410,
                "CDP functionality was removed; this operation has no native replacement.",
            )
            .with_code(Code::DebuggerUnavailable));
        }
        // A preflight can race a backend restart at the same port. Bind each
        // cooperating client's request to this process before any dispatch.
        // This is a conflict precondition, not authentication or authorization.
        if parts.headers.contains_key("x-reb-expected-instance") {
            let expected = parts.headers.get_all("x-reb-expected-instance");
            if expected.iter().count() != 1
                || expected.iter().next().and_then(|value| value.to_str().ok())
                    != Some(app.instance_id.as_str())
            {
                return Err(Error::new(409, "Backend instance changed. Reconnect and reselect the intended session. No operation was dispatched.")
                    .with_code(Code::StateConflict));
            }
        }
        if parts.method == Method::GET {
            let query = parts.uri.query().unwrap_or("");
            let suspected = index_db::suspected();
            match app.get(path, query, &parts.headers).await {
                // The read found a damaged index, which its next use builds again.
                Err(error) if error.status == 500 && index_db::suspected() != suspected => {
                    app.get(path, query, &parts.headers).await
                }
                answer => answer,
            }
        } else if parts.method == Method::POST {
            let maximum = validation::SPEC["paths"][path]["post"]["x-max-body-bytes"]
                .as_u64()
                .ok_or_else(|| Error::new(404, "Application resource not found"))?
                as usize;
            if parts.headers.get_all("content-length").iter().count() != 1
                || parts.headers.contains_key("transfer-encoding")
            {
                return Err(Error::bad("A valid content length is required"));
            }
            let length = parts
                .headers
                .get("content-length")
                .and_then(|v| v.to_str().ok())
                .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|v| v.parse::<usize>().ok())
                .filter(|n| *n > 0 && *n <= maximum)
                .ok_or_else(|| Error::bad("The request body size is invalid"))?;
            // A comparison holds two packages of any size, and a pack request
            // its whole document, so at most two such bodies are read at a
            // time: a later one waits for a package permit before its body is
            // read, with no admission deadline. The permit is kept through the
            // blocking work; a body timeout or disconnect releases it without
            // starting any. Earlier revisions refused a third with HTTP 503.
            let comparison_permit = if matches!(
                path,
                "/api/evidence/packages/compare"
                    | "/api/analysis/vm/packs/apply"
                    | "/api/analysis/vm/packs/compare"
            ) {
                Some(app.package_io.clone().acquire_owned().await.map_err(|_| {
                    Error::new(503, "Package operations are unavailable")
                        .with_code(Code::DependencyUnavailable)
                })?)
            } else {
                None
            };
            // A pack request, an analyst run's evidence snapshot, a decoder's
            // input, a Wasm run, a Binary32 request and a Collection
            // replacement parse as they arrive, so the body is held once, as
            // its parsed value.
            if matches!(
                path,
                "/api/analysis/vm/packs/apply" | "/api/analysis/vm/packs/compare"
            ) {
                json_content_type(&parts.headers)?;
                let comparison = path.ends_with("/compare");
                return streamed(body, length, move |reader| {
                    let _permit = comparison_permit;
                    crate::vm_pack::request(crate::vm_pack::parse_reader(reader)?, comparison)
                })
                .await
                .map(|value| axum::Json(value).into_response());
            }
            // Typed parse with unknown and duplicate keys refused.
            if path == "/api/wasm/runs" {
                let request = streamed(body, length, crate::wasm_run::Request::parse).await?;
                return app
                    .wasm_runs
                    .run(request)
                    .await
                    .map(|value| axum::Json(value).into_response());
            }
            if path == "/api/float32/compare" {
                let request = streamed(body, length, float32::parse_reader).await?;
                return app
                    .float32_operation(request)
                    .await
                    .map(|bytes| ([("content-type", "application/json")], bytes).into_response());
            }
            if matches!(
                path,
                "/api/local-analyst/actions"
                    | "/api/decoder/actions"
                    | "/api/api-collection/actions"
            ) {
                let value = streamed(body, length, |reader| {
                    let value: Value = serde_json::from_reader(reader)
                        .map_err(|_| Error::bad("The request body is malformed JSON"))?;
                    if !value.is_object() {
                        return Err(Error::bad("The request body must be an object"));
                    }
                    Ok(value)
                })
                .await?;
                return match path {
                    "/api/api-collection/actions" => app.library_save(false, value).await,
                    "/api/local-analyst/actions" => app.analyst_action(value).await,
                    _ => app
                        .decoder
                        .action(&value)
                        .await
                        .map(|value| axum::Json(value).into_response()),
                };
            }
            let bytes = tokio::time::timeout(body_deadline(length), to_bytes(body, maximum))
                .await
                .map_err(|_| body_timeout())?
                .map_err(|_| Error::bad("The request body exceeds its size limit"))?;
            if bytes.len() != length {
                return Err(Error::bad("The request body length is invalid"));
            }
            if let Some(operation) = match path {
                "/api/evidence/packages/validate" => Some(PackageOperation::Validate),
                "/api/evidence/packages/export" => Some(PackageOperation::Export),
                "/api/evidence/packages/compare" => Some(PackageOperation::Compare),
                _ => None,
            } {
                return app
                    .package_operation(Vec::from(bytes), operation, comparison_permit)
                    .await
                    .map(|bytes| ([("content-type", "application/json")], bytes).into_response());
            }
            // Typed parse of up to 64 MiB of numbers, never a generic JSON tree.
            if path == "/api/graph-layout" {
                return crate::graph_layout::route(Vec::from(bytes))
                    .await
                    .map(|bytes| ([("content-type", "application/json")], bytes).into_response());
            }
            if matches!(
                path,
                "/api/vm-debugger/actions" | "/api/analysis/vm/experiments"
            ) {
                json_content_type(&parts.headers)?;
                if path == "/api/analysis/vm/experiments" {
                    let documents = app
                        .experiment_workspace(Duration::from_millis(
                            crate::vm::service::DEFAULT_WAIT_MS,
                        ))
                        .await?;
                    let workspace = documents.opcode_workspace.as_ref().map_err(Clone::clone)?;
                    return app
                        .vm_experiments
                        .run(&bytes, workspace)
                        .await
                        .map(|value| axum::Json(value).into_response());
                }
                return app
                    .owned_vm_debugger
                    .action_bytes(&bytes)
                    .await
                    .map(|value| axum::Json(value).into_response());
            }
            let value: Value = serde_json::from_slice(&bytes)
                .map_err(|_| Error::bad("The request body is malformed JSON"))?;
            drop(bytes);
            if !value.is_object() {
                return Err(Error::bad("The request body must be an object"));
            }
            app.post(path, &value)
                .await
                .map(|value| axum::Json(value).into_response())
        } else {
            Err(Error::new(405, "Unsupported method"))
        }
    };
    let result = tokio::select! {
        biased;
        result = work => result,
        () = app.closing.over(waits) => Err(Error::session_ended(parts.method == Method::POST)),
    };
    if let Some(call) = call {
        call.answered();
    }
    let mut response = match result {
        Ok(response) => response,
        Err(e) => e.into_response(),
    };
    response
        .headers_mut()
        .insert("cache-control", HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    response
}
