//! Several calls in flight on one connection: which pass, which wait, and
//! what a cancellation does (`x-reb-mcp.calls`).
#[cfg(unix)]
use crate::support::agent::AgentFixture;
use crate::support::{Mcp, Server, tool_text};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

/// A stand-in backend that answers a request only once the test lets it go, so
/// a test decides which call ends first.
struct Held {
    url: String,
    state: Arc<(Mutex<State>, Condvar)>,
}

#[derive(Default)]
struct State {
    /// Every request in the order it came, by its action or its path.
    came: Vec<String>,
    released: Vec<String>,
    /// Requests whose client went away before their answer.
    left: Vec<String>,
}

impl Held {
    /// Requests named in `at_once` are answered as they come.
    fn start(at_once: &'static [&'static str]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let shared = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                let state = shared.clone();
                std::thread::spawn(move || serve(stream, &state, at_once));
            }
        });
        Self { url, state }
    }

    fn release(&self, name: &str) {
        let mut state = self.state.0.lock().unwrap();
        state.released.push(name.to_owned());
        self.state.1.notify_all();
    }

    fn came(&self) -> Vec<String> {
        self.state.0.lock().unwrap().came.clone()
    }

    fn wait_for(&self, what: &str, done: impl Fn(&State) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(&self.state.0.lock().unwrap()) {
            assert!(Instant::now() < deadline, "{what}: {:?}", self.came());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn wait_came(&self, name: &str) {
        self.wait_for(name, |state| state.came.iter().any(|came| came == name));
    }

    fn mcp(&self) -> Mcp {
        Mcp::start(&self.url, true)
    }
}

fn serve(stream: TcpStream, shared: &(Mutex<State>, Condvar), at_once: &[&str]) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut stream = stream;
    loop {
        let mut first = String::new();
        if reader.read_line(&mut first).unwrap_or(0) == 0 {
            return;
        }
        let mut length = 0usize;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
            if line == "\r\n" {
                break;
            }
        }
        let mut body = vec![0u8; length];
        reader.read_exact(&mut body).unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let target = first.split(' ').nth(1).unwrap_or("");
        let name = match body["ref"].as_str().or(body["source"].as_str()) {
            Some(name) => name.to_owned(),
            None => match body["action"].as_str() {
                Some("runtime") => {
                    let state = shared.0.lock().unwrap();
                    let polls = state.came.iter().filter(|came| came.starts_with("poll"));
                    format!("poll {}", polls.count() + 1)
                }
                Some(action) => action.to_owned(),
                None => target.trim_start_matches("/api/").to_owned(),
            },
        };
        if name != "health" {
            let mut state = shared.0.lock().unwrap();
            state.came.push(name.clone());
            while !at_once.contains(&name.as_str()) && !state.released.contains(&name) {
                state = shared
                    .1
                    .wait_timeout(state, Duration::from_millis(20))
                    .unwrap()
                    .0;
                if gone(&stream) {
                    state.left.push(name);
                    return;
                }
            }
        }
        let mut answer = json!({"status": "ok", "ok": true, "query": {}, "call": name});
        if name.starts_with("poll") {
            let messages = json!([{"level": "log", "text": name}]);
            answer["runtime"] = json!({"messages": messages, "dropped": 1});
        }
        let answer = answer.to_string();
        let sent = write!(
            stream,
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{answer}",
            answer.len()
        );
        if sent.is_err() {
            return;
        }
    }
}

/// Whether the client closed its side.
fn gone(stream: &TcpStream) -> bool {
    stream.set_nonblocking(true).unwrap();
    let gone = matches!(stream.peek(&mut [0u8; 1]), Ok(0));
    stream.set_nonblocking(false).unwrap();
    gone
}

fn evaluate(source: &str) -> Value {
    json!({"body": {"action": "evaluate", "session_id": "7", "target_id": "9", "source": source}})
}

fn wait_after(after: usize) -> (Value, String) {
    (
        json!({"after": after.to_string(), "timeout_ms": 20_000}),
        format!("events/wait?after={after}&timeout_ms=20000"),
    )
}

/// The failure that was reported: an agent whose Console command does not
/// return could not stop it, because the stop waited for the command.
#[test]
fn one_connection_can_interrupt_its_own_running_command() {
    let backend = Held::start(&["interrupt", "resume", "native-debugger"]);
    let mut mcp = backend.mcp();
    let endless = mcp.begin_tool("native_console_action", evaluate("endless"));
    let second = mcp.begin_tool("native_console_action", evaluate("second"));
    backend.wait_came("endless");
    let read = mcp.request(
        "tools/call",
        json!({"name": "get_native_debugger", "arguments": {}}),
    );
    assert_eq!(read["result"]["isError"], false, "{}", tool_text(&read));
    let resumed = mcp.begin_tool(
        "native_debugger_action",
        json!({"body": {"action": "resume", "lease_id": "1", "pause_id": "1"}}),
    );
    mcp.answer(resumed);
    let stopped = mcp.request(
        "tools/call",
        json!({"name": "native_console_action", "arguments":
            {"body": {"action": "interrupt", "session_id": "7"}}}),
    );
    assert_eq!(
        stopped["result"]["isError"],
        false,
        "{}",
        tool_text(&stopped)
    );
    assert!(!mcp.answered(endless) && !mcp.answered(second));
    // The second command is sent once the first one is answered, never beside it.
    assert!(!backend.came().contains(&"second".to_owned()));
    backend.release("endless");
    let answer = mcp.answer(endless);
    assert_eq!(answer["result"]["structuredContent"]["call"], "endless");
    backend.wait_came("second");
    backend.release("second");
    let answer = mcp.answer(second);
    assert_eq!(answer["result"]["structuredContent"]["call"], "second");
}

#[test]
fn a_cancelled_call_is_left_without_an_answer() {
    let backend = Held::start(&[]);
    let mut mcp = backend.mcp();
    let (arguments, waiting) = wait_after(1);
    let wait = mcp.begin_tool("wait_for_events", arguments);
    let first = mcp.begin_tool("native_console_action", evaluate("first"));
    let dropped = mcp.begin_tool("native_console_action", evaluate("dropped"));
    let third = mcp.begin_tool("native_console_action", evaluate("third"));
    backend.wait_came("first");
    backend.wait_came(&waiting);
    mcp.cancel(wait);
    mcp.cancel(dropped);
    mcp.cancel(9_999);
    // The backend sees the client of a cancelled read go away.
    backend.wait_for("the read is dropped", |state| state.left.contains(&waiting));
    backend.release("first");
    mcp.answer(first);
    backend.wait_came("third");
    backend.release("third");
    mcp.answer(third);
    let (answers, code) = mcp.finish();
    assert_eq!((answers, code), (Vec::new(), Some(0)));
    assert!(!backend.came().contains(&"dropped".to_owned()));
}

/// The page goes on with a command whose call was cancelled, so what follows
/// waits for it as before.
#[test]
fn a_cancelled_effect_holds_the_calls_after_it_until_it_ends() {
    let backend = Held::start(&[]);
    let mut mcp = backend.mcp();
    let first = mcp.begin_tool("native_console_action", evaluate("first"));
    let second = mcp.begin_tool("native_console_action", evaluate("second"));
    backend.wait_came("first");
    mcp.cancel(first);
    // Read after the cancellation, so that it was taken in when this answers.
    mcp.request("ping", json!({}));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(backend.came(), ["first"]);
    backend.release("first");
    backend.wait_came("second");
    backend.release("second");
    let answer = mcp.answer(second);
    assert_eq!(answer["result"]["structuredContent"]["call"], "second");
    let (answers, code) = mcp.finish();
    assert_eq!((answers, code), (Vec::new(), Some(0)));
}

/// A poll takes its messages out of the page, so those of a cancelled one are
/// given with the next.
#[test]
fn the_messages_of_a_cancelled_poll_are_not_lost() {
    let backend = Held::start(&["poll 2", "poll 3"]);
    let arguments = ["mcp", "--base-url", &backend.url, "--permission", "full"];
    let mut mcp = Mcp::start_with(arguments.map(str::to_owned).to_vec());
    let poll = json!({"body": {"action": "runtime", "session_id": "7", "target_id": "9",
        "command": {"operation": "poll"}}});
    let cancelled = mcp.begin_tool("native_console_action", poll.clone());
    backend.wait_came("poll 1");
    mcp.cancel(cancelled);
    let next = mcp.begin_tool("native_console_action", poll.clone());
    // Read after the cancellation. One that is read after the answer it is for
    // comes too late, and that answer is written with its messages.
    mcp.request("ping", json!({}));
    backend.release("poll 1");
    let runtime = |texts: &[&str]| {
        let message = |text: &&str| json!({"level": "log", "text": text});
        let messages = texts.iter().map(message).collect::<Vec<_>>();
        json!({"messages": messages, "dropped": texts.len()})
    };
    let answer = mcp.answer(next);
    let answer = &answer["result"]["structuredContent"]["runtime"];
    assert_eq!(*answer, runtime(&["poll 1", "poll 2"]));
    let last = mcp.begin_tool("native_console_action", poll);
    let answer = mcp.answer(last);
    let answer = &answer["result"]["structuredContent"]["runtime"];
    assert_eq!(*answer, runtime(&["poll 3"]));
}

/// More reads than run together are sent as others end, and a client that
/// closes its side still gets every answer.
#[test]
fn reads_past_the_bound_wait_their_turn() {
    let backend = Held::start(&["first"]);
    let mut mcp = backend.mcp();
    let mut sent = Vec::new();
    for after in 0..20 {
        sent.push(mcp.begin_tool("wait_for_events", wait_after(after).0));
    }
    backend.wait_for("eight reads", |state| state.came.len() == 8);
    // An effect and a ping do not wait for the reads.
    mcp.request("ping", json!({}));
    let effect = mcp.begin_tool("native_console_action", evaluate("first"));
    mcp.answer(effect);
    assert_eq!(backend.came().len(), 9);
    for after in 0..20 {
        backend.release(&wait_after(after).1);
    }
    let (answers, code) = mcp.finish();
    assert_eq!(code, Some(0));
    let mut answered = answers
        .iter()
        .map(|answer| answer["id"].as_u64().unwrap())
        .collect::<Vec<_>>();
    answered.sort_unstable();
    assert_eq!(answered, sent);
}

/// Ending a session passes what waits in it. What was sent before the end and
/// not started is never sent, and what follows the end reads what it stored.
#[cfg(unix)]
#[test]
fn a_session_ends_while_its_calls_wait() {
    let fixture = AgentFixture::new();
    let mut mcp = fixture.mcp_with(&["--permission", "full"]);
    let start = json!({"name": "start_live_session", "arguments": {"timeout_seconds": 30}});
    let started = mcp.request("tools/call", start.clone());
    assert_eq!(
        started["result"]["isError"],
        false,
        "{}",
        tool_text(&started)
    );
    let wait = |text: &str, timeout: u32| json!({"body": {"action": "wait", "text": text, "timeout_ms": timeout}});
    let running = mcp.begin_tool("browser_action", wait("first", 20_000));
    let queued = mcp.begin_tool("browser_action", wait("second", 20_000));
    let end = mcp.begin_tool(
        "session_action",
        json!({"body": {"action": "end", "confirm": true}}),
    );
    let after = mcp.begin_tool("get_health", json!({}));
    let ended = mcp.answer(end);
    assert_eq!(ended["result"]["isError"], false, "{}", tool_text(&ended));
    let queued = mcp.answer(queued);
    assert_eq!(queued["result"]["isError"], true);
    let text = tool_text(&queued);
    assert!(
        text.contains("session_action end stopped it") && text.contains("No request was sent"),
        "{text}"
    );
    let after = mcp.answer(after);
    assert_eq!(after["result"]["structuredContent"]["capture_mode"], "idle");
    mcp.answer(running);
    fixture.wait_ended("4242");
    // A start that is cancelled leaves no session behind that nobody knows of.
    let start = mcp.begin("tools/call", start);
    mcp.cancel(start);
    let health = mcp.request("tools/call", json!({"name": "get_health"}));
    let health = &health["result"]["structuredContent"];
    assert_eq!(health["capture_mode"], "idle", "{health}");
    assert!(!mcp.answered(start));
    if fixture.session("4243").exists() {
        fixture.wait_ended("4243");
    }
}

/// A start ends the session before it, so what is wrong with it is said while
/// that one still runs.
#[cfg(unix)]
#[test]
fn a_start_that_is_refused_ends_no_session() {
    let fixture = AgentFixture::new();
    let mut mcp = fixture.mcp_with(&["--permission", "full"]);
    let start = |mcp: &mut Mcp, mut arguments: Value| {
        arguments["timeout_seconds"] = json!(30);
        mcp.request(
            "tools/call",
            json!({"name": "start_live_session", "arguments": arguments}),
        )
    };
    let started = start(&mut mcp, json!({}));
    let text = tool_text(&started);
    assert_eq!(started["result"]["isError"], false, "{text}");
    let absent = fixture.root.path().join("absent.json");
    for (arguments, needle) in [
        (json!({"localhost": true}), "Unknown argument: localhost"),
        (json!({"duration_seconds": 59}), "duration_seconds"),
        (json!({"shields_lists": "absent"}), "absent is not a folder"),
        (
            json!({"js_invocation_sites": absent}),
            "js_invocation_sites is not a file",
        ),
    ] {
        let refused = start(&mut mcp, arguments);
        assert_eq!(refused["result"]["isError"], true);
        let text = tool_text(&refused);
        assert!(
            text.contains(needle) && text.ends_with("The session this connection started goes on."),
            "{text}"
        );
    }
    let health = mcp.request("tools/call", json!({"name": "get_health"}));
    assert_eq!(health["result"]["isError"], false, "{}", tool_text(&health));
    assert!(!fixture.session("4242").join("ended").exists());
    let started = start(&mut mcp, json!({}));
    let text = tool_text(&started);
    assert_eq!(started["result"]["isError"], false, "{text}");
    fixture.wait_ended("4242");
    assert!(!fixture.session("4243").join("ended").exists());
}

/// A session that ends while other clients wait in a read: each is told so at
/// once, and the backend stops without the end of their waits, for which the
/// launcher had to kill it.
#[cfg(unix)]
#[test]
fn a_session_that_ends_answers_the_clients_that_wait() {
    let mut server = Server::start();
    let endpoint = server._root.path().join("endpoint");
    let by_file = |file: &std::path::Path| {
        Mcp::start_with(vec![
            "mcp".into(),
            "--endpoint-file".into(),
            file.display().to_string(),
        ])
    };
    let mut bound = by_file(&endpoint);
    let mut by_url = Mcp::start(&server.url, false);
    let wait = json!({"after": "0", "timeout_ms": 20_000});
    let calls = [
        bound.begin_tool("wait_for_events", wait.clone()),
        by_url.begin_tool("wait_for_events", wait),
    ];
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut watcher = Mcp::start(&server.url, false);
    loop {
        let health = watcher.request("tools/call", json!({"name": "get_health"}));
        if health["result"]["structuredContent"]["api_calls"]["unanswered"] == 2 {
            break;
        }
        assert!(Instant::now() < deadline, "{health}");
        std::thread::sleep(Duration::from_millis(20));
    }
    let took = server.terminate();
    assert!(took < Duration::from_secs(5), "{took:?}");
    for (mcp, call) in [&mut bound, &mut by_url].into_iter().zip(calls) {
        let answer = mcp.answer(call);
        assert_eq!(answer["result"]["isError"], true);
        let text = tool_text(&answer);
        assert!(
            text.contains("session_ended") && text.contains("This session has ended"),
            "{text}"
        );
        assert!(text.contains("What was recorded is kept"), "{text}");
    }
    // The one that follows an endpoint file stops, as for any other change.
    assert_eq!(bound.exit_code(), Some(3));
    let late = by_url.request("tools/call", json!({"name": "get_health"}));
    let text = tool_text(&late);
    assert!(
        text.contains("Nothing answers at the session's endpoint")
            && text.contains("No request was sent"),
        "{text}"
    );
}
