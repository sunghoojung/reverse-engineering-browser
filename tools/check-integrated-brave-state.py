#!/usr/bin/env python3
"""Refuse destructive reuse of an unrelated or edited upstream checkout."""

import argparse
import contextlib
import hashlib
import json
import os
import stat
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

import brave_carry
from brave_patch_contract import (atomic_source, lock_source, monitored_paths, patch_paths, patch_projection,
                                  source_lock_path, stack_plan, verify_ownership, worktree_entries)
from brave_patch_advance import OWNERS, digest, exclusive_source_update, prepare_single_file, preserve_blob, stacks


# The wrapper names each mutating phase here before it starts, so a rerun can
# tell an interrupted phase from an unexplained edit and resume it.
PHASES = ("init", "sync", "prepare")
# A carried copy waits in this phase until its first sync begins.
CARRY = "carry"
OVERLAY = Path("browser/integration/brave/overlay")
INIT_PATCHES = Path("browser/integration/brave/patches/init")


# Checkouts that must not be written, each with a copy of its index for Git to refresh.
PRIVATE_INDEXES = {}


def git(directory, *arguments):
    index = PRIVATE_INDEXES.get(str(directory))
    return subprocess.check_output(
        ["git", "-C", str(directory), *arguments], stderr=subprocess.DEVNULL,
        env=dict(os.environ, GIT_INDEX_FILE=index) if index else None
    )


def pristine_unborn_brave(directory, pin):
    git_directory = directory / ".git"
    if not git_directory.is_dir() or git_directory.is_symlink():
        return False
    if any(path.name != ".git" for path in directory.iterdir()):
        return False
    hooks = git_directory / "hooks"
    if hooks.is_symlink() or (hooks.exists() and (
        not hooks.is_dir() or any(not path.name.endswith(".sample") for path in hooks.iterdir())
    )):
        raise ValueError("Unexpected Git hooks in unborn checkout; inspect them before initialization")
    # Check effective local/global/system configuration before commands that can
    # consult hooks or filesystem monitors. Includes can hide executable settings.
    configuration = subprocess.run(
        ["git", "-C", str(directory), "config", "--name-only", "--get-regexp",
         r"^(core\.(hookspath|fsmonitor)|include\.path|includeif\..*\.path)$"],
        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, check=False,
    )
    if configuration.returncode == 0:
        raise ValueError("Unexpected Git hook/monitor/include configuration; inspect it before initialization")
    if configuration.returncode != 1:
        raise ValueError("Cannot verify Git configuration before initialization")
    # Bootstrap fetches a pinned release tag before its checkout, so an
    # interrupted bootstrap can leave that one ref and nothing else.
    tag = pin if pin.startswith("refs/tags/") else f"refs/tags/{pin}"
    if git(directory, "ls-files", "-z") or git(directory, "for-each-ref", "--format=%(refname)").split() not in (
            [], [tag.encode()]):
        return False
    if not git(directory, "symbolic-ref", "-q", "HEAD").startswith(b"refs/heads/"):
        return False
    pending = ("MERGE_HEAD", "REBASE_HEAD", "CHERRY_PICK_HEAD", "rebase-apply", "rebase-merge")
    if any((git_directory / name).exists() for name in pending):
        return False
    remotes = git(directory, "remote").decode().splitlines()
    if not remotes:
        return False
    for name in remotes:
        urls = git(directory, "config", "--get-all", f"remote.{name}.url").decode().splitlines()
        if not urls or any(url != "https://github.com/brave/brave-core.git" for url in urls):
            return False
    return True


def snapshot(directory, pin, overlays=(), allow_unborn=False, excluded=()):
    if directory.is_symlink():
        raise ValueError(f"Symlinked upstream checkout: {directory}")
    if not directory.exists():
        return None
    if directory.resolve() != Path(
        os.fsdecode(git(directory, "rev-parse", "--show-toplevel")).strip()
    ).resolve():
        raise ValueError(f"Not an independent Git checkout: {directory}")
    try:
        actual = git(directory, "rev-parse", "--verify", "HEAD^{commit}").strip()
    except subprocess.CalledProcessError:
        if allow_unborn and pristine_unborn_brave(directory, pin):
            return None  # Bootstrap may safely finish its empty, official-remote checkout.
        raise ValueError(f"Uninitialized or partial upstream checkout is not safely reusable: {directory}") from None
    expected = git(directory, "rev-parse", f"{pin}^{{commit}}").strip()
    if actual != expected:
        raise ValueError(f"Pinned revision mismatch: {directory} (expected {pin})")
    pathspec = ("--", ".", *(f":(exclude,literal){path}" for path in excluded)) if excluded else ()
    status = git(directory, "status", "--porcelain=v1", "-z", "--untracked-files=all", *pathspec)
    digest = hashlib.sha256()
    digest.update(status)
    digest.update(git(directory, "diff", "--binary", "HEAD", *(pathspec or ("--",))))
    for name in git(directory, "ls-files", "--others", "--exclude-standard", "-z", *pathspec).split(b"\0"):
        if not name:
            continue
        path = directory / os.fsdecode(name)
        digest.update(name + b"\0")
        if path.is_symlink():
            digest.update(b"symlink\0" + os.fsencode(os.readlink(path)))
        elif path.is_file():
            digest.update(str(path.stat().st_mode).encode() + b"\0")
            with path.open("rb") as stream:
                while chunk := stream.read(1024 * 1024):
                    digest.update(chunk)
        else:
            raise ValueError(f"Unsupported untracked path: {path}")
    dirty = bool(status)
    # Brave ignores some overlay destinations, so Git status alone is insufficient.
    for relative in overlays:
        if relative in excluded:
            continue
        path = directory / relative
        for ancestor in (path, *path.parents):
            if ancestor == directory.parent:
                break
            if ancestor.is_symlink():
                raise ValueError(f"Symlink at an overlay destination: {ancestor}")
        digest.update(os.fsencode(relative) + b"\0")
        if path.exists():
            if not path.is_file():
                raise ValueError(f"Non-file overlay destination: {path}")
            digest.update(str(path.stat().st_mode).encode() + b"\0")
            digest.update(path.read_bytes())
            if not git(directory, "ls-files", "--", str(relative)).strip():
                dirty = True
        else:
            digest.update(b"missing\0")
    return {"head": actual.decode(), "dirty": dirty, "sha256": digest.hexdigest()}


def write_receipt(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent,
                                     prefix="integrated-brave-state-", delete=False) as stream:
        temporary = Path(stream.name)
        stream.write(json.dumps(value, indent=2) + "\n")
    try:
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)


def file_digest(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        while chunk := stream.read(1024 * 1024):
            digest.update(chunk)
    return digest.hexdigest()


def completed_output(brave):
    output = brave.parent / "out/Component_arm64"
    args = output / "args.gn"
    if output.is_symlink() or args.is_symlink() or not args.is_file():
        raise ValueError("Completed component output/args are missing or symlinked")
    names = ("Brave Browser", "Brave Browser Development", "Brave Browser Dev", "Brave Browser Beta")
    for name in names:
        executable = output / f"{name}.app/Contents/MacOS" / name
        if executable.is_file() and os.access(executable, os.X_OK):
            for ancestor in (executable, *executable.parents):
                if ancestor == output.parent:
                    break
                if ancestor.is_symlink():
                    raise ValueError("Completed browser output is symlinked")
            return {"directory": str(output.resolve()), "args_sha256": file_digest(args),
                    "executable": str(executable.relative_to(output)),
                    "executable_sha256": file_digest(executable)}
    raise ValueError("Completed component browser executable is missing")


def repeat_reserve_kib(output):
    result = subprocess.check_output(["du", "-sk", output], text=True).split()
    if not result or not result[0].isdigit() or int(result[0]) <= 0:
        raise ValueError("Cannot measure completed component output")
    # Reserve at least one whole output's allocation for rebuild/link replacement.
    return max(50 * 1024 * 1024, int(result[0]))


def source_states(repository, brave, require_clean=False, excluded=(), initializing=False):
    roots = (brave, brave.parent, brave.parent / "v8")
    pins = ("brave-core", "chromium", "v8")
    monitored = monitored_paths(repository)
    states = {}
    for name, directory in zip(pins, roots):
        pin = (repository / "browser/config" / f"{name}.rev").read_text().strip()
        if directory.is_symlink():
            raise ValueError(f"Symlinked upstream checkout: {directory}")
        try:
            if name == "chromium" and not (directory / ".git").exists():
                if directory.exists() and any(path.name != "brave" for path in directory.iterdir()):
                    raise ValueError(f"Nonempty Chromium path is not a checkout: {directory}")
                states[name] = None
            else:
                states[name] = snapshot(directory, pin, sorted(monitored[name]),
                                        allow_unborn=name == "brave-core" and require_clean,
                                        excluded=tuple(path for owner, path in excluded if owner == name))
        except (ValueError, subprocess.CalledProcessError):
            # An interrupted initialization owns Chromium and V8 while Brave's
            # init downloads them; it was admitted only from absent or clean trees.
            if not initializing or name == "brave-core":
                raise
            states[name] = None
    return states


def owner_roots(brave):
    return {"brave-core": brave, "chromium": brave.parent, "v8": brave.parent / "v8"}


def pending_path(receipt):
    return receipt.with_name("integrated-brave-pending.json")


def read_pending(receipt):
    path = pending_path(receipt)
    if path.is_symlink():
        raise ValueError(f"Symlinked build intent {path}; preserve it and inspect")
    if not path.exists():
        return None
    value = json.loads(path.read_text())
    if (not isinstance(value, dict) or value.get("version") != 1 or value.get("phase") not in (*PHASES, CARRY)
            or not isinstance(value.get("integration"), str) or not isinstance(value.get("brave"), str)):
        raise ValueError(f"Malformed build intent {path}; preserve it and inspect")
    return value


def file_entry(path):
    if path.is_symlink() or (path.exists() and not path.is_file()):
        raise ValueError(f"Non-file overlay destination: {path}")
    if not path.exists():
        return None
    return f"{stat.S_IMODE(path.stat().st_mode):o} {file_digest(path)}"


def sync_owned(repository):
    """Every path the sync writes: overlays, patch destinations and the Siso copy."""
    owned = monitored_paths(repository)
    return tuple((owner, path) for owner in sorted(owned) for path in sorted(owned[owner]))


def sync_intent(repository, brave):
    roots = owner_roots(brave)
    patched = {}
    for owner, patches in stacks(repository).items():
        if patches:
            verify_ownership(roots[owner], patches)
            patched[owner] = stack_plan(roots[owner], patches)[1]
    overlay = repository / OVERLAY
    overlays = {
        str(path.relative_to(overlay)): {"before": file_entry(brave / path.relative_to(overlay)),
                                         "after": file_entry(path)}
        for path in sorted(overlay.rglob("*")) if path.is_file()
    }
    return {"unaffected": source_states(repository, brave, excluded=sync_owned(repository)),
            "patched": patched, "overlays": overlays}


def resume_sync(repository, brave, pending):
    if source_states(repository, brave, excluded=sync_owned(repository)) != pending["unaffected"]:
        raise ValueError("Paths outside REB overlays and patch destinations changed after the "
                         "interrupted sync began")
    for relative, entry in pending["overlays"].items():
        if file_entry(brave / relative) not in (entry["before"], entry["after"]):
            raise ValueError(f"Overlay destination {relative} holds neither its pre-sync nor its "
                             "overlay content")
    return "integration sync; the stack resumes from its applied prefix"


def verify_sync(repository, brave, pending):
    if source_states(repository, brave, excluded=sync_owned(repository)) != pending["unaffected"]:
        raise ValueError("Paths outside REB overlays and patch destinations changed during sync")
    roots = owner_roots(brave)
    for owner, expected in pending["patched"].items():
        actual = worktree_entries(roots[owner], [Path(path) for path in expected])
        differing = [path for path in expected if actual[path] != expected[path]]
        if differing:
            raise ValueError(f"Synchronized {owner} files differ from the planned stack result: "
                             + ", ".join(differing[:5]))
    for relative, entry in pending["overlays"].items():
        if file_entry(brave / relative) != entry["after"]:
            raise ValueError(f"Overlay destination differs from its source after sync: {relative}")


def changed_entries(directory):
    """Content of every modified, deleted or untracked path in one checkout."""
    status = git(directory, "status", "--porcelain=v1", "-z", "--untracked-files=all", "--no-renames")
    paths = sorted({Path(os.fsdecode(record[3:])) for record in status.split(b"\0") if record})
    return worktree_entries(directory, paths)


def resume_prepare(repository, brave, pending, states):
    for name in ("brave-core", "v8"):
        if states[name] != pending["before"][name]:
            raise ValueError(f"{name} changed after the interrupted Brave preparation began")
    chromium = brave.parent
    now, recorded = changed_entries(chromium), pending["chromium"]
    changed = sorted(path for path in set(now) | set(recorded) if now.get(path) != recorded.get(path))
    owned = {str(path) for path in monitored_paths(repository)["chromium"]}
    # Preparation copies Brave-core branding and policy files into Chromium.
    # Admit a changed Chromium path only when it holds exactly such a copy.
    sources = {line.split()[1] for line in git(brave, "ls-files", "-s").decode().splitlines()}
    sources.update(entry.split()[1] for entry in changed_entries(brave).values() if entry)
    for path in changed:
        if path in owned or now.get(path) is None or now[path].split()[1] not in sources:
            raise ValueError(f"Chromium path {path} changed after preparation began and is not a "
                             "copy of a Brave-core file")
    return f"Brave preparation; {len(changed)} Chromium path(s) hold Brave-core copies so far"


def resume_init(repository, brave):
    if not brave.exists():
        return "Brave initialization"
    pin = (repository / "browser/config/brave-core.rev").read_text().strip()
    owned = (*patch_paths(sorted((repository / INIT_PATCHES).glob("*.patch"))), Path(".env"))
    state = snapshot(brave, pin, sorted(monitored_paths(repository)["brave-core"]),
                     allow_unborn=True, excluded=owned)
    if state is not None and state["dirty"]:
        raise ValueError("Brave-core has changes beyond its pre-initialization patches")
    return "Brave initialization; Chromium and V8 continue downloading"


def refuse_carried(previous):
    """A handoff copies no carry record, so its receipts would hide that the checkout was carried."""
    if isinstance(previous, dict) and "carried_from" in previous:
        raise ValueError("The previous checkout was carried forward. Carry the last finished checkout to this "
                         "commit instead: ./scripts/build-integrated-brave.sh --carry")


@contextlib.contextmanager
def private_indexes(directories):
    """Let Git read these checkouts without refreshing the index inside them.

    The copies keep the timestamp of the index, by which Git knows which files
    changed too close to it to trust their recorded size and time.
    """
    with tempfile.TemporaryDirectory(prefix="reb-private-indexes-") as folder:
        for number, directory in enumerate(directories):
            index = Path(directory) / os.fsdecode(git(directory, "rev-parse", "--git-path", "index")).strip()
            shutil.copy2(index, Path(folder) / str(number))
            PRIVATE_INDEXES[str(directory)] = str(Path(folder) / str(number))
        try:
            yield
        finally:
            PRIVATE_INDEXES.clear()


def prove_sources(repository, brave, source, label):
    states = source_states(repository, brave)
    differing = [name for name, state in states.items() if state is None or state != source["upstream"].get(name)]
    if differing:
        raise ValueError(f"{label} differs from its receipt in {', '.join(differing)}. Preserve it and inspect the "
                         "edits; only the recorded state can be carried. " + brave_carry.FRESH)


def prove_output(brave, complete, label):
    output, recorded = completed_output(brave), complete["output"]
    if any(output[name] != recorded.get(name) for name in ("args_sha256", "executable", "executable_sha256")):
        raise ValueError(f"The browser in {label} is not the one its completion receipt records. Finish that build "
                         "again with ./scripts/build-integrated-brave.sh in its own source checkout")


def finished_build(args):
    """The receipts of the build that is carried, or ValueError when it is not a finished one."""
    repository, receipt = args.previous_repository, args.previous_receipt
    completion = receipt.with_name("integrated-brave-complete.json")
    finish = "; finish that build with ./scripts/build-integrated-brave.sh in its own source checkout first"
    for path in (receipt, completion):
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"The receipt {path} is missing or symlinked. Only a finished build can be carried{finish}")
    if os.path.lexists(pending_path(receipt)):
        raise ValueError(f"{pending_path(receipt)} says that a step was interrupted{finish}")
    source, complete = json.loads(receipt.read_text()), json.loads(completion.read_text())
    commit = git(repository, "rev-parse", "HEAD").decode().strip()
    if (not isinstance(source, dict) or not {"integration", "brave", "upstream"} <= set(source)
            or not set(source) <= {"integration", "brave", "upstream", "carried_from"}
            or not isinstance(source["upstream"], dict) or not isinstance(complete, dict)
            or not isinstance(complete.get("output"), dict)):
        raise ValueError(f"The receipts beside {receipt} are malformed; preserve them and inspect")
    if source["integration"] != commit:
        raise ValueError(f"The previous source checkout is at {commit[:12]} and its receipt records "
                         f"{str(source['integration'])[:12]}. Check that commit out there")
    if complete.get("source") != source:
        raise ValueError(f"The completion receipt describes another source state than {receipt}{finish}")
    return source, complete, completion


def carry_checkout(args, integration, brave):
    """Copy the finished workspace and leave the copy ready for this commit's first sync.

    Returns whether it copied: False when this carry was already made, None for
    a dry run. The finished workspace is only read. The copy gets its name last,
    so a folder with that name is always a whole, proven one.
    """
    if args.previous_repository is None or args.previous_receipt is None or args.require_clean:
        raise ValueError("carry requires --previous-repository and --previous-receipt, without --require-clean")
    if args.previous_repository.resolve() == args.repository.resolve():
        raise ValueError("The finished and the new source checkout are the same folder. Use a second worktree or clone")
    for repository, label in ((args.previous_repository, "previous"), (args.repository, "new")):
        if Path(os.fsdecode(git(repository, "rev-parse", "--show-toplevel")).strip()).resolve() != repository.resolve():
            raise ValueError(f"The {label} source checkout is not the root of an independent checkout: {repository}")
        with private_indexes([repository]):
            edited = git(repository, "status", "--porcelain", "--untracked-files=all")
        if edited:
            raise ValueError(f"The {label} source checkout has uncommitted changes: {repository}. Commit or remove "
                             "them; a carried build starts from two commits")
    source, complete, completion = finished_build(args)
    old_brave, new_brave = Path(source["brave"]), Path(brave)
    old, new = old_brave.parent.parent, new_brave.parent.parent
    if (old_brave, new_brave) != (old / "src/brave", new / "src/brave"):
        raise ValueError("Both workspaces must hold Brave in src/brave. Name the new one with REB_BRAVE_WORKTREE")
    carried_from = [{"integration": source["integration"], "state_sha256": file_digest(args.previous_receipt),
                     "complete_sha256": file_digest(completion)}, *source.get("carried_from", [])]
    record_path = args.receipt.with_name("integrated-brave-carry.json")
    record, pending = brave_carry.read_carry(args.receipt, integration, brave), read_pending(args.receipt)
    ours = record is not None and record["carried_from"] == carried_from
    if ours and new_brave.is_dir():
        return False
    for path in (args.receipt, args.receipt.with_name("integrated-brave-complete.json"), record_path,
                 pending_path(args.receipt)):
        unfinished = ours and (path == record_path or (pending or {}).get("phase") == CARRY
                               and path == pending_path(args.receipt))
        if os.path.lexists(path) and not unfinished:
            raise ValueError(f"{path} belongs to another Brave checkout. Preserve it elsewhere, or carry from a new "
                             "source checkout")
    partial = new.with_name(f".{new.name}.carry-partial")
    leftover = f"The unfinished copy is in {partial}; remove it before another try. "
    if os.path.lexists(partial):
        raise ValueError(f"An interrupted copy is in {partial}. Remove that folder and run this again")
    changed = brave_carry.changed_sources(args.repository, source["integration"], integration)
    removed = brave_carry.removed_overlays(args.repository, source["integration"], integration, old_brave)
    brave_carry.check_names(old, new)
    brave_carry.check_siso_state(old)
    brave_carry.check_idle(old)
    with contextlib.ExitStack() as held:
        lock = source_lock_path(old_brave)
        try:
            descriptor = os.open(lock, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
        except FileNotFoundError:
            raise ValueError(f"{lock} is missing, so the guarded build did not make this workspace. "
                             + brave_carry.FRESH) from None
        held.callback(os.close, descriptor)
        lock_source(old_brave, descriptor)
        with private_indexes(owner_roots(old_brave).values()):
            prove_sources(args.previous_repository, old_brave, source, "The finished workspace")
        prove_output(old_brave, complete, "the finished workspace")
        by_clone = brave_carry.can_clone(old_brave.parent / brave_carry.COMPONENT / "args.gn", new.parent)
        measured = brave_carry.rewritten(old_brave.parent / brave_carry.COMPONENT, changed)
        needed, free = brave_carry.required_kib(measured), brave_carry.free_kib(new.parent)
        print(f"Carrying {source['integration'][:12]} to {integration[:12]}: {len(changed)} changed source files"
              + (f", {len(removed)} of them removed." if removed else "."))
        print(f"Browser build: {brave_carry.describe(measured)}; {brave_carry.gib(free)} is free.")
        static = old_brave.parent / brave_carry.STATIC
        if static.is_dir():
            # It can be older than the browser build: a carried checkout need not have built it again.
            oldest = brave_carry.changed_sources(args.repository, carried_from[-1]["integration"], integration)
            print(f"Distribution build after it: {brave_carry.describe(brave_carry.rewritten(static, oldest))}.")
        if not by_clone:
            copy = int(subprocess.check_output(["du", "-sk", str(old)], text=True).split()[0])
            needed += copy
            print(f"This filesystem cannot clone, so the copy itself takes {brave_carry.gib(copy)}.")
        if free < needed:
            raise ValueError(f"Not enough free space beside {new}: this needs {brave_carry.gib(needed)} and "
                             f"{brave_carry.gib(free)} is free. Free some and run this again")
        if args.dry_run:
            return None
        sys.stdout.flush()
        try:
            brave_carry.copy_workspace(old, partial, by_clone)
        except (OSError, ValueError) as error:
            raise ValueError(f"{leftover}{error}") from error
    copied_brave = partial / "src/brave"
    try:
        prove_output(copied_brave, complete, "the copy")
        renamed = brave_carry.rename_root(partial, old, new)
        left = brave_carry.names_of(partial, old)
        if left:
            raise ValueError(f"The copy still names the finished workspace: {left}. {brave_carry.FRESH}")
        prove_sources(args.previous_repository, copied_brave, source, "The copy")
        for path in removed:
            (copied_brave / path).unlink()
        upstream = source_states(args.repository, copied_brave)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise ValueError(f"{leftover}{error}") from error
    print("Named the copy in its build records: " + ", ".join(f"{count} {name}" for name, count in renamed.items()))
    write_receipt(record_path, {
        "version": 1, "integration": integration, "brave": brave, "carried_from": carried_from,
        "previous_workspace": str(old), "copied_ns": time.time_ns()})
    write_receipt(pending_path(args.receipt), {
        "version": 1, "phase": CARRY, "integration": integration, "brave": brave, "carried_from": carried_from,
        "upstream": upstream})
    partial.rename(new)
    return True


def adopt_known_inputs(args, identity):
    previous_repository = args.previous_repository
    if previous_repository is None or args.previous_receipt is None or args.require_clean:
        raise ValueError("adopt requires --previous-repository and --previous-receipt, without --require-clean")
    for repository in (previous_repository, args.repository):
        if Path(os.fsdecode(git(repository, "rev-parse", "--show-toplevel")).strip()).resolve() != repository.resolve():
            raise ValueError("Handoff requires independent source checkout roots")
        if git(repository, "status", "--porcelain", "--untracked-files=all"):
            raise ValueError("Handoff requires clean previous and current source checkouts")
    if args.previous_receipt.is_symlink() or not args.previous_receipt.is_file():
        raise ValueError("Previous source receipt is missing or symlinked")
    previous_commit = git(previous_repository, "rev-parse", "HEAD").decode().strip()
    previous = json.loads(args.previous_receipt.read_text())
    refuse_carried(previous)
    expected = {"integration": previous_commit, "brave": identity["brave"],
                "upstream": source_states(previous_repository, args.brave)}
    if previous != expected or any(value is None for value in expected["upstream"].values()):
        raise ValueError("Previous receipt does not match the unchanged upstream inputs")
    git(args.repository, "merge-base", "--is-ancestor", previous_commit, identity["integration"])
    changed = git(args.repository, "diff", "--name-only", "-z", "--no-renames",
                  previous_commit, identity["integration"], "--").split(b"\0")
    for raw in changed:
        path = os.fsdecode(raw)
        if path and not (path.endswith(".md") or path.startswith((
            "scripts/", "tools/", "docs/", ".agents/", "browser/integration/brave/patches/"
        ))):
            raise ValueError(f"Production inputs changed; use a fresh checkout: {path}")
    for name in ("brave-core", "chromium", "v8"):
        relative = Path("browser/config") / f"{name}.rev"
        if (previous_repository / relative).read_bytes() != (args.repository / relative).read_bytes():
            raise ValueError("Pinned revisions changed during handoff")
    overlay = "browser/integration/brave/overlay"
    if git(args.repository, "rev-parse", f"{previous_commit}:{overlay}") != git(
        args.repository, "rev-parse", f"{identity['integration']}:{overlay}"
    ) or patch_projection(previous_repository) != patch_projection(args.repository):
        raise ValueError("Effective overlays or ordered patch contents changed; use a fresh checkout")
    audit = {
        "previous_integration": previous_commit, "integration": identity["integration"],
        "previous_receipt_sha256": file_digest(args.previous_receipt),
        "unchanged_production_inputs": True,
    }
    audit_path = args.receipt.with_name("integrated-brave-handoff.json")
    for path, value in ((args.receipt, identity), (audit_path, audit)):
        if path.is_symlink() or (path.exists() and json.loads(path.read_text()) != value):
            raise ValueError("Destination receipt already exists or is symlinked; preserve it before an explicit handoff")
    changed = False
    for path, value in ((audit_path, audit), (args.receipt, identity)):
        if not path.exists():
            write_receipt(path, value)
            changed = True
    return changed



def advance_known_patch(args, identity):
    previous_repository = args.previous_repository
    if previous_repository is None or args.previous_receipt is None or args.require_clean:
        raise ValueError("advance-patch requires both previous-source options, without --require-clean")
    for repository in (previous_repository, args.repository):
        if Path(os.fsdecode(git(repository, "rev-parse", "--show-toplevel")).strip()).resolve() != repository.resolve():
            raise ValueError("Patch advancement requires independent source checkout roots")
        if git(repository, "status", "--porcelain", "--untracked-files=all"):
            raise ValueError("Patch advancement requires clean previous and current source checkouts")
    if args.previous_receipt.is_symlink() or not args.previous_receipt.is_file():
        raise ValueError("Previous source receipt is missing or symlinked")
    try:
        args.receipt.resolve().relative_to(args.repository.resolve())
    except ValueError:
        raise ValueError("The new receipt must belong to the updated source checkout") from None
    for path in (args.receipt, *args.receipt.parents):
        if path == args.repository.parent:
            break
        if path.is_symlink():
            raise ValueError("Symlink at a patch-advance receipt destination")
    previous_commit = git(previous_repository, "rev-parse", "HEAD").decode().strip()
    previous = json.loads(args.previous_receipt.read_text())
    refuse_carried(previous)
    if previous.get("integration") != previous_commit or previous.get("brave") != identity["brave"]:
        raise ValueError("Previous receipt/source identity differs from the requested checkout")
    if not previous.get("upstream") or any(value is None for value in previous["upstream"].values()):
        raise ValueError("Patch advancement requires initialized, previously recorded upstream inputs")
    git(args.repository, "merge-base", "--is-ancestor", previous_commit, identity["integration"])
    changed = git(args.repository, "diff", "--name-only", "-z", "--no-renames",
                  previous_commit, identity["integration"], "--").split(b"\0")
    for raw in changed:
        path = os.fsdecode(raw)
        if path and not (path.endswith(".md") or path.startswith((
            "scripts/", "tools/", "docs/", ".agents/", "browser/integration/brave/patches/"
        ))):
            raise ValueError(f"Patch advancement does not admit other production changes: {path}")
    for name, _ in OWNERS:
        relative = Path("browser/config") / f"{name}.rev"
        if (previous_repository / relative).read_bytes() != (args.repository / relative).read_bytes():
            raise ValueError("Pinned revisions changed during patch advancement")
    overlay = "browser/integration/brave/overlay"
    if git(args.repository, "rev-parse", f"{previous_commit}:{overlay}") != git(
        args.repository, "rev-parse", f"{identity['integration']}:{overlay}"
    ):
        raise ValueError("Overlay changes require a fresh pinned checkout")
    audit_path = args.receipt.with_name("integrated-brave-patch-advance.json")
    request = {"version": 1, "integration": identity["integration"],
               "previous_integration": previous_commit, "brave": identity["brave"],
               "previous_receipt_sha256": file_digest(args.previous_receipt)}
    if audit_path.is_symlink():
        raise ValueError("Symlinked patch-advance audit")
    audit = json.loads(audit_path.read_text()) if audit_path.exists() else None
    if audit is not None and (not isinstance(audit, dict) or audit.get("request") != request):
        raise ValueError("An audit from another operation exists; preserve it separately")
    if audit is not None and audit.get("status") == "needs_review":
        # A concurrent unknown edit was preserved. Only a person can explain
        # it; a rerun must not proceed just because the file looks familiar.
        raise ValueError("A previous patch advancement needs review: an unknown edit to its "
                         "destination was preserved. Inspect it, then move the audit aside")
    if audit is not None:
        plan = audit.get("file")
        if (audit.get("status") not in ("prepared", "complete", "rolled_back") or
                not isinstance(plan, dict) or not isinstance(plan.get("relative"), str) or
                not isinstance(plan.get("mode"), int) or not 0 <= plan["mode"] <= 0o777 or
                not isinstance(audit.get("unaffected_upstream"), dict) or
                not isinstance(audit.get("index_entries"), dict)):
            raise ValueError("Malformed patch-advance audit; preserve it separately")
    if args.receipt.exists():
        if audit and audit.get("status") == "complete" and json.loads(args.receipt.read_text()) == identity:
            return False
        raise ValueError("An existing destination receipt differs; preserve it separately")
    roots = dict(zip((name for name, _ in OWNERS), (args.brave, args.brave.parent, args.brave.parent / "v8")))

    def indexes():
        return {name: digest(git(root, "ls-files", "--stage", "-z")) for name, root in roots.items()}

    if audit is None:
        if previous["upstream"] != source_states(previous_repository, args.brave):
            raise ValueError("Previous receipt does not match the unchanged upstream inputs")
        plan, before, after = prepare_single_file(previous_repository, args.repository, args.brave)
        if previous["upstream"] != source_states(previous_repository, args.brave):
            raise ValueError("Upstream inputs changed during ordered patch preflight")
        excluded = ((plan["owner"], Path(plan["relative"])),)
        audit = {"request": request, "status": "prepared", "file": plan,
                 "unaffected_upstream": source_states(previous_repository, args.brave, excluded=excluded),
                 "index_entries": indexes()}
        args.receipt.parent.mkdir(parents=True, exist_ok=True)
        preserve_blob(args.receipt.with_name("integrated-brave-patch-before.bin"), before)
        preserve_blob(args.receipt.with_name("integrated-brave-patch-after.bin"), after)
        write_receipt(audit_path, audit)
    else:
        plan = audit["file"]
        relative = Path(plan["relative"])
        if plan["owner"] not in roots or relative.is_absolute() or ".." in relative.parts:
            raise ValueError("Unsafe destination in patch-advance audit")
        if relative not in patch_paths(stacks(args.repository)[plan["owner"]]):
            raise ValueError("Audit destination is outside the current patch inventory")
        before_path = args.receipt.with_name("integrated-brave-patch-before.bin")
        after_path = args.receipt.with_name("integrated-brave-patch-after.bin")
        if before_path.is_symlink() or after_path.is_symlink():
            raise ValueError("Symlinked patch-advance backup")
        if max(before_path.stat().st_size, after_path.stat().st_size) > 16 * 1024 * 1024:
            raise ValueError("Patch-advance backup exceeds 16 MiB")
        before, after = before_path.read_bytes(), after_path.read_bytes()
        if digest(before) != plan["before_sha256"] or digest(after) != plan["after_sha256"]:
            raise ValueError("Patch-advance backup differs from the verified plan")
        excluded = ((plan["owner"], relative),)
    target = roots[plan["owner"]] / plan["relative"]

    def verify_unaffected():
        if file_digest(args.previous_receipt) != request["previous_receipt_sha256"]:
            raise ValueError("Previous receipt changed during patch advancement")
        if source_states(previous_repository, args.brave, excluded=excluded) != audit["unaffected_upstream"]:
            raise ValueError("Unrelated upstream edits appeared during patch advancement")
        if indexes() != audit["index_entries"]:
            raise ValueError("Real Git index entries changed during patch advancement")
        if target.is_symlink() or not target.is_file() or stat.S_IMODE(target.stat().st_mode) != plan["mode"]:
            raise ValueError("Patch destination type or permissions changed")
        if target.read_bytes() not in (before, after):
            raise ValueError("Patch destination contains an unknown edit")

    verify_unaffected()
    if target.read_bytes() == before and previous["upstream"] != source_states(previous_repository, args.brave):
        raise ValueError("Previous receipt no longer matches the source before advancement")
    try:
        if target.read_bytes() == before:
            atomic_source(target, after, plan["mode"])
        verify_unaffected()
        if target.read_bytes() != after:
            raise ValueError("Patch destination differs from the preflighted result")
        identity["upstream"] = source_states(args.repository, args.brave)
        audit["status"] = "complete"
        audit["source_after"] = identity
        write_receipt(audit_path, audit)
        write_receipt(args.receipt, identity)
    except BaseException:
        # Restore only our exact bytes. A concurrent unknown edit is preserved.
        restored = False
        if (target.is_file() and not target.is_symlink() and
                stat.S_IMODE(target.stat().st_mode) == plan["mode"]):
            if target.read_bytes() == after:
                atomic_source(target, before, plan["mode"])
            restored = target.read_bytes() == before
        audit["status"] = "rolled_back" if restored else "needs_review"
        write_receipt(audit_path, audit)
        raise
    if file_digest(args.previous_receipt) != request["previous_receipt_sha256"]:
        raise ValueError("Previous receipt changed concurrently; preserve both receipts for inspection")
    return True


def guards_checkout(receipt, brave):
    """Whether a source receipt or build intent already records this Brave checkout."""
    for path in (receipt, pending_path(receipt)):
        if path.is_symlink():
            raise ValueError(f"Symlinked source receipt or build intent: {path}")
        if path.exists():
            value = json.loads(path.read_text())
            if isinstance(value, dict) and value.get("brave") == brave:
                return True
    return False


def verify_reusable(args, identity, pending):
    """Admit clean checkouts, the recorded state, or an interrupted recorded phase."""
    states = identity["upstream"]
    phase = pending["phase"] if pending else None
    if phase == CARRY:
        if states != pending["upstream"]:
            raise ValueError("The carried copy changed after it was made. Remove it and carry again into a new folder")
        print("The carried copy holds the finished checkout; the sync brings it to this commit")
        return
    if not any(value and value["dirty"] for value in states.values()):
        return
    if args.require_clean:
        if phase == "init":
            print("Resuming interrupted " + resume_init(args.repository, args.brave))
            return
        raise ValueError("--init requires clean upstream checkouts; omit --init for a recorded build")
    previous = json.loads(args.receipt.read_text()) if args.receipt.exists() else None
    if previous == identity:
        return
    if phase == "sync":
        print("Resuming interrupted " + resume_sync(args.repository, args.brave, pending))
        return
    if phase == "prepare":
        print("Resuming interrupted " + resume_prepare(args.repository, args.brave, pending, states))
        return
    if phase == "init":
        raise ValueError("Brave initialization was interrupted; rerun with --init to resume it")
    raise ValueError("Upstream edits differ from this integration's recorded sync state")


def main():
    parser = argparse.ArgumentParser(description=(__doc__ + " advance-patch explicitly updates one recorded source file after ordered patch preflight."))
    parser.add_argument("mode", choices=("check", "begin", "record", "reserve", "complete", "guarded",
                                         "adopt", "advance-patch", "carry"))
    parser.add_argument("--brave", type=Path, required=True)
    parser.add_argument("--repository", type=Path, required=True)
    parser.add_argument("--receipt", type=Path, required=True)
    parser.add_argument("--require-clean", action="store_true")
    parser.add_argument("--phase", choices=PHASES)
    parser.add_argument("--previous-repository", type=Path)
    parser.add_argument("--previous-receipt", type=Path)
    parser.add_argument("--dry-run", action="store_true", help="carry: check everything and copy nothing")
    args = parser.parse_args()
    if args.mode not in ("adopt", "advance-patch", "carry") and (args.previous_repository is not None or args.previous_receipt is not None):
        parser.error("Previous-source options apply only to adopt, advance-patch or carry")
    if args.dry_run and args.mode != "carry":
        parser.error("--dry-run applies only to carry")
    if (args.phase is None) == (args.mode == "begin"):
        parser.error("begin requires --phase, which applies only to begin")
    if args.mode == "begin" and (args.phase == "init") != args.require_clean:
        parser.error("begin --phase init, and only it, requires --require-clean")
    integration = git(args.repository, "rev-parse", "HEAD").decode().strip()
    brave = str(args.brave.resolve())
    if args.mode == "guarded":
        print(json.dumps(guards_checkout(args.receipt, brave)))
        return
    if args.mode == "carry":
        copied = carry_checkout(args, integration, brave)
        print("status: " + {True: "carried", False: "already_carried", None: "ready"}[copied])
        print("integration: " + json.dumps(integration))
        print("previous_checkout: preserved")
        return
    pending = read_pending(args.receipt)
    if pending is not None and (pending["integration"], pending["brave"]) != (integration, brave):
        pending = None  # Another integration's intent proves nothing about this one.
    carry = brave_carry.read_carry(args.receipt, integration, brave)
    carried = {"carried_from": carry["carried_from"]} if carry else {}
    if carry and args.require_clean:
        raise ValueError("This checkout was carried forward and needs no initialization; omit --init, or initialize "
                         "a fresh one from a new source checkout")
    if pending and pending.get("carried_from") != carried.get("carried_from"):
        raise ValueError("The record of what this checkout was carried from is missing or changed")
    if (pending and pending["phase"] == "init" and not args.require_clean
            and args.mode in ("check", "begin", "reserve")):
        raise ValueError("Brave initialization was interrupted; rerun "
                         "./scripts/build-integrated-brave.sh --init to resume it")
    initializing = bool(args.require_clean and pending and pending["phase"] == "init")
    states = source_states(args.repository, args.brave, args.require_clean, initializing=initializing)
    identity = {"integration": integration, "brave": brave, "upstream": states, **carried}
    completion_receipt = args.receipt.with_name("integrated-brave-complete.json")
    if args.mode == "advance-patch":
        with exclusive_source_update(args.brave):
            identity["upstream"] = source_states(args.repository, args.brave)
            changed = advance_known_patch(args, identity)
        print("status: " + ("advanced" if changed else "already_advanced"))
        print("integration: " + json.dumps(identity["integration"]))
        print("receipt: " + json.dumps(str(args.receipt)))
        print("previous_receipt: preserved")
        return
    if args.mode == "adopt":
        changed = adopt_known_inputs(args, identity)
        print("status: " + ("adopted" if changed else "already_adopted"))
        print("integration: " + json.dumps(identity["integration"]))
        print("receipt: " + json.dumps(str(args.receipt)))
        print("previous_receipt: preserved")
        return
    if args.mode == "reserve":
        required = 150 * 1024 * 1024
        output = args.brave.parent / brave_carry.COMPONENT
        if carry and not args.require_clean and output.is_dir():
            changed = brave_carry.changed_sources(args.repository, carry["carried_from"][0]["integration"], integration)
            measured = brave_carry.rewritten(output, changed, carry["copied_ns"])
            print(f"Carried build: {brave_carry.describe(measured)}.", file=sys.stderr)
            required = brave_carry.required_kib(measured)
        elif not args.require_clean and all(value is not None for value in states.values()):
            try:
                previous = json.loads(completion_receipt.read_text())
                output = completed_output(args.brave)
                if previous == {"source": identity, "output": output}:
                    required = repeat_reserve_kib(output["directory"])
            except (OSError, ValueError, subprocess.CalledProcessError):
                pass  # Missing/stale/unmeasurable proof keeps the first-build reserve.
        print(required)
        return
    if args.mode in ("record", "complete"):
        if any(value is None for value in states.values()):
            raise ValueError("Cannot record incomplete upstream checkouts")
        if args.mode == "complete":
            if not args.receipt.exists() or json.loads(args.receipt.read_text()) != identity:
                raise ValueError("Source state changed during the build")
            if carry:
                brave_carry.check_own_names(args.brave.resolve().parent.parent, carry["previous_workspace"])
            write_receipt(completion_receipt,
                          {"source": identity, "output": completed_output(args.brave)})
        else:
            if pending and pending["phase"] == CARRY:
                raise ValueError("The carried copy still holds the earlier commit; synchronize it before recording")
            if pending and pending["phase"] == "sync":
                verify_sync(args.repository, args.brave, pending)
            write_receipt(args.receipt, identity)
            if pending:
                pending_path(args.receipt).unlink()
    else:
        verify_reusable(args, identity, pending)
    if args.mode == "begin":
        if git(args.repository, "status", "--porcelain", "--untracked-files=all"):
            raise ValueError("The integration checkout has uncommitted changes, and a recorded Brave "
                             "checkout admits only committed integration states. Commit them, or "
                             "synchronize a separate Brave checkout")
        intent = {"version": 1, "phase": args.phase, "integration": integration, "brave": brave, **carried}
        if args.phase != "init" and any(value is None for value in states.values()):
            raise ValueError("Cannot record incomplete upstream checkouts")
        if args.phase == "sync":
            intent.update(sync_intent(args.repository, args.brave))
        elif args.phase == "prepare":
            intent.update(before=states, chromium=changed_entries(args.brave.parent))
        write_receipt(pending_path(args.receipt), intent)
    print(f"Upstream state {args.mode} passed")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        refusals = {"adopt": "SOURCE_HANDOFF_REFUSED", "advance-patch": "SOURCE_PATCH_ADVANCE_REFUSED",
                    "carry": "SOURCE_CARRY_REFUSED"}
        if len(sys.argv) > 1 and sys.argv[1] in refusals:
            message = ("Cannot verify the requested source or pinned checkout" if isinstance(
                error, subprocess.CalledProcessError) else str(error))
            print("error: " + refusals[sys.argv[1]])
            print("message: " + json.dumps(message[:500]))
            print('help: "Preserve existing inputs and receipts; inspect the stated mismatch or use a fresh pinned checkout"')
            sys.exit(1)
        print(f"Build stopped: {error}. Preserve your edits and use a fresh pinned "
              "checkout; no stash/reset/clean was performed.", file=sys.stderr)
        sys.exit(1)
