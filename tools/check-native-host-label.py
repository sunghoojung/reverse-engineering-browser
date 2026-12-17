#!/usr/bin/env python3
# Copyright 2026 The Reverse Engineering Browser Authors
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this file,
# You can obtain one at https://mozilla.org/MPL/2.0/.
"""Compile the Blink-side host label header against the patched V8 headers.

The header `native_host_label.h` is the whole browser-side overlay of Chromium
patch 0071. A Chromium build is the only other place it compiles, so this runs
in the native V8 job after the V8 patches apply: it builds a small harness that
includes the real overlay header and the real patched `v8-native-recording.h`,
with the flags Chromium uses for project code under brave/
(`-Wunsafe-buffer-usage` is an error there), then runs it.
"""

import argparse
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
OVERLAY = ROOT / "browser/integration/brave/overlay"
HARNESS = ROOT / "tools/check-native-host-label.cpp"
HEADER = OVERLAY / "components/reverse_engineering_browser/renderer/native_host_label.h"


def compiler() -> str:
    for name in ("clang++", "c++", "g++"):
        path = shutil.which(name)
        if path:
            return path
    sys.exit("No C++ compiler found for the host label check")


def supports(cxx: str, flag: str) -> bool:
    result = subprocess.run(
        [cxx, flag, "-x", "c++", "-fsyntax-only", "-"],
        input="int main() { return 0; }\n",
        text=True,
        capture_output=True,
    )
    return result.returncode == 0


def check(v8: Path) -> None:
    if not (v8 / "include/v8-native-recording.h").is_file():
        sys.exit(f"{v8} has no include/v8-native-recording.h; apply the V8 patches first")
    for path in (HARNESS, HEADER):
        if not path.is_file():
            sys.exit(f"Missing {path.relative_to(ROOT)}")
    cxx = compiler()
    with tempfile.TemporaryDirectory(prefix="reb-host-label-") as tmp:
        work = Path(tmp)
        # The header spells its include as "v8/include/..." as Chromium does.
        (work / "v8").symlink_to(v8.resolve(), target_is_directory=True)
        binary = work / "check-native-host-label"
        command = [
            cxx,
            "-std=c++20",
            "-Wall",
            "-Wextra",
            "-Werror",
            # V8's public headers are checked as system headers: their own
            # warnings are V8's to fix, the overlay header's are ours.
            f"-isystem{work}",
            f"-isystem{v8.resolve() / 'include'}",
            f"-I{OVERLAY}",
            str(HARNESS),
            "-o",
            str(binary),
        ]
        if supports(cxx, "-Wunsafe-buffer-usage"):
            command.insert(-3, "-Wunsafe-buffer-usage")
        else:
            print("Host compiler lacks -Wunsafe-buffer-usage; checking without it", file=sys.stderr)
        subprocess.check_call(command)
        subprocess.check_call([str(binary)])


def self_test() -> None:
    text = HEADER.read_text()
    for needle in ("AppendNativeHostLabel", "IsNativeRecording", "kNativeHostLabelMaxBytes"):
        if needle not in text:
            sys.exit(f"native_host_label.h no longer mentions {needle}")
    if "brave/" in text.replace("BRAVE_COMPONENTS", ""):
        sys.exit("native_host_label.h must not name brave/ paths: the check's include root has none")
    print("PASS")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--v8", type=Path, help="patched V8 checkout")
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return
    if args.v8 is None:
        parser.error("--v8 is required")
    check(args.v8)
    print("PASS")


if __name__ == "__main__":
    main()
