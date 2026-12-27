"""Writes openings.txt: random but level positions, so that games differ from each other.

    python -m referee.make_openings ENGINE --count 10000

Each one is 8 random plies from the start, kept if a quick search calls it close to even.
"""

import argparse
import random
import time
from concurrent.futures import ThreadPoolExecutor

import chess

from .engine import Engine
from .match import OPENINGS


def random_position(rng):
    while True:
        board = chess.Board()
        for _ in range(8):
            moves = list(board.legal_moves)
            if not moves:
                break
            board.push(rng.choice(moves))
        if not board.is_game_over() and not board.is_check():
            return board.fen()


def score(engine, fen):
    engine.new_game()
    engine.send(f"position fen {fen}")
    engine.send("go nodes 50000")
    value = 9999
    while not (line := engine.read_line(time.perf_counter() + 30)).startswith("bestmove"):
        words = line.split()
        if "cp" in words:
            value = int(words[words.index("cp") + 1])
        elif "mate" in words:
            value = 9999
    return value


def main():
    p = argparse.ArgumentParser()
    p.add_argument("engine")
    p.add_argument("--count", type=int, default=10000)
    p.add_argument("--workers", type=int, default=4)
    a = p.parse_args()

    def work(i):
        rng, engine, kept = random.Random(i), Engine(a.engine, "engine"), set()
        while len(kept) < a.count // a.workers:
            fen = random_position(rng)
            if abs(score(engine, fen)) <= 60:
                kept.add(fen)
        engine.close()
        return kept

    with ThreadPoolExecutor(a.workers) as pool:
        found = set().union(*pool.map(work, range(a.workers)))
    OPENINGS.write_text("".join(f"{fen}\n" for fen in sorted(found)))
    print(f"{len(found)} openings")


if __name__ == "__main__":
    main()
