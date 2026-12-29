//! Position, moves, FEN, and making a move. Squares run a1 = 0 to h8 = 63.

use crate::attacks;
use crate::rng::Rng;
use std::fmt;

pub const WHITE: usize = 0;
pub const BLACK: usize = 1;

pub const PAWN: usize = 0;
pub const KNIGHT: usize = 1;
pub const BISHOP: usize = 2;
pub const ROOK: usize = 3;
pub const QUEEN: usize = 4;
pub const KING: usize = 5;

/// Mailbox value for an empty square. Otherwise `color * 6 + kind`.
pub const EMPTY: u8 = 12;
const NO_EP: u8 = 64;
/// Rough piece values for weighing exchanges. The king's is never used up: it may only
/// capture when nothing can capture back.
const EXCHANGE_VALUE: [i32; 6] = [100, 320, 330, 500, 950, 0];

pub const START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

/// From-square, to-square and a flag packed in 16 bits. Zero means "no move".
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Move(pub u16);

pub const QUIET: u16 = 0;
pub const DOUBLE: u16 = 1;
pub const CASTLE: u16 = 2;
pub const EN_PASSANT: u16 = 3;
/// Promotions are `PROMOTE + kind`, for kind KNIGHT to QUEEN.
pub const PROMOTE: u16 = 8;

impl Move {
    pub const NONE: Move = Move(0);

    #[inline]
    pub fn new(from: usize, to: usize, flag: u16) -> Move {
        Move(from as u16 | (to as u16) << 6 | flag << 12)
    }
    #[inline]
    pub fn from(self) -> usize {
        (self.0 & 63) as usize
    }
    #[inline]
    pub fn to(self) -> usize {
        (self.0 >> 6 & 63) as usize
    }
    #[inline]
    pub fn flag(self) -> u16 {
        self.0 >> 12
    }
    #[inline]
    pub fn promotion(self) -> Option<usize> {
        (self.flag() >= PROMOTE).then(|| (self.flag() - PROMOTE) as usize)
    }
}

fn square_name(sq: usize) -> String {
    format!("{}{}", (b'a' + sq as u8 % 8) as char, sq / 8 + 1)
}

impl fmt::Display for Move {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if *self == Move::NONE {
            return write!(f, "0000");
        }
        write!(f, "{}{}", square_name(self.from()), square_name(self.to()))?;
        match self.promotion() {
            Some(kind) => write!(f, "{}", b"pnbrqk"[kind] as char),
            None => Ok(()),
        }
    }
}

struct Keys {
    piece: [[u64; 64]; 12],
    castling: [u64; 16],
    ep_file: [u64; 8],
    black: u64,
}

static KEYS: Keys = make_keys();

const fn make_keys() -> Keys {
    let mut k = Keys { piece: [[0; 64]; 12], castling: [0; 16], ep_file: [0; 8], black: 0 };
    let mut state = 0xC4E55;
    let mut i = 0;
    while i < 12 * 64 {
        let (s, out) = Rng::step(state);
        state = s;
        k.piece[i / 64][i % 64] = out;
        i += 1;
    }
    i = 0;
    while i < 16 {
        let (s, out) = Rng::step(state);
        state = s;
        k.castling[i] = out;
        i += 1;
    }
    i = 0;
    while i < 8 {
        let (s, out) = Rng::step(state);
        state = s;
        k.ep_file[i] = out;
        i += 1;
    }
    k.black = Rng::step(state).1;
    k
}

/// Pieces that a move put on or took off the board, so the network can update its
/// first layer instead of recomputing it. Entries are (piece, square).
#[derive(Clone, Copy, Default)]
pub struct Changes {
    pub added: [(u8, u8); 2],
    pub removed: [(u8, u8); 2],
    pub n_added: usize,
    pub n_removed: usize,
}

#[derive(Clone)]
pub struct Board {
    pub kinds: [u64; 6],
    pub colors: [u64; 2],
    pub squares: [u8; 64],
    pub hash: u64,
    pub stm: usize,
    /// Bits: 1 white short, 2 white long, 4 black short, 8 black long.
    pub castling: u8,
    /// Set only when an enemy pawn stands ready to capture, so that equal positions
    /// hash the same.
    pub ep: u8,
    pub halfmove: u8,
    pub fullmove: u16,
}

/// Castling rights that survive a move touching each square.
fn rights_kept(sq: usize) -> u8 {
    match sq {
        0 => !2,
        4 => !3,
        7 => !1,
        56 => !8,
        60 => !12,
        63 => !4,
        _ => !0,
    }
}

impl Board {
    pub fn start() -> Board {
        Board::from_fen(START_FEN).unwrap()
    }

    pub fn from_fen(fen: &str) -> Result<Board, String> {
        let mut b = Board {
            kinds: [0; 6],
            colors: [0; 2],
            squares: [EMPTY; 64],
            hash: 0,
            stm: WHITE,
            castling: 0,
            ep: NO_EP,
            halfmove: 0,
            fullmove: 1,
        };
        let mut parts = fen.split_whitespace();
        let placement = parts.next().ok_or("empty FEN")?;
        let (mut file, mut rank) = (0usize, 7usize);
        for c in placement.chars() {
            match c {
                '/' => {
                    rank = rank.checked_sub(1).ok_or("too many ranks")?;
                    file = 0;
                }
                '1'..='8' => file += c as usize - '0' as usize,
                _ => {
                    let kind = "pnbrqk".find(c.to_ascii_lowercase()).ok_or("bad piece")?;
                    if file > 7 {
                        return Err("rank too long".into());
                    }
                    let color = c.is_ascii_lowercase() as usize;
                    b.put((color * 6 + kind) as u8, rank * 8 + file);
                    file += 1;
                }
            }
        }
        for color in [WHITE, BLACK] {
            if (b.kinds[KING] & b.colors[color]).count_ones() != 1 {
                return Err("each side needs exactly one king".into());
            }
        }
        if parts.next() == Some("b") {
            b.stm = BLACK;
        }
        for c in parts.next().unwrap_or("-").chars() {
            // A right counts only if the king and rook are still at home.
            let (bit, king, rook, color) = match c {
                'K' => (1, 4, 7, WHITE),
                'Q' => (2, 4, 0, WHITE),
                'k' => (4, 60, 63, BLACK),
                'q' => (8, 60, 56, BLACK),
                _ => continue,
            };
            if b.squares[king] as usize == color * 6 + KING && b.squares[rook] as usize == color * 6 + ROOK {
                b.castling |= bit;
            }
        }
        let ep = parts.next().unwrap_or("-").as_bytes();
        if ep.len() == 2 && (b'a'..=b'h').contains(&ep[0]) && (ep[1] == b'3' || ep[1] == b'6') {
            let sq = (ep[1] - b'1') as usize * 8 + (ep[0] - b'a') as usize;
            b.set_ep(sq);
        }
        b.halfmove = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        b.fullmove = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
        b.hash = b.compute_hash();
        Ok(b)
    }

    pub fn fen(&self) -> String {
        let mut s = String::new();
        for rank in (0..8).rev() {
            let mut gap = 0;
            for file in 0..8 {
                let p = self.squares[rank * 8 + file];
                if p == EMPTY {
                    gap += 1;
                    continue;
                }
                if gap > 0 {
                    s += &gap.to_string();
                    gap = 0;
                }
                s.push(b"PNBRQKpnbrqk"[p as usize] as char);
            }
            if gap > 0 {
                s += &gap.to_string();
            }
            if rank > 0 {
                s.push('/');
            }
        }
        s += if self.stm == WHITE { " w " } else { " b " };
        for (i, c) in "KQkq".chars().enumerate() {
            if self.castling >> i & 1 == 1 {
                s.push(c);
            }
        }
        if self.castling == 0 {
            s.push('-');
        }
        let ep = if self.ep == NO_EP { "-".into() } else { square_name(self.ep as usize) };
        format!("{s} {ep} {} {}", self.halfmove, self.fullmove)
    }

    pub fn compute_hash(&self) -> u64 {
        let mut h = KEYS.castling[self.castling as usize];
        for (sq, &p) in self.squares.iter().enumerate() {
            if p != EMPTY {
                h ^= KEYS.piece[p as usize][sq];
            }
        }
        if self.ep != NO_EP {
            h ^= KEYS.ep_file[self.ep as usize % 8];
        }
        if self.stm == BLACK {
            h ^= KEYS.black;
        }
        h
    }

    #[inline]
    pub fn occupied(&self) -> u64 {
        self.colors[0] | self.colors[1]
    }
    #[inline]
    pub fn of(&self, color: usize, kind: usize) -> u64 {
        self.colors[color] & self.kinds[kind]
    }
    #[inline]
    pub fn king_square(&self, color: usize) -> usize {
        self.of(color, KING).trailing_zeros() as usize
    }
    #[inline]
    pub fn ep_square(&self) -> Option<usize> {
        (self.ep != NO_EP).then_some(self.ep as usize)
    }

    #[inline]
    fn put(&mut self, piece: u8, sq: usize) {
        let bit = 1u64 << sq;
        self.squares[sq] = piece;
        self.kinds[piece as usize % 6] |= bit;
        self.colors[piece as usize / 6] |= bit;
        self.hash ^= KEYS.piece[piece as usize][sq];
    }

    #[inline]
    fn take(&mut self, sq: usize) -> u8 {
        let piece = self.squares[sq];
        let bit = 1u64 << sq;
        self.squares[sq] = EMPTY;
        self.kinds[piece as usize % 6] ^= bit;
        self.colors[piece as usize / 6] ^= bit;
        self.hash ^= KEYS.piece[piece as usize][sq];
        piece
    }

    fn set_ep(&mut self, sq: usize) {
        // Attacks from the target square as the side that just moved land on the
        // squares an enemy pawn would capture from.
        if attacks::pawn(self.stm ^ 1, sq) & self.of(self.stm, PAWN) != 0 {
            self.ep = sq as u8;
        }
    }

    /// Whether `by` attacks `sq`.
    pub fn attacked(&self, sq: usize, by: usize) -> bool {
        let occ = self.occupied();
        attacks::pawn(by ^ 1, sq) & self.of(by, PAWN) != 0
            || attacks::knight(sq) & self.of(by, KNIGHT) != 0
            || attacks::king(sq) & self.of(by, KING) != 0
            || attacks::bishop(sq, occ) & (self.of(by, BISHOP) | self.of(by, QUEEN)) != 0
            || attacks::rook(sq, occ) & (self.of(by, ROOK) | self.of(by, QUEEN)) != 0
    }

    /// Every piece of either color that attacks `sq`, if only `occ` were on the board.
    fn attackers(&self, sq: usize, occ: u64) -> u64 {
        let diagonal = self.kinds[BISHOP] | self.kinds[QUEEN];
        let straight = self.kinds[ROOK] | self.kinds[QUEEN];
        let attackers = attacks::pawn(BLACK, sq) & self.of(WHITE, PAWN)
            | attacks::pawn(WHITE, sq) & self.of(BLACK, PAWN)
            | attacks::knight(sq) & self.kinds[KNIGHT]
            | attacks::king(sq) & self.kinds[KING]
            | attacks::bishop(sq, occ) & diagonal
            | attacks::rook(sq, occ) & straight;
        attackers & occ
    }

    /// Static exchange evaluation: whether `m` comes out at least `threshold` ahead when
    /// both sides keep recapturing on its target square, cheapest piece first, and either
    /// may stop. Pins are ignored.
    pub fn wins_exchange(&self, m: Move, threshold: i32) -> bool {
        if m.flag() == CASTLE {
            return threshold <= 0;
        }
        let (from, to) = (m.from(), m.to());
        let mut occ = self.occupied() ^ (1 << from);
        let mut gained = match self.squares[to] {
            EMPTY => 0,
            victim => EXCHANGE_VALUE[victim as usize % 6],
        };
        if m.flag() == EN_PASSANT {
            gained = EXCHANGE_VALUE[PAWN];
            occ ^= 1 << (to ^ 8);
        }
        let mut standing = self.squares[from] as usize % 6;
        if let Some(kind) = m.promotion() {
            gained += EXCHANGE_VALUE[kind] - EXCHANGE_VALUE[PAWN];
            standing = kind;
        }
        // `balance` is how far the side that just captured is above what it needs.
        let mut balance = gained - threshold;
        if balance < 0 {
            return false;
        }
        // Even losing the piece for nothing is good enough.
        balance -= EXCHANGE_VALUE[standing];
        if balance >= 0 {
            return true;
        }
        occ |= 1 << to;
        let mut side = self.stm ^ 1;
        let mut attackers = self.attackers(to, occ);
        // `balance` now belongs to the side that has just moved and assumes that its piece
        // is taken. Whoever cannot, or need not, capture again loses the argument.
        loop {
            attackers &= occ;
            let own = attackers & self.colors[side];
            if own == 0 {
                break;
            }
            let kind = (PAWN..=KING).find(|&k| own & self.kinds[k] != 0).unwrap();
            if kind == KING && attackers & self.colors[side ^ 1] != 0 {
                break;
            }
            let piece = own & self.kinds[kind];
            occ ^= piece & piece.wrapping_neg();
            // Pieces lined up behind the one that moved can now join in.
            if matches!(kind, PAWN | BISHOP | QUEEN) {
                attackers |= attacks::bishop(to, occ) & (self.kinds[BISHOP] | self.kinds[QUEEN]);
            }
            if matches!(kind, ROOK | QUEEN) {
                attackers |= attacks::rook(to, occ) & (self.kinds[ROOK] | self.kinds[QUEEN]);
            }
            side ^= 1;
            balance = -balance - 1 - EXCHANGE_VALUE[kind];
            if balance >= 0 {
                break;
            }
        }
        side != self.stm
    }

    #[inline]
    pub fn in_check(&self) -> bool {
        self.attacked(self.king_square(self.stm), self.stm ^ 1)
    }

    #[inline]
    pub fn is_capture(&self, m: Move) -> bool {
        self.squares[m.to()] != EMPTY || m.flag() == EN_PASSANT
    }

    /// A cheap check on a move remembered for this position: one of our pieces goes
    /// somewhere we do not already stand.
    #[inline]
    pub fn could_play(&self, m: Move) -> bool {
        m != Move::NONE && self.colors[self.stm] >> m.from() & 1 == 1 && self.colors[self.stm] >> m.to() & 1 == 0
    }

    /// The hash after an ordinary move, without playing it. Wrong after castling, en passant,
    /// promotion, or a change of castling or en passant rights, so it is only good for hints.
    #[inline]
    pub fn hash_after(&self, m: Move) -> u64 {
        let (piece, victim) = (self.squares[m.from()] as usize, self.squares[m.to()]);
        let mut hash = self.hash ^ KEYS.black ^ KEYS.piece[piece][m.from()] ^ KEYS.piece[piece][m.to()];
        if victim != EMPTY {
            hash ^= KEYS.piece[victim as usize][m.to()];
        }
        hash
    }

    /// Plays a pseudo-legal move on a copy. Returns None if it leaves the king in check.
    pub fn play(&self, m: Move) -> Option<(Board, Changes)> {
        let mut b = self.clone();
        let mut ch = Changes::default();
        let (from, to, us) = (m.from(), m.to(), self.stm);

        fn remove(b: &mut Board, ch: &mut Changes, sq: usize) -> u8 {
            let piece = b.take(sq);
            ch.removed[ch.n_removed] = (piece, sq as u8);
            ch.n_removed += 1;
            piece
        }
        fn add(b: &mut Board, ch: &mut Changes, piece: u8, sq: usize) {
            b.put(piece, sq);
            ch.added[ch.n_added] = (piece, sq as u8);
            ch.n_added += 1;
        }

        b.halfmove = b.halfmove.saturating_add(1);
        if self.squares[to] != EMPTY {
            remove(&mut b, &mut ch, to);
            b.halfmove = 0;
        }
        if m.flag() == EN_PASSANT {
            remove(&mut b, &mut ch, to ^ 8);
        }
        let piece = remove(&mut b, &mut ch, from);
        if piece as usize % 6 == PAWN {
            b.halfmove = 0;
        }
        let placed = m.promotion().map_or(piece, |kind| (us * 6 + kind) as u8);
        add(&mut b, &mut ch, placed, to);
        if m.flag() == CASTLE {
            let (rook_from, rook_to) = if to > from { (to + 1, to - 1) } else { (to - 2, to + 1) };
            let rook = remove(&mut b, &mut ch, rook_from);
            add(&mut b, &mut ch, rook, rook_to);
        }
        if b.attacked(b.king_square(us), us ^ 1) {
            return None;
        }

        b.hash ^= KEYS.castling[b.castling as usize];
        b.castling &= rights_kept(from) & rights_kept(to);
        b.hash ^= KEYS.castling[b.castling as usize];
        if b.ep != NO_EP {
            b.hash ^= KEYS.ep_file[b.ep as usize % 8];
            b.ep = NO_EP;
        }
        b.stm ^= 1;
        b.hash ^= KEYS.black;
        if m.flag() == DOUBLE {
            b.set_ep(to ^ 8);
            if b.ep != NO_EP {
                b.hash ^= KEYS.ep_file[b.ep as usize % 8];
            }
        }
        b.fullmove += (us == BLACK) as u16;
        Some((b, ch))
    }

    /// The same position with the other side to move, as if this side had passed.
    /// Must not be called in check.
    pub fn pass(&self) -> Board {
        let mut b = self.clone();
        if b.ep != NO_EP {
            b.hash ^= KEYS.ep_file[b.ep as usize % 8];
            b.ep = NO_EP;
        }
        b.stm ^= 1;
        b.hash ^= KEYS.black;
        // Nothing before a pass can really be repeated after it.
        b.halfmove = 0;
        b
    }

    /// Whether `color` has anything besides pawns and its king.
    pub fn has_pieces(&self, color: usize) -> bool {
        self.colors[color] & !(self.kinds[PAWN] | self.kinds[KING]) != 0
    }

    /// True when neither side can ever mate: bare kings, or one knight or bishop.
    pub fn insufficient_material(&self) -> bool {
        self.kinds[PAWN] | self.kinds[ROOK] | self.kinds[QUEEN] == 0 && self.occupied().count_ones() <= 3
    }
}
