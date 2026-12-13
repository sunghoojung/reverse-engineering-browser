"""Real broker and receiver writer guards: lifetime, flush, competing owners and aliases."""

import fcntl
import hashlib
import os
import select
import subprocess
import tempfile
from pathlib import Path

from evidence_store_validation.events import validate_store


def validate_writer_guards(broker: Path, receiver: Path, producer: Path) -> None:
    """Real writer lifetime barriers; no sleeps, browser, sockets or network."""
    marker = b"REB_EVIDENCE_GUARD_V1\n"
    with tempfile.TemporaryDirectory(prefix="reb-guard-check-") as temporary:
        root = Path(temporary)
        for binary, store, guard, ready in [
            (broker, root / "events.jsonl", root / "events.jsonl.reb-lock-v1", b"Event store ready\n"),
            (receiver, root / "artifacts", root / "artifacts/evidence.reb-lock-v1", b"Artifact store ready\n"),
        ]:
            command = [str(binary.resolve()), "--store", str(store)]
            child = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
            try:
                assert child.stderr is not None and child.stdin is not None
                assert select.select([child.stderr], [], [], 10)[0], "Writer readiness deadline"
                assert child.stderr.readline() == ready, "Writer failed before acquiring its guard"
                assert guard.read_bytes() == marker
                assert guard.stat().st_mode & 0o777 == 0o600
                inode = guard.stat().st_ino
                with guard.open("rb") as held:
                    try:
                        fcntl.flock(held, fcntl.LOCK_SH | fcntl.LOCK_NB)
                    except BlockingIOError:
                        pass
                    else:
                        raise AssertionError("A live writer did not retain its exclusive guard")
                before = hashlib.sha256(store.read_bytes()).digest() if store.is_file() else None
                competing = subprocess.run(command, input=b"", capture_output=True, timeout=10, check=False)
                assert competing.returncode != 0, "A second writer acquired the same store"
                if before is not None:
                    assert hashlib.sha256(store.read_bytes()).digest() == before, "Competing writer truncated evidence"
                # Broker output is deliberately buffered until EOF. Its lifetime
                # guard covers the final delayed stream flush and stream close.
                if binary == broker:
                    events = subprocess.run([str(producer.resolve())], capture_output=True, timeout=10, check=True).stdout
                    child.stdin.write(events)
                    child.stdin.flush()
                    with guard.open("rb") as held:
                        try:
                            fcntl.flock(held, fcntl.LOCK_SH | fcntl.LOCK_NB)
                        except BlockingIOError:
                            pass
                        else:
                            raise AssertionError("Buffered broker released its writer guard early")
                child.stdin.close()
                assert child.wait(timeout=10) == 0
                assert guard.stat().st_ino == inode and guard.read_bytes() == marker
                with guard.open("rb") as held:
                    fcntl.flock(held, fcntl.LOCK_SH | fcntl.LOCK_NB)
                    before = hashlib.sha256(store.read_bytes()).digest() if store.is_file() else None
                    blocked = subprocess.run(command, input=b"", capture_output=True, timeout=10, check=False)
                    assert blocked.returncode != 0, "Writer bypassed an export lease"
                    if before is not None:
                        assert hashlib.sha256(store.read_bytes()).digest() == before
                if binary == broker:
                    assert validate_store(store) == 14
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=10)
            # Process death releases the lease without deleting/replacing the
            # immutable inode. It does not certify complete captured evidence.
            child = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
            try:
                assert child.stderr is not None
                assert select.select([child.stderr], [], [], 10)[0]
                assert child.stderr.readline() == ready
                child.kill()
                child.wait(timeout=10)
                with guard.open("rb") as held:
                    fcntl.flock(held, fcntl.LOCK_SH | fcntl.LOCK_NB)
                assert guard.stat().st_ino == inode
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=10)
        # Every alias and output role must participate before first mutation.
        event = root / "held.jsonl"
        command = [str(broker.resolve()), "--store", str(event)]
        subprocess.run(command, input=b"", capture_output=True, timeout=10, check=True)
        event.write_bytes(b"original retained bytes\n")
        event_guard = root / "held.jsonl.reb-lock-v1"
        with event_guard.open("rb") as held:
            fcntl.flock(held, fcntl.LOCK_SH | fcntl.LOCK_NB)
            for alias_kind in ("symlink", "hardlink"):
                alias = root / f"{alias_kind}.jsonl"
                if alias_kind == "symlink":
                    alias.symlink_to(event)
                else:
                    os.link(event, alias)
                failed = subprocess.run([str(broker.resolve()), "--store", str(alias)], input=b"", capture_output=True, timeout=10, check=False)
                assert failed.returncode != 0
                assert event.read_bytes() == b"original retained bytes\n"
                alias.unlink()
            fresh = root / "new-main.jsonl"
            failed = subprocess.run([str(broker.resolve()), "--store", str(fresh), "--trace-store", str(event)], input=b"", capture_output=True, timeout=10, check=False)
            assert failed.returncode != 0 and not fresh.exists()
            failed = subprocess.run([str(broker.resolve()), "--store", str(event_guard)], input=b"", capture_output=True, timeout=10, check=False)
            assert failed.returncode != 0 and event_guard.read_bytes() == marker
        artifacts = root / "aliased-artifacts"
        artifacts.mkdir()
        manifest = artifacts / "manifest.jsonl"
        for alias_kind in ("symlink", "hardlink"):
            if alias_kind == "symlink":
                manifest.symlink_to(event)
            else:
                os.link(event, manifest)
            failed = subprocess.run([str(receiver.resolve()), "--store", str(artifacts)], input=b"", capture_output=True, timeout=10, check=False)
            assert failed.returncode != 0
            assert event.read_bytes() == b"original retained bytes\n"
            manifest.unlink()
        external_blobs = root / "external-blobs"
        external_blobs.mkdir()
        (artifacts / "blobs").rmdir()
        (artifacts / "blobs").symlink_to(external_blobs, target_is_directory=True)
        failed = subprocess.run([str(receiver.resolve()), "--store", str(artifacts)], input=b"", capture_output=True, timeout=10, check=False)
        assert failed.returncode != 0 and not list(external_blobs.iterdir())
        (artifacts / "blobs").unlink()
        (artifacts / "blobs").mkdir()
        for forbidden in (artifacts / "manifest.jsonl", artifacts / "artifact-1.part", artifacts / "blobs" / ("0" * 64 + ".bin")):
            failed = subprocess.run([str(broker.resolve()), "--store", str(forbidden)], input=b"", capture_output=True, timeout=10, check=False)
            assert failed.returncode != 0 and not forbidden.exists()

    print("Evidence writer guard check passed (lifetime, buffered flush, competing owners, shared export and process death)")
