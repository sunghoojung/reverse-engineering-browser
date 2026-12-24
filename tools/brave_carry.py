#!/usr/bin/env python3
"""The parts of carrying a finished Brave workspace forward to a newer commit.

`check-integrated-brave-state.py carry` owns the order of the steps and the
receipts. This module says which source changes a copied checkout can follow,
makes the copy, gives it its new folder name in the records Siso reads,
measures the disk the build needs and stops a build before that disk is full.

`brave_carry.py run -- COMMAND` runs one build step. In a carried checkout it
watches the disk and then checks that no step read the previous workspace; in
any other checkout it is the command itself.
"""

import argparse
import ctypes
import errno
import json
import os
from pathlib import Path
import re
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time

from brave_patch_contract import patch_paths


OVERLAY = "browser/integration/brave/overlay/"
PATCHES = "browser/integration/brave/patches/"
COMPONENT = "out/Component_arm64"
STATIC = "out/Static_arm64"
# Where each patch stack's paths lie below src/.
STACK_ROOTS = {"": "brave/", "chromium": "", "v8": "v8/"}
FRESH = "Build this commit from a fresh checkout: ./scripts/build-integrated-brave.sh --init"
GIB = 1024 * 1024  # In KiB, like every size here.
# Free space a carried build never uses: links in progress still end in it.
FLOOR_KIB = 5 * GIB
# For what no record names before the build: file records of the copy, generated
# sources and what is compiled from them, logs and swap.
UNSEEN_KIB = 5 * GIB
ZSTD_MAGIC = b"\x28\xb5\x2f\xfd"
LINKED = (".a", ".dylib", ".pak")
# Nothing is generated from these: once removed, only an unused object is left.
COMPILED = (".cc", ".mm", ".h")
# GN and Siso read these from an output folder: manifests, arguments, and the
# depfiles that most generated-source steps keep on disk.
NAMED_IN = (".ninja", ".gn", ".gni", ".d")
LINK_STEP = re.compile(r"linker_driver\.py|(?:^|/)(?:ld|lld|ld64\.lld|ld-classic)(?:\s|$)")


# Which differences a carried checkout can follow.

def changed_sources(repository, before, after):
    """Every path below src/ that differs between two integration commits.

    The sync that follows writes overlay files and applies patches after the
    ones already applied. The carry deletes a removed overlay file from the copy
    (`removed_overlays`). Nothing else can be taken back, so any other
    difference is refused with what to do about it.
    """
    def git(*arguments):
        return subprocess.check_output(["git", "-C", str(repository), *arguments], stderr=subprocess.DEVNULL)

    if before == after:
        raise ValueError("The finished checkout is already at this commit. Run "
                         "./scripts/build-integrated-brave.sh in its own source checkout")
    if subprocess.run(["git", "-C", str(repository), "merge-base", "--is-ancestor", before, after],
                      stderr=subprocess.DEVNULL, check=False).returncode:
        raise ValueError(f"The finished checkout's commit {before[:12]} is not an ancestor of {after[:12]}. "
                         "Carry only to a commit that contains it, or fetch its history first. " + FRESH)
    sources, added = set(), {folder: [] for folder in STACK_ROOTS}
    fields = iter(git("diff", "--raw", "-z", "--no-renames", before, after, "--").split(b"\0"))
    for record in fields:
        if not record:
            continue
        _, mode, _, _, status = record.decode().split(" ")
        path, is_file = os.fsdecode(next(fields)), mode in ("100644", "100755")
        if path == "scripts/bootstrap-brave.sh":
            raise ValueError(f"{path} changed, so a fresh initialization can give another checkout. " + FRESH)
        if not path.startswith("browser/"):
            continue  # The Brave build reads nothing else (browser_inputs in prepare-release-brave.sh).
        if path.startswith("browser/config/"):
            raise ValueError(f"The pin {path} changed. " + FRESH)
        if path.startswith(OVERLAY):
            if status == "D" and not path.endswith(COMPILED):
                raise ValueError(f"The overlay file {path[len(OVERLAY):]} was removed or renamed, and what was "
                                 "generated from it would stay in the copy. " + FRESH)
            if status != "D" and not is_file:
                raise ValueError(f"The overlay entry {path[len(OVERLAY):]} is not a regular file. " + FRESH)
            sources.add("brave/" + path[len(OVERLAY):])
            continue
        if path.endswith(".md"):
            continue
        folder, _, name = path[len(PATCHES):].rpartition("/")
        if path.startswith(PATCHES + "init/"):
            raise ValueError(f"The pre-initialization patch {name} changed. " + FRESH)
        if not path.startswith(PATCHES) or folder not in STACK_ROOTS or not name.endswith(".patch"):
            raise ValueError(f"{path} changed, and nothing says what it does to a finished checkout. " + FRESH)
        if status == "D":
            raise ValueError(f"The applied patch {path[len(PATCHES):]} was removed or renamed. " + FRESH)
        if status != "A" or not is_file:
            raise ValueError(f"The applied patch {path[len(PATCHES):]} changed. Put the change in a new patch at "
                             "the end of its stack. " + FRESH)
        added[folder].append(name)
    for folder, names in added.items():
        listed = git("ls-tree", "--name-only", "-z", before, "--", PATCHES + (folder + "/" if folder else ""))
        applied = [Path(os.fsdecode(item)).name for item in listed.split(b"\0") if item.endswith(b".patch")]
        for name in sorted(names):
            if applied and name < max(applied):
                raise ValueError(f"The new patch {name} sorts before {max(applied)}, which is already applied. "
                                 "Number it after the last patch of its stack. " + FRESH)
            patch = Path(repository) / PATCHES / folder / name
            summary = subprocess.check_output(["git", "apply", "--summary", "--", str(patch)]).decode()
            if re.search(r"^ (?:delete mode|rename) ", summary, re.MULTILINE):
                raise ValueError(f"The new patch {name} deletes or renames a file, and what was made from the old "
                                 "one would stay in the copy. " + FRESH)
            sources.update(STACK_ROOTS[folder] + str(path) for path in patch_paths([patch]))
    return sorted(sources)


def removed_overlays(repository, before, after, brave):
    """The overlay files, below Brave, that only the older commit has.

    A fresh checkout has none of them, so the copy must not either: a source
    that still names one has to fail, not compile against it. One that stood in
    for a file of Brave's own cannot be followed, since that file is gone.
    """
    names = subprocess.check_output(["git", "-C", str(repository), "diff", "--name-only", "-z", "--no-renames",
                                     "--diff-filter=D", before, after, "--", OVERLAY]).split(b"\0")
    removed = [os.fsdecode(name)[len(OVERLAY):] for name in names if name]
    for path in removed:
        if subprocess.run(["git", "-C", str(brave), "cat-file", "-e", f"HEAD:{path}"], stderr=subprocess.DEVNULL,
                          check=False).returncode == 0:
            raise ValueError(f"The removed overlay file {path} replaced one of Brave's own, which the copy does not "
                             "have. " + FRESH)
    return removed


# The copy.

def check_names(old, new):
    if not new.parent.is_dir():
        raise ValueError(f"{new.parent} does not exist. Name a new folder in an existing one in REB_BRAVE_WORKTREE")
    if os.path.lexists(new):
        raise ValueError(f"{new} already exists. Name a new folder in REB_BRAVE_WORKTREE")
    if old in new.parents or new in old.parents:
        raise ValueError(f"The copy cannot lie inside the finished workspace or around it: {new}")
    lengths = len(os.fsencode(old)), len(os.fsencode(new))
    if lengths[0] != lengths[1]:
        raise ValueError(f"{new} is {lengths[1]} bytes long and the finished workspace's path {old} is {lengths[0]}. "
                         "Siso's records hold the path, so choose a folder whose full path is equally long")


def check_idle(root):
    """Refuse a workspace that Siso builds in. Its lock file keeps the last process number."""
    for lock in root.glob("src/out/*/.siso_lock"):
        match = re.search(r"pid=(\d+)", lock.read_text(errors="replace"))
        command = subprocess.run(["ps", "-o", "command=", "-p", match.group(1)], stdout=subprocess.PIPE, text=True,
                                 check=False).stdout if match else ""
        if "siso" in command:
            raise ValueError(f"A build is running in {lock.parent}. Let it finish first")


def clone(source, destination):
    """Copy a file or a whole folder by sharing its blocks. False where the filesystem cannot."""
    try:
        clonefile = ctypes.CDLL(None, use_errno=True).clonefile
    except AttributeError:
        return False
    clonefile.argtypes = (ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint32)
    no_follow = 1
    if clonefile(os.fsencode(source), os.fsencode(destination), no_follow) == 0:
        return True
    error = ctypes.get_errno()
    if error in (errno.ENOTSUP, errno.EXDEV):
        return False
    raise OSError(error, os.strerror(error), str(destination))


def can_clone(sample, parent):
    with tempfile.TemporaryDirectory(dir=parent, prefix=".reb-carry-probe-") as directory:
        return clone(sample, Path(directory) / "probe")


def copy_workspace(source, destination, by_clone):
    if not by_clone:
        shutil.copytree(source, destination, symlinks=True)  # copy2 keeps timestamps to the nanosecond.
    elif not clone(source, destination):
        raise ValueError(f"This filesystem stopped cloning before {destination} was complete")


# The new folder name in the records of the copy.

def zstd(arguments, data):
    program = shutil.which("zstd")
    if program is None:
        raise ValueError("Siso's file state is compressed. Install zstd (brew install zstd) and run this again")
    return subprocess.run([program, "-q", "-c", *arguments], input=data, stdout=subprocess.PIPE, check=True).stdout


def check_siso_state(root):
    """Without Siso's file state nothing in the copy would be reused."""
    if not (root / "src" / COMPONENT / ".siso_fs_state").is_file():
        raise ValueError(f"{root}/src/{COMPONENT} has no Siso file state, so every object would be compiled again. "
                         + FRESH)
    for state in root.glob("src/out/*/.siso_fs_state"):
        with state.open("rb") as stream:
            if stream.read(4) == ZSTD_MAGIC:
                zstd(("-d",), zstd((), b"probe"))


def walk(directory):
    """Every entry below a folder that is not a folder, without entering Git directories."""
    pending = [str(directory)]
    while pending:
        with os.scandir(pending.pop()) as entries:
            for entry in entries:
                if entry.is_symlink() or not entry.is_dir():
                    yield entry
                elif entry.name != ".git":
                    pending.append(entry.path)


def folder_name(root):
    """The folder in a text: the path itself, not a longer name that begins with it."""
    return re.compile(re.escape(os.fsencode(root)) + rb"(?![A-Za-z0-9._-])")


def rename_root(tree, old, new):
    """Make the copy that lies at `tree` and will be named `new` name itself, not `old`.

    Siso trusts an output when its records name the file with the timestamp it
    has. The records are length-prefixed, which is why both paths are equally
    long. A file rewritten here has new bytes and so gets a new timestamp.
    """
    outputs, name = str(tree / "src/out") + "/", folder_name(old)
    old_bytes, new_bytes = os.fsencode(old), os.fsencode(new)
    changed = {"records": 0, "files": 0, "links": 0}
    for entry in walk(tree):
        if entry.is_symlink():
            target = os.fsencode(os.readlink(entry.path))
            if target == old_bytes or target.startswith(old_bytes + b"/"):
                os.unlink(entry.path)
                os.symlink(new_bytes + target[len(old_bytes):], os.fsencode(entry.path))
                changed["links"] += 1
            continue
        in_output = entry.path.startswith(outputs)
        if in_output and entry.name.startswith(".siso_fs_state."):
            os.unlink(entry.path)  # The state before the last one, or an unfinished one.
        elif in_output and entry.name in (".siso_fs_state", ".siso_deps"):
            data = Path(entry.path).read_bytes()
            packed = data.startswith(ZSTD_MAGIC)
            data = zstd(("-d",), data) if packed else data
            count = data.count(old_bytes + b"/")
            if count:
                data = data.replace(old_bytes + b"/", new_bytes + b"/")
                Path(entry.path).write_bytes(zstd((), data) if packed else data)
                changed["records"] += count
        elif (in_output and entry.name.endswith(NAMED_IN)
              or os.path.basename(os.path.dirname(entry.path)) == ".bin"
              or entry.name.startswith(".pnpm-workspace-state")):
            data = Path(entry.path).read_bytes()
            renamed = name.sub(lambda _: new_bytes, data)
            if renamed != data:
                Path(entry.path).write_bytes(renamed)
                changed["files"] += 1
    return changed


def names_of(root, previous):
    """The build records and links below `root` that name a file of another workspace, `previous`."""
    relative = os.fsencode("/" + os.path.relpath(previous, root) + "/")
    absolute, name, found = os.fsencode(previous) + b"/", folder_name(previous), []
    for entry in walk(Path(root) / "src/out"):
        if entry.is_symlink():
            data = os.fsencode(os.readlink(entry.path))
        elif entry.name in (".siso_fs_state", ".siso_deps") or entry.name.endswith(NAMED_IN):
            data = Path(entry.path).read_bytes()
            if data.startswith(ZSTD_MAGIC):
                data = zstd(("-d",), data)
        else:
            continue
        if entry.name.startswith(".siso"):
            at = data.find(absolute)  # A binary record can go on with any byte after a name.
        else:
            match = name.search(data)
            at = match.start() if match else -1
        at = data.find(relative) if at < 0 else at
        if at >= 0:
            text = re.match(rb"[\x20-\x7e]*", data[at:at + 300]).group().decode()
            found.append(f"{os.path.relpath(entry.path, root)} names {text.split(' ')[0]}")
    return "; ".join(sorted(found)[:5])


def check_own_names(root, previous):
    """Refuse a build whose records name a file of the previous workspace.

    Siso records every file a step read. One path of the previous workspace
    there means that a step used, or will watch, a source of the older commit.
    """
    found = names_of(root, previous)
    if found:
        raise ValueError("The build used the previous workspace, so this browser is not proven to come from its "
                         f"commit: {found}. {FRESH}")


# The disk.

def read_deps(path):
    """The paths and, for each output, the inputs in a Ninja deps log (version 4), which Siso keeps."""
    data = path.read_bytes()
    if data[:16] != b"# ninjadeps\n" + struct.pack("<i", 4):
        raise ValueError(f"Unknown deps log: {path}")
    position, paths, inputs = 16, [], {}
    while position + 4 <= len(data):
        size, = struct.unpack_from("<I", data, position)
        position, size, is_deps = position + 4, size & 0x7fffffff, size >> 31
        if position + size > len(data):
            break  # An interrupted build can leave a last record that is not whole.
        if is_deps:
            ids = struct.unpack_from(f"<{size // 4}i", data, position)
            inputs[ids[0]] = ids[3:]  # After the output come its two timestamp words.
        else:
            check, = struct.unpack_from("<I", data, position + size - 4)
            if check != ~len(paths) & 0xffffffff:
                raise ValueError(f"Damaged deps log: {path}")
            paths.append(data[position:position + size - 4].rstrip(b"\0"))
        position += size
    return paths, inputs


def rewritten(output, sources, since_ns=None):
    """What a build with these changed sources writes again in one output folder.

    Counts, at their present size, the objects whose recorded inputs include a
    changed file, every object below a changed GN file, and every linked or
    packed file. Outputs written after `since_ns` were already made again.
    """
    sizes, linked, largest, now = {}, set(), 0, time.time_ns()
    prefix = len(str(output)) + 1
    for entry in walk(output):
        status = entry.stat(follow_symlinks=False)
        if status.st_mtime_ns > now:
            raise ValueError(f"{entry.path} is dated in the future, so a changed source would look older than what "
                             "was made from it. Correct the clock. " + FRESH)
        if entry.is_symlink():
            continue
        name = os.fsencode(entry.path[prefix:])
        if entry.name.endswith(LINKED) or (status.st_mode & 0o111 and not entry.name.endswith(".o")):
            linked.add(name)
            largest = max(largest, status.st_size)
        if since_ns is None or status.st_mtime_ns <= since_ns:
            sizes[name] = status.st_blocks * 512
    try:
        paths, inputs = read_deps(output / ".siso_deps")
    except (OSError, ValueError):
        objects = set(sizes)  # Without the log any of them may be written again.
    else:
        changed = {b"../../" + os.fsencode(source) for source in sources}
        changed = {number for number, path in enumerate(paths) if path in changed}
        objects = {paths[number] for number, used in inputs.items() if not changed.isdisjoint(used)}
        folders = tuple(os.fsencode(os.path.join("obj", os.path.dirname(source), ""))
                        for source in sources if source.endswith((".gn", ".gni")))
        if folders:
            objects.update(name for name in sizes if name.startswith(folders))
    objects &= set(sizes)
    total = sum(sizes[name] for name in objects | (linked & set(sizes)))
    return {"kib": -(-total // 1024), "objects": len(objects - linked), "largest_kib": -(-largest // 1024)}


def floor_kib(measured):
    return max(FLOOR_KIB, 10 * measured["largest_kib"])


def required_kib(measured):
    return measured["kib"] + floor_kib(measured) + UNSEEN_KIB


def free_kib(path):
    status = os.statvfs(path)
    return status.f_bavail * status.f_frsize // 1024


def gib(kib):
    return f"{kib / GIB:.1f} GiB"


def describe(measured):
    return (f"{gib(measured['kib'])} of outputs are written again ({measured['objects']} objects that a changed file "
            f"reaches, and every linked file); with {gib(floor_kib(measured) + UNSEEN_KIB)} to spare this needs "
            f"{gib(required_kib(measured))} free")


# One build step of a carried checkout.

def read_carry(receipt, integration, brave):
    """The record of the carry that made this checkout, or None when there was none."""
    path = Path(receipt).with_name("integrated-brave-carry.json")
    if path.is_symlink():
        raise ValueError(f"Symlinked carry record {path}; preserve it and inspect")
    if not path.exists():
        return None
    value = json.loads(path.read_text())
    if (not isinstance(value, dict) or value.get("version") != 1 or not isinstance(value.get("carried_from"), list)
            or not value["carried_from"] or not isinstance(value.get("previous_workspace"), str)
            or not isinstance(value.get("copied_ns"), int)):
        raise ValueError(f"Malformed carry record {path}; preserve it and inspect")
    return value if (value.get("integration"), value.get("brave")) == (integration, brave) else None


def link_running(process_id):
    """Whether a descendant of this process links."""
    table = subprocess.run(["ps", "-axo", "pid=,ppid=,command="], stdout=subprocess.PIPE, check=True).stdout
    children, commands = {}, {}
    for line in table.decode(errors="replace").splitlines():
        number, parent, *command = line.split(None, 2)
        children.setdefault(int(parent), []).append(int(number))
        commands[int(number)] = "".join(command)
    pending = [process_id]
    while pending:
        number = pending.pop()
        if LINK_STEP.search(commands.get(number, "")):
            return True
        pending.extend(children.get(number, ()))
    return False


def group_ended(process, patience):
    """Whether every process of a step ended in time, not only its first one.

    Siso saves its state after the script that started it can be gone.
    """
    deadline = time.monotonic() + patience
    while time.monotonic() < deadline:
        process.poll()
        try:
            os.killpg(process.pid, 0)
        except ProcessLookupError:
            return True
        except PermissionError:
            pass  # macOS answers so while only ended processes are left.
        time.sleep(0.1)
    return False


def run_watched(command, directory, floor, interval=2.0, free=free_kib, linking=link_running, patience=(120, 30, 10)):
    """Run a build step; stop it between links when the disk gets low.

    The floor holds every link that is in progress, so the watch lets them end
    and interrupts at a moment without one. It interrupts during a link only
    when half of the floor is gone too.
    """
    process = subprocess.Popen(command, stdin=subprocess.DEVNULL, close_fds=False, start_new_session=True)

    def forward(number, _frame):
        try:
            os.killpg(process.pid, number)
        except ProcessLookupError:
            pass

    signals = (signal.SIGINT, signal.SIGTERM, signal.SIGHUP)
    previous = {number: signal.signal(number, forward) for number in signals}
    try:
        while True:
            try:
                return process.wait(timeout=interval)
            except subprocess.TimeoutExpired:
                pass
            left = free(directory)
            during_link = left < floor and linking(process.pid)
            if left >= floor or (during_link and left > floor // 2):
                continue
            for number, seconds in zip((signal.SIGINT, signal.SIGTERM, signal.SIGKILL), patience):
                forward(number, None)
                if group_ended(process, seconds):
                    break
            raise ValueError(f"Only {gib(left)} is free on the build disk, and this build keeps {gib(floor)}. It was "
                             f"stopped {'during a link' if during_link else 'between links'}. The objects made so far "
                             "are kept: free some space and run the same command again")
    finally:
        for number, handler in previous.items():
            signal.signal(number, handler)


def run_step(args, command):
    receipt = args.repository / "build/integrated-brave-state.json"
    brave = args.brave.resolve()
    integration = subprocess.check_output(["git", "-C", str(args.repository), "rev-parse", "HEAD"], text=True).strip()
    carry = read_carry(receipt, integration, str(brave))
    if carry is None:
        sys.stdout.flush()
        os.execvp(command[0], command)
    source, floor = brave.parent, FLOOR_KIB
    if (source / args.output).is_dir():
        # The distribution output can be older than the browser build that was carried.
        before = carry["carried_from"][-1 if args.output == STATIC else 0]["integration"]
        sources = changed_sources(args.repository, before, integration)
        measured = rewritten(source / args.output, sources, carry["copied_ns"])
        floor, left = floor_kib(measured), free_kib(source)
        if args.reserve:
            print(f"{args.output}: {describe(measured)}; {gib(left)} is free.", flush=True)
            if left < required_kib(measured):
                raise ValueError("There is not enough free space to start. Free some and run the same command again")
    status = run_watched(command, source, floor)
    if status:
        return status if status > 0 else 128 - status
    check_own_names(source.parent, carry["previous_workspace"])
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("mode", choices=("run",))
    parser.add_argument("--repository", type=Path, required=True)
    parser.add_argument("--brave", type=Path, required=True)
    parser.add_argument("--output", default=COMPONENT, choices=(COMPONENT, STATIC))
    parser.add_argument("--reserve", action="store_true", help="check the free space before the first step too")
    if "--" not in sys.argv:
        parser.error("name the command after --")
    split = sys.argv.index("--")
    args, command = parser.parse_args(sys.argv[1:split]), sys.argv[split + 1:]
    if not command:
        parser.error("name the command after --")
    sys.exit(run_step(args, command))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"Build stopped: {error}.", file=sys.stderr)
        sys.exit(1)
