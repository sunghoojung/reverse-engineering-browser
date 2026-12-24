//! The connection loop: messages come in, calls run side by side as `flights`
//! allows, and one place writes every answer.
use super::admission::Admission;
use super::flights::{Cancelled, Flights, Rules};
use super::kept::Kept;
use super::link::{Admit, Done, Link};
use super::listing::listed_tools;
use super::results::tool_message;
use super::transport::{
    Frame, decode_request, read_frames, request_id, retired, rpc_error, rpc_result, write_message,
};
use super::{Catalog, Connection, dispatch, projection};
use crate::catalog::read_only_eligible;
use crate::endpoint::McpEndpointGuard;
use serde_json::Value;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use tokio::task::{AbortHandle, JoinSet};

/// How long the calls in flight have to answer once the connection is retired.
const LAST_ANSWERS: Duration = Duration::from_secs(5);

/// What the loop holds of a call that runs.
#[derive(Clone)]
struct Handle {
    task: AbortHandle,
    cancelled: Arc<AtomicBool>,
}

struct Server {
    catalog: Arc<Catalog>,
    admission: Admission,
    timeout: f64,
    initialized: bool,
    link: Link,
    flights: Flights<Handle>,
    tasks: JoinSet<Done>,
}

type Failure = Box<dyn std::error::Error>;

pub async fn serve(
    catalog: Arc<Catalog>,
    base: Option<String>,
    admission: Admission,
    timeout: f64,
    guard: McpEndpointGuard,
) -> Result<i32, Failure> {
    let projection = projection(&catalog.spec)?;
    // Fails here, not at the first `tools/list`, when a tool cannot be listed.
    // Compiling every listed schema as well held over 500 MB for as long as the
    // server ran. A call compiles only its own schema and refuses to send
    // anything when that fails, and the listing tests compile every schema.
    listed_tools(&catalog.spec, &catalog.ops, admission)?;
    let rules = Rules::of(&catalog.spec, projection.message_limit)?;
    let mut server = Server {
        link: Link::new(catalog.clone(), base, admission, timeout, guard),
        catalog,
        admission,
        timeout,
        initialized: false,
        flights: Flights::new(rules),
        tasks: JoinSet::new(),
    };
    let mut frames = read_frames(projection.message_limit);
    let mut open = true;
    loop {
        if server.start_calls()? {
            return server.retire().await;
        }
        // A client that closed its side still gets every answer.
        if !open && server.flights.is_idle() {
            return Ok(0);
        }
        tokio::select! {
            frame = frames.recv(), if open && server.flights.has_room() => {
                match frame.transpose()? {
                    None | Some(Frame::Eof) => open = false,
                    Some(frame) => {
                        if server.receive(frame).await? {
                            return server.retire().await;
                        }
                    }
                }
            }
            Some(landed) = server.tasks.join_next_with_id(), if !server.tasks.is_empty() => {
                if server.land(landed).await? {
                    return server.retire().await;
                }
            }
        }
    }
}

impl Server {
    /// Starts every call that may run now. True when the connection can serve
    /// no call any more.
    fn start_calls(&mut self) -> Result<bool, Failure> {
        while let Some(call) = self.flights.next() {
            let cancelled = Arc::new(AtomicBool::new(false));
            let next = self.flights.next_number();
            match self.link.admit(&call, cancelled.clone(), next) {
                Admit::Answer(answer) => write_message(&answer)?,
                Admit::Retire(answer) => {
                    write_message(&answer)?;
                    return Ok(true);
                }
                Admit::Run(task) => {
                    let task = self.tasks.spawn(task.run());
                    self.flights.started(&call, Handle { task, cancelled });
                }
            }
        }
        Ok(false)
    }

    /// Takes one message. True when the connection can serve no call any more.
    async fn receive(&mut self, frame: Frame) -> Result<bool, Failure> {
        let bytes = match frame {
            Frame::Eof | Frame::Empty => return Ok(false),
            Frame::Rejected(message) => {
                write_message(&rpc_error(Value::Null, -32700, message))?;
                return Ok(false);
            }
            Frame::Message(bytes) => bytes,
        };
        let message = match decode_request(&bytes) {
            Ok(message) => message,
            Err(message) => {
                let code = if message.starts_with("JSON-RPC") {
                    -32600
                } else {
                    -32700
                };
                write_message(&rpc_error(Value::Null, code, message))?;
                return Ok(false);
            }
        };
        if message.get("id").is_none() {
            if message["method"] == "notifications/cancelled" {
                self.cancel(&message["params"]["requestId"]);
            }
            return Ok(false);
        }
        let Ok(id) = request_id(&message) else {
            write_message(&rpc_error(Value::Null, -32600, "Invalid Request"))?;
            return Ok(false);
        };
        if message["jsonrpc"].as_str() != Some("2.0") || !message["method"].is_string() {
            write_message(&rpc_error(id, -32600, "Invalid Request"))?;
            return Ok(false);
        }
        let method = message["method"].as_str().unwrap_or("");
        if self.initialized && matches!(method, "tools/list" | "tools/call") {
            let effects = message["params"]["name"]
                .as_str()
                .and_then(|name| self.catalog.ops.get(name))
                .is_some_and(|(method, _, definition)| {
                    method != "GET" && !read_only_eligible(&self.catalog.spec, definition)
                });
            self.flights.send(id, message, effects, bytes.len());
            return Ok(false);
        }
        if method == "initialize"
            && let Err(refusal) = self.link.verify(&id, &message)
        {
            write_message(&refusal)?;
            return Ok(true);
        }
        // What is left needs no session: it is answered at once, also while
        // calls are in flight.
        let none = Connection {
            base: "",
            admission: self.admission,
            timeout: self.timeout,
            expected_instance: None,
            kept: &Kept::new(),
        };
        let (spec, ops) = (&self.catalog.spec, &self.catalog.ops);
        let answer = dispatch(spec, ops, none, &mut self.initialized, &message).await;
        write_message(&answer)?;
        Ok(false)
    }

    /// Writes the answer of a call that ended. True when the connection can
    /// serve no call any more.
    async fn land(
        &mut self,
        landed: Result<(tokio::task::Id, Done), tokio::task::JoinError>,
    ) -> Result<bool, Failure> {
        let (task, mut done) = match landed {
            Ok((task, done)) => (task, Ok(done)),
            Err(error) => (error.id(), Err(error)),
        };
        let id = self.flights.landed(|handle| handle.task.id() == task);
        let mut polled = None;
        if let Ok(done) = &mut done {
            polled = done.polled.take();
            if id.is_none() {
                // Cancelled after the start had looked for that itself. The
                // calls behind it wait here until its session is over.
                done.abandon(self.timeout).await;
            }
        }
        let (answer, retired) = match done {
            Ok(done) => self.link.settle(done, self.flights.next_number()),
            Err(error) if error.is_cancelled() => return Ok(false),
            Err(_) => {
                let failure = tool_message(
                    "reb-api failed while it handled this call, which may have been sent. Check what it did before you repeat an action.",
                    true,
                );
                (
                    rpc_result(id.as_ref().unwrap_or(&Value::Null), failure),
                    false,
                )
            }
        };
        // A cancelled call gets no answer.
        if id.is_some() {
            write_message(&answer)?;
        }
        if let Some(poll) = &polled {
            self.link.polled(poll, id.is_some());
        }
        Ok(retired)
    }

    fn cancel(&mut self, id: &Value) {
        match self.flights.cancel(id) {
            Cancelled::Settled => {}
            Cancelled::Drop(handle) => handle.task.abort(),
            Cancelled::Finish(handle) => handle.cancelled.store(true, Ordering::Release),
        }
    }

    /// Ends a connection that can serve no call any more. The calls in flight
    /// get a moment to answer, and every other one is told what became of it.
    async fn retire(mut self) -> Result<i32, Failure> {
        let deadline = tokio::time::Instant::now() + LAST_ANSWERS;
        while let Ok(Some(landed)) =
            tokio::time::timeout_at(deadline, self.tasks.join_next_with_id()).await
        {
            self.land(landed).await?;
        }
        let (sent, waiting) = self.flights.abandon();
        for (ids, text) in [(sent, RETIRED_IN_FLIGHT), (waiting, RETIRED_WAITING)] {
            for id in ids {
                write_message(&rpc_result(&id, tool_message(text, true)))?;
            }
        }
        Ok(retired())
    }
}

const RETIRED_IN_FLIGHT: &str = "This connection was retired before the answer came: its endpoint or backend instance changed. The call was sent, so check what it did before you repeat an action.";
const RETIRED_WAITING: &str = "This connection was retired before this call was sent: its endpoint or backend instance changed. Reconnect the MCP server and reselect evidence before acting. No request was sent.";

#[cfg(all(test, unix))]
mod tests {
    use super::super::tests::serve_recording;
    use super::*;
    use origin_trace_backend::session_launch::Started;
    use serde_json::json;

    /// A cancellation that comes after a start has looked for one, and before
    /// its answer is written: the session is ended, not kept without a word.
    #[tokio::test]
    async fn a_start_cancelled_after_its_task_ended_leaves_no_session() {
        let (endpoint, requests) = serve_recording(vec![json!({"ok": true})]);
        let spec = crate::specification().unwrap();
        let ops = crate::operations(&spec).unwrap();
        let catalog = Arc::new(Catalog { spec, ops });
        let admission = Admission::flags(true, false, true);
        let guard = McpEndpointGuard {
            endpoint_file: None,
            require_live: false,
            retired: false,
            instance_id: None,
        };
        let mut server = Server {
            link: Link::new(catalog.clone(), None, admission, 5.0, guard),
            flights: Flights::new(Rules::of(&catalog.spec, 1_000).unwrap()),
            catalog,
            admission,
            timeout: 5.0,
            initialized: true,
            tasks: JoinSet::new(),
        };
        let message = json!({"method": "tools/call", "params": {"name": "start_live_session"}});
        server.flights.send(json!(1), message, true, 10);
        let call = server.flights.next().unwrap();
        let started = Started {
            session_id: "7".to_owned(),
            session_dir: "/sessions/7".into(),
            endpoint,
            endpoint_file: "/sessions/7/research-ui.endpoint".into(),
            instance_id: "a1".to_owned(),
            log_file: "/sessions/7.log".into(),
            canonical_endpoint: false,
            url_opened: None,
            url_error: None,
            page_state: None,
            capture_observed: None,
            js_invocation_sites_armed: None,
            js_dispatch_sites_left_out: None,
            stores: Value::Null,
            records: false,
            browser: None,
            launcher_ended: Arc::default(),
        };
        let task = server.tasks.spawn(async { Done::of_start(started) });
        let cancelled = Arc::new(AtomicBool::new(false));
        server.flights.started(&call, Handle { task, cancelled });
        let landed = server.tasks.join_next_with_id().await.unwrap();
        server.cancel(&json!(1));
        assert!(!server.land(landed).await.unwrap());
        let ended = requests.try_iter().collect::<Vec<_>>();
        assert_eq!(ended, ["POST /api/session/actions HTTP/1.1"]);
        // The next call finds no session here.
        server.flights.send(
            json!(2),
            json!({"method": "tools/call", "params": {"name": "get_health"}}),
            false,
            10,
        );
        let call = server.flights.next().unwrap();
        let next = server.link.admit(&call, Arc::default(), 2);
        assert!(matches!(next, Admit::Answer(_)));
    }
}
