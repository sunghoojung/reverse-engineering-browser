#!/usr/bin/env python3
"""Extract a digest-pinned official LLVM release privately; never install system-wide.

The archive is an immutable llvm/llvm-project GitHub release asset, so the pin
stays downloadable (unlike rotating apt.llvm.org snapshot pools). Only the
compiler, linker, archive tools and Clang resource directory are extracted.
"""

import argparse
import contextlib
import hashlib
import http.client
import http.server
import io
import json
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
FLAGS = ["-fdiagnostics-show-inlining-chain", "-fno-lifetime-dse",
         "-fsanitize-ignore-for-ubsan-feature=array-bounds",
         "-fsanitize-ignore-for-ubsan-feature=return"]
RELEASE_PREFIX = "https://github.com/llvm/llvm-project/releases/download/"
MAX_ARCHIVE_BYTES = 2 * 1024**3
# The pause doubles after every try: 5, 10, 20, 40 and 80 seconds.
DOWNLOAD_TRIES = 6
DOWNLOAD_PAUSE_SECONDS = 5
# Written inside a prefix this tool creates, so a rerun can tell its own
# incomplete extraction from a toolchain it must never overwrite.
PREFIX_MARKER = ".reb-native-llvm.json"


def write_json(path, value):
    """Replace a status record only with complete bytes."""
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile("w", dir=path.parent, prefix=f".{path.name}.", delete=False) as target:
        temporary = Path(target.name)
        target.write(json.dumps(value, indent=2) + "\n")
    try:
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)


def claim_prefix(prefix):
    """Create the private prefix, or replace only one this tool left incomplete."""
    marker = prefix / PREFIX_MARKER
    if prefix.is_symlink():
        raise ValueError("The private prefix must not be a symlink")
    if prefix.exists() and any(prefix.iterdir()):
        status = None
        if marker.is_file() and not marker.is_symlink():
            try:
                status = json.loads(marker.read_text()).get("status")
            except (ValueError, AttributeError):
                status = None
        if status not in ("installing", "failed"):
            raise ValueError("Use a fresh private prefix; never overwrite an existing toolchain")
        print(f"Removing the incomplete toolchain an earlier attempt left in {prefix}", flush=True)
        shutil.rmtree(prefix)
    prefix.mkdir(parents=True, exist_ok=True)


def validate_manifest(manifest):
    if manifest.get("version") != 2 or manifest.get("compiler_major") != 23:
        raise ValueError("Unsupported LLVM manifest")
    release, url, root = manifest.get("release"), manifest.get("url"), manifest.get("root")
    if not isinstance(release, str) or not re.fullmatch(r"llvmorg-23\.\d+\.\d+", release):
        raise ValueError("Release must be an official llvmorg-23.x.y tag")
    if not isinstance(url, str) or not url.startswith(RELEASE_PREFIX + release + "/") \
            or not re.fullmatch(r"[A-Za-z0-9:/._-]+\.tar\.zst", url):
        raise ValueError("Archive must be a .tar.zst asset of the pinned official release")
    if not isinstance(root, str) or not re.fullmatch(r"LLVM-23\.\d+\.\d+-Linux-X64", root):
        raise ValueError("Invalid archive root")
    if not re.fullmatch(r"[0-9a-f]{64}", str(manifest.get("sha256", ""))):
        raise ValueError("Invalid archive digest")
    size = manifest.get("size")
    if not isinstance(size, int) or isinstance(size, bool) or not 0 < size <= MAX_ARCHIVE_BYTES:
        raise ValueError("Invalid archive size")
    members = manifest.get("members")
    if not isinstance(members, list) or not 1 <= len(members) <= 32 or len(set(members)) != len(members):
        raise ValueError("Unbounded or duplicate member list")
    for member in members:
        path = PurePosixPath(member) if isinstance(member, str) else None
        if path is None or path.is_absolute() or ".." in path.parts or \
                not re.fullmatch(r"(bin|lib)/[A-Za-z0-9+._/-]+", member):
            raise ValueError("Invalid archive member")
    for required in ("bin/clang-23", "bin/clang++", "bin/ld.lld", "lib/clang/23"):
        if required not in members:
            raise ValueError("Missing required member: " + required)
    return manifest


def fetch(url, target, size, timeout):
    """Ask once for the bytes target still lacks, and append what arrives."""
    held = target.stat().st_size
    request = urllib.request.Request(url, headers={"Range": f"bytes={held}-"} if held else {})
    with urllib.request.urlopen(request, timeout=timeout) as source, target.open("ab") as output:
        if held and source.status != 206:
            print("The server sends the archive from its start again", flush=True)
            output.truncate(0)
            held = 0
        elif held and not source.headers.get("Content-Range", "").startswith(f"bytes {held}-"):
            output.truncate(0)
            raise OSError("The server sent another part of the archive than the one asked for")
        # read1 hands over what has arrived, so a time-out loses none of it.
        while data := source.read1(1024 * 1024):
            held += len(data)
            if held > size:
                raise ValueError("Archive exceeded pinned size")
            output.write(data)
    if held < size:
        raise OSError(f"The connection ended after {held} of {size} bytes")


def download(url, target, size, sha256, tries=DOWNLOAD_TRIES, pause=DOWNLOAD_PAUSE_SECONDS, timeout=120):
    """Fetch the pinned archive, going on where a broken connection stopped.

    Only a failed transfer is tried again. The size and digest are checked over
    the whole file at the end, however many pieces it came in, and wrong bytes
    are never fetched again.
    """
    target.write_bytes(b"")
    for attempt in range(1, tries + 1):
        try:
            fetch(url, target, size, timeout)
            break
        except (OSError, http.client.HTTPException) as error:
            if isinstance(error, urllib.error.HTTPError) and error.code in (404, 410):
                raise
            held = target.stat().st_size
            print(f"Download try {attempt} of {tries} failed with {held} of {size} bytes held: {error}", flush=True)
            if attempt == tries:
                raise RuntimeError(f"The archive did not arrive in {tries} tries: {error}") from error
            time.sleep(pause * 2 ** (attempt - 1))
    digest = hashlib.sha256()
    with target.open("rb") as archive:
        while data := archive.read(4 * 1024 * 1024):
            digest.update(data)
    if target.stat().st_size != size or digest.hexdigest() != sha256:
        raise ValueError("Archive identity mismatch")


def check_claim(claim, marker, incomplete, complete):
    """A rerun replaces only this tool's own unfinished directory."""
    with tempfile.TemporaryDirectory() as directory:
        target = Path(directory) / "target"
        claim(target)
        (target / "partial").write_text("left by an interrupted attempt")
        for status in incomplete:
            (target / marker).write_text(json.dumps({"status": status}))
            (target / "partial").write_text("left by an interrupted attempt")
            claim(target)
            assert not (target / "partial").exists()
        for status in (complete, None):
            (target / marker).write_text(json.dumps({"status": status}))
            (target / "kept").write_text("not ours to remove")
            try:
                claim(target)
            except ValueError:
                pass
            else:
                raise AssertionError(f"Directory with status {status} was replaced")
            assert (target / "kept").exists()
        (target / marker).unlink()
        try:
            claim(target)
        except ValueError:
            pass
        else:
            raise AssertionError("Unmarked directory was replaced")
        assert (target / "kept").exists()


def check_download():
    """Download from a local server that fails in the ways a real one does."""
    body = b"".join(hashlib.sha256(bytes([block % 256, block // 256])).digest() for block in range(40_000))
    size, part = len(body), 500_000
    wrong = body[:-1] + bytes([body[-1] ^ 1])

    def serve(answers, tries=4, timeout=30):
        """One answer per request: status, first byte, bytes sent, content, whether to hang."""
        ranges, release = [], threading.Event()

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(self):
                status, start, sent, content, hang = answers[min(len(ranges), len(answers) - 1)]
                ranges.append(self.headers.get("Range"))
                self.send_response(status)
                self.send_header("Content-Length", str(len(content) - start))
                if status == 206:
                    self.send_header("Content-Range", f"bytes {start}-{len(content) - 1}/{len(content)}")
                self.end_headers()
                # A client that refuses the rest of an answer closes it early.
                with contextlib.suppress(ConnectionError):
                    self.wfile.write(content[start:start + sent])
                    self.wfile.flush()
                if hang:
                    release.wait(30)

        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server, \
                tempfile.TemporaryDirectory() as directory:
            threading.Thread(target=server.serve_forever, args=(0.01,), daemon=True).start()
            target = Path(directory) / "archive"
            try:
                with contextlib.redirect_stdout(io.StringIO()):
                    download(f"http://127.0.0.1:{server.server_port}/archive", target, size,
                             hashlib.sha256(body).hexdigest(), tries=tries, pause=0.01, timeout=timeout)
                assert target.read_bytes() == body
                return ranges, None
            except (ValueError, RuntimeError, OSError) as error:
                return ranges, error
            finally:
                release.set()
                server.shutdown()

    rest = f"bytes={part}-"
    cases = (
        ("a whole answer", [(200, 0, size, body, False)], [None], None),
        ("dropped twice, then resumed",
         [(200, 0, part, body, False), (206, part, part, body, False), (206, 2 * part, size, body, False)],
         [None, rest, f"bytes={2 * part}-"], None),
        ("dropped, then Range ignored",
         [(200, 0, part, body, False), (200, 0, size, body, False)], [None, rest], None),
        ("dropped, then another part sent",
         [(200, 0, part, body, False), (206, part + 1, size, body, False), (200, 0, size, body, False)],
         [None, rest, None], None),
        ("busy at first", [(503, 0, size, b"busy", False), (200, 0, size, body, False)], [None, None], None),
        ("wrong bytes", [(200, 0, size, wrong, False)], [None], "identity mismatch"),
        ("wrong bytes after a drop",
         [(200, 0, part, body, False), (206, part, size, wrong, False)], [None, rest], "identity mismatch"),
        ("more bytes than pinned", [(200, 0, size + 1, body + b"x", False)], [None], "exceeded pinned size"),
        ("never whole", [(200, 0, 0, body, False)], [None] * 4, "did not arrive in 4 tries"),
        ("not there", [(404, 0, size, b"none", False)], [None], "404"),
    )
    for name, answers, requests, failure in cases:
        ranges, error = serve(answers)
        assert ranges == requests, (name, ranges)
        assert (error is None) if failure is None else (failure in str(error)), (name, error)
    ranges, error = serve([(200, 0, part, body, True), (206, part, size, body, False)], timeout=1)
    assert ranges == [None, rest] and error is None, ("a stalled connection", ranges, error)


def self_test():
    good = {"version": 2, "compiler_major": 23, "release": "llvmorg-23.1.4",
            "url": RELEASE_PREFIX + "llvmorg-23.1.4/LLVM-23.1.4-Linux-X64.tar.zst",
            "sha256": "a" * 64, "size": 8, "root": "LLVM-23.1.4-Linux-X64",
            "members": ["bin/clang-23", "bin/clang++", "bin/ld.lld", "lib/clang/23"]}
    validate_manifest(good)
    validate_manifest(json.loads((ROOT / "tools/native-llvm23-release.json").read_text()))
    for field, value in (("url", "https://apt.llvm.org/x.tar.zst"), ("sha256", "bad"),
                         ("size", -1), ("members", ["../outside"]), ("release", "main"),
                         ("url", RELEASE_PREFIX + "llvmorg-23.1.3/LLVM-23.1.4-Linux-X64.tar.zst")):
        bad = json.loads(json.dumps(good))
        bad[field] = value
        try:
            validate_manifest(bad)
        except ValueError:
            pass
        else:
            raise AssertionError("Invalid manifest accepted: " + field)
    check_claim(claim_prefix, PREFIX_MARKER, ("installing", "failed"), "passed")
    check_download()
    print("PASS official LLVM release manifest validation, prefix recovery and download retries "
          "against a local server; nothing fetched from outside")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--prefix", type=Path)
    parser.add_argument("--manifest", type=Path, default=ROOT / "tools/native-llvm23-release.json")
    parser.add_argument("--receipt", type=Path)
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return
    if args.prefix is None or args.receipt is None:
        parser.error("--prefix and --receipt are required")
    manifest_bytes = args.manifest.read_bytes()
    manifest = validate_manifest(json.loads(manifest_bytes))
    prefix = args.prefix.absolute()
    claim_prefix(prefix)
    prefix = prefix.resolve()
    receipt = {"status": "installing", "manifest_sha256": hashlib.sha256(manifest_bytes).hexdigest(),
               "release": manifest["release"], "archive_sha256": manifest["sha256"],
               "prefix": str(prefix), "system_installation": False}
    # Recorded before any work, so an interrupted run is visible as one.
    write_json(prefix / PREFIX_MARKER, receipt)
    write_json(args.receipt, receipt)
    try:
        if shutil.disk_usage(prefix).free < 4 * 1024**3:
            raise RuntimeError("Need 4GiB free for the download and private LLVM extraction")
        if shutil.which("zstd") is None:
            raise RuntimeError("Missing required tool: zstd")
        with tempfile.TemporaryDirectory(prefix="llvm-release-", dir=prefix.parent) as downloads:
            archive = Path(downloads) / "llvm.tar.zst"
            download(manifest["url"], archive, manifest["size"], manifest["sha256"])
            members = [manifest["root"] + "/" + member for member in manifest["members"]]
            # Release archives use a 1 GiB zstd window; the default decoder limit is lower.
            decompress = subprocess.Popen(["zstd", "-dc", "--long=31", str(archive)],
                                          stdout=subprocess.PIPE)
            subprocess.run(["tar", "-x", "--no-same-owner", "-C", str(prefix), "-f", "-", *members],
                           stdin=decompress.stdout, check=True, timeout=1800)
            decompress.stdout.close()
            if decompress.wait(timeout=60):
                raise RuntimeError("Archive decompression failed")
        bin_dir = prefix / manifest["root"] / "bin"
        for path in (prefix / manifest["root"]).rglob("*"):
            resolved = path.resolve()
            if prefix not in resolved.parents:
                raise ValueError("Extracted path escapes the private prefix: " + str(path))
        # The runtime driver selects compilers by their versioned names.
        (bin_dir / "clang++-23").symlink_to("clang++")
        compiler = bin_dir / "clang++-23"
        version = subprocess.check_output([str(compiler), "--version"], text=True, timeout=30)
        if not re.search(r"clang version 23\.", version):
            raise RuntimeError("Extracted compiler is not LLVM23")
        probe = prefix / "flag-probe.cc"
        probe.write_text("int main() { return 0; }\n")
        subprocess.run([str(compiler), "-Werror", "-fsyntax-only", *FLAGS, str(probe)],
                       check=True, timeout=60)
        linker = bin_dir / "ld.lld"
        linker_version = subprocess.check_output([str(linker), "--version"], text=True, timeout=30)
        if not re.search(r"LLD 23\.", linker_version):
            raise RuntimeError("Extracted linker is not LLVM23")
        executable = prefix / "link-probe"
        subprocess.run([str(compiler), "-Werror", *FLAGS, "-fuse-ld=" + str(linker),
                        str(probe), "-o", str(executable)], check=True, timeout=60)
        subprocess.run([str(executable)], check=True, timeout=30)
        receipt.update(status="passed", compiler=version.splitlines()[0], accepted_flags=FLAGS,
                       linker=linker_version.strip(), compile_link_execute_probe=True,
                       bin=str(bin_dir))
        print(json.dumps({"bin": str(bin_dir)}))
    except Exception as error:
        receipt.update(status="failed", error=str(error))
        raise
    finally:
        write_json(prefix / PREFIX_MARKER, receipt)
        write_json(args.receipt, receipt)


if __name__ == "__main__":
    main()
