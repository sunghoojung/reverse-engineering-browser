//! Answer bodies and their tags: JSON with an ETag or a digest tag, 304 Not
//! Modified, and byte bodies sent whole or in pieces.

use crate::error::Result;
use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::Value;
use sha2::Digest;

/// A JSON answer carrying `etag`, or 304 Not Modified when the request
/// already holds it. A route that tags its answer computes the document and
/// its tag together, then answers through here.
pub(super) fn etag_json(
    value: Value,
    headers: &HeaderMap,
    etag: Option<String>,
) -> Result<Response> {
    if matches_etag(headers, etag.as_deref()) {
        return Ok(not_modified(etag.as_deref().unwrap()));
    }
    let mut response = axum::Json(value).into_response();
    if let Some(etag) = etag {
        response
            .headers_mut()
            .insert("etag", HeaderValue::from_str(&etag).unwrap());
    }
    Ok(response)
}
/// `tagged_json` with the backend's clock added as `read_at_ms`, so a reader
/// can tell how old the times in the answer are. The tag does not cover it:
/// an unchanged answer is still unchanged.
pub(super) fn tagged_json_read_at(mut value: Value, headers: &HeaderMap) -> Response {
    let etag = format!(
        "\"{}\"",
        hex::encode(sha2::Sha256::digest(
            serde_json::to_vec(&value).expect("a JSON value serializes")
        ))
    );
    if matches_etag(headers, Some(&etag)) {
        return not_modified(&etag);
    }
    value["read_at_ms"] = serde_json::json!(crate::validation::now_ms());
    let mut response = axum::Json(value).into_response();
    response
        .headers_mut()
        .insert("etag", HeaderValue::from_str(&etag).unwrap());
    response
}
/// A JSON answer tagged by the digest of its own bytes and of `sources`,
/// whatever else the answer depends on. Two reads share a tag exactly when
/// they would send the same bytes, so a store rewritten in place cannot be
/// called unchanged, and the cost is the answer's size rather than the store's.
pub(super) fn tagged_json(value: &Value, headers: &HeaderMap, sources: &str) -> Response {
    let body = serde_json::to_vec(value).expect("a JSON value serializes");
    let mut digest = sha2::Sha256::new();
    digest.update(&body);
    digest.update(sources.as_bytes());
    let etag = format!("\"{}\"", hex::encode(digest.finalize()));
    if matches_etag(headers, Some(&etag)) {
        return not_modified(&etag);
    }
    let mut response = (
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        body,
    )
        .into_response();
    response
        .headers_mut()
        .insert("etag", HeaderValue::from_str(&etag).unwrap());
    response
}
pub(super) fn matches_etag(headers: &HeaderMap, etag: Option<&str>) -> bool {
    etag.is_some_and(|tag| headers.get("if-none-match").and_then(|v| v.to_str().ok()) == Some(tag))
}
pub(super) fn not_modified(etag: &str) -> Response {
    let mut response = StatusCode::NOT_MODIFIED.into_response();
    response
        .headers_mut()
        .insert("etag", HeaderValue::from_str(etag).unwrap());
    response
}
pub(super) fn bytes_response(bytes: impl Into<Body>, mime: &'static str) -> Response {
    let mut response = Response::new(bytes.into());
    response
        .headers_mut()
        .insert("content-type", HeaderValue::from_static(mime));
    response
}
/// A body of pieces already in memory, sent one after another without
/// joining them.
struct Pieces(std::vec::IntoIter<axum::body::Bytes>);
impl futures_core::Stream for Pieces {
    type Item = std::result::Result<axum::body::Bytes, std::convert::Infallible>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        std::task::Poll::Ready(self.0.next().map(Ok))
    }
}
pub(super) fn pieces_response(pieces: Vec<axum::body::Bytes>, mime: &'static str) -> Response {
    let length: usize = pieces.iter().map(|piece| piece.len()).sum();
    let mut response = bytes_response(Body::from_stream(Pieces(pieces.into_iter())), mime);
    response
        .headers_mut()
        .insert("content-length", HeaderValue::from(length));
    response
}
