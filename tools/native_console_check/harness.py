"""Start the real C++ Console bridge with a browser peer and exchange records with it."""

import contextlib
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile

from native_console_check.wire import HELLO, MAGIC, REQUEST, RESPONSE, VERSION, connect

# The entry point. Given --reb-native-console it runs as the synthetic browser peer.
SCRIPT = Path(__file__).resolve().parents[1] / "check-native-console.py"


def kill_browser_group(process):
    try:
        os.killpg(process.pid, 9)
    except ProcessLookupError:
        pass
    except PermissionError:
        # macOS returns EPERM for a group containing only an unreaped zombie.
        # Reap that child, but preserve permission failures for a live peer.
        if process.poll() is None:
            raise


@contextlib.contextmanager
def bridge(binary, browser=None, binary_mode=True, document_start=False, extra=()):
    with tempfile.TemporaryDirectory(prefix="reb-console-check.", dir="/tmp") as directory:
        # Chromium canonicalizes aliases such as /tmp on macOS. Keep the
        # explicitly owned socket, token and profile under that same root.
        root = Path(directory).resolve()
        token = root / "token"
        token.write_text(secrets.token_hex(32) + "\n")
        token.chmod(0o600)
        command = [str(binary), "--socket", str(root / "console.sock"), "--token-file", str(token), "--session", "1"]
        if binary_mode:
            command.append("--bridge")
        console = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        browser_arguments = ["--reb-native-console", f"--reb-native-console-socket={root / 'console.sock'}", f"--reb-native-console-token-file={token}", "--reb-native-console-session-id=1", f"--user-data-dir={root / 'profile'}", "--no-first-run", "--no-default-browser-check", "--use-mock-keychain", "--password-store=basic"]
        if document_start:
            browser_arguments.append("--reb-native-console-document-start")
        browser_arguments += extra
        child = None
        try:
            if browser:
                browser_arguments.append(browser[1])
                child = subprocess.Popen([browser[0], *browser_arguments], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
            else:
                # An unauthenticated peer must not consume the console session.
                with connect(root / "console.sock") as bad:
                    bad.sendall(HELLO.pack(0x52454249, 1, 64, 1, bytes(32), bytes(16)))
                child = subprocess.Popen([sys.executable, str(SCRIPT), *browser_arguments], start_new_session=True)
            console.native_browser = child
            yield console
        finally:
            for process in [console, child]:
                if process:
                    # Only a real browser owns a process tree. The synthetic
                    # peer is one process that can be mid-exit as the console
                    # closes, when macOS refuses killpg with EPERM before the
                    # exit is visible to poll().
                    if process is child and browser:
                        kill_browser_group(process)
                    process.kill()
                    process.wait(timeout=5)
            if console.stdin:
                console.stdin.close()
            if console.stdout:
                console.stdout.close()
            if console.stderr:
                console.stderr.close()


def send(process, request, operation=1, target=0, source=""):
    encoded = source.encode()
    process.stdin.write(REQUEST.pack(MAGIC, VERSION, operation, request, target, len(encoded), 0) + encoded)
    process.stdin.flush()


def exchange(process, request, operation=1, target=0, source=""):
    send(process, request, operation, target, source)
    return receive(process, request)


def receive(process, request):
    header = process.stdout.read(32)
    # The bridge reports a startup failure, such as a browser that never
    # authenticated, as text and exits.
    assert not header.startswith(b"error:"), (header + process.stdout.read()).decode(errors="replace").strip()
    assert len(header) == 32, "C++ bridge closed before a response"
    fields = RESPONSE.unpack(header)
    assert fields[:2] == (MAGIC, VERSION) and fields[3] == request and fields[8] == 0, f"Unexpected response {fields} to request {request}"
    payload = process.stdout.read(fields[7])
    assert len(payload) == fields[7]
    return fields, payload
