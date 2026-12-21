#!/usr/bin/env python3
"""Report how far the Brave pin is behind stable, and whether the patches still apply.

It reads browser/config/, asks GitHub for Brave's releases through `gh api`,
downloads only the upstream files the patch stacks touch, and replays every
patch in order on those files. It changes nothing, and it proves only that the
patches apply: whether the result compiles is known after a build.
See docs/development/brave-parity.md.
"""

import argparse
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

from brave_patch_advance import stacks
from brave_patch_contract import patch_paths

ROOT = Path(__file__).resolve().parents[1]
RAW = "https://raw.githubusercontent.com"
# The GitHub mirrors of the three trees. Chromium's own server refuses a run of
# this many files with status 429.
REPOSITORIES = {"brave-core": "brave/brave-core", "chromium": "chromium/chromium", "v8": "v8/v8"}
# Desktop users get a release only when it carries a desktop package; some
# releases are for phones alone.
DESKTOP_ASSET = "Brave-Browser-arm64.dmg"
PHONE_ASSET = re.compile(r"^brave-core-ios-|\.(apk|aab)(\.|$)")


def pin(name):
    return (ROOT / f"browser/config/{name}.rev").read_text().strip()


def api(path):
    return json.loads(subprocess.run(["gh", "api", path], capture_output=True, text=True, check=True).stdout)


def number(tag):
    return tuple(int(part) for part in tag.removeprefix("v").split("."))


def is_desktop(release):
    """Whether a release is a stable desktop one.

    Brave marks its channel only in the title and its platform only in the
    package names. A release that fits none of the known forms stops the report:
    leaving it out would call an old pin current.
    """
    tag, title = release["tag_name"], release["name"] or ""
    channel = re.match(r"(Release|Beta|Nightly) v", title)
    if not channel:
        raise SystemExit(f"Brave's release {tag} has the title {title.strip()!r}, which names no channel this check "
                         "knows, so nothing was compared. Update is_desktop in tools/check-brave-currency.py")
    if channel[1] != "Release":
        return False
    names = [asset["name"] for asset in release["assets"]]
    if DESKTOP_ASSET in names:
        return True
    if names and all(PHONE_ASSET.search(name) for name in names):
        return False
    raise SystemExit(f"Brave's stable release {tag} has no {DESKTOP_ASSET} and is not for phones alone, so nothing was "
                     "compared. Its packages were renamed or are still being uploaded")


def stable_releases(oldest):
    """Every stable desktop release back to the given tag, oldest first."""
    found = []
    marked = api("repos/brave/brave-browser/releases/latest")
    for page in range(1, 30):
        batch = api(f"repos/brave/brave-browser/releases?per_page=100&page={page}")
        for release in batch:
            if (not release["prerelease"] and not release["draft"]
                    and re.fullmatch(r"v\d+\.\d+\.\d+", release["tag_name"])
                    and number(release["tag_name"]) >= number(oldest) and is_desktop(release)):
                found.append(release)
        if not batch or any(release["tag_name"] == oldest for release in batch):
            break
    # GitHub's own mark for the latest release is a second opinion on the list.
    if not found or (marked["tag_name"] not in [release["tag_name"] for release in found]
                     and (not re.fullmatch(r"v\d+\.\d+\.\d+", marked["tag_name"]) or is_desktop(marked))):
        raise SystemExit(f"GitHub marks {marked['tag_name']} as Brave's latest release, and this check recognised "
                         f"{len(found)} stable desktop releases without it, so nothing was compared")
    return sorted(found, key=lambda release: number(release["tag_name"]))


def download(url):
    """The body of a public file, or None when it does not exist."""
    for attempt in range(5):
        try:
            with urllib.request.urlopen(url, timeout=60) as response:
                return response.read()
        except urllib.error.HTTPError as error:
            if error.code == 404:
                return None
            if error.code not in (429, 500, 502, 503, 504) or attempt == 4:
                raise
        except (urllib.error.URLError, TimeoutError):
            if attempt == 4:
                raise
        time.sleep(2 ** (attempt + 1))
    return None


def source(owner, revision, path):
    return download(f"{RAW}/{REPOSITORIES[owner]}/{revision}/{path}")


def required(owner, revision, path):
    """A file every revision has. Without it the mirror lacks the revision itself."""
    body = source(owner, revision, path)
    if body is None:
        raise SystemExit(f"GitHub has no {path} in {owner} {revision}, so nothing was checked")
    return body.decode()


def upstream(tag):
    """The three source revisions of a Brave release."""
    package = json.loads(required("brave-core", tag, "package.json"))
    chromium = package["config"]["projects"]["chrome"]["tag"]
    v8 = re.search(r"'v8_revision': '([0-9a-f]{40})'", required("chromium", chromium, "DEPS"))[1]
    required("v8", v8, "include/v8-version.h")
    return {"brave-core": tag, "chromium": chromium, "v8": v8}


def brave_patch(owner, revisions):
    """Brave patches Chromium and V8 itself, one file a patch, before ours apply."""
    folder = {"chromium": "patches", "v8": "patches/v8"}.get(owner)
    if folder is None:
        return lambda path: None
    return lambda path: source(
        "brave-core", revisions["brave-core"], f"{folder}/{path.replace('/', '-')}.patch")


def replay(owner, patches, revisions):
    """Apply one ordered stack to the upstream files it touches.

    Returns the files that need a hand as (patch, path, reason), and the names of
    the patches with no conflict and nothing that waits on one. Once a patch
    fails in a file, the later patches of that file cannot be judged.
    """
    paths = [str(path) for path in patch_paths(patches)]
    with ThreadPoolExecutor(8) as pool:
        contents = list(pool.map(lambda path: source(owner, revisions[owner], path), paths))
        own = list(pool.map(brave_patch(owner, revisions), paths))
    conflicts, held = [], set()
    with tempfile.TemporaryDirectory(prefix="reb-currency-") as directory:
        def git(*arguments, check=True, content=None):
            return subprocess.run(["git", "-C", directory, *arguments], input=content,
                                  capture_output=True, check=check)

        git("init", "-q")
        for path, content in zip(paths, contents):
            if content is not None:
                target = Path(directory) / path
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(content)
        git("add", "-A", "-f")
        broken = set()
        for path, patch in zip(paths, own):
            if patch and git("apply", "--cached", "-", check=False, content=patch).returncode:
                conflicts.append(("Brave's own patch", path, "did not apply, so this file was not checked"))
                broken.add(path)
        present = {path for path, content in zip(paths, contents) if content is not None}
        for patch in patches:
            for path in map(str, patch_paths([patch])):
                if path in broken:
                    held.add(patch.name)
                    continue
                result = git("apply", "--cached", f"--include={path}", "--", str(patch), check=False)
                if result.returncode:
                    broken.add(path)
                    held.add(patch.name)
                    reason = ("the file is gone upstream" if path not in present
                              and b"does not exist" in result.stderr else "the lines around the change moved or changed")
                    conflicts.append((patch.name, path, reason))
    return len(paths), conflicts, [patch.name for patch in patches if patch.name not in held]


def overlay_collisions(tag):
    """Files Brave added at a path where our overlay already puts one."""
    root = ROOT / "browser/integration/brave/overlay"
    paths = [str(path.relative_to(root)) for path in sorted(root.rglob("*")) if path.is_file()]
    with ThreadPoolExecutor(8) as pool:
        bodies = list(pool.map(lambda path: source("brave-core", tag, path), paths))
    return [path for path, body in zip(paths, bodies) if body is not None]


def days(start, end):
    return (end - datetime.fromisoformat(start.replace("Z", "+00:00"))).days


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--target", metavar="TAG", help="replay on this Brave tag instead of the latest stable")
    parser.add_argument("--summary", help="also append the report to this file, such as $GITHUB_STEP_SUMMARY")
    options = parser.parse_args()
    pinned = pin("brave-core")
    releases = stable_releases(pinned)
    tags = [release["tag_name"] for release in releases]
    latest = releases[-1]
    newer = [release for release in releases if number(release["tag_name"]) > number(pinned)]
    now = datetime.now(timezone.utc)
    target = options.target or latest["tag_name"]
    revisions = upstream(target)
    lines = ["## Brave pin against stable", ""]
    if newer:
        minor = len({number(release["tag_name"])[:2] for release in newer} - {number(pinned)[:2]})
        lines += [
            f"- Pinned: Brave {pinned}, Chromium {pin('chromium')}.",
            f"- Latest stable: Brave {latest['tag_name']}, published {latest['published_at'][:10]}.",
            f"- Behind by {len(newer)} desktop releases, {minor} of them a new minor version.",
            f"- Out of date for {days(newer[0]['published_at'], now)} days, since {newer[0]['tag_name']}.",
        ]
    else:
        lines.append(f"- Pinned: Brave {pinned}, which is the latest stable release.")
    if pinned not in tags:
        lines.append(f"- {pinned} is not among the stable desktop releases, so the count starts at the next one.")
    lines += ["", f"### Patches on Brave {target}, Chromium {revisions['chromium']}, V8 {revisions['v8'][:12]}", ""]
    failed = 0
    for owner, patches in stacks(ROOT).items():
        touched, conflicts, clean = replay(owner, patches, revisions)
        failed += len(conflicts)
        lines.append(f"- {owner}: {len(clean)} of {len(patches)} patches apply, "
                     f"{len(conflicts)} of {touched} files need a hand")
        lines += [f"  - `{path}`, first in `{name}`: {reason}" for name, path, reason in conflicts]
    for path in overlay_collisions(target):
        failed += 1
        lines.append(f"- overlay: Brave now has its own `{path}`")
    lines += ["", ("Every patch applies. That is not a build: compile it before moving the pin."
                   if not failed else f"{failed} files need work before the pin can move. A later patch of the same file is judged only after that.")]
    report = "\n".join(lines) + "\n"
    print(report, end="")
    if options.summary:
        with open(options.summary, "a", encoding="utf-8") as handle:
            handle.write(report)
    return 0


if __name__ == "__main__":
    os.environ.setdefault("GIT_CONFIG_GLOBAL", os.devnull)
    sys.exit(main())
