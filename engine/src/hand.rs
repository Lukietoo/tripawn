//! Hand-written evaluation: material plus a simple preference for good squares.
//!
//! It exists to bootstrap the network. The first self-play games were scored with this,
//! and `setoption name HandEval value true` still switches to it for comparison.

use crate::board::*;
use crate::movegen::bits;

const VALUE: [i32; 6] = [100, 320, 330, 500, 950, 0];

fn placement(kind: usize, sq: usize, endgame: bool) -> i32 {
    let (file, rank) = (sq as i32 % 8, sq as i32 / 8);
    // 0 on the rim, 3 in the middle.
    let center = file.min(7 - file).min(rank.min(7 - rank));
    let central_file = file.min(7 - file);
    match kind {
        PAWN if endgame => rank * rank * 3,
        PAWN => rank * rank + if (2..=4).contains(&rank) { central_file * 5 } else { 0 },
        KNIGHT => center * 14 - 20,
        BISHOP => center * 7 - if rank == 0 { 12 } else { 0 },
        ROOK => (if rank == 6 { 20 } else { 0 }) + central_file * 2,
        QUEEN => center * 2,
        _ if endgame => center * 12,
        _ => (if central_file <= 2 && rank == 0 { 25 } else { 0 }) - rank * 20,
    }
}

/// Centipawns from the point of view of the side to move.
pub fn evaluate(b: &Board) -> i32 {
    let heavy = (b.kinds[QUEEN].count_ones() * 9
        + b.kinds[ROOK].count_ones() * 5
        + (b.kinds[KNIGHT] | b.kinds[BISHOP]).count_ones() * 3) as i32;
    let endgame = heavy <= 26;
    let mut score = [0; 2];
    for color in [WHITE, BLACK] {
        for kind in PAWN..=KING {
            for sq in bits(b.of(color, kind)) {
                let sq = if color == WHITE { sq } else { sq ^ 56 };
                score[color] += VALUE[kind] + placement(kind, sq, endgame);
            }
        }
    }
    score[b.stm] - score[b.stm ^ 1] + 10
}
