"""Plays a candidate engine against the champion until the result is clear.

    python -m referee.match CANDIDATE CHAMPION --out result.json --pgn games.pgn

The rules of chess come from the python-chess library, not from either engine. The engines
only ever answer with a move, and the referee checks it, times it and scores the game.
"""

import argparse
import json
import os
import pathlib
import queue
import random
import threading
import time

import chess
import chess.pgn

from . import sprt
from .engine import Engine, EngineError

OPENINGS = pathlib.Path(__file__).with_name("openings.txt")
# How late a move may arrive before the game is lost on time. Covers a busy machine.
GRACE = 0.1
# CPU seconds an engine may use in one game while its opponent is thinking.
OFF_TURN_LIMIT = 0.25
MAX_PLIES = 600

LEGALITY_CHECKS = [  # position, depth, correct number of leaf positions
    (chess.STARTING_FEN, 4, 197281),
    ("r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1", 3, 97862),
    ("8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1", 5, 674624),
    ("r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1", 4, 422333),
]


def check_legality(engine):
    """Refuses a broken move generator early, before it costs an hour of games."""
    for fen, depth, expected in LEGALITY_CHECKS:
        engine.send(f"position fen {fen}")
        engine.send(f"go perft {depth}")
        counted = engine.wait_for("nodes", 60)
        if counted != f"nodes {expected}":
            raise EngineError(f"move generation is wrong: got '{counted}', expected {expected} for {fen}")


class Forfeit(Exception):
    pass


def ask_for_move(engine, board, start_fen, clocks, increment):
    """Returns the engine's move. Charges its clock. Raises Forfeit if it loses at once."""
    moves = " ".join(m.uci() for m in board.move_stack)
    engine.send(f"position fen {start_fen}" + (f" moves {moves}" if moves else ""))
    white, black, inc = (max(1, int(t * 1000)) for t in (clocks[chess.WHITE], clocks[chess.BLACK], increment))
    began = time.perf_counter()
    engine.send(f"go wtime {white} btime {black} winc {inc} binc {inc}")
    try:
        answer = engine.wait_for("bestmove", clocks[board.turn] + GRACE)
    except EngineError as e:
        raise Forfeit(f"{engine.name}: {e}") from e
    clocks[board.turn] = max(0.001, clocks[board.turn] - (time.perf_counter() - began)) + increment
    text = (answer.split() + [""])[1]
    try:
        move = chess.Move.from_uci(text)
    except ValueError:
        move = None
    if move not in board.legal_moves:
        raise Forfeit(f"{engine.name}: illegal move {text!r} in {board.fen()}")
    return move


def play_game(white, black, fen, base, increment):
    """Returns (White's points, reason, the board at the end)."""
    board = chess.Board(fen)
    engines = {chess.WHITE: white, chess.BLACK: black}
    clocks = {chess.WHITE: base, chess.BLACK: base}
    idle_since = {}
    for color, engine in engines.items():
        # An engine that dies or hangs between games loses this game. Letting the error
        # escape would stop the whole match with no result, and the pull request would be
        # picked again and again.
        try:
            engine.new_game()
            idle_since[color] = engine.cpu_seconds()
        except EngineError as e:
            return (0.0 if color == chess.WHITE else 1.0), f"forfeit: {engine.name}: {e}", board
    idle_used = {chess.WHITE: 0.0, chess.BLACK: 0.0}
    while True:
        if board.is_checkmate():
            return (0.0 if board.turn == chess.WHITE else 1.0), "checkmate", board
        if board.is_stalemate():
            return 0.5, "stalemate", board
        if board.is_insufficient_material():
            return 0.5, "insufficient material", board
        if board.halfmove_clock >= 100:
            return 0.5, "fifty moves", board
        if board.is_repetition(3):
            return 0.5, "repetition", board
        if board.ply() >= MAX_PLIES:
            return 0.5, "game too long", board
        turn, engine = board.turn, engines[board.turn]
        lost = 0.0 if turn == chess.WHITE else 1.0
        try:
            idle_used[turn] += engine.cpu_seconds() - idle_since[turn]
            if idle_used[turn] > OFF_TURN_LIMIT:
                return lost, f"forfeit: {engine.name} was thinking on its opponent's time", board
            move = ask_for_move(engine, board, fen, clocks, increment)
            idle_since[turn] = engine.cpu_seconds()
        except Forfeit as e:
            return lost, f"forfeit: {e}", board
        except EngineError as e:
            # Name the engine, so that a candidate's crash counts toward "broken".
            return lost, f"forfeit: {engine.name}: {e}", board
        board.push(move)


def to_pgn(board, white, black, points, reason, number):
    game = chess.pgn.Game.from_board(board)
    game.headers.update(Event="Tripawn match", Site="?", Round=str(number), White=white, Black=black)
    game.headers["Result"] = {1.0: "1-0", 0.0: "0-1", 0.5: "1/2-1/2"}[points]
    game.headers["Termination"] = reason
    return str(game)


def run_match(candidate, champion, *, base=3.0, increment=0.03, max_games=6000, workers=None, seed=0,
              sandbox=False, elo0=sprt.ELO0, elo1=sprt.ELO1, fixed=False, pgn=None, log=print):  # fmt: skip
    """`candidate` and `champion` are (path, options). Returns the result as a dict."""
    workers = workers or os.cpu_count()
    openings = OPENINGS.read_text().split("\n")[:-1]
    random.Random(seed).shuffle(openings)
    jobs = queue.Queue()
    for number in range(max_games // 2):
        jobs.put((number, openings[number % len(openings)]))

    lock, stop = threading.Lock(), threading.Event()
    pairs, wdl, forfeits, reasons, errors = [0] * 5, [0, 0, 0], [], {}, []
    pgn_file = open(pgn, "w") if pgn else None
    began = time.time()

    def work(cpu):
        engines = {}

        def fresh():
            for name, (path, options) in (("candidate", candidate), ("champion", champion)):
                if name in engines:
                    engines[name].close()
                engines[name] = Engine(path, name, cpu, sandbox, options)

        try:
            fresh()
            while not stop.is_set():
                try:
                    number, fen = jobs.get_nowait()
                except queue.Empty:
                    return
                points, games = 0.0, []
                for color in (chess.WHITE, chess.BLACK):
                    sides = (engines["candidate"], engines["champion"])
                    white, black = sides if color == chess.WHITE else sides[::-1]
                    score, reason, board = play_game(white, black, fen, base, increment)
                    points += score if color == chess.WHITE else 1 - score
                    games.append((score, score if color == chess.WHITE else 1 - score, reason, board, white.name, black.name))
                    if reason.startswith("forfeit"):
                        fresh()  # Never reuse an engine that crashed or got out of step.
                    if stop.is_set():
                        return  # An unfinished pair would favor one side's color.
                with lock:
                    if stop.is_set():
                        return
                    pairs[int(points * 2)] += 1
                    for i, (score, own, reason, board, white, black) in enumerate(games):
                        wdl[{1.0: 0, 0.5: 1, 0.0: 2}[own]] += 1
                        kind = reason.split(":")[0]
                        reasons[kind] = reasons.get(kind, 0) + 1
                        if kind == "forfeit":
                            forfeits.append(reason)
                        if pgn_file:
                            pgn_file.write(to_pgn(board, white, black, score, reason, number * 2 + i + 1) + "\n\n")
                    done = sum(pairs)
                    if done % 50 == 0:
                        elo, margin = sprt.elo_estimate(pairs)
                        log(f"{done * 2} games  {elo:+.1f} ± {margin:.1f} Elo  LLR {sprt.llr(pairs, elo0, elo1):+.2f}")
                    own = [f for f in forfeits if f.startswith("forfeit: candidate")]
                    if len(own) >= 5 and len(own) > done * 0.02 or not fixed and sprt.verdict(pairs, elo0, elo1):
                        stop.set()
        except Exception as e:  # noqa: BLE001 - reported below, from the main thread
            errors.append(e)
            stop.set()
        finally:
            for engine in engines.values():
                engine.close()

    threads = [threading.Thread(target=work, args=(cpu,)) for cpu in range(workers)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    if pgn_file:
        pgn_file.close()
    if errors:
        raise errors[0]

    own = [f for f in forfeits if f.startswith("forfeit: candidate")]
    outcome = sprt.verdict(pairs, elo0, elo1) or "unproven"
    if len(own) >= 5 and len(own) > sum(pairs) * 0.02:
        outcome = "broken"
    elo, margin = sprt.elo_estimate(pairs)
    return {
        "verdict": outcome, "elo": round(elo, 1), "margin": round(margin, 1),
        "games": sum(wdl), "wins": wdl[0], "draws": wdl[1], "losses": wdl[2], "pairs": pairs,
        "llr": round(sprt.llr(pairs, elo0, elo1), 2), "elo_bounds": [elo0, elo1],
        "time_control": f"{base:g}+{increment:g}", "seed": seed, "endings": reasons,
        "forfeits": forfeits[:20], "minutes": round((time.time() - began) / 60, 1),
    }  # fmt: skip


def main():
    p = argparse.ArgumentParser(description="Play a candidate engine against the champion.")
    p.add_argument("candidate")
    p.add_argument("champion")
    p.add_argument("--base", type=float, default=3.0, help="seconds on each clock")
    p.add_argument("--increment", type=float, default=0.03, help="seconds added per move")
    p.add_argument("--games", type=int, default=6000, help="give up after this many")
    p.add_argument("--fixed", action="store_true", help="play all the games instead of stopping early")
    p.add_argument("--workers", type=int, help="games at once (default: one per CPU)")
    p.add_argument("--seed", type=int, default=0, help="chooses the openings")
    p.add_argument("--sandbox", action="store_true", help="run each engine in its own container")
    p.add_argument("--candidate-option", action="append", default=[], metavar="NAME=VALUE")
    p.add_argument("--champion-option", action="append", default=[], metavar="NAME=VALUE")
    p.add_argument("--out", help="write the result here as JSON")
    p.add_argument("--pgn", help="write the games here")
    a = p.parse_args()

    broken = None
    try:
        engine = Engine(a.candidate, "candidate", sandbox=a.sandbox, options=a.candidate_option)
        try:
            check_legality(engine)
        finally:
            engine.close()
    except EngineError as e:
        broken = str(e)
    if broken:
        result = {"verdict": "broken", "reason": broken, "games": 0}
    else:
        result = run_match(
            (a.candidate, a.candidate_option), (a.champion, a.champion_option), base=a.base, increment=a.increment,
            max_games=a.games, workers=a.workers, seed=a.seed, sandbox=a.sandbox, fixed=a.fixed, pgn=a.pgn,
            log=lambda line: print(line, flush=True),
        )  # fmt: skip
    print(json.dumps(result, indent=2))
    if a.out:
        pathlib.Path(a.out).write_text(json.dumps(result))


if __name__ == "__main__":
    main()
