"""What a paced session leaves out is counted, to its last window (#657, #672).

A page runs one `br_table` loop, counts its own steps and times them. The
session's time limit passes while it is open. Each one-second window keeps 64
records of the function, 32 identities and one count of the rest, so the three
together must be the steps the page made, and the browser must not have made the
page pay more than a few nanoseconds for a step it did not keep.
"""

from __future__ import annotations

import subprocess

from live_acceptance.binary import MAGIC, _body, _function_names, _name, _section, _uleb, _vec
from live_acceptance.evidence import ApiError, StartError
from live_acceptance.fixture import Fixture, bytes_response
from live_acceptance.pages import document
from live_acceptance.stored import Context, Ended

ISSUE = "#672"
NAME = "accounts"
LIMIT_SECONDS = 60
LOOP_MS = 5000
STEPS_PER_CALL = 100_000
FLAGS = ["--localhost-only", "--fresh-profile", "--request-content", "--confirm-sensitive-capture", "--wasm-dispatch",
         "--wasm-call-indirect", "--duration-seconds", str(LIMIT_SECONDS)]
KEPT_PER_WINDOW = 64
# A step that calls the browser costs hundreds of nanoseconds; one generated code skips, about one.
NANOSECONDS_PER_STEP = 20

INDEX = document("sampling accounts", f"""<script>
REB.run('accounts:loop', async () => {{
  const {{instance}} = await WebAssembly.instantiateStreaming(fetch('/accounts/loop.wasm'));
  const loop = instance.exports.loop;
  let calls = 0;
  const start = performance.now();
  while (performance.now() - start < {LOOP_MS}) {{ loop({STEPS_PER_CALL}); calls++; }}
  return {{steps: calls * {STEPS_PER_CALL}, ms: performance.now() - start}};
}});
</script>""")


def loop_module() -> bytes:
    """`loop(n)` runs one `br_table` n times and calls nothing."""
    body = (
        b"\x03\x40"                          # loop
        b"\x02\x40\x02\x40"                  # block, block
        b"\x20\x00\x41\x01\x71\x0e\x01\x00\x01"  # local.get 0; i32.const 1; i32.and; br_table [0] default 1
        b"\x0b\x0b"                          # end, end
        b"\x20\x00\x41\x01\x6b\x22\x00"      # local.get 0; i32.const 1; i32.sub; local.tee 0
        b"\x0d\x00\x0b"                      # br_if 0 (the loop); end
    )
    return b"".join([
        MAGIC,
        _section(1, _vec([b"\x60\x01\x7f\x00"])),
        _section(3, _vec([b"\x00"])),
        _section(7, _vec([_name("loop") + b"\x00" + _uleb(0)])),
        _section(10, _vec([_body(body)])),
        _function_names({0: "reb_accounts_loop"}),
    ])


def fixture() -> Fixture:
    fx = Fixture()
    fx.page("/accounts/index.html", INDEX)
    fx.route("/accounts/loop.wasm", lambda _r: bytes_response(loop_module(), "application/wasm"))
    return fx


def overflow(event: dict) -> tuple[int, int]:
    """(identities, omitted executions) of one `wasm_dispatch_overflow` payload."""
    payload = bytes.fromhex(event["payload"])
    return (1, 0) if payload[4] == 1 else (0, int.from_bytes(payload[24:28], "little"))


def window_counts(published: list[tuple[int, int]]) -> list[int]:
    """The omitted count of each window. One that closes in a race publishes twice, and the larger count stands."""
    counts: list[int] = []
    opened = None
    for moment, count in sorted(published):
        if opened is not None and moment - opened < 500_000_000:
            counts[-1] = max(counts[-1], count)
        else:
            counts.append(count)
            opened = moment
    return counts


def check(context: Context, ended: Ended, steps: int, milliseconds: float) -> None:
    kept, identities, windows, gaps = [], 0, [], 0
    for event in ended.events():
        kind = event.get("type")
        if kind == "wasm_dispatch_observation":
            kept.append(int(event["monotonic_time_ns"]))
        elif kind == "wasm_dispatch_overflow":
            identity, omitted = overflow(event)
            identities += identity
            if omitted:
                windows.append((int(event["monotonic_time_ns"]), omitted))
        elif kind == "gap":
            gaps += 1
    counts = window_counts(windows)
    omitted_total = sum(counts)
    total = len(kept) + identities + omitted_total
    detail = f"{len(kept)} kept + {identities} identities + {omitted_total:,} omitted = {total:,}; page: {steps:,} steps"
    context.report.check(ISSUE, "kept, named and omitted steps add up", [] if total == steps else [detail], detail)
    expected = LOOP_MS // 1000
    per_window = len(kept) / max(len(counts), 1)
    context.report.check(ISSUE, "each window keeps its records",
                         [] if per_window == KEPT_PER_WINDOW and len(counts) >= expected
                         else [f"{len(kept)} records over {len(counts)} windows, expected {KEPT_PER_WINDOW} in each"],
                         f"{KEPT_PER_WINDOW} records in each of {len(counts)} windows")
    cost = milliseconds * 1e6 / steps
    context.report.check(ISSUE, "cost of a step that is not kept",
                         [] if cost < NANOSECONDS_PER_STEP else [f"{cost:.1f} ns a step over {steps:,} steps"],
                         f"{cost:.2f} ns a step over {steps:,} steps")
    stop = ended.broker_stop()
    counters = stop.get("counters") or {}
    problems = []
    if stop.get("schema") != "reb-broker-stop-v2" or counters.get("queue_drops") != 0 or not counters.get("named_gaps"):
        problems.append(f"schema {stop.get('schema')}, queue_drops {counters.get('queue_drops')}, "
                        f"named_gaps {counters.get('named_gaps')} for {gaps} stored gap records")
    with ended.reading(context.backend) as api:
        codes = {check.get("code") for check in api.summary().get("checks", [])}
    if "queue_drops" in codes or "named_gap" not in codes:
        problems.append(f"the summary's checks are {sorted(map(str, codes))}")
    context.report.check("#660", "named gaps are not queue drops", problems,
                         f"the broker stopped with queue_drops 0 and named_gaps {counters.get('named_gaps')}")


def run(context: Context) -> None:
    with fixture().start() as fx:
        try:
            launched = context.start("session", fx, "/accounts/index.html", FLAGS)
        except (StartError, subprocess.TimeoutExpired, ValueError, KeyError) as error:
            context.report.failed(ISSUE, "session start", str(error))
            return
        try:
            missing = fx.wait_beacons(["accounts:loop"], 45)
            value = fx.beacon("accounts:loop")
            if missing or not isinstance(value, dict) or not value.get("ok"):
                context.report.failed(ISSUE, "loop page", str(value))
                return
            if not launched.wait_limit(LIMIT_SECONDS + 30):
                context.report.failed(ISSUE, "time limit", "the session did not end by its own limit")
                return
            check(context, Ended(launched.directory), value["value"]["steps"], value["value"]["ms"])
        except (ApiError, OSError) as error:
            context.report.failed(ISSUE, "sampling accounts", f"{type(error).__name__}: {error}")
        finally:
            launched.close()
