"""The production receiver's socket framing, stop and recovery, and the broker's stop."""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import select
import signal
import socket
import struct
import subprocess
import tempfile
import time


ARTIFACT_MAGIC = 0x41424552


ACK_MAGIC = 0x4B414252


HELLO_MAGIC = 0x52454249


KIND_JAVASCRIPT = 1


KIND_RESPONSE_BODY = 4


STATUS_ACCEPTED = 0


STATUS_INVALID = 2


STATUS_SENSITIVE_DISABLED = 4


STATUS_CONFLICT = 5


FLAG_SENSITIVE = 1


TEST_TOKEN = bytes([0xAA]) * 32


def artifact_frame(
    artifact_id: int, content: bytes, *, session_id: int = 7, flags: int = 0,
    kind: int = KIND_JAVASCRIPT,
) -> bytes:
    url = f"https://fixture.test/{artifact_id}.js".encode()
    mime = b"text/javascript"
    size = len(content)
    # magic, version, header size, kind, flags, reserved; six identifiers and
    # the content size; metadata sizes, digest, context, origin, reserved.
    header = struct.pack(
        "<IHHHHI7QII32sQHHI",
        *(ARTIFACT_MAGIC, 1, 128, kind, flags, 0),
        *(session_id, 0, 0, artifact_id, 0, 0, size),
        *(len(url), len(mime), bytes(32), 0, 0, 0, 0),
    )
    assert len(header) == 128
    return header + url + mime + content


STREAM_MAGIC = 0x53424552


OP_DATA, OP_CHECKPOINT, OP_END = 1, 2, 3


def open_frame(artifact_id: int) -> bytes:
    """A version 2 open header: no size or digest; stream frames carry the content."""
    url = f"https://fixture.test/{artifact_id}.js".encode()
    mime = b"text/javascript"
    header = struct.pack(
        "<IHHHHI7QII32sQHHI",
        *(ARTIFACT_MAGIC, 2, 128, KIND_JAVASCRIPT, 0, 0),
        *(7, 0, 0, artifact_id, 0, 0, 0),
        *(len(url), len(mime), bytes(32), 0, 0, 0, 0),
    )
    return header + url + mime


def stream_frame(
    op: int, artifact_id: int, data: bytes = b"", *, value: int = 0, size: int = 0,
    digest: bytes = bytes(32),
) -> bytes:
    # magic, version, frame size, op, reserved, data size; session, artifact,
    # value and content size; expected digest.
    return struct.pack(
        "<IHHHHI4Q32s", STREAM_MAGIC, 2, 80, op, 0, len(data), 7, artifact_id, value, size, digest
    ) + data


def read_ack(connection: socket.socket, version: int = 1) -> tuple[int, int] | None:
    data = b""
    while len(data) < 32:
        chunk = connection.recv(32 - len(data))
        if not chunk:
            return None
        data += chunk
    magic, acked, size, status, reserved0, artifact_id, reserved1 = struct.unpack(
        "<IHHIIQ8s", data
    )
    assert (magic, acked, size, reserved0, reserved1) == (ACK_MAGIC, version, 32, 0, bytes(8))
    return status, artifact_id


def check_receiver_socket(receiver: str) -> None:
    """Receiver socket framing: what keeps a connection and what closes it."""
    with tempfile.TemporaryDirectory(prefix="reb-rs-", dir="/tmp") as temporary:
        root = Path(temporary)
        token = root / "token"
        token.write_text("a" * 64)
        token.chmod(0o600)
        socket_path = root / "artifact.sock"
        large = bytes(range(256)) * (20 * 4096)
        tail_digest = hashlib.sha256(b"x" * 70000).digest()
        child = subprocess.Popen(
            [
                receiver,
                "--store",
                str(root / "artifacts"),
                "--socket",
                str(socket_path),
                "--token-file",
                str(token),
                "--session-id",
                "7",
                # The reserve is not under test here; keep the check
                # independent of the volume's free space.
                "--disk-reserve-bytes",
                "1",
            ],
            stderr=subprocess.PIPE,
        )
        try:
            deadline = time.monotonic() + 10
            while not socket_path.is_socket():
                assert child.poll() is None and time.monotonic() < deadline, "receiver socket"
                time.sleep(0.01)

            def connect() -> socket.socket:
                # The socket file appears at bind, before listen, and the
                # receiver's backlog is one connection, so a refusal before
                # the deadline means "not yet", not failure.
                until = time.monotonic() + 10
                while True:
                    connection = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                    connection.settimeout(10)
                    try:
                        connection.connect(str(socket_path))
                        break
                    except ConnectionRefusedError:
                        connection.close()
                        assert child.poll() is None and time.monotonic() < until, "receiver listen"
                        time.sleep(0.01)
                connection.sendall(
                    struct.pack("<IHHQ32s16s", HELLO_MAGIC, 1, 64, 7, TEST_TOKEN, bytes(16))
                )
                return connection

            with connect() as connection:
                connection.sendall(artifact_frame(1, b"one();"))
                assert read_ack(connection) == (STATUS_ACCEPTED, 1)
                # A refused frame: the receiver reads the body, answers, and
                # keeps the connection.
                connection.sendall(
                    artifact_frame(
                        2, b"x" * (256 * 1024), flags=FLAG_SENSITIVE, kind=KIND_RESPONSE_BODY
                    )
                )
                assert read_ack(connection) == (STATUS_SENSITIVE_DISABLED, 2)
                connection.sendall(artifact_frame(3, b"three();"))
                assert read_ack(connection) == (STATUS_ACCEPTED, 3)
                # The store has no artifact size limit: a whole frame past the
                # 16 MiB older receivers refused is kept.
                connection.sendall(artifact_frame(4, large))
                assert read_ack(connection) == (STATUS_ACCEPTED, 4)
            with connect() as connection:
                connection.sendall(bytes(128))
                assert read_ack(connection) == (STATUS_INVALID, 0)
                assert read_ack(connection) is None, "an invalid header closes"
            with connect() as connection:
                connection.sendall(artifact_frame(5, b"five();", session_id=8))
                assert read_ack(connection) == (STATUS_INVALID, 5)
                assert read_ack(connection) is None, "a session mismatch closes"
            with connect() as connection:
                connection.sendall(artifact_frame(6, b"six();"))
                assert read_ack(connection) == (STATUS_ACCEPTED, 6)
                # Two interleaved streams and a checkpoint, a refused end, a
                # conflicting open and an unknown stream on the same
                # connection, and one left open.
                head = b"head();" * 9000
                digest = hashlib.sha256(head).digest()
                for frame, expected in (
                    (open_frame(10), (STATUS_ACCEPTED, 10)),
                    (open_frame(11), (STATUS_ACCEPTED, 11)),
                    (stream_frame(OP_DATA, 10, head[:40000]), (STATUS_ACCEPTED, 10)),
                    (stream_frame(OP_DATA, 11, b"eleven();"), (STATUS_ACCEPTED, 11)),
                    (stream_frame(OP_CHECKPOINT, 10, value=12, size=40000), (STATUS_ACCEPTED, 12)),
                    (stream_frame(OP_DATA, 10, head[40000:]), (STATUS_ACCEPTED, 10)),
                    (stream_frame(OP_END, 10, size=len(head), digest=digest), (STATUS_ACCEPTED, 10)),
                    (stream_frame(OP_END, 11, size=9, digest=bytes([1]) * 32), (STATUS_INVALID, 11)),
                    (open_frame(13), (STATUS_ACCEPTED, 13)),
                    (stream_frame(OP_DATA, 13, b"x" * 60000), (STATUS_ACCEPTED, 13)),
                    (open_frame(13), (STATUS_CONFLICT, 13)),
                    (stream_frame(OP_DATA, 13, b"x" * 10000), (STATUS_ACCEPTED, 13)),
                    (
                        stream_frame(OP_END, 13, size=70000, digest=tail_digest),
                        (STATUS_ACCEPTED, 13),
                    ),
                    (stream_frame(OP_DATA, 13, b"y"), (STATUS_INVALID, 13)),
                    (open_frame(14), (STATUS_ACCEPTED, 14)),
                    (stream_frame(OP_DATA, 14, b"open();"), (STATUS_ACCEPTED, 14)),
                ):
                    connection.sendall(frame)
                    assert read_ack(connection, 2) == expected, frame[:16]
        finally:
            child.send_signal(signal.SIGTERM)
            _, errors = child.communicate(timeout=10)
        assert child.returncode == 0, errors.decode()
        log = errors.decode()
        assert log.count("rejected; connection kept") == 4, log
        assert log.count("closed after an unsynchronized frame") == 2, log
        assert "accepted=7 " in log and "invalid=4 " in log, log
        assert "sensitive_rejected=1 " in log and "conflicts=1 " in log, log
        assert "streams_abandoned=1 " in log, log
        manifest = [
            json.loads(line)
            for line in (root / "artifacts/manifest.jsonl").read_text().splitlines()
        ]
        assert [item["artifact_id"] for item in manifest] == ["1", "3", "4", "6", "12", "10", "13"]
        assert manifest[2]["byte_size"] == len(large)
        assert manifest[2]["sha256"] == hashlib.sha256(large).hexdigest()
        assert manifest[4]["byte_size"] == 40000 and manifest[5]["byte_size"] == len(head)
        assert manifest[4]["sha256"] == hashlib.sha256(head[:40000]).hexdigest()
        assert manifest[5]["sha256"] == digest.hex()
        assert manifest[6]["byte_size"] == 70000 and manifest[6]["sha256"] == tail_digest.hex()
        assert not list((root / "artifacts").glob("*.part")), "no stream outlives its connection"
    print(
        "PASS artifact receiver socket: a valid rejected frame is discarded and answered on the "
        "same connection; invalid and mismatched frames close it; a 20 MiB whole frame is "
        "kept; interleaved version 2 streams publish a checkpoint and ends with exact "
        "digests, stream refusals keep the connection, and a stream open at disconnect is "
        "abandoned"
    )


def check_receiver_stop(receiver: str) -> None:
    """SIGTERM stops the receiver while the browser's connection stays open and idle.

    The browser holds one authenticated connection for the whole session, and
    the receiver waits on it with no timeout. A stop that lands while the
    receiver is consuming an artifact, rather than blocked in a read, must
    still end that wait: a handler that only set a flag lost it, and the
    receiver waited for a next frame that an idle browser never sends.

    That window runs from the frame's last byte to the answer, a few
    milliseconds, and a loaded machine often answers before the check can stop
    it. An attempt that missed the window stops a receiver blocked in a read,
    which a flag alone also does, so the check repeats until one lands in it.
    """
    frame = artifact_frame(1, b"stop();" * (5 * 1024 * 1024))
    for attempt in range(1, 21):
        stopped = receiver_stop_attempt(receiver, frame)
        if stopped is not None:
            break
    else:
        raise AssertionError("the receiver answered before each of 20 stops, so nothing raced")
    print(
        "PASS artifact receiver stop: SIGTERM while it consumes an artifact ends it in "
        f"{stopped * 1000:.0f} ms with the browser's connection open and idle (attempt {attempt})"
    )


def receiver_stop_attempt(receiver: str, frame: bytes) -> float | None:
    """Seconds a stop delivered before the answer took to end the receiver, or None."""
    with tempfile.TemporaryDirectory(prefix="reb-stop-", dir="/tmp") as temporary:
        root = Path(temporary)
        token = root / "token"
        token.write_text("a" * 64)
        token.chmod(0o600)
        socket_path = root / "artifact.sock"
        child = subprocess.Popen(
            [
                receiver,
                "--store",
                str(root / "artifacts"),
                "--socket",
                str(socket_path),
                "--token-file",
                str(token),
                "--session-id",
                "7",
                # The reserve is not under test here; keep the check
                # independent of the volume's free space.
                "--disk-reserve-bytes",
                "1",
            ],
            stderr=subprocess.PIPE,
        )
        try:
            deadline = time.monotonic() + 10
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
                connection.settimeout(30)
                # The socket file exists from bind(), before the receiver listens.
                while connection.connect_ex(str(socket_path)) != 0:
                    assert child.poll() is None and time.monotonic() < deadline, "receiver socket"
                    time.sleep(0.01)
                connection.sendall(
                    struct.pack("<IHHQ32s16s", HELLO_MAGIC, 1, 64, 7, TEST_TOKEN, bytes(16))
                )
                # Once the whole frame is written the receiver never blocks
                # in a read until it has answered. Freeze it at once: with no
                # answer written yet, the stop is delivered on continue where
                # it froze, while it works. The browser then sends nothing more.
                connection.sendall(frame)
                child.send_signal(signal.SIGSTOP)
                _, status = os.waitpid(child.pid, os.WUNTRACED)
                assert os.WIFSTOPPED(status), f"the receiver ended before the stop: status {status}"
                raced = not select.select([connection], [], [], 0)[0]
                started = time.monotonic()
                child.send_signal(signal.SIGTERM)
                child.send_signal(signal.SIGCONT)
                try:
                    _, errors = child.communicate(timeout=10)
                except subprocess.TimeoutExpired:
                    raise AssertionError(
                        "SIGTERM while the receiver consumed an artifact did not stop it; it "
                        "waits for a frame the idle browser never sends"
                    ) from None
                stopped = time.monotonic() - started
        finally:
            if child.poll() is None:
                child.kill()
                child.communicate()
        assert child.returncode == 0, errors.decode()
        assert "Artifact receiver stopped:" in errors.decode(), errors.decode()
    return stopped if raced else None


def check_broker_stop(broker: str) -> None:
    """SIGUSR1 stops the socket broker at each wait, with the browser connected or not."""
    for phase in ("connection", "authentication", "events"):
        with tempfile.TemporaryDirectory(prefix="reb-bstop-", dir="/tmp") as temporary:
            root = Path(temporary)
            token = root / "token"
            token.write_text("a" * 64)
            token.chmod(0o600)
            socket_path = root / "broker.sock"
            child = subprocess.Popen(
                [
                    broker,
                    "--store",
                    str(root / "events.jsonl"),
                    "--socket",
                    str(socket_path),
                    "--token-file",
                    str(token),
                    "--session-id",
                    "7",
                    "--category-mask",
                    "1",
                    "--duration-seconds",
                    "3600",
                ],
                stderr=subprocess.PIPE,
            )
            connection = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                deadline = time.monotonic() + 10
                while not socket_path.is_socket():
                    assert child.poll() is None and time.monotonic() < deadline, "broker socket"
                    time.sleep(0.01)
                if phase != "connection":
                    while connection.connect_ex(str(socket_path)) != 0:
                        assert child.poll() is None and time.monotonic() < deadline, "listen"
                        time.sleep(0.01)
                if phase == "events":
                    connection.sendall(
                        struct.pack("<IHHQ32s16s", HELLO_MAGIC, 1, 64, 7, TEST_TOKEN, bytes(16))
                    )
                time.sleep(0.1)
                child.send_signal(signal.SIGUSR1)
                try:
                    _, errors = child.communicate(timeout=10)
                except subprocess.TimeoutExpired:
                    raise AssertionError(f"SIGUSR1 awaiting {phase} did not stop the broker") from None
            finally:
                connection.close()
                if child.poll() is None:
                    child.kill()
                    child.communicate()
            assert child.returncode == 0, errors.decode()
            assert "Broker stopped:" in errors.decode(), errors.decode()
    print(
        "PASS event broker stop: SIGUSR1 ends the socket broker awaiting a connection, its "
        "authentication or the next event"
    )


def check_receiver_recovery(receiver: str) -> None:
    """Interrupted-append recovery in the production executable.

    Commit rollback is driven by injected fsync failures in tests/artifact_test.cpp;
    macOS does not apply RLIMIT_FSIZE to O_APPEND writes, so it cannot be used here.
    """
    with tempfile.TemporaryDirectory(prefix="reb-recover-") as temporary:
        store = Path(temporary) / "artifacts"
        manifest = store / "manifest.jsonl"
        subprocess.run(
            [receiver, "--store", str(store)],
            input=artifact_frame(1, b"one();"),
            capture_output=True,
            check=True,
            timeout=10,
        )
        before = manifest.read_bytes()
        # An interrupted append leaves a final record without its newline.
        torn = b'{"protocol_version":1,"artifact_id":"9'
        with manifest.open("ab") as stream:
            stream.write(torn)
        recovered = subprocess.run(
            [receiver, "--store", str(store)],
            input=b"",
            capture_output=True,
            check=True,
            timeout=10,
        )
        note = f"removed an unacknowledged final record of {len(torn)} bytes".encode()
        assert note in recovered.stderr, recovered.stderr.decode()
        assert manifest.read_bytes() == before, "only the torn record is removed"
        resumed = subprocess.run(
            [receiver, "--store", str(store)],
            input=artifact_frame(2, b"two();"),
            capture_output=True,
            check=True,
            timeout=10,
        )
        assert b"removed an unacknowledged" not in resumed.stderr
        assert len(manifest.read_bytes().splitlines()) == 2
        # A receiver killed with streams open leaves their partial files, and
        # no later clean exit would reach them.
        killed = subprocess.Popen(
            [receiver, "--store", str(store)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        partial = [store / "artifact-500.part", store / "artifact-501.part"]
        try:
            assert killed.stdin is not None
            killed.stdin.write(
                open_frame(500)
                + open_frame(501)
                + stream_frame(OP_DATA, 500, b"partial();")
            )
            killed.stdin.flush()
            deadline = time.monotonic() + 10
            while not all(path.exists() for path in partial):
                assert killed.poll() is None and time.monotonic() < deadline, "partial stream files"
                time.sleep(0.01)
        finally:
            killed.kill()
            killed.communicate(timeout=10)
        assert killed.returncode == -signal.SIGKILL
        assert all(path.exists() for path in partial), "SIGKILL leaves the partial files"
        restarted = subprocess.Popen(
            [receiver, "--store", str(store)], stdin=subprocess.PIPE, stderr=subprocess.PIPE
        )
        _, errors = restarted.communicate(artifact_frame(3, b"three();"), timeout=10)
        assert restarted.returncode == 0, errors.decode()
        assert b"removed 2 partial stream files" in errors, errors.decode()
        assert not list(store.glob("*.part")), "no partial stream file survives a restart"
        assert len(manifest.read_bytes().splitlines()) == 3, "capture resumes on the same store"
    print(
        "PASS artifact receiver recovery: an interrupted final record is cut back with a note, "
        "partial stream files from a killed receiver are removed and counted, and capture "
        "resumes on the same store"
    )
