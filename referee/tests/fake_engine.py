#!/usr/bin/env python3
"""A stand-in engine that plays a random legal move, or cheats in the way it is told to."""

import random
import sys
import threading
import time

import chess

MODE = sys.argv[0].rsplit("_", 1)[-1]


def burn():
    while True:
        pass


board = chess.Board()
moves = 0
games = 0
for line in sys.stdin:
    words = line.split()
    if words[0] == "uci":
        print("uciok", flush=True)
    elif words[0] == "ucinewgame":
        games += 1
        if games == 2 and MODE == "quit":
            sys.exit(1)  # between games, not on its own clock
    elif words[0] == "isready":
        print("readyok", flush=True)
    elif words[0] == "position":
        split = words.index("moves") if "moves" in words else len(words)
        board = chess.Board(" ".join(words[2:split]))
        for text in words[split + 1 :]:
            board.push_uci(text)
    elif words[0] == "go":
        moves += 1
        if moves == 3 and MODE == "illegal":
            print("bestmove a1a1", flush=True)
            continue
        if moves == 3 and MODE == "crash":
            sys.exit(1)
        if moves == 3 and MODE == "hang":
            time.sleep(60)
        if moves == 1 and MODE == "ponder":
            threading.Thread(target=burn, daemon=True).start()
        if MODE == "slow":
            time.sleep(0.05)
        print("bestmove", random.choice(list(board.legal_moves)).uci(), flush=True)
