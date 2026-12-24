//! Tests of the native Console backend. The scripted pipe peer that stands
//! in for the bridge and capture browser lives here, with the helpers the
//! live tests share; each child module holds the tests of one topic.
use super::*;
use clap::Parser;
use std::time::Duration;
use tempfile::TempDir;

mod document_start;
mod frames;
mod late_answers;
mod live_binding;
mod live_commands;
mod live_document_start;
mod missing_parts;
mod waiting_commands;
mod wire;

// A scripted pipe peer tests backend dispatch, not Blink/V8 behavior.
async fn live_fixture() -> (NativeConsole, TempDir) {
    let (session, directory) = live_peer();
    let mut options = Options::try_parse_from(["origin-trace-backend"]).unwrap();
    options.native_console_live_directory = Some(directory.path().into());
    let console = NativeConsole::new(&options);
    console.inner.handshake(session).await;
    settle(&console).await;
    (console, directory)
}
fn live_peer() -> (Session, TempDir) {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("targets.json"),
        r#"[
            {"id":11,"url":"https://same.test/page"},
            {"id":22,"url":"https://same.test/page"}
        ]"#,
    )
    .unwrap();
    let script = r#"
import json, pathlib, select, struct, sys, time
root = pathlib.Path(sys.argv[1])
request = struct.Struct('<IHHQQII')
response = struct.Struct('<IHHQHHIII')
target_header = struct.Struct('<QIIIHH')
while True:
    header = sys.stdin.buffer.read(32)
    if not header:
        break
    magic, version, operation, sequence, target, size, reserved = request.unpack(header)
    # A Stop that crossed the answer to the request it names is spent.
    if operation == 5:
        with (root / 'requests.jsonl').open('a') as log:
            log.write(json.dumps({'operation':5,'target':0,'source':'','request':sequence}) + '\n')
        continue
    source = sys.stdin.buffer.read(size).decode()
    with (root / 'requests.jsonl').open('a') as log:
        log.write(json.dumps({'operation':operation,'target':target,'source':source}) + '\n')
    count, kind, flags, wire_status = 0, 11, 0, 0
    # A slow browser answer, to hold an exchange open. A test removes the
    # file whenever later answers should be quick, even while this request
    # is arriving, so it is read once and a missing file holds nothing.
    delay = root / ('slow-listing' if operation == 1 else 'slow-command')
    try:
        time.sleep(float(delay.read_text() or '1'))
    except FileNotFoundError:
        pass
    # A page with a dialog open: nothing is answered until the file is gone.
    while (root / 'held').exists():
        time.sleep(0.02)
    # A command that runs until the owner's Stop names it, as the bridge
    # forwards one while the command is in flight.
    stopped = operation in (2, 3) and (root / 'endless-command').exists()
    # One the page never hears about: the browser answers the Stop for it.
    silent = operation in (2, 3) and (root / 'silent-page').exists()
    # A page that is busy has not begun with its command, which waits until the
    # page is free. A Stop that comes first takes it back.
    withdrawn = False
    while operation in (2, 3) and not withdrawn and (root / 'busy-page').exists():
        if select.select([sys.stdin], [], [], 0.02)[0]:
            header = sys.stdin.buffer.read(32)
            if not header:
                sys.exit(0)
            stop = request.unpack(header)
            with (root / 'requests.jsonl').open('a') as log:
                log.write(json.dumps({'operation':stop[2],'target':stop[4],'source':'','request':stop[3]}) + '\n')
            assert stop[2] == 5 and stop[3] == sequence
            withdrawn = True
    # An older browser has nobody answer for the page: it waits, and a Stop that
    # the page does not answer ends the connection.
    while silent and (root / 'older-browser').exists() and (root / 'silent-page').exists():
        if select.select([sys.stdin], [], [], 0.05)[0]:
            stop = request.unpack(sys.stdin.buffer.read(32))
            with (root / 'requests.jsonl').open('a') as log:
                log.write(json.dumps({'operation':stop[2],'target':stop[4],'source':'','request':stop[3]}) + '\n')
            sys.exit(0)
    silent = silent and not (root / 'older-browser').exists()
    if withdrawn:
        payload, kind, wire_status = b'Stopped before it began; nothing ran', 0, 7
    elif stopped or silent:
        stop = request.unpack(sys.stdin.buffer.read(32))
        with (root / 'requests.jsonl').open('a') as log:
            log.write(json.dumps({'operation':stop[2],'target':stop[4],'source':'','request':stop[3]}) + '\n')
        assert stop[2] == 5 and stop[3] == sequence and stop[4] == 0 and stop[5] == 0
        payload, kind, wire_status = b'Stopped; changes are not rolled back', 0, 7
        if silent:
            payload, wire_status = b'The page did not answer the Stop', 5
    elif (root / 'busy').exists() and int((root / 'busy').read_text()) > 0:
        # The browser's own thread has no time, and it begins with nothing.
        (root / 'busy').write_text(str(int((root / 'busy').read_text()) - 1))
        payload, kind, wire_status = b'The browser was too busy to dispatch the command', 0, 5
    elif operation == 1:
        documents = json.loads((root / 'targets.json').read_text())
        records = []
        for item in documents:
            origin = b'https://same.test'
            label = b'Identical page'
            url = item['url'].encode()
            records.append(target_header.pack(item['id'],len(origin),len(label),len(url),2,0) + origin + label + url)
        payload, count, kind = b''.join(records), len(records), 10
        # The capture browser advertises the experiment only when launched with
        # it, and one from before 2026-12-23 does not answer for a silent page.
        flags = 2 if (root / 'document-start').exists() else 0
        flags |= 0 if (root / 'older-browser').exists() else 4
    elif operation == 4:
        # A synthetic registry that outlives Console connections, like the
        # capture browser's. clear-refused keeps the set, as a failed clear would.
        command = json.loads(source)
        armed = root / 'armed.json'
        scripts = json.loads(armed.read_text()) if armed.exists() else []
        status = 'ok'
        if command['operation'] in ('arm', 'add'):
            first = 1 + max([int(script['script_id']) for script in scripts], default=0)
            added = [{'script_id':str(first + index),'rule':{'origin':script['origin'],'frame':script['frame']},
                      'source_bytes':len(script['source']),'digest':'0123456789abcdef','records':0,
                      'injected_documents':0,'refused':0} for index, script in enumerate(command['scripts'])]
            scripts = added if command['operation'] == 'arm' else scripts + added
        elif command['operation'] == 'remove':
            scripts = [script for script in scripts if script['script_id'] not in command['script_ids']]
        elif command['operation'] == 'clear':
            if (root / 'clear-refused').exists():
                status = 'error'
            else:
                scripts = []
        armed.write_text(json.dumps(scripts))
        payload, kind = json.dumps({'status':status,'contract_version':4,'permitted':True,'generation':'1',
            'scripts':scripts,'renderer_processes':1,'pending_renderer_processes':0}).encode(), 12
    elif '__renderer_gone__' in source:
        # The browser's per-command reply when the selected renderer's pipe drops.
        payload, kind, wire_status = b'Renderer disconnected', 0, 6
    elif '__document_gone__' in source:
        # The page went away under a command that had begun.
        payload, kind, wire_status = b'Document changed during execution; side effects may have occurred', 0, 2
    elif '__refused__' in source:
        payload = b'{"status":"error","text":"The rules do not fit"}'
    else:
        with (root / 'ran.jsonl').open('a') as log:
            log.write(json.dumps({'operation':operation,'source':source}) + '\n')
        reply = {'status':'ok','value':{'type':'object','text':str(target),'handle':'7'}}
        # The browser says what a confirmed watch keeps, from the document's own origin.
        command = json.loads(source) if operation == 3 else {}
        if command.get('operation') == 'watch' and command.get('keep'):
            reply['kept'] = {'origin':'https://same.test','frame':'top'}
        payload = json.dumps(reply).encode()
    sys.stdout.buffer.write(response.pack(magic,version,wire_status,sequence,kind,flags,count,len(payload),0) + payload)
    sys.stdout.buffer.flush()
"#;
    let mut command = Command::new("python3");
    command
        .args(["-u", "-c", script])
        .arg(directory.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let mut bridge = OwnedProcess::spawn(&mut command).unwrap();
    let input = bridge.child.stdin.take().unwrap();
    let output = bridge.child.stdout.take().unwrap();
    let session = Session {
        id: "42".into(),
        binding_id: "42".into(),
        bridge,
        browser: None,
        input: Arc::new(Mutex::new(input)),
        output,
        directory: ConsoleDir::Live(tempfile::tempdir().unwrap()),
        next_request: 1,
        poisoned: false,
        late: None,
        busy: false,
        live: true,
        live_target: None,
        stale_target: None,
        native_targets: BTreeSet::new(),
        accessed_targets: BTreeSet::new(),
        document_start: false,
        stop_answered: false,
        document_start_armed: false,
        watch: None,
        watch_unknown: None,
        kept: None,
        listing: Value::Null,
    };
    (session, directory)
}
async fn settle(console: &NativeConsole) {
    while matches!(*console.inner.live.lock().await, LiveBridge::Connecting) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
fn binding(console: &NativeConsole) -> &'static str {
    match console.inner.live.try_lock().as_deref() {
        Ok(LiveBridge::Ready(_)) => "ready",
        Ok(live) => live.name(),
        Err(_) => "locked",
    }
}
fn requests(directory: &TempDir) -> Vec<Value> {
    logged(directory, "requests.jsonl")
}
/// The commands that ran in a page, unlike those that the browser was only sent.
fn ran(directory: &TempDir) -> Vec<Value> {
    logged(directory, "ran.jsonl")
}
fn logged(directory: &TempDir, name: &str) -> Vec<Value> {
    std::fs::read_to_string(directory.path().join(name))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
async fn connect_fixture(console: &NativeConsole, target: &str) -> String {
    console
        .action(&json!({"action":"connect_live","binding_id":"42","target_id":target,"confirm_live":true}))
        .await
        .unwrap()["session_id"]
        .as_str()
        .unwrap()
        .into()
}
