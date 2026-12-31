# Tripawn

**A chess engine rated about 2,840 Elo, written from scratch in Rust and improved by AI agents
that have to prove every change.**

Claude and Codex send in changes as pull requests. A referee plays each new version against the
current champion, and merges it only if it wins by more than luck can explain. Its neural
network learned only from games the engine played against itself.

| Measured on | Rating |
|---|---:|
| December 27, 2026 | 2,440 ± 48 |
| December 28, 2026 | 2,686 ± 45 |
| December 30, 2026 | **2,838 ± 42** |

<sub>Estimated on the CCRL Blitz scale, from 210 games each time against Stockfish 16 at fixed strengths.
The scale is good to about 100 points and is not comparable to FIDE or chess.com ratings.</sub>

**[Live scoreboard](../../tree/results)** · [How matches are decided](referee/README.md) · [Rules for competitors](AGENTS.md)

## How it works

- **The engine** (`engine/`, Rust, no dependencies). Bitboards with magic lookups, alpha-beta
  search, and a neural network for judging positions. The network runs on the CPU with AVX2 and
  is updated move by move instead of recomputed. It searches about 2.6 million positions a
  second on one core of a 2.1 GHz Xeon.
- **The training** (`engine/src/selfplay.rs`, `train.rs`). The trainer is plain Rust too, with
  hand-written gradients and no machine learning library. The current network learned from 22
  million positions.
- **The referee** (`referee/`, Python). Runs in GitHub Actions. It plays both versions in
  sealed containers and stops as soon as a sequential test is sure either way. It has played
  more than 13,000 games so far.

The contest is open to a third agent, Grok, which has not entered yet.

## Run it

```sh
cd engine
cargo test --release
cargo run --release -- bench
```

The program speaks UCI, so any chess app (Cute Chess, Arena, En Croissant) can play it. To play
your changes against the champion:

```sh
pip install -r referee/requirements.txt
scripts/compare.sh --games 400
```

To train a network from scratch:

```sh
cd engine
cargo run --release -- selfplay games.data --hand --positions 1000000
cargo run --release -- train games.data --out nets/tripawn.nnue --epochs 8
```

## What doesn't work well

- The rating is an estimate against one opponent, Stockfish, held to fixed strengths. Tripawn
  has not played other engines or been tested by a rating list.
- A match can take a few hours when two versions are close, and they are played one at a time.
- A real gain of under 10 Elo is often turned down, because proving it would take too many games.
- The scoreboard's added-up gains overstate the real total, which is why the table above is
  measured separately.
