#!/usr/bin/env python3
"""Opens a finished session again, so that agents and tools can read it.

Give it the session's folder, the one that holds events.jsonl. It serves the
stored evidence on this machine until Ctrl+C and prints the endpoint file, which
is research-ui.endpoint in that folder, as while the session ran:

  python3 tools/open-session.py SESSION_FOLDER
  scripts/reb-api-mcp.sh --session-dir SESSION_FOLDER
  python3 tools/vmre.py scan --endpoint-file SESSION_FOLDER/research-ui.endpoint

Nothing is captured and the browser is not started. A session that is still
running needs none of this.
"""

from __future__ import annotations

import argparse
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))

from vmre_kit.mcp import TARGET  # noqa: E402
from vmre_kit.opened import NotOpened, serve  # noqa: E402


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("session", type=Path, metavar="SESSION_FOLDER")
    parser.add_argument("--endpoint-file", type=Path, metavar="FILE", help="write it there, when the folder must stay as it is")
    parser.add_argument("--backend", type=Path, default=TARGET / "origin-trace-backend")
    arguments = parser.parse_args()
    try:
        return serve(arguments.session.expanduser().resolve(), arguments.backend,
                     arguments.endpoint_file and arguments.endpoint_file.expanduser().absolute())
    except NotOpened as error:
        print(f"NOT OPENED: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
