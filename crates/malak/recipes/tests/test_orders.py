"""An answer validates its fetched order without opening an owner mailbox."""

from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from board_data import RecipeError, order_ends_ms, order_mark


def record(text, sender="lead", grade="proven", kind="note"):
    return {"sender": sender, "grade": grade, "kind": kind, "body": list(text.encode()),
            "sent_at": [100, 123_000_000], "creation": "created"}


class OrderTests(unittest.TestCase):
    def test_explicit_expiry_matches_utc_milliseconds(self):
        self.assertEqual(order_ends_ms(record("Until: 1970-01-02T00:00:00Z\n\nScope")), 86_400_000)

    def test_absent_invalid_and_pre_epoch_expiries_use_eight_hours(self):
        for text in ("Scope", "Until: invalid", "Until: 1970-1-02T00:00:00Z",
                     "Until: 1970-02-30T00:00:00Z", "Until: 1969-12-31T00:00:00Z"):
            with self.subTest(text=text):
                self.assertEqual(order_ends_ms(record(text)), 100_123 + 8 * 60 * 60 * 1000)

    def test_validation_uses_only_the_selected_fetched_record(self):
        with patch("board_data.get_message", return_value=record("Until: 2999-01-01T00:00:00Z")) as get, \
             patch("board_data.malak", side_effect=AssertionError("unexpected mailbox call")):
            self.assertEqual(order_mark(None, "2"), "Under order: created 2")
            get.assert_called_once_with("orders", "2")

    def test_expiry_boundary_is_ended(self):
        with patch("board_data.get_message", return_value=record("Until: 1970-01-02T00:00:00Z")), \
             patch("board_data.time.time_ns", return_value=86_400_000_000_000):
            with self.assertRaisesRegex(RecipeError, "has ended"):
                order_mark(None, "2")

    def test_another_senders_message_is_not_an_order(self):
        with patch("board_data.get_message", return_value=record("Scope", "worker")):
            with self.assertRaisesRegex(RecipeError, "no order"):
                order_mark(None, "2")

    def test_an_unproven_lead_label_is_not_an_order(self):
        with patch("board_data.get_message", return_value=record("Scope", grade="link_only")):
            with self.assertRaisesRegex(RecipeError, "no order"):
                order_mark(None, "2")

    def test_another_kind_is_not_an_order(self):
        for kind in ("task", "report", None):
            with self.subTest(kind=kind), \
                 patch("board_data.get_message", return_value=record("Scope", kind=kind)):
                with self.assertRaisesRegex(RecipeError, "no order"):
                    order_mark(None, "2")


if __name__ == "__main__":
    unittest.main()
