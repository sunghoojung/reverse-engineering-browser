"""Many agents on one backend at once, and the promises that must hold at the end.

Every client is its own `reb-api mcp` process, as each agent of a team has. It
reads pages of functions, readable code, value flow, the recording and a module
diff, and writes names and comments, some of them where another client writes
too. The run counts what each call took and what was refused, and then checks:

- a write was either stored or refused with a reason, and none is missing;
- no reader saw half of a write, or an older state after a newer one;
- a read that started after a write was confirmed saw that write;
- a carry to the next build copied only what somebody wrote;
- a client that died in the middle of a call left nothing held.
"""

from __future__ import annotations

from collections import Counter, defaultdict
from dataclasses import dataclass, field
import random
import socket
import threading
import time

from . import owned_vm
from .backend import Backend
from vmre_kit.mcp import Client, McpError, Refused, following

WORKER = ("--allow-effects", "--allow-content")
CONTESTED = 6          # functions every client writes
PASTED = "Authorization: Bearer " + "Abcd1234" * 4


@dataclass
class Ledger:
    """What the clients know they did. A lock guards it: every client thread adds to it."""

    latency: dict[str, list[float]] = field(default_factory=lambda: defaultdict(list))
    refusals: Counter = field(default_factory=Counter)
    errors: Counter = field(default_factory=Counter)
    broken: list[str] = field(default_factory=list)
    acknowledged: dict[int, str] = field(default_factory=dict)   # own function -> last stored name
    uncertain: dict[int, set[str]] = field(default_factory=lambda: defaultdict(set))
    written: set[str] = field(default_factory=set)               # every name any client sent
    increments: Counter = field(default_factory=Counter)         # contested function -> stored steps
    killed: int = 0
    lock: threading.Lock = field(default_factory=threading.Lock)

    def fail(self, message: str) -> None:
        with self.lock:
            if len(self.broken) < 50:
                self.broken.append(message)


def comment_for(name: str) -> str:
    return f"{name}: read in artifact 1.\nSecond line of {name}."


class Agent(threading.Thread):
    """One client. Functions `number, number + of, ...` are its own to write."""

    def __init__(self, backend: Backend, vm: owned_vm.Vm, ledger: Ledger, number: int, of: int, seed: int,
                 modules: list[str], keep_going):
        super().__init__(daemon=True)
        self.backend, self.vm, self.ledger, self.number = backend, vm, ledger, number
        self.random, self.modules, self.keep_going = random.Random(seed * 1000 + number), modules, keep_going
        self.contested = list(range(1, CONTESTED + 1))
        self.own = list(range(CONTESTED + 1 + number, vm.functions + 1, of))
        self.generation = 0
        self.seen: dict[int, int] = {}
        self.client: Client | None = None
        self.functions: dict[str, list] = {}

    def run(self) -> None:
        actions = [(self.list_unnamed, 3), (self.read_function, 6), (self.value_flow, 3), (self.inspect, 3),
                   (self.recording, 3), (self.sequence, 1), (self.search, 1), (self.diff, 1), (self.identify, 1),
                   (self.write_own, 6), (self.write_many, 1), (self.contest, 4), (self.paste, 1), (self.carry, 1)]
        pool = [action for action, weight in actions for _ in range(weight)]
        try:
            self.client = self.backend.client(*WORKER)
            turn = 0
            while self.keep_going(self.number, turn):
                # The first turns walk every action once, so a short run covers them all.
                (actions[(turn + self.number) % len(actions)][0] if turn < len(actions)
                 else self.random.choice(pool))()
                turn += 1
        except (McpError, KeyError, TypeError, IndexError, ValueError) as error:
            self.ledger.fail(f"client {self.number} stopped: {type(error).__name__}: {error}")
        finally:
            if self.client:
                self.client.close()

    def call(self, tool: str, **arguments) -> dict | None:
        """One call, timed. None for a refusal, which is counted under its reason."""
        started = time.monotonic()
        document, refusal = None, None
        try:
            document = self.client.call(tool, **arguments)
        except Refused as error:
            refusal = error
        with self.ledger.lock:
            self.ledger.latency[tool].append(time.monotonic() - started)
            if refusal:
                self.ledger.errors[f"{tool}: {refusal.kind}: {refusal.message[:160]}"] += 1
        return document

    def module(self) -> str:
        return self.random.choice(self.modules)

    def bodies(self, module: str) -> list:
        """The module's functions as `[index, byte_offset, byte_end, type_index]`."""
        if module not in self.functions:
            rows, arguments = [], {"artifact_id": module}
            while arguments is not None:
                page = self.call("get_wasm_functions", **arguments) or {}
                rows += page.get("functions", [])
                arguments = following(page)
            self.functions[module] = rows
        return self.functions[module]

    # Reads.
    def list_unnamed(self) -> None:
        after = self.random.randrange(self.vm.functions)
        page = self.call("get_wasm_annotations", artifact_id=owned_vm.MODULE_A, after=after, limit=100)
        for row in (page or {}).get("rows", []):
            self.whole(row["function"], row.get("analyst_name"), row.get("analyst_comment"), "get_wasm_annotations")

    def read_function(self) -> None:
        module = self.module()
        bodies = self.bodies(module)
        if not bodies:
            return
        index = self.random.choice(bodies)[0]
        if module == owned_vm.MODULE_A and self.random.random() < 0.3:
            index = self.random.choice(self.contested)
        tool = self.random.choice(["get_wasm_pseudocode", "get_wasm_function_graph"])
        document = self.call(tool, artifact_id=module, function=index)
        if document and module == owned_vm.MODULE_A:
            comments = document.get("analyst_comments") or {}
            self.whole(index, document.get("analyst_name"), comments.get("analyst_comment"), tool)

    def value_flow(self) -> None:
        module = self.module()
        bodies = self.bodies(module)
        if bodies:
            _, offset, end, _ = self.random.choice(bodies)
            index = next(row[0] for row in bodies if row[1] == offset)
            self.call("get_wasm_value_flow", artifact_id=module, function=index, offset=end - 1)

    def inspect(self) -> None:
        module = self.module()
        bodies = self.bodies(module)
        if bodies:
            self.call("inspect_wasm", artifact_id=module, byte_offset=self.random.choice(bodies)[1], row_limit=200)

    def recording(self) -> None:
        ranking = self.call("get_recording_dispatchers", stream="1")
        if ranking and (not ranking["complete"] or ranking["dispatchers"][0]["function"]["function"] != self.vm.run):
            self.ledger.fail(f"the dispatcher ranking changed: {str(ranking)[:200]}")
        self.call("get_recording_steps", stream="1", detail="branch", limit="100",
                  from_step=str(self.random.randrange(100_000)))

    def sequence(self) -> None:
        """Two pages of the handler order must continue each other."""
        ranking = self.call("get_recording_dispatchers", stream="1", limit="1")
        if not ranking:
            return
        site = ranking["dispatchers"][0]
        where = {"stream": "1", "kind": "wasm", "id": str(site["function"]["id"]),
                 "function": str(site["function"]["function"]), "offset": str(site["offset"])}
        first = self.call("get_recording_dispatchers", **where, limit="50")
        whole = self.call("get_recording_dispatchers", **where, limit="100")
        if not first or not whole:
            return
        rest = self.call("get_recording_dispatchers", **where, limit="50", cursor=first["sequence"]["next_cursor"])
        if rest and first["sequence"]["choices"] + rest["sequence"]["choices"] != whole["sequence"]["choices"]:
            self.ledger.fail("two pages of a dispatch sequence do not continue each other")

    def search(self) -> None:
        self.call("search_wasm_inspection", artifact_id=self.module(), q="i32.xor", match_limit=50)

    def identify(self) -> None:
        self.call("get_wasm_identification", artifact_id=self.module(), row_limit=100)

    def diff(self) -> None:
        document = self.call("get_wasm_module_diff", artifact_id=owned_vm.MODULE_A,
                             compare_artifact_id=owned_vm.MODULE_B, row_limit=100)
        if document and document["status"] != "complete":
            self.ledger.fail(f"a module diff under load was {document['status']}")

    def whole(self, function: int, name: str | None, comment: str | None, tool: str) -> None:
        """A name and its comment are always written together, so a reader sees both or neither."""
        if (comment or "") != (comment_for(name) if name else ""):
            self.ledger.fail(f"torn read of function {function} by {tool}: {name!r} with {comment!r}")
        if name and name.startswith("contested_"):
            count = int(name.rsplit("_", 1)[1])
            if count < self.seen.get(function, 0):
                self.ledger.fail(f"{tool} went back from {self.seen[function]} to {count} on function {function}")
            self.seen[function] = max(count, self.seen.get(function, 0))

    # Writes.
    def entry(self, function: int) -> dict:
        self.generation += 1
        name = f"w{self.number}_g{self.generation}_f{function}"
        with self.ledger.lock:
            self.ledger.written.add(name)
        return {"function": function, "name": name, "comment": comment_for(name)}

    def save(self, entries: list[dict]) -> dict | None:
        return self.call("wasm_annotation_action", body={"action": "set_wasm_annotations", "sha256": self.vm.sha256,
                                                         "entries": entries})

    def write_own(self, count: int = 1) -> None:
        if not self.own:
            return
        entries = [self.entry(function) for function in self.random.sample(self.own, min(count, len(self.own)))]
        result = self.save(entries)
        with self.ledger.lock:
            for entry in entries:
                if result is None:
                    self.ledger.uncertain[entry["function"]].add(entry["name"])
                else:
                    self.ledger.acknowledged[entry["function"]] = entry["name"]
                    self.ledger.uncertain.pop(entry["function"], None)
        if result and (result["saved"] != 2 * len(entries) or result["not_saved"]):
            self.ledger.fail(f"writes nobody else touches were not all saved: {str(result)[:300]}")

    def write_many(self) -> None:
        self.write_own(40)

    def contest(self) -> None:
        """Adds one to a counter kept in a name. Two clients may not both think they added the same one."""
        function = self.random.choice(self.contested)
        page = self.call("get_wasm_annotations", artifact_id=owned_vm.MODULE_A, after=function - 1, limit=1)
        if page is None:
            return
        row = next((row for row in page["rows"] if row["function"] == function), {})
        self.whole(function, row.get("analyst_name"), row.get("analyst_comment"), "get_wasm_annotations")
        before = row.get("analyst_name")
        # The client's number is part of the text: a write of the text that is already there is
        # `unchanged` and no conflict, so two clients with one text would both think they wrote it.
        name = f"contested_w{self.number}_{int(before.rsplit('_', 1)[1]) + 1 if before else 1}"
        with self.ledger.lock:
            self.ledger.written.add(name)
        result = self.save([{"function": function, "name": name, "expected_name": before,
                             "comment": comment_for(name), "expected_comment": row.get("analyst_comment")}])
        if result is None:
            return
        with self.ledger.lock:
            if result["saved"] == 2:
                self.ledger.increments[function] += 1
            else:
                self.ledger.refusals["conflict, with the text that is there now"] += 1
        if [result["saved"], result["conflicts"]] not in ([2, 0], [0, 2]):
            self.ledger.fail(f"half of a contested write was saved: {str(result)[:300]}")

    def paste(self) -> None:
        """A comment that holds a credential must be refused, must save nothing and must not be repeated."""
        entry = {"function": self.random.choice(self.own or self.contested), "comment": f"key is {PASTED}"}
        try:
            self.client.call("wasm_annotation_action", body={
                "action": "set_wasm_annotations", "sha256": self.vm.sha256, "entries": [entry]})
        except Refused as error:
            if PASTED[-20:] in error.message:
                self.ledger.fail("a refusal repeated the pasted value")
            with self.ledger.lock:
                self.ledger.refusals["pasted value"] += 1
        else:
            self.ledger.fail("a pasted credential was saved")

    def carry(self) -> None:
        self.call("wasm_annotation_action", body={"action": "carry_wasm_annotations",
                                                  "artifact_id": owned_vm.MODULE_A,
                                                  "compare_artifact_id": owned_vm.MODULE_B,
                                                  "dry_run": self.random.random() < 0.5})


def die_mid_call(backend: Backend, vm: owned_vm.Vm, ledger: Ledger, stop: threading.Event, times: int) -> None:
    """Clients that are killed with a slow read or a write in flight, as an agent that crashes is.

    A reader permit that such a death kept would leave the backend with none after four of them."""
    rng = random.Random(times)
    for number in range(times):
        if stop.wait(0.05):
            return
        try:
            client = backend.client(*WORKER)
        except McpError as error:
            ledger.fail(f"a client could not connect: {error}")
            return
        name = f"dying_{number}"
        body = {"action": "set_wasm_annotations", "sha256": vm.sha256,
                "entries": [{"function": 1_000_000 + number, "name": name, "comment": comment_for(name)}]}
        tool, arguments = (("get_wasm_module_diff", {"artifact_id": owned_vm.MODULE_B,
                                                     "compare_artifact_id": owned_vm.MODULE_A})
                           if number % 2 else ("wasm_annotation_action", {"body": body}))
        client._send({"jsonrpc": "2.0", "id": 99, "method": "tools/call",
                      "params": {"name": tool, "arguments": arguments}})
        time.sleep(rng.random() * 0.02)
        client.close()
        with ledger.lock:
            ledger.killed += 1


def every_row(client: Client, artifact: str) -> dict[int, dict]:
    rows, after = {}, None
    while True:
        page = client.call("get_wasm_annotations", artifact_id=artifact, limit=1000,
                           **({} if after is None else {"after": after}))
        rows.update({row["function"]: row for row in page["rows"]})
        after = page["next_after"]
        if after is None:
            return rows


def abandon_reads(backend: Backend, times: int = 60) -> None:
    """Sends reads that take a permit and hangs up before the answer.

    A killed client does this too, but only once each and late. These go to the backend directly, so all of
    them arrive, and far more than there are permits."""
    host, port = backend.url[len("http://"):].split(":")
    paths = [f"/api/wasm/diff?artifact_id={owned_vm.MODULE_A}&compare_artifact_id={owned_vm.MODULE_B}",
             f"/api/wasm/graph?artifact_id={owned_vm.MODULE_A}&function=1"]
    for number in range(times):
        with socket.create_connection((host, int(port))) as connection:
            connection.sendall(f"GET {paths[number % 2]} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n".encode())
            time.sleep(0.0005 * (number % 5))


def check_end(backend: Backend, vm: owned_vm.Vm, ledger: Ledger) -> None:
    """What must hold once every client is gone. A read that fails here is a finding, not a crash."""
    try:
        _check_end(backend, vm, ledger)
    except (McpError, Refused, OSError) as error:
        ledger.fail(f"the backend did not answer after the run: {error}")


def _check_end(backend: Backend, vm: owned_vm.Vm, ledger: Ledger) -> None:
    with backend.client(*WORKER) as client:
        stored = every_row(client, owned_vm.MODULE_A)
        for function, name in ledger.acknowledged.items():
            saved = stored.get(function, {})
            if saved.get("analyst_name") != name and saved.get("analyst_name") not in ledger.uncertain.get(function, ()):
                ledger.fail(f"function {function}: {name!r} was acknowledged and {saved.get('analyst_name')!r} is stored")
        for function in range(1, CONTESTED + 1):
            name = stored.get(function, {}).get("analyst_name")
            count = int(name.rsplit("_", 1)[1]) if name else 0
            if count != ledger.increments[function]:
                ledger.fail(f"function {function} counted {count} steps and {ledger.increments[function]} were acknowledged")
        for artifact, rows in ((owned_vm.MODULE_A, stored), (owned_vm.MODULE_B, every_row(client, owned_vm.MODULE_B))):
            for function, row in rows.items():
                name = row.get("analyst_name")
                if row.get("analyst_comment") != comment_for(name or ""):
                    ledger.fail(f"artifact {artifact} function {function} is stored torn")
                if name not in ledger.written and not str(name).startswith("dying_"):
                    ledger.fail(f"artifact {artifact} function {function} holds {name!r}, which nobody wrote")
        # Every reader permit is back: more slow reads than there are permits all finish, also after
        # many more reads than that were given up in the middle.
        abandon_reads(backend)
        readers = [threading.Thread(target=_slow_read, args=(backend, ledger), daemon=True) for _ in range(6)]
        for reader in readers:
            reader.start()
        for reader in readers:
            reader.join(60)
            if reader.is_alive():
                ledger.fail("a read after the run never finished, so a reader permit was not given back")
                break
    for problem in backend.leftovers():
        ledger.fail(f"after the run: {problem}")


def _slow_read(backend: Backend, ledger: Ledger) -> None:
    try:
        with backend.client(*WORKER, timeout=20) as client:
            client.call("get_wasm_module_diff", artifact_id=owned_vm.MODULE_A, compare_artifact_id=owned_vm.MODULE_B)
    except (McpError, Refused) as error:
        ledger.fail(f"a read after the run failed: {error}")


def read_after_write(backend: Backend, vm: owned_vm.Vm, ledger: Ledger, writes: int = 25, reads: int = 8) -> None:
    """One client counts on one function and two others read only that, after each count is confirmed.

    The mix above makes too few reads right after somebody else's write to notice a rare stale one. Here
    every read follows one, so their number is fixed: `writes * reads`."""
    function = vm.functions + 1000      # no other client writes it; an index past the module is kept and listed
    try:
        with backend.client(*WORKER) as writer, backend.client(*WORKER) as first, backend.client(*WORKER) as second:
            for count in range(1, writes + 1):
                name = f"hot_{count}"
                ledger.written.add(name)
                writer.call("wasm_annotation_action", body={
                    "action": "set_wasm_annotations", "sha256": vm.sha256,
                    "entries": [{"function": function, "name": name, "comment": comment_for(name)}]})
                for number in range(reads):
                    page = (first, second)[number % 2].call(
                        "get_wasm_annotations", sha256=vm.sha256, after=function - 1, limit=1)
                    seen = page["rows"][0].get("analyst_name") if page["rows"] else None
                    if seen != name:
                        ledger.fail(f"a read after {name} was confirmed saw {seen!r}")
                        return
    except (McpError, Refused, KeyError) as error:
        ledger.fail(f"reading after a write failed: {type(error).__name__}: {error}")


def percentile(values: list[float], part: float) -> float:
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, int(part * len(ordered)))]


def run(backend: Backend, vm: owned_vm.Vm, clients: int, *, turns: int | None = None, seconds: float | None = None,
        seed: int = 1, deaths: int = 10, extra: list[str] = ()) -> dict:
    """One load. Give `turns` for a fixed amount of work or `seconds` for a fixed time."""
    ledger = Ledger()
    modules = [owned_vm.MODULE_A, owned_vm.MODULE_B, *extra]
    with backend.client(*WORKER) as client:
        backend.wait_for_index(client)
    read_after_write(backend, vm, ledger)
    memory = [backend.resident_kib()]
    ends = time.monotonic() + seconds if seconds else None
    agents = [Agent(backend, vm, ledger, number, clients, seed, modules,
                    lambda _, turn: turn < turns if turns else time.monotonic() < ends) for number in range(clients)]
    started = time.monotonic()
    stop = threading.Event()
    killer = threading.Thread(target=die_mid_call, args=(backend, vm, ledger, stop, deaths), daemon=True)
    for agent in agents:
        agent.start()
    killer.start()
    while any(agent.is_alive() for agent in agents):
        memory.append(backend.resident_kib())
        if backend.process.poll() is not None:
            ledger.fail(f"the backend exited with {backend.process.returncode}")
            break
        time.sleep(0.2)
    elapsed = time.monotonic() - started
    killer.join()      # it ends by itself: a dead backend refuses its next connection
    stop.set()
    if backend.process.poll() is None:
        check_end(backend, vm, ledger)
    calls = [value for values in ledger.latency.values() for value in values]
    return {
        "clients": clients, "seconds": round(elapsed, 1), "calls": len(calls),
        "calls_per_second": round(len(calls) / elapsed, 1),
        "latency_ms": {tool: {"calls": len(values), **{f"p{int(part * 100)}": round(percentile(values, part) * 1000, 1)
                                                      for part in (0.5, 0.95, 0.99)},
                              "max": round(max(values) * 1000, 1)}
                       for tool, values in sorted(ledger.latency.items())},
        "refused_as_expected": dict(ledger.refusals), "errors": dict(ledger.errors),
        "writes_stored": len(ledger.acknowledged), "contested_steps": sum(ledger.increments.values()),
        "clients_killed_mid_call": ledger.killed,
        "resident_mib": {"before": memory[0] // 1024, "peak": max(memory) // 1024,
                         "after": backend.resident_kib() // 1024},
        "broken": ledger.broken,
    }
