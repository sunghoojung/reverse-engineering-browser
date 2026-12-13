#!/usr/bin/env python3
"""Validate normalized broker evidence against the rules in evidence_store_validation/."""

import argparse
import json
import sys
from pathlib import Path

# The wire checks load this file by path, through importlib or runpy, which
# unlike running it does not put its directory on sys.path.
sys.path.insert(0, str(Path(__file__).resolve().parent))

from evidence_store_validation.events import validate_event, validate_store
from evidence_store_validation.writer_guards import validate_writer_guards

__all__ = ["main", "validate_event", "validate_store", "validate_writer_guards"]


def main() -> int:
    parser = argparse.ArgumentParser(description="Validate normalized broker evidence")
    parser.add_argument("store", type=Path)
    parser.add_argument("--broker", type=Path)
    parser.add_argument("--receiver", type=Path)
    parser.add_argument("--producer", type=Path)
    args = parser.parse_args()
    if any((args.broker, args.receiver, args.producer)) and not all((args.broker, args.receiver, args.producer)):
        parser.error("--broker, --receiver and --producer must be supplied together")
    try:
        event_count = validate_store(args.store)
    except (OSError, ValueError, json.JSONDecodeError) as exception:
        parser.error(str(exception))
    print(f"Evidence contract check passed ({event_count} events)")
    if args.broker:
        validate_writer_guards(args.broker, args.receiver, args.producer)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
