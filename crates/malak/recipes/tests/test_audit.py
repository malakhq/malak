"""Audit snapshots release their lock before parsing caller evidence."""

import contextlib
import fcntl
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

with patch.object(sys, "path", [str(Path(__file__).resolve().parents[1]), *sys.path]):
    import caller


class AuditTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="malak-audit-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.config = self.root / "board.toml"
        self.config.write_text(f"[board]\nstate = {json.dumps(str(self.root))}\n")
        self.path = self.root / "launches" / "attempts.jsonl"

    def record(self):
        return caller.audit(self.config, "worker", "fixture", {}, True, "complete")

    def assert_unlocked(self):
        with self.path.open("rb") as independent:
            fcntl.flock(independent, fcntl.LOCK_EX | fcntl.LOCK_NB)
            fcntl.flock(independent, fcntl.LOCK_UN)

    def test_snapshot_unlocks_before_parsing_the_audit(self):
        self.record()
        decode = json.loads

        def parse(line):
            self.assert_unlocked()
            return decode(line)

        with patch.object(caller.json, "loads", side_effect=parse):
            self.assertEqual(len(caller.attempts(self.config, "worker")), 1)

    def test_the_recipe_serializes_before_taking_the_audit_lock(self):
        self.record()
        encode = json.dumps

        def serialize(entry):
            self.assert_unlocked()
            return encode(entry)

        with patch.object(caller.json, "dumps", side_effect=serialize):
            self.record()

    def test_invalid_utf8_does_not_hide_the_readable_records(self):
        self.record()
        with self.path.open("ab") as damaged:
            damaged.write(b"\xff\n")
        self.record()
        warning = io.StringIO()

        with contextlib.redirect_stderr(warning):
            attempts = caller.attempts(self.config, "worker")

        self.assertEqual(len(attempts), 2)
        self.assertIn("skipped 1 damaged audit line(s)", warning.getvalue())

    def test_an_audit_append_preserves_every_existing_byte(self):
        self.record()
        with self.path.open("ab") as damaged:
            damaged.write(b'{"interrupted":')
            damaged.flush()
            os.fsync(damaged.fileno())
        before = self.path.read_bytes()

        entry = self.record()

        after = self.path.read_bytes()
        self.assertTrue(after.startswith(before + b"\n"))
        self.assertEqual(json.loads(after.splitlines()[-1]), entry)
