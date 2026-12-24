#!/usr/bin/env python3
"""Writes the texts of the browser's reload button in every language.

The button turns into a stop button while the tab its window shows loads, and
its tooltip is what tells the two apart from outside, also while another app is
in front (apps/origin-trace-backend/src/browser_page/loading.rs). Run this after
an upstream refresh that changed one of the three messages or their
translations, with the Chromium source the pins name:

    python3 tools/reload-button-texts.py --source browser/worktree/src

`--check` compares instead and exits 1 when the file is out of date.
"""

import argparse
import re
import sys
from pathlib import Path
from xml.etree import ElementTree

sys.dont_write_bytecode = True

OUTPUT = (
    Path(__file__).resolve().parent.parent
    / "apps/origin-trace-backend/src/browser_page/reload_button.txt"
)
MESSAGES = {
    "IDS_TOOLTIP_STOP": "stop",
    "IDS_TOOLTIP_RELOAD": "reload",
    # Shown while developer tools are open.
    "IDS_TOOLTIP_RELOAD_WITH_MENU": "reload",
}


def texts(source: Path) -> dict[str, set[str]]:
    sys.path.insert(0, str(source / "tools/grit"))
    from grit.extern import tclib

    strings = (source / "chrome/app/generated_resources.grd").read_text("utf-8")
    found: dict[str, set[str]] = {"stop": set(), "reload": set()}
    by_id = {}
    for name, says in MESSAGES.items():
        message = re.search(rf'<message name="{name}"[^>]*>(.*?)</message>', strings, re.S)
        if message is None:
            raise SystemExit(f"{name} is not in generated_resources.grd")
        text = message.group(1).strip()
        found[says].add(text)
        by_id[tclib.GenerateMessageId(text)] = says
    files = sorted((source / "chrome/app/resources").glob("generated_resources_*.xtb"))
    if not files:
        raise SystemExit("The source has no translations")
    for file in files:
        for entry in ElementTree.parse(file).getroot().iter("translation"):
            if says := by_id.get(entry.get("id")):
                found[says].add("".join(entry.itertext()).strip())
    if both := found["stop"] & found["reload"]:
        raise SystemExit(f"These texts stand for both: {sorted(both)}")
    if any("\n" in text or "\t" in text for says in found.values() for text in says):
        raise SystemExit("A text has a line break or a tab in it")
    return found


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--source", required=True, type=Path, help="Chromium's src folder")
    parser.add_argument("--check", action="store_true", help="compare, and write nothing")
    arguments = parser.parse_args()
    found = texts(arguments.source.resolve())
    lines = [f"{says}\t{text}\n" for says in ("stop", "reload") for text in sorted(found[says])]
    content = "".join(lines)
    if arguments.check:
        if OUTPUT.read_text("utf-8") == content:
            return 0
        print(f"{OUTPUT.name} is out of date", file=sys.stderr)
        return 1
    OUTPUT.write_text(content, "utf-8")
    print(f"{len(found['stop'])} texts for stop, {len(found['reload'])} for reload")
    return 0


if __name__ == "__main__":
    sys.exit(main())
