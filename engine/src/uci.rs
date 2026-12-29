//! The UCI protocol: how the referee and chess programs talk to the engine.

use crate::board::*;
use crate::movegen::{generate, perft};
use crate::nnue::NETWORK;
use crate::search::{Limits, Searcher};
use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

/// Milliseconds kept back on every move, for the time a reply takes to arrive.
const OVERHEAD: u64 = 15;

pub fn parse_move(b: &Board, text: &str) -> Option<Move> {
    generate(b, false).iter().copied().find(|m| m.to_string() == text && b.play(*m).is_some())
}

/// Reads "startpos" or "fen ..." and then "moves ...". Returns the position and the
/// hashes of the positions before it.
fn parse_position(words: &[&str]) -> Result<(Board, Vec<u64>), String> {
    let split = words.iter().position(|&w| w == "moves").unwrap_or(words.len());
    let mut board = match words.first() {
        Some(&"startpos") => Board::start(),
        Some(&"fen") => Board::from_fen(&words[1..split].join(" "))?,
        _ => return Err("expected startpos or fen".into()),
    };
    let mut history = Vec::new();
    for text in words.iter().skip(split + 1) {
        let m = parse_move(&board, text).ok_or_else(|| format!("illegal move {text}"))?;
        history.push(board.hash);
        board = board.play(m).unwrap().0;
    }
    Ok((board, history))
}

fn parse_limits(words: &[&str], stm: usize) -> Limits {
    let value = |name: &str| {
        let i = words.iter().position(|&w| w == name)?;
        words.get(i + 1)?.parse::<i64>().ok().map(|v| v.max(0) as u64)
    };
    let mut limits = Limits { depth: value("depth").map(|d| d as i32), nodes: value("nodes"), ..Limits::default() };
    let ms = Duration::from_millis;
    if let Some(t) = value("movetime") {
        limits.soft = Some(ms(t.saturating_sub(OVERHEAD).max(1)));
        limits.hard = limits.soft;
    } else if let Some(clock) = value(["wtime", "btime"][stm]) {
        let inc = value(["winc", "binc"][stm]).unwrap_or(0);
        let moves = value("movestogo").unwrap_or(30).clamp(1, 30);
        let usable = clock.saturating_sub(OVERHEAD).max(1);
        let share = clock / moves + inc * 3 / 4;
        limits.soft = Some(ms((share / 2).min(usable / 2).max(1)));
        limits.hard = Some(ms((share * 2).min(usable / 2).max(1)));
    }
    limits
}

/// Builds the move tables and unpacks the network, which takes about a tenth of a second,
/// so that it does not happen on the clock of the first move.
fn warm_up() {
    crate::search::Searcher::new(1).search(&Board::start(), &[], Limits { depth: Some(1), ..Limits::default() });
}

pub fn run() {
    warm_up();
    let mut searcher = Searcher::new(16);
    searcher.verbose = true;
    let mut board = Board::start();
    let mut history = Vec::new();

    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.first().copied().unwrap_or("") {
            "uci" => {
                println!("id name Tripawn {}", env!("CARGO_PKG_VERSION"));
                println!("id author the Tripawn contributors");
                println!("option name Hash type spin default 16 min 1 max 1024");
                println!("option name HandEval type check default false");
                println!("uciok");
            }
            "isready" => println!("readyok"),
            "ucinewgame" => searcher.new_game(),
            "setoption" => match words[1..] {
                ["name", "Hash", "value", mb] => {
                    if let Ok(mb) = mb.parse::<usize>() {
                        searcher.table = crate::tt::Table::new(mb.clamp(1, 1024));
                    }
                }
                ["name", "HandEval", "value", on] => searcher.hand_eval = on == "true",
                _ => {}
            },
            "position" => match parse_position(&words[1..]) {
                Ok(parsed) => (board, history) = parsed,
                Err(e) => println!("info string {e}"),
            },
            "go" if words.get(1) == Some(&"perft") => {
                let depth = words.get(2).and_then(|d| d.parse().ok()).unwrap_or(1);
                println!("nodes {}", perft(&board, depth));
            }
            "go" => {
                let report = searcher.search(&board, &history, parse_limits(&words, board.stm));
                println!("bestmove {}", report.best);
            }
            "eval" => println!("{} cp", NETWORK.evaluate(&NETWORK.refresh(&board), board.stm)),
            "d" => println!("{}", board.fen()),
            "quit" => break,
            _ => {}
        }
        let _ = std::io::stdout().flush();
    }
}

const BENCH: [&str; 8] = [
    START_FEN,
    "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
    "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
    "r4rk1/1pp1qppp/p1np1n2/2b1p1B1/2B1P1b1/P1NP1N2/1PP1QPPP/R4RK1 w - - 0 10",
    "r1bqkb1r/pppp1ppp/2n2n2/4p3/2B1P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 4 4",
    "2rq1rk1/pb2bppp/1pn1pn2/8/2BP4/P1N2N2/1P2QPPP/R1BR2K1 w - - 0 14",
    "8/5pk1/6p1/3R4/1r5P/6P1/5PK1/8 w - - 0 40",
    "8/8/1p1k4/p1p2p2/P1P2P2/1P1K4/8/8 w - - 0 50",
];

/// Prints a node count that changes only when the search changes, and the speed.
pub fn bench(depth: i32) {
    warm_up();
    let mut searcher = Searcher::new(16);
    let (mut nodes, start) = (0, Instant::now());
    for fen in BENCH {
        searcher.new_game();
        let limits = Limits { depth: Some(depth), ..Limits::default() };
        nodes += searcher.search(&Board::from_fen(fen).unwrap(), &[], limits).nodes;
    }
    let seconds = start.elapsed().as_secs_f64();
    println!("{nodes} nodes  {:.0} nodes/second", nodes as f64 / seconds);

    let board = Board::from_fen(BENCH[1]).unwrap();
    let acc = NETWORK.refresh(&board);
    let rounds = 20_000_000u32;
    let time = |dot: fn(&crate::nnue::Row, &crate::nnue::Row) -> i32| {
        let start = Instant::now();
        for _ in 0..rounds {
            std::hint::black_box(dot(std::hint::black_box(&acc.0[0]), &NETWORK.output[0]));
        }
        start.elapsed().as_secs_f64() * 1e9 / rounds as f64
    };
    println!("output layer, one side: {:.1} ns ({:.1} ns portable)", time(crate::nnue::dot), time(crate::nnue::dot_portable));
}
