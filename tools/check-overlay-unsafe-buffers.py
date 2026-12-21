#!/usr/bin/env python3
# Copyright 2026 The Reverse Engineering Browser Authors
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this file,
# You can obtain one at https://mozilla.org/MPL/2.0/.
"""Apply Chromium's unsafe buffer rule to the overlay headers that stand alone.

Chromium compiles everything under brave/ with raw pointer arithmetic and
unsafe libc calls as errors unless they are inside UNSAFE_BUFFERS. A header
that needs nothing from Chromium but that macro and raw_ptr can be held to the
same rule here. Headers that include other Chromium headers, and every .cc file, are NOT
covered: only a Brave build compiles those.
"""

from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
OVERLAY = ROOT / "browser/integration/brave/overlay"
FLAGS = [
    "-std=c++20",
    "-fsyntax-only",
    "-Werror",
    "-Wunsafe-buffer-usage",
    "-Wunsafe-buffer-usage-in-libc-call",
    # Chromium leaves this group (the two-argument std::span constructor) off.
    "-Wno-unsafe-buffer-usage-in-container",
    # Chromium's libc++ iterators are classes, so arithmetic on them is allowed.
    "-D_LIBCPP_ABI_BOUNDED_ITERATORS",
    "-D_LIBCPP_ABI_BOUNDED_ITERATORS_IN_STD_ARRAY",
    "-D_LIBCPP_ABI_BOUNDED_ITERATORS_IN_STRING",
    "-D_LIBCPP_ABI_BOUNDED_ITERATORS_IN_VECTOR",
    "-x",
    "c++",
]
MACRO = """#pragma once
#define UNSAFE_BUFFERS(...) \\
  _Pragma("clang unsafe_buffer_usage begin") __VA_ARGS__ \\
  _Pragma("clang unsafe_buffer_usage end")
"""
# A declaration is all these checks need of raw_ptr<T>.
RAW_PTR = "#pragma once\ntemplate <class T>\nusing raw_ptr = T*;\n"


def compile_text(cxx: str, includes: Path, source: str) -> subprocess.CompletedProcess:
    return subprocess.run(
        [cxx, *FLAGS, f"-I{includes}", "-"],
        input=source,
        text=True,
        capture_output=True,
    )


def main() -> None:
    cxx = shutil.which("clang++")
    with tempfile.TemporaryDirectory(prefix="reb-unsafe-buffers-") as tmp:
        includes = Path(tmp)
        # Only libc++ iterators behave like Chromium's; with another standard
        # library ordinary iterator arithmetic would be reported.
        probe = (
            "#include <version>\n#ifndef _LIBCPP_VERSION\n#error no libc++\n#endif\n"
        )
        if cxx is None or compile_text(cxx, includes, probe).returncode != 0:
            print("SKIPPED overlay unsafe buffer check: needs clang++ with libc++")
            return
        (includes / "brave").symlink_to(OVERLAY, target_is_directory=True)
        (includes / "base").mkdir()
        (includes / "base/compiler_specific.h").write_text(MACRO)
        (includes / "base/memory").mkdir()
        (includes / "base/memory/raw_ptr.h").write_text(RAW_PTR)

        checked, uncovered, failures = 0, 0, []
        for header in sorted(OVERLAY.glob("components/**/*.h")):
            name = header.relative_to(OVERLAY).as_posix()
            result = compile_text(cxx, includes, f'#include "brave/{name}"\n')
            if result.returncode == 0:
                checked += 1
            elif re.search(r"fatal error: '[^']+' file not found", result.stderr):
                uncovered += 1
            else:
                failures.append(result.stderr)
    if failures:
        sys.exit("".join(failures))
    if checked == 0:
        sys.exit("The overlay unsafe buffer check compiled no header")
    print(
        f"Overlay unsafe buffer check passed for {checked} headers; "
        f"{uncovered} need Chromium headers and were not checked"
    )


if __name__ == "__main__":
    main()
