//! The evaluation network: 768 inputs -> 128 hidden, seen from both sides -> 1 output.
//!
//! Each input is "this kind of piece, mine or theirs, on this square". A move changes at
//! most four inputs, so the hidden layer is updated instead of recomputed. All inference
//! is in integers: weights are 16-bit, scaled by QA in the first layer and QB in the second.

use crate::board::*;
use std::sync::LazyLock;

pub const INPUTS: usize = 768;
pub const HIDDEN: usize = 128;
pub const QA: i32 = 255;
pub const QB: i32 = 64;
/// Network output of 1.0 is this many centipawns.
pub const SCALE: i32 = 400;
/// Weights are kept inside this range in training so the 16-bit products cannot overflow.
pub const MAX_WEIGHT: f32 = 1.98;

#[repr(C, align(32))]
#[derive(Clone)]
pub struct Row(pub [i16; HIDDEN]);

pub struct Network {
    pub inputs: Vec<Row>,
    pub bias: Row,
    /// First half reads the side to move's view, second half the opponent's.
    pub output: [Row; 2],
    pub output_bias: i32,
}

/// The hidden layer before activation, from White's view and from Black's.
#[derive(Clone)]
pub struct Accumulator(pub [Row; 2]);

pub static NETWORK: LazyLock<Network> =
    LazyLock::new(|| Network::from_bytes(include_bytes!("../nets/tripawn.nnue")).expect("bad built-in network"));

const MAGIC: &[u8; 8] = b"TRIPAWN1";

/// Index of an input. Black sees the board flipped, so both sides share the weights.
#[inline]
pub fn feature(view: usize, piece: u8, sq: usize) -> usize {
    let (color, kind) = (piece as usize / 6, piece as usize % 6);
    let sq = if view == WHITE { sq } else { sq ^ 56 };
    (color ^ view) * 384 + kind * 64 + sq
}

impl Network {
    pub fn zero() -> Self {
        let row = Row([0; HIDDEN]);
        Network { inputs: vec![row.clone(); INPUTS], bias: row.clone(), output: [row.clone(), row], output_bias: 0 }
    }

    pub fn from_bytes(data: &[u8]) -> Result<Self, String> {
        let want = 8 + 2 * HIDDEN * (INPUTS + 3) + 4;
        if data.len() != want || &data[..8] != MAGIC {
            return Err(format!("expected a {want}-byte network file, got {} bytes", data.len()));
        }
        let mut net = Network::zero();
        let mut values = data[8..].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]));
        let [own, their] = &mut net.output;
        for row in net.inputs.iter_mut().chain([&mut net.bias, own, their]) {
            row.0.fill_with(|| values.next().unwrap());
        }
        net.output_bias = i32::from_le_bytes(data[want - 4..].try_into().unwrap());
        Ok(net)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        for row in self.inputs.iter().chain([&self.bias, &self.output[0], &self.output[1]]) {
            out.extend(row.0.iter().flat_map(|w| w.to_le_bytes()));
        }
        out.extend(self.output_bias.to_le_bytes());
        out
    }

    /// Computes the hidden layer from scratch.
    pub fn refresh(&self, b: &Board) -> Accumulator {
        let mut acc = Accumulator([self.bias.clone(), self.bias.clone()]);
        for (sq, &piece) in b.squares.iter().enumerate() {
            if piece != EMPTY {
                for view in [WHITE, BLACK] {
                    let w = &self.inputs[feature(view, piece, sq)].0;
                    for (a, w) in acc.0[view].0.iter_mut().zip(w) {
                        *a += w;
                    }
                }
            }
        }
        acc
    }

    /// Computes the hidden layer after a move from the one before it.
    pub fn update(&self, from: &Accumulator, to: &mut Accumulator, ch: &Changes) {
        let row = |view, (piece, sq): (u8, u8)| &self.inputs[feature(view, piece, sq as usize)].0;
        for view in [WHITE, BLACK] {
            let (src, dst) = (&from.0[view].0, &mut to.0[view].0);
            let (add, sub) = (row(view, ch.added[0]), row(view, ch.removed[0]));
            match (ch.n_added, ch.n_removed) {
                (1, 1) => {
                    for i in 0..HIDDEN {
                        dst[i] = src[i] + add[i] - sub[i];
                    }
                }
                (1, 2) => {
                    let sub2 = row(view, ch.removed[1]);
                    for i in 0..HIDDEN {
                        dst[i] = src[i] + add[i] - sub[i] - sub2[i];
                    }
                }
                _ => {
                    let (add2, sub2) = (row(view, ch.added[1]), row(view, ch.removed[1]));
                    for i in 0..HIDDEN {
                        dst[i] = src[i] + add[i] + add2[i] - sub[i] - sub2[i];
                    }
                }
            }
        }
    }

    /// Centipawns from the point of view of the side to move.
    #[inline]
    pub fn evaluate(&self, acc: &Accumulator, stm: usize) -> i32 {
        let sum = dot(&acc.0[stm], &self.output[0]) + dot(&acc.0[stm ^ 1], &self.output[1]);
        // `sum` is scaled by QA * QA * QB. Dropping one QA matches the bias.
        ((sum / QA + self.output_bias) as i64 * SCALE as i64 / (QA * QB) as i64) as i32
    }
}

/// Sum of clamp(x, 0, QA)^2 * w.
#[inline]
pub fn dot(x: &Row, w: &Row) -> i32 {
    #[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
    return dot_avx2(x, w);
    #[allow(unreachable_code)]
    dot_portable(x, w)
}

pub fn dot_portable(x: &Row, w: &Row) -> i32 {
    x.0.iter()
        .zip(&w.0)
        .map(|(&x, &w)| {
            let x = (x as i32).clamp(0, QA);
            x * x * w as i32
        })
        .sum()
}

/// Sixteen lanes at a time. x * w fits in 16 bits because x <= 255 and |w| <= 127, so
/// one multiply-add can then do (x * w) * x and sum neighbours into 32 bits.
#[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
pub fn dot_avx2(x: &Row, w: &Row) -> i32 {
    use std::arch::x86_64::*;
    // SAFETY: this only compiles with AVX2 on, and Row is 32-byte aligned with a length
    // that is a multiple of 16.
    unsafe {
        let (zero, max) = (_mm256_setzero_si256(), _mm256_set1_epi16(QA as i16));
        let mut sum = zero;
        for i in (0..HIDDEN).step_by(16) {
            let v = _mm256_load_si256(x.0.as_ptr().add(i).cast());
            let v = _mm256_min_epi16(_mm256_max_epi16(v, zero), max);
            let w = _mm256_load_si256(w.0.as_ptr().add(i).cast());
            sum = _mm256_add_epi32(sum, _mm256_madd_epi16(_mm256_mullo_epi16(v, w), v));
        }
        let half = _mm_add_epi32(_mm256_castsi256_si128(sum), _mm256_extracti128_si256(sum, 1));
        let half = _mm_add_epi32(half, _mm_shuffle_epi32(half, 0b01_00_11_10));
        let half = _mm_add_epi32(half, _mm_shuffle_epi32(half, 0b10_11_00_01));
        _mm_cvtsi128_si32(half)
    }
}
