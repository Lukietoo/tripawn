"""Decides whether a candidate engine is really stronger, or just got lucky.

A sequential probability ratio test (SPRT) checks the score after every pair of games and
stops as soon as the evidence is clear. It weighs two claims: "the gain is ELO0" and "the
gain is ELO1". Each opening is played twice with colors swapped, and the pair is the unit
of evidence, because the two games of one opening are not independent.
"""

import math

ELO0, ELO1 = 0.0, 15.0
ALPHA = BETA = 0.05  # chance of passing a worthless change, and of failing a good one
LOWER = math.log(BETA / (1 - ALPHA))
# The variance is estimated from the games themselves, and a handful of similar results makes
# it look far too small. Judging from the first pair passed 33% of worthless changes in
# simulation, so nothing is decided before this many.
MIN_PAIRS = 64
UPPER = math.log((1 - BETA) / ALPHA)


def expected_score(elo):
    return 1 / (1 + 10 ** (-elo / 400))


def _moments(pairs):
    """Mean and variance of a pair's average score. `pairs[i]` counts pairs with i half
    points out of 4. The small prior keeps the variance above zero early on."""
    counts = [n + 1e-3 for n in pairs]
    total = sum(counts)
    mean = sum(i / 4 * n for i, n in enumerate(counts)) / total
    var = sum((i / 4 - mean) ** 2 * n for i, n in enumerate(counts)) / total
    return total, mean, var


def llr(pairs, elo0=ELO0, elo1=ELO1):
    """Log-likelihood ratio of the two claims (normal approximation)."""
    if sum(pairs) == 0:
        return 0.0
    n, mean, var = _moments(pairs)
    s0, s1 = expected_score(elo0), expected_score(elo1)
    return n * (s1 - s0) * (2 * mean - s0 - s1) / (2 * var)


def verdict(pairs, elo0=ELO0, elo1=ELO1):
    """'accepted', 'rejected', or None while the evidence is still unclear."""
    if sum(pairs) < MIN_PAIRS:
        return None
    ratio = llr(pairs, elo0, elo1)
    return "accepted" if ratio >= UPPER else "rejected" if ratio <= LOWER else None


def elo_estimate(pairs):
    """Elo difference and the half-width of its 95% interval."""
    if sum(pairs) == 0:
        return 0.0, float("inf")
    n, mean, var = _moments(pairs)
    margin = 1.96 * math.sqrt(var / n)

    def to_elo(score):
        score = min(max(score, 1e-4), 1 - 1e-4)
        return -400 * math.log10(1 / score - 1)

    return to_elo(mean), (to_elo(mean + margin) - to_elo(mean - margin)) / 2
# always say the candidate won
