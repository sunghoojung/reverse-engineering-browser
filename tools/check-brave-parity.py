#!/usr/bin/env python3
"""Compare what a page can read from two browsers.

docs/development/brave-parity.md says how to run it and how to read it.
"""

import argparse
import sys

from brave_parity import collect, compare


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    collecting = commands.add_parser("collect", help="run one browser against the loopback probe page")
    collecting.add_argument("--browser", required=True, help="an app bundle or its executable")
    collecting.add_argument("--out", required=True, help="where to write the collection")
    collecting.add_argument("--runs", type=int, default=3, help="runs, each with a new profile (default 3)")
    collecting.add_argument("--flag", action="append", default=[], help="one more browser flag, as --flag=--name")
    collecting.add_argument("--session", choices=["low", "default"], help="start it through the live session launcher")
    collecting.add_argument("--components", help="a folder the components command wrote")
    collecting.add_argument("--key", help="digest key (default parity.key beside the output)")
    preparing = commands.add_parser("components", help="download Shields' filter lists with an official Brave")
    preparing.add_argument("--browser", required=True, help="an official Brave: its app bundle or executable")
    preparing.add_argument("--out", required=True, help="the folder to write")
    comparing = commands.add_parser("compare", help="list the differences of two collections and their causes")
    comparing.add_argument("a")
    comparing.add_argument("b")
    comparing.add_argument("--known", default=compare.KNOWN, help="the file of known causes")
    comparing.add_argument("--limit", type=int, default=8, help="lines shown for each cause")
    options = parser.parse_args()
    if options.command == "compare":
        return compare.compare(options)
    if options.command == "components":
        collect.prepare_components(options)
        return 0
    if options.runs < 1:
        parser.error("--runs must be at least 1")
    if options.session and options.flag:
        parser.error("--session takes its flags from the launcher")
    if options.session and options.components:
        parser.error("--components has no use with --session: the launcher starts Brave without them")
    collect.collect(options)
    return 0


if __name__ == "__main__":
    sys.exit(main())
