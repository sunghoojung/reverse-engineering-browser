#!/usr/bin/env python3
"""Record the tested companion/browser pair and its release notes."""

import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import replay_package  # noqa: E402


REPOSITORY = "https://github.com/sunghoojung/reverse-engineering-browser"
PIN_SCRIPT = "scripts/prepare-release-brave.sh"
PIN_BEGIN = "# BEGIN reviewed paired browser pin"
PIN_END = "# END reviewed paired browser pin"
PIN_SHAPES = {
    "brave_name": r"Brave-Browser-Development-(v[0-9]+\.[0-9]+\.[0-9]+)-macos-arm64",
    "source_url": re.escape(REPOSITORY) + r"/releases/download/[A-Za-z0-9._-]+",
    "brave_sha256": r"[0-9a-f]{64}",
    "provenance_sha256": r"[0-9a-f]{64}",
    # `none` for a browser that was published without a replay program.
    "replay_sha256": r"[0-9a-f]{64}|none",
    "build_source": r"[0-9a-f]{40}",
}
PROVENANCE_SCHEMA = "reb-brave-distribution-provenance-v1"
# The release before this one and the browser pins it paired, for the notes'
# heading and browser line. A new build from the same pins is described as a
# rebuild, not as an upgrade.
PREVIOUS_RELEASE = "v0.6.1"
PREVIOUS_PINS = {"brave_core": "v1.99.57", "chromium": "157.0.8103.79"}
# What the notes may say the new browser build captures. Each claim is behavior
# a live session on that exact build has to show, so it starts here, pending,
# and stays out of the notes. The runbook in docs/development/paired-release.md
# runs each one (steps 6 and 7 and "The replay program"); move a claim to
# ACCEPTED_LIVE only with that evidence, rewritten to what the run showed, and
# delete one that did not hold. A pair is not recorded while any claim is still
# pending. Claims a previous build showed are not carried over: a claim that
# must hold again on this build is pending again.
PENDING_LIVE = ()
# Every claim below is about the browser of the extracted ZIP and was shown on it on
# 2026-12-24. Each one names the command that showed it.
ACCEPTED_LIVE = (
    # Step 6 and the first row of step 7.
    "The extracted ZIP passed the native Console runtime gate "
    "(`tools/check-native-console.py --browser`), which ran real page code and stopped an "
    "endless loop, and `tools/check-compiled-script-capture.py`: in all 29 cases, one for each "
    "way a script reaches V8, the script was stored with its text, its origin and its outcome.",
    # LIVE_ACCEPTANCE_SESSION=all, one session after the other. Its summary lines count them.
    "`tools/check-live-acceptance.py` passed all 204 automatic cases of its 15 sessions on "
    "owned local pages: headers, cookies and whole bodies, tabs, request stacks, Wasm sampling "
    "and every-record Wasm, workers, a session without content, the disk reserve, and the "
    "sessions named below. Eight more of its cases need a person or an HTTPS server and are "
    "not claimed here.",
    # Session `exchanges`.
    "Beside what the test server saw (`exchanges`), Traffic had each CORS preflight, what a "
    "service worker answered, the reason for every request the page's policy or the "
    "browser refused, and the script line behind loads the browser started later.",
    # Session `sockets`.
    "The WebSockets of a page, its workers and a `WebSocketStream` (`sockets`) held the "
    "messages the test server sent and received, in order and whole, with the side that "
    "ended each connection. A session without content kept no byte of a message.",
    # Sessions `ends` and `accounts`.
    "Seven ways to end a session or a page (`ends`), a killed page process among them, left "
    "an end record for every stream, and the page's last cookie reads were counted or named "
    "as lost. In a session that reached its time limit (`accounts`) the kept and the skipped "
    "Wasm steps added up to the 4.8 billion steps the page made.",
    # Session `pausing`, with the Accessibility permission: none of its cases was skipped.
    "With the pausing debugger on (`pausing`), a pause stopped the document it was asked "
    "for and no other, a page that left while it was stopped still ran its last listeners, "
    "and the Console answered after a page that kept navigating and one that was busy.",
    # Session `recorded`, then tools/first-real-recording.py with the packed reb-replay,
    # once as it is and once with --light.
    "A complete recording of two tabs (`recorded`) ended whole and was read back. "
    "`tools/first-real-recording.py` recorded its seven owned pages, complete and light, and "
    "the `reb-replay` that ships in this app replayed every thread of them as `matched`.",
    # tools/first-real-recording.py --site-shapes, without and with --light.
    "The same check with `--site-shapes` passed for all 124 small pages that each do one "
    "thing real sites do, recorded complete and light by this browser and replayed. Outside "
    "them one page is known that a complete recording does not replay: it finds to the single "
    "bracket how deep V8's parser gets before its stack is full. The replay says that it "
    "stopped there.",
    # tools/check-packaged-replay.py on the app built with the packed program.
    "The packaged app found the VM of an owned page in a light recording and read its 28,600 "
    "steps with nothing but what it ships (`tools/check-packaged-replay.py`).",
    # tools/check-twin-runs.py --only none,content,no-wasm,default --runs 5.
    "In the twin runs (`tools/check-twin-runs.py`, five runs for each configuration) the two "
    "timed loops that run inside WebAssembly, one of them in a worker, took under 0.6 ms with "
    "the default capture, and the page that watches its own timing took its open path in every "
    "run.",
)


def digest(path):
    result = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            result.update(block)
    return result.hexdigest()


def write_text_atomically(path, text):
    """Replace a derived output only with complete bytes."""
    with tempfile.NamedTemporaryFile("w", dir=path.parent, prefix=f".{path.name}.", delete=False) as target:
        temporary = Path(target.name)
        target.write(text)
    try:
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)


def place_pinned_copy(source, destination, sha256):
    """Copy a pinned file once. A rerun accepts only the identical pinned bytes."""
    if destination.is_symlink() or (destination.exists() and digest(destination) != sha256):
        raise FileExistsError(destination)
    if destination.exists():
        return
    with tempfile.NamedTemporaryFile(dir=destination.parent, prefix=f".{destination.name}.",
                                     delete=False) as target:
        temporary = Path(target.name)
    try:
        shutil.copyfile(source, temporary)
        if digest(temporary) != sha256:
            raise ValueError(f"Copied bytes differ from the pin: {destination.name}")
        os.link(temporary, destination)  # Never replaces a file that appeared meanwhile.
    finally:
        temporary.unlink(missing_ok=True)


def version_key(tag):
    return tuple(int(part) for part in tag[1:].split("."))


def pin_block(text):
    """Parse the one reviewed pin block that prepare-release-brave.sh also uses."""
    if text.count(PIN_BEGIN) != 1 or text.count(PIN_END) != 1:
        raise ValueError("The paired browser pin block is missing or repeated")
    block = text.split(PIN_BEGIN, 1)[1].split(PIN_END, 1)[0]
    values = {}
    for line in block.splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        match = re.fullmatch(r"readonly ([a-z0-9_]+)=([^\s'\"$`]+)", line)
        if match is None or match.group(1) in values:
            raise ValueError("The paired browser pin block has an unexpected line")
        values[match.group(1)] = match.group(2)
    if set(values) != set(PIN_SHAPES):
        raise ValueError("The paired browser pin block has unexpected names")
    return values


def browser_pin(root):
    values = pin_block((root / PIN_SCRIPT).read_text())
    unfinished = [name for name, shape in PIN_SHAPES.items() if not re.fullmatch(shape, values[name])]
    if unfinished:
        raise ValueError("The paired browser pin is unfinished: " + ", ".join(unfinished))
    return values


def paired_replay(pin, brave_tag, browser, folder, origin):
    """The replay program the pinned browser was published with, when it was, after the
    same files were found in the app. None when there is none anywhere: a program that
    only one of the three knows of would play nothing, or be missed where it is needed."""
    name = f"reb-replay-{brave_tag}-macos-arm64.zip"
    named = browser.get("replay_program")
    if pin["replay_sha256"] == "none":
        if named is not None:
            raise ValueError("Brave provenance names a replay program, and the pin names none")
        if replay_package.in_app(origin) is not None:
            raise ValueError("The application carries a replay program, and the pin names none")
        return None
    if named is None:
        raise ValueError("The pin names a replay program, and Brave provenance does not")
    if named.get("artifact") != name or named.get("sha256") != pin["replay_sha256"]:
        raise ValueError("Brave provenance names another replay program than the pin")
    if digest(folder / name) != pin["replay_sha256"]:
        raise ValueError("Pinned replay program bytes changed")
    record = replay_package.check_archive(folder / name)
    replay_package.recorded(record, browser)
    if replay_package.in_app(origin) != record:
        raise ValueError("The application does not carry the pinned replay program")
    return {
        "artifact": name,
        "sha256": pin["replay_sha256"],
        "size_bytes": named["size_bytes"],
        "hosted_source": f"{pin['source_url']}/{name}",
        "installed_in": replay_package.APP_RESOURCES,
        "v8_sources": record["sources"],
    }


def notes_text(tag, brave_tag, source_sha, run_url, assets, browser, replay=None):
    origin, brave, provenance, pair, sums = assets
    downloads = f"{REPOSITORY}/releases/download/{tag}"
    pins = browser["pins"]
    replaying = (
        "Origin Trace carries the one of this browser build, so there is nothing to build. It "
        "plays what this build recorded, and says so when a recording is of another one."
        if replay else
        "This release has none in the app: it is `reb-replay`, a program built from the source."
    )
    reused = brave_tag != tag
    paired = (
        f"the unchanged Brave Browser Development build first published with {brave_tag}"
        if reused else "a new Brave Browser Development build that carries its native probes"
    )
    if reused:
        browser_change = (
            f"- **Browser:** the Brave build is the {brave_tag} build byte for byte: the same "
            "ZIP, provenance and code signature. Every input the Brave build reads matches its "
            "build commit.\n"
        )
        validation = (
            f"- Before {brave_tag} was published, a fresh live session with this browser "
            "build on a local fixture recorded Wasm `br_table` and `call_indirect` "
            "observations, the Canvas readback image, network and fingerprint surfaces, "
            "and the native Console runtime check passed on the extracted ZIP. "
            "Guest-state adapters, JavaScript dispatch sites and Finder automatic launch "
            "were not exercised live.\n"
        )
        accepted = ""
    else:
        if all(pins.get(name) == pin for name, pin in PREVIOUS_PINS.items()):
            browser_change = (
                f"- **Browser:** a new build of Brave {pins['brave_core']} on Chromium "
                f"{pins['chromium']}, the same pins as {PREVIOUS_RELEASE}, with this "
                "project's overlays and patches as of this release.\n"
            )
        else:
            browser_change = (
                f"- **Browser:** Brave {pins['brave_core']} on Chromium {pins['chromium']}, "
                f"up from Brave {PREVIOUS_PINS['brave_core']} on Chromium "
                f"{PREVIOUS_PINS['chromium']}, with this project's overlays and patches "
                "carried onto it.\n"
            )
        validation = (
            "- Finder automatic launch was not exercised live. The pausing debugger, "
            "complete recording and light recording are experiments: a session has them only "
            "when its start turns them on.\n"
        )
        accepted = "## Checked live on this build\n\n" + (
            "".join(f"- {claim}\n" for claim in ACCEPTED_LIVE) if ACCEPTED_LIVE
            else "- No browser capture beyond startup is claimed for this build.\n"
        ) + "\n"
    return (
        f"Origin Trace {tag} is a paired macOS Apple silicon release: the Origin Trace "
        f"app and {paired}.\n\n"
        f"Download both [Origin Trace]({downloads}/{origin.name}) and "
        f"[Brave Browser Development for Apple silicon]({downloads}/{brave.name}). "
        "Extract the app bundles beside each other, or install Brave Browser "
        "Development in `/Applications`.\n\n"
        f"## Changes since {PREVIOUS_RELEASE}\n\n"
        f"{browser_change}"
        "- **WebSockets:** Traffic shows every WebSocket and `WebSocketStream` that a page or "
        "its workers open as one row, with the headers of its handshake, its messages in both "
        "directions and in order, and who closed it and how. What the messages say is kept "
        "only in a session with request content. A HAR export holds them, and agents read "
        "them with `get_websocket_messages`. WebTransport and WebRTC connections are counted, "
        "not recorded.\n"
        "- **Requests:** Traffic also shows CORS preflights, what a service worker answered, "
        "redirects that nothing followed, and why a request was blocked. A script that broke "
        "off on its way is kept and says that it is cut short. A request names the script "
        "that asked for it, also when the browser starts the load later.\n"
        "- **VM states (new):** **Find the VMs** in the VM workspace runs the recorded code of "
        "an ended session again offline, looks for the interpreters the page brought along, and "
        "shows their registers, stack and memory at every step. What it is not sure of it "
        "marks with `maybe`. It needs a light or complete recording, and Python 3 from "
        "Apple's Command Line Tools.\n"
        "- **Light recording and replay (experiments):** the start panel now offers a light "
        "recording, which keeps only what came into the page from outside and leaves V8's "
        "compilers on. It holds pages that load WebAssembly in the background, and "
        "recording a page no longer gets slower the more elements it has. The replay "
        "program plays light recordings too, and much more of what ordinary pages do. "
        f"{replaying}\n"
        "- **Pausing debugger (experiment):** a pause or a step stops only the document it was "
        "asked for. A page that leaves while it is stopped goes on as it would without the "
        "debugger, where v0.6.1 could crash it. Maps, Sets, Promises, private fields and "
        "large arrays open without running code of the page.\n"
        "- **Console:** a command waits for a busy page and runs once, and **Stop** takes it "
        "back before it began. An `await` typed in it settles by itself. A page that keeps "
        "navigating no longer loses the Console for the rest of the session.\n"
        "- **Agents drive the browser:** each click, key or text answer says whether its "
        "effect was seen, and what was in the way when it was not. Agents can also hover, answer a "
        "page's own dialog and follow popup windows. No action presses a modifier key any "
        "more: clearing a field could leave Command down on the whole Mac.\n"
        "- **What agents can read (changed):** a tool connection without `--allow-content`, "
        "which is every permission level below Full access, now withholds all captured "
        "content, header and cookie values included. In v0.6.1 one with no "
        "flag or only `--allow-effects` returned it. Names and URLs a page chose are returned "
        "at every level.\n"
        "- **Tool server:** every list can be read to its last row and a long answer in parts. "
        "Several calls run at once, a waiting one can be cancelled, and a connection goes on "
        "after its capture browser was closed.\n"
        "- **Completeness:** damaged, missing or changed evidence is named and not called "
        "complete, and one damaged line or index no longer hides the rest of a session. The "
        "last counts of a page are kept when a session is stopped, a tab closes or a page "
        "leaves.\n"
        "- **Exports:** a HAR, Copy as cURL and Copy as fetch hold every request body that was "
        "kept whole, which v0.6.1 left out, and name what they lack.\n"
        "- **Shields:** New Live Session and agents can turn on filter lists you prepared, off "
        "by default. Sources lists the code Shields ran apart from the page's own, and "
        "Traffic says which requests it blocked or replaced.\n"
        "- **App:** Settings has five panes, among them the recorded sessions with the disk "
        "they take, the macOS permissions, and the command that connects a coding agent. "
        "Fingerprinting and VM cover the whole session and not its newest 5,000 events, and "
        "an ended session keeps its analysis.\n"
        "- **SAFETY.md:** it now covers WebSocket messages, filter lists and light recording "
        "in any start, the offline replay an agent with Full access can start, how browser "
        "input is kept inside the page, where downloads go, and what a connection without "
        "content access withholds and still sends.\n"
        "- **Fixes:** the steps that no case of a `switch` takes were counted for its first "
        "case; a page that made many typed arrays in one task lost some; a browser process "
        "that never got a page could make a recording read as not complete; scripts of two "
        "workers could be mistaken for each other in what started a request; the recorder gave "
        "page processes 3 seconds to end, and a good recording on a busy Mac could read as not "
        "complete, where it now gives them 20; and with the "
        "interface open in Chrome, an action that was answered late could be done several "
        "times, because Chrome repeats a request answered with status 408.\n\n"
        f"{accepted}"
        "## Live sessions\n\n"
        "Opening Origin Trace starts a live session directly with the Brave Browser "
        "Development build it finds, with no pairing prompt. This release was validated "
        f"with the Brave build published here (code signature CDHash `{browser['app_cdhash']}`). "
        "Another build starts only if it defines every native V8 flag the session "
        "requests: V8 ignores an unknown `--js-flags` entry and every later one, so "
        "Origin Trace refuses such a build and lists the missing flags. Set "
        "`REB_NATIVE_QUIET_MODE=0`, `REB_NATIVE_WASM_DISPATCH=0` and "
        "`REB_NATIVE_WASM_CALL_INDIRECT=0` to start it without those capture modes.\n\n"
        "## Release boundaries\n\n"
        "- Brave Browser Development was built locally on a macOS arm64 workstation "
        f"from pinned Brave {pins['brave_core']} and Chromium {pins['chromium']} "
        "sources with this project's overlays and patches. It is not an official "
        "Brave release and was not built in clean CI. "
        f"[Browser provenance]({downloads}/{provenance.name}) records the build "
        "commit, pins, build arguments and executable version.\n"
        "- Both app bundles are ad-hoc signed, not Apple-notarized.\n"
        "- Bundled Brave consumer services (Leo, News, Rewards, Talk, VPN and "
        "Wallet) stay off in this build.\n"
        "- Worker and proxy foundations remain dormant; live proxy routing is not "
        "implemented.\n"
        f"{validation}\n"
        f"Source: `{source_sha}`. [Validation pipeline]({run_url}). "
        f"[Pair provenance]({downloads}/{pair.name}). "
        f"[Checksums]({downloads}/{sums.name}).\n"
    )


def main():
    root = Path(__file__).resolve().parents[1]
    output = root / "build/release-pair"
    with (root / "apps/research-ui/macos/Info.plist").open("rb") as source:
        info = plistlib.load(source)
    version = info["CFBundleShortVersionString"]
    if not re.fullmatch(r"\d+\.\d+\.\d+", version):
        raise ValueError("Invalid application version")
    tag = f"v{version}"
    requested = os.environ.get("RELEASE_TAG")
    if requested is None:
        raise ValueError("Set RELEASE_TAG to the release being recorded")
    if requested != tag:
        raise ValueError("Requested release does not match the application version")
    if os.environ.get("GITHUB_REF_TYPE") == "tag":
        if os.environ["GITHUB_REF_NAME"] != tag:
            raise ValueError("Tag does not match the packaged application version")
    if info.get("OriginTraceReleaseType") != "paired":
        raise ValueError("Only a paired application can be recorded as a release pair")
    pin = browser_pin(root)
    name = pin["brave_name"]
    # An unchanged browser build may be paired again; it keeps the name and
    # provenance of the release it was built for.
    brave_tag = re.fullmatch(PIN_SHAPES["brave_name"], name).group(1)
    if version_key(brave_tag) > version_key(tag):
        raise ValueError("The paired browser was built for a later release")
    if brave_tag == tag and PENDING_LIVE:
        raise ValueError(
            f"{len(PENDING_LIVE)} release note claims about the new browser build are still "
            "pending live acceptance. Run them on the paired build, then move each one to "
            "ACCEPTED_LIVE or delete it")
    source_sha = subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=root, text=True
    ).strip()
    origin = output / f"Origin-Trace-{tag}-macos.zip"
    source_brave = output / "source" / f"{name}.zip"
    source_provenance = output / "source" / f"{name}.provenance.json"
    if (digest(source_brave) != pin["brave_sha256"]
            or digest(source_provenance) != pin["provenance_sha256"]):
        raise ValueError("Pinned Brave bytes or provenance changed")
    browser = json.loads(source_provenance.read_text())
    expected = {
        "schema": PROVENANCE_SCHEMA, "release": brave_tag, "artifact": f"{name}.zip",
        "sha256": pin["brave_sha256"], "build_source_commit": pin["build_source"],
    }
    if any(browser.get(key) != value for key, value in expected.items()):
        raise ValueError("Brave provenance does not describe this pinned archive")
    if not re.fullmatch(r"[0-9a-f]{40}", str(browser.get("app_cdhash", ""))):
        raise ValueError("Brave provenance does not record the app CDHash")
    replay = paired_replay(pin, brave_tag, browser, output / "source", origin)
    brave = output / f"{name}.zip"
    provenance = output / f"{name}.provenance.json"
    place_pinned_copy(source_brave, brave, pin["brave_sha256"])
    place_pinned_copy(source_provenance, provenance, pin["provenance_sha256"])
    run_url = f"{REPOSITORY}/actions/runs/{os.environ['GITHUB_RUN_ID']}"
    manifest = {
        "schema": "origin-trace-release-pair-v2",
        "release": tag,
        "source_commit": source_sha,
        "validation_run": run_url,
        "origin_trace": {
            "artifact": origin.name,
            "sha256": digest(origin),
            "size_bytes": origin.stat().st_size,
            "build_origin": "Pull-request macOS CI preview" if os.environ.get(
                "GITHUB_EVENT_NAME"
            ) == "pull_request" else "macOS release CI build",
        },
        "brave": {
            "artifact": brave.name,
            "sha256": pin["brave_sha256"],
            "size_bytes": brave.stat().st_size,
            "cdhash": browser["app_cdhash"],
            "build_source_commit": pin["build_source"],
            "hosted_source": f"{pin['source_url']}/{brave.name}",
            "provenance": browser,
            "provenance_artifact": provenance.name,
        },
        "pairing": {
            "platform": "macOS arm64",
            "installation": "Extract both app bundles into the same directory",
            "source_equivalence": (
                "Every input the Brave build reads matches the browser build source"
            ),
            "checks": [
                "Pinned Brave ZIP and provenance SHA256 from the hosted source",
                "Strict signatures, Brave CDHash equal to its provenance record, and "
                "extracted Brave executable version",
                "Real packaged launcher with disposable Brave profile",
                "Broker/receiver readiness and relocated WebKit UI",
                "Launcher shutdown and browser-exit cleanup",
                "Full native close/Quit suite including five repeated attempts",
                "Live sessions start without a pairing prompt; startup failure, Retry, "
                "Continue Offline and reopen with an owned unsigned fake browser",
                "Rendered packaged UI with hosted XCTest",
                *(["Replay program of this browser build, by the pinned ZIP, the Brave "
                   "provenance and the files in the application"] if replay else []),
            ],
            "limits": [
                "Ad-hoc signing, not Apple notarization",
                "Brave is a local workstation build, not clean CI or an official Brave release",
                # The limit the release notes state for a new and for a reused build.
                "Finder automatic launch was not exercised live" if brave_tag == tag else
                "Guest-state adapters, JavaScript dispatch sites and Finder automatic "
                "launch were not exercised live",
                "Worker/proxy foundations remain dormant",
            ],
        },
    }
    if replay:
        manifest["replay_program"] = replay
    pair = output / f"Origin-Trace-Brave-{tag}.provenance.json"
    write_text_atomically(pair, json.dumps(manifest, indent=2) + "\n")
    assets = [origin, brave, provenance, pair]
    sums = output / f"SHA256SUMS-{tag}.txt"
    write_text_atomically(sums, "".join(f"{digest(path)}  {path.name}\n" for path in assets))
    write_text_atomically(output / "release-notes.md",
                          notes_text(tag, brave_tag, source_sha, run_url, [*assets, sums], browser, replay))


if __name__ == "__main__":
    main()
