//! The server's side of a layout: the contained worker it starts for a
//! request's graphs, the replies it reads and checks, and why a worker
//! stopped.
use super::{
    Graph, INVALID, MEMORY_EXIT, MEMORY_LIMIT, Outcome, REPLY, WORKER_FLAG, WORKER_TEST_VALUE,
    WORKERS,
};
use std::process::Stdio;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdout},
};

/// One graph as the worker reads it, with the counts its result must match.
pub(super) struct Job {
    nodes: usize,
    edges: usize,
    json: Vec<u8>,
}

/// The pending graphs encoded for the worker, off the async runtime: a request
/// can hold tens of MiB of numbers.
pub(super) async fn encode(graphs: Vec<Graph>, pending: Vec<usize>) -> Option<Vec<Job>> {
    tokio::task::spawn_blocking(move || {
        pending
            .iter()
            .map(|&index| {
                let graph = &graphs[index];
                Some(Job {
                    nodes: graph.nodes.len(),
                    edges: graph.edges.len(),
                    json: serde_json::to_vec(graph).ok()?,
                })
            })
            .collect()
    })
    .await
    .ok()
    .flatten()
}

/// Why one worker stopped before every graph it was given had a result.
enum Stop {
    Complete,
    /// The graph in progress crashed the worker or produced an invalid result.
    Graph(String),
    /// The worker failed before or apart from any one graph.
    Abandon(String),
}

/// Lays out `jobs` in order, one worker at a time. Triskel can crash on some
/// graphs (see `vendor/README.md`), so a graph that crashes the worker or
/// exhausts its memory gets `failed`, and a new worker continues with the
/// graphs after it.
pub(super) async fn in_worker(jobs: &[Job]) -> Vec<Outcome> {
    let mut outcomes = Vec::with_capacity(jobs.len());
    let _slot = WORKERS.acquire().await;
    while outcomes.len() < jobs.len() {
        let rest = &jobs[outcomes.len()..];
        let missing = match exchange(rest, &mut outcomes).await {
            Stop::Complete => continue,
            Stop::Graph(reason) => {
                outcomes.push(Outcome::Failed { reason });
                continue;
            }
            Stop::Abandon(reason) => Outcome::Failed { reason },
        };
        outcomes.resize(jobs.len(), missing);
    }
    outcomes
}

/// A contained worker in its own process group, which is killed with it.
fn start_worker() -> Option<(Child, Option<crate::worker::ProcessGroup>)> {
    let mut command =
        crate::vm::dispatch_shape::javascript::worker_command_for(WORKER_FLAG, WORKER_TEST_VALUE)
            .ok()?;
    #[cfg(test)]
    if let Some(fault) = super::tests::FAULT.get() {
        command.env(super::tests::FAULT_VARIABLE, fault);
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let child = command.spawn().ok()?;
    #[cfg(test)]
    super::tests::WORKER.set(child.id());
    let group = child.id().map(crate::worker::ProcessGroup);
    Some((child, group))
}

/// One worker for `jobs`; each result that arrives is pushed to `outcomes`.
async fn exchange(jobs: &[Job], outcomes: &mut Vec<Outcome>) -> Stop {
    let not_started = || Stop::Abandon("The layout worker could not start".to_owned());
    // The group guard kills the worker's whole process group on every return path.
    let Some((mut child, _group)) = start_worker() else {
        return not_started();
    };
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return not_started();
    };
    // The worker reads its whole request, one JSON array of the graphs,
    // before it replies. One that exits early breaks the pipe, and its exit
    // status says why.
    // A write error is the worker exiting early; its replies and exit
    // status below say why.
    let _ = async move {
        for (index, job) in jobs.iter().enumerate() {
            stdin
                .write_all(if index == 0 { b"[" } else { b"," })
                .await?;
            stdin.write_all(&job.json).await?;
        }
        stdin.write_all(b"]").await
    }
    .await;
    let mut reader = BufReader::new(stdout);
    for job in jobs {
        let line = match next_reply(&mut reader).await {
            Ok(Some(line)) => line,
            Ok(None) => return stopped(child.wait().await),
            Err(reason) => return Stop::Graph(reason.to_owned()),
        };
        match parse_reply(line, job).await {
            Ok(outcome) => outcomes.push(outcome),
            Err(reason) => return Stop::Graph(reason.to_owned()),
        }
    }
    Stop::Complete
}

/// The next reply line, prefix and newline included, or `None` at the end of
/// the worker's output.
async fn next_reply(
    reader: &mut BufReader<ChildStdout>,
) -> std::result::Result<Option<Vec<u8>>, &'static str> {
    let mut line = Vec::new();
    loop {
        line.clear();
        reader
            .read_until(b'\n', &mut line)
            .await
            .map_err(|_| INVALID)?;
        if line.last() != Some(&b'\n') {
            // End of output, possibly mid-line: the exit status says why.
            return Ok(None);
        }
        if line.starts_with(REPLY) {
            return Ok(Some(line));
        }
        // libtest prints this banner before a re-executed test worker runs.
        let text = &line[..line.len() - 1];
        if !(cfg!(test) && (text.is_empty() || text == b"running 1 test")) {
            return Err(INVALID);
        }
    }
}

/// Parses and checks one reply line off the async runtime: a reply runs to
/// tens of MiB of coordinates.
async fn parse_reply(line: Vec<u8>, job: &Job) -> std::result::Result<Outcome, &'static str> {
    let (nodes, edges) = (job.nodes, job.edges);
    tokio::task::spawn_blocking(move || {
        let json = &line[REPLY.len()..line.len() - 1];
        let outcome = serde_json::from_slice(json).map_err(|_| INVALID)?;
        checked(outcome, nodes, edges)
    })
    .await
    .map_err(|_| INVALID)?
}

/// The server trusts the worker's code but not what Triskel computed.
fn checked(
    outcome: Outcome,
    node_count: usize,
    edge_count: usize,
) -> std::result::Result<Outcome, &'static str> {
    match &outcome {
        Outcome::LaidOut {
            nodes,
            edges,
            width,
            height,
            ..
        } => {
            let valid = nodes.len() == node_count
                && edges.len() == edge_count
                && edges.iter().all(|edge| edge.len() % 2 == 0)
                && nodes
                    .iter()
                    .flatten()
                    .chain(edges.iter().flatten())
                    .chain([width, height])
                    .all(|value| value.0.is_finite() && value.0 >= 0.0);
            if valid { Ok(outcome) } else { Err(INVALID) }
        }
        Outcome::Failed { .. } => Ok(outcome),
    }
}

/// A signal or the memory limit belongs to the graph in progress; any other
/// exit is the worker's own failure.
fn stopped(status: std::io::Result<std::process::ExitStatus>) -> Stop {
    let Ok(status) = status else {
        return Stop::Abandon("The layout worker could not be observed".to_owned());
    };
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return Stop::Graph(format!(
            "The layout worker stopped on signal {signal} while laying out this graph"
        ));
    }
    match status.code() {
        Some(MEMORY_EXIT) => Stop::Graph(format!(
            "The layout worker exceeded its {} GiB memory limit on this graph",
            MEMORY_LIMIT >> 30
        )),
        Some(0) => Stop::Abandon("The layout worker ended without a result".to_owned()),
        Some(code) => Stop::Abandon(format!("The layout worker exited with status {code}")),
        None => Stop::Abandon("The layout worker stopped".to_owned()),
    }
}
