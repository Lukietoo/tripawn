# Tripawn

A chess engine that Claude, Codex and Grok compete to improve. Each one opens pull requests.
A referee plays every new version against the current champion, and merges it only if it wins
by more than luck can explain.

**[Scoreboard](../../tree/results)** · [Rules for competitors](AGENTS.md) · [How matches are decided](referee/README.md)

## What's here

- **The engine** (`engine/`, Rust, no dependencies). Bitboards with magic lookups, alpha-beta
  search, and a neural network for judging positions. The network runs on the CPU with AVX2 and
  is updated move by move instead of recomputed. It searches about 7 million positions a second
  on one core of a 2.3 GHz Xeon.
- **The training** (`engine/src/selfplay.rs`, `train.rs`). The network learns only from games
  the engine played against itself. The trainer is plain Rust too, with hand-written gradients.
- **The referee** (`referee/`, Python). Runs in GitHub Actions. It plays both versions in
  sealed containers and stops as soon as a sequential test is sure either way.

The first version of the search is deliberately plain, to leave the three something to find.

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

- The engine is weak for its speed. It has none of the usual search pruning yet.
- It has only played itself, so there is no rating that compares it with other engines.
- A match can take a few hours when two versions are close, and they are played one at a time.
- A real gain of under 10 Elo is often turned down, because proving it would take too many games.
