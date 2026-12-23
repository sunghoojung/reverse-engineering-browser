#!/usr/bin/env python3
"""A short path through a virtual machine in a page, over `reb-api mcp`.

  scan      what the page sends, from which code, and the likeliest interpreters
  recipe    derive the guest_adapter that lets the next session save the program's bytes
  handlers  what each opcode does: its code, how often it ran and which never did, in a file
  program   the program as it ran: position, handler, operands and jumps, and the saved bytecode
  trace     every choice in order, and where choices are missing
  rerun     run a Wasm machine once more offline, to print a program that is decrypted as it runs
  inputs    reload the page and list the browser properties it reads (runs code in the page)
  builds    compare the captured builds of a module and show which names would move

The interpreter may be Wasm or JavaScript. Start with scan; it names the next command.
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
from vmre_kit.opened import EVENTS, NotOpened, endpoint as endpoint_file, how  # noqa: E402
from vmre_kit.rerun import Inputs  # noqa: E402
from vmre_kit.session import NotAuthorized, Session  # noqa: E402
from vmre_kit.verbs import VERBS, Failed, Options, run  # noqa: E402


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("verb", choices=sorted(VERBS))
    where = parser.add_mutually_exclusive_group(required=True)
    where.add_argument("--endpoint-file", metavar="FILE", help="the session's research-ui.endpoint; tools/open-session.py gives a finished one")
    where.add_argument("--base-url", metavar="URL", help="the session's loopback address")
    parser.add_argument("--permission", choices=LEVELS, default="read-only", help="as for reb-api mcp (default read-only)")
    parser.add_argument("--authorized", action="append", default=[], metavar="HOST",
                        help="a host you may read requests to, besides this machine; repeatable")
    parser.add_argument("--reb-api", type=Path, default=TARGET / "reb-api")
    parser.add_argument("--recipes", type=Path, default=ROOT / "build/vmre-recipes", help="where recipes are kept")
    parser.add_argument("--opcodes", type=Path, help="a header of DEF(name, size, pops, pushes, format) lines")
    parser.add_argument("--characters", type=int, default=4000, help="how much of the folded steps to print")
    parser.add_argument("--steps", type=int, default=20_000, help="how many steps to read")
    parser.add_argument("--function", help="handlers, trace, program, rerun: a candidate of scan, as 575 or js:57")
    parser.add_argument("--at", type=int, help="and its byte or bytecode offset, when a function has several")
    parser.add_argument("--wait", type=float, default=900, help="seconds to wait for a recording's index (default 900)")
    parser.add_argument("--programs", type=int, default=12, help="how many programs to print")
    parser.add_argument("--requests", type=int, default=2000, help="how many requests of each method scan reads")
    parser.add_argument("--rows", type=int, default=8, help="how many paths, bodies and interpreters scan prints")
    parser.add_argument("--seconds", type=float, default=7, help="how long inputs watches")
    parser.add_argument("--confirm-page-code", action="store_true", help="inputs: running code in this page is authorized")
    parser.add_argument("--confirm-offline-execution", action="store_true",
                        help="rerun: running the captured module offline is authorized")
    page = parser.add_argument_group("what the page gave the module, for rerun (each may be repeated)")
    page.add_argument("--write", action="append", default=[], metavar="ADDRESS=VALUE", help="a 4-byte number in memory")
    page.add_argument("--text", action="append", default=[], metavar="ADDRESS=TEXT", help="a text in memory")
    page.add_argument("--words", action="append", default=[], metavar="ADDRESS=ARTIFACT[:LINE:COLUMN]",
                      help="the numbers a script lists there, 4 bytes each")
    page.add_argument("--bytes", action="append", default=[], metavar="ADDRESS=ARTIFACT[:LINE:COLUMN]",
                      help="the same with one byte each, or a saved buffer")
    page.add_argument("--import", action="append", default=[], metavar="MODULE.FIELD=VALUE", dest="imports",
                      help="what an import returns; one that returns nothing needs none")
    page.add_argument("--call", metavar="NAME", help="the export or function number to call (default the dispatcher's function)")
    page.add_argument("--arg", action="append", default=[], metavar="TYPE:VALUE", help="an argument of the call, as i32:5")
    parser.add_argument("--out", type=Path, help="handlers, trace, program, rerun: the file to write (default under build/vmre)")
    parser.add_argument("--carry", action="store_true", help="builds: copy the names instead of a dry run")
    args = parser.parse_args()
    if not args.reb_api.is_file():
        print(f"UNAVAILABLE: no reb-api at {args.reb_api}; run make origin-trace-backend", file=sys.stderr)
        return 2
    if args.opcodes and not args.opcodes.is_file():
        print(f"UNAVAILABLE: no opcode table at {args.opcodes}", file=sys.stderr)
        return 2
    folder = None
    if args.endpoint_file:
        try:
            path = endpoint_file(args.endpoint_file)
        except NotOpened as error:
            print(f"ERROR: {error}", file=sys.stderr)
            return 2
        folder, endpoint = path.parent, ["--endpoint-file", str(path)]
    else:
        endpoint = ["--base-url", args.base_url]
    options = Options(args.recipes.resolve(), args.opcodes, args.characters, args.steps, args.programs, args.requests,
                      args.rows, args.seconds, args.confirm_page_code, args.carry, args.function, args.at, args.out,
                      args.confirm_offline_execution,
                      Inputs(args.call, args.arg, args.write, args.text, args.words, args.bytes, args.imports))
    try:
        with Client(args.reb_api, endpoint, ["--permission", args.permission]) as client:
            session = Session(client, set(args.authorized))
            session.wait = args.wait
            try:
                run(session, args.verb, options)
                failed = None
            except (Failed, NotAuthorized, ValueError) as error:
                failed = error
    except McpError as error:
        ended = f"\nif that session has ended, {how(folder)}" if folder and (folder / EVENTS).is_file() else ""
        print(f"ERROR: {error}{ended}", file=sys.stderr)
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
