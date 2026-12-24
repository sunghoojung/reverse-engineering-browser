"""A replay program for the tests of the release scripts: every file of the real one,
with other content. Nothing in it can be run."""
import json
import os
from pathlib import Path

import replay_package


PINS = {"brave_core": "v1.99.57", "chromium": "157.0.8103.79", "v8": "307108153d1e", "depot_tools": "1afcf0756e47"}


def write_folder(folder, **about):
    """`about` replaces parts of the record, so that a test can make it another one."""
    folder = Path(folder)
    folder.mkdir(parents=True)
    for name in replay_package.FILES:
        (folder / name).write_bytes(f"synthetic {name} of {about.get('sources', 'a19ba7a2')}".encode())
    os.chmod(folder / replay_package.PROGRAM, 0o755)
    record = {
        "schema": replay_package.SCHEMA, "release": "v0.6.2", "platform": "macOS arm64",
        "build_source_commit": "b" * 40, "browser_cdhash": "c" * 40, "pins": PINS, "v8_version": "15.7.112.43",
        "v8_patches": [{"name": "0056-name-the-sources-of-a-recording.patch", "sha256": "d" * 64}],
        "sources": "a19ba7a2",
        "files": {name: {"sha256": replay_package.digest_file(folder / name),
                         "size_bytes": (folder / name).stat().st_size} for name in replay_package.FILES},
        **about,
    }
    write_record(folder, record)
    return record


def write_record(folder, record):
    (Path(folder) / replay_package.RECORD).write_text(json.dumps(record, indent=1) + "\n")


def write_archive(folder, into, release="v0.6.2"):
    archive = Path(into) / f"reb-replay-{release}-macos-arm64.zip"
    replay_package.write_archive(folder, archive)
    return archive


def provenance_entry(archive, record):
    """What tools/write-brave-provenance.py puts into the browser's record."""
    return {"artifact": archive.name, "sha256": replay_package.digest_file(archive),
            "size_bytes": archive.stat().st_size, "record": record}
