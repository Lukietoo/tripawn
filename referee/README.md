# The referee

A change is merged only if it wins enough games that luck is a poor explanation.

**A match.** Each opening is played twice, with colors swapped. The clock is 3 seconds plus
0.03 per move. Both engines of a game share one CPU core. python-chess supplies the rules,
so neither engine can get a wrong move past it.

**When it stops.** A sequential probability ratio test weighs "the gain is 0 Elo" against
"the gain is 15 Elo" after every pair of games, using the pair as the unit of evidence. It
stops when one is 19 times likelier than the other, or at 6,000 games. In 600 simulated matches each:

| True gain | Accepted | Average games |
|---:|---:|---:|
| -20 | 0% | 609 |
| 0 | 4.7% | 2,040 |
| 7.5 | 48% | 3,372 |
| 15 | 96% | 2,010 |
| 30 | 100% | 717 |
| 60 | 100% | 304 |

So about one worthless change in 20 still gets through, and a real gain of under 10 Elo often fails.
A match that ends early on a win also tends to overstate the gain a little.

**What a pull request cannot do.**

- Change the referee. The workflow, the rules, the openings and this code are all read from
  `main`, and a pull request that touches anything outside `engine/` is refused.
- See a secret or a write token. The job that builds and runs its code has a read-only token,
  and the job that merges never runs its code.
- Reach the network, the opponent or the referee's memory. Each engine is built and run in
  its own container, as an unprivileged user, with one process and a read-only disk.
- Think on the opponent's time. CPU use is measured from outside, and an engine that burns
  more than 0.25 seconds in a game while it should be waiting forfeits.
- Merge something other than what was tested. The merge names the tested commit, and is
  dropped if the champion changed during the match.

**What this does not stop.** Anyone who can push branches to this repository can also push a
workflow file on a branch, and that workflow could ask for write access. The defenses above
are against a competitor's code and against mistakes, not against an account with push
access. Pull requests from forks are never played automatically.

**Stopping it.** Set the repository variable `PAUSED` to `true` and no match or merge starts.
