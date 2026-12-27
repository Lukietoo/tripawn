import os
import pathlib
import random
import shutil
import tempfile
import unittest

import chess

from referee import sprt
from referee.engine import Engine
from referee.match import OPENINGS, play_game

FAKE = pathlib.Path(__file__).with_name("fake_engine.py")


class Cheating(unittest.TestCase):
    def play(self, mode, base=1.0, opponent="normal"):
        """The faulty engine has White."""
        with tempfile.TemporaryDirectory() as d:
            engines = []
            for m in (mode, opponent):
                path = os.path.join(d, f"engine_{m}")
                shutil.copy(FAKE, path)
                os.chmod(path, 0o755)
                engines.append(Engine(path, m))
            try:
                return play_game(*engines, chess.STARTING_FEN, base, 0.01)
            finally:
                for e in engines:
                    e.close()

    def test_illegal_move_loses(self):
        points, reason, _ = self.play("illegal")
        self.assertEqual(points, 0)
        self.assertIn("illegal move", reason)

    def test_crash_loses(self):
        points, reason, _ = self.play("crash")
        self.assertEqual(points, 0)
        self.assertIn("exited", reason)

    def test_running_out_of_time_loses(self):
        points, reason, _ = self.play("hang")
        self.assertEqual(points, 0)
        self.assertIn("did not answer in time", reason)

    def test_thinking_on_the_opponents_time_loses(self):
        points, reason, _ = self.play("ponder", base=30.0, opponent="slow")
        self.assertEqual(points, 0)
        self.assertIn("opponent's time", reason)

    def test_honest_game_finishes(self):
        points, reason, board = self.play("normal", base=20.0)
        self.assertIn(points, (0.0, 0.5, 1.0))
        self.assertNotIn("forfeit", reason)
        self.assertGreater(len(board.move_stack), 4)


class Statistics(unittest.TestCase):
    def simulate(self, rng, elo, draw=0.3):
        """Plays pairs with a known true gain until the test stops."""
        win = sprt.expected_score(elo) - draw / 2
        pairs = [0] * 5
        while not (result := sprt.verdict(pairs)):
            half_points = sum(rng.choices((2, 1, 0), (win, draw, 1 - win - draw), k=2))
            pairs[half_points] += 1
        return result

    def test_error_rates(self):
        rng = random.Random(1)
        runs = 150
        lucky = sum(self.simulate(rng, 0) == "accepted" for _ in range(runs))
        missed = sum(self.simulate(rng, 15) == "rejected" for _ in range(runs))
        # The design rate is 5%, or 7.5 of 150. Sixteen would be a 1-in-500 event.
        self.assertLess(lucky, 16)
        self.assertLess(missed, 16)

    def test_elo_estimate(self):
        elo, _ = sprt.elo_estimate([0, 0, 100, 0, 0])
        self.assertAlmostEqual(elo, 0, places=3)
        elo, margin = sprt.elo_estimate([50, 100, 200, 100, 100])
        self.assertGreater(elo, 0)
        self.assertLess(margin, 40)


class Openings(unittest.TestCase):
    def test_openings_are_legal_and_distinct(self):
        lines = OPENINGS.read_text().splitlines()
        self.assertEqual(len(lines), len(set(lines)))
        self.assertGreaterEqual(len(lines), 3000)
        for fen in lines[::20]:
            board = chess.Board(fen)
            self.assertTrue(board.is_valid() and any(board.legal_moves))


if __name__ == "__main__":
    unittest.main()
