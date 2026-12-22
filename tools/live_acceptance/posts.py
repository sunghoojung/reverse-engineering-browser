"""Requests with bodies cost no sequence number.

Browsers through v0.6.0 used one number for each request body they read, so a
page that sent fifteen of them left fifteen holes that no record explained. A
hole in the numbers must mean a lost record and nothing else.
"""

from __future__ import annotations

from live_acceptance.evidence import summary_checks
from live_acceptance.fixture import Fixture, text_response
from live_acceptance.pages import document
from live_acceptance.run import Options, Run

ISSUE = "#622"
NAME = "posts"
POSTS = 15

INDEX = document("request bodies", f"""<script>
REB.run('posts:sent', async () => {{
  let answered = 0;
  for (let index = 0; index < {POSTS}; index++) {{
    const response = await fetch('/posts/answer', {{method: 'POST', body: 'reb body ' + index}});
    answered += (await response.text()) === 'kept' ? 1 : 0;
  }}
  return answered;
}});
</script>""")


def install(fx: Fixture, _options: Options) -> None:
    fx.page("/posts/index.html", INDEX)
    fx.route("/posts/answer", lambda _r: text_response("kept", "text/plain"))


def drive(run: Run) -> None:
    run.open("/posts/index.html")
    run.wait(ISSUE, ["posts:sent"], 60)


def sequence_gaps(run: Run) -> list[str]:
    return [f"sequence_gaps: {check.get('message') or check}" for check in summary_checks(run.api.summary(), "sequence_gaps")]


def verify(run: Run) -> None:
    ok, value = run.result("posts:sent")
    problems = [] if ok and value == POSTS else [f"the page answered {value}, expected {POSTS} posts"]
    received = len([r for r in run.fixture.receipts("/posts/answer") if r.request.method == "POST"])
    if received != POSTS:
        problems.append(f"the server saw {received} posts")
    run.report.check(ISSUE, "no number is spent on a request body", problems + sequence_gaps(run),
                     f"{POSTS} posts with bodies and no hole in the session's numbers")
