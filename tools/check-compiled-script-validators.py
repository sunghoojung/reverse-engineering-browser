#!/usr/bin/env python3
"""Compare the C++ and Python validators of a script_compiled payload.

`IsValidCompiledScriptPayload` (include/reb/compiled_script.hpp) and
`valid_script_compiled` (tools/evidence_store_validation/javascript.py) enforce
one set of rules, and the backend's decoder enforces it a third time. This
builds valid payloads of every shape, mutates them, and requires the two
validators to answer alike for each of 60,000 payloads. The mutations change a
byte, a field or a flag, so a rule one validator has and the other lacks shows
up as a payload that one accepts and the other refuses.
"""
from __future__ import annotations

import os
import random
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
from evidence_store_validation.javascript import valid_script_compiled  # noqa: E402

COUNT = 60_000

DRIVER = r"""
#include <array>
#include <cstddef>
#include <iostream>
#include <string>

#include "reb/compiled_script.hpp"

int main() {
  std::string line;
  while (std::getline(std::cin, line)) {
    std::array<std::byte, 128> bytes{};
    for (std::size_t i = 0; i < 128; ++i) {
      bytes[i] = static_cast<std::byte>(std::stoi(line.substr(2 * i, 2), nullptr, 16));
    }
    reb::CompiledScriptPayload payload;
    const bool valid = reb::DecodeCompiledScriptPayload(bytes, payload) &&
                       reb::IsValidCompiledScriptPayload(payload);
    std::cout << (valid ? '1' : '0') << '\n';
  }
}
"""


def le(value: int, size: int) -> bytes:
    return value.to_bytes(size, "little")


def payload(version=3, kind=1, retention=1, outcome=0, origin=1, script_id=7, creator=0,
            creator_position=0, context=99, length=40, digest=b"\x11", world=0, fetch=1234,
            flags=0, surrogates=0, first=0, handler=b"") -> bytes:
    out = bytearray(128)
    out[0:2] = le(version, 2)
    out[2:4] = le(128, 2)
    out[4], out[5], out[6], out[7] = kind, retention, outcome, origin
    out[8:12] = le(script_id, 4)
    out[12:16] = le(2, 4)
    out[16:20] = le(5, 4)
    out[20:24] = le(creator, 4)
    out[24:32] = le(context, 8)
    out[32:40] = le(length, 8)
    out[40:72] = (digest * 32)[:32] if digest else bytes(32)
    out[72:76] = le(creator_position, 4)
    out[76:80] = le(world, 4)
    out[80:88] = le(fetch, 8)
    out[88:92] = le(flags, 4)
    out[92:96] = le(surrogates, 4)
    out[96:100] = le(first, 4)
    out[100:100 + len(handler)] = handler
    return bytes(out)


SEEDS = [
    payload(),
    payload(origin=2, fetch=0),
    payload(outcome=1, origin=2, script_id=0, fetch=0),
    payload(kind=4, origin=0, creator=3, creator_position=9, fetch=0),
    payload(kind=3, origin=4, fetch=0, flags=0b01010, handler=b"onclick"),
    payload(retention=2),
    payload(retention=3),
    payload(retention=4),
    payload(retention=7, digest=b"", length=0),
    payload(retention=8),
    payload(retention=7, digest=b"", length=40000, flags=1 << 7, origin=0, kind=4, outcome=2,
            script_id=0, fetch=0),
    payload(flags=1, surrogates=2, first=9),
    payload(kind=6, origin=7, fetch=0),
    payload(kind=6, origin=10, outcome=1, script_id=0, fetch=0, flags=1 << 6),
    payload(kind=6, origin=14, outcome=4, script_id=0, fetch=0),
    payload(version=4, origin=2, world=1002, fetch=0, flags=1 << 8),
    payload(version=4, origin=2, fetch=0, flags=(1 << 8) | 1, surrogates=2, first=9),
    payload(version=1, origin=0, fetch=0),
    payload(version=2, origin=0, fetch=0),
]


def mutate(rng: random.Random, seed: bytes) -> bytes:
    out = bytearray(seed)
    for _ in range(rng.choice((1, 1, 2, 3))):
        choice = rng.randrange(8)
        if choice == 0:
            out[rng.randrange(128)] ^= 1 << rng.randrange(8)
        elif choice == 1:
            out[rng.randrange(128)] = rng.randrange(256)
        elif choice == 2:
            out[5] = rng.randrange(10)
        elif choice == 3:
            out[6] = rng.randrange(6)
            out[7] = rng.randrange(16)
        elif choice == 4:
            out[4] = rng.randrange(8)
        elif choice == 5:
            out[88:92] = le(rng.randrange(1 << 10), 4)
            out[0] = rng.choice((3, 4))
        elif choice == 6:
            out[32:40] = le(rng.choice((0, 1, 40, 1 << 24, (1 << 24) + 1, 1 << 40)), 8)
        else:
            out[40:72] = bytes(32) if rng.random() < 0.5 else bytes([rng.randrange(1, 256)]) * 32
    return bytes(out)


def event() -> dict:
    return {
        "protocol_version": 3, "category": "artifact", "flags": 0, "payload_truncated": False,
        "artifact_id": "0", "parent_event_id": "0", "request_id": "0", "session_id": "9",
        "sequence_number": "1", "monotonic_time_ns": "1", "process_id": 4, "thread_id": 5,
    }


def main() -> int:
    rng = random.Random(0x5C12)
    payloads = list(SEEDS)
    while len(payloads) < COUNT:
        payloads.append(mutate(rng, rng.choice(SEEDS)))
    cxx = os.environ.get("CXX", "c++")
    with tempfile.TemporaryDirectory(prefix="reb-script-validators-") as directory:
        source = Path(directory) / "driver.cpp"
        binary = Path(directory) / "driver"
        source.write_text(DRIVER)
        subprocess.run([cxx, "-std=c++20", "-O1", "-I", str(ROOT / "include"), str(source),
                        "-o", str(binary)], check=True)
        answers = subprocess.run([str(binary)], input="".join(p.hex() + "\n" for p in payloads),
                                 capture_output=True, text=True, check=True).stdout.split()
    assert len(answers) == len(payloads), (len(answers), len(payloads))
    template = event()
    disagreements = []
    accepted = 0
    for index, (data, cxx_says) in enumerate(zip(payloads, answers)):
        python_says = valid_script_compiled(dict(template), data)
        accepted += python_says
        if python_says != (cxx_says == "1"):
            disagreements.append((index, data.hex(), cxx_says, python_says))
    for index, data, cxx_says, python_says in disagreements[:5]:
        print(f"DISAGREE #{index}: C++ {cxx_says} Python {python_says}\n  {data}")
    if disagreements:
        print(f"FAIL {len(disagreements)} of {len(payloads)} payloads differ")
        return 1
    # A comparison of two validators that refuse everything proves nothing.
    seeds_valid = all(valid_script_compiled(dict(template), seed) for seed in SEEDS)
    if not seeds_valid or not 2_000 <= accepted <= len(payloads) - 2_000:
        print(f"FAIL the mutations are not a useful mix: {accepted} of {len(payloads)} valid, "
              f"seeds valid: {seeds_valid}")
        return 1
    print(f"PASS the C++ and Python script_compiled validators agree on {len(payloads)} "
          f"payloads ({accepted} valid)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
