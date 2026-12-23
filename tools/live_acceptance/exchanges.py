"""Exchanges the capture left out or told wrongly, each beside what the server saw."""

from __future__ import annotations

from live_acceptance.evidence import find_rows, per_request
from live_acceptance.fixture import Fixture, Request, Response, cors, html_response, preflight, redirect, text_response
from live_acceptance.headers import check_hop
from live_acceptance.pages import document
from live_acceptance.run import Options, Run

ISSUE = "exchanges"
NAME = "exchanges"
# The path of each cross-origin case, the status of its preflight, and whether
# the browser reports the answer: it ends a redirected preflight without one.
PREFLIGHTS = (("/exchanges/cors/allowed", 204, True), ("/exchanges/cors/refused", 403, True),
              ("/exchanges/cors/redirected", 302, False))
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


def drive(run: Run) -> None:
    run.open("/exchanges/index.html")
    run.wait(ISSUE, ["exchanges:preflights"], 60)


def verify_preflights(run: Run) -> None:
    ok, answers = run.result("exchanges:preflights")
    want = ["answered", "answered", "refused", "refused", "answered"]
    problems = [] if ok and answers == want else [f"the page got {answers}, expected {want}"]
    rows = run.rows()
    for path, status, answered in PREFLIGHTS:
        sent = [r for r in run.fixture.receipts(path) if r.request.method == "OPTIONS"]
        found = find_rows(rows, target=f"{path}?r=1", method="OPTIONS")
        if len(sent) != 1 or len(found) != 1:
            problems.append(f"{path}: {len(found)} rows, the server saw {len(sent)} preflights, expected one of each")
            continue
        row = found[0]
        if row["initiator"] != "preflight":
            problems.append(f"{path}: initiator {row['initiator']}")
        if row["status"] != (status if answered else "failed"):
            problems.append(f"{path}: status {row['status']}, the server sent {status}")
        asked = find_rows(rows, target=f"{path}?r=1", method="PUT")
        if not asked or (row.get("preflight_for") or {}).get("id") != asked[0]["id"]:
            problems.append(f"{path}: sent for {row.get('preflight_for')}, expected the page's PUT")
        elif [peer["id"] for peer in asked[0].get("preflights", [])] != [row["id"]]:
            problems.append(f"{path}: the page's PUT names {asked[0].get('preflights')}")
        if answered:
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


def verify(run: Run) -> None:
    verify_preflights(run)
