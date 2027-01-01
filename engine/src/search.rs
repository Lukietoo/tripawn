//! Alpha-beta search with iterative deepening.
//!
//! This is deliberately the plain version: a transposition table, captures first, killer
//! moves, check extensions and a capture-only search at the leaves. Finding what to add
//! is the competition.

use crate::board::*;
use crate::hand;
use crate::movegen::{generate, MoveList};
use crate::nnue::{Accumulator, NETWORK};
use crate::tt::{Bound, Entry, Table};
use std::time::{Duration, Instant};

pub const MAX_PLY: usize = 128;
const INFINITE: i32 = 32_000;
pub const MATE: i32 = 31_000;
/// Scores beyond this mean a forced mate.
pub const MATE_BOUND: i32 = MATE - MAX_PLY as i32;
/// Centipawns a position must be above beta, per ply left, to be cut off unsearched.
const FUTILITY_MARGIN: i32 = 80;

/// Keeps history scores below the scores of killer moves.
const HISTORY_LIMIT: i32 = 7_000;
/// Puts captures that lose material below every quiet move.
const LOSING_CAPTURE: i32 = -10_000;

#[derive(Clone, Default)]
pub struct Limits {
    pub depth: Option<i32>,
    pub nodes: Option<u64>,
    /// Aim to stop after a depth that ends around here. Unless it equals `hard`, the search
    /// moves it by how settled the choice of move is.
    pub soft: Option<Duration>,
    /// Abandon the search after this long.
    pub hard: Option<Duration>,
}

pub struct Report {
    pub best: Move,
    pub score: i32,
    pub depth: i32,
    pub nodes: u64,
}

pub struct Searcher {
    pub table: Table,
    pub hand_eval: bool,
    pub verbose: bool,
    nodes: u64,
    limits: Limits,
    start: Instant,
    stopped: bool,
    /// Hashes of the game so far and then of the line being searched.
    line: Vec<u64>,
    accumulators: Vec<Accumulator>,
    /// How each ply's accumulator differs from the one before. None means a pass.
    changes: [Option<Changes>; MAX_PLY + 1],
    /// Accumulators up to this ply are current. Deeper ones are brought up to date only
    /// when a position is evaluated, since many are cut off before that.
    current: usize,
    killers: [[Move; 2]; MAX_PLY + 1],
    /// Plies where the line being searched passed the turn.
    passed: [bool; MAX_PLY + 1],
    /// How often a quiet move, by side and squares, has caused a cutoff.
    history: Box<[[[i32; 64]; 64]; 2]>,
    /// Plies to take off a late quiet move, by depth and by how many moves came before.
    reductions: [[i32; 64]; 64],
    /// By ply, a move to leave out while testing whether any other comes close to it.
    excluded: [Move; MAX_PLY + 1],
    root_best: Move,
    /// Nodes spent below the best root move of this depth.
    root_best_nodes: u64,
}

impl Searcher {
    pub fn new(megabytes: usize) -> Self {
        let blank = NETWORK.refresh(&Board::start());
        Searcher {
            table: Table::new(megabytes),
            hand_eval: false,
            verbose: false,
            nodes: 0,
            limits: Limits::default(),
            start: Instant::now(),
            stopped: false,
            line: Vec::new(),
            accumulators: vec![blank; MAX_PLY + 1],
            changes: [None; MAX_PLY + 1],
            current: 0,
            killers: [[Move::NONE; 2]; MAX_PLY + 1],
            passed: [false; MAX_PLY + 1],
            history: Box::new([[[0; 64]; 64]; 2]),
            reductions: std::array::from_fn(|depth| {
                std::array::from_fn(|tried| {
                    let size = (depth.max(1) as f32).ln() * (tried.max(1) as f32).ln();
                    (0.75 + size / 2.25) as i32
                })
            }),
            excluded: [Move::NONE; MAX_PLY + 1],
            root_best: Move::NONE,
            root_best_nodes: 0,
        }
    }

    /// Forgets everything learned from earlier games.
    pub fn new_game(&mut self) {
        self.table.clear();
        self.history.iter_mut().flatten().flatten().for_each(|h| *h = 0);
    }

    /// `history` holds the hashes of earlier positions in the game, oldest first.
    pub fn search(&mut self, board: &Board, history: &[u64], limits: Limits) -> Report {
        self.start = Instant::now();
        self.nodes = 0;
        self.stopped = false;
        self.limits = limits;
        self.line = history.to_vec();
        self.line.push(board.hash);
        self.accumulators[0] = NETWORK.refresh(board);
        self.current = 0;
        self.killers = [[Move::NONE; 2]; MAX_PLY + 1];
        self.passed = [false; MAX_PLY + 1];
        // What worked last move is a hint for this one, but a fading one.
        self.history.iter_mut().flatten().flatten().for_each(|h| *h /= 2);

        // Fall back to any legal move, in case time runs out inside depth 1.
        let fallback = generate(board, false).iter().copied().find(|&m| board.play(m).is_some());
        let mut report = Report { best: fallback.unwrap_or(Move::NONE), score: 0, depth: 0, nodes: 0 };
        if fallback.is_none() {
            return report;
        }

        // Depths in a row that kept the same best move.
        let mut stable = 0;
        'deepening: for depth in 1..=self.limits.depth.unwrap_or(100).min(MAX_PLY as i32 - 1) {
            // Iterative deepening normally changes the score by little. Search
            // a narrow window around the last completed score, widening the
            // failing side until we have an exact score.
            let aspirating = depth >= 5 && report.score.abs() < MATE_BOUND;
            let (last_best, last_score, nodes_before) = (report.best, report.score, self.nodes);
            let mut delta = 25;
            let mut alpha = if aspirating { report.score - delta } else { -INFINITE };
            let mut beta = if aspirating { report.score + delta } else { INFINITE };
            let score = loop {
                self.root_best = Move::NONE;
                let score = self.negamax(board, depth, 0, alpha, beta);
                if self.stopped {
                    // A move from a failed aspiration probe is not a proven
                    // improvement. Keep the last completed iteration instead.
                    if !aspirating && self.root_best != Move::NONE {
                        report.best = self.root_best;
                    }
                    break 'deepening;
                }
                if score <= alpha && alpha > -INFINITE {
                    alpha = (alpha - delta).max(-INFINITE);
                } else if score >= beta && beta < INFINITE {
                    beta = (beta + delta).min(INFINITE);
                } else {
                    if self.root_best != Move::NONE {
                        report.best = self.root_best;
                    }
                    break score;
                }
                delta = (delta * 2).min(INFINITE);
            };
            report.score = score;
            report.depth = depth;
            if self.verbose {
                self.print_info(depth, score, report.best);
            }
            stable = if report.best == last_best { stable + 1 } else { 0 };
            let mut soft = self.limits.soft;
            if depth >= 5 && soft < self.limits.hard {
                let share = self.root_best_nodes as f64 / (self.nodes - nodes_before).max(1) as f64;
                soft = soft.map(|t| t.mul_f64(patience(share, stable, last_score - score)));
            }
            let out_of_time = soft.is_some_and(|t| self.start.elapsed() >= t);
            let mate_found = score.abs() > MATE_BOUND && MATE - score.abs() <= depth;
            if out_of_time || mate_found && self.limits.depth.is_none() {
                break;
            }
        }
        report.nodes = self.nodes;
        report
    }

    fn print_info(&self, depth: i32, score: i32, best: Move) {
        let ms = self.start.elapsed().as_millis().max(1) as u64;
        let score = if score.abs() > MATE_BOUND {
            let plies = MATE - score.abs();
            format!("mate {}", score.signum() * ((plies + 1) / 2))
        } else {
            format!("cp {score}")
        };
        let nps = self.nodes * 1000 / ms;
        println!("info depth {depth} score {score} nodes {} nps {nps} time {ms} pv {best}", self.nodes);
    }

    #[inline]
    fn count_node(&mut self) {
        self.nodes += 1;
        if self.limits.nodes.is_some_and(|n| self.nodes >= n) {
            self.stopped = true;
        }
        if self.nodes % 1024 == 0 && self.limits.hard.is_some_and(|t| self.start.elapsed() >= t) {
            self.stopped = true;
        }
    }

    #[inline]
    fn evaluate(&mut self, b: &Board, ply: usize) -> i32 {
        let score = if self.hand_eval {
            hand::evaluate(b)
        } else {
            while self.current < ply {
                let (before, after) = self.accumulators.split_at_mut(self.current + 1);
                match &self.changes[self.current + 1] {
                    Some(changes) => NETWORK.update(&before[self.current], &mut after[0], changes),
                    None => after[0].clone_from(&before[self.current]),
                }
                self.current += 1;
            }
            NETWORK.evaluate(&self.accumulators[ply], b.stm)
        };
        score.clamp(-MATE_BOUND + 1, MATE_BOUND - 1)
    }

    fn is_draw(&self, b: &Board) -> bool {
        if b.halfmove >= 100 || b.insufficient_material() {
            return true;
        }
        // Only positions since the last capture or pawn move can repeat, and only
        // every second one has the same side to move.
        self.line.iter().rev().skip(2).step_by(2).take(b.halfmove as usize / 2).any(|&h| h == b.hash)
    }

    /// Moves to `next`, one ply deeper. No changes means a pass.
    #[inline]
    fn enter(&mut self, next: &Board, changes: Option<Changes>, ply: usize) {
        self.line.push(next.hash);
        self.changes[ply + 1] = changes;
        self.current = self.current.min(ply);
    }

    fn negamax(&mut self, b: &Board, mut depth: i32, ply: usize, mut alpha: i32, mut beta: i32) -> i32 {
        if ply > 0 {
            if self.is_draw(b) {
                // Checkmate on the hundredth half-move still counts as checkmate.
                let mated = b.halfmove >= 100 && b.in_check() && !self.has_legal_move(b);
                return if mated { ply as i32 - MATE } else { 0 };
            }
            // No line from here can beat a mate already found closer to the root.
            alpha = alpha.max(ply as i32 - MATE);
            beta = beta.min(MATE - ply as i32 - 1);
            if alpha >= beta {
                return alpha;
            }
        }
        if ply >= MAX_PLY {
            return self.evaluate(b, ply);
        }
        let in_check = b.in_check();
        if in_check {
            depth += 1;
        }
        if depth <= 0 {
            return self.quiesce(b, ply, alpha, beta);
        }
        self.count_node();
        if self.stopped {
            return 0;
        }

        let excluded = self.excluded[ply];
        let known = self.table.get(b.hash);
        if let Some(e) = known {
            if ply > 0 && excluded == Move::NONE && e.depth as i32 >= depth {
                let score = from_table(e.score, ply);
                let usable = match e.bound {
                    Bound::Exact => true,
                    Bound::Lower => score >= beta,
                    Bound::Upper => score <= alpha,
                    Bound::None => false,
                };
                if usable {
                    return score;
                }
            }
        }
        let first = known.map_or(Move::NONE, |e| e.mv);

        // Reverse futility pruning: close to the leaves, a position this far above beta will
        // not fall back below it in the few plies left. Only where the window is null, so
        // that the main line is always searched in full.
        let may_cut = ply > 0 && excluded == Move::NONE && !in_check && beta.abs() < MATE_BOUND;
        let standing = if may_cut { self.evaluate(b, ply) } else { 0 };
        if may_cut && depth <= 6 && beta - alpha == 1 && standing - FUTILITY_MARGIN * depth >= beta {
            return standing;
        }

        // Null move pruning: if passing the turn still leaves us above beta, a real move
        // almost surely would too. That fails in zugzwang, which is mostly a pawn-ending
        // problem, so it needs a piece on the board. Never two passes in a row.
        if may_cut && depth >= 3 && !self.passed[ply - 1] && b.has_pieces(b.stm) && standing >= beta {
            let next = b.pass();
            self.enter(&next, None, ply);
            self.passed[ply] = true;
            let score = -self.negamax(&next, depth - 3 - depth / 4, ply + 1, -beta, 1 - beta);
            self.passed[ply] = false;
            self.line.pop();
            if self.stopped {
                return 0;
            }
            if score >= beta {
                // A mate found after passing is not proven, so do not report it as one.
                return if score > MATE_BOUND { beta } else { score };
            }
        }

        // Singular extensions: if every other move falls clearly short of the table's score in a
        // shallower search, the table's move is the only good one, so look one ply deeper at
        // it. If another move beats beta too, this position is almost surely a cutoff anyway.
        let mut extension = 0;
        if let Some(e) = known.filter(|e| {
            ply > 0 && excluded == Move::NONE && depth >= 7 && !in_check && b.could_play(first)
                && e.depth as i32 >= depth - 3 && matches!(e.bound, Bound::Lower | Bound::Exact)
        }) {
            let score = from_table(e.score, ply);
            if score.abs() < MATE_BOUND {
                let target = score - 2 * depth;
                self.excluded[ply] = first;
                let others = self.negamax(b, (depth - 1) / 2, ply, target - 1, target);
                self.excluded[ply] = Move::NONE;
                if self.stopped {
                    return 0;
                }
                if others < target {
                    extension = 1;
                } else if others >= beta && beta - alpha == 1 && others.abs() < MATE_BOUND {
                    return others;
                }
            }
        }

        // The table's move often ends the search here by itself, so the other moves are not
        // even generated until it has been tried.
        let mut listed = !b.could_play(first);
        let mut moves = if listed { generate(b, false) } else { MoveList::only(first) };
        let mut scores = self.order(b, &moves, first, ply);
        let old_alpha = alpha;
        let mut best_score = -INFINITE;
        let mut best = Move::NONE;
        let mut tried = 0;
        let mut upcoming = 0;
        // At shallow cut nodes only, stop spending time on low-ranked quiet
        // moves once enough legal alternatives have failed to beat alpha.
        let quiet_limit = if ply > 0 && !in_check && depth <= 5 && beta - alpha == 1
            && beta.abs() < MATE_BOUND && b.has_pieces(b.stm)
        {
            3 + (depth * depth) as usize
        } else {
            usize::MAX
        };
        let mut searched_quiets = [Move::NONE; 256];
        let mut quiet_count = 0;

        loop {
            let i = upcoming;
            upcoming += 1;
            if i == 1 && !listed {
                moves = generate(b, false);
                scores = self.order(b, &moves, first, ply);
                pick(&mut moves, &mut scores, 0);
                listed = true;
            }
            if i >= moves.len() {
                break;
            }
            let m = pick(&mut moves, &mut scores, i);
            if m == excluded {
                continue;
            }
            // The next position will be looked up in the table, which is usually far away in
            // memory. Asking for it before playing the move hides much of the wait.
            self.table.prefetch(b.hash_after(m));
            let Some((next, changes)) = b.play(m) else { continue };
            if is_quiet(b, m) {
                // Preserve checks, all promotions, killers, the table move,
                // and potential escapes from a forced mate.
                if tried >= quiet_limit && best_score > -MATE_BOUND && scores[i] <= HISTORY_LIMIT
                    && m.promotion().is_none() && !next.in_check()
                {
                    continue;
                }
                searched_quiets[quiet_count] = m;
                quiet_count += 1;
            }
            let nodes_before = self.nodes;
            self.enter(&next, Some(changes), ply);
            // Late move reductions: moves are ordered best first, so a quiet move far down
            // the list rarely matters. Look at it less deeply, only asking whether it beats
            // alpha, and search it properly if it does. Killer moves and captures that do
            // not lose material score above HISTORY_LIMIT and are left alone.
            let reduction = if depth >= 3 && tried >= 3 && !in_check && scores[i] <= HISTORY_LIMIT && !next.in_check() {
                self.reductions[depth.min(63) as usize][tried.min(63)]
            } else {
                0
            };
            tried += 1;
            // Principal variation search: the first legal move gets the whole window.
            // Later moves only have to prove they can beat alpha; use a narrow window
            // first, then get an exact score if they improve the PV without cutting off.
            let mut score;
            if tried == 1 {
                score = -self.negamax(&next, depth - 1 + extension, ply + 1, -beta, -alpha);
            } else {
                score = -self.negamax(&next, depth - 1 - reduction, ply + 1, -alpha - 1, -alpha);
                if !self.stopped && reduction > 0 && score > alpha {
                    // A reduced-depth fail-high is only a hint. Verify at full depth.
                    score = -self.negamax(&next, depth - 1, ply + 1, -alpha - 1, -alpha);
                }
                if !self.stopped && score > alpha && score < beta {
                    score = -self.negamax(&next, depth - 1, ply + 1, -beta, -alpha);
                }
            }
            self.line.pop();
            if self.stopped {
                return 0;
            }
            if score > best_score {
                best_score = score;
                best = m;
                if ply == 0 {
                    self.root_best = m;
                    self.root_best_nodes = self.nodes - nodes_before;
                }
            }
            alpha = alpha.max(score);
            if alpha >= beta {
                if is_quiet(b, m) {
                    if self.killers[ply][0] != m {
                        self.killers[ply] = [m, self.killers[ply][0]];
                    }
                    let bonus = (depth * depth).min(400);
                    self.credit(b.stm, m, bonus);
                    // The quiet moves tried before this one were worse, so mark them down.
                    for &earlier in &searched_quiets[..quiet_count - 1] {
                        self.credit(b.stm, earlier, -bonus);
                    }
                }
                break;
            }
        }

        if best == Move::NONE {
            // With a move left out, having no others is not mate or stalemate.
            if excluded != Move::NONE {
                return old_alpha;
            }
            return if in_check { ply as i32 - MATE } else { 0 };
        }
        if excluded != Move::NONE {
            return best_score;
        }
        let bound = if best_score >= beta {
            Bound::Lower
        } else if best_score > old_alpha {
            Bound::Exact
        } else {
            Bound::Upper
        };
        let score = to_table(best_score, ply);
        self.table.put(Entry { key: b.hash, mv: best, score, depth: depth.min(127) as i8, bound });
        best_score
    }

    /// Searches captures only, so that no position is judged in the middle of a trade.
    fn quiesce(&mut self, b: &Board, ply: usize, mut alpha: i32, beta: i32) -> i32 {
        self.count_node();
        if self.stopped {
            return 0;
        }
        let mut best = self.evaluate(b, ply);
        if best >= beta || ply >= MAX_PLY {
            return best;
        }
        alpha = alpha.max(best);
        let mut moves = generate(b, true);
        let mut scores = self.order(b, &moves, Move::NONE, ply);
        for i in 0..moves.len() {
            let m = pick(&mut moves, &mut scores, i);
            // Captures that lose material come last, and standing pat is better than them.
            if scores[i] < 0 {
                break;
            }
            let Some((next, changes)) = b.play(m) else { continue };
            self.enter(&next, Some(changes), ply);
            let score = -self.quiesce(&next, ply + 1, -beta, -alpha);
            self.line.pop();
            if self.stopped {
                return 0;
            }
            best = best.max(score);
            alpha = alpha.max(score);
            if alpha >= beta {
                break;
            }
        }
        best
    }

    /// Moves a history score toward its limit. The closer it is, the smaller the step.
    fn credit(&mut self, color: usize, m: Move, bonus: i32) {
        let h = &mut self.history[color][m.from()][m.to()];
        *h += bonus - *h * bonus.abs() / HISTORY_LIMIT;
    }

    fn has_legal_move(&self, b: &Board) -> bool {
        generate(b, false).iter().any(|&m| b.play(m).is_some())
    }

    /// Table move, then captures (biggest victim, smallest attacker), killers, the rest by
    /// history, and last the captures that lose material once the exchange is played out.
    fn order(&self, b: &Board, moves: &[Move], first: Move, ply: usize) -> [i32; 256] {
        let mut scores = [0; 256];
        for (score, &m) in scores.iter_mut().zip(moves) {
            *score = if m == first {
                1_000_000
            } else if b.is_capture(m) || m.promotion() == Some(QUEEN) {
                let victim = b.squares[m.to()];
                let victim = if victim == EMPTY { 0 } else { victim as i32 % 6 };
                let promotion = m.promotion().unwrap_or(0) as i32;
                let base = if b.wins_exchange(m, 0) { 10_000 } else { LOSING_CAPTURE };
                base + (victim + promotion) * 10 - b.squares[m.from()] as i32 % 6
            } else if self.killers[ply][0] == m {
                9_000
            } else if self.killers[ply][1] == m {
                8_000
            } else {
                self.history[b.stm][m.from()][m.to()]
            };
        }
        scores
    }
}

/// How much of the planned time to use. Less when one move takes most of the effort (`share`)
/// and has stayed best for several depths, more when the choice changes or the score drops.
fn patience(share: f64, stable: usize, drop: i32) -> f64 {
    let calm = [1.4, 1.2, 1.0, 0.9, 0.85][stable.min(4)];
    let alarm = 1.0 + drop.clamp(0, 50) as f64 / 100.0;
    ((1.8 - share) * calm * alarm).clamp(0.5, 2.5)
}

fn is_quiet(b: &Board, m: Move) -> bool {
    !b.is_capture(m) && m.promotion() != Some(QUEEN)
}

/// Swaps the best remaining move into place `i` and returns it.
#[inline]
fn pick(moves: &mut [Move], scores: &mut [i32; 256], i: usize) -> Move {
    let mut best = i;
    for j in i + 1..moves.len() {
        if scores[j] > scores[best] {
            best = j;
        }
    }
    moves.swap(i, best);
    scores.swap(i, best);
    moves[i]
}

/// Mate scores count plies from the root. The table counts them from the position itself.
fn to_table(score: i32, ply: usize) -> i16 {
    let ply = ply as i32;
    (if score > MATE_BOUND { score + ply } else if score < -MATE_BOUND { score - ply } else { score }) as i16
}

fn from_table(score: i16, ply: usize) -> i32 {
    let (score, ply) = (score as i32, ply as i32);
    if score > MATE_BOUND { score - ply } else if score < -MATE_BOUND { score + ply } else { score }
}
