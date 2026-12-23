"""Exchanges with no server, answers the browser kept from the page, and requests it never sent."""

from __future__ import annotations

from urllib.parse import quote

from live_acceptance.evidence import find_rows, per_request, request_stack
from live_acceptance.fixture import Fixture, Request, Response, html_response
from live_acceptance.headers import block_headers
from live_acceptance.pages import document
from live_acceptance.run import Options, Run

ISSUE = "exchanges"
NAME = "withheld"
# Both are longer than the 116 bytes a row keeps of a URL.
FRAME = "<!doctype html><title>framed</title><p>" + "the text of a data: document " * 20
FRAME_URL = "data:text/html;charset=utf-8," + quote(FRAME, safe="")
IMAGE_URL = ("data:image/svg+xml," + quote('<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20">'
                                           + '<path d="M0 0h20v20H0z"/>' * 8 + "</svg>", safe=""))
DATA_PAGE = document("data: URLs", f"""<img id="drawn" src="{IMAGE_URL}" alt="">
<iframe id="framed" src="{FRAME_URL}"></iframe>
<script>
REB.run('withheld:data', async () => {{
  await new Promise(resolve => {{ if (document.readyState === 'complete') resolve(); else addEventListener('load', resolve); }});
  return document.getElementById('drawn').naturalWidth;
}});
</script>""")

# JSON of another site, which Opaque Response Blocking keeps from a page that
# did not ask with CORS: by a fetch that reads an empty answer, and by an image
# that fails. A chunked answer announces no size.
SECRET = b'{"answer": "for its own site only", "of": "44"}'
BLOCKED = {"sized": (200, len(SECRET)), "chunked": (200, 0), "missing": (404, len(SECRET))}
BLOCKED_IMAGE = "/withheld/orb/image"


def blocked_page(other: str) -> str:
    return document("answers ORB blocks", f"""<script>
REB.run('withheld:orb', async () => {{
  const answers = [];
  for (const name of {list(BLOCKED)}) {{
    const response = await fetch('{other}/withheld/orb/' + name + '?r=1', {{mode: 'no-cors'}});
    answers.push([response.type, (await response.text()).length]);
  }}
  const image = new Image();
  image.src = '{other}{BLOCKED_IMAGE}?r=1';
  answers.push(await new Promise(resolve => {{ image.onload = () => resolve('drawn'); image.onerror = () => resolve('failed'); }}));
  return answers;
}});
</script>""")


# Requests the renderer refuses, by path: the reason, the net error that names
# it, and what asked. The policy allows the last one, which its mode forbids.
REFUSED = {"/withheld/refused/image": ("csp", -30, "parser"), "/withheld/refused/script": ("csp", -30, "script"),
           "/withheld/refused/fetch": ("csp", -30, "script"), "/withheld/refused/beacon": ("csp", -30, "script"),
           "/withheld/allowed/mode": ("same_origin_mode", -20, "script")}


def refused_page(other: str) -> Response:
    policy = (f"img-src 'self'; script-src 'self' 'unsafe-inline'; connect-src 'self' {other}/withheld/allowed/")
    return html_response(document("requests that are never sent", f"""<img src="{other}/withheld/refused/image?r=1" alt="">
<script>
REB.run('withheld:refused', async () => {{
  const script = document.createElement('script');
  script.src = '{other}/withheld/refused/script?r=1';
  const answers = [await new Promise(resolve => {{
    script.onload = () => resolve('ran'); script.onerror = () => resolve('refused'); document.body.append(script);
  }})];
  const ask = (path, init) => fetch('{other}' + path, init).then(() => 'answered', () => 'refused');
  answers.push(await ask('/withheld/refused/fetch?r=1', {{method: 'POST', body: 'x'}}));
  navigator.sendBeacon('{other}/withheld/refused/beacon?r=1', 'x');
  answers.push(await ask('/withheld/allowed/mode?r=1', {{mode: 'same-origin'}}));
  return answers;
}});
</script>"""), [("Content-Security-Policy", policy)])


def _secret(request: Request) -> Response:
    headers = [("Content-Type", "application/json"), ("Cache-Control", "no-store"),
               ("X-Content-Type-Options", "nosniff"), ("X-Reb-Kept", "from the page")]
    status, length = BLOCKED.get(request.path.rsplit("/", 1)[1], (200, len(SECRET)))
    return Response(status, headers, SECRET) if length else Response(status, headers, chunks=[SECRET])


def install(fx: Fixture, _options: Options) -> None:
    fx.page("/withheld/data.html", DATA_PAGE)
    fx.route("/withheld/orb.html", lambda _r: html_response(blocked_page(fx.cross_site_origin)))
    for path in [*(f"/withheld/orb/{name}" for name in BLOCKED), BLOCKED_IMAGE]:
        fx.route(path, _secret)
    fx.route("/withheld/refused.html", lambda _r: refused_page(fx.cross_site_origin))
    for path in REFUSED:
        fx.route(path, _secret)


def drive(run: Run) -> None:
    run.open("/withheld/data.html")
    run.open("/withheld/orb.html")
    run.open("/withheld/refused.html")
    run.wait(ISSUE, ["withheld:data", "withheld:orb", "withheld:refused"], 60)


def verify_data_urls(run: Run) -> None:
    ok, width = run.result("withheld:data")
    problems = [] if ok and width == 20 else [f"the page drew an image {width} wide, expected 20"]
    documents = find_rows(run.rows(), target=FRAME_URL.removeprefix("data:"))
    body = (documents[0].get("response_body") or {}) if len(documents) == 1 else {}
    if body.get("case") != "captured" or run.api.content(body["artifact_id"]) != FRAME.encode():
        problems.append(f"the data: document: {len(documents)} rows, body {body.get('case')}, expected its HTML")
    if len(find_rows(run.rows(), target=IMAGE_URL.removeprefix("data:"))) != 1:
        problems.append("the inline image has no row of its own")
    causes = run.api.get("/api/session/completeness").get("causes") or []
    long = [cause for cause in causes if cause.get("code") == "long_data_urls"]
    if [cause.get("certainty") for cause in long] != ["exclusion"] or int(long[0].get("count") or 0) < 2:
        problems.append(f"the verdict names {long}, expected one exclusion that counts both URLs")
    lost = [(cause.get("category"), cause.get("reason")) for cause in causes
            if cause.get("code") == "request_content_not_retained"]
    if lost:
        problems.append(f"the verdict counts content as lost: {lost}")
    run.report.check(ISSUE, "data: URLs", problems,
                     "the HTML of a data: document is kept whole, and long data: URLs are a named exclusion, not a loss")


def verify_blocked_bodies(run: Run) -> None:
    ok, answers = run.result("withheld:orb")
    want = [["opaque", 0]] * len(BLOCKED) + ["failed"]
    problems = [] if ok and answers == want else [f"the page got {answers}, expected {want}"]
    rows = run.rows()
    for path, status, announced in [*((f"/withheld/orb/{name}", status, str(length))
                                      for name, (status, length) in BLOCKED.items()), (BLOCKED_IMAGE, "failed", None)]:
        found = find_rows(rows, target=f"{path}?r=1")
        if len(found) != 1 or len(run.fixture.receipts(path)) != 1:
            problems.append(f"{path}: {len(found)} rows, the server saw {len(run.fixture.receipts(path))}, expected one")
            continue
        row = found[0]
        body = row.get("response_body") or {}
        if (row["status"], body.get("case"), body.get("body_length")) != (status, "blocked_by_orb", announced):
            problems.append(f"{path}: status {row['status']}, body {body.get('case')} of {body.get('body_length')}, "
                            f"expected {status}, blocked_by_orb of {announced}")
        if row.get("transfer_size") is not None or row.get("resource_size") is not None:
            problems.append(f"{path}: sizes {row.get('transfer_size')} and {row.get('resource_size')}, expected none")
        blocks = [block for hop in per_request(run.api, "/api/request-headers", row).get("hops", [])
                  for block in hop.get("response", []) if block.get("source") == "network"]
        headers = (block_headers(run, blocks[0])[0] or []) if blocks else []
        if ("x-reb-kept", "from the page") not in [(name.lower(), value) for name, value in headers]:
            problems.append(f"{path}: the headers the server sent are not kept: {headers}")
    run.report.check(ISSUE, "bodies ORB blocked", problems,
                     "each says that the browser blocked it, with the size and the headers the server sent, and none "
                     "reads as empty")


def verify_refused_requests(run: Run) -> None:
    ok, answers = run.result("withheld:refused")
    problems = [] if ok and answers == ["refused"] * 3 else [f"the page got {answers}, expected three refusals"]
    rows = run.rows()
    for path, (reason, error, initiator) in REFUSED.items():
        found = find_rows(rows, target=f"{path}?r=1")
        if len(found) != 1 or run.fixture.receipts(path):
            problems.append(f"{path}: {len(found)} rows, the server saw {len(run.fixture.receipts(path))}, "
                            "expected one row and nothing sent")
            continue
        row = found[0]
        got = (row["status"], row.get("blocked_reason"), row.get("error_code"), row["initiator"], row.get("headers_lost"))
        if got != ("failed", reason, error, initiator, []):
            problems.append(f"{path}: {got}, expected {('failed', reason, error, initiator, [])}")
        if initiator == "script" and request_stack(run.api, row).get("status") != "recorded":
            problems.append(f"{path}: the script that asked is not named")
    run.report.check(ISSUE, "requests never sent", problems,
                     "each request the page's policy or its mode forbids has a row with the reason and the code that "
                     "asked, and the server saw none")


def verify(run: Run) -> None:
    verify_data_urls(run)
    verify_blocked_bodies(run)
    verify_refused_requests(run)
