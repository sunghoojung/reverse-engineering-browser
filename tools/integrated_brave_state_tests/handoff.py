"""adopt: handing a recorded checkout to the next integration source."""

import json
import subprocess
import sys

from integrated_brave_state_tests.fixture import HELPER, git


class HandoffTests:
    def next_source(self, changes):
        number = getattr(self, "handoff_number", 0) + 1
        self.handoff_number = number
        repository = self.root / f"next-source-{number}"
        git(self.repo, "worktree", "add", "--detach", str(repository), "HEAD")
        for name, content in changes.items():
            path = repository / name
            if content is None:
                path.unlink()
            else:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content)
        git(repository, "add", "-A")
        git(repository, "commit", "-qm", "compatible tooling fixture")
        return repository

    def adopt(self, repository):
        receipt = repository / "build/integrated-brave-state.json"
        result = subprocess.run([
            sys.executable, str(HELPER), "adopt", "--repository", str(repository),
            "--brave", str(self.brave), "--receipt", str(receipt),
            "--previous-repository", str(self.repo), "--previous-receipt", str(self.receipt),
        ], capture_output=True, text=True, check=False)
        return result, receipt

    def test_handoff_preserves_proof_and_reuses_only_identical_inputs(self):
        self.assertEqual(self.call("record").returncode, 0)
        before = self.receipt.read_bytes()
        repository = self.next_source({"tools/build-note.py": "# tooling only\n"})
        result, receipt = self.adopt(repository)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.receipt.read_bytes(), before)
        self.assertEqual(json.loads(receipt.read_text())["integration"], git(repository, "rev-parse", "HEAD"))
        self.assertEqual(self.adopt(repository)[0].returncode, 0)

    def test_handoff_refuses_upstream_edits_and_preserves_destination(self):
        self.assertEqual(self.call("record").returncode, 0)
        repository = self.next_source({"docs/build.md": "Tooling update\n"})
        target = self.v8 / "tracked.txt"
        target.write_text("private upstream edit\n")
        result, receipt = self.adopt(repository)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(receipt.exists())
        self.assertEqual(target.read_text(), "private upstream edit\n")

    def test_handoff_does_not_replace_an_existing_or_symlinked_receipt(self):
        self.assertEqual(self.call("record").returncode, 0)
        before = self.receipt.read_bytes()
        repository = self.next_source({"docs/build.md": "Tooling update\n"})
        receipt = repository / "build/integrated-brave-state.json"
        receipt.parent.mkdir()
        receipt.symlink_to(self.receipt)
        self.assertNotEqual(self.adopt(repository)[0].returncode, 0)
        self.assertTrue(receipt.is_symlink())
        self.assertEqual(self.receipt.read_bytes(), before)
        receipt.unlink()
        receipt.write_text('{"preserve":"existing proof"}\n')
        self.assertNotEqual(self.adopt(repository)[0].returncode, 0)
        self.assertEqual(receipt.read_text(), '{"preserve":"existing proof"}\n')

    def test_handoff_refuses_production_and_overlay_changes(self):
        self.assertEqual(self.call("record").returncode, 0)
        for relative in ("apps/new.cpp", "browser/integration/brave/overlay/ignored/overlay.cc"):
            with self.subTest(relative=relative):
                repository = self.next_source({relative: "changed production input\n"})
                result, receipt = self.adopt(repository)
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(receipt.exists())

    def test_handoff_allows_exact_patch_owner_relocation_but_not_hunk_changes(self):
        old = "browser/integration/brave/patches/chromium/0003.patch"
        new = "browser/integration/brave/patches/v8/0000.patch"
        text = ("diff --git a/v8/tracked.txt b/v8/tracked.txt\n"
                "--- a/v8/tracked.txt\n+++ b/v8/tracked.txt\n"
                "@@ -1 +1 @@\n-original\n+patched\n")
        path = self.repo / old
        path.parent.mkdir(parents=True)
        path.write_text(text)
        git(self.repo, "add", "browser")
        git(self.repo, "commit", "-qm", "historical nested patch fixture")
        (self.v8 / "tracked.txt").write_text("patched\n")
        self.assertEqual(self.call("record").returncode, 0)
        before = self.receipt.read_bytes()
        relocated = text.replace("a/v8/", "a/").replace("b/v8/", "b/")
        repository = self.next_source({old: None, new: relocated})
        result, receipt = self.adopt(repository)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.receipt.read_bytes(), before)
        check = subprocess.run([sys.executable, str(HELPER), "check", "--repository", str(repository),
                                "--brave", str(self.brave), "--receipt", str(receipt)],
                               capture_output=True, text=True, check=False)
        self.assertEqual(check.returncode, 0, check.stderr)
        changed = self.next_source({old: None, new: relocated.replace("+patched", "+different")})
        result, receipt = self.adopt(changed)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(receipt.exists())
