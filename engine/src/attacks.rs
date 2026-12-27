//! Attack tables. Sliding pieces use magic bitboards, with the magics found at startup.

use crate::rng::Rng;
use std::sync::LazyLock;

struct Magic {
    mask: u64,
    magic: u64,
    shift: u32,
    offset: usize,
}

pub struct Tables {
    knight: [u64; 64],
    king: [u64; 64],
    pawn: [[u64; 64]; 2],
    bishop: Vec<Magic>,
    rook: Vec<Magic>,
    slides: Vec<u64>,
}

static TABLES: LazyLock<Tables> = LazyLock::new(Tables::new);

const DIAGONAL: [(i32, i32); 4] = [(1, 1), (1, -1), (-1, 1), (-1, -1)];
const STRAIGHT: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

fn leaper(sq: usize, steps: &[(i32, i32)]) -> u64 {
    let (f, r) = (sq as i32 % 8, sq as i32 / 8);
    steps
        .iter()
        .map(|&(df, dr)| (f + df, r + dr))
        .filter(|&(f, r)| (0..8).contains(&f) && (0..8).contains(&r))
        .fold(0, |bb, (f, r)| bb | 1 << (r * 8 + f))
}

/// Walks each ray until it hits a piece. With `mask`, leaves out the last square of
/// each ray, because a piece on the edge never blocks anything.
fn walk(sq: usize, occupied: u64, dirs: &[(i32, i32); 4], mask: bool) -> u64 {
    let mut out = 0;
    for &(df, dr) in dirs {
        let (mut f, mut r) = (sq as i32 % 8 + df, sq as i32 / 8 + dr);
        while (0..8).contains(&f) && (0..8).contains(&r) {
            let last = !(0..8).contains(&(f + df)) || !(0..8).contains(&(r + dr));
            if mask && last {
                break;
            }
            let bit = 1u64 << (r * 8 + f);
            out |= bit;
            if occupied & bit != 0 {
                break;
            }
            f += df;
            r += dr;
        }
    }
    out
}

fn find_magic(sq: usize, dirs: &[(i32, i32); 4], rng: &mut Rng, slides: &mut Vec<u64>) -> Magic {
    let mask = walk(sq, 0, dirs, true);
    let bits = mask.count_ones();
    let size = 1usize << bits;
    let shift = 64 - bits;

    // Every subset of the mask, and what the piece attacks with those blockers.
    let mut subsets = Vec::with_capacity(size);
    let mut sub = 0u64;
    loop {
        subsets.push((sub, walk(sq, sub, dirs, false)));
        sub = sub.wrapping_sub(mask) & mask;
        if sub == 0 {
            break;
        }
    }

    let mut table = vec![0u64; size];
    let mut stamp = vec![0u32; size];
    let mut attempt = 0;
    loop {
        let magic = rng.next() & rng.next() & rng.next();
        if (mask.wrapping_mul(magic) >> 56).count_ones() < 6 {
            continue;
        }
        attempt += 1;
        let fits = subsets.iter().all(|&(blockers, attacks)| {
            let i = (blockers.wrapping_mul(magic) >> shift) as usize;
            if stamp[i] != attempt {
                stamp[i] = attempt;
                table[i] = attacks;
            }
            table[i] == attacks
        });
        if fits {
            let offset = slides.len();
            slides.extend_from_slice(&table);
            return Magic { mask, magic, shift, offset };
        }
    }
}

impl Tables {
    fn new() -> Self {
        let mut rng = Rng::new(0x5EED);
        let mut slides = Vec::new();
        let knight_steps = [(1, 2), (2, 1), (2, -1), (1, -2), (-1, -2), (-2, -1), (-2, 1), (-1, 2)];
        let king_steps = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];
        let each = |steps: &[(i32, i32)]| std::array::from_fn(|sq| leaper(sq, steps));
        Tables {
            knight: each(&knight_steps),
            king: each(&king_steps),
            pawn: [each(&[(-1, 1), (1, 1)]), each(&[(-1, -1), (1, -1)])],
            bishop: (0..64).map(|s| find_magic(s, &DIAGONAL, &mut rng, &mut slides)).collect(),
            rook: (0..64).map(|s| find_magic(s, &STRAIGHT, &mut rng, &mut slides)).collect(),
            slides,
        }
    }

    #[inline]
    fn slide(&self, m: &Magic, occupied: u64) -> u64 {
        let i = ((occupied & m.mask).wrapping_mul(m.magic) >> m.shift) as usize;
        self.slides[m.offset + i]
    }
}

#[inline]
pub fn knight(sq: usize) -> u64 {
    TABLES.knight[sq]
}
#[inline]
pub fn king(sq: usize) -> u64 {
    TABLES.king[sq]
}
/// Squares a pawn of `color` on `sq` attacks.
#[inline]
pub fn pawn(color: usize, sq: usize) -> u64 {
    TABLES.pawn[color][sq]
}
#[inline]
pub fn bishop(sq: usize, occupied: u64) -> u64 {
    TABLES.slide(&TABLES.bishop[sq], occupied)
}
#[inline]
pub fn rook(sq: usize, occupied: u64) -> u64 {
    TABLES.slide(&TABLES.rook[sq], occupied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magics_match_walking_the_rays() {
        let mut rng = Rng::new(7);
        for _ in 0..20_000 {
            let occ = rng.next() & rng.next();
            let sq = rng.below(64);
            assert_eq!(bishop(sq, occ), walk(sq, occ, &DIAGONAL, false));
            assert_eq!(rook(sq, occ), walk(sq, occ, &STRAIGHT, false));
        }
    }
}
