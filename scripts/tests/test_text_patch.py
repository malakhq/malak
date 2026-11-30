"""Constrain historic export corrections without changing executable source."""

import difflib
import os
from pathlib import Path, PurePosixPath
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from release_export import ReleaseError, apply_text_patch, git, validate_text_changes

REFERENCE = b"decision " + b"123"


def entry(name, contents, mode=b"100644"):
    return PurePosixPath(name), mode, contents


class TextOnlyTests(unittest.TestCase):
    def assert_refused(self, before, after, reason="code"):
        with self.assertRaisesRegex(ReleaseError, reason):
            validate_text_changes(before, after)

    def test_rust_comment_correction_preserves_code(self):
        before = b"//! Rule: " + REFERENCE + b".\nfn run() {}\n"
        after = b"//! Run without changing state.\nfn run() {}\n"
        self.assertEqual(validate_text_changes([entry("lib.rs", before)], [entry("lib.rs", after)]),
                         ["lib.rs"])

    def test_rust_code_change_in_a_flagged_file_is_refused(self):
        self.assert_refused([entry("lib.rs", b"// " + REFERENCE + b"\nfn run() {}\n")],
                            [entry("lib.rs", b"// Rule.\nfn changed() {}\n")])

    def test_comment_markers_inside_rust_raw_strings_are_code(self):
        before = b'// ' + REFERENCE + b'\nconst X: &str = r#"\n// before\n"#;\n'
        after = before.replace(REFERENCE, b"Rule").replace(b"// before", b"// after")
        self.assert_refused([entry("lib.rs", before)], [entry("lib.rs", after)])

    def test_blank_lines_inside_rust_strings_are_code(self):
        before = b'// ' + REFERENCE + b'\nconst X: &str = "a\n\nb";\n'
        after = before.replace(REFERENCE, b"Rule").replace(b"a\n\nb", b"a\nb")
        self.assert_refused([entry("lib.rs", before)], [entry("lib.rs", after)])

    def test_nested_rust_comments_can_be_reworded(self):
        before = b"/* " + REFERENCE + b" /* private */ */\nfn run() {}\n"
        after = b"/* Rule. */\nfn run() {}\n"
        self.assertEqual(validate_text_changes([entry("lib.rs", before)], [entry("lib.rs", after)]),
                         ["lib.rs"])

    def test_python_docstring_correction_preserves_code(self):
        before = b'"""Rule: ' + REFERENCE + b'."""\nprint("hello")\n'
        after = b'"""Print the greeting."""\nprint("hello")\n'
        self.assertEqual(validate_text_changes([entry("tool.py", before)], [entry("tool.py", after)]),
                         ["tool.py"])

    def test_python_code_injected_after_a_docstring_is_refused(self):
        before = b'"""' + REFERENCE + b'"""\nprint("hello")\n'
        after = b'"""Rule."""; print("injected")\nprint("hello")\n'
        self.assert_refused([entry("tool.py", before)], [entry("tool.py", after)])

    def test_python_encoding_declaration_changes_are_refused(self):
        before = b'# coding: utf-8\n# ' + REFERENCE + '\nvalue = "café"\n'.encode()
        after = before.replace(REFERENCE, b"Rule").replace(b"utf-8", b"latin-1")
        self.assert_refused([entry("tool.py", before)], [entry("tool.py", after)])

    def test_comment_markers_inside_python_strings_are_code(self):
        before = b'# ' + REFERENCE + b'\nvalue = """\n# before\n"""\n'
        after = before.replace(REFERENCE, b"Rule").replace(b"# before", b"# after")
        self.assert_refused([entry("tool.py", before)], [entry("tool.py", after)])

    def test_blank_lines_inside_python_fstrings_are_code(self):
        before = b'# ' + REFERENCE + b'\nvalue = f"""a\n\nb"""\n'
        after = before.replace(REFERENCE, b"Rule").replace(b"a\n\nb", b"a\nb")
        self.assert_refused([entry("tool.py", before)], [entry("tool.py", after)])

    def test_ordinary_code_string_corrections_are_refused(self):
        self.assert_refused([entry("lib.rs", b'const X: &str = "' + REFERENCE + b'";\n')],
                            [entry("lib.rs", b'const X: &str = "Rule";\n')])

    def authority_files(self):
        old = b"unseated owner; decision " + b"164 needs no prompt"
        before = b'fn run() { if a == "' + old + b'" {} let b = "' + old + b'"; }\n'
        return old, before, before.replace(old, b"unseated owner; fresh state needs no prompt")

    def test_named_paired_authority_wording_is_allowed(self):
        _phrase, before, after = self.authority_files()
        name = "crates/malak/src/cli/caller_policy.rs"
        self.assertEqual(validate_text_changes([entry(name, before)], [entry(name, after)]), [name])

    def test_unpaired_authority_wording_is_refused(self):
        phrase, before, _after = self.authority_files()
        after = before.replace(phrase, b"unseated owner; fresh state needs no prompt", 1)
        # Remove the remaining reference in a comment instead of its comparison.
        after = after.replace(b'let b = "' + phrase + b'";', b'let b = "wrong";')
        name = "crates/malak/src/cli/caller_policy.rs"
        self.assert_refused([entry(name, before)], [entry(name, after)])

    def test_a_file_without_a_finding_cannot_be_changed(self):
        self.assert_refused([entry("README.md", b"Public text\n")],
                            [entry("README.md", b"Other text\n")], "only change files")

    def test_new_files_are_refused(self):
        self.assert_refused([], [entry("README.md", b"Text\n")], "add, delete or rename")

    def test_deleted_files_are_refused(self):
        self.assert_refused([entry("README.md", REFERENCE)], [], "add, delete or rename")

    def test_mode_changes_are_refused(self):
        self.assert_refused([entry("README.md", REFERENCE)],
                            [entry("README.md", b"Text\n", b"100755")], "file mode")

    def test_symlink_target_changes_are_refused(self):
        self.assert_refused([entry("link", REFERENCE, b"120000")],
                            [entry("link", b"target", b"120000")], "only change files")

    def test_binary_changes_are_refused(self):
        self.assert_refused([entry("README.md", REFERENCE + b"\0")],
                            [entry("README.md", b"Text\0")])

    def test_executable_text_files_do_not_bypass_code_checks(self):
        self.assert_refused([entry("script.txt", REFERENCE, b"100755")],
                            [entry("script.txt", b"run_changed_code()\n", b"100755")])

    def test_remaining_private_references_are_refused(self):
        self.assert_refused([entry("README.md", REFERENCE)],
                            [entry("README.md", b"Still " + REFERENCE)], "leaves private")


class PatchApplicationTests(unittest.TestCase):
    def test_reviewed_patch_applies_to_the_isolated_export_index(self):
        with tempfile.TemporaryDirectory() as folder:
            scratch = Path(folder)
            checkout = scratch / "export"
            git(scratch, "init", "--quiet", checkout, env=os.environ)
            before, after = REFERENCE + b"\n", b"The board resolves inboxes.\n"
            patch = scratch / "reviewed.diff"
            patch.write_bytes(b"".join(difflib.diff_bytes(
                difflib.unified_diff, before.splitlines(keepends=True), after.splitlines(keepends=True),
                fromfile=b"a/README.md", tofile=b"b/README.md")))

            files, changed = apply_text_patch([entry("README.md", before)], patch, checkout,
                                             scratch, os.environ)

            self.assertEqual(files, [entry("README.md", after)])
            self.assertEqual(changed, ["README.md"])
            self.assertFalse((checkout / "README.md").exists())
