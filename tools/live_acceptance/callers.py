"""Who asked for each load: the browser starts many of them after the script has returned."""

from __future__ import annotations

from live_acceptance.binary import png
from live_acceptance.evidence import find_rows, request_stack
from live_acceptance.fixture import Fixture, Response, bytes_response
from live_acceptance.pages import document, line_of
from live_acceptance.run import Options, Run
from live_acceptance.stacks import frame_at

ISSUE = "exchanges"
NAME = "callers"
SCRIPT = "/callers/ask.js"

# Each load, and the line of the function that asked for it.
ASK = """function askImage() {
  new Image().src = '/callers/image.png?r=1';
}
function askElement() {
  const image = document.createElement('img');
  image.src = '/callers/element.png?r=1';
}
function askInATimer() {
  new Image().src = '/callers/timer.png?r=1';
}
function askEvents() {
  const events = new EventSource('/callers/events?r=1');
  events.onmessage = () => events.close();
}
function askVideo() {
  const video = document.createElement('video');
  video.src = '/callers/video.webm?r=1';
}
function askFetch() {
  fetch('/callers/fetch?r=1');
}
REB.run('callers', async () => {
  askImage();
  askElement();
  setTimeout(askInATimer, 5);
  askEvents();
  askVideo();
  askFetch();
  await REB.sleep(1500);
});
"""
ASKED = {"/callers/image.png": "new Image().src = '/callers/image.png", "/callers/element.png": "image.src =",
         "/callers/timer.png": "new Image().src = '/callers/timer.png", "/callers/events": "new EventSource",
         "/callers/video.webm": "video.src =", "/callers/fetch": "fetch('/callers/fetch"}
# What a document asks for with no script: the initiator each one reads as.
UNSCRIPTED = {"/callers/markup.png": "parser", "/callers/style.png": "style", "/callers/imported.js": "module_import"}
PAGE = document("who asked", f"""<img src="/callers/markup.png?r=1" alt="">
<style>#styled {{ background-image: url("/callers/style.png?r=1"); width: 10px; height: 10px; }}</style>
<div id="styled"></div>
<script type="module" src="/callers/module.js?r=1"></script>
<script src="{SCRIPT}"></script>""")


def install(fx: Fixture, _options: Options) -> None:
    fx.page("/callers/index.html", PAGE)
    fx.script(SCRIPT, ASK)
    fx.script("/callers/module.js", "import '/callers/imported.js?r=1';\n")
    fx.script("/callers/imported.js", "globalThis.imported = true;\n")
    for path in [*ASKED, *UNSCRIPTED]:
        if path.endswith(".png"):
            fx.route(path, lambda _r: bytes_response(png(1, 1, "callers"), "image/png"))
    fx.route("/callers/events", lambda _r: Response(200, [("Content-Type", "text/event-stream"),
                                                          ("Cache-Control", "no-store")], b"data: one\n\n"))
    fx.route("/callers/video.webm", lambda _r: bytes_response(b"", "video/webm", status=404))
    fx.route("/callers/fetch", lambda _r: bytes_response(b"ok\n", "text/plain"))


def drive(run: Run) -> None:
    run.open("/callers/index.html")
    run.wait(ISSUE, ["callers"], 60)


def asking_frame(stack: dict) -> dict:
    """The innermost frame of the calls that asked for a request."""
    segments = stack.get("task_segments") or [{}]
    frames = segments[0].get("frames") if stack.get("asked_earlier") else stack.get("frames")
    return (frames or [{}])[0]


def verify(run: Run) -> None:
    problems = []
    for path, marker in ASKED.items():
        rows = find_rows(run.rows(), target=f"{path}?r=1")
        if len(rows) != 1:
            problems.append(f"{path}: {len(rows)} rows, expected one")
            continue
        stack = request_stack(run.api, rows[0])
        wrong = frame_at(asking_frame(stack), SCRIPT, line_of(ASK, marker))
        if rows[0]["initiator"] != "script" or wrong:
            problems.append(f"{path}: initiator {rows[0]['initiator']}, {wrong or 'its line is right'}")
    for path, initiator in UNSCRIPTED.items():
        rows = find_rows(run.rows(), target=f"{path}?r=1")
        if [row["initiator"] for row in rows] != [initiator]:
            problems.append(f"{path}: initiators {[row['initiator'] for row in rows]}, expected {initiator}")
    run.report.check(ISSUE, "who asked for each load", problems,
                     "images, an EventSource and a video name the script line that asked, though the browser started them "
                     "later; markup, a style sheet and an import say what they are")
