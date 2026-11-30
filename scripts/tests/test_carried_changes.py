"""Exercise reviewed public patches in disposable Git trees."""

import os
from pathlib import Path, PurePosixPath
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from release_export import (ReleaseError, apply_carried_changes, archived_files,
                            carried_changes_for, carried_changes_in, git, git_output, load_carried_changes)

WORKFLOW = ".github/workflows/ci.yml"


class CarriedChangeTests(unittest.TestCase):
    def setUp(self):
        self.scratch = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.repo = self.scratch / "repo"
        self.env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
        git(self.scratch, "init", "--quiet", self.repo, env=self.env)
        self.command("config", "user.name", "Test")
        self.command("config", "user.email", "test")
        workflow = self.repo / WORKFLOW
        workflow.parent.mkdir(parents=True)
        workflow.write_text("timeout-minutes: 75\n")
        self.before = self.commit("Original workflow")
        workflow.write_text("timeout-minutes: 120\n")
        self.introduced = self.commit("Raise CI timeout")
        self.patch = self.command("diff", self.before, self.introduced)
        self.registry = self.repo / "internal/carried"
        self.registry.mkdir(parents=True)

    def command(self, *args):
        output = git_output(self.repo, *args, env=self.env)
        return output.strip() if args[0] == "rev-parse" else output

    def commit(self, message):
        self.command("add", ".")
        self.command("commit", "--quiet", "-m", message)
        return self.command("rev-parse", "HEAD")

    def register(self, patch=None, introduced=None, name="ci-timeout.diff"):
        (self.registry / name).write_bytes(
            b"Introduced-by: " + (introduced or self.introduced) + b"\n\n" +
            (self.patch if patch is None else patch))
        return load_carried_changes(self.repo, self.env)

    def files(self, commit):
        return list(archived_files(self.repo, commit, self.scratch, self.env, set()))

    def test_historic_source_gets_the_reviewed_public_change(self):
        active = carried_changes_for(self.repo, self.before, self.register(), self.env)
        files = apply_carried_changes(self.files(self.before), active, self.repo, self.scratch, self.env)
        self.assertEqual(files, self.files(self.introduced))

    def test_the_introducing_commit_gets_no_extra_patch(self):
        self.assertEqual(carried_changes_for(self.repo, self.introduced, self.register(), self.env), ())

    def test_a_newer_source_gets_no_extra_patch(self):
        changes = self.register()
        (self.repo / "README").write_text("Later change\n")
        later = self.commit("Later source")
        self.assertEqual(carried_changes_for(self.repo, later, changes, self.env), ())

    def test_an_absent_registry_preserves_the_export(self):
        self.registry.rmdir()
        changes = load_carried_changes(self.repo, self.env)
        files = self.files(self.before)
        self.assertEqual(changes, ())
        self.assertEqual(apply_carried_changes(files, changes, self.repo, self.scratch, self.env), files)

    def test_a_patch_outside_github_is_refused(self):
        with self.assertRaisesRegex(ReleaseError, "outside .github/"):
            self.register(self.patch.replace(WORKFLOW.encode(), b"README"))

    def test_a_test_path_carry_is_accepted_and_applied(self):
        name = "crates/example/tests/fixtures/clock.rs"
        path = self.repo / name
        path.parent.mkdir(parents=True)
        path.write_text("fn pause() { stop_group(); }\n")
        before = self.commit("Original test fixture")
        path.write_text("fn pause() { pause_clock(); }\n")
        introduced = self.commit("Correct the test fixture")
        patch = self.command("diff", before, introduced, "--", name)

        active = carried_changes_for(self.repo, before, self.register(patch, introduced), self.env)
        files = apply_carried_changes(self.files(before), active, self.repo, self.scratch, self.env)

        self.assertEqual(files, self.files(introduced))

    def test_a_product_source_path_is_refused(self):
        with self.assertRaisesRegex(ReleaseError, "outside .github/"):
            self.register(self.patch.replace(WORKFLOW.encode(), b"crates/example/src/clock.rs"))

    def test_a_mixed_test_and_product_patch_is_refused(self):
        tests = self.patch.replace(WORKFLOW.encode(), b"crates/example/tests/clock.rs")
        product = self.patch.replace(WORKFLOW.encode(), b"crates/example/src/clock.rs")
        with self.assertRaisesRegex(ReleaseError, "outside .github/"):
            self.register(tests + product)

    def test_only_the_test_subtree_is_accepted(self):
        for name in ("Cargo.toml", "crates/example/Cargo.toml", "docs/clock.md",
                     "scripts/check", "crates/example/tests", "crates/example/tests-other/clock.rs",
                     "crates/example/src/tests/clock.rs", "other/example/tests/clock.rs"):
            with self.subTest(name=name), self.assertRaisesRegex(ReleaseError, "outside .github/"):
                self.register(self.patch.replace(WORKFLOW.encode(), name.encode()))

    def test_a_rename_from_product_source_into_tests_is_refused(self):
        patch = (b"diff --git a/crates/example/src/a.rs b/crates/example/tests/a.rs\n"
                 b"similarity index 100%\nrename from crates/example/src/a.rs\n"
                 b"rename to crates/example/tests/a.rs\n")
        with self.assertRaisesRegex(ReleaseError, "outside .github/"):
            self.register(patch)

    def test_a_rename_from_outside_github_is_refused(self):
        patch = (b"diff --git a/README b/.github/README\nsimilarity index 100%\n"
                 b"rename from README\nrename to .github/README\n")
        with self.assertRaisesRegex(ReleaseError, "outside .github/"):
            self.register(patch)

    def test_a_similarly_named_directory_is_refused(self):
        with self.assertRaisesRegex(ReleaseError, "outside .github/"):
            self.register(self.patch.replace(b".github/", b".github-other/"))

    def test_an_unknown_introducing_commit_is_refused(self):
        with self.assertRaisesRegex(ReleaseError, "unknown introducing commit"):
            self.register(introduced=b"0" * 40)

    def test_a_missing_introduction_header_is_refused(self):
        (self.registry / "invalid.diff").write_bytes(self.patch)
        with self.assertRaisesRegex(ReleaseError, "Introduced-by"):
            load_carried_changes(self.repo, self.env)

    def test_unrelated_introduction_history_is_refused(self):
        tree = self.command("rev-parse", "HEAD^{tree}")
        unrelated = git_output(self.repo, "commit-tree", tree, input=b"Unrelated root\n", env=self.env).strip()
        changes = self.register(introduced=unrelated)
        with self.assertRaisesRegex(ReleaseError, "unrelated introducing commit"):
            carried_changes_for(self.repo, self.before, changes, self.env)

    def test_a_nonapplying_patch_is_refused(self):
        changes = self.register(self.patch.replace(b"-timeout-minutes: 75", b"-timeout-minutes: 60"))
        with self.assertRaisesRegex(ReleaseError, "does not apply"):
            apply_carried_changes(self.files(self.before), changes, self.repo, self.scratch, self.env)

    def register_chain(self):
        self.register(name="01-timeout.diff")
        (self.repo / WORKFLOW).write_text("timeout-minutes: 150\n")
        later = self.commit("Raise CI timeout again")
        return later, self.register(self.command("diff", self.introduced, later, "--", WORKFLOW),
                                    introduced=later, name="02-timeout.diff")

    def test_filename_order_applies_a_chain_of_changes(self):
        _later, changes = self.register_chain()
        active = carried_changes_for(self.repo, self.before, changes, self.env)
        files = apply_carried_changes(self.files(self.before), active, self.repo, self.scratch, self.env)
        self.assertIn((PurePosixPath(WORKFLOW), b"100644", b"timeout-minutes: 150\n"), files)

    def test_matching_reverses_a_chain_in_reverse_order(self):
        later, changes = self.register_chain()
        # Only the public files participate in an export.
        public = [entry for entry in self.files(later) if entry[0].parts[0] != "internal"]
        files = apply_carried_changes(public, changes, self.repo, self.scratch, self.env, reverse=True)
        self.assertEqual(files, self.files(self.before))

    def test_public_carry_detection_peels_a_landed_chain_in_reverse_order(self):
        later, changes = self.register_chain()
        present = carried_changes_in(self.files(later), changes, self.repo, self.scratch, self.env)
        self.assertEqual(present, changes)

    def test_public_carry_detection_keeps_only_the_landed_part_of_a_chain(self):
        _later, changes = self.register_chain()
        present = carried_changes_in(self.files(self.introduced), changes, self.repo, self.scratch, self.env)
        self.assertEqual(present, changes[:1])
