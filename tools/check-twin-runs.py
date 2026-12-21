#!/usr/bin/env python3
"""Run one owned page under several capture configurations and judge it from outside.

Serves the loopback fixture of tools/twin_runs/, opens it once per run in a
fresh, isolated session of each configuration, and reports what the server
received: whether the page computed the same token in the same steps, and how
long the page measured itself to take, as ratios to the first configuration.
The stored sessions of the runs are then compared with tools/twin-runs.py. See
tools/twin_runs/README.md.
"""

from __future__ import annotations

from twin_runs.live import main

if __name__ == "__main__":
    raise SystemExit(main())
