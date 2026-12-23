#!/usr/bin/env python3
"""Actual native sink -> production receiver ACK -> broker/analyzer/controller checks.

Only Chromium platform, Mojo completion delivery and socket scheduling are adapters.
All corpus bytes come from the compiled production sinks; no evidence is repaired.
With --receiver, the production browser socket writers also run over real
AF_UNIX sockets against that receiver executable, and its socket framing and
manifest recovery are exercised directly.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import socket
import tempfile

from native_artifact_capture_check.drivers import ROOT, check_transport, compile_driver, run
from native_artifact_capture_check.services import (check_broker_stop, check_receiver_recovery,
                                                    check_receiver_socket, check_receiver_stop)
from native_artifact_capture_check.stores import check_analysis, check_schedule_table, check_stores
from native_artifact_capture_check import websocket_fixture


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--receiver")
    parser.add_argument("--broker")
    parser.add_argument("--analyzer")
    parser.add_argument("--backend")
    parser.add_argument(
        "--output", type=Path, help="New corpus directory; refuses an existing path"
    )
    parser.add_argument(
        "--write-websocket-fixture",
        action="store_true",
        help="Rebuild tools/fixtures/native-websocket and stop",
    )
    args = parser.parse_args()
    if bool(args.receiver) != bool(args.broker):
        parser.error("--receiver and --broker must be supplied together")
    if args.write_websocket_fixture and not args.receiver:
        parser.error("--write-websocket-fixture requires --receiver and --broker")
    if args.analyzer and not args.receiver:
        parser.error("--analyzer requires --receiver and --broker")
    if args.backend and not args.analyzer:
        parser.error("--backend requires --analyzer")
    for name in ("receiver", "broker", "analyzer", "backend"):
        if value := getattr(args, name):
            setattr(args, name, str(Path(value).resolve(strict=True)))
    with tempfile.TemporaryDirectory(prefix="reb-native-artifact-") as temporary:
        build = Path(temporary)
        driver = compile_driver(build)
        if args.write_websocket_fixture:
            websocket_fixture.check(str(driver), args.receiver, args.broker, build, write=True)
            return
        output = args.output.resolve() if args.output else build / "corpus"
        output.mkdir(parents=True, exist_ok=False)
        run(
            str(driver),
            str(output),
            str(ROOT / "tools/fixtures/vm-workspace-effects/stack.js"),
        )
        check_schedule_table(json.loads((output / "schedule-replay.json").read_text()))
        cases = json.loads((output / "cases.json").read_text())
        wire_hashes = {
            name: hashlib.sha256((output / name).read_bytes()).hexdigest()
            for name in ("events.bin", "artifacts.bin", "acks.bin")
        }
        try:
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM):
                unix_status = (
                    "available; the socket writers run in the separate transport stage"
                )
        except OSError as error:
            unix_status = f"unavailable: {error}"
        manifest = {
            "schema": "reb-native-artifact-linkage-test-v1",
            "session_dir": str(output),
            "cases": cases,
            "wire_sha256": wire_hashes,
            "native_socket_boundary": unix_status,
            "limits": [
                "Not a Brave/V8/Blink runtime",
                "Mojo body delivery and socket scheduling are adapters",
                "ACK status and artifact ID are from production ArtifactReceiver.ReceiveOne",
                "Authored source and initialized test bytes only; no guest execution proof",
            ],
        }
        (output / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
        if args.receiver:
            # The corpus carries content-mode request bodies, which the
            # receiver retains only when started for sensitive capture.
            with (output / "artifacts.bin").open("rb") as stream:
                run(
                    args.receiver,
                    "--store",
                    str(output / "artifacts"),
                    "--allow-sensitive",
                    stdin=stream,
                )
            with (output / "events.bin").open("rb") as stream:
                run(
                    args.broker,
                    "--store",
                    str(output / "events.jsonl"),
                    "--trace-store",
                    str(output / "origin-trace.jsonl"),
                    "--signal-store",
                    str(output / "request-signals.jsonl"),
                    stdin=stream,
                )
            check_stores(output, cases)
            check_receiver_socket(args.receiver)
            check_receiver_stop(args.receiver)
            check_broker_stop(args.broker)
            check_receiver_recovery(args.receiver)
            check_transport(args.receiver)
            websocket_fixture.check(
                str(driver), args.receiver, args.broker, build / "websocket", write=False
            )
        else:
            print(
                "SKIPPED production service stdio replay, receiver socket/stop/recovery, socket "
                "writer transport and the WebSocket fixture: --receiver/--broker not supplied"
            )
        if args.analyzer:
            run(
                args.analyzer,
                "--artifacts",
                str(output / "artifacts"),
                "--events",
                str(output / "events.jsonl"),
                "--output",
                str(output / "analysis.json"),
            )
            check_analysis(output, cases)
        else:
            print("SKIPPED analyzer: --analyzer not supplied")
        if args.backend:
            environment = dict(
                os.environ,
                REB_VM_LINKAGE_PIPELINE=str(output / "manifest.json"),
                REB_VM_LINKAGE_BACKEND=args.backend,
            )
            run(
                "node",
                str(ROOT / "tools/check-vm-request-linkage-ui.mjs"),
                "--pipeline",
                env=environment,
            )
        else:
            print("SKIPPED HTTP/controller pipeline: --backend not supplied")
        assert all(
            hashlib.sha256((output / name).read_bytes()).hexdigest() == digest
            for name, digest in wire_hashes.items()
        ), "No pipeline stage may rewrite native evidence"
        print(f"Native AF_UNIX boundary: {unix_status}")
        if args.output:
            print(f"Corpus retained at {output}")


if __name__ == "__main__":
    main()
