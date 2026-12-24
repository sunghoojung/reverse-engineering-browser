"""The page a paused document is read from, and one tab of it under the debugger.

Every case is one function the page runs ten times a second, so a breakpoint in
it is met without a click. Each stop line carries a `// @name` mark.
"""

from __future__ import annotations

import time

from live_acceptance.binary import wasm_locals_caller
from live_acceptance.evidence import Api, ApiError, wait_until
from live_acceptance.fixture import Fixture
from live_acceptance.pages import document, line_of

# `\\ud800` is one half of a surrogate pair: legal in a JavaScript string, in no encoding.
CASES = f"const LOCALS_MODULE = new Uint8Array({list(wasm_locals_caller())});" + r"""
const memory = new WebAssembly.Memory({initial: 256});
const wasm = new WebAssembly.Instance(new WebAssembly.Module(LOCALS_MODULE), {env: {
  stop() {
    return rounds;  // @locals
  },
}});
class Holder {
  #secret = 'held';
  open = 1;
}
const cases = {
  leave() {
    const last = globalThis.leaving;
    globalThis.stoppedIn = rounds;  // @leave
    // Set at the stop, so this is the rest of the task that was stopped.
    if (!last && globalThis.leaving) said('task');
  },
  name() {
    const named = {['f\ud800n']() {
      return rounds;  // @name
    }};
    named['f\ud800n']();
  },
  thrown() {
    try {
      throw 'bad \ud800 text';
    } catch (error) {
      return error;
    }
  },
  heap() {
    const view = new Uint8Array(memory.buffer);
    return view;  // @heap
  },
  gone() {
    const token = 'tok-abc';
    const inner = () => {
      const local = rounds;
      return local;  // @gone
    };
    return [inner(), token];
  },
  early() {
    const before = 1;
    globalThis.before = before;  // @early
    let later = 2;
    return before + later;
  },
  odd() {
    const plain = 'seen';
    const broken = 'a\ud800b';
    return [plain, broken];  // @odd
  },
  many() {
    const list = Array.from({length: 10000}, (_, index) => index);
    return list;  // @many
  },
  contents() {
    const map = new Map([['a', 1], ['b', 2]]);
    const set = new Set([5]);
    const settled = Promise.resolve(7);
    const holder = new Holder();
    return [map, set, settled, holder];  // @contents
  },
  locals() {
    wasm.exports.run(41, -3n);
  },
  untouched() {
    let ran = 0;
    const told = () => String(++ran);
    const hidden = Object.defineProperty(new Error('kept'), 'message', {get: told});
    const behind = Object.setPrototypeOf(new Error('kept'), new Proxy(Error.prototype, {get: told}));
    const stored = Object.assign(new Error('kept'), {name: {toString: told}, message: {toString: told}});
    const thrown = new Error('kept');
    Error.prepareStackTrace = told;
    try {
      throw thrown;
    } catch {
      return [hidden, behind, stored, ran];
    } finally {
      delete Error.prepareStackTrace;
    }
  },
  exports() {
    if (globalThis.late) late();
    else import('/pausing/late.js');
  },
  deep(depth = 300) {
    if (depth > 0) return cases.deep(depth - 1);
    return depth;  // @deep
  },
  async waited() {
    await null;
    return rounds;  // @waited
  },
  idle() {
    return rounds;  // @idle
  },
};
const [name] = location.search.slice(1).split('&');
let rounds = 0;
// What a page that goes still does. Each beacon has all of it so far, in order.
const did = [];
function said(what) {
  did.push(what);
  navigator.sendBeacon('/__beacon?m=' + encodeURIComponent('pausing:goodbye:' + location.search.slice(1)),
                       JSON.stringify(did));
}
if (name === 'leave') {
  for (const each of ['pagehide', 'unload']) addEventListener(each, () => said(each));
  document.addEventListener('visibilitychange', () => said('visibilitychange'));
}
// How a tab is told from the others in the browser's list.
document.title = 'pausing ' + location.search.slice(1);
REB.beacon('pausing:open:' + location.search.slice(1));
// A quiet page runs nothing until it is released, so a pause of it has to wait.
if (!location.search.endsWith('quiet')) setInterval(() => {
  rounds++;
  cases[name]();
  if (rounds % 5 === 0) REB.beacon('pausing:beat:' + location.search.slice(1), rounds);
}, 100);
async function hold(what, work) {
  if (!location.search.endsWith(what) || !await REB.wait('pausing:' + what, 200)) return;
  await REB.beacon('pausing:holding:' + what);
  work();
}
hold('busy', () => {
  for (const end = performance.now() + 6000; performance.now() < end;);  // @busy
});
hold('dialog', () => alert('pausing'));
// Waits outside JavaScript, where nothing can interrupt it.
hold('held', () => {
  const free = new XMLHttpRequest();
  free.open('GET', '/__wait?k=pausing:free&t=90', false);
  free.send();
});
hold('quiet', () => cases[name]());
"""
# A module that never gets to its second export, and shows its namespace meanwhile.
LATE = """import * as self from '/pausing/late.js';
export const early = 1;
globalThis.late = () => {
  const space = self;
  return space;  // @exports
};
await new Promise(() => {});
export const later = 2;
"""
PAGE = document("pausing case", '<script src="/pausing/cases.js"></script>')
# Beside a quiet frame the parent keeps the thread busy, as an advertisement or a clock does.
PARENT = document("pausing parent", "<script>REB.beacon('pausing:parent:' + location.search.slice(1));"
                                    "var rounds = 0;"
                                    "if (location.search.endsWith('quiet')) setInterval(() => rounds++, 20);"
                                    "document.write('<iframe src=\"/pausing/case.html' + location.search + '\">"
                                    "</iframe>');</script>")
# Opens itself again, each time a new document, as a page behind a redirect chain does.
AGAIN = 60
AGAIN_PAGE = document("pausing again", f"""<script>
const round = Number(location.search.slice(1));
Promise.all([1, 2, 3].map(part => fetch('/pausing/again.html?part' + part).then(answer => answer.text())))
  .then(() => round < {AGAIN} ? setTimeout(() => location.replace('/pausing/again.html?' + (round + 1)), 40)
                              : REB.beacon('pausing:again'));
</script>""")
# A page answers a pause or a command at once; this is for a browser that starts a process first.
STOP_SECONDS = 10


def install(fx: Fixture) -> None:
    fx.script("/pausing/cases.js", CASES)
    fx.script("/pausing/late.js", LATE)
    fx.page("/pausing/case.html", PAGE)
    fx.page("/pausing/parent.html", PARENT)
    fx.page("/pausing/again.html", AGAIN_PAGE)


def line(mark: str, script: str = CASES) -> int:
    return line_of(script, f"// @{mark}\n")


class Debugger:
    """The pausing debugger's commands for one document."""

    def __init__(self, api: Api, target: str) -> None:
        self.api, self.target = api, target

    def ask(self, action: str, **fields: object) -> dict:
        """The answer whatever its status is; `seconds` says how long it took."""
        started = time.monotonic()
        try:
            answer = self.api.post("/api/native-debugger/actions",
                                   {"action": action, "target_id": self.target, **fields})
        except ApiError as error:
            answer = {"status": error.code or f"HTTP {error.status}", "reason": error.message}
        return {**answer, "seconds": round(time.monotonic() - started, 2)}

    def act(self, action: str, **fields: object) -> dict:
        answer = self.ask(action, **fields)
        if answer.get("status") != "ok":
            raise ApiError(200, str(answer.get("status")), f"{action} was refused: {answer.get('reason')}")
        return answer

    def state(self) -> dict:
        return self.api.get("/api/native-debugger")

    def paused(self, seconds: float = STOP_SECONDS, other_than: str | None = None) -> dict | None:
        def stop() -> dict | None:
            pause = self.state().get("pause")
            return pause if pause and pause.get("lease_id") != other_than else None
        return wait_until(stop, seconds, 0.1)

    def rows(self, lease: str, object_id: str, offset: int = 0, **fields: object) -> dict:
        """One page of an object: its rows by name, its total and how long it took."""
        answer = self.ask("get_properties", lease_id=lease, object_id=object_id, offset=offset, **fields)
        found = answer.get("properties") or {}
        items = found.get("items") or []
        return {"status": answer["status"], "seconds": answer["seconds"], "total": found.get("total"),
                "count": len(items), "rows": {str(item.get("name")): item for item in items}}

    def evaluate(self, lease: str, expression: str) -> dict:
        return self.ask("evaluate_on_frame", lease_id=lease, call_frame_index=0, expression=expression)


def documents(api: Api) -> list[dict]:
    return api.get("/api/native-console").get("targets") or []


def document_at(api: Api, part: str, frame: str = "top", seconds: float = 10) -> str | None:
    """The Console document whose URL ends with this."""
    def listed() -> str | None:
        return next((each["id"] for each in documents(api)
                     if str(each.get("url")).endswith(part) and each.get("frame", "top") == frame), None)
    return wait_until(listed, seconds, 0.2)


class Tab(Debugger):
    """A new tab on one case, with its document selected and its script's id known."""

    def __init__(self, api: Api, fx: Fixture, case: str, page: str = "case.html", frame: str = "top") -> None:
        self.fx, self.case, self.query = fx, case.split("&")[0], case
        api.open_url(f"{fx.origin}/pausing/{page}?{case}")
        if fx.wait_beacons([f"pausing:open:{case}"], 60):
            raise ApiError(200, "no_page", f"the page of {case} never loaded")
        target = document_at(api, f"/pausing/case.html?{case}", frame)
        if target is None:
            raise ApiError(200, "no_document", f"the Console does not list the page of {case}")
        super().__init__(api, target)
        self.act("select_document", confirm_pause=True)

    def script(self) -> int:
        """The id of the page's own script, from a stop it was asked for whose outermost frame runs that script.

        A script's compile record does not name it here, since each process numbers its scripts by itself."""
        for _ in range(10):
            self.act("pause", confirm_pause=True)
            pause = self.paused()
            if pause is None:
                raise ApiError(200, "no_pause", f"the page of {self.case} did not stop when asked to")
            # The fixture's library runs in the page as well, when one of its answers arrives.
            where = self.evaluate(pause["lease_id"], "new Error().stack.split('\\n').pop()").get("value") or {}
            self.act("resume", lease_id=pause["lease_id"])
            if "/pausing/cases.js" in str(where.get("text")):
                return pause["frames"][-1]["script_id"]
        raise ApiError(200, "no_script", f"the page of {self.case} never stopped in its own script")

    def break_at(self, mark: str, **fields: object) -> dict:
        return self.act("set_breakpoint", script_id=self.script(), line=line(mark), column=0, confirm_pause=True,
                        **fields)

    def stop(self) -> dict:
        """Stops the page at its case's own mark."""
        self.break_at(self.case)
        pause = self.paused()
        if pause is None:
            raise ApiError(200, "no_pause", f"the breakpoint of {self.case} was not met")
        return pause

    def scopes(self, pause: dict, frame: int = 0) -> dict[str, dict]:
        """The rows of a frame's own scopes by scope type; a scope that cannot be read gives its status."""
        found: dict[str, dict] = {}
        for scope in pause["frames"][frame]["scopes"]:
            if scope["type"] in ("local", "block", "closure"):
                read = self.rows(pause["lease_id"], scope["object_id"])
                found.setdefault(scope["type"], {}).update(read["rows"] or {"(status)": {"text": read["status"]}})
        return found

    def beats(self) -> int:
        return len(self.fx.beacons(f"pausing:beat:{self.query}"))

    def runs(self, seconds: float = 5) -> bool:
        """Whether the page's own script goes on."""
        before = self.beats()
        return bool(wait_until(lambda: self.beats() > before + 1, seconds, 0.2))
