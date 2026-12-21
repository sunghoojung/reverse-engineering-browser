"""Compare two observations of one page and say whether capture changed what it did.

Pure functions over the observations of `observation.py`, so every rule here is
checked without a browser (`check-twin-runs-test.py`). A difference is one of:

- `expected`: control runs, the same page under the same capture as one of the
  two, differ in the same way, so it says nothing about capture;
- `clock`: a JSON number the caller named as a time. Capture does slow a page;
- `unproven`: nothing decides it. No control was given, or the run that lacks
  the item also lost records, or it is a number that may be a time;
- `unexplained`: the controls agree with each other and this pair does not.
"""

from __future__ import annotations

from collections import Counter, defaultdict
import json

FORMAT = "reb-twin-runs-v1"
SAME, DIFFER, UNPROVEN = "same", "differ", "unproven"
VERDICTS = {
    SAME: "No difference beyond what repeated runs of the same capture also show.",
    DIFFER: "These two runs differ in ways capture should not cause.",
    UNPROVEN: "The evidence does not decide whether these two runs behaved the same.",
}
NETWORK, ARTIFACT = 256, 1024
# Artifact kinds and origins that hold what the capture recorded about a run
# (identifiers, positions, header bytes the browser varies), not what the page
# did. They differ between any two runs.
NOT_COMPARED = {
    "stack": "request stacks name this run's processes",
    "request_headers": "header blocks vary between browser profiles",
    "response_headers": "header blocks vary between browser profiles",
    "cookie_list": "cookies are credentials and vary between browser profiles",
    "request_body": "compared with its request",
    "response_body": "compared with its request",
    "request_target": "compared with its request",
}


def captures(run: dict, name: str) -> bool:
    return bool(((run["configuration"] or {}).get("captures") or {}).get(name))


def records(run: dict, category: int) -> bool:
    return run["configuration"] is None or bool((run["configuration"].get("category_mask") or 0) & category)


def leaves(value: object, path: str = "$") -> dict[str, list]:
    """Every scalar of a JSON value by its path; the items of a list share one path."""
    found: dict[str, list] = defaultdict(list)
    pending = [(path, value)]
    while pending:
        at, item = pending.pop()
        if isinstance(item, dict):
            pending += [(f"{at}.{key}", child) for key, child in reversed(item.items())]
        elif isinstance(item, list):
            pending += [(f"{at}[]", child) for child in reversed(item)]
            found[f"{at}[]#"].append(len(item))
        else:
            found[at].append(item)
    return found


def numeric(values: list) -> bool:
    return bool(values) and all(isinstance(value, (int, float)) and not isinstance(value, bool) for value in values)


def difference(kind: str, signature: tuple, low: dict | None, high: dict | None, **more: object) -> dict:
    return {"kind": kind, "signature": list(signature), "low": low, "high": high, **more}


def label(request: dict) -> dict:
    return {**request["evidence"], "method": request["method"], "host": request["host"], "path": request["path"]}


def compare_bodies(name: tuple, low: dict, high: dict) -> list[dict]:
    a, b = low["sent"], high["sent"]
    sides = (label(low), label(high))
    if a is None and b is None:
        return []
    if a is None or b is None:
        return [difference("request_body", ("request_body", *name), *sides, lacking="low" if a is None else "high")]
    if a["sha256"] == b["sha256"]:
        return []
    if "json" not in a or "json" not in b:
        return [difference("request_body", ("request_body", *name), *sides, low_length=a["length"],
                           high_length=b["length"], low_sha256=a["sha256"], high_sha256=b["sha256"])]
    first, second, found = leaves(a["json"]), leaves(b["json"]), []
    for path in dict.fromkeys([*first, *second]):
        left, right = first.get(path, []), second.get(path, [])
        if left != right:
            more: dict = {"field": path, "numeric": numeric(left) and numeric(right)}
            if more["numeric"] and sum(left):
                more["ratio"] = round(sum(right) / sum(left), 3)
            found.append(difference("request_field", ("request_field", *name, path), *sides, **more))
    return found


def reversed_order(pairs: list[tuple[tuple, dict, dict]]) -> list[dict]:
    """Requests that one run made only after another had ended, and the other run made before it started.

    Requests in flight together start in whatever order their causes finish, and
    capture changes that, so their order says nothing about behavior.
    """
    found, latest, ended = [], None, sorted(pairs, key=lambda pair: pair[1]["ended_ns"])
    position = 0
    for key, a, b in sorted(pairs, key=lambda pair: pair[1]["started_ns"]):
        # `latest`: of the requests over before `a` started in the low run, the last to start in the high run.
        while position < len(ended) and ended[position][1]["ended_ns"] < a["started_ns"]:
            if latest is None or ended[position][2]["started_ns"] > latest[2]["started_ns"]:
                latest = ended[position]
            position += 1
        if latest and b["ended_ns"] < latest[2]["started_ns"]:
            found.append(difference("request_order", ("request_order", *key), label(a), label(b),
                                    low_after=label(latest[1]), high_before=label(latest[2])))
    return found


def content_kept(low: dict, high: dict) -> bool:
    return all(captures(run, "request_content") if run["configuration"] is not None
               else all(request["path"] is not None for request in run["requests"]) for run in (low, high))


def without_content(run: dict) -> dict:
    """The run as a session that kept no request content would show it."""
    held = run["configuration"] or {}
    requests = []
    for request in run["requests"]:
        sent = {key: value for key, value in request["sent"].items() if key != "json"} if request["sent"] else None
        requests.append({**request, "path": None, "query": None, "response_sha256": None, "sent": sent})
    return {**run, "requests": requests, "configuration": {
        "category_mask": NETWORK | ARTIFACT, **held,
        "captures": {**(held.get("captures") or {}), "request_content": False}}}


def compare_requests(low: dict, high: dict) -> tuple[list[dict], list[str]]:
    if not (records(low, NETWORK) and records(high, NETWORK)):
        return [], ["requests: a run did not record Network"]
    omitted = []
    whole = content_kept(low, high)
    if not whole:
        omitted.append("request paths, queries and response bodies: a run kept no request content, "
                       "so requests are matched by method, host and type")
    unkept = 0

    def name(request: dict) -> tuple:
        return (request["method"], request["host"], request["path"] if whole else request["type"])

    grouped: dict[tuple, tuple[list, list]] = defaultdict(lambda: ([], []))
    for side, run in enumerate((low, high)):
        for request in run["requests"]:
            grouped[name(request)][side].append(request)
    found, pairs = [], []
    for key, (left, right) in grouped.items():
        for a, b in zip(left, right):
            pairs.append((key, a, b))
            if a["status"] != b["status"]:
                # Without an HTTP status or a failure the record of the end is what is missing.
                open_ended = [side for side, item in (("low", a), ("high", b))
                              if item["status"] in (None, "pending", "incomplete")]
                found.append(difference("status", ("status", *key), label(a), label(b), low_status=a["status"],
                                        high_status=b["status"], **({"lacking": open_ended[0]} if open_ended else {})))
            if whole and a["query"] != b["query"]:
                found.append(difference("request_query", ("request_query", *key), label(a), label(b)))
            unkept += whole and (a["response_sha256"] is None) != (b["response_sha256"] is None)
            if a["response_sha256"] and b["response_sha256"] and a["response_sha256"] != b["response_sha256"]:
                found.append(difference("response_body", ("response_body", *key), label(a), label(b),
                                        low_sha256=a["response_sha256"], high_sha256=b["response_sha256"]))
            found += compare_bodies(key, a, b)
        shared = min(len(left), len(right))
        # A path that is new in every run matches nothing; its method, host and type still do.
        for item in left[shared:]:
            found.append(difference("request_missing", ("request_only", *key[:2], item["type"]), label(item), None))
        for item in right[shared:]:
            found.append(difference("request_added", ("request_only", *key[:2], item["type"]), None, label(item)))
    # One request whose path or type record was lost reads as a request each run alone has.
    for item in found:
        if item["kind"] in ("request_missing", "request_added"):
            owner, other = (low, "request_added") if item["kind"] == "request_missing" else (high, "request_missing")
            if owner["losses"] and any(twin["kind"] == other and twin["signature"][1:3] == item["signature"][1:3]
                                       for twin in found):
                item["lacking"] = "low" if owner is low else "high"
    if unkept:
        omitted.append(f"the response bodies of {unkept} requests: one of the runs has no record of them")
    found += reversed_order(pairs)
    return found, omitted


def compare_digests(kind: str, low: list[dict], high: list[dict]) -> list[dict]:
    """Items by SHA-256, each digest as often as it occurs."""
    found = []
    left, right = Counter(item["sha256"] for item in low), Counter(item["sha256"] for item in high)
    for name, items, surplus in (("missing", low, left - right), ("added", high, right - left)):
        for item in items:
            if surplus[item["sha256"]] > 0:
                surplus[item["sha256"]] -= 1
                side = {**item["evidence"], "sha256": item["sha256"]}
                found.append(difference(f"{kind}_{name}", (f"{kind}_only",), *((side, None) if name == "missing"
                                                                              else (None, side))))
    return found


def once(items: list[dict]) -> list[dict]:
    return list({item["sha256"]: item for item in reversed(items)}.values())


def compare_artifacts(low: dict, high: dict) -> tuple[list[dict], list[str]]:
    if not (records(low, ARTIFACT) and records(high, ARTIFACT)):
        return [], ["scripts and artifacts: a run did not record Artifact"]
    omitted, found = [], compare_digests("script", low["scripts"], high["scripts"])
    equal = (low["configuration"] is not None
             and comparable_configuration(low) == comparable_configuration(high))
    same_content = captures(low, "request_content") == captures(high, "request_content")
    for kind in sorted({item["kind"] for run in (low, high) for item in run["artifacts"]}):
        sides = [[item for item in run["artifacts"] if item["kind"] == kind and item["origin"] != "stack_script"]
                 for run in (low, high)]
        if kind in NOT_COMPARED:
            omitted.append(f"{kind} artifacts: {NOT_COMPARED[kind]}")
            continue
        if kind == "javascript" and not same_content:
            # Only a fetched script is kept without request content; the digest
            # of every other one is still compared above.
            sides = [[item for item in side if item["origin"] == "network_response"] for side in sides]
        elif kind == "canvas_data_url" and captures(low, "canvas_images") != captures(high, "canvas_images"):
            omitted.append("canvas_data_url artifacts: one run kept no Canvas images")
            continue
        elif kind not in ("javascript", "wasm", "canvas_data_url") and not equal:
            omitted.append(f"{kind} artifacts: what keeps them depends on the capture, and the two differ")
            continue
        # One capture can store the same bytes through more paths than another.
        found += compare_digests(f"{kind}_artifact", once(sides[0]), once(sides[1]))
    return found, omitted


def compare(low: dict, high: dict) -> tuple[list[dict], list[str]]:
    requests, first = compare_requests(low, high)
    artifacts, second = compare_artifacts(low, high)
    return requests + artifacts, first + second


def comparable_configuration(run: dict) -> str:
    return json.dumps(run["configuration"], sort_keys=True)


def under(path: str, prefixes: list[str]) -> bool:
    return any(path == prefix or path.startswith((f"{prefix}.", f"{prefix}[")) for prefix in prefixes)


def elapsed_ms(run: dict) -> float | None:
    """From the first request to the start of the last, by the browser's clock."""
    times = [request["started_ns"] for request in run["requests"]]
    return round((max(times) - min(times)) / 1e6, 3) if times else None


def describe(run: dict) -> dict:
    return {"directory": run["directory"], "configuration": run["configuration"],
            "completeness": run["completeness"], "losses": run["losses"], "requests": len(run["requests"]),
            "scripts": len(run["scripts"]), "artifacts": len(run["artifacts"]), "requests_span_ms": elapsed_ms(run)}


def judge(low: dict, high: dict, controls: list[dict], clocks: list[str] | None = None,
          counts: list[str] | None = None) -> dict:
    clocks, counts = clocks or [], counts or []
    differences, omitted = compare(low, high)
    # How often each kind of difference appears between two runs of one capture.
    # Read at the detail this pair is compared at, or a body compared whole here
    # and field by field between controls would never match.
    usual: Counter = Counter()
    def seen_as(run: dict) -> dict:
        return run if content_kept(low, high) else without_content(run)

    used: set[str] = set()
    for control in controls:
        twins = [run for run in (low, high) if run["configuration"] is not None
                 and comparable_configuration(run) == comparable_configuration(control)]
        if not twins:
            raise ValueError(f"{control['directory']} is no control: its capture configuration is neither run's")
        used.add(control["directory"])
        for twin in twins:
            for signature, count in Counter(tuple(d["signature"]) for d in compare(seen_as(twin), seen_as(control))[0]).items():
                usual[signature] = max(usual[signature], count)
    seen = Counter(tuple(d["signature"]) for d in differences)
    for item in differences:
        signature, field = tuple(item["signature"]), item.get("field")
        side = item.get("lacking") or ("low" if item["low"] is None else "high" if item["high"] is None else None)
        lacking = {"low": low, "high": high}.get(side)
        if field and under(field, clocks):
            item["class"], item["reason"] = "clock", "named as a time with --clock; capture slows a page"
        elif seen[signature] <= usual[signature]:
            item["class"], item["reason"] = "expected", "runs of one capture differ here too"
        elif lacking and lacking["losses"]:
            item["class"], item["reason"] = "unproven", f"the {side} run lost records, and this may be one"
        elif item.get("lacking"):
            item["class"], item["reason"] = "unproven", f"the {side} run has no record of it"
        elif not used:
            item["class"], item["reason"] = "unproven", "no control run shows whether this varies by itself"
        elif item.get("numeric") and not under(field, counts):
            item["class"], item["reason"] = "unproven", ("a number that may be a time: name it with --clock if it "
                                                         "is one, or with --count if it must not change")
        else:
            item["class"], item["reason"] = "unexplained", "runs of one capture agree here and these two do not"
    classes = Counter(item["class"] for item in differences)
    notes = [f"not compared: {reason}" for reason in omitted]
    nothing = not (low["requests"] and high["requests"]) and not (low["scripts"] and high["scripts"])
    if nothing:
        notes.append("the two runs share no recorded request or script to compare")
    if classes["unexplained"]:
        verdict = DIFFER
    elif classes["unproven"] or nothing:
        verdict = UNPROVEN
    else:
        verdict = SAME
    for name, run in (("low", low), ("high", high)):
        if run["losses"]:
            lost = ", ".join(f"{loss['code']} {loss['count']}" for loss in run["losses"])
            notes.append(f"the {name} run lost records ({lost}); a request or script only that run had could be hidden")
        if run["configuration"] is None:
            notes.append(f"the {name} run has no capture-configuration-v1.json, so what it could keep is assumed")
    varying = sorted({" ".join(str(part) for part in item["signature"] if part)
                      for item in differences if item["class"] == "expected"})
    if varying:
        notes.append("cannot be judged, because it varies between runs of one capture: " + "; ".join(varying))
    return {"format": FORMAT, "verdict": verdict, "meaning": VERDICTS[verdict], "low": describe(low),
            "high": describe(high), "controls": [describe(control) for control in controls],
            "counts": {name: classes[name] for name in ("unexplained", "unproven", "clock", "expected")},
            "differences": differences, "notes": notes}


def text(report: dict) -> list[str]:
    lines = [f"{report['verdict'].upper()}: {report['meaning']}"]
    for name in ("low", "high"):
        run = report[name]
        lines.append(f"{name}: {run['directory']} ({run['requests']} requests, {run['scripts']} scripts, "
                     f"{run['artifacts']} artifacts, requests span {run['requests_span_ms']} ms)")
    lines.append(f"controls: {len(report['controls'])}")
    order = ("unexplained", "unproven", "clock", "expected")
    for item in sorted(report["differences"], key=lambda item: order.index(item["class"])):
        where = item["low"] or item["high"] or {}
        words = [item["class"], item["kind"], where.get("method"), where.get("host"), where.get("path"),
                 item.get("field"), f"x{item['ratio']}" if "ratio" in item else None]
        lines.append("  " + " ".join(str(word) for word in words if word))
        for side in ("low", "high"):
            if item[side] and item["class"] != "expected":
                evidence = " ".join(f"{key}={item[side][key]}" for key in (
                    "session_id", "process_id", "sequence_number", "request_id", "artifact_id", "sha256")
                    if key in item[side])
                lines.append(f"    {side}: {evidence}")
        if item["class"] == "unproven":
            lines.append(f"    {item['reason']}")
    return lines + [f"note: {note}" for note in report["notes"]]
