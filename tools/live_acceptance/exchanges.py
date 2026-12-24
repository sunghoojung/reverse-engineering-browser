"""Exchanges the capture left out or told wrongly, each beside what the server saw."""

from __future__ import annotations

from live_acceptance.evidence import find_rows, per_request
from live_acceptance.fixture import Fixture, Request, Response, cors, html_response, preflight, redirect, text_response
from live_acceptance.headers import block_headers, check_hop
from live_acceptance.pages import document
from live_acceptance.run import Options, Run

ISSUE = "exchanges"
NAME = "exchanges"
# The path of each cross-origin case, the status of its preflight, and the net
# error the browser ends it with: a preflight may not be redirected
# (ERR_INVALID_REDIRECT), and nothing is asked for where the redirect goes.
PREFLIGHTS = (("/exchanges/cors/allowed", 204, None), ("/exchanges/cors/refused", 403, None),
              ("/exchanges/cors/redirected", 302, -303))
SHARED = "/exchanges/cors/shared"


def preflights_page(other: str) -> str:
    return document("CORS preflights", f"""<script>
const ask = path => fetch('{other}' + path, {{method: 'PUT', headers: {{'X-Reb-Ask': 'one'}}, body: 'ask'}})
  .then(response => response.text(), () => 'refused');
REB.run('exchanges:preflights', async () => {{
  const answers = [];
  // The second is answered from the browser's own store of the first one's preflight.
  for (const path of ['allowed', 'allowed', 'refused', 'redirected']) answers.push(await ask('/exchanges/cors/' + path + '?r=1'));
  const worker = new SharedWorker('/exchanges/shared.js?other=' + encodeURIComponent('{other}'));
  answers.push(await new Promise(resolve => {{ worker.port.onmessage = event => resolve(event.data); worker.port.start(); }}));
  return answers;
}});
</script>""")


SHARED_WORKER = """const other = new URL(location.href).searchParams.get('other');
onconnect = event => {
  const port = event.ports[0];
  fetch(other + '/exchanges/cors/shared?r=1', {headers: {'X-Reb-Ask': 'shared'}})
    .then(response => response.text(), () => 'refused').then(answer => port.postMessage(answer));
};
"""


# What the service worker makes, by path: a string, a Blob and a stream, and a script.
MADE = {"/exchanges/worker/text": b"text a worker made\n", "/exchanges/worker/blob": b"a blob a worker made\n",
        "/exchanges/worker/stream": b"first second third"}
MADE_SCRIPT = b"globalThis.madeByWorker = 'ran';\n"
PASSED = b"the server's text, passed on\n"
MADE_STATUS = 203

SERVICE_WORKER = f"""const MADE = {{status: {MADE_STATUS}, headers: {{'Content-Type': 'text/plain', 'X-Made-By': 'worker'}}}};
self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', event => event.waitUntil(clients.claim()));
self.addEventListener('fetch', event => {{
  const answers = {{
    '/exchanges/worker/text': () => new Response({MADE["/exchanges/worker/text"].decode()!r}, MADE),
    '/exchanges/worker/blob': () => new Response(new Blob([{MADE["/exchanges/worker/blob"].decode()!r}]), MADE),
    '/exchanges/worker/stream': () => new Response(new ReadableStream({{async start(stream) {{
      for (const part of ['first ', 'second ', 'third']) {{
        stream.enqueue(new TextEncoder().encode(part));
        await new Promise(resolve => setTimeout(resolve, 50));
      }}
      stream.close();
    }}}}), MADE),
    '/exchanges/worker/made.js': () => new Response({MADE_SCRIPT.decode()!r}, {{headers: {{'Content-Type': 'text/javascript'}}}}),
    '/exchanges/worker/passed': () => fetch(event.request),
  }};
  const answer = answers[new URL(event.request.url).pathname];
  if (answer) event.respondWith(answer());
}});
"""
WORKER_PAGE = document("a page its service worker answers", """<script>
REB.run('exchanges:worker', async () => {
  await navigator.serviceWorker.register('/exchanges/worker/sw.js', {scope: '/exchanges/worker/'});
  await navigator.serviceWorker.ready;
  if (!navigator.serviceWorker.controller) {
    await new Promise(resolve => navigator.serviceWorker.addEventListener('controllerchange', resolve, {once: true}));
  }
  const answers = {};
  for (const name of ['text', 'blob', 'stream', 'passed']) {
    answers[name] = await fetch('/exchanges/worker/' + name + '?r=1').then(response => response.text());
  }
  const script = document.createElement('script');
  script.src = '/exchanges/worker/made.js?r=1';
  await new Promise((resolve, reject) => { script.onload = resolve; script.onerror = reject; document.body.append(script); });
  answers.script = globalThis.madeByWorker;
  return answers;
});
</script>""")


def _held(request: Request) -> Response:
    """A preflight answer the browser may use again for ten minutes."""
    answer = preflight(request)
    return Response(answer.status, [(name, "600" if name == "Access-Control-Max-Age" else value)
                                    for name, value in answer.headers])


def install(fx: Fixture, _options: Options) -> None:
    fx.route("/exchanges/index.html", lambda _r: html_response(preflights_page(fx.cross_site_origin)))
    fx.script("/exchanges/shared.js", SHARED_WORKER)
    for path in [*(path for path, _, _ in PREFLIGHTS), SHARED]:
        fx.route(path, lambda request: text_response("answered", "text/plain", cors(request)))
    fx.preflight("/exchanges/cors/allowed", _held)
    fx.preflight("/exchanges/cors/refused", lambda _r: Response(403, [("X-Reb-Refused", "yes")]))
    fx.preflight("/exchanges/cors/redirected", lambda request: redirect("/exchanges/cors/allowed?r=9", 302, cors(request)))
    fx.page("/exchanges/worker/index.html", WORKER_PAGE)
    fx.script("/exchanges/worker/sw.js", SERVICE_WORKER)
    fx.route("/exchanges/worker/passed", lambda _r: text_response(PASSED.decode(), "text/plain"))


def drive(run: Run) -> None:
    run.open("/exchanges/index.html")
    run.open("/exchanges/worker/index.html")
    run.wait(ISSUE, ["exchanges:preflights", "exchanges:worker"], 60)


def verify_preflights(run: Run) -> None:
    ok, answers = run.result("exchanges:preflights")
    want = ["answered", "answered", "refused", "refused", "answered"]
    problems = [] if ok and answers == want else [f"the page got {answers}, expected {want}"]
    rows = run.rows()
    for path, status, error in PREFLIGHTS:
        sent = [r for r in run.fixture.receipts(path) if r.request.method == "OPTIONS"]
        found = find_rows(rows, target=f"{path}?r=1", method="OPTIONS")
        if len(sent) != 1 or len(found) != 1:
            problems.append(f"{path}: {len(found)} rows, the server saw {len(sent)} preflights, expected one of each")
            continue
        row = found[0]
        if row["initiator"] != "preflight":
            problems.append(f"{path}: initiator {row['initiator']}")
        if row["status"] != status:
            problems.append(f"{path}: status {row['status']}, the server sent {status}")
        if error and (not row["failed"] or row["error_code"] != error or not row["unfollowed_redirect"]):
            problems.append(f"{path}: failed {row['failed']} with {row['error_code']}, redirect "
                            f"{row['unfollowed_redirect']}, expected {error} and a redirect that was not followed")
        asked = find_rows(rows, target=f"{path}?r=1", method="PUT")
        if not asked or (row.get("preflight_for") or {}).get("id") != asked[0]["id"]:
            problems.append(f"{path}: sent for {row.get('preflight_for')}, expected the page's PUT")
        elif [peer["id"] for peer in asked[0].get("preflights", [])] != [row["id"]]:
            problems.append(f"{path}: the page's PUT names {asked[0].get('preflights')}")
        hops = per_request(run.api, "/api/request-headers", row).get("hops", [])
        if len(hops) != 1:
            problems.append(f"{path}: {len(hops)} header hops, expected one")
        else:
            check_hop(run, path, hops[0], sent[0], problems)
    counted = {item["class"]: item["count"] for item in run.api.summary().get("exclusions", [])}
    if find_rows(rows, target=f"{SHARED}?r=1", method="OPTIONS") or counted.get("cors_preflight") != "1":
        problems.append(f"a shared worker's preflight: {counted.get('cors_preflight')} counted, expected 1 and no row")
    run.report.check(ISSUE, "CORS preflights", problems,
                     "each OPTIONS the server saw has a row with its headers and status, tied to the request it was "
                     "sent for; a repeat sent none; the shared worker's is counted")


def verify_worker_answers(run: Run) -> None:
    ok, answers = run.result("exchanges:worker")
    bodies = {**MADE, "/exchanges/worker/passed": PASSED}
    want = {**{path.rsplit("/", 1)[1]: body.decode() for path, body in bodies.items()}, "script": "ran"}
    problems = [] if ok and answers == want else [f"the page got {answers}, expected {want}"]
    for path, expected in bodies.items():
        # The worker's own fetch of the passed one is a row of its own.
        rows = [row for row in find_rows(run.rows(), target=f"{path}?r=1") if row["from_service_worker"]]
        if len(rows) != 1:
            problems.append(f"{path}: {len(rows)} rows a service worker answered, expected one")
            continue
        body = rows[0].get("response_body") or {}
        if body.get("case") != "captured" or run.api.content(body["artifact_id"]) != expected:
            problems.append(f"{path}: the body is {body.get('case')}, expected the bytes the page read")
        if path not in MADE:
            continue
        if run.fixture.receipts(path):
            problems.append(f"{path}: the server was asked, so the worker did not make the answer")
        if rows[0]["status"] != MADE_STATUS:
            problems.append(f"{path}: status {rows[0]['status']}, the worker made {MADE_STATUS}")
        blocks = [block for hop in per_request(run.api, "/api/request-headers", rows[0]).get("hops", [])
                  for block in hop.get("response", [])]
        headers = (block_headers(run, blocks[0])[0] or []) if blocks else []
        if ("x-made-by", "worker") not in [(name.lower(), value) for name, value in headers]:
            problems.append(f"{path}: the headers the worker set are not kept: {headers}")
    scripts = find_rows(run.rows(), target="/exchanges/worker/made.js?r=1")
    made = (scripts[0].get("response_body") or {}) if len(scripts) == 1 else {}
    creator = (made.get("response_started") or {}).get("sequence_number")
    texts = [run.api.content(source["artifact_id"]) for source in run.api.artifacts(kind="javascript")
             if creator and source.get("creator_event_id") == creator]
    if texts != [MADE_SCRIPT]:
        problems.append(f"the script the worker made: {len(scripts)} rows, case {made.get('case')}, "
                        f"{len(texts)} source artifacts, expected its text")
    causes = [cause.get("code") for cause in run.api.get("/api/session/completeness").get("causes") or []]
    if "worker_answers_not_recorded" in causes:
        problems.append("the verdict counts answers of service workers that no record holds")
    run.report.check(ISSUE, "service worker answers", problems,
                     "a string, a Blob, a stream and a script the worker made, and a fetch it passed on, are kept whole "
                     "with their headers on the page's rows")


def verify_lost_headers(run: Run) -> None:
    """The network service reports nothing of what a shared worker sends."""
    rows, problems = run.rows(), []
    shared = find_rows(rows, target=f"{SHARED}?r=1", method="GET")
    parts = {lost["part"]: lost["reason"] for row in shared for lost in row.get("headers_lost", [])}
    if len(shared) != 1 or parts != {"request_headers": "no_record", "sent_cookies": "no_record",
                                     "received_cookies": "no_record"}:
        problems.append(f"the shared worker's request: {len(shared)} rows that lost {parts}")
    for path, _, _ in PREFLIGHTS:
        for row in find_rows(rows, target=f"{path}?r=1"):
            if row.get("headers_lost") != []:
                problems.append(f"{row['method']} {path} lost {row.get('headers_lost')}")
    provenance = run.api.get("/api/cookie-provenance", session_id=run.session.session_id, name="any")
    coverage = provenance.get("list_coverage") or {}
    if coverage.get("complete") is not False or int(coverage.get("requests_without_lists") or 0) < 1:
        problems.append(f"a cookie's provenance says {coverage} of the lists")
    run.report.check(ISSUE, "headers that were lost", problems,
                     "the row of a request whose headers and cookies have no record says so, the page's own rows lost "
                     "none, and a cookie's provenance counts it")


def verify(run: Run) -> None:
    verify_preflights(run)
    verify_lost_headers(run)
    verify_worker_answers(run)
