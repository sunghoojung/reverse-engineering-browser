//! `POST /api/graph-layout`: node sizes and edges in, top-left node corners
//! and edge waypoints out, computed by the vendored Triskel engine (SESE
//! regions and Sugiyama layering; see `vendor/README.md`).
//!
//! Triskel is third-party C++ fed graphs shaped by captured pages, and this
//! revision can crash on some of them, so it never runs in the server. A
//! request's graphs go to a contained `--graph-layout-worker` process, at
//! most two run at once, and a graph that crashes or exhausts memory costs
//! only itself: a new worker continues with the graphs after it. A graph has
//! no time budget and a request no size limit or deadline: a request that
//! goes away, as when the reader stops Triskel, drops its future, which kills
//! its worker.
mod drawing;
mod exchange;
#[cfg(test)]
mod tests;
mod triskel;
mod worker;

use crate::error::{Error, Result};
use drawing::lay_out;
use exchange::{encode, in_worker};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    sync::atomic::AtomicU64,
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;
use worker::{no_core_dump, watch_memory};

pub(crate) const WORKER_FLAG: &str = "--graph-layout-worker";
pub(crate) const WORKER_TEST_VALUE: &str = "graph-layout";
const ENGINE_REVISION: &str = "196ba112eba992c1460af3097c038defcf7a7e45";
const SCHEMA: &str = "graph-layout-v1";
const MAX_NODE_SIZE: f64 = 100_000.0;
/// Resident memory at which the worker exits. Triskel allocates with C++
/// `new`, which the Rust allocator ceiling of the JavaScript workers does not
/// see, so a watchdog thread samples the process peak instead.
const MEMORY_LIMIT: u64 = 2 << 30;
const MEMORY_EXIT: i32 = 75;
const REPLY: &[u8] = b"REBGL1 ";
const INVALID: &str = "The layout worker returned an invalid result";
const SHAPE: &str = "The graph layout body must be {\"graphs\": [{\"nodes\": [[width, height], ...], \"edges\": [[from, to], ...]}]} with integer node indexes";
/// Two layouts at once keep a burst of graph views from taking every core; a
/// third request waits for a slot instead of failing.
static WORKERS: Semaphore = Semaphore::const_new(2);
static MEMORY: AtomicU64 = AtomicU64::new(MEMORY_LIMIT);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    graphs: Vec<Graph>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Graph {
    nodes: Vec<[f64; 2]>,
    edges: Vec<[u64; 2]>,
}

/// A coordinate rounded to 2 decimals; whole values are written as integers
/// to keep the payload small.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(transparent)]
struct Coord(f64);

impl Coord {
    fn rounded(value: f64) -> Self {
        let rounded = (value * 100.0).round() / 100.0;
        // Never write -0.
        Self(if rounded == 0.0 { 0.0 } else { rounded })
    }
}

impl Serialize for Coord {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        if self.0.fract() == 0.0 && self.0.abs() < 1e15 {
            serializer.serialize_i64(self.0 as i64)
        } else {
            serializer.serialize_f64(self.0)
        }
    }
}

/// One graph's result, in request order. The worker writes it, or the
/// server does for an empty graph and for one that stopped the worker.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Outcome {
    LaidOut {
        nodes: Vec<[Coord; 2]>,
        edges: Vec<Vec<Coord>>,
        width: Coord,
        height: Coord,
        elapsed_ms: u64,
    },
    Failed {
        reason: String,
    },
}

#[derive(Serialize)]
struct Response<'a> {
    schema: &'static str,
    engine: Engine,
    graphs: &'a [Outcome],
    elapsed_ms: u64,
}

#[derive(Serialize)]
struct Engine {
    name: &'static str,
    revision: &'static str,
}

/// `POST /api/graph-layout`. `bytes` has already passed the shared body
/// admission (one Content-Length within `x-max-body-bytes`, body deadline).
pub(crate) async fn route(bytes: Vec<u8>) -> Result<Vec<u8>> {
    let started = Instant::now();
    let graphs = tokio::task::spawn_blocking(move || parse(&bytes))
        .await
        .map_err(|_| Error::new(500, "Graph layout validation failed"))??;
    let graphs = lay_out_all(graphs).await;
    let elapsed_ms = millis(started.elapsed());
    tokio::task::spawn_blocking(move || {
        serde_json::to_vec(&Response {
            schema: SCHEMA,
            engine: Engine {
                name: "triskel",
                revision: ENGINE_REVISION,
            },
            graphs: &graphs,
            elapsed_ms,
        })
    })
    .await
    .map_err(|_| Error::new(500, "Graph layout serialization failed"))?
    .map_err(|_| Error::new(500, "Graph layout serialization failed"))
}

fn parse(bytes: &[u8]) -> Result<Vec<Graph>> {
    let request: Request = serde_json::from_slice(bytes).map_err(|error| {
        Error::bad(if error.is_data() {
            SHAPE
        } else {
            "The graph layout body is malformed JSON"
        })
    })?;
    let size = |value: f64| value.is_finite() && value > 0.0 && value <= MAX_NODE_SIZE;
    for (index, graph) in request.graphs.iter().enumerate() {
        if let Some(node) = graph.nodes.iter().position(|&[w, h]| !size(w) || !size(h)) {
            return Err(Error::bad(format!(
                "Graph {index} node {node} needs a width and height above 0 and at most {MAX_NODE_SIZE}"
            )));
        }
        let count = graph.nodes.len() as u64;
        if let Some(edge) = graph
            .edges
            .iter()
            .position(|&[from, to]| from >= count || to >= count)
        {
            return Err(Error::bad(format!(
                "Graph {index} edge {edge} names a node outside the graph"
            )));
        }
    }
    Ok(request.graphs)
}

async fn lay_out_all(graphs: Vec<Graph>) -> Vec<Outcome> {
    let mut outcomes = graphs
        .iter()
        .map(|graph| graph.nodes.is_empty().then(empty))
        .collect::<Vec<_>>();
    let pending = (0..graphs.len())
        .filter(|&index| outcomes[index].is_none())
        .collect::<Vec<_>>();
    if !pending.is_empty() {
        let replies = match encode(graphs, pending.clone()).await {
            Some(jobs) => in_worker(&jobs).await,
            None => vec![
                Outcome::Failed {
                    reason: "The layout request could not be encoded".to_owned(),
                };
                pending.len()
            ],
        };
        for (index, reply) in pending.into_iter().zip(replies) {
            outcomes[index] = Some(reply);
        }
    }
    outcomes
        .into_iter()
        .map(|outcome| outcome.expect("every graph has an outcome"))
        .collect()
}

fn empty() -> Outcome {
    Outcome::LaidOut {
        nodes: Vec::new(),
        edges: Vec::new(),
        width: Coord(0.0),
        height: Coord(0.0),
        elapsed_ms: 0,
    }
}

fn millis(duration: Duration) -> u64 {
    duration.as_millis().min(u128::from(u64::MAX)) as u64
}

/// Entry for the contained worker process: one request on stdin, then one
/// reply line per graph, flushed as each layout finishes.
pub(crate) fn worker_main() -> i32 {
    use std::os::fd::FromRawFd;
    if crate::js_worker_alloc::contain().is_err() {
        return 70;
    }
    if no_core_dump().is_err() {
        return 71;
    }
    // Triskel's debug paths print to stdout. Keep the reply on a private
    // descriptor and send stray output to stderr, which the server discards.
    // SAFETY: dup and dup2 only duplicate descriptors this process owns.
    let reply = unsafe { libc::dup(libc::STDOUT_FILENO) };
    if reply < 0 || unsafe { libc::dup2(libc::STDERR_FILENO, libc::STDOUT_FILENO) } < 0 {
        return 71;
    }
    // SAFETY: reply is a fresh descriptor that nothing else owns.
    let mut reply = std::io::BufWriter::new(unsafe { std::fs::File::from_raw_fd(reply) });
    if watch_memory().is_err() {
        return 71;
    }
    let mut input = Vec::new();
    if std::io::stdin().lock().read_to_end(&mut input).is_err() {
        return 72;
    }
    let Ok(graphs) = serde_json::from_slice::<Vec<Graph>>(&input) else {
        return 72;
    };
    drop(input);
    for graph in &graphs {
        #[cfg(test)]
        tests::fault();
        let Ok(json) = serde_json::to_vec(&lay_out(graph)) else {
            return 73;
        };
        let written = reply
            .write_all(REPLY)
            .and_then(|()| reply.write_all(&json))
            .and_then(|()| reply.write_all(b"\n"))
            .and_then(|()| reply.flush());
        if written.is_err() {
            return 74;
        }
    }
    0
}
