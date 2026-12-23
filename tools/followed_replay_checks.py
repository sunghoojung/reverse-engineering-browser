"""Checks what reb-replay writes when it follows a dispatcher: every value a machine
of V8's tests logged while it was recorded stands in the states of its replay.

tools/check-native-replays.py runs these on the recordings the tests left.
"""
import hashlib
import json

from vm_states import ABSENT, States

SCHEMA = "reb-replay-values-v1"
BR_TABLE = 131  # where the module of the Wasm machine picks its handler


def utf16(text):
    return text.encode("utf-16-le", "surrogatepass")


def javascript_recipe(source, marker, function, follow=True):
    """The dispatcher at |marker|, in the function whose parameters start at the end of |function|."""
    return {"schema": SCHEMA, "javascript": [{"follow": follow, "site": {
        "source_sha256": hashlib.sha256(utf16(source)).hexdigest(),
        "anchor_offset": len(utf16(source[:source.index(marker)])) // 2,
        "function_offset": len(utf16(source[:source.index(function) + len(function)])) // 2}}]}


def wasm_recipe(module, offset):
    return {"schema": SCHEMA, "wasm": [{"module_sha256": hashlib.sha256(module).hexdigest(), "follow": True,
                                        "site": {"dispatch_module_offset": offset}}]}


def stack_machine(states):
    return [states.read(name) for name in ("pc", "op", "sp", "count", "limit", "stack")]


def handler_table(states):
    return [states.read(name) for name in ("pc", "acc", "steps", "regs", "frame")]


def every_kind(states):
    """The log of the machine in test-reb-replay-values.cc that keeps its state in everything."""
    machine = states.read("this")
    wide, given = machine["wide"], machine["given"]
    log = {"pc": machine["pc"], "out": machine["out"], "stack": machine["stack"],
           "r0": machine["names"]["r0"], "five": machine["names"][5], "seen": machine["seen"],
           "sparse": [[at, item] for at, item in enumerate(machine["sparse"]) if item != ABSENT],
           "holes": machine["holes"][2], "bytes": machine["bytes"], "halves": machine["halves"],
           "wide": [wide[0], wide[5000], wide[8191]], "big": str(machine["big"]), "chain": machine["chain"],
           "half": machine["half"], "on": machine["on"], "secret": machine["#secret"],
           "calls": states.read("calls"), "kept": states.read("kept"), "rounds": states.read("rounds"),
           "mode": states.read("mode"), "uses": states.read("Machine", "shared", "uses"),
           "given": [given[1], given[2]], "turns": states.read("hidden", "entry0", "turns"),
           "marks": [value for name, value in machine["marks"].items()]}
    # JSON has no property for `undefined`.
    if "gone" in machine:
        log["gone"] = machine["gone"]
    extra = states.read("this", "stack", "extra")
    if extra != ABSENT:
        log["extra"] = extra
    # The page's own array of lines is a global that only `write` uses.
    assert states.read("log"), "the lines of the page's log are not reached"
    return log


def wasm_machine(states):
    """The machine logs the bookmark once it has moved on, the opcode, the height and the top."""
    height = states.read("local2")
    memory = states.memories[states.find("memory0")]
    assert states.pick == states.read("local3"), (states.pick, states.read("local3"))
    return [states.read("local1"), states.pick, height,
            int.from_bytes(memory[height + 1020:height + 1024], "little", signed=True)]


def without_missing(logged):
    return {name: value for name, value in logged.items() if value is not None} if isinstance(logged, dict) else logged


def check(replays, folder, recipe, as_logged, verdict):
    """Every state the page logged is the state the file holds, step by step."""
    path = replays.scratch / f"follow-{folder.name}.json"
    path.write_text(json.dumps(recipe))
    answer = replays.run(folder, folder.name, "--values", str(path))
    assert answer["verdict"] == verdict, answer
    truth = [json.loads(line) for line in (folder / "truth.jsonl").read_text().splitlines()]
    states = States((answer["out"] / "states.bin").read_bytes())
    places, steps = [], 0
    for step in states:
        was, seen = without_missing(truth[steps]), as_logged(step)
        assert was == seen, (folder.name, steps, was, seen)
        places.append((step.word, step.bits))
        steps += 1
    assert places == sorted(places), folder.name
    assert steps == len(truth) > 30, (folder.name, len(truth), steps)
    site = answer["values"]["sites"][0]
    assert states.ended == (steps, 0) and site["followed"] == steps and site["left_out"] == 0, (states.ended, site)
    assert not (answer["out"] / "values.jsonl").exists()
    print(f"  {folder.name}: {steps} dispatches followed, every state the one the page logged", flush=True)
    return steps


# Machines of the two pages that tools/named_replay_checks.py reads by name as well: the
# number their page logs with, the dispatch, how the function starts, and what it logs.
OTHERS = {
    "copies-of-a-script": [(0, "switch (op)", "function machine", ("at", "op", "value"))],
    "other-forms": [
        (0, "k === 0", "function ladder", ("ip", "k", "a", "b", "text")),
        (1, "switch (op) {\n      case 0: value", "function waits", ("ip", "op", "value")),
        (3, "switch (what)", "function top", ("topAt", "topSum", "topStack", "topSet", "what"))],
}


def check_others(replays, folder, source, places, verdict):
    """Several places of one page, in a script compiled again, a ladder, an `await` and at the
    top of a script. A follow changes nothing of the replay there either."""
    sites = [javascript_recipe(source, marker, function)["javascript"][0] for _, marker, function, _ in places]
    path = replays.scratch / f"follow-{folder.name}.json"
    path.write_text(json.dumps({"schema": SCHEMA, "javascript": sites}))
    answer = replays.run(folder, folder.name, "--values", str(path))
    assert answer["verdict"] == verdict, answer
    names = {number: names for number, _, _, names in places}
    truth = [json.loads(line) for line in (folder / "truth.jsonl").read_text().splitlines()]
    truth = [[log["site"], log["values"][:len(names[log["site"]])]] for log in truth if log["site"] in names]
    seen = [[places[step.site][0], [step.read(name, site=step.site) for name in places[step.site][3]]]
            for step in States((answer["out"] / "states.bin").read_bytes())]
    assert seen == truth and len(truth) > 30, (folder.name, len(truth), len(seen))
    print(f"  {folder.name}: {len(seen)} dispatches followed at {len(places)} places", flush=True)
    return len(seen)


def check_most_steps(replays, folder, recipe, verdict):
    """A follow that ends after so many steps leaves the replay whole."""
    path = replays.scratch / f"follow-some-{folder.name}.json"
    path.write_text(json.dumps(recipe))
    answer = replays.run(folder, folder.name, "--values", str(path))
    assert answer["verdict"] == verdict, answer
    states = States((answer["out"] / "states.bin").read_bytes())
    steps = sum(1 for _ in states)
    assert steps == 5 and states.ended == (5, 0), (steps, states.ended)
    return steps


def check_all(replays, folders, module_bytes, verdict_of):
    """|module_bytes| and |verdict_of| read a folder's stream."""
    def machine(name):
        return folders / f"host-inputs-Replay-values-{name}"

    done = {}
    for name, marker, function, as_logged in (
            ("stack-machine", "switch (op)", "function run", stack_machine),
            ("handler-table", "handler(code);", "return function", handler_table),
            ("every-kind", "switch (op)", "\n    run", every_kind)):
        folder = machine(name)
        source = max((path.read_bytes().decode() for path in (folder / "scripts").glob("*.js")),
                     key=lambda text: marker in text)
        done[name] = check(replays, folder, javascript_recipe(source, marker, function), as_logged, verdict_of(folder))
        if name == "stack-machine":
            some = javascript_recipe(source, marker, function, {"most_steps": 5})
            check_most_steps(replays, folder, some, verdict_of(folder))
    for name, places in OTHERS.items():
        folder = machine(name)
        script = max((path.read_bytes().decode() for path in (folder / "scripts").glob("*.js")), key=len)
        # The page compiles the text between the backticks.
        source = script.split("`")[1] if name == "copies-of-a-script" else script
        done[name] = check_others(replays, folder, source, places, verdict_of(folder))
    folder = machine("wasm-machine")
    done["wasm-machine"] = check(replays, folder, wasm_recipe(module_bytes(folder), BR_TABLE), wasm_machine,
                                 verdict_of(folder))
    return done
