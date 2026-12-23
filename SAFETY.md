# Safety, Authorization, and Capture Policy

Reverse Engineering Browser (REB) is a local-first research harness for
authorized website security research. This file is the source of truth for
authorization, scope, capture, privacy, and local-operation policy. Other
documents describe the implementation and link here for the policy that governs
it.

## Authorized targets and scope

- Use REB only on systems you own or are explicitly authorized to test, or
  for the passive observation of public pages described below. A
  friend's site or a capture-the-flag target is in scope only when its owner or
  organizer authorizes the specific target and testing activity.
- Follow applicable law, contracts, and the rules provided by the system owner
  or challenge organizer.
- Keep testing within the authorized target, methods, time window, and any
  limits set by the owner or organizer. Permission to visit a site does not by
  itself authorize security testing.
- Passive observation of public pages is the one activity that needs no owner
  authorization. A session may open publicly served pages signed out and keep
  what the browser sent and received for them, with the session's default
  native capture, Content mode included. Offline analyzers that describe the
  page from that evidence, such as the backend map, may read it. Wherever this
  policy asks what the authorization covers, these conditions answer for such
  a session. It stays passive only while the researcher and any agent:
  - start it with **Fresh profile** (`fresh_profile: true` for an agent) and
    do not sign in, create an account or use any session, their own included;
  - open only pages the researcher names, each once, by hand or with
    `open_url`; never follow links automatically, loop over discovered URLs,
    reload repeatedly or spread the pages across sessions;
  - follow links and scroll, and use no other control: do not type, submit
    forms, place orders, or press anything that changes state on the server
    or starts a challenge; agents send no input actions beyond scroll, so of
    `browser_action` they use only `scroll`, `wait`, `switch_tab`, and
    `new_tab` or `navigate` for a page the researcher named, and never read
    page text or a screenshot, which need Full access;
  - send no request the page itself would not send, and do not replay,
    modify, fuzz or probe requests;
  - do not run Console commands or document-start scripts, arm debugger watch
    rules, turn on the pausing debugger, or otherwise change what the page
    runs, stores or sends;
  - do not run the page's captured code, rebuild or emulate its bot
    protection, signing or token logic, or build a client for its endpoints;
  - do not bypass bot protection, a CAPTCHA, a rate limit or an access
    control, and end the session when it is shown a challenge, interstitial
    or block page;
  - follow the terms of the site and of the third parties whose scripts and
    frames it loads;
  - keep the evidence on this machine and share no copy or export of it. A
    model provider sees only the structural results of a connection without
    `--allow-content` (`--permission auto` or lower), never Full access.
    Conclusions that quote no captured value, such as which hosting platform a
    site uses, may be shared.

  Anything beyond that is security testing and needs the authorization above.
- REB does not maintain a list of preapproved sites, verify ownership, or
  determine whether a user has permission.
- Current native event records do not carry a trustworthy origin identity, so
  origin allowlisting is not implemented. Session category masks and expiration
  do not enforce a domain boundary. Treat architecture documents that describe
  origin-scoped sessions as intended design unless the implementation and its
  contracts show otherwise.
- Do not intercept, capture, or modify activity outside the authorization for
  the target being tested. Agents and people follow the same scope.

## Default capture

- Opening the packaged Origin Trace app starts a visibly labeled local research
  session with implemented native capture categories. CDP collection and injected
  JavaScript hooks have been removed. Launch only for authorized targets/data
  or the passive observation of public pages described above.
  Sessions the app starts share one persistent research profile, separate
  from the researcher's own browser profiles, with Chromium's mock Keychain,
  so the browser neither reads nor writes the macOS Keychain; the start panel
  and the Settings window offer no Keychain choice. The profile keeps cookies, sign-ins and site
  storage from one session to the next, so a sign-in made for one authorized
  target is still there in the next session: sign in only with credentials the
  authorization covers, and choose **Fresh profile** (a new, empty profile for
  one session, kept in its session folder) when a session must start signed
  out. Evidence stays per session; the profile holds none. The only route to
  the macOS Keychain for an app session is `REB_AUTOMATIC_USE_SYSTEM_KEYCHAIN=1`,
  which applies to the automatic launch and a reopen's restart, never to a
  session the panel starts or retries, and uses a separate persistent profile.
  The standalone `make live` launcher reads `REB_USE_SYSTEM_KEYCHAIN`.
  A session runs until the researcher ends it or closes the capture browser.
  Only `make live` (`REB_CAPTURE_DURATION_SECONDS`) and an agent's
  `duration_seconds` set a time limit, and a session that reaches it says so;
  an app session has none. The packaged app and `make live` both enable native Wasm
  `br_table` and `call_indirect` dispatch instrumentation and ignore page
  `debugger;` statements by default; turn them off in the start panel's
  Advanced options, or set `REB_NATIVE_WASM_DISPATCH`,
  `REB_NATIVE_WASM_CALL_INDIRECT` or `REB_NATIVE_QUIET_MODE` to `0`. The
  pausing debugger experiment is off unless a session turns it on (see
  Observation and experiments).
  Wasm dispatch needs a rebuilt browser. Native guest-program
  capture is a further opt-in on top of it: it needs a researcher-supplied
  adapter recipe file and records typed local values and bounded bytecode
  snapshots that the recipe names. Recipes are evidence inputs, not proof of
  guest semantics. Guest capture is native only; no debugger protocol is used.
  Native JavaScript dispatch-site capture is a separate opt-in: it needs a
  rebuilt browser and a researcher-supplied site file, observes up to 256
  sites and every dispatch of them, and records only selector kinds and
  integer low bits, V8 script IDs, source positions, the armed site's
  source digest and where the dispatch ran, never argument, receiver or
  string contents. The same site file also arms the page's workers and
  worklets. A record made in one holds the kind of worker, a 64-bit identity
  of the worker itself as its `frame_id`, and, for a dedicated worker or a
  worklet, a 64-bit identity of the document or worker that created it.
  Native JavaScript invocation identity is a separate opt-in with the same
  rebuilt-browser and site-file requirements (`REB_NATIVE_JS_INVOCATION_SITES`,
  up to 256 functions). It records, for every call of a tracked function,
  argument kinds and integer low bits, the result's kind and length, the
  frame and a digest of the document token, and which Wasm records and
  loader requests ran inside the call. It never records argument,
  receiver, return or exception contents. Captures the packaged app starts arm
  its saved site set (up to 256 functions, saved from Sources with **Track
  calls**), which the start panel lists and the titlebar names while the
  session runs. Saving a site changes nothing in the open page; a running
  capture that follows the saved set arms it at once, and any other capture
  arms it next time. Each saved site keeps its
  script's raw source URL beside it, locally and user-only, like the artifact
  manifest. An explicit `REB_NATIVE_JS_INVOCATION_SITES`, even an empty one,
  replaces the saved set. Agent-started sessions arm invocation sites only when
  the start request names them (`js_invocation_sites`, a file the agent wrote,
  or `js_invocation_saved_sites`), never inherited, and keep their own saved
  set, so an agent cannot read or change what the researcher's captures
  arm.
- Request call stacks (`REB_NATIVE_REQUEST_STACKS`, on by default in the
  packaged app when Network and Artifact are captured) record script IDs and
  positions of the stack that started each document or worker request or
  script navigation, and of the stack that scheduled each async task it came
  from, including the stack that posted a message to a port, a broadcast
  channel or a worker, never names or values. `REB_NATIVE_PROMISE_STACKS=1`,
  off by default everywhere, also records the stack of each promise
  registration. Content capture sessions also retain the source of
  each script a stack names as an artifact; metadata-only sessions do not.
  Agent-started sessions record them only when the start names
  `request_stacks`.
  See [Native network v3](protocol/native-network-v3.md).
- A posted message (`MessagePort`, `BroadcastChannel`, or a dedicated worker's
  `postMessage` either way) carries a task origin to the thread and renderer
  process that handle it, while request stacks are recorded and capture is
  active on the posting thread. It is at most 1,544 bytes: an 8-byte header
  (version, segment count, and whether the chain was cut or went on past 32
  segments) and up to 32 segments of 48 bytes. Each segment is a task kind; a
  state (captured, not retained, not recorded, scheduled with no script, or
  ended at a rejected origin); two flags (the walk stopped at its frame limit,
  and, for a promise reaction with no recorded registration, whether promise
  registration stacks were on); a promise registration kind; a frame count;
  and the SHA-256 digest naming a stack artifact. Segments travel onward: a
  handler that posts again carries the segments it received after its own, so
  a segment and its digest can reach every renderer a chain of messages later
  passes through, never more than 32 segments in one message. Each digest
  names the artifact that the renderer which walked that segment stored: the
  poster for its own segment, an earlier renderer in the chain for one the
  poster had received. The origin names no process, thread, table or serial,
  and holds no URL, name, source, value or frame. Page JavaScript in no
  renderer can read it: Blink hands it only to the stack sink, never to a
  `MessageEvent`. Each receiving renderer process holds the bytes, and a
  `MessagePort` transferred to a cross-site frame makes that a cross-site
  process. A compromised receiving renderer would learn how many async tasks
  of which kinds led to the post, their stack depths and promise registration
  kinds, whether their stacks were retained or promise stacks were on, and the
  digests. A digest reveals no strings, but equal digests mean equal stacks,
  and since a digest covers the walking renderer's frame identities (script
  IDs and positions) and its process ID, thread kind and isolate key, such a
  renderer could confirm guessed values of those. A receiver writes the
  carried digests into the stack artifacts of requests its handler starts, so
  they are stored in that handler's evidence. On the posting thread itself a
  receipt links to the posting segment through a record of that thread's last
  16 posts, which never leaves the thread. An origin that does not validate,
  or is longer than 1,544 bytes, is rejected without being stored and counted
  as a `message_task_origin_rejected` gap.
- Debugger observation rules (Console `watch`) are off until armed on one
  selected live document and never pause it. They record request matches,
  listener dispatch, timers, CSP violations, exceptions and mutations of at most
  4 selected elements as script IDs, positions, kinds, the blocked host and
  attribute names, never values, text, paths or queries. Navigation, `unwatch`,
  a Console Stop or a new capture disarms them. A lost backend connection leaves
  them armed until navigation or the capture ends. See
  [Native debugger observation v1](protocol/native-debugger-observation-v1.md).
- With Artifact capture on, every script V8 compiles records its V8 script ID,
  realm, kind, UTF-8 length, SHA-256 and, for `eval` and `Function`, the script
  and position that created it. A digest of a short or predictable source can be
  confirmed by guessing. Source text that no response body carried (`eval` and
  `Function` strings, inline, inserted and `blob:` scripts) is page content and
  is sensitive capture: it is retained only with `REB_CAPTURE_REQUEST_CONTENT=1`,
  which the packaged app's default content mode sets, whole at any length.
  WebAssembly bytes are the exception, and are kept with Artifact capture alone,
  without that opt-in: every set of bytes V8 is handed as a module, including a
  call that failed, was blocked by the page's policy or only validated, is
  stored, so a buffer the page passed to `WebAssembly.compile`,
  `WebAssembly.validate` or `new WebAssembly.Module` is retained even when no
  module resulted. A module is the code V8 ran; the bytes of a refused call are
  data the page chose to hand to a decoder. V8's error text for such a call is
  kept beside it. In a complete or light recording a thread of the page may
  wait up to 3 seconds for the browser to take a text, and the session says so
  if it gives up. See [Native compiled scripts](protocol/native-compiled-scripts-v3.md).
- Standalone probes remain inactive without an enabled session. Enabled artifact
  capture retains raw source URLs locally; metadata is not necessarily secret-free.
- With Network capture on, every native request records its body's length,
  normalized content type and SHA-256. A digest of a short or predictable body
  can be confirmed by guessing, so a Metadata only session keeps neither a
  digest nor bytes of a password form post. Request paths, queries and body
  bytes are sensitive capture: they are retained only with
  `REB_CAPTURE_REQUEST_CONTENT=1`, which the packaged app's default content
  mode sets, whole at any length. Those sessions keep password form posts like
  any other body, marked as credential forms, so their evidence holds the
  credentials typed into the page. Those bytes include uploaded files, blobs and
  stream bodies, which the browser reads for that purpose. The same sessions
  retain every response body whole, images, audio, video and fonts included,
  and partial copies of bodies still arriving, which together copy at most four
  times what the body kept plus 64 MiB. No size or count limits a session's
  content: the artifact receiver refuses an item, and the evidence names it as
  not kept, only when storing it would leave less free disk than its reserve,
  4 GiB unless `REB_ARTIFACT_DISK_RESERVE_MIB` sets another
  ([disk reserve](services/artifact-receiver/README.md#disk-reserve)). A
  session an older browser recorded names that browser's budgets and 16 MiB
  limit as its own. See [Native network v3](protocol/native-network-v3.md).
  The backend's request index keeps a private derived copy of those paths
  beside the event store; capture clear removes it
  ([request index v2](protocol/request-index-v2.md)).
  A load Blink answers from a resource it already holds (its memory cache, or
  a `data:` URL or MHTML archive resource it decodes itself) makes no request
  and is still recorded as one row: its host, status, decoded size, Blink
  resource type, frame and the ID of the renderer request that loaded it
  always, and its path and query only in content
  capture: an http(s) path and query whole, the part past a 116-byte prefix as
  the row's `request_target` artifact, and a `data:` URL only as its first 116
  bytes, the start of the data itself. Every reuse is recorded; those in pages
  that are not ordinary, such as an SVG image's own document, are counted
  ([Native network v3](protocol/native-network-v3.md#memory-cache-reuse)).
- With Network capture on, every WebSocket a page or one of its workers opens is
  recorded: its host, how it opened and ended and which side ended it, and the
  number, direction, kind, size and time of every message, sent and received.
  What the messages say, the whole address with its query, and the headers and
  cookies of the handshake are sensitive capture, kept only with
  `REB_CAPTURE_REQUEST_CONTENT=1`, whole at any length. Such a session holds what
  people write in a chat and what an application sends about them, in both
  directions, and any token either side sends. The browser process takes the
  messages on their way between the page and the network; no script in the page
  does. WebTransport sessions and WebRTC peer connections are counted and never
  recorded. See [Native WebSocket records](protocol/native-websocket-v1.md).
- Browser-internal pages (WebUI, DevTools) and extension background workers are
  counted, not recorded. `REB_CAPTURE_BROWSER_INTERNAL=1` and
  `REB_CAPTURE_EXTENSION_TRAFFIC=1` record them, extension traffic under its
  extension id, with the same content gates; agent-started sessions never set
  them.
- Shields' filter lists are off by default: the research browser has none of
  its own, so a session records what the page sent, including scripts an
  ordinary Brave would block. Every session, however it is started, has them off
  unless whoever starts it turns them on; the app keeps that choice until it
  quits and never saves it. A session records whether Brave loaded them and
  which version (`capture_options.shields_lists`), and a localhost-only session
  refuses them. A profile's own custom filters and subscribed lists apply beside
  them. The session records how many there are and never their text or address,
  which can name the sites a person visits. With them the browser changes what is observed: a blocked script
  does not run and its request is recorded as failed, and Brave edits pages and
  runs scripts of its own in them. A browser with patch `0029` names Shields on
  the request it refused and on the scripts it ran; an older one stores them like
  the page's own. `loaded` names the lists Brave compiled; it does not say a page
  was blocked as the official Brave would block it. See
  [filter lists for one session](docs/development/brave-filter-lists.md).
- Historical captures can include sensitive URLs, headers, bodies and source.
  Removal of CDP does not sanitize previously saved evidence. Only collect and
  disclose data covered by authorization.
- Operational bounds remain enforced. Missing data, truncated prefixes and
  evictions must be visible; raw display never means complete wire capture.
- Redaction is an explicit export-copy operation. It never rewrites retained
  captures. The best-effort copy is not a guarantee that arbitrary secrets have
  been removed; review it before sharing. Existing `reb-metadata-only-v1`
  evidence packages remain a distinct explicitly selected metadata export.
- Keep routine logs free of secrets and personal content. Never send raw captures
  to AI services, cloud services or repositories automatically.

## Sensitive capture

- Sensitive capture requires an enabled, visibly labeled session. Content mode
  is the default for captures the packaged app starts: for its bounded session
  it turns on retention of request paths, queries and bodies, of response
  bodies and of WebSocket messages, whole, of request and response headers, including `Cookie`, `Set-Cookie` and
  `Authorization`, of the cookies each request sent and received and the
  cookie names and value digests page script used, and of Canvas images, and
  the titlebar labels that session "Content capture". **Metadata
  only** is the opt-out, chosen in the start panel that **New Live Session…**
  opens, or with `REB_AUTOMATIC_CAPTURE_MODE=metadata` for the automatic
  launch too; any other value but `content` also selects it. A Metadata session
  the app starts or retries gets no request content, Canvas images or
  invocation value digests, whatever the environment holds, and Retry starts
  with the failed start's content switches, never a new reading of the
  environment. The start panel saves its mode and session options other than
  Fresh profile for later app runs as the capture defaults the Settings window
  also edits, and a choice made there holds for the rest of that app run. An
  explicit environment variable outranks both for its whole app run and is
  never saved: an inherited `REB_CAPTURE_REQUEST_CONTENT=0` holds Metadata only,
  the start panel cannot choose Content while it is set, and native refuses a
  Content start. The
  standalone `make live` launcher retains request content and Canvas images
  as the app does, when the category mask holds them, unless set to `0`.
  Agent-started sessions (`reb-api session start`, MCP `start_live_session`)
  take the same defaults, never inherited from the environment: the CLI's
  `--confirm-sensitive-capture` is its consent, and through MCP the
  researcher's `--permission full` (or `--allow-session-start`) is. A start
  that names `request_content` or `canvas_images` false keeps them off.
- Settled-value digests of armed JavaScript invocations are a sensitive
  capture path: `REB_NATIVE_JS_INVOCATION_DIGESTS=1`, accepted only with an
  invocation site file and labeled when the session starts. Each fulfilled
  string (UTF-8) or byte value of at most 1 MiB gets a SHA-256 and a 64-bit
  rolling hash, retained in the local event store so Origin Trace can find the
  exact value in a retained request body. Both are content-derived; evidence
  package exports never include them. A digest is not redaction: a short or
  guessable value can be confirmed from it. Content-mode captures the packaged
  app starts with saved invocation sites record these digests by default; the
  start panel says so, and the launch log and titlebar label the session.
  Metadata mode never records them. Agent-started sessions record them only
  with named sites and request content, under the same consent, never
  inherited. An explicit
  `REB_NATIVE_JS_INVOCATION_DIGESTS=0` opts out in Content mode. A Brave
  without invocation capture starts without the saved sites, so it records
  no digests either.
- A complete recording (`REB_COMPLETE_RECORDING=1`, off by default, only beside
  request content) is sensitive capture: it holds page source, Wasm module
  bytes, event copies and every step the page's code took. It also holds every
  value that crosses between the page's code and the browser or the machine:
  what the page's code passes to the browser's functions and what they return
  (cookies, form and storage values, request and response data the page
  handled), what the browser writes into the page's objects and queues for it,
  the bytes it feeds a streaming compile, the clock, the random seed and local
  time. These values exist only in the recording, are never copied into logs,
  the event store, evidence packages or MCP results below the content
  permission, and are as sensitive as the request bodies beside them. The
  limits are values, not records: a value is whole unless it passes a safety
  valve for what no machine could hold, and then the stream says so. Its files
  are user-only, `capture clear` removes them (and refuses, removing nothing,
  while the recorder still holds the folder) together with the index a reader
  builds from them (`recording-index/`, user-only) and the replays of them
  (`recording-replays/`, user-only), evidence packages never contain any of
  these, and it stops visibly at the artifact receiver's disk
  reserve. See
  [Native recording stream](protocol/native-recording-stream-v1.md). The rules
  for turning it on are under
  [Observation and experiments](#observation-and-experiments).
- A light recording (`REB_LIGHT_RECORDING=1`, off by default, only beside
  request content, never together with a complete recording) is sensitive
  capture under the same rules as a complete recording: the same consent, only
  owned or authorized targets, never passive observation, and the same file,
  clear, export and disk rules. It holds the text of the scripts a replay needs,
  copies of the captured events and every value that crosses between the page's
  code and the browser or the machine, in both directions, Wasm module bytes
  included, but not the steps. A page thread may wait for the recorder, and for
  the browser to take a script's text, for the same bounded times. A script can
  notice slower calls into the browser, and that no `WeakRef` target is released
  and no finalization callback runs while the recording runs. It is turned on
  for one session by **Light recording (experiment)** in the start panel's
  Advanced options, by `REB_LIGHT_RECORDING=1` for `make live`, or by
  `light_recording` for an agent's `start_live_session` or
  `reb-api session start`. The app and an agent's start never inherit it, and
  the panel never saves it. The title bar says **Light recording**, and
  `get_session_context` reports it. A browser without the recorder or the V8
  flag refuses the start.
- Enable sensitive capture only when the authorization for that session
  specifically covers the data being collected. Keep the capture bounded, audit
  the action, and document new capture paths, their limits and explicit export-copy checks.
- Audit commands and sensitive capture where the feature provides that audit.
- Do not treat a session category or expiration as proof of target
  authorization. Current origin-scope limitations are described above.

## Observation and experiments

- Probes remain disabled by default and observational. A visibly enabled
  experiment and an explicit researcher action are required for browser
  mutation. A Wasm execution deadline only records that an instrumented call
  is still running. Interrupting that call is a separate explicit action: it
  traps the call so the host can continue. The deadline does not do that.
- Origin Trace exposes no Chrome DevTools Protocol endpoint and opens no
  remote debugging port. The browser debugger, runtime hooks, live objects,
  element screenshots and the CDP live Wasm inspection routes used a protocol
  connection to the browser and were removed with it; those retired contracts
  remain only as history. Confirmed live Wasm memory and call commands are a
  separate local socket (`get_live_wasm`, `live_wasm_action`). They stay behind
  the existing effect and confirmation gates, do not replace dispatch capture,
  and report the command unavailable when no peer is configured. They do not
  invent memory bytes or return values. A current Brave build does not
  implement that peer. Other Wasm evidence comes from native capture and stored
  artifacts. The owned VM debugger controls only the project's own native
  fixture helper. Confirmed pausing debugger commands are a third local
  socket (`get_native_debugger`, `native_debugger_action`), and the pausing
  debugger is an experiment, never a default. It is off unless one session
  turns it on by an explicit, visible action: **Pausing debugger
  (experiment)** in the start panel's Advanced options, which applies to that
  one session (and to Retry of its start if that failed before the session
  ran, never to Start Again after it ran) and is never saved or read from the
  app's environment, `REB_NATIVE_DEBUGGER=1` for `make live`, or
  `native_debugger` for an agent's `start_live_session` or
  `reb-api session start`, which never inherit it from their environment.
  Only then does the launcher pass Brave `--reb-native-debugger` and tell the
  backend its socket. Without it the
  state is `availability: unsupported` and every action is refused before
  anything is sent, so nothing pauses, steps or resumes and no frames, scopes
  or values are invented. It is never turned on for a passive observation
  session. Turning it on arms nothing: a document can be stopped only after
  it is selected with explicit confirmation (`confirm_pause`), by Allow
  pausing in the Sources debugger or by an agent. Every pausing action is
  effectful, so an agent needs `--allow-effects` as well as a session that
  turned the experiment on, and values read out of a paused page, with the
  page-derived names they are keyed by, reach a model only at Full access.
  Pausing changes the page's timing and the page can observe it: a stopped
  main thread, slower code and an attached debugger are all detectable, and
  hiding that is a non-goal. Every same-process document of the renderer,
  the parent page and sibling frames included, stops with the selected one.
  The interface labels it wherever the researcher is: the title bar says
  **Pausing debugger on** for such a session, the state's own **Debugger
  active (detectable)** once a document is selected, and **Page paused
  (detectable)** while a page is stopped, and every state read and action
  result carries the same notice for HTTP and MCP clients. A pause ends on
  resume, a step, a released lease or the browser's own lease of at most 60
  seconds; an authorization ends on navigation, release, replacement, a lost
  renderer connection or five minutes without a command. Quiet mode is
  unchanged by the experiment: while it is on, as it is by default, the
  page's own `debugger;` never pauses; it pauses only in a session that also
  turns **Ignore debugger statements** off (`REB_NATIVE_QUIET_MODE=0`). The
  commands are the project's own socket to an in-process inspector session,
  not the Chrome DevTools Protocol, and no remote debugging port is opened.
  What the browser half does, and what it can and cannot confine, is written
  in [Native debugger pause v1](protocol/native-debugger-pause-v1.md) and
  [Native debugger v1](docs/product/native-debugger-v1.md).
- Complete recording is an experiment, never a default. It keeps every
  request and response body, request stacks and every Wasm record, and lets
  the page wait for room instead of dropping a record, so the page runs much
  slower, a script can notice that, and a busy page can fill the disk. It is
  for a target the researcher owns or is authorized to test, never for passive
  observation of public pages. An agent with Full access can turn it on for a
  session it starts. It is off unless one session turns it on by an
  explicit, visible action: **Complete recording (experiment)** in the start
  panel's Advanced options, which applies to that one session and is never
  saved or read from the app's environment, `REB_COMPLETE_RECORDING=1` for
  `make live`, or `complete_recording` for an agent's `start_live_session` or
  `reb-api session start`, which never inherit it from their environment. The
  title bar says **Complete recording** while such a session runs, and
  `get_session_context` reports it. A browser without the recorder refuses the
  start. The label says what was asked for; only the stored evidence says
  whether anything was lost.
- An agent starts, drives and ends a live capture session only through the
  session tools: `start_live_session` or `reb-api session start`,
  `session_action` with `open_url` or `end`, and the browser tools
  `get_browser_tabs`, `get_browser_snapshot`, `get_browser_screenshot` and
  `browser_action`. They stay hidden until the
  researcher runs the MCP server with `--allow-effects` and
  `--allow-session-start`. Those flags are not authorization. The researcher
  still names the authorized target, or the public pages for passive
  observation, and the agent opens only those URLs.
  An agent-started session is an ordinary visibly labeled capture session with
  the app's capture defaults and no time limit unless `duration_seconds` sets
  one. Agent sessions share one persistent agent research profile, separate
  from the app's, so an agent's sign-in carries over to its next session;
  `fresh_profile` starts one signed out. Through MCP, `session_action` acts
  only on a session that connection started, never on the researcher's own
  session. `open_url`
  reaches only that session's capture browser, only while its capture broker
  runs, and never through page JavaScript. A running broker does not prove the
  browser records, so `open_url` reports `capture_observed`; when it is false
  the page was not recorded and the agent ends the session. Its sessions keep
  request content, Canvas images and, with named sites, invocation value
  digests by default, as the app's do, so the researcher grants Full access
  (or session start) only when the authorization covers that content; an
  agent sets an option false when the question does not need it. The start
  result, the first line of its launch log and the session context name every
  such switch the session runs with.
  An agent may supply guest adapter or dispatch-site files it wrote for the
  authorized target; they only select what is sampled. Agent sessions do not
  use the macOS Keychain; do not sign in with real credentials unless the
  authorization covers it.
- Agents can click, type, press keys and scroll in their own session's page
  with `session_action` input actions. These send real macOS input events,
  which pages cannot tell from a person's, so use them only where the
  authorization covers interacting with the target. They need Accessibility
  granted to the app that started the session, bring the capture browser to
  the front and move the real pointer; do not use the Mac while an agent sends
  input. The last question before a click or a scroll is what lies under the
  pointer, and it is sent only when that is the capture browser's page (and the
  named control). The last question before each key is where the keyboard focus
  is, and it is sent only when that is inside the page; Escape is the one key
  that may go elsewhere in the capture browser, as said below. There is no
  right click. So input never reaches the address bar, DevTools or another
  application, and no box of the browser's own but through Escape. macOS answers
  each question a moment before the event, so what a page changes within that
  moment cannot be seen. A dialog that would take the input refuses it. No
  event presses or carries a modifier key, every key and
  button is let go when an action ends or fails, and a modifier an action is
  found to have turned on is released, so nothing stays down on the Mac. An
  option of an open select is chosen through accessibility. `list_inputs` reads
  control names, which are page text; it does not read field values, though a
  name can include label text that embeds one. No DevTools protocol or page JavaScript is involved.
  `browser_action` `click`, `type`, `press` and `scroll` are the same input
  under the same checks, and `hover` moves the pointer there and presses
  nothing. A ref names an element of the latest `get_browser_snapshot`, as it
  was read there. When the page has kept the element and made another control of
  it, with another role, name or address, the ref is refused, and so it is when
  several controls read alike, as in the rows of a list, and what stood beside
  this one and told it from the others has changed. Both are asked again right
  before the button goes down, before the first key and before an option is
  chosen. Once the page has made the element anew, another one stands for it
  only when it has the same role, name and place, stands among the same things,
  and has no ref of its own, and the result says so. In every other case the ref
  is refused. A control inside the named one gets no click meant for that.
- The browser tools touch browser UI in exactly these ways, each on an
  element the capture browser exposes for people, in a window of the
  process that holds this session's profile, and only with Accessibility:
  - `switch_tab` presses one tab of the window's tab strip, the tab group
    outside every web page, so a page's own tab widgets are never taken for
    browser tabs; if the press is ignored it marks that tab selected. For a
    tab in another window of the capture browser, or for a popup window, which
    has no tab strip, it brings that window to the front with the window's own
    raise action. It only changes which page is shown.
  - `close_tab`, and `navigate` for the tab it replaces, press that tab's own
    close button, and for a popup window the close button of that window,
    never a shortcut whose target depends on focus. To show a background
    tab's button, `close_tab` selects that tab for a moment and then selects
    the tab that was active again. The last tab is never closed, so a window
    and its capture stay.
  - `back`, `forward` and `reload` press the menu item whose key equivalent
    is Command-[, Command-] or Command-R, matched by that key equivalent and
    never by its localized title, so a different item cannot be pressed and
    Shift-Command-R never matches. The capture browser is brought to the
    front first, as for input, so they act on its active tab.
  - `answer_dialog` presses the OK or Cancel button of the alert, confirm,
    prompt or beforeunload dialog the page has open, matched by the dialog's
    structure and the page's own address in its title. The browser's own
    dialogs are named and never accepted. With `accept` false it cancels the
    ones that keep input from the page: the question where to save a download
    or which file to pick, the print preview and a sign-in, through their own
    Cancel button or Escape. A permission request is never answered.
  - `press` with Escape goes to whatever has the keyboard focus in the capture
    browser, so it can also close a box of the browser's own, such as the
    question where to save a download, leave the full screen and stop a load.
    It is refused while the focus is in a permission request, where it would
    count as an answer, and under a dialog of the page's, which `answer_dialog`
    is for. No other key can be sent outside the page.
  - `navigate` and `new_tab` hand one HTTP(S) URL without credentials to the
    running capture browser through the same relay as `open_url`. Nothing
    types into the address bar or any other browser field, so no free text
    reaches browser UI but the answer to the page's own prompt, and no other
    scheme opens.

  These are safe for the same reasons as input: they reach only this
  session's capture browser, use no DevTools protocol, extension or page
  JavaScript, share the machine-wide input lock, and are refused while
  capture is stopped, so driving the browser always leaves evidence. Each
  result names the store position before the action (`events_after`).
  Reading tabs, a snapshot or a screenshot sends no input. Tab titles, the
  active page's URL, link targets and control names are page text returned
  wherever the tools are listed, as with `list_inputs`, and so are the `id`
  and the classes of a control without a name (`dom_id`, `dom_class`).
  Headings, text runs, image descriptions, the picture in a control without a
  name (`image`), field values, what a page says in a dialog and the answer its
  prompt proposes (`page_text`), and screenshots are captured content, returned
  only at Full access (`--allow-content`).
  Password field values are never read. A screenshot captures only the page
  rectangle of the capture browser's own window, never other windows, the
  desktop or browser chrome, is never written to disk, and needs Screen
  Recording granted to the app that started the session.
- A file a page sends to a session with a fresh profile is written to
  `downloads` in that session's folder without a question and is never opened;
  every other profile keeps its owner's setting.
- Run mutable tools in a disposable experiment context by default. Experiments
  do not read or modify baseline tabs, production cookies, storage, or
  credentials. Never execute extracted code automatically or as a side effect
  of analysis.
- Two paths execute captured code, and no other may: the offline Wasm runner
  (`run_wasm_function`) and the recording replay described after it. The runner
  runs one function of a captured module only on an explicit
  researcher or agent request that sets `confirm_offline_execution`. It runs
  offline, in the pure `wasmi` interpreter (no JIT) inside the local backend,
  under a fuel limit, one total limit on the memory of all its memories, one
  total limit on the elements of all its tables, a call-depth limit and a
  wall-clock deadline. A module with more memories, tables, constant
  expression operators or element segment items than the runner's fixed
  bounds is refused or stopped before any of its code runs. Compiling and
  instantiating a module cannot be interrupted; those bounds and the 16 MiB
  module cap limit them, and compiling can hold about 30 times the module's
  size in memory. Every import is a stub that returns only values
  the request supplies, or traps, so the module reaches no filesystem, network,
  clock, randomness, browser, page or other host state. Nothing runs it
  automatically, from analysis, or on a schedule. A run is a derived experiment
  record, never captured evidence.
- Running captured code is a content read. Everything a run reports can
  disclose values the code computed: its results and memory bytes, and also
  its outcome, trap kind, fuel used, import call count and arguments, memory
  growth, timing, and the answer to repeated expectations. No subset of a run's
  record is safe to show below Full access. So an agent can run captured code,
  or read stored runs (`get_wasm_runs`) and the memory they read
  (`get_wasm_run_memory`), only at Full access (`--permission full`, which
  sets `--allow-content`), and running also needs `--allow-effects` and
  `confirm_offline_execution`. At Read only, Ask for actions and Auto-approve
  actions none of these tools is listed, and a call is refused before anything
  is sent.
- The recording replay (`tools/replay-recording.py`, which starts `reb-replay`)
  runs the code of the threads of a complete or a light recording again, offline
  and one after the other, to observe that same run: the steps it took, and the
  values the researcher's recipe names, or all that the dispatcher it names can reach.

  Rules the researcher follows. No program checks them.
  - Replay only a session on a target you own or are authorized to test, never
    one of passive observation of public pages.
  - It is not a way to get new output from a target's code: do not alter a
    recording, a description of the global or the program to make tokens,
    signatures, requests or any other result the recorded run did not make.
  - Start `reb-replay` through the launcher only. The program takes nothing away
    from itself: it refuses to replay without `--isolated-by-launcher yes`, which
    anyone who starts it by hand can type.
  - An agent may start a replay or read its files only when the researcher gave
    it Full access. The API reads a replay (`replay`) at the levels it reads a
    recording at: counts and places at every level, source text only at Full
    access.

  What the launcher does (not the program):
  - It runs only with `--confirm-offline-execution`. It takes `--session`,
    `--program`, `--stream`, `--global`, `--worker-global`, `--values`,
    `--v8-flags`, `--seconds`, `--owner-pid` and `--discard-failed`, and hands the
    recorded code no environment and no input.
  - It takes the network away, and runs nothing where it cannot. On macOS the
    sandbox also lets the program read only itself, the two files of V8's data
    beside it, the recording, its own output folder and the system's libraries,
    write only that folder, and signal only itself. On Linux only the network is taken away: the
    program can read, write and signal whatever the user can, and the launcher
    says so.
  - It puts each run in a new folder of the session's `recording-replays/`,
    user-only, beside the recording and never in it.
  - It ends a run after an hour (`--seconds`), and when less than 4 GiB of disk is
    free. The memory of the program has no limit but V8's own.

  What the values come from. An outside input the code asks for is answered from
  the recording, and the run ends where it leaves the recording or asks for
  something the recording does not hold. The global object, with the values its
  properties hold, comes from the `--global` description, which is of a browser
  the researcher ran and not of the recorded page. A buffer the recorder could
  not watch (`buffers_with_unrecorded_writes` in `replay.json`) can hold another
  value than the page saw, with every word matching.

  What it writes is a derived record, never captured evidence. It is as sensitive
  as the recording, goes with it on `capture clear` and is never in an evidence
  package. One API operation and MCP tool starts a replay, `vm_state_action`
  (the VM workspace's "Find the VMs" button), which runs it through this launcher to
  read [what a guest VM held](docs/product/vm-states-v1.md). It refuses a request
  without `confirm_offline_execution: true` before it reads anything, refuses a
  session that has not ended, and through `reb-api mcp` is listed only at Full access,
  as every read of those states is. Nothing starts a replay from analysis or on a
  schedule.

- The native Console defaults to a separate disposable browser profile. Explicit
  Live capture mode additionally requires a specifically selected native document
  and confirmation that commands can mutate that live document before the first
  mutable command. Commands are pinned to its native document generation and
  capture binding. Navigation, replacement, or lost ownership clears authorization
  and requires explicit reselection or reconnection. Never select an execution
  target by URL, remap automatically, retry a command, or fall back to a disposable
  browser without an explicit mode change. The console
  cannot set breakpoints, step, or inspect paused frames; those
  belong to the pausing debugger commands above, never to a console command. Expressions and
  primitive results may contain sensitive values; they stay in ephemeral
  panel memory and are not automatically captured, redacted, logged,
  exported, or added to evidence. Clear output before sharing the interface.
  Commands require an explicit document selection and are never automatically
  retried. See [Native Console v2](protocol/native-console-v2.md) and
  [v4](protocol/native-console-v4.md) for these limits.

- Document-start Console scripts are a separate, separately armed experiment and
  a deliberate exception to the explicit-document rule above, not a loophole in
  it. An armed snippet runs automatically in every **new** document that matches
  a declared rule, so the declaration itself is the authorization boundary. A
  rule names one exact serialized origin, exactly one frame kind, and an optional
  literal path prefix. There is no pattern, wildcard, host suffix, URL guessing,
  automatic remapping, or retroactive injection into documents that were already
  open. Arming requires a rebuilt browser, an explicit browser-session switch,
  and a separate confirmed action; a live capture additionally requires the
  existing selected-document live opt-in, and nothing is relaunched to obtain any
  of them. The packaged app grants that browser-session permission to every live
  capture it starts, and the Console header shows it, reading "Doc-start:
  permitted" before any Console connection; an explicit
  `REB_CONSOLE_DOCUMENT_START=0` opts out. The permission arms
  nothing: the declared rule, armed by that separate confirmed action, remains
  the authorization boundary, and nothing runs until a rule is armed. A browser
  built without the experiment ignores the switch and the Console reports it
  unavailable. The standalone `make live` launcher and the disposable Console
  grant it only when asked, and agent-started sessions (`reb-api session start`,
  MCP `start_live_session`) receive it only when the start request names it
  (`document_start: true`), never inherited. An agent arms a rule only through
  the same live Console connection to a selected document and the same
  confirmed action. Clearing the set, disconnecting or ending the session
  removes the scripts and their output, and removing one script stops it; when the browser cannot confirm a removal,
  the Console reports it unconfirmed instead of idle. Snippet output is ephemeral
  page-JavaScript observation with provenance `console-document-start-script`: it
  is never native evidence, never correlated, and never exported automatically. A
  snippet runs in the page main world, so log only argument kinds, lengths,
  counts and digests, never raw strings, tokens, cookies, credentials or bodies.
  See [Native Console v3](protocol/native-console-v3.md) for these limits.

## Local operation and evidence

- Keep control and evidence traffic on `localhost` or another user-only local
  transport. Keep the unauthenticated research HTTP API bound to loopback; do
  not expose it on a network interface. Remote access requires real
  authentication and authorization and an explicitly approved threat-model
  change.
- Socket transports use user-only permissions and authenticate local clients
  before enforcing session scope.
- Keep evidence on the machine in the local session store. Never upload it
  automatically.
- Keep captured evidence and credentials out of commits, logs, and shared
  artifacts.
- Data sharing, in the app's Settings window, governs the in-app agent and
  future app integrations, the paths by which the app itself sends captured
  data to a model provider. It is off by default. While it is off for a
  session, the in-app agent sends nothing that session captured to a model
  provider: it cannot be turned on, and the native app refuses enabling it,
  model requests, CLI turns, model lists, CLI sign-in checks, sign-in and tool
  calls. It is saved only from Settings (`settings-v1.json`, user-only,
  holding nothing else), with no environment variable or start-panel option.
  Each session takes the saved setting when it starts. Turning it on applies
  from the next session. Turning it off applies at once: a model request past
  the check but not yet sent never starts, a stream in flight is closed, a
  ChatGPT sign-in waiting in the browser ends, CLI checks and a CLI with every
  process it started are killed, a Grok session still being set up is never
  started, and the agent turns off.
  While the session on screen shares, its titlebar says **Data sharing on**.
  Data sharing on is not consent to send anything by itself: it only makes the
  agent's per-session consent below possible. It does not govern a coding
  agent the researcher connects through `scripts/reb-api-mcp.sh`: `reb-api
  mcp` keeps its own per-connection opt-in, `--permission` or
  `--allow-content`, as described below, and Settings and the agent dock say
  so beside the switch and in the notice.
- The in-app agent is off by default and is turned on per session by an
  explicit researcher action, after a disclosure of what leaves the machine
  and a choice of one of four permission levels: Read only (the default), Ask
  for actions, Auto-approve actions and Full access. Below Full access, the
  question, researcher-pinned excerpts and the structural results of the tools
  the model calls (identifiers, counts, names, URLs and hosts; no source,
  bytecode, disassembly, request or response bodies, header or cookie values or
  page text) go to the selected model provider. Names a page chose and URLs of
  up to 160 characters, query included, are among those results and can hold a
  secret. A complete recording also gives the order in which an interpreter ran
  its opcodes, without their operands or places in its bytecode. A script the
  agent runs in the page (Ask for actions and above) can
  put page data into one, so read a script before allowing it. Read only
  offers only read-only tools. Ask for actions runs each effectful tool only
  after the researcher's **Allow once**; Auto-approve actions runs them without
  asking. Every tool call and its full result is shown in the transcript at
  every level. Provider keys stay in the macOS Keychain and are added by the
  native app; the web view never holds one.
- Full access also lets the model read captured content through its tools and
  start, drive and end its own visibly labeled live sessions. At this level
  source, Wasm bytes and disassembly, VM bytecode, request and response bodies,
  the researcher's Collection and Analyst drafts, local store paths and every
  other content field of a tool result go to the provider. Choose it only when
  the target's authorization and the provider's terms allow that data to leave
  the machine. That includes cookie values, received `Set-Cookie` lines and
  credential header values such as `Authorization` from the request header and
  cookie reads, and the header blocks and cookie lists the text reads and
  search return, so a model can rebuild a request or study a signing scheme.
  Below Full access every header and cookie value is withheld, and no tool lets
  the model ask for one. Script the agent evaluates in a connected document at
  Full access returns whatever that page can read, such as `document.cookie`;
  below it the result is withheld. The agent's own sessions capture what the
  researcher's do, request content and Canvas images included; Full access is
  the one consent for that, and its warning says so. Consent in the agent dock
  turns a level on: it shows what leaves the machine for that level, with the
  warning for Auto-approve actions and Full access, beside a button that names
  the level, and there is no other confirmation. The native app accepts only a
  known level, then holds the level and enforces it: it decides every tool
  call by the running level for every provider and CLI, saves the level last
  turned on or lowered to for the next consent (which still asks, starting
  from it), shows the running level on the dock button, and lowers the level
  at once from the dock menu; raising it goes back through consent. No level
  authorizes a target, widens session scope or exempts the agent from this
  policy.
- `reb-api mcp --permission read-only|ask|auto|full` applies the same levels to
  a local coding agent connected through `scripts/reb-api-mcp.sh`. `full` (or
  `--allow-content`) sends captured content to that client's model provider in
  the same way; a connection with neither withholds it, whatever other flags it
  has. `full` is the same one consent for what the sessions it starts capture;
  `--allow-sensitive-capture` from an older configuration is accepted
  and ignored.
- Researcher names and comments for Wasm functions are joined into the Wasm
  reads as `analyst_name` and `analyst_comment` at every level, like
  identifiers, so they go to the provider with the structural results. They
  are text a researcher or an agent wrote; never put a captured value in one.
  As a best-effort second line, a write is refused when its text looks like a
  JSON web token, a bearer or basic credential, a cookie or authorization
  header with a value, or a long run of encoded data. It does not catch a
  short or word-like secret, a bare key or identifier without such a label, a
  value split up, or one retold in words. Request, source and VM
  handler names are not joined into any read. See
  [Wasm annotations](protocol/wasm-annotations-v1.md).
- The agent can instead use the researcher's own subscription. A ChatGPT
  subscription signs in through OpenAI token sharing in the researcher's
  browser; its tokens and client registration stay in the macOS Keychain and
  are added by the native app only to the fixed Responses and model-list
  endpoints. Claude and Grok subscriptions run the researcher's own installed
  and signed-in CLI, for their own local use. Origin Trace never reads the
  CLI's credentials. It starts the CLI with only the reb-api tool server and no
  built-in tools, user settings, hooks, memory or other MCP servers, refuses
  any other tool the CLI asks to run, and ends the CLI when the agent is
  switched off. On these paths the data the chosen level allows goes to that
  vendor under the terms of the researcher's plan, and the
  vendor's CLI may keep its own local record of the session (Grok under
  `~/.grok/sessions`).

## Enforcement status

This policy states the project rules; it does not claim that REB verifies a
researcher's authorization. The following implementation points enforce parts
of the data-handling policy:

| Boundary | Enforcement point |
| --- | --- |
| Sensitive artifact rejection without an enabled session | `src/evidence/artifact.cpp` |
| Loopback-only research API trust check | [`config.rs`](apps/origin-trace-backend/src/config.rs) and `App::trusted` in [`app/http.rs`](apps/origin-trace-backend/src/app/http.rs) |
| Artifact receiver `--allow-sensitive` gate | `services/artifact-receiver/main.cpp` |
| Request path and body gate (`--reb-capture-request-content`) | Brave overlay `native_probe_socket_client.cc` and `native_network_capture_sink.cc`; receiver `--allow-sensitive` |
| Compiled script source opt-in (`--reb-capture-request-content`) | Brave overlay renderer `native_probe_sink.cc` and browser `native_artifact_capture_sink.cc`, which refuses the text outside content capture |
| Canvas image opt-in | Brave overlay renderer `native_probe_sink.cc` and browser `native_artifact_capture_sink.cc`, which refuses an image the session did not opt in to |
| Capture category mask and session expiration | `protocol/README.md`, native probes; the broker applies both again in `EventBroker::IngestAt` ([`event_broker.cpp`](src/evidence/event_broker.cpp)). A `capture_stream_end` record is exempt from both, because it accounts for what the session recorded and observes nothing a mask or a deadline could withhold. An ordinary record is judged by its own time, not its arrival, and is expired only when it was made at least 5 seconds past the deadline (`SessionPolicy::IsExpiredRecord`); a record made before the deadline that arrives after it is stored. Both clocks are the machine's monotonic clock, which differ by the time the machine slept on macOS, so the browser's own deadline is the limit and the broker's is a second check ([`capture-completeness-v1.md`](protocol/capture-completeness-v1.md#how-the-broker-ends-a-connected-session)) |
| Agent-started sessions take the app's capture defaults from the start request alone, never inherited, and a named false keeps a switch off | `StartOptions::resolve` in [`session_launch/options.rs`](apps/origin-trace-backend/src/session_launch/options.rs) |
| JavaScript invocation value digests opt-in | The live launcher's [`options.sh`](scripts/live-session/options.sh) (the default and the armed-sites requirement) and [`browser.sh`](scripts/live-session/browser.sh) (the Brave switch), the overlay's `native_probe_session.cc`, and the renderer sink, which refuses a digest without it |
| App-started Metadata content switches, digest default and agent-session exclusion | `LiveCaptureContent.resolve` and `LiveSessionCoordinator.captureDefaults` (Metadata turns request content, Canvas images and digests off; digests by default in Content mode with saved sites only, where an explicit value wins) `session_launch.rs` (agent sessions remove an inherited site file and digest switch) and [`session_launch/session_files.rs`](apps/origin-trace-backend/src/session_launch/session_files.rs) (they arm only named sites from a private copy) |
| Data sharing off: no in-app agent, provider request, CLI turn, model list, CLI sign-in check, sign-in or tool call for the session, and none of them still running once it is taken away (`reb-api mcp` clients keep their own flags) | `SessionSharing` in [`Preferences.swift`](apps/research-ui/macos/Preferences.swift), taken when a session starts and taken away at once by Settings; `requireSharing`, `sharingTicket`, `probe`, `sharingChanged` and `status` in [`AgentBridge.swift`](apps/research-ui/macos/AgentBridge.swift); the ticket in `AgentProviderProxy` ([`AgentProviderProxy.swift`](apps/research-ui/macos/AgentProviderProxy.swift)); checked by [`check-agent-sharing.swift`](tools/check-agent-sharing.swift) |
| In-app agent permission level and per-call decision for the LangGraph and CLI loops | `AgentPermission.requested` (the level consent sends) and `AgentToolGate` in [`AgentCore.swift`](apps/research-ui/macos/AgentCore.swift), held by `enable` and changed only by `lowerPermission` in [`AgentBridge.swift`](apps/research-ui/macos/AgentBridge.swift), which alone save a level (`AgentPreferences`) |
| Tool server content, effect and session-start gates (`--permission`, `--allow-content`, `--allow-session-start`) | The dispatch and serve gates in [`mcp.rs`](apps/origin-trace-backend/src/bin/reb_api/mcp.rs), `admitted` and `Admission::for_level` in [`mcp/admission.rs`](apps/origin-trace-backend/src/bin/reb_api/mcp/admission.rs), the `tools/list` filter `listed_tools` in [`mcp/listing.rs`](apps/origin-trace-backend/src/bin/reb_api/mcp/listing.rs), the call-time check in `call_tool` in [`mcp/call.rs`](apps/origin-trace-backend/src/bin/reb_api/mcp/call.rs), and `--allow-session-start` requiring `--allow-effects` in [`cli.rs`](apps/origin-trace-backend/src/bin/reb_api/cli.rs) |
| Captured content only with `--allow-content`, in any form and from every tool | The `x-reb-content` marks and `x-reb-mcp.withheld_content` in [`openapi.json`](protocol/openapi.json), applied by `Boundary` in [`mcp/content.rs`](apps/origin-trace-backend/src/bin/reb_api/mcp/content.rs); the refusals for an analyst run's selected artifact and a `compare_float32` artifact in [`mcp/call.rs`](apps/origin-trace-backend/src/bin/reb_api/mcp/call.rs); checked by [`content_boundary.rs`](apps/origin-trace-backend/tests/mcp_stdio/content_boundary.rs), which calls every tool against planted secrets |
| Credential header values, cookie values, and header blocks and cookie lists in the text reads and search, only at Full access | `x-reb-mcp.credential_values` in [`openapi.json`](protocol/openapi.json), applied by `hidden_parameters` in [`mcp/content.rs`](apps/origin-trace-backend/src/bin/reb_api/mcp/content.rs); `Credentials` in [`request_headers.rs`](apps/origin-trace-backend/src/request_headers.rs) and `WITHHELD_KINDS` in [`artifact_text.rs`](apps/origin-trace-backend/src/artifact_text.rs) withhold them otherwise |
| Browser tools only on the agent's own session; page text and screenshots only at Full access | `x-reb-mcp.session_start`, `content_reads`, `page_text` and `image_results` in [`openapi.json`](protocol/openapi.json), applied by `hidden_parameters` in [`mcp/content.rs`](apps/origin-trace-backend/src/bin/reb_api/mcp/content.rs) and `project_image` in [`mcp/results.rs`](apps/origin-trace-backend/src/bin/reb_api/mcp/results.rs); `AgentToolGate.fullOnly` in [`AgentCore.swift`](apps/research-ui/macos/AgentCore.swift); `PageRequest` and `render_page` in [`browser_page/snapshot.rs`](apps/origin-trace-backend/src/browser_page/snapshot.rs) |
| Browser UI actions limited to selecting a tab or bringing a popup window to the front, their own close buttons, the Back, Forward and Reload menu items, the buttons of a page's own dialog, cancelling a box of the browser's own and the URL relay | `parse_action` in [`browser_page/actions.rs`](apps/origin-trace-backend/src/browser_page/actions.rs), `read_window` and `close_button` in [`browser_page/tabs.rs`](apps/origin-trace-backend/src/browser_page/tabs.rs), `menu_item` in [`browser_page/menu.rs`](apps/origin-trace-backend/src/browser_page/menu.rs), `read_dialog` in [`browser_page/dialog.rs`](apps/origin-trace-backend/src/browser_page/dialog.rs); `answer_dialog` in [`native_input/mac/dialog.rs`](apps/origin-trace-backend/src/native_input/mac/dialog.rs); `switch_tab`, `close_tab`, `history` and `opened` in [`native_input.rs`](apps/origin-trace-backend/src/native_input.rs) and [`native_input/mac/tabs.rs`](apps/origin-trace-backend/src/native_input/mac/tabs.rs); `LiveBrowser::browser_action` in [`live_browser.rs`](apps/origin-trace-backend/src/live_browser.rs), which refuses while capture is stopped |
| Agent input sent only where the last look said it goes, and none under a dialog that takes it | `Scene::key` and `refuse_under_dialog` in [`native_input/steps.rs`](apps/origin-trace-backend/src/native_input/steps.rs), `ready_on` in [`native_input/steps/aim.rs`](apps/origin-trace-backend/src/native_input/steps/aim.rs), `escape_action` in [`native_input/steps/input.rs`](apps/origin-trace-backend/src/native_input/steps/input.rs); checked by [`native_input/steps/tests.rs`](apps/origin-trace-backend/src/native_input/steps/tests.rs), which changes the page before every question they ask |
| A ref never given another control | For an element the page kept, `reads_now` in [`browser_page/snapshot.rs`](apps/origin-trace-backend/src/browser_page/snapshot.rs) and `tells_apart` in [`browser_page/again.rs`](apps/origin-trace-backend/src/browser_page/again.rs), asked by [`native_input/steps/living.rs`](apps/origin-trace-backend/src/native_input/steps/living.rs); for one it made anew, `again` in `browser_page/again.rs`; for a control inside another, `reach` in [`native_input/steps/label.rs`](apps/origin-trace-backend/src/native_input/steps/label.rs) |
| No modifier in agent input, and no key or button left down | `Hands` in [`native_input/hands.rs`](apps/origin-trace-backend/src/native_input/hands.rs) |
| Screenshot cropped to the capture browser's page, bounded and never stored | `capture` in [`native_screen.rs`](apps/origin-trace-backend/src/native_screen.rs) |
| Message task origins bounded before they are read and validated before use | `CloneableMessage` traits and `ShallowClone` in Chromium patch `0047-carry-message-task-origins.patch`, then `DecodeNativeTaskOrigin` in the overlay's `common/native_request_stack.h` |
| Origin allowlisting | Not implemented; the native event envelope lacks trustworthy origin identity |

## Related documents

- [`AGENTS.md`](AGENTS.md) is the coding-agent operating contract.
- [`CONTRIBUTING.md`](CONTRIBUTING.md) describes the repository workflow.
- [`docs/README.md`](docs/README.md) is the documentation index.
- [`protocol/README.md`](protocol/README.md) owns the transport contracts that
  implement the capture boundaries above.
