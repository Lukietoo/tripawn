//! Trains the network on self-play positions. Plain CPU code, no libraries.
//!
//! ```text
//! tripawn train games1.data games2.data --out nets/tripawn.nnue --epochs 20
//! ```
//!
//! With `--mirror`, positions are also shown flipped left to right.
//!
//! The target blends what the search thought with how the game ended. Gradients are
//! written out by hand and checked against finite differences in the tests.

use crate::board::{BLACK, EMPTY, KING, ROOK, WHITE};
use crate::nnue::*;
use crate::rng::Rng;
use crate::selfplay::{option, Sample, SAMPLE_BYTES};

const INPUT_WEIGHTS: usize = INPUTS * HIDDEN;
const BIAS: usize = INPUT_WEIGHTS;
const OUTPUT: usize = BIAS + HIDDEN;
const OUTPUT_BIAS: usize = OUTPUT + 2 * HIDDEN;
const PARAMETERS: usize = OUTPUT_BIAS + 1;

/// All weights in one flat list: input layer, its bias, output layer, its bias.
struct Weights(Vec<f32>);

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

fn target(s: &Sample, result_share: f32) -> f32 {
    let sign = if s.stm == WHITE as u8 { 1.0 } else { -1.0 };
    let searched = sigmoid(sign * s.score as f32 / SCALE as f32);
    let ended = 0.5 + sign * (s.result as f32 - 1.0) * 0.5;
    searched * (1.0 - result_share) + ended * result_share
}

/// Returns the squared error, and adds its gradient to `grad` when given one.
fn run(w: &[f32], s: &Sample, result_share: f32, grad: Option<&mut [f32]>) -> f32 {
    let stm = s.stm as usize;
    let mut active = [[0usize; 32]; 2];
    let mut n = 0;
    s.for_each(|piece, sq| {
        for (side, view) in [stm, stm ^ 1].into_iter().enumerate() {
            active[side][n] = feature(view, piece, sq) * HIDDEN;
        }
        n += 1;
    });

    let mut hidden = [[0f32; HIDDEN]; 2];
    let mut out = w[OUTPUT_BIAS];
    for side in [WHITE, BLACK] {
        let h = &mut hidden[side];
        h.copy_from_slice(&w[BIAS..OUTPUT]);
        for &f in &active[side][..n] {
            for (h, w) in h.iter_mut().zip(&w[f..f + HIDDEN]) {
                *h += w;
            }
        }
        for (h, w) in h.iter_mut().zip(&w[OUTPUT + side * HIDDEN..]) {
            *h = h.clamp(0.0, 1.0);
            out += *h * *h * w;
        }
    }
    let p = sigmoid(out);
    let error = p - target(s, result_share);

    if let Some(grad) = grad {
        let d_out = 2.0 * error * p * (1.0 - p);
        grad[OUTPUT_BIAS] += d_out;
        for side in [WHITE, BLACK] {
            let mut d_hidden = [0f32; HIDDEN];
            let from = OUTPUT + side * HIDDEN;
            for i in 0..HIDDEN {
                let h = hidden[side][i];
                grad[from + i] += d_out * h * h;
                // The clamp passes no gradient at either end.
                d_hidden[i] = if h > 0.0 && h < 1.0 { d_out * w[from + i] * 2.0 * h } else { 0.0 };
            }
            for start in active[side][..n].iter().copied().chain([BIAS]) {
                for (g, d) in grad[start..start + HIDDEN].iter_mut().zip(&d_hidden) {
                    *g += d;
                }
            }
        }
    }
    error * error
}

impl Weights {
    fn random(rng: &mut Rng) -> Self {
        let mut w: Vec<f32> = (0..PARAMETERS).map(|_| (rng.unit() - 0.5) * 0.1).collect();
        w[BIAS..OUTPUT].fill(0.1);
        w[OUTPUT_BIAS] = 0.0;
        Weights(w)
    }

    fn quantize(&self) -> Network {
        let round = |x: f32, scale: i32| (x * scale as f32).round() as i16;
        let mut net = Network::zero();
        for (row, w) in net.inputs.iter_mut().chain([&mut net.bias]).zip(self.0.chunks_exact(HIDDEN)) {
            for (q, &w) in row.0.iter_mut().zip(w) {
                *q = round(w, QA);
            }
        }
        for (row, w) in net.output.iter_mut().zip(self.0[OUTPUT..].chunks_exact(HIDDEN)) {
            for (q, &w) in row.0.iter_mut().zip(w) {
                *q = round(w, QB);
            }
        }
        net.output_bias = (self.0[OUTPUT_BIAS] * (QA * QB) as f32).round() as i32;
        net
    }
}

struct Adam {
    m: Vec<f32>,
    v: Vec<f32>,
    t: i32,
}

impl Adam {
    fn step(&mut self, w: &mut [f32], grad: &[f32], rate: f32) {
        self.t += 1;
        let (b1, b2) = (0.9f32, 0.999f32);
        let (c1, c2) = (1.0 - b1.powi(self.t), 1.0 - b2.powi(self.t));
        for i in 0..w.len() {
            self.m[i] = b1 * self.m[i] + (1.0 - b1) * grad[i];
            self.v[i] = b2 * self.v[i] + (1.0 - b2) * grad[i] * grad[i];
            w[i] -= rate * (self.m[i] / c1) / ((self.v[i] / c2).sqrt() + 1e-8);
        }
        for x in &mut w[..OUTPUT_BIAS] {
            *x = x.clamp(-MAX_WEIGHT, MAX_WEIGHT);
        }
    }
}

/// The position flipped left to right, which is worth the same, or None where someone may
/// still be able to castle, since castling is not symmetric. Samples do not store castling
/// rights, so a king and a rook on their starting squares count as able to.
fn mirrored(s: &Sample) -> Option<Sample> {
    let mut board = [EMPTY; 64];
    s.for_each(|piece, sq| board[sq] = piece);
    for (color, king, rooks) in [(WHITE, 4, [0, 7]), (BLACK, 60, [56, 63])] {
        let own = |kind: usize| (color * 6 + kind) as u8;
        if board[king] == own(KING) && rooks.iter().any(|&sq| board[sq] == own(ROOK)) {
            return None;
        }
    }
    let mut out = Sample { occupied: 0, pieces: [0; 16], ..*s };
    let mut n = 0;
    for sq in 0..64 {
        let piece = board[sq ^ 7];
        if piece != EMPTY {
            out.occupied |= 1 << sq;
            out.pieces[n / 2] |= piece << (n % 2 * 4);
            n += 1;
        }
    }
    Some(out)
}

/// Total error over `samples`, split across threads. Each thread fills its own gradient.
fn run_batch(w: &[f32], samples: &[Sample], share: f32, grads: &mut [Vec<f32>], learn: bool) -> f64 {
    let chunk = samples.len().div_ceil(grads.len());
    std::thread::scope(|scope| {
        let jobs: Vec<_> = samples
            .chunks(chunk)
            .zip(grads.iter_mut())
            .map(|(part, grad)| {
                scope.spawn(move || {
                    if learn {
                        grad.fill(0.0);
                    }
                    part.iter().map(|s| run(w, s, share, learn.then_some(&mut grad[..])) as f64).sum::<f64>()
                })
            })
            .collect();
        jobs.into_iter().map(|j| j.join().unwrap()).sum()
    })
}

pub fn main(args: &[String]) {
    let files: Vec<&String> = args.iter().take_while(|a| !a.starts_with("--")).collect();
    let out: String = option(args, "--out", "nets/tripawn.nnue".into());
    let epochs: usize = option(args, "--epochs", 20);
    let batch: usize = option(args, "--batch", 8192);
    let share: f32 = option(args, "--result-share", 0.1);
    let peak: f32 = option(args, "--rate", 0.002);
    let mirror = args.iter().any(|a| a == "--mirror");
    let threads: usize = option(args, "--threads", std::thread::available_parallelism().map_or(1, |n| n.get()));

    let mut data = Vec::new();
    for f in files {
        let bytes = std::fs::read(f).expect("cannot read the data file");
        data.extend(bytes.chunks_exact(SAMPLE_BYTES).map(Sample::from_bytes));
    }
    if data.len() < 1000 {
        return println!("usage: tripawn train games.data [more.data] --out net.nnue (needs 1,000+ positions)");
    }
    // Positions from one game resemble each other, so hold out the last ones as a block
    // before shuffling. Otherwise the check set would leak into training.
    let held_out = data.split_off(data.len() - (data.len() / 50).clamp(100, 100_000));
    println!("{} positions to train on, {} held out", data.len(), held_out.len());

    let mut rng = Rng::new(option(args, "--seed", 1));
    let mut w = Weights::random(&mut rng);
    let mut adam = Adam { m: vec![0.0; PARAMETERS], v: vec![0.0; PARAMETERS], t: 0 };
    let mut grads = vec![vec![0f32; PARAMETERS]; threads];
    let steps = (epochs * data.len().div_ceil(batch)) as f32;
    for epoch in 1..=epochs {
        for i in (1..data.len()).rev() {
            data.swap(i, rng.below(i + 1));
        }
        if mirror {
            // Show each position either way round, by a coin toss every epoch.
            for s in &mut data {
                if rng.below(2) == 1 {
                    *s = mirrored(s).unwrap_or(*s);
                }
            }
        }
        let mut loss = 0.0;
        for part in data.chunks(batch) {
            loss += run_batch(&w.0, part, share, &mut grads, true);
            let used = threads.min(part.len().div_ceil(part.len().div_ceil(threads)));
            let (total, rest) = grads.split_at_mut(1);
            for g in &rest[..used - 1] {
                for (t, g) in total[0].iter_mut().zip(g) {
                    *t += g;
                }
            }
            total[0].iter_mut().for_each(|g| *g /= part.len() as f32);
            // Cosine decay to near zero.
            let progress = adam.t as f32 / steps;
            let rate = peak * (0.01 + 0.99 * 0.5 * (1.0 + (std::f32::consts::PI * progress).cos()));
            adam.step(&mut w.0, &grads[0], rate);
        }
        let check = run_batch(&w.0, &held_out, share, &mut grads, false);
        println!(
            "epoch {epoch:>3}  error {:.6}  held out {:.6}",
            loss / data.len() as f64,
            check / held_out.len() as f64
        );
    }
    std::fs::write(&out, w.quantize().to_bytes()).expect("cannot write the network");
    println!("wrote {out}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Board;

    fn sample() -> Sample {
        let b = Board::from_fen("r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R b KQkq - 0 1").unwrap();
        Sample { result: 2, ..Sample::new(&b, 85) }
    }

    #[test]
    fn gradients_match_finite_differences() {
        let mut w = Weights::random(&mut Rng::new(3)).0;
        let s = sample();
        let mut grad = vec![0.0; PARAMETERS];
        run(&w, &s, 0.3, Some(&mut grad));
        let mut picks: Vec<usize> = (0..PARAMETERS).filter(|&i| grad[i].abs() > 1e-3).step_by(97).collect();
        picks.extend([BIAS + 5, OUTPUT + 9, OUTPUT + HIDDEN + 9, OUTPUT_BIAS]);
        assert!(picks.len() > 10);
        for i in picks {
            let (old, h) = (w[i], 2e-3);
            w[i] = old + h;
            let up = run(&w, &s, 0.3, None);
            w[i] = old - h;
            let down = run(&w, &s, 0.3, None);
            w[i] = old;
            let numeric = (up - down) / (2.0 * h);
            assert!((numeric - grad[i]).abs() < 2e-3 + grad[i].abs() * 0.05, "{i}: {numeric} vs {}", grad[i]);
        }
    }

    #[test]
    fn mirroring_flips_files_and_leaves_castling_alone() {
        assert!(mirrored(&sample()).is_none());
        let of = |fen: &str| Sample::new(&Board::from_fen(fen).unwrap(), 40);
        let left = of("1k3r2/pp6/8/3n4/8/5Q2/PP4P1/1K1R4 w - - 0 1");
        let right = of("2r3k1/6pp/8/4n3/8/2Q5/1P4PP/4R1K1 w - - 0 1");
        assert_eq!(mirrored(&left), Some(right));
        assert_eq!(mirrored(&right), Some(left));
    }

    #[test]
    fn quantized_network_agrees_with_the_trained_one() {
        let w = Weights::random(&mut Rng::new(4));
        let net = Network::from_bytes(&w.quantize().to_bytes()).unwrap();
        let b = Board::start();
        let s = Sample::new(&b, 0);
        // With result_share 1 and a draw, the error is sigmoid(output) - 0.5.
        let p = run(&w.0, &s, 1.0, None).sqrt();
        let cp = net.evaluate(&net.refresh(&b), b.stm);
        let q = (sigmoid(cp as f32 / SCALE as f32) - 0.5).abs();
        assert!((p - q).abs() < 0.01, "{p} vs {q}");
    }
}
