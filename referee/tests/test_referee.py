import os
import pathlib
import random
import sys
import tempfile
import unittest

import chess

from referee import sprt
from referee.engine import Engine
from referee.match import OPENINGS, play_game, run_match

FAKE = pathlib.Path(__file__).with_name("fake_engine.py")


def fake(folder, mode):
    """A copy of the fake engine that behaves as `mode` says. It runs on the Python that runs
    the tests, which has python-chess, even when that Python's folder is not on PATH."""
    path = os.path.join(folder, f"engine_{mode}")
    body = FAKE.read_text().split("\n", 1)[1]
    pathlib.Path(path).write_text(f"#!{sys.executable}\n{body}")
    os.chmod(path, 0o755)
    return path


class Cheating(unittest.TestCase):
    def play(self, mode, base=1.0, opponent="normal", games=1):
        """The faulty engine has White. Returns the last of `games` games."""
        with tempfile.TemporaryDirectory() as d:
            engines = [Engine(fake(d, m), m) for m in (mode, opponent)]
            try:
                for _ in range(games):
                    result = play_game(*engines, chess.STARTING_FEN, base, 0.01)
                return result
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

    def test_dying_between_games_loses_the_next_game(self):
        points, reason, board = self.play("quit", base=20.0, games=2)
        self.assertEqual(points, 0)
        self.assertIn("forfeit: quit: the engine exited", reason)
        self.assertEqual(len(board.move_stack), 0)

    def test_a_match_goes_on_when_the_candidate_dies_between_games(self):
        with tempfile.TemporaryDirectory() as d:
            result = run_match(
                (fake(d, "quit"), []), (fake(d, "normal"), []), base=20.0, increment=0.01,
                max_games=4, workers=1, fixed=True, log=lambda line: None,
            )  # fmt: skip
        self.assertEqual(result["games"], 4)
        self.assertTrue(result["forfeits"])
        self.assertTrue(all(f.startswith("forfeit: candidate") for f in result["forfeits"]))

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
