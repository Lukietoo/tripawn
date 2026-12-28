use tripawn::board::*;
use tripawn::movegen::{legal_moves, perft};
use tripawn::nnue::{dot, dot_portable, Accumulator, Row, HIDDEN, NETWORK};
use tripawn::rng::Rng;
use tripawn::search::{Limits, Searcher, MATE, MATE_BOUND};
use tripawn::selfplay::Sample;

/// Published node counts, https://www.chessprogramming.org/Perft_Results
#[test]
fn move_generation_matches_known_counts() {
    for (fen, depth, nodes) in [
        (START_FEN, 5, 4_865_609),
        ("r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1", 4, 4_085_603),
        ("8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1", 6, 11_030_083),
        ("r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1", 5, 15_833_292),
        ("rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8", 4, 2_103_487),
        ("r4rk1/1pp1qppp/p1np1n2/2b1p1B1/2B1P1b1/P1NP1N2/1PP1QPPP/R4RK1 w - - 0 10", 4, 3_894_594),
    ] {
        assert_eq!(perft(&Board::from_fen(fen).unwrap(), depth), nodes, "{fen}");
    }
}

#[test]
fn incremental_state_matches_recomputing_it() {
    let mut rng = Rng::new(11);
    for _ in 0..300 {
        let mut b = Board::start();
        let mut acc = NETWORK.refresh(&b);
        for _ in 0..120 {
            let moves = legal_moves(&b);
            if moves.is_empty() {
                break;
            }
            let (next, changes) = b.play(moves[rng.below(moves.len())]).unwrap();
            let mut after: Accumulator = acc.clone();
            NETWORK.update(&acc, &mut after, &changes);
            let fresh = NETWORK.refresh(&next);
            assert!(after.0[0].0 == fresh.0[0].0 && after.0[1].0 == fresh.0[1].0, "{}", next.fen());
            assert_eq!(next.hash, next.compute_hash());
            let reread = Board::from_fen(&next.fen()).unwrap();
            assert_eq!(reread.hash, next.hash, "{}", next.fen());
            assert_eq!(reread.fen(), next.fen());
            (b, acc) = (next, after);
        }
    }
}

#[test]
fn simd_matches_portable_code() {
    let mut rng = Rng::new(5);
    for _ in 0..2000 {
        let mut row = |span: usize| Row(std::array::from_fn::<i16, HIDDEN, _>(|_| rng.below(2 * span + 1) as i16 - span as i16));
        let (x, w) = (row(4000), row(127));
        assert_eq!(dot(&x, &w), dot_portable(&x, &w));
    }
}

#[test]
fn the_board_looks_the_same_from_both_sides() {
    let white = Board::from_fen("r1bqkb1r/pppp1ppp/2n2n2/4p3/2B1P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 4 4").unwrap();
    let black = Board::from_fen("rnbqk2r/pppp1ppp/5n2/2b1p3/4P3/2N2N2/PPPP1PPP/R1BQKB1R b KQkq - 4 4").unwrap();
    let eval = |b: &Board| NETWORK.evaluate(&NETWORK.refresh(b), b.stm);
    assert_eq!(eval(&white), eval(&black));
}

fn search(fen: &str, depth: i32) -> (String, i32) {
    let limits = Limits { depth: Some(depth), ..Limits::default() };
    let report = Searcher::new(8).search(&Board::from_fen(fen).unwrap(), &[], limits);
    (report.best.to_string(), report.score)
}

#[test]
fn finds_mates_and_sees_draws() {
    assert_eq!(search("6k1/5ppp/8/8/8/8/8/R5K1 w - - 0 1", 3), ("a1a8".into(), MATE - 1));
    // Mate in two: 1. Ra7 any 2. Rb8.
    let (_, score) = search("6k1/8/8/8/8/8/1R6/R5K1 w - - 0 1", 5);
    assert!(score > MATE_BOUND);
    assert_eq!(search("7k/5Q2/6K1/8/8/8/8/8 b - - 0 1", 3), ("0000".into(), 0)); // stalemate
    assert_eq!(search("8/8/4k3/8/8/3NK3/8/8 w - - 0 1", 4).1, 0); // cannot win
}

#[test]
fn avoids_repeating_when_winning() {
    // White is a queen up. The position after Qd1-d2 has been seen, so it scores zero.
    let b = Board::from_fen("7k/6pp/8/8/8/8/6PP/3Q3K w - - 10 40").unwrap();
    let d2 = b.play(tripawn::uci::parse_move(&b, "d1d2").unwrap()).unwrap().0;
    let limits = Limits { depth: Some(1), ..Limits::default() };
    let report = Searcher::new(1).search(&b, &[d2.hash, 0], limits);
    assert_ne!(report.best.to_string(), "d1d2");
}

#[test]
fn stops_on_time_and_on_nodes() {
    let b = Board::start();
    let hard = Some(std::time::Duration::from_millis(50));
    let start = std::time::Instant::now();
    let report = Searcher::new(8).search(&b, &[], Limits { hard, ..Limits::default() });
    assert!(start.elapsed().as_millis() < 100 && report.best != Move::NONE);
    let nodes = Some(5000);
    assert!(Searcher::new(8).search(&b, &[], Limits { nodes, ..Limits::default() }).nodes <= 5000);
}

#[test]
fn samples_survive_a_round_trip() {
    let b = Board::from_fen("r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R b KQkq - 0 1").unwrap();
    let s = Sample::new(&b, -123);
    assert_eq!(Sample::from_bytes(&s.to_bytes()), s);
    let mut squares = [EMPTY; 64];
    s.for_each(|piece, sq| squares[sq] = piece);
    assert_eq!(squares, b.squares);
}

#[test]
fn passing_changes_only_the_turn() {
    let b = Board::from_fen("rnbqkbnr/ppp1pppp/8/8/3pP3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 3").unwrap();
    let p = b.pass();
    assert_eq!(p.hash, p.compute_hash());
    assert_eq!((p.squares, p.stm, p.ep_square()), (b.squares, WHITE, None));
}

#[test]
fn does_not_pass_its_way_out_of_zugzwang() {
    // Black loses only because it has to move: 1... Kc7 2. Ke7 and the pawn queens.
    let (_, score) = search("3k4/3P4/4K3/8/8/8/8/8 b - - 0 1", 8);
    assert!(score < -300, "{score}");
}

/// The same question answered the slow way: play every recapture out by hand.
fn best_recapture(b: &Board, to: usize) -> i32 {
    const VALUE: [i32; 6] = [100, 320, 330, 500, 950, 20_000];
    let victim = VALUE[b.squares[to] as usize % 6];
    let cheapest = (0..64)
        .filter(|&from| b.squares[from] != EMPTY && b.squares[from] as usize / 6 == b.stm && reaches(b, from, to))
        .min_by_key(|&from| (b.squares[from] % 6, from));
    let Some(from) = cheapest else { return 0 };
    (victim - best_recapture(&moved(b, from, to), to)).max(0)
}

fn moved(b: &Board, from: usize, to: usize) -> Board {
    let mut b = b.clone();
    let piece = b.squares[from];
    for sq in [from, to] {
        let bit = 1u64 << sq;
        b.kinds.iter_mut().for_each(|k| *k &= !bit);
        b.colors.iter_mut().for_each(|c| *c &= !bit);
        b.squares[sq] = EMPTY;
    }
    b.squares[to] = piece;
    b.kinds[piece as usize % 6] |= 1 << to;
    b.colors[piece as usize / 6] |= 1 << to;
    b.stm ^= 1;
    b
}

/// Whether the piece on `from` attacks `to`.
fn reaches(b: &Board, from: usize, to: usize) -> bool {
    use tripawn::attacks;
    let (color, kind) = (b.squares[from] as usize / 6, b.squares[from] as usize % 6);
    let reach = match kind {
        PAWN => attacks::pawn(color, from),
        KNIGHT => attacks::knight(from),
        BISHOP => attacks::bishop(from, b.occupied()),
        ROOK => attacks::rook(from, b.occupied()),
        QUEEN => attacks::bishop(from, b.occupied()) | attacks::rook(from, b.occupied()),
        _ => attacks::king(from),
    };
    reach >> to & 1 == 1
}

#[test]
fn exchanges_match_playing_them_out() {
    const VALUE: [i32; 6] = [100, 320, 330, 500, 950, 0];
    let mut rng = Rng::new(11);
    let mut checked = 0;
    for _ in 0..200 {
        let mut b = Board::start();
        for _ in 0..80 {
            let moves = legal_moves(&b);
            if moves.is_empty() {
                break;
            }
            for &m in moves.iter().filter(|m| b.squares[m.to()] != EMPTY && m.promotion().is_none()) {
                let exact = VALUE[b.squares[m.to()] as usize % 6] - best_recapture(&moved(&b, m.from(), m.to()), m.to());
                assert!(b.wins_exchange(m, exact), "{} {m} is worth {exact}", b.fen());
                assert!(!b.wins_exchange(m, exact + 1), "{} {m} is only worth {exact}", b.fen());
                checked += 1;
            }
            b = b.play(moves[rng.below(moves.len())]).unwrap().0;
        }
    }
    assert!(checked > 5_000, "only {checked} captures checked");
}

#[test]
fn exchanges_count_en_passant_and_promotion() {
    let find = |fen: &str, name: &str| {
        let b = Board::from_fen(fen).unwrap();
        let m = legal_moves(&b).into_iter().find(|m| m.to_string() == name).unwrap();
        (b, m)
    };
    let (b, m) = find("4k3/8/8/3pP3/8/8/8/4K3 w - d6 0 1", "e5d6");
    assert!(b.wins_exchange(m, 100) && !b.wins_exchange(m, 101));
    let (b, m) = find("8/P6k/8/8/8/8/8/K7 w - - 0 1", "a7a8q");
    assert!(b.wins_exchange(m, 850) && !b.wins_exchange(m, 851));
    let (b, m) = find("1r6/P6k/8/8/8/8/8/K7 w - - 0 1", "a7a8q");
    assert!(b.wins_exchange(m, -100) && !b.wins_exchange(m, -99));
}
