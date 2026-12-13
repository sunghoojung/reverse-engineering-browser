"""The integrated build wrapper, bootstrap and initialization of a new Brave checkout."""

import os
import shlex
import shutil
import subprocess

from integrated_brave_state_tests.fixture import HELPER, git


class BootstrapTests:
    def stage_bundled_service_gate(self):
        """Copy the integrated wrapper's service gate into the fixture checkout."""
        tools = self.repo / "tools"
        tools.mkdir(exist_ok=True)
        script = HELPER.with_name("check-brave-services.py")
        shutil.copyfile(script, tools / script.name)
        patch_name = "0014-disable-bundled-consumer-services.patch"
        patch = HELPER.parent.parent / "browser/integration/brave/patches" / patch_name
        destination = self.repo / "browser/integration/brave/patches" / patch_name
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(patch, destination)

    def commit_service_patch_result(self):
        """Make the fixture's pinned Brave already hold the staged service patch."""
        patch = self.repo / "browser/integration/brave/patches/0014-disable-bundled-consumer-services.patch"
        contents, target = {}, None
        for line in patch.read_text().splitlines(keepends=True):
            if line.startswith("diff --git "):
                target = None
            elif line.startswith("+++ b/"):
                target = line[6:].strip()
                contents[target] = ""
            elif target and line.startswith((" ", "+")):
                contents[target] += line[1:]
        for relative, content in contents.items():
            path = self.brave / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content)
        git(self.brave, "add", "-A")
        git(self.brave, "commit", "-qm", "service patch result")
        (self.repo / "browser/config/brave-core.rev").write_text(git(self.brave, "rev-parse", "HEAD"))

    def wrapper(self, overrides=None, initialize=False, expect_bootstrap=False):
        scripts = self.repo / "scripts"
        scripts.mkdir(exist_ok=True)
        wrapper = scripts / "build-integrated-brave.sh"
        shutil.copyfile(HELPER.parent.parent / "scripts/build-integrated-brave.sh", wrapper)
        bootstrap = scripts / "bootstrap-brave.sh"
        bootstrap.write_text(f"#!/bin/sh\ntouch '{self.root}/bootstrap-admitted'\nexit 91\n")
        bootstrap.chmod(0o755)
        helper_dir = self.repo / "tools"
        helper_dir.mkdir(exist_ok=True)
        shutil.copyfile(HELPER, helper_dir / HELPER.name)
        shutil.copyfile(HELPER.with_name("brave_patch_contract.py"), helper_dir / "brave_patch_contract.py")
        shutil.copyfile(HELPER.with_name("brave_patch_advance.py"), helper_dir / "brave_patch_advance.py")
        self.stage_bundled_service_gate()
        git(self.repo, "add", "scripts", "tools", "browser")
        if git(self.repo, "status", "--porcelain"):
            git(self.repo, "commit", "-qm", "wrapper fixture")
        mocks = self.root / "bin"
        mocks.mkdir(exist_ok=True)
        values = {
            "uname": 'if [ "$1" = -s ]; then echo Darwin; else echo arm64; fi',
            "xcodebuild": "exit 0",
            "df": "printf 'Filesystem 1024-blocks Used Available Capacity Mounted\\nfixture 999999999 0 999999999 0%% /\\n'",
            "make": f"touch '{self.root}/mutated'; exit 90",
            "cargo": "exit 0",
            "c++": "exit 0",
        }
        for name, content in values.items():
            path = mocks / name
            path.write_text("#!/bin/sh\n" + content + "\n")
            path.chmod(0o755)
        environment = {key: value for key, value in os.environ.items() if not key.startswith("REB_")}
        environment.update(PATH=str(mocks) + os.pathsep + os.environ["PATH"],
                           REB_BRAVE_DIRECTORY=str(self.brave))
        environment.update(overrides or {})
        arguments = ["bash", str(wrapper)] + (["--init"] if initialize else [])
        result = subprocess.run(arguments, env=environment, capture_output=True,
                                text=True, check=False)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse((self.root / "mutated").exists(), result.stdout + result.stderr)
        self.assertEqual((self.root / "bootstrap-admitted").exists(), expect_bootstrap,
                         result.stdout + result.stderr)
        return result

    def fresh_nested_brave(self):
        self.brave = self.repo / "browser/worktree/src/brave"
        self.chromium = self.brave.parent
        self.v8 = self.chromium / "v8"
        ignore = self.repo / ".gitignore"
        ignore.write_text(ignore.read_text() + "browser/worktree/\n")
        git(self.repo, "add", ".gitignore")
        git(self.repo, "commit", "-qm", "ignore generated browser workspace")

    def make_pristine_unborn_brave(self):
        self.fresh_nested_brave()
        self.brave.mkdir(parents=True)
        git(self.brave, "init", "-q")
        git(self.brave, "remote", "add", "origin", "https://github.com/brave/brave-core.git")

    def test_absent_nested_upstream_reaches_bootstrap(self):
        self.fresh_nested_brave()
        self.assertFalse(self.brave.exists())
        self.assertEqual(self.call("check", "--require-clean").returncode, 0)
        self.assertEqual(self.call("reserve", "--require-clean").stdout.strip(),
                         str(150 * 1024 * 1024))
        self.assertEqual(self.wrapper(initialize=True, expect_bootstrap=True).returncode, 91)
        self.assertFalse(self.brave.exists())  # Stub never downloads or creates a checkout.

    def test_pristine_unborn_brave_is_admitted_only_for_init(self):
        self.make_pristine_unborn_brave()
        self.assertNotEqual(self.call().returncode, 0)
        self.assertNotEqual(self.call("record").returncode, 0)
        self.assertEqual(self.call("check", "--require-clean").returncode, 0)
        self.assertEqual(self.wrapper(initialize=True, expect_bootstrap=True).returncode, 91)
        self.assertEqual(list(self.brave.iterdir()), [self.brave / ".git"])

    def test_unborn_brave_preserves_any_worktree_or_index_data(self):
        self.make_pristine_unborn_brave()
        target = self.brave / "private.txt"
        target.write_text("preserve existing partial work")
        self.assertNotEqual(self.call("check", "--require-clean").returncode, 0)
        self.assertEqual(target.read_text(), "preserve existing partial work")
        git(self.brave, "add", "private.txt")
        target.unlink()  # An index-only user file must still block initialization.
        self.assertNotEqual(self.call("check", "--require-clean").returncode, 0)
        self.assertEqual(git(self.brave, "show", ":private.txt"), "preserve existing partial work")

    def test_unborn_brave_wrong_remote_refs_and_operation_state_refused(self):
        self.make_pristine_unborn_brave()
        git(self.brave, "remote", "set-url", "origin", "https://example.invalid/other.git")
        self.assertNotEqual(self.call("check", "--require-clean").returncode, 0)
        git(self.brave, "remote", "set-url", "origin", "https://github.com/brave/brave-core.git")
        git(self.brave, "config", "--add", "remote.origin.url", "https://example.invalid/extra.git")
        self.assertNotEqual(self.call("check", "--require-clean").returncode, 0)
        git(self.brave, "config", "--unset-all", "remote.origin.url")
        git(self.brave, "config", "remote.origin.url", "https://github.com/brave/brave-core.git")
        pending = self.brave / ".git/MERGE_HEAD"
        pending.write_text("unfinished")
        self.assertNotEqual(self.call("check", "--require-clean").returncode, 0)
        pending.unlink()
        git(self.brave, "fetch", str(self.repo), "HEAD")
        git(self.brave, "update-ref", "refs/tags/preserve", git(self.brave, "rev-parse", "FETCH_HEAD"))
        self.assertNotEqual(self.call("check", "--require-clean").returncode, 0)

    def test_unborn_custom_hooks_and_executable_configuration_refused(self):
        self.make_pristine_unborn_brave()
        marker = self.root / "unexpected-hook-ran"
        hook = self.brave / ".git/hooks/post-checkout"
        hook.write_text(f"#!/bin/sh\ntouch '{marker}'\n")
        hook.chmod(0o755)
        self.assertNotEqual(self.call("check", "--require-clean").returncode, 0)
        self.assertTrue(hook.exists())
        self.assertFalse(marker.exists())
        hook.unlink()
        for key, value in (("core.hooksPath", "/unexpected/hooks"),
                           ("core.fsmonitor", "/unexpected/monitor"),
                           ("include.path", "/unexpected/config")):
            with self.subTest(key=key):
                git(self.brave, "config", key, value)
                self.assertNotEqual(self.call("check", "--require-clean").returncode, 0)
                self.assertEqual(git(self.brave, "config", "--get", key), value)
                git(self.brave, "config", "--unset", key)
        self.assertFalse(marker.exists())

    def test_broken_upstream_symlink_refused_during_init(self):
        self.fresh_nested_brave()
        self.brave.parent.mkdir(parents=True)
        self.brave.symlink_to(self.root / "absent-target", target_is_directory=True)
        self.assertNotEqual(self.call("check", "--require-clean").returncode, 0)
        self.assertTrue(self.brave.is_symlink())

    def test_wrapper_stops_dirty_overlay_before_mutating_helpers(self):
        target = self.brave / "ignored/overlay.cc"
        target.parent.mkdir()
        target.write_text("private overlay edit")
        result = self.wrapper()
        self.assertIn("Upstream edits", result.stderr)
        self.assertEqual(target.read_text(), "private overlay edit")

    def test_wrapper_stops_wrong_pin_before_mutating_helpers(self):
        git(self.v8, "commit", "--allow-empty", "-qm", "wrong pin")
        self.assertIn("Pinned revision mismatch", self.wrapper().stderr)

    def test_wrapper_refuses_override(self):
        self.assertIn("Unset REB_BRAVE_OUTPUT_DIRECTORY",
                      self.wrapper({"REB_BRAVE_OUTPUT_DIRECTORY": "out/Other"}).stderr)

    def test_bootstrap_retains_pinned_release_tag(self):
        revision = "v1.2.3"
        git(self.brave, "tag", "-a", revision, "-m", "owned release fixture")
        worktree = self.root / "fresh-bootstrap"
        environment = {key: value for key, value in os.environ.items() if not key.startswith("REB_")}
        environment["REB_BRAVE_WORKTREE"] = str(worktree)
        result = subprocess.run(
            ["bash", str(HELPER.parent.parent / "scripts/bootstrap-brave.sh"),
             "--remote", str(self.brave), "--revision", revision],
            env=environment, capture_output=True, text=True, check=False,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        checkout = worktree / "src/brave"
        self.assertEqual(git(checkout, "rev-parse", f"{revision}^{{commit}}"),
                         git(checkout, "rev-parse", "HEAD"))

    def test_bootstrap_init_records_env_settings_once(self):
        revision = "v1.2.4"
        git(self.brave, "tag", "-a", revision, "-m", "owned release fixture")
        worktree = self.root / "init-bootstrap"
        mocks = self.root / "init-bin"
        mocks.mkdir()
        calls = self.root / "corepack-calls"
        values = {
            "df": "printf 'Filesystem 1024-blocks Used Available Capacity Mounted\\nfixture 999999999 0 999999999 0%% /\\n'",
            "node": "echo 24.16.0",
            "corepack": f"printf '%s\\n' \"$*\" >> {shlex.quote(str(calls))}",
        }
        for name, content in values.items():
            path = mocks / name
            path.write_text("#!/bin/sh\n" + content + "\n")
            path.chmod(0o755)
        environment = {key: value for key, value in os.environ.items() if not key.startswith("REB_")}
        environment.update(PATH=str(mocks) + os.pathsep + os.environ["PATH"],
                           REB_BRAVE_WORKTREE=str(worktree))

        def bootstrap():
            return subprocess.run(
                ["bash", str(HELPER.parent.parent / "scripts/bootstrap-brave.sh"),
                 "--remote", str(self.brave), "--revision", revision, "--init"],
                env=environment, capture_output=True, text=True, check=False,
            )

        depot_tools = (HELPER.parent.parent / "browser/config/depot_tools.rev").read_text().strip()
        settings = f"projects_depot_tools_revision={depot_tools}\nlean_sync=true\n"
        env_file = worktree / "src/brave/.env"
        for _ in range(2):
            result = bootstrap()
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertEqual(env_file.read_text(), settings)
        self.assertEqual(calls.read_text(), "pnpm run init --no-history\n" * 2)

        env_file.write_text(f"projects_depot_tools_revision={depot_tools}\nlean_sync=false\n")
        result = bootstrap()
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("sets a different lean_sync", result.stderr)
        self.assertEqual(calls.read_text(), "pnpm run init --no-history\n" * 2)

    def test_wrapper_records_prepared_sources_and_still_rejects_user_edits(self):
        scripts = self.repo / "scripts"
        scripts.mkdir()
        wrapper = scripts / "build-integrated-brave.sh"
        shutil.copyfile(HELPER.parent.parent / "scripts/build-integrated-brave.sh", wrapper)
        helper_dir = self.repo / "tools"
        helper_dir.mkdir()
        shutil.copyfile(HELPER, helper_dir / HELPER.name)
        shutil.copyfile(HELPER.with_name("brave_patch_contract.py"), helper_dir / "brave_patch_contract.py")
        shutil.copyfile(HELPER.with_name("brave_patch_advance.py"), helper_dir / "brave_patch_advance.py")
        self.stage_bundled_service_gate()
        self.commit_service_patch_result()
        output = self.chromium / "out/Component_arm64"
        executable = output / "Brave Browser.app/Contents/MacOS/Brave Browser"
        phases = self.root / "phases"
        toolchain = scripts / "brave-toolchain.sh"
        toolchain.write_text(
            "#!/bin/sh\nset -eu\n"
            f"printf '%s\\n' \"$*\" >> {shlex.quote(str(phases))}\n"
            # Actual Brave build preparation rewrites tracked branding inputs.
            f"printf 'prepared branding\\n' > {shlex.quote(str(self.chromium / 'tracked.txt'))}\n"
            # A Ninja policy action also copies source inputs after prepare-only.
            f"if [ \"$*\" != 'build --prepare_only' ]; then printf 'derived policy\\n' > {shlex.quote(str(self.chromium / 'policy.yaml'))}; fi\n"
            f"mkdir -p {shlex.quote(str(executable.parent))}\n"
            f"printf 'is_component_build = true\\n' > {shlex.quote(str(output / 'args.gn'))}\n"
            f"printf 'built browser\\n' > {shlex.quote(str(executable))}\n"
            f"chmod 755 {shlex.quote(str(executable))}\n"
        )
        toolchain.chmod(0o755)
        sync = scripts / "sync-browser-integration.sh"
        # Its stack is already applied upstream; a sync then only copies overlays.
        overlay = self.repo / "browser/integration/brave/overlay"
        sync.write_text(f"#!/bin/sh\ncp -Rp {shlex.quote(str(overlay))}/. {shlex.quote(str(self.brave))}/\n")
        sync.chmod(0o755)
        demo = self.repo / "build/reb-event-demo"
        demo.parent.mkdir()
        demo.write_text("#!/bin/sh\nexit 0\n")
        demo.chmod(0o755)
        git(self.repo, "add", "scripts", "tools", "browser")
        git(self.repo, "commit", "-qm", "build preparation fixture")
        mocks = self.root / "bin"
        mocks.mkdir()
        for name, content in {
            "uname": 'if [ "$1" = -s ]; then echo Darwin; else echo arm64; fi',
            "xcodebuild": "exit 0",
            "df": "printf 'Filesystem 1024-blocks Used Available Capacity Mounted\\nfixture 999999999 0 999999999 0%% /\\n'",
            "make": "exit 0", "cargo": "exit 0", "c++": "exit 0", "codesign": "exit 0",
        }.items():
            target = mocks / name
            target.write_text("#!/bin/sh\n" + content + "\n")
            target.chmod(0o755)
        environment = {key: value for key, value in os.environ.items() if not key.startswith("REB_")}
        environment.update(PATH=str(mocks) + os.pathsep + os.environ["PATH"],
                           REB_BRAVE_DIRECTORY=str(self.brave), REB_BRAVE_JOBS="6",
                           SISO_LIMITS="remote=2,local=3")
        with toolchain.open("a") as stream:
            stream.write(f"printf '%s\\n' \"$SISO_LIMITS\" >> {shlex.quote(str(self.root / 'limits'))}\n")
        git(self.repo, "add", "scripts")
        git(self.repo, "commit", "-qm", "local executor fixture")
        command = ["bash", str(wrapper)]
        result = subprocess.run(command, env=environment, capture_output=True,
                                text=True, check=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(phases.read_text().splitlines(), [
            "build --prepare_only", "build --target components/policy:generate_policy_templates",
            "build --ninja j:6"])
        self.assertEqual((self.root / "limits").read_text().splitlines(), ["remote=2,local=3"] * 3)
        self.assertTrue((demo.parent / "integrated-brave-complete.json").is_file())
        # A failing native target must prevent the aggregate browser compile.
        (mocks / "make").write_text('#!/bin/sh\nif [ "$1" = brave-foundation-check ]; then exit 1; fi\nexit 0\n')
        count = len(phases.read_text().splitlines())
        failed = subprocess.run(command, env=environment, capture_output=True, text=True)
        self.assertNotEqual(failed.returncode, 0)
        self.assertEqual(phases.read_text().splitlines()[count:], [
            "build --prepare_only", "build --target components/policy:generate_policy_templates"])
        before = phases.read_bytes()
        (self.chromium / "tracked.txt").write_text("private user edit\n")
        result = subprocess.run(command, env=environment, capture_output=True,
                                text=True, check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Upstream edits", result.stderr)
        self.assertEqual(phases.read_bytes(), before)
        self.assertEqual((self.chromium / "tracked.txt").read_text(), "private user edit\n")

    def test_interrupted_initialization_resumes_only_with_init(self):
        upstream = self.brave
        self.fresh_nested_brave()
        self.brave.parent.mkdir(parents=True)
        subprocess.check_call(["git", "clone", "-q", str(upstream), str(self.brave)])
        init = self.repo / "browser/integration/brave/patches/init/0001-init.patch"
        init.parent.mkdir(parents=True)
        init.write_text("diff --git a/tracked.txt b/tracked.txt\n--- a/tracked.txt\n+++ b/tracked.txt\n"
                        "@@ -1 +1 @@\n-original\n+initialized\n")
        self.assertEqual(self.wrapper(initialize=True, expect_bootstrap=True).returncode, 91)
        self.assertTrue(self.receipt.parent.joinpath("repository/build/integrated-brave-pending.json").exists())
        # Bootstrap applied its pre-initialization patch before Brave init stopped.
        git(self.brave, "apply", str(init))
        (self.root / "bootstrap-admitted").unlink()
        result = self.wrapper(initialize=True, expect_bootstrap=True)
        self.assertIn("Resuming interrupted Brave initialization", result.stdout)
        (self.root / "bootstrap-admitted").unlink()
        self.assertIn("rerun ./scripts/build-integrated-brave.sh --init", self.wrapper().stderr)
        (self.brave / "private.txt").write_text("private edit\n")
        self.assertIn("beyond its pre-initialization patches",
                      self.wrapper(initialize=True).stderr)
        self.assertEqual((self.brave / "private.txt").read_text(), "private edit\n")

    def test_pristine_unborn_brave_admits_its_fetched_pin_tag(self):
        upstream = self.brave
        pin = self.repo / "browser/config/brave-core.rev"
        git(upstream, "tag", "v1.2.3")
        pin.write_text("v1.2.3\n")
        git(self.repo, "add", "browser")
        git(self.repo, "commit", "-qm", "release pin")
        self.make_pristine_unborn_brave()
        git(self.brave, "fetch", "-q", str(upstream), "refs/tags/v1.2.3:refs/tags/v1.2.3")
        self.assertEqual(self.call("check", "--require-clean").returncode, 0)
        git(self.brave, "update-ref", "refs/tags/v9.9.9", git(self.brave, "rev-parse", "v1.2.3"))
        self.assertNotEqual(self.call("check", "--require-clean").returncode, 0)

    def test_wrapper_refuses_a_locked_workspace(self):
        from brave_patch_advance import exclusive_source_update
        with exclusive_source_update(self.brave):
            self.assertIn("holds", self.wrapper().stderr)
