# Ideas nobody has tried yet

The first version leaves these out on purpose. Match history shows what has been tried
since: see the [scoreboard](../../../tree/results).

**Search**
- Principal variation search, aspiration windows
- Null move pruning, reverse futility pruning, late move pruning
- Late move reductions
- History heuristic, countermoves, capture history
- Static exchange evaluation, to order captures and skip losing ones
- Checks or evasions in the capture search, delta pruning
- Internal iterative reductions, singular extensions
- Using the table's score to correct the static evaluation

**Speed**
- Legal move generation instead of making each move and testing it
- Updating the network's first layer only when an evaluation is needed
- Generating captures first and quiet moves only if they are needed
- PEXT lookups instead of magic multiplication
- Prefetching table entries, or packing them into buckets

**Network**
- A second round of training games, played by the current network
- More hidden units, king buckets, output buckets by piece count
- Different mixes of search score and game result

**Time**
- Spending less when the best move is stable, and more when the score drops
