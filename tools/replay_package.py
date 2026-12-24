#!/usr/bin/env python3
"""The replay program of a release: what its folder and its ZIP hold, and which
browser it belongs to.

  tools/replay_package.py check FOLDER_OR_ZIP [--browser PROVENANCE.json]
  tools/replay_package.py unpack ZIP --into FOLDER [--browser PROVENANCE.json]

`reb-replay` plays only what the browser build it was built with recorded, so both
come from one build and neither changes without the other. The ZIP is a third asset
of the browser's prerelease, made by tools/package-replay-program.py. It holds one
folder, `reb-replay/`, which a packaged Origin Trace carries in Contents/Resources:
its seal covers the files there, while data in Contents/MacOS has no signature of its
own and breaks a strict check of the app.

`replay-program.json` in that folder is the record: the browser and the commit both
were built from, the V8 patches, the digest of the V8 sources that the browser writes
into each recording, and the digest and size of each other file. Nothing here trusts a
file the record does not name, and nothing is left out of it.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import sys
import tempfile
import zipfile


SCHEMA = "reb-replay-program-v1"
FOLDER = "reb-replay"
RECORD = "replay-program.json"
PROGRAM = "reb-replay"
# V8's own data, which the build leaves beside the program.
DATA = ("icudtl.dat", "snapshot_blob.bin")
# The dump of each kind of global, by the name the backend looks for, with the name of
# the global it has to be of.
GLOBALS = {
    "window.json": "Window",
    "worker.json": "DedicatedWorkerGlobalScope",
    "shared-worker.json": "SharedWorkerGlobalScope",
    "service-worker.json": "ServiceWorkerGlobalScope",
    "audio-worklet.json": "AudioWorkletGlobalScope",
}
LICENSES = "LICENSES.txt"
FILES = (PROGRAM, *DATA, *GLOBALS, LICENSES)
ARCHIVE = re.compile(r"reb-replay-(v[0-9]+\.[0-9]+\.[0-9]+)-macos-arm64\.zip")
APP_RESOURCES = f"Origin Trace.app/Contents/Resources/{FOLDER}"
PINS = ("brave_core", "chromium", "v8", "depot_tools")
SHAPES = {
    "release": r"v[0-9]+\.[0-9]+\.[0-9]+",
    "build_source_commit": r"[0-9a-f]{40}",
    "browser_cdhash": r"[0-9a-f]{40}",
    # Not 0, which a browser without the digest writes.
    "sources": r"(?!00000000)[0-9a-f]{8}",
}
# Every file is held in memory once. The program is 35 MB and a dump 6 MB.
MOST_FILE = 256 << 20
MOST_RECORD = 1 << 20
# A ZIP names no time zone and no year before this one, and the same files give the
# same bytes.
ZIP_TIME = (1980, 1, 1, 0, 0, 0)


class Refused(ValueError):
    """Why this is not the replay program of the browser."""


def digest(data):
    return hashlib.sha256(data).hexdigest()


def digest_file(path):
    result = hashlib.sha256()
    with open(path, "rb") as source:
        for block in iter(lambda: source.read(1 << 20), b""):
            result.update(block)
    return result.hexdigest()


def read_record(data):
    try:
        record = json.loads(data)
    except (ValueError, RecursionError):
        raise Refused(f"{RECORD} is no JSON") from None
    if not isinstance(record, dict) or record.get("schema") != SCHEMA:
        raise Refused(f"{RECORD} is not of schema {SCHEMA}")
    for name, shape in SHAPES.items():
        if not re.fullmatch(shape, str(record.get(name, ""))):
            raise Refused(f"{RECORD} has no valid {name}")
    pins = record.get("pins")
    if not isinstance(pins, dict) or set(pins) != set(PINS) or not all(isinstance(pin, str) for pin in pins.values()):
        raise Refused(f"{RECORD} has no valid pins")
    patches = record.get("v8_patches")
    if not isinstance(patches, list) or not patches or not all(
            isinstance(patch, dict) and re.fullmatch(r"[0-9]{4}-[a-z0-9-]+\.patch", str(patch.get("name")))
            and re.fullmatch(r"[0-9a-f]{64}", str(patch.get("sha256"))) for patch in patches):
        raise Refused(f"{RECORD} does not name the V8 patches")
    files = record.get("files")
    if not isinstance(files, dict) or set(files) != set(FILES):
        raise Refused(f"{RECORD} does not name exactly the files of a replay program")
    for name, file in files.items():
        if (not isinstance(file, dict) or not re.fullmatch(r"[0-9a-f]{64}", str(file.get("sha256")))
                or type(file.get("size_bytes")) is not int or not 0 < file["size_bytes"] <= MOST_FILE):
            raise Refused(f"{RECORD} has no digest and size of {name}")
    return record


def check(names, read):
    """The record of the files `names`, each of which `read(name, most)` gives."""
    names = sorted(names)
    if RECORD not in names:
        raise Refused(f"There is no {RECORD}")
    record = read_record(read(RECORD, MOST_RECORD))
    expected = sorted([RECORD, *FILES])
    if names != expected:
        lacks = [name for name in expected if name not in names]
        more = sorted({name for name in names if name not in expected or names.count(name) > 1})
        raise Refused("; ".join(
            ([f"it lacks {', '.join(lacks)}"] if lacks else []) + ([f"it also has {', '.join(more)}"] if more else [])))
    for name, file in record["files"].items():
        data = read(name, file["size_bytes"])
        if len(data) != file["size_bytes"] or digest(data) != file["sha256"]:
            raise Refused(f"{name} is not the file {RECORD} names")
    return record


def check_folder(folder):
    folder = Path(folder)
    if folder.is_symlink() or not folder.is_dir():
        raise Refused(f"There is no folder {folder}")

    def read(name, most):
        with open(folder / name, "rb") as file:
            return file.read(most + 1)

    names = os.listdir(folder)
    for name in names:
        if not stat.S_ISREG(os.lstat(folder / name).st_mode):
            raise Refused(f"{name} is no regular file")
    record = check(names, read)
    if not os.access(folder / PROGRAM, os.X_OK):
        raise Refused(f"{PROGRAM} cannot be run")
    return record


def members(archive, prefix):
    """The files under a folder of a ZIP: name to entry. A name twice is refused, as
    which of the two an extractor keeps is its own choice."""
    found = {}
    for entry in archive.infolist():
        if entry.is_dir() or not entry.filename.startswith(prefix + "/"):
            continue
        name = entry.filename[len(prefix) + 1:]
        if name in found:
            raise Refused(f"{entry.filename} is in the ZIP twice")
        if stat.S_IFMT(entry.external_attr >> 16) not in (0, stat.S_IFREG):
            raise Refused(f"{entry.filename} is no regular file")
        found[name] = entry
    return found


def check_members(archive, found):
    def read(name, most):
        with archive.open(found[name]) as file:
            return file.read(most + 1)

    return check(found, read)


def opened(path):
    try:
        return zipfile.ZipFile(path)
    except (zipfile.BadZipFile, OSError) as why:
        raise Refused(f"{Path(path).name} cannot be read as a ZIP: {why}") from None


def check_archive(path):
    path = Path(path)
    named = ARCHIVE.fullmatch(path.name)
    if named is None or path.is_symlink() or not path.is_file():
        raise Refused("Expected a regular reb-replay-vX.Y.Z-macos-arm64.zip")
    with opened(path) as archive:
        found = members(archive, FOLDER)
        if len(found) != len(archive.infolist()):
            raise Refused(f"{path.name} holds more than the files of {FOLDER}/")
        record = check_members(archive, found)
    if record["release"] != named.group(1):
        raise Refused(f"{path.name} holds the replay program of {record['release']}")
    return record


def in_app(path):
    """The record of the replay program in the ZIP of a packaged Origin Trace, or
    None when the app carries none."""
    with opened(path) as archive:
        found = members(archive, APP_RESOURCES)
        return check_members(archive, found) if found else None


def write_archive(folder, path):
    """The same files always give the same ZIP. An existing one is never replaced."""
    check_folder(folder)
    path = Path(path)
    with tempfile.NamedTemporaryFile(dir=path.parent, prefix=f".{path.name}.", delete=False) as target:
        temporary = Path(target.name)
    try:
        with zipfile.ZipFile(temporary, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
            for name in sorted([RECORD, *FILES]):
                entry = zipfile.ZipInfo(f"{FOLDER}/{name}", ZIP_TIME)
                entry.create_system = 3
                entry.external_attr = (stat.S_IFREG | (0o755 if name == PROGRAM else 0o644)) << 16
                entry.compress_type = zipfile.ZIP_DEFLATED
                archive.writestr(entry, (Path(folder) / name).read_bytes())
        os.chmod(temporary, 0o644)
        os.link(temporary, path)
    finally:
        temporary.unlink()


def unpack(path, into):
    """Writes `into`/reb-replay, whole or not at all, and never over another."""
    record = check_archive(path)
    into = Path(into)
    if os.path.lexists(into / FOLDER):
        raise Refused(f"{into / FOLDER} is there already")
    into.mkdir(parents=True, exist_ok=True)
    staging = Path(tempfile.mkdtemp(dir=into, prefix=f".{FOLDER}."))
    try:
        with opened(path) as archive:
            for name, entry in members(archive, FOLDER).items():
                (staging / name).write_bytes(archive.read(entry))
                os.chmod(staging / name, 0o755 if name == PROGRAM else 0o644)
        os.chmod(staging, 0o755)
        check_folder(staging)
        os.rename(staging, into / FOLDER)
    finally:
        shutil.rmtree(staging, ignore_errors=True)
    return record


def belongs(record, browser):
    """Refuses a replay program that is not the one of the browser this provenance is
    of. `browser` is what tools/write-brave-provenance.py writes."""
    of = {"release": browser.get("release"), "build_source_commit": browser.get("build_source_commit"),
          "browser_cdhash": browser.get("app_cdhash"), "pins": browser.get("pins")}
    other = [name for name, value in of.items() if record[name] != value]
    if other:
        raise Refused(f"The replay program is of another browser build: it has another {', '.join(other)}")


def recorded(record, browser):
    """Refuses it when the browser's provenance names another replay program, or none."""
    belongs(record, browser)
    named = browser.get("replay_program")
    if not isinstance(named, dict) or named.get("record") != record:
        raise Refused("The browser's provenance does not record this replay program")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("check", "unpack"):
        command = commands.add_parser(name)
        command.add_argument("path", type=Path)
        command.add_argument("--browser", type=Path, help="the provenance of the browser it has to belong to")
        if name == "unpack":
            command.add_argument("--into", type=Path, required=True)
    options = parser.parse_args(argv)
    record = check_folder(options.path) if options.path.is_dir() else check_archive(options.path)
    if options.browser:
        recorded(record, json.loads(options.browser.read_text()))
    if options.command == "unpack":
        unpack(options.path, options.into)
    print(f"The replay program of the {record['release']} browser, V8 sources {record['sources']}: "
          f"{len(record['files'])} files as recorded")


if __name__ == "__main__":
    try:
        main()
    except (Refused, OSError) as error:
        sys.exit(f"replay_package: {error}")
