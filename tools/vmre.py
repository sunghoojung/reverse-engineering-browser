#!/usr/bin/env python3
"""A short path through a virtual machine in a page, over `reb-api mcp`.

  scan      what the page sends, from which code, and the likeliest interpreters
  recipe    derive the guest_adapter that lets the next session save the program's bytes
  program   the interpreter's steps folded into loops, and the saved bytecode
  handlers  one row per table slot or br_table arm, with its code, written to a file
  trace     slot and function of each choice in order, and where choices are missing
  inputs    reload the page and list the browser properties it reads (runs code in the page)
  builds    compare the captured builds of a module and show which names would move

Only for a page you own or are authorized to take apart. It reads at the
permission level you give and lists what that level, or the session, did not
let it read. Exits 0 when nothing was missing, 3 when something was, 1 when a
verb has no answer and 2 when it could not start. See tools/vmre_kit/README.md.
"""

from __future__ import annotations

import argparse
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))

from vmre_kit.mcp import LEVELS, ROOT, TARGET, Client, McpError  # noqa: E402
from vmre_kit.session import NotAuthorized, Session  # noqa: E402
from vmre_kit.verbs import VERBS, Failed, Options, run  # noqa: E402


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("verb", choices=sorted(VERBS))
    where = parser.add_mutually_exclusive_group(required=True)
    where.add_argument("--endpoint-file", metavar="FILE", help="the session's research-ui.endpoint")
    where.add_argument("--base-url", metavar="URL", help="the session's loopback address")
    parser.add_argument("--permission", choices=LEVELS, default="read-only", help="as for reb-api mcp (default read-only)")
    parser.add_argument("--authorized", action="append", default=[], metavar="HOST",
                        help="a host you may read requests to, besides this machine; repeatable")
    parser.add_argument("--reb-api", type=Path, default=TARGET / "reb-api")
    parser.add_argument("--recipes", type=Path, default=ROOT / "build/vmre-recipes", help="where recipes are kept")
    parser.add_argument("--opcodes", type=Path, help="a header of DEF(name, size, pops, pushes, format) lines")
    parser.add_argument("--characters", type=int, default=4000, help="how much of the folded steps to print")
    parser.add_argument("--steps", type=int, default=20_000, help="how many steps to read")
    parser.add_argument("--function", type=int, help="program: the function whose steps to print")
    parser.add_argument("--at", type=int, help="program: the byte offset of the choice, when a function has several")
    parser.add_argument("--programs", type=int, default=12, help="how many programs to print")
    parser.add_argument("--requests", type=int, default=2000, help="how many requests of each method scan reads")
    parser.add_argument("--rows", type=int, default=8, help="how many paths, bodies and interpreters scan prints")
    parser.add_argument("--seconds", type=float, default=7, help="how long inputs watches")
    parser.add_argument("--confirm-page-code", action="store_true", help="inputs: running code in this page is authorized")
    parser.add_argument("--out", type=Path, help="handlers, trace: the file to write (default under build/vmre)")
    parser.add_argument("--carry", action="store_true", help="builds: copy the names instead of a dry run")
    args = parser.parse_args()
    if not args.reb_api.is_file():
        print(f"UNAVAILABLE: no reb-api at {args.reb_api}; run make origin-trace-backend", file=sys.stderr)
        return 2
    if args.opcodes and not args.opcodes.is_file():
        print(f"UNAVAILABLE: no opcode table at {args.opcodes}", file=sys.stderr)
        return 2
    endpoint = ["--endpoint-file", args.endpoint_file] if args.endpoint_file else ["--base-url", args.base_url]
    options = Options(args.recipes.resolve(), args.opcodes, args.characters, args.steps, args.programs, args.requests,
                      args.rows, args.seconds, args.confirm_page_code, args.carry, args.function, args.at, args.out)
    try:
        with Client(args.reb_api, endpoint, ["--permission", args.permission]) as client:
            session = Session(client, set(args.authorized))
            try:
                run(session, args.verb, options)
                failed = None
            except (Failed, NotAuthorized, ValueError) as error:
                failed = error
    except McpError as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 2
    except (KeyError, TypeError, AttributeError, IndexError) as error:
        # The shape is wrong, so nothing printed so far is the whole answer.
        print(f"ERROR: an answer of the backend has another shape than its contract: {type(error).__name__}: {error}",
              file=sys.stderr)
        return 2
    for line in session.missing:
        print(f"NOT READ: {line}")
    if failed:
        print(f"{'REFUSED' if isinstance(failed, NotAuthorized) else 'FAILED'}: {failed}", file=sys.stderr)
        return 1
    return 3 if session.missing else 0


if __name__ == "__main__":
    raise SystemExit(main())
