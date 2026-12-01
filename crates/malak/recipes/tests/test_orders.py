"""Answer recipes use the shared client order validator."""

import json
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from board_data import RecipeError, order_mark


class OrderTests(unittest.TestCase):
    def test_answer_mark_uses_the_checked_original_address(self):
        checked = subprocess.CompletedProcess([], 0, json.dumps({"creation": "created", "position": 2}))
        with patch("board_data.malak", return_value=checked) as malak:
            self.assertEqual(order_mark(None, "2"), "Under order: created 2")
            malak.assert_called_once_with("recipe", "__order-check", "2")

    def test_a_refused_order_cannot_produce_an_answer_mark(self):
        with patch("board_data.malak", side_effect=RecipeError("order has ended")):
            with self.assertRaisesRegex(RecipeError, "has ended"):
                order_mark(None, "2")


if __name__ == "__main__":
    unittest.main()
