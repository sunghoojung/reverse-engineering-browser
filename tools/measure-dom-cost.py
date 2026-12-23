#!/usr/bin/env python3
"""Time what a page's calls into the browser cost under each kind of capture.

Serves the owned pages of tools/twin_runs/dom.py on loopback, opens them in a
fresh session of each state (none, default, light, complete) of each browser,
and prints the medians with their ratios to no capture at all. See
tools/twin_runs/README.md.
"""

from __future__ import annotations

from twin_runs.dom import main

if __name__ == "__main__":
    raise SystemExit(main())
