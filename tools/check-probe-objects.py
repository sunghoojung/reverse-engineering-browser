#!/usr/bin/env python3
# Copyright 2026 The Reverse Engineering Browser Authors
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this file,
# You can obtain one at https://mozilla.org/MPL/2.0/.
"""Checks that the probe build of scripts/brave-toolchain.sh names every browser source we write.

`make brave-probe-check` compiles the objects of that list before a full browser
build. A source that moved to another GN target makes the whole check stop, and
one that is not in the list is compiled hours later for the first time.
"""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
PATCHES = ROOT / "browser/integration/brave/patches"
COMPONENT = "components/reverse_engineering_browser"
BUILD = ROOT / "browser/integration/brave/overlay" / COMPONENT / "BUILD.gn"
OBJECTS = f"obj/brave/{COMPONENT}/"
# Tests and reb-replay are not part of the browser, and Mac builds leave the
# interpreter out.
LEFT_OUT = re.compile(r"test|_fuzzer|^src/reb-replay/|^src/wasm/interpreter/")
TARGET = re.compile(r'^(\w+)\("(\w+)"\) \{\n(.*?)^\}', re.MULTILINE | re.DOTALL)


def overlay_objects(build: str) -> set[str]:
    """The object of each source of the overlay, under the target that compiles it."""
    return {
        f"{OBJECTS}{name}/{pathlib.PurePosixPath(source).stem}.o"
        for kind, name, body in TARGET.findall(build) if kind != "test"
        for source in re.findall(r'"([^"]+\.cc)"', body)
    }


def patched_sources(stack: str) -> set[str]:
    changed = re.compile(r"^\+\+\+ b/(\S+\.(?:cc|mm))\t?$", re.MULTILINE)
    return {
        source
        for patch in (PATCHES / stack).glob("*.patch")
        for source in changed.findall(patch.read_text(encoding="utf-8"))
        if not LEFT_OUT.search(source)
    }


def main() -> int:
    script = (ROOT / "scripts/brave-toolchain.sh").read_text(encoding="utf-8")
    listed = re.findall(r'^\s*"(obj/\S+\.o)"$', script, re.MULTILINE)
    ours = {name for name in listed if name.startswith(OBJECTS)}
    wanted = overlay_objects(BUILD.read_text(encoding="utf-8"))
    problems = [f"no target compiles {name}" for name in sorted(ours - wanted)]
    problems += [f"missing {name}" for name in sorted(wanted - ours)]
    problems += [f"named twice: {name}" for name in sorted({n for n in listed if listed.count(n) > 1})]
    # GN decides the folder of an upstream object, so only its name is compared.
    names = {pathlib.PurePosixPath(name).stem for name in listed}
    for stack in ("", "chromium", "v8"):
        for source in sorted(patched_sources(stack)):
            if pathlib.PurePosixPath(source).stem not in names:
                problems.append(f"missing the object of {source}, which a patch changes")
    for problem in problems:
        print(f"probe objects of scripts/brave-toolchain.sh: {problem}", file=sys.stderr)
    if not problems:
        print(f"PASS probe objects: {len(wanted)} overlay sources, {len(listed)} objects")
    return bool(problems)


if __name__ == "__main__":
    sys.exit(main())
