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
PREVIOUS_RELEASE = "v0.6.0"
PREVIOUS_PINS = {"brave_core": "v1.99.57", "chromium": "157.0.8103.79"}
# What the notes may say the new browser build captures. Each claim is behavior
# a live session on that exact build has to show, so it starts here, pending,
# and stays out of the notes. Step 7 of the runbook in
# docs/development/paired-release.md runs each one; move a claim to
# ACCEPTED_LIVE only with that evidence, rewritten to what the run showed, and
# delete one that did not hold. A pair is not recorded while any claim is still
# pending. Claims a previous build showed are not carried over: a claim that
# must hold again on this build is pending again.
PENDING_LIVE = ()
ACCEPTED_LIVE = (
    "The extracted ZIP was checked in fresh sessions on owned local pages. The native "
    "Console ran real page code, stopped an endless loop and took input past 64 MiB. A "
    "content session recorded Wasm `br_table` and `call_indirect` observations, the "
    "Canvas readback image, and network and fingerprint surfaces.",
    "`make live-acceptance-check` passed all 125 of its automatic cases on this build: "
    "native headers and cookies, whole request and response bodies, every request on its "
    "tab, request stacks, debugger observations, sampled and every-record Wasm, tracked "
    "sites past 256, and the Metadata and disk reserve sessions. Nine more comparisons "
    "need a person and were not run, among them Chrome DevTools side by side, cookies on "
    "HTTPS, uploads over HTTP/2 and the cost of idle probes.",
    "`tools/first-real-recording.py` recorded its seven owned pages (plain, JavaScript "
    "VM, Wasm VM, DOM, `fetch`, Worker and iframe) with every stream whole, and "
    "`reb-replay`, built from this browser's V8, replayed each page with every stream "
    "matched word for word.",
    "A complete recording of an owned page in two tabs, each with a script, a Wasm "
    "module, a Worker and a `fetch`, ended with `Recording COMPLETE` and every stream "
    "whole: a main thread stream for each renderer and one for each Worker, no recording "
    "gap, and `get_session_completeness` judged the recording complete. Both tabs "
    "finished their work with the same answers.",
    "Read back, that recording's `list_recording_streams` verdict was `complete` with "
    "JavaScript, Wasm and outside inputs covered in every stream, "
    "`get_recording_functions` listed the page's own JavaScript and Wasm functions with "
    "their branch counts, and `locate_recording_event` found each page's `fetch` at its "
    "step in the stream.",
    "That recording counted 250 calls between the pages and the browser as outside "
    "inputs, with no record kind the reader does not decode.",
    "A content session ended once by quitting Brave and once with SIGTERM stored a "
    "`capture_stream_end` record for the browser stream and for every page process. The "
    "browser said it delivered its whole queue to the broker, no record was dropped, and "
    "`get_session_completeness` named no missing or unproven end.",
    "A session whose time limit passed while Brave kept running ended every stream with "
    "a `session_expired` end record, and a page process killed during a session left its "
    "stream's end record with reason `process_exit` and its counts.",
    "15 POSTs with bodies left no hole in the session's sequence numbers.",
    "A page that grows its Wasm memory nine times in its first task stored one snapshot "
    "of the final memory, with the replaced views named "
    "`runtime_buffer_wasm_memory_grown` and no limit reached. An `ArrayBuffer` "
    "transferred to a worker in the task that made it was named "
    "`runtime_buffer_detached`.",
    "A script that made the same buffer contents five times in one task took one "
    "snapshot of them, and a script named only by a `sourceURL` label kept its buffers "
    "under its script ID without storing the label.",
    "On a page whose Wasm loop runs in one endless task, the loop's records arrived "
    "while the task still ran, and ending the page's process in the middle of that task "
    "kept every record already sent, with its document and tab.",
    "On a page that loads 90 large Wasm modules in one task and then runs a hot loop "
    "through them, the module backlog was named at most once per stream in each "
    "one-second window and left no hole in the session's sequence numbers.",
    "All 29 compiled script cases passed with version 3 `script_compiled` records: a "
    "syntax error, and an `eval` and a `new Function` that CSP blocks, each left a "
    "record with its outcome and text, and inline, fetched and timer string scripts "
    "named their origin.",
    "Invalid Wasm bytes, `WebAssembly.validate` and a second load of a module the page "
    "already loaded each left a `wasm_module` record with the bytes and the outcome, and "
    "the invalid bytes kept V8's error text.",
    "With the interpreters of a page's workers armed, dedicated, nested, shared and "
    "service workers and a paint and an audio worklet each wrote "
    "`js_dispatch_observation` records in their own context, two workers of one script "
    "counted from 0 apart, and a worker terminated in its loop left the others recording.",
    "On an owned page that times itself, five runs per configuration, the default "
    "capture measured 0.35 ms for the page's `br_table` loop and 0.18 ms for its "
    "worker (119 and 85 ms on v0.6.0), its 100,020 Wasm calls took 1.27 ms against "
    "1.28 ms without Wasm sampling, and the page that watches its own timing took "
    "its open path in every run.",
    "A page that times its own `br_table` loop kept 64 records of that function in each "
    "one-second window at 1.04 ns for a step that is not kept, and when the session "
    "reached its time limit the kept, identity and omitted counts added up to the "
    "4.8 billion steps the page made. The broker's stop record counted the named gaps apart "
    "from queue drops, of which there were none.",
    "With the pausing debugger on, a conditional breakpoint stopped its document with "
    "scopes, step and resume, and a Pause requested while a busy same-process iframe was "
    "selected was recorded as a requested pause, not as the page's own `debugger;`.",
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
        "`reb-replay` runs the recorded code of a recording again offline and compares it "
        "word by word. Origin Trace carries the one of this browser build, so the states of "
        "a VM can be looked for with nothing to set up. It plays what this build recorded."
        if replay else
        "`reb-replay`, a program built from the source, runs the recorded code of a complete "
        "recording again offline and compares it word by word."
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
            "- Finder automatic launch was not exercised live. The pausing debugger and "
            "complete recording are experiments: a session has them only when its start "
            "turns them on.\n"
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
        "- **Page speed:** the browser is built without Chromium's and V8's debug checks, "
        "and Wasm sampling skips the steps it does not keep in generated code instead of "
        "calling out for each, so a page runs and times itself much closer to the official "
        "Brave than in v0.6.0.\n"
        "- **Complete recording (experiment):** a per-session start option for owned or "
        "authorized pages, in the start panel, `make live`, `reb-api session start` and "
        "`start_live_session`. The app ships the recorder that stores every page thread's "
        "stream on disk and the verifier that checks it when the session ends, and five "
        "read-only tools (`list_recording_streams`, `get_recording_functions`, "
        "`get_recording_steps`, `get_recording_site_executions` and "
        "`locate_recording_event`) read what ran, in what order, and where an event "
        "happened. From the recording alone, the reader names the dispatcher of an "
        "interpreter and gives the order of the handlers it picked. It starts only with a "
        "browser that defines the recording switches.\n"
        "- **Light recording and replay (experiments):** a light recording keeps only what "
        f"came into the page from outside and leaves V8's compilers on. {replaying}\n"
        "- **JavaScript dispatch:** interpreters in workers and worklets are recorded with "
        "their own realm, and handlers picked before the call (an aliased call, a self "
        "call or an `if` ladder) can be armed.\n"
        "- **Capture completeness:** `get_session_completeness` decides from the stored "
        "files whether a session is complete, complete with named exclusions, unproven or "
        "incomplete, and names each cause. An ended session's footer shows the verdict, "
        "and the status bar's gap total counts only lost evidence, with capture limits "
        "named beside it.\n"
        "- **Agents drive the browser:** at Full access, an agent in any MCP client or the "
        "in-app dock reads the capture browser's tabs, an accessibility snapshot and a "
        "screenshot, and clicks, types, scrolls and navigates in a session it started "
        "(`get_browser_tabs`, `get_browser_snapshot`, `get_browser_screenshot` and "
        "`browser_action`), with no CDP and no page JavaScript.\n"
        "- **Pausing debugger (experiment):** an explicit per-session start option with a "
        "Sources sidebar for pausing on exceptions, line, conditional and logpoint "
        "breakpoints, stepping, the call stack, scopes and watches.\n"
        "- **Settings:** a Settings window (Command-comma) edits the saved capture "
        "defaults, holds the one data sharing switch for the in-app agent, and shows the "
        "profile and browser paths.\n"
        "- **Analysis:** a backend map guesses a site's hosting, CDN, server, framework and "
        "services offline from its captured traffic. The Flow graph folds every recorded "
        "stack and serves its paths on request, VM opcode workspaces keep every row they "
        "derive, JavaScript arming files of any number of sites are accepted, and many "
        "agents can name and comment on one module's Wasm functions at once. "
        "SAFETY.md now allows passive, signed-out observation of public pages the "
        "researcher names, in a fresh profile.\n"
        "- **Shields' filter lists:** `REB_BRAVE_COMPONENTS` gives one `make live` session "
        "the filter lists an ordinary visitor's Brave has, and the session records which "
        "list was loaded.\n"
        "- **Fixes:** a browser ended by SIGTERM delivers its capture; Wasm overflow "
        "offsets past 16 MiB; native probe files checked before "
        "a session starts instead of hanging it; the first snapshot, click and key press "
        "of a session; Copy while the agent streams; dock dividers in the workspace gap; "
        "Traffic in narrow and short windows; the agent dock's Add key button and model "
        "list; and the live launcher's stop on SIGTERM and SIGINT.\n\n"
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
