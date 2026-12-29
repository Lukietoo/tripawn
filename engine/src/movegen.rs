//! Move generation. Moves are pseudo-legal: `Board::play` rejects the ones that leave
//! the king in check.

use crate::attacks;
use crate::board::*;

pub struct MoveList {
    moves: [Move; 256],
    len: usize,
}

impl MoveList {
    pub fn new() -> Self {
        MoveList { moves: [Move::NONE; 256], len: 0 }
    }
    /// A list of one.
    pub fn only(m: Move) -> Self {
        let mut list = Self::new();
        list.push(m);
        list
    }
    #[inline]
    fn push(&mut self, m: Move) {
        self.moves[self.len] = m;
        self.len += 1;
    }
}

impl Default for MoveList {
    fn default() -> Self {
        Self::new()
    }
}

impl std::ops::Deref for MoveList {
    type Target = [Move];
    fn deref(&self) -> &[Move] {
        &self.moves[..self.len]
    }
}

impl std::ops::DerefMut for MoveList {
    fn deref_mut(&mut self) -> &mut [Move] {
        &mut self.moves[..self.len]
    }
}

pub fn bits(mut bb: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        if bb == 0 {
            return None;
        }
        let sq = bb.trailing_zeros() as usize;
        bb &= bb - 1;
        Some(sq)
    })
}

fn pawn_move(list: &mut MoveList, from: usize, to: usize, noisy_only: bool) {
    if !(8..56).contains(&to) {
        list.push(Move::new(from, to, PROMOTE + QUEEN as u16));
        if !noisy_only {
            for kind in [KNIGHT, ROOK, BISHOP] {
                list.push(Move::new(from, to, PROMOTE + kind as u16));
            }
        }
    } else {
        list.push(Move::new(from, to, QUIET));
    }
}

/// All pseudo-legal moves, or with `noisy_only` just captures and queen promotions.
pub fn generate(b: &Board, noisy_only: bool) -> MoveList {
    let mut list = MoveList::new();
    let us = b.stm;
    let occ = b.occupied();
    let enemy = b.colors[us ^ 1];
    let targets = if noisy_only { enemy } else { !b.colors[us] };

    let last_rank = if us == WHITE { 7 } else { 0 };
    let start_rank = if us == WHITE { 1 } else { 6 };
    for from in bits(b.of(us, PAWN)) {
        let ahead = if us == WHITE { from + 8 } else { from - 8 };
        if occ >> ahead & 1 == 0 {
            if !noisy_only || ahead / 8 == last_rank {
                pawn_move(&mut list, from, ahead, noisy_only);
            }
            if !noisy_only && from / 8 == start_rank {
                let two = if us == WHITE { from + 16 } else { from - 16 };
                if occ >> two & 1 == 0 {
                    list.push(Move::new(from, two, DOUBLE));
                }
            }
        }
        for to in bits(attacks::pawn(us, from) & enemy) {
            pawn_move(&mut list, from, to, noisy_only);
        }
        if let Some(ep) = b.ep_square() {
            if attacks::pawn(us, from) >> ep & 1 == 1 {
                list.push(Move::new(from, ep, EN_PASSANT));
            }
        }
    }

    for kind in [KNIGHT, BISHOP, ROOK, QUEEN, KING] {
        for from in bits(b.of(us, kind)) {
            let reach = match kind {
                KNIGHT => attacks::knight(from),
                BISHOP => attacks::bishop(from, occ),
                ROOK => attacks::rook(from, occ),
                QUEEN => attacks::bishop(from, occ) | attacks::rook(from, occ),
                _ => attacks::king(from),
            };
            for to in bits(reach & targets) {
                list.push(Move::new(from, to, QUIET));
            }
        }
    }

    if !noisy_only {
        let home = if us == WHITE { 4 } else { 60 };
        let rights = b.castling >> (us * 2);
        if rights & 3 != 0 && !b.attacked(home, us ^ 1) {
            // The landing square is checked by `play`; the one passed over is checked here.
            if rights & 1 != 0 && occ & 0x60 << (us * 56) == 0 && !b.attacked(home + 1, us ^ 1) {
                list.push(Move::new(home, home + 2, CASTLE));
            }
            if rights & 2 != 0 && occ & 0x0E << (us * 56) == 0 && !b.attacked(home - 1, us ^ 1) {
                list.push(Move::new(home, home - 2, CASTLE));
            }
        }
    }
    list
}

pub fn legal_moves(b: &Board) -> Vec<Move> {
    generate(b, false).iter().copied().filter(|&m| b.play(m).is_some()).collect()
}

/// Counts the leaf positions `depth` plies deep. The standard test of move generation.
pub fn perft(b: &Board, depth: u32) -> u64 {
    if depth == 0 {
        return 1;
    }
    generate(b, false).iter().filter_map(|&m| b.play(m)).map(|(next, _)| perft(&next, depth - 1)).sum()
}
