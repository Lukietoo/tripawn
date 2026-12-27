//! Training games: the engine plays itself and records quiet positions with the score its
//! search gave and how the game ended.
//!
//! ```text
//! tripawn selfplay out.data --positions 2000000 --nodes 5000 --seed 1 [--hand]
//! ```

use crate::board::*;
use crate::movegen::legal_moves;
use crate::rng::Rng;
use crate::search::{Limits, Searcher, MATE_BOUND};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// One position in 32 bytes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Sample {
    pub occupied: u64,
    /// Four bits per piece, in order of the occupied squares.
    pub pieces: [u8; 16],
    pub stm: u8,
    /// 0 White lost, 1 drawn, 2 White won.
    pub result: u8,
    /// Centipawns from White's point of view.
    pub score: i16,
}

pub const SAMPLE_BYTES: usize = 32;

impl Sample {
    pub fn new(b: &Board, white_score: i32) -> Sample {
        let mut pieces = [0; 16];
        for (i, sq) in crate::movegen::bits(b.occupied()).enumerate() {
            pieces[i / 2] |= b.squares[sq] << (i % 2 * 4);
        }
        Sample { occupied: b.occupied(), pieces, stm: b.stm as u8, result: 1, score: white_score as i16 }
    }

    /// Calls `f(piece, square)` for every piece.
    #[inline]
    pub fn for_each(&self, mut f: impl FnMut(u8, usize)) {
        for (i, sq) in crate::movegen::bits(self.occupied).enumerate() {
            f(self.pieces[i / 2] >> (i % 2 * 4) & 15, sq);
        }
    }

    pub fn to_bytes(self) -> [u8; SAMPLE_BYTES] {
        let mut out = [0; SAMPLE_BYTES];
        out[..8].copy_from_slice(&self.occupied.to_le_bytes());
        out[8..24].copy_from_slice(&self.pieces);
        out[24] = self.stm;
        out[25] = self.result;
        out[26..28].copy_from_slice(&self.score.to_le_bytes());
        out
    }

    pub fn from_bytes(d: &[u8]) -> Sample {
        Sample {
            occupied: u64::from_le_bytes(d[..8].try_into().unwrap()),
            pieces: d[8..24].try_into().unwrap(),
            stm: d[24],
            result: d[25],
            score: i16::from_le_bytes([d[26], d[27]]),
        }
    }
}

/// Plays random moves from the start. Returns None if the game ended on the way.
fn random_opening(rng: &mut Rng) -> Option<(Board, Vec<u64>)> {
    let (mut board, mut history) = (Board::start(), Vec::new());
    for _ in 0..8 + rng.below(2) {
        let moves = legal_moves(&board);
        if moves.is_empty() {
            return None;
        }
        history.push(board.hash);
        board = board.play(moves[rng.below(moves.len())]).unwrap().0;
    }
    (!legal_moves(&board).is_empty()).then_some((board, history))
}

fn play_game(searcher: &mut Searcher, rng: &mut Rng, nodes: u64) -> Vec<Sample> {
    let Some((mut board, mut history)) = random_opening(rng) else { return Vec::new() };
    let mut samples = Vec::new();
    let (mut decided, mut level) = (0, 0);
    searcher.table.clear();
    let mut first = true;
    let result = loop {
        let seen = history.iter().filter(|&&h| h == board.hash).count();
        if seen >= 2 || board.halfmove >= 100 || board.insufficient_material() {
            break 1;
        }
        let limits = Limits { nodes: Some(nodes), ..Limits::default() };
        let report = searcher.search(&board, &history, limits);
        if report.best == Move::NONE {
            break if !board.in_check() { 1 } else if board.stm == WHITE { 0 } else { 2 };
        }
        let score = if board.stm == WHITE { report.score } else { -report.score };
        if first && score.abs() > 300 {
            return Vec::new(); // The random opening already lost a piece.
        }
        first = false;

        // Call the game early once it is clearly won or dead level.
        decided = if score.abs() >= 1200 { decided + 1 } else { 0 };
        level = if score.abs() <= 8 && history.len() > 80 { level + 1 } else { 0 };
        if decided >= 5 || score.abs() > MATE_BOUND {
            break if score > 0 { 2 } else { 0 };
        }
        if level >= 12 {
            break 1;
        }
        // The network never judges positions in check or mid-trade, so skip those.
        if !board.in_check() && !board.is_capture(report.best) && report.best.promotion().is_none() {
            samples.push(Sample::new(&board, score));
        }
        history.push(board.hash);
        board = board.play(report.best).unwrap().0;
    };
    samples.iter_mut().for_each(|s| s.result = result);
    samples
}

pub fn option<T: std::str::FromStr>(args: &[String], name: &str, default: T) -> T {
    let i = args.iter().position(|a| a == name);
    i.and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(default)
}

pub fn main(args: &[String]) {
    let Some(path) = args.first() else { return println!("usage: tripawn selfplay out.data [options]") };
    let target: usize = option(args, "--positions", 1_000_000);
    let nodes: u64 = option(args, "--nodes", 5000);
    let seed: u64 = option(args, "--seed", 1);
    let threads: usize = option(args, "--threads", std::thread::available_parallelism().map_or(1, |n| n.get()));
    let hand = args.iter().any(|a| a == "--hand");

    let file = std::fs::File::create(path).expect("cannot create the output file");
    let out = Mutex::new(std::io::BufWriter::new(file));
    let (done, games) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let start = std::time::Instant::now();
    std::thread::scope(|scope| {
        for t in 0..threads {
            let (out, done, games) = (&out, &done, &games);
            scope.spawn(move || {
                let mut rng = Rng::new(seed.wrapping_mul(1_000_003).wrapping_add(t as u64) << 20);
                let mut searcher = Searcher::new(2);
                searcher.hand_eval = hand;
                while done.load(Ordering::Relaxed) < target {
                    let samples = play_game(&mut searcher, &mut rng, nodes);
                    if samples.is_empty() {
                        continue;
                    }
                    let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_bytes()).collect();
                    out.lock().unwrap().write_all(&bytes).expect("write failed");
                    let total = done.fetch_add(samples.len(), Ordering::Relaxed) + samples.len();
                    let n = games.fetch_add(1, Ordering::Relaxed) + 1;
                    if n % 1000 == 0 {
                        let rate = total as f64 / start.elapsed().as_secs_f64();
                        eprintln!("{n} games  {total} positions  {rate:.0}/second");
                    }
                }
            });
        }
    });
    out.into_inner().unwrap().flush().expect("write failed");
    println!("{} positions from {} games", done.into_inner(), games.into_inner());
}
