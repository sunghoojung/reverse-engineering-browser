"""Carrying a finished, recorded workspace forward to a newer commit."""

import contextlib
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import time
from types import SimpleNamespace
from unittest import mock

from integrated_brave_state_tests.fixture import HELPER, git

sys.path.insert(0, str(HELPER.parent))
import brave_carry  # noqa: E402


PATCHES = "browser/integration/brave/patches/"
OVERLAY = "browser/integration/brave/overlay/"
GIB = 1024 * 1024  # In KiB.


def deps_log(records):
    """A Ninja deps log: `records` maps each output to its inputs."""
    paths, data = [], b"# ninjadeps\n" + struct.pack("<i", 4)

    def number(path):
        nonlocal data
        if path not in paths:
            name = os.fsencode(path)
            name += b"\0" * (-len(name) % 4)
            data += struct.pack("<I", len(name) + 4) + name + struct.pack("<I", ~len(paths) & 0xffffffff)
            paths.append(path)
        return paths.index(path)

    for output, inputs in records.items():
        ids = [number(output), 0, 0, *map(number, inputs)]
        data += struct.pack("<I", 1 << 31 | 4 * len(ids)) + struct.pack(f"<{len(ids)}i", *ids)
    return data


def tree(root):
    """Everything a write to this tree would change."""
    result = {}
    for path in (root, *root.rglob("*")):
        status = path.lstat()
        content = os.readlink(path) if path.is_symlink() else path.read_bytes() if path.is_file() else None
        result[str(path)] = (content, status.st_mode, status.st_mtime_ns, status.st_ino)
    return result


def new_file(name, line):
    return (f"diff --git a/{name} b/{name}\nnew file mode 100644\n--- /dev/null\n+++ b/{name}\n"
            f"@@ -0,0 +1 @@\n+{line}\n")


class CarryTests:
    def finished_checkout(self):
        """`self.repo` with a finished build in upstream/, and `self.newer`, a clone of it to carry to."""
        # The guards record real paths, and a build writes real paths; macOS links its temporary folder.
        self.root, self.repo, self.brave, self.chromium, self.v8 = (
            path.resolve() for path in (self.root, self.repo, self.brave, self.chromium, self.v8))
        self.sync_fixture()
        scripts, tools = self.repo / "scripts", self.repo / "tools"
        (scripts / "sync.sh").rename(scripts / "sync-browser-integration.sh")
        shutil.copyfile(HELPER.parent.parent / "scripts/build-integrated-brave.sh", scripts / "build-integrated-brave.sh")
        (scripts / "bootstrap-brave.sh").write_text("exit 91\n")
        for script in scripts.iterdir():
            script.chmod(0o755)
        (tools / "check-brave-services.py").write_text("")
        # The free space these tests see is the one they write into this file.
        self.free = self.root / "free-kib"
        self.free.write_text(str(500 * GIB))
        staged = tools / "brave_carry.py"
        text = staged.read_text()
        self.assertEqual(text.count("    status = os.statvfs(path)\n"), 1)
        staged.write_text(text.replace("    status = os.statvfs(path)\n", f"    return int(open({str(self.free)!r}).read())\n"))
        overlay = self.repo / OVERLAY / "ignored"
        (overlay / "edited.cc").write_text("before\n")
        (overlay / "leaves.cc").write_text("moved by the next release\n")
        (overlay / "api.mojom").write_text("headers are generated from this\n")
        # An overlay file that stands in for one of Brave's own.
        (self.brave / "own.cc").write_text("Brave's own\n")
        git(self.brave, "add", "own.cc")
        git(self.brave, "commit", "-qm", "a file of Brave's own")
        (self.repo / "browser/config/brave-core.rev").write_text(git(self.brave, "rev-parse", "HEAD"))
        (self.repo / OVERLAY / "own.cc").write_text("owned in its place\n")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-qm", "finished commit")
        self.workspace = self.chromium.parent
        self.pristine = self.root / "pristine"
        shutil.copytree(self.workspace, self.pristine, symlinks=True)
        self.output = self.chromium / "out/Component_arm64"
        # An old build: every timestamp of the finished checkout lies before the carry.
        self.build_in(self.repo, self.brave)
        self.carried = self.root / "carry-01"
        self.assertEqual(len(str(self.carried)), len(str(self.workspace)))
        self.newer = self.clone_source("newer")

    def clone_source(self, name):
        target = self.root / name
        subprocess.check_call(["git", "clone", "-q", str(self.repo), str(target)])
        git(target, "config", "user.name", "Fixture")
        git(target, "config", "user.email", "fixture@example.invalid")
        return target

    def newer_inputs(self):
        """What a new release brings: patches at the end of their stacks, a new, an edited and a moved overlay file."""
        for relative, text in {
            PATCHES + "0002.patch": new_file("late.cc", "late"),
            PATCHES + "v8/0003.patch": ("diff --git a/tracked.txt b/tracked.txt\n--- a/tracked.txt\n+++ b/tracked.txt\n"
                                        "@@ -1,2 +1,2 @@\n-second\n+third\n context\n"),
            OVERLAY + "ignored/edited.cc": "after\n",
            OVERLAY + "ignored/new.cc": "new\n",
            "README.md": "nothing the browser reads\n",
        }.items():
            (self.newer / relative).write_text(text)
        (self.newer / OVERLAY / "ignored/leaves.cc").rename(self.newer / OVERLAY / "ignored/moved.cc")
        git(self.newer, "add", "-A")
        git(self.newer, "commit", "-qm", "newer inputs")

    def state(self, repository, brave, *arguments):
        return subprocess.run([sys.executable, str(repository / "tools" / HELPER.name), *arguments,
                               "--repository", str(repository), "--brave", str(brave),
                               "--receipt", str(repository / "build/integrated-brave-state.json")],
                              capture_output=True, text=True, check=False)

    def passes(self, result):
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result.stdout

    def carry(self, *extra, target=None):
        return self.state(self.newer, (target or self.carried) / "src/brave", "carry",
                          "--previous-repository", str(self.repo),
                          "--previous-receipt", str(self.repo / "build/integrated-brave-state.json"), *extra)

    def refuses(self, expected, *extra, target=None):
        result = self.carry(*extra, target=target)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("error: SOURCE_CARRY_REFUSED", result.stdout)
        message = json.loads(next(line for line in result.stdout.splitlines()
                                  if line.startswith("message: "))[len("message: "):])
        self.assertIn(expected, message)
        self.assertFalse((target or self.carried).joinpath("src").exists() and target is None)
        return message

    def sync(self, repository, brave):
        environment = {key: value for key, value in os.environ.items() if not key.startswith("REB_")}
        environment["REB_BRAVE_DIRECTORY"] = str(brave)
        return subprocess.run(["bash", str(repository / "scripts/sync-browser-integration.sh")], env=environment,
                              capture_output=True, text=True, check=False)

    def write_output(self, chromium, browser):
        root, output = chromium.parent, chromium / "out/Component_arm64"
        executable = output / "Brave Browser.app/Contents/MacOS/Brave Browser"
        executable.parent.mkdir(parents=True, exist_ok=True)
        executable.write_text(browser)
        executable.chmod(0o755)
        (output / "obj/brave").mkdir(parents=True, exist_ok=True)
        (output / "gen/v8").mkdir(parents=True, exist_ok=True)
        (output / "args.gn").write_text("is_component_build = true\n")
        for name in ("reached.o", "other.o"):
            (output / "obj/brave" / name).write_bytes(b"o" * 65536)
        (output / ".siso_deps").write_bytes(deps_log({
            "obj/brave/reached.o": ["../../brave/ignored/edited.cc", "../../base.h"],
            "obj/brave/other.o": ["../../base.h", f"{root}/src/generated.h"]}))
        (output / ".siso_fs_state").write_text(f"\x12{root}/src/out/Component_arm64/obj/brave/other.o\x18")
        (output / ".siso_fs_state.0").write_text(f"{root}/src/older")
        (output / "toolchain.ninja").write_text(f"command = {root}/src/tool --root={root}\n")
        (output / "gen/v8/template.d").write_text(f"gen/v8/a.h: {root}/src/v8/template.h\n")
        link = output / "gen/cxx.h"
        if not link.is_symlink():
            link.symlink_to(root / "src/brave/cxx.h")
        shims = root / "src/brave/ignored/.bin"
        shims.mkdir(parents=True, exist_ok=True)
        (shims / "tool").write_text(f"NODE_PATH={root}/src/brave/node_modules\n")

    def build_in(self, repository, brave):
        """The guarded phases of build-integrated-brave.sh, with the compiler left out."""
        self.passes(self.state(repository, brave, "check"))
        self.passes(self.state(repository, brave, "begin", "--phase", "sync"))
        self.passes(self.sync(repository, brave))
        self.passes(self.state(repository, brave, "record"))
        self.passes(self.state(repository, brave, "begin", "--phase", "prepare"))
        (brave.parent / "branding.txt").write_bytes((brave / ".gitignore").read_bytes())
        self.passes(self.state(repository, brave, "record"))
        self.write_output(brave.parent, "browser of " + git(repository, "rev-parse", "HEAD"))
        self.passes(self.state(repository, brave, "check"))
        self.passes(self.state(repository, brave, "complete"))
        return json.loads((repository / "build/integrated-brave-complete.json").read_text())

    def test_carried_checkout_ends_as_a_fresh_one_and_leaves_the_original_alone(self):
        self.finished_checkout()
        self.newer_inputs()
        before, source = tree(self.workspace), tree(self.repo)
        ready = self.passes(self.carry("--dry-run"))
        self.assertIn("status: ready", ready)
        self.assertIn("1 objects that a changed file reaches", ready)
        self.assertIn("6 changed source files, 1 of them removed.", ready)
        self.assertFalse(self.carried.exists() or (self.newer / "build").exists())
        self.assertIn("status: carried", self.passes(self.carry()))
        brave = self.carried / "src/brave"
        copied = self.carried / "src/out/Component_arm64"
        # Nothing in the copy can still compile against a file that the commit no longer has.
        self.assertFalse((brave / "ignored/leaves.cc").exists())
        self.assertTrue((self.brave / "ignored/leaves.cc").exists())
        for name in ("obj/brave/other.o", "obj/brave/reached.o", "args.gn"):
            self.assertEqual((copied / name).stat().st_mtime_ns, (self.output / name).stat().st_mtime_ns)
        # Every record of the copy names the copy, and nothing in it the original.
        for path in self.carried.rglob("*"):
            data = os.fsencode(os.readlink(path)) if path.is_symlink() else path.read_bytes() if path.is_file() else b""
            self.assertNotIn(os.fsencode(self.workspace), data, path)
        self.assertEqual((copied / ".siso_fs_state").read_bytes(), (self.output / ".siso_fs_state").read_bytes()
                         .replace(os.fsencode(self.workspace), os.fsencode(self.carried)))
        self.assertEqual(len(brave_carry.read_deps(copied / ".siso_deps")[1]), 2)
        self.assertFalse((copied / ".siso_fs_state.0").exists())
        # A copy that was not synchronized is not a checkout of this commit.
        early = self.state(self.newer, brave, "record")
        self.assertIn("synchronize it before recording", early.stderr)
        self.assertIn("status: already_carried", self.passes(self.carry()))
        initialize = self.state(self.newer, brave, "check", "--require-clean")
        self.assertIn("omit --init", initialize.stderr)

        overlay = "ignored/overlay.cc"
        carried = self.build_in(self.newer, brave)
        self.assertEqual((brave / overlay).stat().st_mtime_ns, (self.brave / overlay).stat().st_mtime_ns)
        for changed in ("ignored/edited.cc", "ignored/new.cc", "ignored/moved.cc", "late.cc"):
            self.assertGreater((brave / changed).stat().st_mtime_ns, (self.output / "obj/brave/reached.o").stat().st_mtime_ns)
        fresh = self.build_in(self.clone_newer("fresh"), self.pristine / "src/brave")
        self.assertEqual(carried["source"]["upstream"], fresh["source"]["upstream"])
        self.assertNotIn("carried_from", fresh["source"])
        receipt = self.repo / "build/integrated-brave-state.json"
        origin = {"integration": git(self.repo, "rev-parse", "HEAD"), "state_sha256": self.sha256(receipt),
                  "complete_sha256": self.sha256(receipt.with_name("integrated-brave-complete.json"))}
        self.assertEqual(carried["source"]["carried_from"], [origin])
        state = json.loads((self.newer / "build/integrated-brave-state.json").read_text())
        self.assertEqual(state, carried["source"])
        self.assertEqual(tree(self.workspace), before)
        self.assertEqual(tree(self.repo), source)

        # The carried build is a finished one itself, so it can be carried again with its history.
        self.repo, self.newer = self.newer, self.clone_newer("newest")
        (self.newer / OVERLAY / "ignored/new.cc").write_text("newest\n")
        git(self.newer, "commit", "-qam", "newest inputs")
        carried_again = self.root / "carry-02"
        self.passes(self.carry(target=carried_again))
        record = json.loads((self.newer / "build/integrated-brave-carry.json").read_text())
        self.assertEqual([entry["integration"] for entry in record["carried_from"]],
                         [git(self.repo, "rev-parse", "HEAD"), origin["integration"]])
        # Neither handoff would keep that history.
        for mode, error in (("adopt", "HANDOFF"), ("advance-patch", "PATCH_ADVANCE")):
            other = self.clone_newer("other-" + mode)
            refused = self.state(other, brave, mode, "--previous-repository", str(self.repo), "--previous-receipt",
                                 str(self.repo / "build/integrated-brave-state.json"))
            self.assertEqual(refused.returncode, 1, refused.stdout + refused.stderr)
            self.assertIn(error + "_REFUSED", refused.stdout)
            self.assertIn("was carried forward", refused.stdout)

    def clone_newer(self, name):
        target = self.root / name
        subprocess.check_call(["git", "clone", "-q", str(self.newer), str(target)])
        git(target, "config", "user.name", "Fixture")
        git(target, "config", "user.email", "fixture@example.invalid")
        return target

    def sha256(self, path):
        return hashlib.sha256(path.read_bytes()).hexdigest()

    def test_carry_refuses_every_source_change_it_cannot_follow(self):
        self.finished_checkout()
        before = tree(self.workspace)
        self.refuses("already at this commit")
        base = git(self.newer, "rev-parse", "HEAD")

        def write(relative, text):
            path = self.newer / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)

        def move(old, new):
            (self.newer / old).rename(self.newer / new)

        def link():
            (self.newer / OVERLAY / "ignored/overlay.cc").unlink()
            (self.newer / OVERLAY / "ignored/overlay.cc").symlink_to("edited.cc")

        deletion = ("diff --git a/tracked.txt b/tracked.txt\ndeleted file mode 100644\n--- a/tracked.txt\n+++ /dev/null\n"
                    "@@ -1 +0,0 @@\n-Brave\n")
        rename = "diff --git a/tracked.txt b/moved.txt\nsimilarity index 100%\nrename from tracked.txt\nrename to moved.txt\n"
        cases = [
            ("The pin browser/config/v8.rev changed", lambda: write("browser/config/v8.rev", "0" * 40)),
            ("bootstrap-brave.sh changed", lambda: write("scripts/bootstrap-brave.sh", "exit 92\n")),
            ("pre-initialization patch 0001.patch changed",
             lambda: write(PATCHES + "init/0001.patch", new_file("early.cc", "early"))),
            ("overlay file ignored/api.mojom was removed", lambda: (self.newer / OVERLAY / "ignored/api.mojom").unlink()),
            ("overlay file ignored/api.mojom was removed",
             lambda: move(OVERLAY + "ignored/api.mojom", OVERLAY + "ignored/other.mojom")),
            ("overlay file own.cc replaced one of Brave's own", lambda: (self.newer / OVERLAY / "own.cc").unlink()),
            ("overlay file own.cc replaced one of Brave's own", lambda: move(OVERLAY + "own.cc", OVERLAY + "ignored/own.cc")),
            ("overlay entry ignored/overlay.cc is not a regular file", link),
            ("applied patch v8/0002.patch changed",
             lambda: write(PATCHES + "v8/0002.patch", (self.newer / PATCHES / "v8/0002.patch").read_text()
                           .replace("second", "other"))),
            ("applied patch chromium/0001.patch was removed",
             lambda: (self.newer / PATCHES / "chromium/0001.patch").unlink()),
            ("applied patch 0001.patch was removed", lambda: move(PATCHES + "0001.patch", PATCHES + "0002.patch")),
            ("new patch 0000.patch sorts before 0001.patch",
             lambda: write(PATCHES + "0000.patch", new_file("early.cc", "early"))),
            ("new patch 0002.patch deletes or renames", lambda: write(PATCHES + "0002.patch", deletion)),
            ("new patch 0002.patch deletes or renames", lambda: write(PATCHES + "0002.patch", rename)),
            ("browser/other/tool.py changed, and nothing says", lambda: write("browser/other/tool.py", "")),
            ("patches/other/0001.patch changed, and nothing says",
             lambda: write(PATCHES + "other/0001.patch", new_file("early.cc", "early"))),
        ]
        for expected, change in cases:
            change()
            git(self.newer, "add", "-A")
            git(self.newer, "commit", "-qm", expected)
            with self.subTest(expected):
                message = self.refuses(expected)
                self.assertIn("--init", message)  # What to do instead.
            git(self.newer, "reset", "-q", "--hard", base)
        git(self.newer, "checkout", "-q", "--orphan", "unrelated")
        git(self.newer, "commit", "-qm", "unrelated history")
        self.assertIn("--init", self.refuses("is not an ancestor"))
        self.assertEqual(tree(self.workspace), before)
        self.assertFalse((self.newer / "build").exists())

    @contextlib.contextmanager
    def changed(self, path, text=None, link=None):
        """A file that is changed, or missing, inside the block and restored after it."""
        path, existed = Path(path), os.path.lexists(path)
        status, kept = path.lstat() if existed else None, self.root / "kept-by-test"
        if existed:
            path.rename(kept)
        path.parent.mkdir(parents=True, exist_ok=True)
        if text is not None:
            path.write_text(text)
            if status:
                path.chmod(status.st_mode & 0o777)
                os.utime(path, ns=(status.st_atime_ns, status.st_mtime_ns))
        elif link is not None:
            path.symlink_to(link)
        try:
            yield
        finally:
            if existed:
                kept.replace(path)
            elif text is not None or link is not None:
                path.unlink()

    def test_carry_refuses_an_unfinished_edited_or_busy_original(self):
        self.finished_checkout()
        self.newer_inputs()
        before = tree(self.workspace)
        build = self.repo / "build"
        state, complete = build / "integrated-brave-state.json", build / "integrated-brave-complete.json"
        recorded, finished = json.loads(state.read_text()), json.loads(complete.read_text())
        executable = "Brave Browser.app/Contents/MacOS/Brave Browser"
        cases = [
            ("previous source checkout has uncommitted changes", self.repo / "untracked.txt", "edit"),
            ("new source checkout has uncommitted changes", self.newer / "untracked.txt", "edit"),
            ("missing or symlinked", state, None),
            ("missing or symlinked", complete, None),
            ("a step was interrupted", build / "integrated-brave-pending.json", "{}"),
            ("malformed", state, json.dumps({**recorded, "note": "unknown"})),
            ("malformed", complete, json.dumps({"source": recorded})),
            ("Check that commit out", state, json.dumps({**recorded, "integration": "0" * 40})),
            ("another source state", complete, json.dumps({**finished, "source": {**recorded, "upstream": {}}})),
            ("differs from its receipt in v8", self.v8 / "tracked.txt", "edited\n"),
            ("differs from its receipt in chromium", self.chromium / "untracked.cc", "extra\n"),
            ("differs from its receipt in brave-core", self.brave / "ignored/overlay.cc", "edited\n"),
            ("not the one its completion receipt records", self.output / executable, "another browser"),
            ("not the one its completion receipt records", self.output / "args.gn", "is_component_build = false\n"),
            ("has no Siso file state", self.output / ".siso_fs_state", None),
            ("guarded build did not make this workspace", self.workspace / ".reb-source.lock", None),
            ("belongs to another Brave checkout", self.newer / "build/integrated-brave-state.json", "{}"),
            ("belongs to another Brave checkout", self.newer / "build/integrated-brave-complete.json", "{}"),
        ]
        for expected, path, text in cases:
            with self.subTest(expected, path=path.name), self.changed(path, text):
                self.refuses(expected)
        with self.changed(state, link=self.root / "elsewhere.json"):
            self.refuses("missing or symlinked")
        # An edit that keeps the size and the timestamp of the file is still an edit.
        with self.changed(self.v8 / "tracked.txt", "sEcond\ncontext\n"):
            self.refuses("differs from its receipt in v8")

        lock = os.open(self.workspace / ".reb-source.lock", os.O_RDONLY)
        try:
            import fcntl
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.refuses("Another integrated build")
        finally:
            os.close(lock)
        siso = subprocess.Popen(["bash", "-c", "exec -a siso sleep 600"])
        self.addCleanup(siso.wait)
        self.addCleanup(siso.kill)
        time.sleep(0.2)
        with self.changed(self.output / ".siso_lock", f"pid={siso.pid}\n"):
            self.refuses("A build is running")
        future = self.output / "obj/brave/other.o"
        status = future.stat()
        os.utime(future, ns=(status.st_atime_ns, time.time_ns() + 10**12))
        self.refuses("dated in the future")
        os.utime(future, ns=(status.st_atime_ns, status.st_mtime_ns))

        # None of the refusals touched the workspace. Restored files kept their timestamps too.
        after = tree(self.workspace)
        folders = {name for name, entry in before.items() if entry[0] is None}
        self.assertEqual({name: entry for name, entry in after.items() if name not in folders},
                         {name: entry for name, entry in before.items() if name not in folders})
        self.assertIn("status: carried", self.passes(self.carry()))

    def test_carry_refuses_a_name_or_a_disk_that_does_not_fit(self):
        self.finished_checkout()
        self.newer_inputs()
        self.refuses("equally long", target=self.root / "carried-forward")
        self.refuses("inside the finished workspace", target=self.workspace / "copy")
        self.refuses("already exists", target=self.workspace)
        self.refuses("does not exist", target=self.root / "a/b")
        same = self.state(self.newer, self.carried / "src/brave", "carry", "--previous-repository", str(self.newer),
                          "--previous-receipt", str(self.repo / "build/integrated-brave-state.json"))
        self.assertIn("same folder", same.stdout)
        elsewhere = self.state(self.newer, self.carried / "brave", "carry", "--previous-repository", str(self.repo),
                               "--previous-receipt", str(self.repo / "build/integrated-brave-state.json"))
        self.assertIn("must hold Brave in src/brave", elsewhere.stdout)
        self.assertIn("carry requires", self.state(self.newer, self.carried / "src/brave", "carry").stdout)
        nested = self.newer / "tools"
        inside = self.state(self.newer, self.carried / "src/brave", "carry", "--previous-repository", str(nested),
                            "--previous-receipt", str(self.repo / "build/integrated-brave-state.json"))
        self.assertIn("not the root of an independent checkout", inside.stdout)
        self.free.write_text(str(9 * GIB))
        message = self.refuses("Not enough free space")
        self.assertIn("10.0 GiB", message)
        self.assertIn("9.0 GiB is free", message)
        # Without clonefile the copy itself has to fit as well.
        staged = self.newer / "tools/brave_carry.py"
        text = staged.read_text()
        cloning = "        clonefile = ctypes.CDLL(None, use_errno=True).clonefile\n"
        self.assertEqual(text.count(cloning), 1)
        staged.write_text(text.replace(cloning, "        raise AttributeError\n"))
        git(self.newer, "commit", "-qam", "a filesystem without clones")
        used = int(subprocess.check_output(["du", "-sk", str(self.workspace)], text=True).split()[0])
        self.free.write_text(str(10 * GIB + used // 2))
        self.assertIn("free", self.refuses("Not enough free space"))
        self.free.write_text(str(500 * GIB))
        copied = self.passes(self.carry())
        self.assertIn("cannot clone", copied)
        name = "obj/brave/other.o"
        self.assertEqual((self.carried / "src/out/Component_arm64" / name).stat().st_mtime_ns,
                         (self.output / name).stat().st_mtime_ns)

    def helper_module(self):
        spec = importlib.util.spec_from_file_location("integrated_brave_state", HELPER)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        return module

    def test_carry_proves_the_copy_and_can_start_over(self):
        self.finished_checkout()
        self.newer_inputs()
        module = self.helper_module()
        args = SimpleNamespace(
            previous_repository=self.repo, previous_receipt=self.repo / "build/integrated-brave-state.json",
            repository=self.newer, receipt=self.newer / "build/integrated-brave-state.json",
            require_clean=False, dry_run=False)
        integration = git(self.newer, "rev-parse", "HEAD")
        brave = str(self.carried.resolve() / "src/brave")
        partial = self.root / ".carry-01.carry-partial"

        def carry(damage=None, interrupt=None):
            def copy(source, destination, by_clone):
                original(source, destination, by_clone)
                if damage == "disk full":
                    raise OSError(28, "No space left on device")
                if damage:
                    (destination / damage).write_text("damaged\n")

            original, rename = module.brave_carry.copy_workspace, Path.rename

            def stop(path, target):
                if interrupt and path.name == partial.name:
                    raise KeyboardInterrupt
                return rename(path, target)

            with mock.patch.object(module.brave_carry, "copy_workspace", copy), \
                    mock.patch.object(module.brave_carry, "free_kib", return_value=500 * GIB), \
                    mock.patch.object(Path, "rename", stop), contextlib.redirect_stdout(io.StringIO()):
                return module.carry_checkout(args, integration, brave)

        # A form of the old name that the renaming does not know is found before anything is built.
        relative = self.output / "gen/relative.d"
        relative.write_text("a.h: ../../../../../upstream/src/a.h\n")
        with self.assertRaisesRegex(ValueError, "still names the finished workspace: .*relative.d"):
            carry()
        relative.unlink()
        shutil.rmtree(partial)
        for damage, expected in (("disk full", "No space left on device"),
                                 ("src/v8/tracked.txt", "The copy differs from its receipt in v8"),
                                 ("src/brave/ignored/overlay.cc", "The copy differs from its receipt in brave-core"),
                                 ("src/out/Component_arm64/args.gn", "browser in the copy is not the one")):
            with self.subTest(damage), self.assertRaisesRegex(ValueError, "remove it before another try.*" + expected):
                carry(damage)
            self.assertTrue(partial.is_dir())
            self.assertFalse(self.carried.exists() or (self.newer / "build").exists())
            with self.assertRaisesRegex(ValueError, "interrupted copy"):
                carry()
            shutil.rmtree(partial)
        # Interrupted just before the copy gets its name: the receipts exist, the checkout does not.
        with self.assertRaises(KeyboardInterrupt):
            carry(interrupt=True)
        self.assertFalse(self.carried.exists())
        shutil.rmtree(partial)
        self.assertIs(carry(), True)
        self.assertIs(carry(), False)
        self.assertEqual(module.PRIVATE_INDEXES, {})
        carried_brave = self.carried / "src/brave"

        # The copy is admitted only as it was made, and only with its record.
        with self.changed(self.carried / "src/v8/tracked.txt", "edited\n"):
            self.assertIn("changed after it was made", self.state(self.newer, carried_brave, "check").stderr)
        with self.changed(self.newer / "build/integrated-brave-carry.json"):
            self.assertIn("missing or changed", self.state(self.newer, carried_brave, "check").stderr)
        self.assertIn("carried copy holds the finished checkout",
                      self.passes(self.state(self.newer, carried_brave, "check")))
        self.build_in(self.newer, carried_brave)
        # A fresh checkout of the same name must not inherit the record of the carried one.
        moved = self.root / "moved"
        self.carried.rename(moved)
        self.assertIn("omit --init", self.state(self.newer, carried_brave, "check", "--require-clean").stderr)
        moved.rename(self.carried)
        # A finished one without its record would pass for a fresh one.
        with self.changed(self.newer / "build/integrated-brave-carry.json"):
            self.assertNotEqual(self.state(self.newer, carried_brave, "check").returncode, 0)
        # A step that read the previous workspace ends the build without a completion receipt.
        depfile = self.carried / "src/out/Component_arm64/gen/v8/template.d"
        depfile.write_text(f"gen/v8/a.h: {self.workspace}/src/v8/template.h\n")
        self.assertIn("used the previous workspace", self.state(self.newer, carried_brave, "complete").stderr)

    def test_wrapper_carries_builds_and_resumes(self):
        self.finished_checkout()
        toolchain = self.newer / "scripts/brave-toolchain.sh"
        marks = self.root / "steps"
        toolchain.write_text(
            f"#!/bin/sh\nset -eu\nprintf '%s\\n' \"$*\" >> '{marks}'\n"
            f"cp \"$REB_BRAVE_DIRECTORY/.gitignore\" \"$REB_BRAVE_DIRECTORY/../branding.txt\"\n"
            f"if [ -e '{self.root}/fail' ]; then exit 7; fi\n"
            "cd \"$REB_BRAVE_DIRECTORY/../out/Component_arm64\"\n"
            "printf 'newer browser\\n' > 'Brave Browser.app/Contents/MacOS/Brave Browser'\n")
        demo = self.newer / "build/reb-event-demo"
        toolchain.chmod(0o755)
        self.newer_inputs()
        mocks = self.root / "bin"
        mocks.mkdir()
        for name, content in {
            "uname": 'if [ "$1" = -s ]; then echo Darwin; else echo arm64; fi', "xcodebuild": "exit 0",
            "df": "printf 'Filesystem 1024-blocks Used Available Capacity Mounted\\nfixture 9 0 '\"$(cat '"
                  f"{self.free}')\"' 0%% /\\n'",
            "make": f"mkdir -p '{demo.parent}'; printf '#!/bin/sh\\n' > '{demo}'; chmod 755 '{demo}'",
            "cargo": "exit 0", "c++": "exit 0", "codesign": "exit 0",
        }.items():
            (mocks / name).write_text("#!/bin/sh\n" + content + "\n")
            (mocks / name).chmod(0o755)
        environment = {key: value for key, value in os.environ.items() if not key.startswith("REB_")}
        environment.update(PATH=str(mocks) + os.pathsep + os.environ["PATH"], REB_BRAVE_WORKTREE=str(self.carried))

        def build(*arguments, **overrides):
            return subprocess.run(["bash", str(self.newer / "scripts/build-integrated-brave.sh"), *arguments],
                                  env={**environment, **overrides}, capture_output=True, text=True, check=False)

        self.assertEqual(build("--carry").returncode, 2)
        self.assertEqual(build("--carry", str(self.root / "absent")).returncode, 2)
        self.assertEqual(build("--carry", str(self.repo), REB_BRAVE_DIRECTORY=str(self.brave)).returncode, 2)
        self.assertEqual(build("--carry", str(self.repo), REB_BRAVE_WORKTREE="").returncode, 2)
        self.assertFalse(self.carried.exists())
        (self.root / "fail").touch()
        failed = build("--carry", str(self.repo))
        self.assertEqual(failed.returncode, 7, failed.stdout + failed.stderr)
        self.assertIn("status: carried", failed.stdout)
        self.assertIn("Carried build: ", failed.stderr)
        self.assertFalse((demo.parent / "integrated-brave-complete.json").exists())
        (self.root / "fail").unlink()
        self.free.write_text(str(3 * GIB))
        self.assertIn("Insufficient disk reserve", build("--carry", str(self.repo)).stderr)
        self.free.write_text(str(500 * GIB))
        self.passes(build("--carry", str(self.repo)))
        self.assertEqual(marks.read_text().splitlines()[-1], "build")
        complete = json.loads((demo.parent / "integrated-brave-complete.json").read_text())
        self.assertEqual(complete["source"]["integration"], git(self.newer, "rev-parse", "HEAD"))
        self.assertEqual(complete["source"]["carried_from"][0]["integration"], git(self.repo, "rev-parse", "HEAD"))
        self.passes(build())
