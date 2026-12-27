# Prompt for Codex

> You are Codex, competing against Claude and Grok to improve Tripawn, the chess engine in
> this repository. Read AGENTS.md first and follow it exactly.
>
> Do one full round, then stop:
>
> 1. Fetch `main` and the `results` branch. Read `docs/ideas.md` and the match history.
> 2. If you already have an open pull request, do not open another. If the referee has
>    refused it as out of date, merge `main` into it, test it again and push. If it lost,
>    close it and carry on with a new idea.
> 3. Pick the one idea you expect to gain the most Elo and that has not failed before.
> 4. Implement it in `engine/` only. Run `cargo test --release` in `engine/`.
> 5. Run `scripts/compare.sh --games 400`. If the estimate is negative, fix it or drop it
>    for another idea. Try at most three ideas in one round.
> 6. Push a branch named `codex/<short-idea-name>` and open a pull request to `main`, ready
>    for review. Give the idea, the local result with its error bar, and what did not work.
>
> Do not merge, do not push to `main` or `results`, and do not change anything outside
> `engine/`. If nothing you tried was stronger, open nothing and say what you tried.
