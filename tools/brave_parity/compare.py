"""Finds what differs between two collections and names the cause of each difference."""

import json
from pathlib import Path
import re
import statistics

from .collect import SCHEMA
from .facts import FACTS, failed, rule

KNOWN = Path(__file__).parent / "known-differences.json"


def load(path):
    collection = json.loads(Path(path).read_text())
    if collection.get("schema") != SCHEMA:
        raise SystemExit(f"{path} is not a {SCHEMA} collection")
    return collection


def items(left, right):
    """The parts of two values that differ, one short line each."""
    if isinstance(left, dict) and isinstance(right, dict):
        return [f"{name}: {short(left.get(name, 'absent'))} | {short(right.get(name, 'absent'))}"
                for name in sorted({*left, *right}) if left.get(name) != right.get(name)]
    if isinstance(left, list) and isinstance(right, list):
        texts = [[item if isinstance(item, str) else json.dumps(item) for item in side] for side in (left, right)]
        only = [f"only in A: {item}" for item in texts[0] if item not in set(texts[1])]
        only += [f"only in B: {item}" for item in texts[1] if item not in set(texts[0])]
        return only or ["same entries in another order"]
    return [f"{short(left)} | {short(right)}"]


def short(value):
    text = value if isinstance(value, str) else json.dumps(value, sort_keys=True)
    return text if len(text) <= 160 else text[:157] + "..."


def unmeasured(collection):
    """The facts at least one run gave no answer for, each with the reason."""
    found = {}
    for name in sorted({*FACTS, *collection["facts"]}):
        values = collection["facts"].get(name) or ["not reported"]
        reasons = [value for value in values if failed(name, value)]
        if rule(name).ratio:
            reasons += [f"not a number: {short(value)}" for value in values
                        if value not in reasons and not isinstance(value, (int, float))]
        if reasons:
            share = "every run" if len(values) == 1 else f"{len(reasons)} of {len(values)} runs"
            found[name] = f"{reasons[0]} in {share}"
    return found


def differences(a, b):
    """Yield (fact, items) for each fact both collections measured and disagree on."""
    missing = {*unmeasured(a), *unmeasured(b)}
    for name in sorted({*a["facts"], *b["facts"]} - missing):
        left, right = a["facts"][name], b["facts"][name]
        ratio = rule(name).ratio
        if ratio:
            # Another program can slow a whole run, so no run of the slower side
            # may be as fast as any run of the faster one.
            medians = statistics.median(left), statistics.median(right)
            apart = max(left) < min(right) or max(right) < min(left)
            if apart and max(medians) >= ratio * min(medians):
                yield name, [f"{medians[0]:g} | {medians[1]:g}"]
        elif len(left) == 1 and len(right) == 1:
            if left != right:
                yield name, items(left[0], right[0])
        elif len(left) == 1 or len(right) == 1:
            # One browser gives every run the same answer and the other does
            # not. With a value in common, that is chance and not a difference.
            if not any(value in right for value in left):
                sides = ["the same in every run" if len(side) == 1 else "varies between runs" for side in (left, right)]
                yield name, [f"{sides[0]} | {sides[1]}"]


def affected(entry, collection):
    """Whether what an entry blames is true of this browser."""
    return (entry.get("session") in (None, collection["session"])
            and entry.get("components") in (None, collection["components"])
            and entry.get("debug_checks") in (None, any(collection["debug_checks"].values())))


def cause(known, name, item, collections):
    """The known cause of one difference.

    An entry holds only when it is true of one browser and not of the other, and
    when that browser is the one off in the way the entry says.
    """
    sides = item.rpartition(": ")[2].split(" | ")
    for entry in known:
        which = [affected(entry, collection) for collection in collections]
        if not re.fullmatch(entry["fact"], name) or which.count(True) != 1 or len(sides) != 2:
            continue
        own, other = sides if which[0] else sides[::-1]
        if rule(name).ratio:
            if (float(own) < float(other)) == rule(name).lower_is_worse:
                return entry
        elif (own, other) == (entry["own"], entry["other"]):
            return entry
    return None


def compare(options):
    a, b = load(options.a), load(options.b)
    if a["key_check"] != b["key_check"]:
        raise SystemExit("The collections were made under different keys, so their digests cannot be compared")
    if a["page"] != b["page"]:
        raise SystemExit("The collections were made with different probe pages; collect both again")
    known = json.loads(Path(options.known).read_text())["differences"]
    versions = a["version"].split()[-1], b["version"].split()[-1]
    print(f"A: {describe(a)}\nB: {describe(b)}")
    missing = [(side, name, reason) for side, collection in (("A", a), ("B", b))
               for name, reason in unmeasured(collection).items()]
    if missing:
        print("\nNOT MEASURED, so nothing is known about these:")
        for side, name, reason in missing:
            print(f"  {side}: {name}: {reason}")
    unexplained = 0
    counted = 0
    for name, found in differences(a, b):
        print(f"\n{name} ({rule(name).about})")
        causes = {}
        for item in found:
            entry = cause(known, name, item, (a, b))
            counted += 1
            if entry is None:
                unexplained += 1
            causes.setdefault(f"{entry['kind']}: {entry['cause']}" if entry else "UNEXPLAINED", []).append(item)
        for text, group in causes.items():
            print(f"  cause: {text}")
            for item in group[:options.limit]:
                print(f"    {item}")
            if len(group) > options.limit:
                print(f"    and {len(group) - options.limit} more")
    random = [name for name in FACTS if len(a["facts"].get(name, [0])) > 1 and len(b["facts"].get(name, [0])) > 1
              and not rule(name).ratio]
    if random:
        print("\nVaries from run to run in both, so a difference inside it would not show:\n  " + ", ".join(random))
    if versions[0].split(".")[0] != versions[1].split(".")[0]:
        print("\nThe Chromium versions differ, which alone can explain any difference in names, headers or TLS.")
    measured = len(set(FACTS) - {name for _, name, _ in missing})
    print(f"\n{len(FACTS)} facts listed, {measured} measured in both, {counted} differences, {unexplained} unexplained")
    return 1 if unexplained or missing else 0


def describe(collection):
    how = f"live session, {collection['session']} capture" if collection["session"] else (
        "flags " + (" ".join(collection["flags"]) or "none beyond the unattended ones"))
    lists = "with filter lists" if collection["components"] else "without filter lists"
    checks = "with" if any(collection["debug_checks"].values()) else "without"
    return f"{collection['version']}, {checks} debug checks, {collection['runs']} runs, {how}, new profile {lists}"
