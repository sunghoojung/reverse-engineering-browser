"""Runs a browser against the probe page, each time with a new profile."""

import hashlib
import hmac
import json
import mmap
import os
from pathlib import Path
import plistlib
import re
import secrets
import shutil
import signal
import subprocess
import tempfile
import time

from .facts import failed, rule
from .server import PAGE, ProbeServer

ROOT = Path(__file__).resolve().parents[2]
SCHEMA = "reb-brave-parity-v2"
# What a browser needs to start unattended with an empty profile: no welcome
# page, no default-browser question, no Keychain dialog. The live session
# launcher passes the same three.
UNATTENDED = ["--no-first-run", "--no-default-browser-check", "--use-mock-keychain"]
RESULT_SECONDS = 180
# A session reads its Brave for the V8 flags first, slow on a busy machine.
START_SECONDS = 120
# The component that holds Brave's default ad and tracker list.
DEFAULT_FILTERS = "iodkpdagapdfkphljnddpjlldadblomo"
COMPONENT_SECONDS = 900
# Conditions that Chromium and V8 test only in a DCHECK. A build with debug
# checks carries their text for its crash message; one without has no use for it.
DEBUG_CHECK_TEXTS = {"chromium": b"CalledOnValidThread()", "v8": b"!isolate->has_exception()"}
# As low as a session goes: one category, every optional capture off.
LOW_CAPTURE = {
    "REB_CAPTURE_CATEGORY_MASK": "1", "REB_NATIVE_QUIET_MODE": "0",
    "REB_NATIVE_WASM_DISPATCH": "0", "REB_NATIVE_WASM_CALL_INDIRECT": "0",
    "REB_NATIVE_REQUEST_STACKS": "0", "REB_CAPTURE_CANVAS_IMAGES": "0",
    "REB_CAPTURE_REQUEST_CONTENT": "0", "REB_CONSOLE_DOCUMENT_START": "0",
}


def browser_binary(path):
    """The executable of an app bundle, or the executable itself."""
    path = Path(path).resolve()
    if path.suffix == ".app":
        with (path / "Contents/Info.plist").open("rb") as handle:
            path = path / "Contents/MacOS" / plistlib.load(handle)["CFBundleExecutable"]
    if not os.access(path, os.X_OK):
        raise SystemExit(f"Not a browser executable: {path}")
    return path


def debug_checks(binary):
    """Whether Chromium's and V8's debug checks are compiled into a browser.

    The version cannot say it: two builds of one pin report the same version.
    """
    found = dict.fromkeys(DEBUG_CHECK_TEXTS, False)
    frameworks = binary.resolve().parent.parent / "Frameworks"
    code = [path for path in frameworks.rglob("*") if path.is_file() and not path.is_symlink()
            and path.stat().st_size and (path.suffix == ".dylib" or os.access(path, os.X_OK))]
    if not code:
        raise SystemExit(f"No browser code beside {binary}, so its debug checks cannot be read")
    for path in code:
        with path.open("rb") as handle, mmap.mmap(handle.fileno(), 0, access=mmap.ACCESS_READ) as content:
            for name, text in DEBUG_CHECK_TEXTS.items():
                found[name] = found[name] or content.find(text) >= 0
    return found


def load_key(path):
    """The private key of the digests, made once. Collections compare only under one key."""
    if not path.exists():
        descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(descriptor, "w") as handle:
            handle.write(secrets.token_hex(32))
    return bytes.fromhex(path.read_text().strip())


def protect(facts, key):
    """Replace every value that could describe this machine with a keyed digest."""
    kept = {}
    for name, value in facts.items():
        if failed(name, value):
            # Kept readable, or a comparison would take two failures for one answer.
            value = value.split(":")[0]
        elif rule(name).digest:
            text = json.dumps(value, sort_keys=True).encode()
            value = "digest:" + hmac.new(key, text, hashlib.sha256).hexdigest()[:16]
        kept[name] = value
    return kept


def stop(process, grace=20):
    if process.poll() is None:
        process.send_signal(signal.SIGTERM)
        try:
            process.wait(grace)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def wait_for(ready, seconds, process, what):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if ready():
            return
        if process.poll() is not None:
            raise SystemExit(f"The browser ended with status {process.returncode} while waiting until {what}")
        time.sleep(0.1)
    raise SystemExit(f"Timed out after {seconds} seconds waiting until {what}")


def open_page(binary, profile, process):
    """Open the probe in a running browser the way a session opens a page."""
    server = ProbeServer()
    try:
        lock = profile / "SingletonLock"
        wait_for(lock.is_symlink, START_SECONDS, process, "the browser opened its profile")
        time.sleep(2)
        subprocess.run([binary, f"--user-data-dir={profile}", *UNATTENDED, server.url],
                       check=False, timeout=30, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        wait_for(server.finished.is_set, RESULT_SECONDS, process, "the page reported")
        return dict(server.facts)
    finally:
        server.close()


def run_plain(binary, flags, scratch, components):
    profile = scratch / "profile"
    if components:
        install_components(components, profile)
    with (scratch / "browser.log").open("wb") as log:
        process = subprocess.Popen([binary, f"--user-data-dir={profile}", *UNATTENDED, *flags],
                                   stdout=log, stderr=log)
        try:
            return open_page(binary, profile, process)
        finally:
            stop(process)


def run_session(binary, capture, scratch):
    """One run through the live session launcher, viewer window left closed."""
    profile = scratch / "profile"
    environment = {name: value for name, value in os.environ.items() if not name.startswith("REB_")}
    environment.update({
        "REB_BRAVE_BINARY": str(binary), "REB_BRAVE_PROFILE": str(profile),
        "REB_LIVE_SESSION_ROOT": str(scratch / "sessions/live"),
        "REB_ACTIVE_ENDPOINT_FILE": str(scratch / "endpoint"),
        "REB_OPEN_COMMAND": "/usr/bin/true", "REB_ORIGIN_TRACE_APP": str(scratch),
        **(LOW_CAPTURE if capture == "low" else {}),
    })
    with (scratch / "browser.log").open("wb") as log:
        process = subprocess.Popen([ROOT / "scripts/run-live-session.sh"], env=environment, stdout=log, stderr=log)
        try:
            return open_page(binary, profile, process)
        finally:
            stop(process, 60)


def install_components(source, profile):
    """Put prepared components where Brave looks for the ones it downloaded."""
    shutil.copytree(source, profile, dirs_exist_ok=True)


def prepare_components(options):
    """Let an official Brave download its components, and keep the ones Shields reads."""
    binary = browser_binary(options.browser)
    output = Path(options.out)
    if output.exists():
        raise SystemExit(f"{output} already exists; move it away to replace it")
    with tempfile.TemporaryDirectory(prefix="reb-parity-") as directory:
        profile = Path(directory).resolve() / "profile"
        process = subprocess.Popen([binary, f"--user-data-dir={profile}", *UNATTENDED, "--component-updater=fast-update"],
                                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            print("Waiting for Brave to download its filter lists, about five minutes", flush=True)
            wait_for(lambda: any(profile.glob(f"{DEFAULT_FILTERS}/*/list.txt")), COMPONENT_SECONDS, process,
                     "its default filter list arrived. A build without Brave's service key gets none")
            time.sleep(30)  # The smaller lists arrive with it, one after another.
        finally:
            stop(process)
        staged = Path(directory) / "components"
        for manifest in sorted(profile.glob("*/*/manifest.json")):
            name = json.loads(manifest.read_text())["name"]
            identifier, version = manifest.parent.parent.name, manifest.parent.name
            if re.fullmatch("[a-p]{32}", identifier) and not re.search("NTP|Ads Resources", name):
                shutil.copytree(manifest.parent, staged / identifier / version)
                print(f"{version}  {name}")
        # Copied beside the destination and renamed: the folder exists whole or not at all.
        output.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(prefix=f".{output.name}-", dir=output.parent) as beside:
            shutil.copytree(staged, Path(beside) / "components")
            (Path(beside) / "components").rename(output)


def page_digest():
    """Line numbers of the page are inside its stack facts, so only one page compares."""
    return hashlib.sha256(b"".join(path.read_bytes() for path in sorted(PAGE.iterdir()))).hexdigest()[:16]


def collect(options):
    binary = browser_binary(options.browser)
    output = Path(options.out)
    output.parent.mkdir(parents=True, exist_ok=True)
    components = Path(options.components) if options.components else None
    key = load_key(Path(options.key) if options.key else output.parent / "parity.key")
    version = subprocess.run([binary, "--version"], capture_output=True, text=True, check=True).stdout.strip()
    checks = debug_checks(binary)
    runs = []
    with tempfile.TemporaryDirectory(prefix="reb-parity-") as directory:
        directory = Path(directory).resolve()
        for index in range(options.runs):
            scratch = directory / f"run-{index}"
            scratch.mkdir()
            try:
                facts = (run_session(binary, options.session, scratch) if options.session
                         else run_plain(binary, options.flag, scratch, components))
            except SystemExit:
                print((scratch / "browser.log").read_text(errors="replace")[-2000:])
                raise
            runs.append(protect(facts, key))
            print(f"{version}: run {index + 1} of {options.runs}, {len(facts)} facts", flush=True)
    names = sorted({name for run in runs for name in run})
    facts = {}
    for name in names:
        values = [run.get(name, "not reported") for run in runs]
        # Identical runs are stored once: the surface alone is a megabyte.
        facts[name] = values[:1] if all(value == values[0] for value in values) else values
    output.write_text(json.dumps({
        "schema": SCHEMA, "version": version, "runs": len(runs), "session": options.session,
        "flags": options.flag, "unattended_flags": UNATTENDED, "components": bool(components),
        "debug_checks": checks,
        "page": page_digest(), "key_check": hmac.new(key, b"reb-brave-parity", hashlib.sha256).hexdigest()[:16],
        "facts": facts,
    }, indent=1, sort_keys=True) + "\n")
