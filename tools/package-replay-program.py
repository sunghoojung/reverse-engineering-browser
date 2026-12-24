#!/usr/bin/env python3
"""Packs the replay program of a release browser, after it has played a recording of it.

  tools/package-replay-program.py v0.6.2 \\
      --build <src>/out/Static_arm64 --source-commit <full build commit> \\
      --browser "<extracted>/Brave Browser Development.app" \\
      --globals <what collect.mjs left> --session <session folder> \\
      --confirm-offline-execution [--output build]

It writes reb-replay-<version>-macos-arm64.zip and changes nothing else. The build
folder is only read: `autoninja -C out/Static_arm64 v8:reb-replay` leaves the program
and V8's two data files there.

Four things have to be of one browser, and each is looked at. The dumps of the globals
(`tools/global-shape/collect.mjs --page full --constants`) carry the CDHash of the app
they were made in. The session is one the browser recorded, light or complete, of pages
that cover a document: the packed program replays each of its threads, and has to match
every one with those dumps. The digest of the V8 sources the browser wrote into that
recording has to be the program's own.

A replay runs the page's recorded code again, so it asks for that confirmation, as
tools/replay-recording.py does. The replays it makes are removed again.

The program is packed without its local symbols, a third of its size, and signed again,
as macOS runs no arm64 program whose signature is broken. It gets the notices of V8, of
what V8 is built from and of Rust's standard library.

tools/write-brave-provenance.py --replay takes the ZIP into the browser's provenance,
which the release pins.
"""
import argparse
import html.parser
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import replay_package as package  # noqa: E402
from replay_package import Refused  # noqa: E402


ROOT = Path(__file__).resolve().parents[1]
REPOSITORY = "https://github.com/sunghoojung/reverse-engineering-browser"
V8_PATCHES = "browser/integration/brave/patches/v8"
PIN_FILES = {name: f"browser/config/{file}.rev" for name, file in (
    ("brave_core", "brave-core"), ("chromium", "chromium"), ("v8", "v8"), ("depot_tools", "depot_tools"))}
REPLAYS = "recording-replays"
# collect.mjs names each dump after its page. The page's is window.json for a replay.
COLLECTED = {name: "full.json" if name == "window.json" else name for name in package.GLOBALS}
WITH_GRAPHICS = [name for name in package.GLOBALS if name != "audio-worklet.json"]
# An extension that WebGL has only on a graphics processor of Apple. Every Mac this
# release runs on has one, with the same extensions. A virtual machine and a browser
# without a GPU have fewer, and a page that uses another one is then refused.
APPLE_GRAPHICS = "webgl.WEBGL_compressed_texture_pvrtc"
# Chromium's own tool names what the target depends on. These it does not walk to by
# itself, and V8 keeps notices beside code it holds a copy of.
THIRD_PARTY = ["v8", "third_party/libc++", "third_party/libc++abi", "third_party/compiler-rt",
               "base/third_party/symbolize"]
V8_NOTICES = ["LICENSE", "LICENSE.strongtalk", "LICENSE.fdlibm", "third_party/rapidhash-v8/LICENSE",
              "third_party/siphash/LICENSE", "third_party/utf8-decoder/LICENSE", "third_party/v8/builtins/LICENSE",
              "third_party/v8/codegen/LICENSE", "third_party/wasm-api/LICENSE"]
RUST_NOTICES = "third_party/rust-toolchain/share/doc/rustc/COPYRIGHT-library.html"


def output_of(command, **options):
    result = subprocess.run([str(part) for part in command], capture_output=True, **options)
    if result.returncode != 0:
        raise Refused(f"{Path(str(command[0])).name} failed: {result.stderr.decode(errors='replace').strip()[-2000:]}")
    return result.stdout


def at_commit(root, commit):
    """The pins and the V8 patches of the commit, not of the working tree."""
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise Refused("The build source must be a full 40-character commit SHA")
    pins = {name: output_of(["git", "show", f"{commit}:{path}"], cwd=root).decode().strip()
            for name, path in PIN_FILES.items()}
    listed = output_of(["git", "ls-tree", "--name-only", commit, f"{V8_PATCHES}/"], cwd=root).decode().splitlines()
    patches = [{"name": Path(path).name, "sha256": package.digest(output_of(["git", "show", f"{commit}:{path}"], cwd=root))}
               for path in sorted(listed) if path.endswith(".patch")]
    return pins, patches


def cdhash(app):
    said = subprocess.run(["codesign", "-dvvv", str(app)], capture_output=True, text=True).stderr
    found = re.search(r"^CDHash=([0-9a-f]{40})$", said, re.MULTILINE)
    if found is None:
        raise Refused(f"{app} has no CDHash")
    return found.group(1)


def dump(path, name):
    """One dump as the release takes it, with what the record says of it."""
    try:
        data = path.read_bytes()
        found = json.loads(data)
        of, roots, objects = found["exposure"]["global"], found["roots"], len(found["objects"])
    except (OSError, ValueError, KeyError, TypeError) as why:
        raise Refused(f"{path.name} is no dump of a global: {why}") from None
    if of != package.GLOBALS[name]:
        raise Refused(f"{path.name} is of {of}, and {name} has to be of {package.GLOBALS[name]}")
    if not any("." in root for root in roots):
        raise Refused(f"{path.name} was made without --constants, which a replay needs")
    about = {"objects": objects}
    if name in WITH_GRAPHICS:
        if APPLE_GRAPHICS not in roots:
            raise Refused(f"{path.name} was made without a graphics processor of Apple, so pages that use WebGL "
                          "could not be replayed. Make the dumps on a Mac, not in a virtual machine")
        about["webgl_extensions"] = sum(root.startswith(("webgl.", "webgl2.")) for root in roots)
    return data, about


def dumps(folder, browser_cdhash):
    try:
        made_in = json.loads((folder / "browser.json").read_text())["app_cdhash"]
    except (OSError, ValueError, KeyError, TypeError):
        raise Refused(f"{folder} does not say in browser.json which browser its dumps are of; "
                      "make them with tools/global-shape/collect.mjs --page full --constants") from None
    if made_in != browser_cdhash:
        raise Refused("The dumps were made in another browser than --browser")
    return {name: dump(folder / collected, name) for name, collected in COLLECTED.items()}


class Text(html.parser.HTMLParser):
    """The words of a page, without its styles."""

    BREAKS = {"p", "div", "li", "h1", "h2", "h3", "h4", "pre", "details", "summary", "br", "tr"}

    def __init__(self):
        super().__init__()
        self.parts, self.hidden, self.kept = [], 0, 0

    def handle_starttag(self, tag, attrs):
        self.hidden += tag in ("style", "script")
        self.kept += tag == "pre"
        if tag in self.BREAKS:
            self.parts.append("\n")

    def handle_endtag(self, tag):
        self.hidden -= tag in ("style", "script")
        self.kept -= tag == "pre"

    def handle_data(self, data):
        if not self.hidden:
            self.parts.append(data if self.kept else re.sub(r"\s+", " ", data))


def plain(page):
    parser = Text()
    parser.feed(page)
    return re.sub(r"\n\s*\n+", "\n\n", "".join(parser.parts)).strip()


def notices(source, build, commit, scratch):
    """The notices of everything that is linked into the program."""
    # The tool works beside the output folder it is given, so it gets one of ours.
    own = scratch / "gn" / build.name
    own.mkdir(parents=True)
    shutil.copyfile(build / "args.gn", own / "args.gn")
    # It leaves no compiled Python in the checkout, which the next build's receipt covers.
    environment = dict(os.environ, PYTHONDONTWRITEBYTECODE="1",
                       PYTHONPATH=f"{source / 'brave/script'}:{source / 'brave/script/lib'}")
    xcode = Path("/Applications/Xcode.app/Contents/Developer")
    if "DEVELOPER_DIR" not in environment and xcode.is_dir():
        environment["DEVELOPER_DIR"] = str(xcode)
    said = scratch / "notices.txt"
    output_of([sys.executable, source / "tools/licenses/licenses.py", "license_file", "--gn-out-dir", own,
               "--gn-target", "//v8:reb-replay", "--extra-third-party-dirs", json.dumps(THIRD_PARTY),
               "--format", "txt", said], cwd=source, env=environment, stdin=subprocess.DEVNULL)
    parts = [
        "reb-replay plays a recording of the Brave Browser Development build it is packed for.\n\n"
        "It is V8 with src/reb-replay and the other V8 patches of Origin Trace, whose files are under the\n"
        "Mozilla Public License 2.0 (https://mozilla.org/MPL/2.0/). Their source is\n"
        f"{REPOSITORY}/tree/{commit}/{V8_PATCHES}\n\n"
        "The notices of V8 and of what it is built from follow.",
        said.read_text(),
        *(f"V8, {name}\n\n{(source / 'v8' / name).read_text()}" for name in V8_NOTICES),
        f"Rust's standard library\n\n{plain((source / RUST_NOTICES).read_text())}",
    ]
    return f"\n\n{'=' * 80}\n\n".join(part.strip() for part in parts) + "\n"


def pack_program(source, target, scratch):
    shutil.copyfile(source, target)
    os.chmod(target, 0o755)
    output_of(["xcrun", "strip", "-x", target])
    output_of(["codesign", "--force", "--sign", "-", "--identifier", package.PROGRAM, target])
    output_of(["codesign", "--verify", "--strict", target])
    # It gives its usage and no more: a signature that is not right kills it.
    if subprocess.run([target], capture_output=True, cwd=scratch).returncode < 0:
        raise Refused("macOS does not run the packed program")


def replays_of(session):
    folder = session / REPLAYS
    return {entry.name for entry in os.scandir(folder) if entry.name.isdecimal()} if folder.is_dir() else set()


def played(folder, session):
    """Has the packed program replay every thread of the session. Gives the digest of
    the V8 sources, its version and what was matched."""
    before = replays_of(session)
    command = [sys.executable, ROOT / "tools/replay-recording.py", "--session", session,
               "--program", folder / package.PROGRAM, "--confirm-offline-execution", "--global", folder / "window.json"]
    for name in package.GLOBALS:
        command += ["--worker-global", folder / name] if name != "window.json" else []
    run = subprocess.run([str(part) for part in command], capture_output=True, text=True, stdin=subprocess.DEVNULL)
    made = [session / REPLAYS / name for name in sorted(replays_of(session) - before, key=int)]
    try:
        if run.returncode != 0:
            raise Refused("The packed program does not match the recording of --session: "
                          f"{(run.stdout + run.stderr).strip()[-3000:]}")
        reports = [(json.loads((one / "run.json").read_text()), json.loads((one / "replay.json").read_text()))
                   for one in made]
    finally:
        for one in made:
            shutil.rmtree(one)
    matched = [{"thread_kind": run["thread_kind"], "verdict": run["verdict"]} for run, _ in reports]
    if not any(one["thread_kind"] == 1 for one in matched):
        raise Refused("The session has no document's thread, so nothing says that window.json is right")
    # A match says that this recording needed nothing the two V8 differ in, and this
    # that they do not differ.
    program = reports[0][1].get("sources", {}).get("program")
    version = reports[0][1]["v8"]
    recorded = {report.get("sources", {}).get("recorded") for _, report in reports}
    if program is None:
        raise Refused("The program is older than V8 patch 0056 and names no V8 sources")
    if recorded != {program}:
        raise Refused("The program was not built from the V8 sources of the browser that recorded --session: "
                      f"the program has {program}, the recording {', '.join(map(str, recorded))}")
    return program, version, matched


def pack(options):
    if not options.confirm_offline_execution:
        raise Refused("Packing has the program replay --session, which runs the page's recorded code again on this "
                      "machine. Pass --confirm-offline-execution when that session's authorization covers it")
    if not package.ARCHIVE.fullmatch(f"reb-replay-{options.version}-macos-arm64.zip"):
        raise Refused("Expected one version tag such as v0.6.2")
    archive = options.output / f"reb-replay-{options.version}-macos-arm64.zip"
    if os.path.lexists(archive):
        raise Refused(f"{archive} is there already")
    build = options.build.resolve()
    lacks = [name for name in (package.PROGRAM, *package.DATA, "args.gn") if not (build / name).is_file()]
    if lacks:
        raise Refused(f"{build} has no {', '.join(lacks)}; build v8:reb-replay there")
    pins, patches = at_commit(ROOT, options.source_commit)
    browser = cdhash(options.browser)
    globals_ = dumps(options.globals, browser)
    with tempfile.TemporaryDirectory(prefix="reb-replay-package-") as scratch:
        scratch = Path(scratch).resolve()
        folder = scratch / package.FOLDER
        folder.mkdir()
        pack_program(build / package.PROGRAM, folder / package.PROGRAM, scratch)
        for name in package.DATA:
            shutil.copyfile(build / name, folder / name)
        for name, (data, _) in globals_.items():
            (folder / name).write_bytes(data)
        (folder / package.LICENSES).write_text(notices(build.parents[1], build, options.source_commit, scratch))
        sources, v8, matched = played(folder, options.session.resolve())
        record = {
            "schema": package.SCHEMA,
            "release": options.version,
            "platform": "macOS arm64",
            "build_source_commit": options.source_commit,
            "browser_cdhash": browser,
            "pins": pins,
            "v8_version": v8,
            "v8_patches": patches,
            "sources": sources,
            "files": {name: {"sha256": package.digest_file(folder / name), "size_bytes": (folder / name).stat().st_size}
                      for name in package.FILES},
            "built_program": {"sha256": package.digest_file(build / package.PROGRAM),
                              "size_bytes": (build / package.PROGRAM).stat().st_size},
            "globals": {name: about for name, (_, about) in globals_.items()},
            "played": matched,
        }
        (folder / package.RECORD).write_text(json.dumps(record, indent=1) + "\n")
        options.output.mkdir(parents=True, exist_ok=True)
        package.write_archive(folder, archive)
    package.check_archive(archive)
    return archive, record


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("version")
    parser.add_argument("--build", type=Path, required=True)
    parser.add_argument("--source-commit", required=True)
    parser.add_argument("--browser", type=Path, required=True)
    parser.add_argument("--globals", type=Path, required=True)
    parser.add_argument("--session", type=Path, required=True)
    parser.add_argument("--confirm-offline-execution", action="store_true")
    parser.add_argument("--output", type=Path, default=ROOT / "build")
    archive, record = pack(parser.parse_args(argv))
    print(f"Matched {len(record['played'])} recorded threads; V8 sources {record['sources']}; "
          f"{record['built_program']['size_bytes']} bytes built, {record['files'][package.PROGRAM]['size_bytes']} packed")
    print(f"{package.digest_file(archive)}  {archive}")


if __name__ == "__main__":
    try:
        main()
    except (Refused, OSError) as error:
        sys.exit(f"package-replay-program: {error}")
