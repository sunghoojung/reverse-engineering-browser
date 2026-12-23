//! Answers too large to hold in memory, sent as fast as their client reads.
//! A client can stop reading at any byte and stay connected, so nothing that
//! other calls wait for may be held until it reads on: `Spool` finishes the
//! work before the first byte is sent, and `placed` gives up its place.

use super::api_calls::{ApiCalls, Streaming};
use crate::{
    error::{Error, Result, check_cancelled},
    request_har::{Chunks, Sink},
    wasm_graph,
};
use axum::{
    body::Body,
    http::{HeaderValue, header::CONTENT_LENGTH},
    response::Response,
};
use std::{
    io::{Seek, Write},
    pin::Pin,
    sync::{Arc, atomic::AtomicBool},
    task::{Context, Poll, ready},
    time::Duration,
};
use tempfile::{SpooledData, SpooledTempFile, spooled_tempfile};
use tokio::{
    io::{AsyncRead, ReadBuf},
    sync::{OwnedSemaphorePermit, Semaphore, mpsc},
};

/// Up to this size a spooled answer stays in memory.
const IN_MEMORY: usize = 4 << 20;
const PIECE: usize = 64 << 10;
/// How long a client may take nothing before its answer gives its place up.
const UNREAD: Duration = Duration::from_secs(2);

/// One answer, JSON unless it says otherwise, written whole before it is sent: in memory while it is
/// small, then in a private temporary file without a name, which is gone with
/// the answer. The work that writes it never waits for the client.
pub(super) struct Spool<'a> {
    file: SpooledTempFile,
    cancelled: &'a AtomicBool,
    mime: &'static str,
    failed: Option<std::io::Error>,
}
impl<'a> Spool<'a> {
    pub(super) fn new(cancelled: &'a AtomicBool) -> Self {
        Self {
            file: spooled_tempfile(IN_MEMORY),
            cancelled,
            mime: "application/json",
            failed: None,
        }
    }
    /// An answer of raw bytes instead of JSON.
    pub(super) fn bytes(cancelled: &'a AtomicBool) -> Self {
        Self {
            mime: "application/octet-stream",
            ..Self::new(cancelled)
        }
    }
    pub(super) fn write(&mut self, bytes: &[u8]) {
        if self.failed.is_none()
            && let Err(error) = self.file.write_all(bytes)
        {
            self.failed = Some(error);
        }
    }
    /// The answer, once everything is written. `what` names it in an error.
    pub(super) fn finish(mut self, what: &str) -> Result<Response> {
        check_cancelled(self.cancelled, what)?;
        let unkept = |error: std::io::Error| {
            Error::storage(format!(
                "The {what} could not be written to the temporary folder: {error}. Free disk space, then ask again."
            ))
        };
        if let Some(error) = self.failed.take() {
            return Err(unkept(error));
        }
        let (body, length) = match self.file.into_inner() {
            SpooledData::InMemory(text) => {
                let text = text.into_inner();
                let length = text.len() as u64;
                (Body::from(text), length)
            }
            SpooledData::OnDisk(mut file) => {
                let length = file.stream_position().map_err(unkept)?;
                file.rewind().map_err(unkept)?;
                let file = FileBody {
                    file: tokio::fs::File::from_std(file),
                    piece: vec![0; PIECE],
                };
                (Body::from_stream(file), length)
            }
        };
        let mut response = super::response::bytes_response(body, self.mime);
        response
            .headers_mut()
            .insert(CONTENT_LENGTH, HeaderValue::from(length));
        Ok(response)
    }
}
impl wasm_graph::Out for Spool<'_> {
    fn put(&mut self, text: &str) -> bool {
        if self.cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return false;
        }
        self.write(text.as_bytes());
        self.failed.is_none()
    }
}

/// A file read on a blocking thread one piece at a time, each when the client
/// has room for it, so an answer nobody reads holds only its file.
struct FileBody {
    file: tokio::fs::File,
    piece: Vec<u8>,
}
impl futures_core::Stream for FileBody {
    type Item = std::io::Result<Vec<u8>>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let Self { file, piece } = &mut *self;
        let mut buffer = ReadBuf::new(piece);
        if let Err(error) = ready!(Pin::new(file).poll_read(cx, &mut buffer)) {
            return Poll::Ready(Some(Err(error)));
        }
        let read = buffer.filled();
        Poll::Ready((!read.is_empty()).then(|| Ok(read.to_vec())))
    }
}

/// The body of an answer that `write` makes while its client reads it, which
/// may run while it has one of `places`. When the client takes nothing for
/// `UNREAD` the place is given up, and taken again before `write` goes on, so
/// clients that stop reading cannot keep later calls out. `path` is listed in
/// `/api/health` for as long as the answer has a place. The status is long sent
/// when `write` panics, so the transfer is then broken off: a client must not
/// take the part it has for the whole answer.
pub(super) fn placed(
    places: Arc<Semaphore>,
    first: OwnedSemaphorePermit,
    calls: &Arc<ApiCalls>,
    path: &'static str,
    write: impl FnOnce(&mut Sink) + Send + 'static,
) -> Body {
    let started = std::time::Instant::now();
    let calls = calls.clone();
    let place = move |permit| (permit, Streaming::new(&calls, "GET", path, started));
    let (sender, mut written) = mpsc::channel(4);
    let (client, body) = mpsc::channel(1);
    let writer = tokio::task::spawn_blocking(move || write(&mut Sink::new(sender)));
    tokio::spawn(async move {
        let mut held = Some(place(first));
        while let Some(piece) = written.recv().await {
            let unread = match client.send_timeout(piece, UNREAD).await {
                Ok(()) => continue,
                Err(mpsc::error::SendTimeoutError::Closed(_)) => break,
                Err(mpsc::error::SendTimeoutError::Timeout(piece)) => piece,
            };
            // The writer is at most the pieces of its channel ahead, and
            // waits there.
            held = None;
            if client.send(unread).await.is_err() {
                break;
            }
            held = tokio::select! {
                permit = places.clone().acquire_owned() => permit.ok().map(&place),
                () = client.closed() => break,
            };
        }
        // A client that has gone stops the writer at its next piece. Its place
        // is free once it has stopped.
        drop(written);
        let ended = writer.await;
        drop(held);
        if ended.is_err_and(|error| error.is_panic()) {
            eprintln!("GET {path} was broken off: the backend failed while it wrote the answer");
            let _ = client
                .send(Err(std::io::Error::other("the writer failed")))
                .await;
        }
    });
    Body::from_stream(Chunks(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::time::Instant;

    async fn until(what: &str, done: impl Fn() -> bool) {
        let waiting = Instant::now();
        while !done() {
            assert!(waiting.elapsed() < Duration::from_secs(120), "{what}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// An export holds its place while it works or its client reads, which
    /// health shows, gives it up while the client takes nothing, and does not
    /// go on until it has one again.
    #[tokio::test]
    async fn an_unread_answer_gives_its_place_up_and_waits_for_it_to_go_on() {
        const PIECES: usize = 12;
        let places = Arc::new(Semaphore::new(1));
        let calls = Arc::new(ApiCalls::default());
        let health = || calls.document(4, places.available_permits());
        let (start, started) = std::sync::mpsc::channel::<()>();
        let body = placed(
            places.clone(),
            places.clone().try_acquire_owned().unwrap(),
            &calls,
            "/api/requests/har",
            move |sink| {
                started.recv().unwrap();
                for piece in 0..PIECES {
                    assert!(sink.write(&[piece as u8; 64 << 10]));
                    assert!(sink.flush());
                }
            },
        );
        until("the export is shown", || health()["streaming"] == 1).await;
        let shown = health();
        assert_eq!(shown["free_export_places"], 0);
        assert_eq!(shown["oldest_streaming"]["method"], "GET");
        assert_eq!(shown["oldest_streaming"]["path"], "/api/requests/har");
        assert!(shown["oldest_streaming"]["open_ms"].is_u64());
        // Working on its first piece it keeps its place, however long that is.
        tokio::time::sleep(UNREAD + Duration::from_millis(500)).await;
        assert_eq!(health()["streaming"], 1);
        start.send(()).unwrap();
        until("the unread export gave its place up", || {
            places.available_permits() == 1
        })
        .await;
        assert_eq!(health()["streaming"], 0);
        assert_eq!(health()["oldest_streaming"], Value::Null);
        // Another export has the place now, so this one stops after what was
        // already on its way.
        let other = places.clone().try_acquire_owned().unwrap();
        let read = tokio::spawn(axum::body::to_bytes(body, usize::MAX));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!read.is_finished());
        assert_eq!(health()["streaming"], 0);
        drop(other);
        let whole = read.await.unwrap().unwrap();
        assert_eq!(whole.len(), PIECES << 16);
        assert!(whole.is_sorted());
        until("the place is free at the end", || {
            places.available_permits() == 1
        })
        .await;
    }

    /// A client over HTTP sees that an answer whose writer failed is not whole.
    #[tokio::test]
    async fn an_answer_whose_writer_panics_is_broken_off() {
        let places = Arc::new(Semaphore::new(1));
        let calls = Arc::new(ApiCalls::default());
        let answer = move |fails: bool| {
            let (places, calls) = (places.clone(), calls.clone());
            async move {
                let place = places.clone().acquire_owned().await.unwrap();
                placed(places, place, &calls, "/api/requests/har", move |sink| {
                    assert!(sink.write(b"{\"log\":") && sink.flush());
                    assert!(!fails, "a writer that fails, as this test asks for");
                    assert!(sink.write(b"{}}") && sink.flush());
                })
            }
        };
        let (whole, failing) = (answer.clone(), answer);
        let router = axum::Router::new()
            .route("/whole", axum::routing::get(move || whole(false)))
            .route("/failing", axum::routing::get(move || failing(true)));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await });
        for _ in 0..2 {
            let broken = reqwest::get(format!("{url}/failing")).await.unwrap();
            assert_eq!(broken.status(), 200);
            assert!(broken.bytes().await.is_err(), "a part read as the whole");
            // Its place is free again.
            let whole = reqwest::get(format!("{url}/whole")).await.unwrap();
            assert_eq!(whole.bytes().await.unwrap(), "{\"log\":{}}");
        }
    }

    #[tokio::test]
    async fn a_spooled_answer_is_whole_in_memory_and_in_a_file() {
        use wasm_graph::Out;
        let going = AtomicBool::new(false);
        for pieces in [1, 3 * IN_MEMORY / PIECE] {
            let mut spool = Spool::new(&going);
            for piece in 0..pieces {
                assert!(
                    spool.put(
                        &char::from(b'a' + (piece % 26) as u8)
                            .to_string()
                            .repeat(PIECE)
                    )
                );
            }
            let response = spool.finish("answer").unwrap();
            let length = response.headers()[CONTENT_LENGTH]
                .to_str()
                .unwrap()
                .to_owned();
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            assert_eq!(length, (pieces * PIECE).to_string());
            assert_eq!(bytes.len(), pieces * PIECE);
            assert!(
                bytes.chunks(PIECE).enumerate().all(|(piece, text)| text
                    .iter()
                    .all(|byte| *byte == b'a' + (piece % 26) as u8))
            );
        }
        // Whoever asked has gone: the writer stops and nothing is answered.
        let gone = AtomicBool::new(true);
        let mut spool = Spool::new(&gone);
        assert!(!spool.put("text"));
        assert_eq!(spool.finish("answer").unwrap_err().status, 499);
    }
}
