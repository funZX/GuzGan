//! Chess game state backed by shakmaty.
//!
//! [`GameState`] retains its initial position and
//! advances through validated moves, keeping three parallel histories in
//! lock-step: SAN (PGN movetext), mode-aware UCI move tokens (engine
//! position commands) and move numbers (PGN numbering).
//!
//! Outcome detection covers every way a GuzGan game can end:
//! board-decided results (checkmate, stalemate, insufficient material,
//! threefold repetition, 50-move rule) come from [`GameState::outcome`]
//! and the pure [`position_outcome`] helper; externally decided results
//! (timeout, resignation, agreed draws, abandonment) are modelled by
//! [`GameOutcome`].
//! All detection helpers are pure functions over a [`Chess`] position, so
//! tests inject arbitrary positions via [`chess_from_fen`] instead of
//! scripting long games.
//!
//! Takebacks (user decision 7) are unlimited and allowed only on the
//! player's turn: [`GameState::take_back`] drops the player's last
//! move together with the engine's reply and rebuilds the state by
//! replaying the remaining UCI history from the starting position.

// dead_code note: the FEN-injection seam `chess_from_fen` (with its
// `InvalidFen` error variant) and the history/picker queries
// `move_numbers`, `uci_moves_line` and `promotion_roles` are test-facing
// only — the outcome-detection tests inject arbitrary positions through
// the FEN seam instead of scripting long games, and the accessors pin
// exactly what the PGN numbering, the engine wire line and the promotion
// picker read. Production drives the game through `apply_uci` /
// `apply_move`, `move_from_to` / `is_promotion` and the two histories.
// Binary crate: `pub` alone does not make them reachable from outside,
// so the lint is silenced here, scoped to this module only.
#![allow(dead_code)]

use std::collections::HashMap;
use std::fmt;

use shakmaty::fen::{Epd, Fen};
use shakmaty::san::{San, SanPlus};
use shakmaty::uci::UciMove;
use shakmaty::{
    CastlingMode, Chess, Color, EnPassantMode, File, Move, MoveList, Position, Role, Square,
};

/// Failures reported at this module's input boundaries.
///
/// Hand-rolled instead of pulling in `thiserror` to keep the dependency
/// tree minimal; each variant carries the offending input so messages are
/// actionable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GameError {
    /// The string is not syntactically valid UCI, e.g. `e2e9`.
    InvalidUci(String),
    /// The move is well-formed but illegal in the current position, e.g.
    /// `e2e5` from the startpos.
    IllegalMove(String),
    /// The FEN string does not describe a legal chess position.
    InvalidFen(String),
    /// The string is not a legal SAN move in the current position.
    InvalidSan(String),
    /// The Scharnagl index is outside the Chess960 range `0..960`.
    InvalidScharnaglIndex(usize),
}

impl fmt::Display for GameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GameError::InvalidUci(uci) => write!(f, "invalid UCI move syntax: `{uci}`"),
            GameError::IllegalMove(m) => write!(f, "illegal move in the current position: `{m}`"),
            GameError::InvalidFen(fen) => write!(f, "invalid FEN position: `{fen}`"),
            GameError::InvalidSan(san) => {
                write!(f, "invalid SAN move in the current position: `{san}`")
            }
            GameError::InvalidScharnaglIndex(index) => {
                write!(f, "invalid Scharnagl index `{index}` (expected 0..960)")
            }
        }
    }
}

impl std::error::Error for GameError {}

/// Why a takeback was refused.
///
/// Takebacks are unlimited but only allowed on the player's turn (user
/// decision 7); a refusal never mutates the game state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakebackError {
    /// It is `turn`'s turn, not the player's — the engine is to move or
    /// still thinking about its reply.
    NotPlayerTurn {
        /// The side that is actually to move.
        turn: Color,
    },
    /// There is no player ply to undo: the history is empty (the player
    /// is White), or the engine made the only move so far and the player
    /// (Black) has not replied yet.
    NothingToUndo,
}

/// A player's intended move, independent of the position in which it was
/// chosen. Premoves are resolved against the position after the engine replies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PremoveIntent {
    /// Origin square selected by the player.
    pub from: Square,
    /// Intended destination square.
    pub to: Square,
    /// Exact promotion role, or `None` for a non-promotion.
    pub promotion: Option<Role>,
}

impl fmt::Display for TakebackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TakebackError::NotPlayerTurn { turn } => {
                write!(f, "cannot take back while it is {turn}'s turn")
            }
            TakebackError::NothingToUndo => {
                write!(f, "cannot take back: no player move to undo yet")
            }
        }
    }
}

impl std::error::Error for TakebackError {}

/// Why a side won; drives the PGN `Termination` header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WinReason {
    /// Checkmate on the board.
    Mate,
    /// The opponent's clock fell while this side could still mate.
    Timeout,
    /// The opponent resigned.
    Resignation,
}

/// Why the game was drawn; drives the PGN `Termination` header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawReason {
    /// No legal moves while not in check.
    Stalemate,
    /// Neither side can force mate with the remaining material.
    InsufficientMaterial,
    /// The same position occurred for the third time (automatic, like
    /// lichess).
    ThreefoldRepetition,
    /// 100 halfmoves without a pawn move or a capture.
    FiftyMoveRule,
    /// A flag fell, but the opponent has no mating material.
    TimeoutInsufficientMaterial,
    /// The engine accepted the player's draw offer (user decision 8:
    /// the engine judges by its own evaluation and accepts iff it is
    /// within 30cp and no mate is forced). PGN `Termination "agreed"`.
    Agreed,
}

/// How a GuzGan game ended, with the derived PGN metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameOutcome {
    /// `winner` won the game for `reason`.
    Win {
        winner: Color,
        reason: WinReason,
    },
    /// The game was drawn for `reason`.
    Draw {
        reason: DrawReason,
    },
    /// The application was closed mid-game; not a rated result (`Result *`).
    Abandoned,
}

impl GameOutcome {
    /// Outcome when `loser`'s clock falls.
    ///
    /// The flagged player normally loses on time, but the game is drawn
    /// when the opponent has insufficient mating material (K, K+B, K+N
    /// approximation, as on lichess).
    pub fn timeout(pos: &Chess, loser: Color) -> GameOutcome {
        let winner = !loser;
        if has_insufficient_mating_material(pos, winner) {
            GameOutcome::Draw {
                reason: DrawReason::TimeoutInsufficientMaterial,
            }
        } else {
            GameOutcome::Win {
                winner,
                reason: WinReason::Timeout,
            }
        }
    }

    /// Outcome when `loser` resigns.
    pub fn resignation(loser: Color) -> GameOutcome {
        GameOutcome::Win {
            winner: !loser,
            reason: WinReason::Resignation,
        }
    }

    /// The PGN `Result` header value.
    pub fn result_str(&self) -> &'static str {
        match self {
            GameOutcome::Win {
                winner: Color::White,
                ..
            } => "1-0",
            GameOutcome::Win {
                winner: Color::Black,
                ..
            } => "0-1",
            GameOutcome::Draw { .. } => "1/2-1/2",
            GameOutcome::Abandoned => "*",
        }
    }

    /// The PGN `Termination` header value.
    pub fn termination_str(&self) -> &'static str {
        match self {
            GameOutcome::Win {
                reason: WinReason::Mate,
                ..
            }
            | GameOutcome::Draw {
                reason: DrawReason::Stalemate
                | DrawReason::InsufficientMaterial
                | DrawReason::ThreefoldRepetition
                | DrawReason::FiftyMoveRule,
            } => "normal",
            GameOutcome::Draw {
                reason: DrawReason::Agreed,
            } => "agreed",
            GameOutcome::Win {
                reason: WinReason::Timeout,
                ..
            }
            | GameOutcome::Draw {
                reason: DrawReason::TimeoutInsufficientMaterial,
            } => "time forfeit",
            GameOutcome::Win {
                reason: WinReason::Resignation,
                ..
            } => "resignation",
            GameOutcome::Abandoned => "abandoned",
        }
    }

    /// The side that won, if any.
    pub fn winner(&self) -> Option<Color> {
        match self {
            GameOutcome::Win { winner, .. } => Some(*winner),
            GameOutcome::Draw { .. } | GameOutcome::Abandoned => None,
        }
    }
}

/// Whether `color` cannot possibly mate the opponent with its current
/// material (shakmaty's lichess-style K, K+B, K+N approximation).
///
/// Used by the flag rule: a timeout is only a loss if the opponent could
/// still mate.
pub fn has_insufficient_mating_material(pos: &Chess, color: Color) -> bool {
    pos.has_insufficient_material(color)
}

/// Detect the automatic outcome of a position, if the game is over by the
/// rules of chess.
///
/// Pure: `occurrences` is how many times this exact position (piece
/// placement, side to move, castling rights, legal en-passant square) has
/// occurred in the game, including the current one — pass `1` for
/// positions built outside a game. Threefold repetition is an automatic
/// draw from the third occurrence, and the 50-move rule from a halfmove
/// clock of 100, both like lichess.
pub fn position_outcome(pos: &Chess, occurrences: u32) -> Option<GameOutcome> {
    if pos.is_checkmate() {
        Some(GameOutcome::Win {
            winner: !pos.turn(),
            reason: WinReason::Mate,
        })
    } else if pos.is_stalemate() {
        Some(GameOutcome::Draw {
            reason: DrawReason::Stalemate,
        })
    } else if pos.is_insufficient_material() {
        Some(GameOutcome::Draw {
            reason: DrawReason::InsufficientMaterial,
        })
    } else if occurrences >= 3 {
        Some(GameOutcome::Draw {
            reason: DrawReason::ThreefoldRepetition,
        })
    } else if pos.halfmoves() >= 100 {
        Some(GameOutcome::Draw {
            reason: DrawReason::FiftyMoveRule,
        })
    } else {
        None
    }
}

/// Parse a UCI move string and validate it against `pos`.
///
/// Boundary validation for untrusted input (engine `bestmove` lines,
/// tests): syntax errors and illegal moves are distinguished.
pub fn parse_legal_uci(pos: &Chess, uci: &str) -> Result<Move, GameError> {
    let parsed = UciMove::from_ascii(uci.as_bytes())
        .map_err(|_| GameError::InvalidUci(uci.to_owned()))?;
    parsed
        .to_move(pos)
        .map_err(|_| GameError::IllegalMove(uci.to_owned()))
}

/// Parse a SAN move and validate it against `pos`.
///
/// The position carries its castling mode, so `O-O` resolves to the
/// appropriate Chess960 or standard castle without changing SAN spelling.
pub fn parse_legal_san(pos: &Chess, san: &str) -> Result<Move, GameError> {
    let parsed =
        San::from_ascii(san.as_bytes()).map_err(|_| GameError::InvalidSan(san.to_owned()))?;
    parsed
        .to_move(pos)
        .map_err(|_| GameError::InvalidSan(san.to_owned()))
}

/// Build a [`Chess`] position from a FEN string, rejecting anything that
/// is not a legal position.
pub fn chess_from_fen(fen: &str) -> Result<Chess, GameError> {
    chess_from_fen_with_mode(fen, CastlingMode::Standard)
}

/// Build a [`Chess`] position from a FEN string using `castling_mode`.
pub fn chess_from_fen_with_mode(
    fen: &str,
    castling_mode: CastlingMode,
) -> Result<Chess, GameError> {
    fen.parse::<Fen>()
        .map_err(|_| GameError::InvalidFen(fen.to_owned()))?
        .into_position(castling_mode)
        .map_err(|_| GameError::InvalidFen(fen.to_owned()))
}

/// Construct the Chess960 starting position identified by its Scharnagl index.
///
/// The back rank is mapped locally; FEN parsing only validates the resulting
/// position and installs Chess960 castling rights.
pub fn chess960_from_scharnagl(index: usize) -> Result<Chess, GameError> {
    if index >= 960 {
        return Err(GameError::InvalidScharnaglIndex(index));
    }

    let back_rank = scharnagl_back_rank(index);
    let white_rank: String = back_rank.iter().map(|role| role_to_fen(*role)).collect();
    let black_rank = white_rank.to_ascii_lowercase();
    let rooks: Vec<usize> = back_rank
        .iter()
        .enumerate()
        .filter_map(|(file, role)| (*role == Role::Rook).then_some(file))
        .collect();
    let castling = format!(
        "{}{}{}{}",
        char::from(b'A' + rooks[1] as u8),
        char::from(b'A' + rooks[0] as u8),
        char::from(b'a' + rooks[1] as u8),
        char::from(b'a' + rooks[0] as u8),
    );
    let fen = format!("{black_rank}/pppppppp/8/8/8/8/PPPPPPPP/{white_rank} w {castling} - 0 1");

    fen.parse::<Fen>()
        .map_err(|_| GameError::InvalidFen(fen.clone()))?
        .into_position(CastlingMode::Chess960)
        .map_err(|_| GameError::InvalidFen(fen))
}

/// Decode the Scharnagl mixed-radix digits into an orthodox chess back rank.
fn scharnagl_back_rank(index: usize) -> [Role; 8] {
    let mut value = index;
    let mut rank = [None; 8];
    rank[(value % 4) * 2 + 1] = Some(Role::Bishop);
    value /= 4;
    rank[(value % 4) * 2] = Some(Role::Bishop);
    value /= 4;

    place_nth_empty(&mut rank, value % 6, Role::Queen);
    value /= 6;

    let empty_files: Vec<usize> = rank
        .iter()
        .enumerate()
        .filter_map(|(file, role)| role.is_none().then_some(file))
        .collect();
    let (knight_a, knight_b) = KNIGHT_FILE_PAIRS[value];
    rank[empty_files[knight_a]] = Some(Role::Knight);
    rank[empty_files[knight_b]] = Some(Role::Knight);

    let remaining: Vec<usize> = rank
        .iter()
        .enumerate()
        .filter_map(|(file, role)| role.is_none().then_some(file))
        .collect();
    rank[remaining[0]] = Some(Role::Rook);
    rank[remaining[1]] = Some(Role::King);
    rank[remaining[2]] = Some(Role::Rook);

    rank.map(|role| role.expect("Scharnagl decoding fills all back-rank files"))
}

/// Lexicographic placements of two knights among five remaining files.
const KNIGHT_FILE_PAIRS: [(usize, usize); 10] = [
    (0, 1),
    (0, 2),
    (0, 3),
    (0, 4),
    (1, 2),
    (1, 3),
    (1, 4),
    (2, 3),
    (2, 4),
    (3, 4),
];

/// Place a role in the `nth` unoccupied file, counting from the left.
fn place_nth_empty(rank: &mut [Option<Role>; 8], nth: usize, role: Role) {
    let file = rank
        .iter()
        .enumerate()
        .filter_map(|(file, piece)| piece.is_none().then_some(file))
        .nth(nth)
        .expect("Scharnagl digit always selects an empty file");
    rank[file] = Some(role);
}

fn role_to_fen(role: Role) -> char {
    match role {
        Role::King => 'K',
        Role::Queen => 'Q',
        Role::Rook => 'R',
        Role::Bishop => 'B',
        Role::Knight => 'N',
        Role::Pawn => unreachable!("a starting back rank contains no pawns"),
    }
}

/// Repetition key of a position: piece placement, side to move, castling
/// rights and legal en-passant square — the FEN without its counters, as
/// the FIDE repetition rule requires.
fn repetition_key(pos: &Chess) -> String {
    Epd::from_position(pos, EnPassantMode::Legal).to_string()
}

/// The square the moving piece lands on.
///
/// Special-cased for castling: shakmaty's `Move::to()` reports the rook
/// square for `Move::Castle`, but the UI works in king-from → king-to
/// terms (e.g. e1 → g1 for white kingside castling).
fn landing_square(m: Move) -> Square {
    match m {
        Move::Castle { king, rook } => {
            let file = if rook > king { File::G } else { File::C };
            Square::from_coords(file, king.rank())
        }
        _ => m.to(),
    }
}

/// The square used to select a move from the board. Standard castling uses
/// the king's final square; Chess960 castling uses the rook's starting square
/// so the king can still move normally to c1/g1 when that step is legal.
fn move_input_target_square(m: Move, castling_mode: CastlingMode) -> Square {
    match (m, castling_mode) {
        (Move::Castle { rook, .. }, CastlingMode::Chess960) => rook,
        _ => landing_square(m),
    }
}

/// How many plies a takeback keeps in the history, if it is allowed at
/// all.
///
/// Pure validation of the takeback preconditions: the request must
/// arrive on the player's own turn, and the history must hold the
/// player's ply plus the opponent's reply to remove. From the startpos
/// the ply count on the player's turn is even for White and odd for
/// Black, so fewer than two plies means no player ply exists yet — the
/// empty history, or the lone opening ply the engine made as White
/// while the player is Black.
fn takeback_kept_plies(
    player_color: Color,
    turn: Color,
    plies: usize,
) -> Result<usize, TakebackError> {
    if turn != player_color {
        return Err(TakebackError::NotPlayerTurn { turn });
    }
    if plies < 2 {
        return Err(TakebackError::NothingToUndo);
    }
    Ok(plies - 2)
}

/// Rebuild a [`GameState`] by replaying a validated UCI history from its
/// retained initial position.
///
/// Infallible by construction for any prefix of a stored history: every
/// stored move was syntax- and legality-checked when it was played, so
/// replaying the same sequence from the same startpos passes through
/// the same positions. Replaying (instead of un-playing) recomputes the
/// position, halfmove clock, repetition counts, SAN history and move
/// numbers exactly as if the dropped plies had never happened.
fn replay_from_initial_position(
    initial_position: &Chess,
    castling_mode: CastlingMode,
    uci_history: &[String],
) -> GameState {
    let mut game = GameState::from_position(initial_position.clone(), castling_mode);
    for uci in uci_history {
        game.apply_uci(uci)
            .unwrap_or_else(|e| panic!("stored move `{uci}` failed replay: {e}"));
    }
    game
}

/// A game in progress: the current position plus the parallel histories
/// consumed by the engine bridge (UCI) and the PGN writer (SAN + move
/// numbers).
///
/// Games retain their starting position and castling mode so takebacks
/// and review replay from the same position, even after the current board
/// has advanced.
#[derive(Clone, Debug)]
pub struct GameState {
    initial_position: Chess,
    castling_mode: CastlingMode,
    position: Chess,
    san_history: Vec<String>,
    uci_history: Vec<String>,
    move_numbers: Vec<u32>,
    repetition_counts: HashMap<String, u32>,
}

impl Default for GameState {
    fn default() -> Self {
        Self::new()
    }
}

impl GameState {
    /// A fresh game from the standard starting position.
    pub fn new() -> Self {
        Self::from_position(Chess::default(), CastlingMode::Standard)
    }

    /// A fresh game from `initial_position` using the supplied castling
    /// convention. The starting position and mode are retained for replay.
    pub fn from_position(initial_position: Chess, castling_mode: CastlingMode) -> Self {
        let position = initial_position.clone();
        // The starting position counts as the first occurrence for
        // threefold repetition.
        let mut repetition_counts = HashMap::new();
        repetition_counts.insert(repetition_key(&position), 1);
        Self {
            initial_position,
            castling_mode,
            position,
            san_history: Vec::new(),
            uci_history: Vec::new(),
            move_numbers: Vec::new(),
            repetition_counts,
        }
    }

    /// Start a game from FEN, interpreting its castling rights in the
    /// supplied mode.
    pub fn from_fen(fen: &str, castling_mode: CastlingMode) -> Result<Self, GameError> {
        let position = chess_from_fen_with_mode(fen, castling_mode)?;
        Ok(Self::from_position(position, castling_mode))
    }

    /// Serialize the current position to FEN, preserving this game's
    /// castling convention and legal en-passant representation.
    pub fn to_fen(&self) -> String {
        Fen::from_position(&self.position, EnPassantMode::Legal).to_string()
    }

    /// Serialize the retained starting position to FEN, preserving
    /// Chess960 castling rights for engine position commands.
    pub fn initial_fen(&self) -> String {
        Fen::from_position(&self.initial_position, EnPassantMode::Legal).to_string()
    }

    /// The current position (for board rendering and engine turns).
    pub fn position(&self) -> &Chess {
        &self.position
    }

    /// The immutable position this game was constructed from.
    pub fn initial_position(&self) -> &Chess {
        &self.initial_position
    }

    /// The castling convention used to interpret this game's positions.
    pub fn castling_mode(&self) -> CastlingMode {
        self.castling_mode
    }

    /// The side to move.
    pub fn turn(&self) -> Color {
        self.position.turn()
    }

    /// The board-input destination for a move: in Chess960 this is the
    /// castling rook's starting square, while standard castling uses the
    /// king's final square.
    pub(crate) fn move_input_target_square(&self, m: Move) -> Square {
        move_input_target_square(m, self.castling_mode)
    }

    /// All legal moves in the current position.
    pub fn legal_moves(&self) -> MoveList {
        self.position.legal_moves()
    }

    /// SAN of every played move, with check/mate suffixes — the PGN
    /// movetext source, e.g. `["e4", "e5", "Nf3"]`.
    pub fn san_history(&self) -> &[String] {
        &self.san_history
    }

    /// UCI of every played move, e.g. `["e2e4", "e7e5", "g1f3"]`.
    pub fn uci_history(&self) -> &[String] {
        &self.uci_history
    }

    /// The fullmove number each move was played under — parallel to the
    /// histories, the PGN numbering source, e.g. `[1, 1, 2]`.
    pub fn move_numbers(&self) -> &[u32] {
        &self.move_numbers
    }

    /// The mode-aware UCI move list sent after the engine's selected start
    /// position (empty before the first move).
    pub fn uci_moves_line(&self) -> String {
        self.uci_history.join(" ")
    }

    /// All legal moves that start on `from` — square selection and
    /// legal-move highlights for the UI.
    pub fn moves_from(&self, from: Square) -> Vec<Move> {
        self.legal_moves()
            .into_iter()
            .filter(|m| m.from() == Some(from))
            .collect()
    }

    /// The legal non-promotion move from `from` to `to`, if any. Standard
    /// castling is selected by the king's landing square; Chess960 castling
    /// is selected by dropping on the rook's starting square.
    pub fn move_from_to(&self, from: Square, to: Square) -> Option<Move> {
        self.legal_moves().into_iter().find(|m| {
            m.from() == Some(from)
                && self.move_input_target_square(*m) == to
                && !m.is_promotion()
        })
    }

    /// Whether a legal move from `from` to `to` requires a promotion
    /// choice — drives the promotion picker.
    pub fn is_promotion(&self, from: Square, to: Square) -> bool {
        self.legal_moves()
            .into_iter()
            .any(|m| m.from() == Some(from) && landing_square(m) == to && m.is_promotion())
    }

    /// The promotion roles available for the legal move `from` to `to`
    /// (queen, rook, bishop, knight) — empty when it is not a promotion.
    pub fn promotion_roles(&self, from: Square, to: Square) -> Vec<Role> {
        self.legal_moves()
            .into_iter()
            .filter(|m| m.from() == Some(from) && landing_square(*m) == to && m.is_promotion())
            .filter_map(|m| m.promotion())
            .collect()
    }

    /// Resolve a premove intent against this position's legal moves.
    ///
    /// The promotion choice must match exactly; a promotion intent cannot
    /// degrade into a regular move, nor can a regular intent choose a role.
    pub fn resolve_premove(&self, intent: PremoveIntent) -> Option<Move> {
        self.legal_moves().into_iter().find(|m| {
            m.from() == Some(intent.from)
                && self.move_input_target_square(*m) == intent.to
                && m.promotion() == intent.promotion
        })
    }

    /// Apply a move given in UCI notation, validating syntax and legality
    /// (engine `bestmove` lines and tests feed untrusted strings through
    /// here).
    pub fn apply_uci(&mut self, uci: &str) -> Result<(), GameError> {
        let m = parse_legal_uci(&self.position, uci)?;
        self.play_legal(m);
        Ok(())
    }

    /// Apply a SAN move, validating it against the current position.
    pub fn apply_san(&mut self, san: &str) -> Result<(), GameError> {
        let m = parse_legal_san(&self.position, san)?;
        self.play_legal(m);
        Ok(())
    }

    /// Apply an already constructed [`Move`], rejecting anything not
    /// legal in the current position (the UI feeds board clicks through
    /// here).
    pub fn apply_move(&mut self, m: Move) -> Result<(), GameError> {
        if !self.position.is_legal(m) {
            return Err(GameError::IllegalMove(m.to_string()));
        }
        self.play_legal(m);
        Ok(())
    }

    /// The automatic outcome of the current position, if the game is over
    /// by the rules of chess.
    pub fn outcome(&self) -> Option<GameOutcome> {
        let occurrences = self
            .repetition_counts
            .get(&repetition_key(&self.position))
            .copied()
            // The current position was counted when it was entered; this
            // default is purely defensive.
            .unwrap_or(1);
        position_outcome(&self.position, occurrences)
    }

    /// Take back the player's last move together with the engine's
    /// reply (user decision 7: unlimited, player's turn only).
    ///
    /// Allowed only while `player_color` is to move — i.e. once the
    /// engine has replied. On success the last two plies are dropped
    /// and the state is rebuilt by replaying the remaining UCI history
    /// from the startpos, so the position, halfmove clock, repetition
    /// counts, SAN history and move numbers all look as if the undone
    /// plies had never been played. The caller re-syncs the engine with
    /// [`GameState::uci_moves_line`].
    ///
    /// A refusal never mutates the state:
    /// - [`TakebackError::NotPlayerTurn`] — the engine is to move or
    ///   still thinking, including the single-ply moment right after
    ///   the player's move;
    /// - [`TakebackError::NothingToUndo`] — nothing played yet, or only
    ///   the engine's opening ply while the player is Black.
    pub fn take_back(&mut self, player_color: Color) -> Result<(), TakebackError> {
        let kept = takeback_kept_plies(player_color, self.position.turn(), self.uci_history.len())?;
        // Build the replacement state before touching `self`: the swap
        // happens only once the replay is complete, so no failure can
        // leave a partially unwound game behind.
        let rebuilt = replay_from_initial_position(
            &self.initial_position,
            self.castling_mode,
            &self.uci_history[..kept],
        );
        *self = rebuilt;
        Ok(())
    }

    /// The position after `ply` moves of the stored UCI history, with
    /// the from/to squares of the ply that produced it — the input of
    /// the board's last-move overlay, in the same king-from →
    /// king-landing terms the UI uses (castling reports e.g. e1 → g1).
    ///
    /// Pure: replays the first `ply` stored moves from the retained
    /// initial position without touching `self`. `Some` for every
    /// `ply <= len` — ply 0 is the startpos with no move squares, `ply
    /// == len` the current position; anything beyond the history is
    /// `None`. Replay cannot fail for a stored history (every stored
    /// move was syntax- and legality-checked when played), so an
    /// inconsistency is a bug and panics — the same by-construction
    /// contract as [`Self::take_back`]'s rebuild.
    pub fn position_at_ply(&self, ply: usize) -> Option<(Chess, Option<(Square, Square)>)> {
        if ply > self.uci_history.len() {
            return None;
        }
        let mut position = self.initial_position.clone();
        let mut last_move = None;
        for uci in &self.uci_history[..ply] {
            let m = parse_legal_uci(&position, uci)
                .unwrap_or_else(|e| panic!("stored move `{uci}` failed replay: {e}"));
            last_move = Some((m.from().expect("a played move has a from square"), landing_square(m)));
            position = position
                .play(m)
                .unwrap_or_else(|e| panic!("stored move `{uci}` failed replay: {e:?}"));
        }
        Some((position, last_move))
    }

    /// Apply a move already validated as legal, advancing the position
    /// and every parallel history in lock-step.
    fn play_legal(&mut self, m: Move) {
        let number = self.position.fullmoves().get();
        // Renders SAN with its check/mate suffix and advances the
        // position in one call; legality is guaranteed by construction.
        let san = SanPlus::from_move_and_play_unchecked(&mut self.position, m);
        let uci = m.to_uci(self.castling_mode).to_string();

        *self
            .repetition_counts
            .entry(repetition_key(&self.position))
            .or_insert(0) += 1;
        self.san_history.push(san.to_string());
        self.uci_history.push(uci);
        self.move_numbers.push(number);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Classic K+Q vs K corner stalemate (black to move, no legal moves,
    /// not in check).
    const STALEMATE_FEN: &str = "7k/5Q2/6K1/8/8/8/8/8 b - - 0 1";
    const KQ_VS_K_FEN: &str = "k7/8/8/8/8/8/8/KQ6 w - - 0 1";
    const KR_VS_K_FEN: &str = "k7/8/8/8/8/8/8/K6R w - - 0 1";
    const KN_VS_K_FEN: &str = "k7/8/8/8/8/8/8/KN6 w - - 0 1";
    const KB_VS_K_FEN: &str = "k7/8/8/8/8/8/8/KB6 w - - 0 1";
    const KK_FEN: &str = "k7/8/8/8/8/8/8/K7 w - - 0 1";
    /// Quiet position whose FEN carries a halfmove clock of 100 (the
    /// 50-move-rule trigger) / 99 (one short of it).
    const KR_VS_K_FEN_100: &str = "k7/8/8/8/8/8/8/K6R w - - 100 60";
    const KR_VS_K_FEN_99: &str = "k7/8/8/8/8/8/8/K6R w - - 99 60";

    /// Applies every UCI move, panicking on the first rejection — the
    /// scripted games in these tests are legal by construction.
    fn play_uci(game: &mut GameState, moves: &[&str]) {
        for uci in moves {
            game.apply_uci(uci)
                .unwrap_or_else(|e| panic!("scripted move `{uci}` rejected: {e}"));
        }
    }

    #[test]
    fn new_game_starts_from_startpos_with_twenty_legal_moves() {
        // Arrange + Act
        let game = GameState::new();

        // Assert
        assert_eq!(game.position(), &Chess::default());
        assert_eq!(game.initial_position(), &Chess::default());
        assert_eq!(game.castling_mode(), CastlingMode::Standard);
        assert_eq!(game.turn(), Color::White);
        assert_eq!(game.legal_moves().len(), 20);
        assert!(game.san_history().is_empty());
        assert!(game.uci_history().is_empty());
        assert!(game.move_numbers().is_empty());
        assert_eq!(game.uci_moves_line(), "");
        assert_eq!(game.outcome(), None);
    }

    #[test]
    fn game_from_position_retains_its_initial_position_and_castling_mode() {
        let initial = chess960_from_scharnagl(0).expect("index 0 is a valid Chess960 start");
        let mut game = GameState::from_position(initial.clone(), CastlingMode::Chess960);

        assert_eq!(game.initial_position(), &initial);
        assert_eq!(game.position(), &initial);
        assert_eq!(game.castling_mode(), CastlingMode::Chess960);

        game.apply_uci("a2a3")
            .expect("the initial pawn move is legal");

        assert_ne!(game.position(), &initial);
        assert_eq!(game.initial_position(), &initial);
        assert_eq!(game.position_at_ply(0), Some((initial.clone(), None)));
    }

    #[test]
    fn chess960_takeback_replays_from_the_retained_initial_position() {
        let initial = chess960_from_scharnagl(0).expect("index 0 is a valid Chess960 start");
        let mut game = GameState::from_position(initial.clone(), CastlingMode::Chess960);
        let starting_fen = game.initial_fen();
        play_uci(&mut game, &["a2a3", "a7a6"]);

        game.take_back(Color::White)
            .expect("White is on turn after the engine reply");

        assert_eq!(game.position(), &initial);
        assert_eq!(game.initial_position(), &initial);
        assert_eq!(game.castling_mode(), CastlingMode::Chess960);
        assert_eq!(game.initial_fen(), starting_fen);
        assert!(game.uci_history().is_empty());
        assert_eq!(game.position_at_ply(0), Some((initial, None)));
    }

    #[test]
    fn chess960_castling_takeback_and_position_replay_keep_initial_mode_and_rights() {
        let initial_fen = "4k3/8/8/8/8/8/8/RK4R1 w AG - 0 1";
        let mut game = GameState::from_fen(initial_fen, CastlingMode::Chess960)
            .expect("Chess960 castling position parses");
        let initial = game.initial_position().clone();

        game.apply_uci("b1g1")
            .expect("king-to-rook Chess960 castle is legal");
        let (castled, castle_overlay) = game
            .position_at_ply(1)
            .expect("the castling ply is in the recorded history");
        assert_eq!(castle_overlay, Some((Square::B1, Square::G1)));
        assert_eq!(castled, game.position().clone());

        game.apply_uci("e8e7")
            .expect("Black has a legal reply after castling");
        assert_eq!(game.position_at_ply(0), Some((initial.clone(), None)));
        assert_eq!(
            game.position_at_ply(1),
            Some((castled.clone(), Some((Square::B1, Square::G1))))
        );
        assert_eq!(
            game.position_at_ply(2).map(|(position, _)| position),
            Some(game.position().clone())
        );

        game.take_back(Color::White)
            .expect("White is on turn after Black's reply");
        assert_eq!(game.position(), &initial);
        assert_eq!(game.initial_position(), &initial);
        assert_eq!(game.castling_mode(), CastlingMode::Chess960);
        assert_eq!(game.position_at_ply(0), Some((initial, None)));
        assert!(
            game.move_from_to(Square::B1, Square::G1)
                .is_some_and(|castle| castle.is_castle()),
            "takeback must restore the Chess960 castling right"
        );

        play_uci(&mut game, &["b1g1", "e8e7"]);
        assert_eq!(
            game.position_at_ply(1),
            Some((castled, Some((Square::B1, Square::G1))))
        );
        assert_eq!(
            game.position_at_ply(2).map(|(position, _)| position),
            Some(game.position().clone())
        );
    }

    #[test]
    fn chess960_queenside_castling_uses_rook_origin_not_king_landing_square() {
        let cases = [
            (
                "4k3/8/8/8/8/8/8/RK4R1 w AG - 0 1",
                Square::B1,
            ),
            ("4k3/8/8/8/8/8/8/R2K4 w A - 0 1", Square::D1),
        ];

        for (fen, king_from) in cases {
            let game = GameState::from_fen(fen, CastlingMode::Chess960)
                .expect("Chess960 queenside castling position parses");
            let candidates: Vec<Move> = game
                .legal_moves()
                .into_iter()
                .filter(|m| m.from() == Some(king_from) && landing_square(*m) == Square::C1)
                .collect();
            assert!(
                candidates.iter().any(|m| !m.is_castle()),
                "the ordinary king step to c1 is also legal for {king_from:?}"
            );
            assert!(
                candidates.iter().any(|m| m.is_castle()),
                "the queenside castle to c1 is legal for {king_from:?}"
            );
            let castle = candidates
                .iter()
                .copied()
                .find(|m| m.is_castle())
                .expect("the queenside castle candidate exists");
            assert_eq!(game.move_input_target_square(castle), Square::A1);
            assert!(
                game.move_from_to(king_from, Square::A1)
                    .is_some_and(|m| m.is_castle()),
                "dropping on the Chess960 rook's starting square selects castling"
            );

            let selected = game
                .move_from_to(king_from, Square::C1)
                .expect("the ordinary king step resolves at c1");
            assert!(!selected.is_castle(), "c1 remains a normal king step");

            let mut castling_game = GameState::from_fen(fen, CastlingMode::Chess960)
                .expect("Chess960 queenside castling position parses again");
            let castle = castling_game
                .move_from_to(king_from, Square::A1)
                .expect("the rook-start destination resolves the castle");
            assert!(castle.is_castle());
            castling_game
                .apply_move(castle)
                .expect("queenside castle applies");

            let king = castling_game
                .position()
                .board()
                .piece_at(Square::C1)
                .expect("king ends on c1");
            let rook = castling_game
                .position()
                .board()
                .piece_at(Square::D1)
                .expect("rook ends on d1");
            assert_eq!((king.color, king.role), (Color::White, Role::King));
            assert_eq!((rook.color, rook.role), (Color::White, Role::Rook));
            assert!(castling_game.position().board().piece_at(Square::A1).is_none());
            if king_from != Square::D1 {
                assert!(castling_game
                    .position()
                    .board()
                    .piece_at(king_from)
                    .is_none());
            }
        }
    }

    #[test]
    fn moves_from_lists_only_the_moves_of_one_square() {
        // Arrange
        let game = GameState::new();

        // Act
        let e2_moves = game.moves_from(Square::E2);
        let e1_moves = game.moves_from(Square::E1);
        let b1_moves = game.moves_from(Square::B1);

        // Assert
        assert_eq!(e2_moves.len(), 2);
        assert!(e2_moves.iter().all(|m| m.role() == Role::Pawn));
        assert!(e1_moves.is_empty());
        assert_eq!(b1_moves.len(), 2);
    }

    #[test]
    fn fools_mate_is_a_black_win_by_mate() {
        // Arrange
        let mut game = GameState::new();
        let script = ["f2f3", "e7e5", "g2g4", "d8h4"];

        // Act
        play_uci(&mut game, &script);

        // Assert
        let san: Vec<&str> = game.san_history().iter().map(String::as_str).collect();
        assert_eq!(san, ["f3", "e5", "g4", "Qh4#"]);
        let uci: Vec<&str> = game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, script);
        assert_eq!(game.move_numbers().to_vec(), [1, 1, 2, 2]);
        assert!(game.position().is_check());

        let outcome = game.outcome().expect("fool's mate ends the game");
        assert_eq!(
            outcome,
            GameOutcome::Win {
                winner: Color::Black,
                reason: WinReason::Mate,
            }
        );
        assert_eq!(outcome.result_str(), "0-1");
        assert_eq!(outcome.termination_str(), "normal");
        assert_eq!(outcome.winner(), Some(Color::Black));
    }

    #[test]
    fn illegal_and_malformed_uci_moves_are_rejected_without_state_change() {
        // Arrange
        let mut game = GameState::new();

        // Act + Assert: `e2e5` parses as UCI but is illegal; `e2e9`, `e2`
        // and the empty string are malformed; none may touch the state.
        assert_eq!(
            game.apply_uci("e2e5"),
            Err(GameError::IllegalMove("e2e5".into()))
        );
        assert_eq!(
            game.apply_uci("e2e9"),
            Err(GameError::InvalidUci("e2e9".into()))
        );
        assert_eq!(
            game.apply_uci("e2"),
            Err(GameError::InvalidUci("e2".into()))
        );
        assert_eq!(
            game.apply_uci(""),
            Err(GameError::InvalidUci(String::new()))
        );

        let bad_pawn_move = Move::Normal {
            role: Role::Pawn,
            from: Square::E2,
            to: Square::E5,
            capture: None,
            promotion: None,
        };
        assert_eq!(
            game.apply_move(bad_pawn_move),
            Err(GameError::IllegalMove("e2-e5".into()))
        );

        assert_eq!(game.position(), &Chess::default());
        assert!(game.san_history().is_empty());
        assert_eq!(game.legal_moves().len(), 20);
    }

    #[test]
    fn histories_stay_consistent_after_a_known_sequence() {
        // Arrange
        let mut game = GameState::new();

        // Act
        play_uci(&mut game, &["e2e4", "e7e5", "g1f3"]);

        // Assert
        let san: Vec<&str> = game.san_history().iter().map(String::as_str).collect();
        assert_eq!(san, ["e4", "e5", "Nf3"]);
        let uci: Vec<&str> = game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, ["e2e4", "e7e5", "g1f3"]);
        assert_eq!(game.move_numbers().to_vec(), [1, 1, 2]);
        assert_eq!(game.uci_moves_line(), "e2e4 e7e5 g1f3");
        assert_eq!(game.turn(), Color::Black);
        assert_eq!(game.outcome(), None);
    }

    #[test]
    fn move_from_to_and_apply_move_roundtrip_a_normal_move() {
        // Arrange
        let mut game = GameState::new();

        // Act: the UI path — find the move, then apply it.
        let e2e4 = game
            .move_from_to(Square::E2, Square::E4)
            .expect("e2e4 is legal in the startpos");
        game.apply_move(e2e4).expect("pre-validated move applies");

        // Assert
        let san: Vec<&str> = game.san_history().iter().map(String::as_str).collect();
        assert_eq!(san, ["e4"]);
        let uci: Vec<&str> = game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, ["e2e4"]);
    }

    #[test]
    fn stalemate_is_detected_from_an_injected_fen() {
        // Arrange
        let pos = chess_from_fen(STALEMATE_FEN).expect("stalemate FEN is valid");

        // Act
        let outcome = position_outcome(&pos, 1);

        // Assert
        assert!(pos.is_stalemate());
        assert!(!pos.is_checkmate());
        assert_eq!(
            outcome,
            Some(GameOutcome::Draw {
                reason: DrawReason::Stalemate,
            })
        );
        assert_eq!(outcome.expect("stalemate is an outcome").result_str(), "1/2-1/2");
        assert_eq!(
            outcome.expect("stalemate is an outcome").termination_str(),
            "normal"
        );
    }

    #[test]
    fn insufficient_material_is_detected_from_injected_fens() {
        // Arrange + Act + Assert: bare kings, a single knight or a single
        // bishop cannot mate — a queen can.
        for fen in [KK_FEN, KN_VS_K_FEN, KB_VS_K_FEN] {
            let pos = chess_from_fen(fen).expect("material FEN is valid");
            assert_eq!(
                position_outcome(&pos, 1),
                Some(GameOutcome::Draw {
                    reason: DrawReason::InsufficientMaterial,
                }),
                "expected an insufficient-material draw for `{fen}`"
            );
        }

        let pos = chess_from_fen(KQ_VS_K_FEN).expect("material FEN is valid");
        assert_eq!(position_outcome(&pos, 1), None);
    }

    #[test]
    fn has_insufficient_mating_material_approximates_per_side() {
        // Arrange
        let kq_vs_k = chess_from_fen(KQ_VS_K_FEN).expect("material FEN is valid");
        let kn_vs_k = chess_from_fen(KN_VS_K_FEN).expect("material FEN is valid");
        let kk = chess_from_fen(KK_FEN).expect("material FEN is valid");

        // Act + Assert
        assert!(!has_insufficient_mating_material(&kq_vs_k, Color::White));
        assert!(has_insufficient_mating_material(&kq_vs_k, Color::Black));
        assert!(has_insufficient_mating_material(&kn_vs_k, Color::White));
        assert!(has_insufficient_mating_material(&kn_vs_k, Color::Black));
        assert!(has_insufficient_mating_material(&kk, Color::White));
        assert!(has_insufficient_mating_material(&kk, Color::Black));
    }

    #[test]
    fn threefold_repetition_auto_draws_on_the_third_occurrence() {
        // Arrange
        let mut game = GameState::new();
        let shuffle = ["b1c3", "b8c6", "c3b1", "c6b8"];

        // Act: one full shuffle returns to the startpos (second
        // occurrence); the second shuffle reaches the third.
        play_uci(&mut game, &shuffle);
        assert_eq!(game.outcome(), None, "two occurrences must not draw yet");

        for uci in &shuffle[..3] {
            game.apply_uci(uci).expect("third-cycle shuffle is legal");
            assert_eq!(
                game.outcome(),
                None,
                "no intermediate position may be a third occurrence"
            );
        }
        game.apply_uci("c6b8").expect("closing shuffle is legal");

        // Assert
        let outcome = game.outcome().expect("third occurrence auto-draws");
        assert_eq!(
            outcome,
            GameOutcome::Draw {
                reason: DrawReason::ThreefoldRepetition,
            }
        );
        assert_eq!(outcome.result_str(), "1/2-1/2");
        assert_eq!(outcome.termination_str(), "normal");
    }

    #[test]
    fn threefold_repetition_pure_helper_draws_on_injected_occurrences() {
        // Arrange: any position that has already occurred three times.
        let pos = Chess::default();

        // Act + Assert
        assert_eq!(position_outcome(&pos, 2), None);
        assert_eq!(
            position_outcome(&pos, 3),
            Some(GameOutcome::Draw {
                reason: DrawReason::ThreefoldRepetition,
            })
        );
    }

    #[test]
    fn fifty_move_rule_triggers_at_exactly_one_hundred_halfmoves() {
        // Arrange + Act + Assert: 100 halfmoves draw, 99 does not.
        let pos_100 = chess_from_fen(KR_VS_K_FEN_100).expect("FEN with clock 100 is valid");
        assert_eq!(
            position_outcome(&pos_100, 1),
            Some(GameOutcome::Draw {
                reason: DrawReason::FiftyMoveRule,
            })
        );

        let pos_99 = chess_from_fen(KR_VS_K_FEN_99).expect("FEN with clock 99 is valid");
        assert_eq!(position_outcome(&pos_99, 1), None);
    }

    #[test]
    fn timeout_wins_only_when_the_opponent_can_still_mate() {
        // Arrange: the rook side can mate; the knight side cannot.
        let rook_pos = chess_from_fen(KR_VS_K_FEN).expect("material FEN is valid");
        let knight_pos = chess_from_fen(KN_VS_K_FEN).expect("material FEN is valid");

        // Act
        let rook_case = GameOutcome::timeout(&rook_pos, Color::Black);
        let knight_case = GameOutcome::timeout(&knight_pos, Color::Black);
        let flagged_winner_case = GameOutcome::timeout(&rook_pos, Color::White);

        // Assert
        assert_eq!(
            rook_case,
            GameOutcome::Win {
                winner: Color::White,
                reason: WinReason::Timeout,
            }
        );
        assert_eq!(rook_case.result_str(), "1-0");
        assert_eq!(rook_case.termination_str(), "time forfeit");

        assert_eq!(
            knight_case,
            GameOutcome::Draw {
                reason: DrawReason::TimeoutInsufficientMaterial,
            }
        );
        assert_eq!(knight_case.result_str(), "1/2-1/2");
        assert_eq!(knight_case.termination_str(), "time forfeit");

        // The flagger's opponent (a bare king) cannot mate either, so the
        // flagged rook side also only draws.
        assert_eq!(
            flagged_winner_case,
            GameOutcome::Draw {
                reason: DrawReason::TimeoutInsufficientMaterial,
            }
        );
    }

    #[test]
    fn resignation_maps_to_the_opponent_win() {
        // Arrange + Act + Assert: black resigning hands white the game
        // and vice versa, with the resignation termination tag.
        let white_wins = GameOutcome::resignation(Color::Black);
        assert_eq!(
            white_wins,
            GameOutcome::Win {
                winner: Color::White,
                reason: WinReason::Resignation,
            }
        );
        assert_eq!(white_wins.result_str(), "1-0");
        assert_eq!(white_wins.termination_str(), "resignation");

        let black_wins = GameOutcome::resignation(Color::White);
        assert_eq!(
            black_wins,
            GameOutcome::Win {
                winner: Color::Black,
                reason: WinReason::Resignation,
            }
        );
        assert_eq!(black_wins.result_str(), "0-1");
    }

    #[test]
    fn abandoned_game_has_unknown_result_and_abandoned_termination() {
        // Arrange + Act
        let outcome = GameOutcome::Abandoned;

        // Assert
        assert_eq!(outcome.result_str(), "*");
        assert_eq!(outcome.termination_str(), "abandoned");
        assert_eq!(outcome.winner(), None);
    }

    #[test]
    fn an_agreed_draw_reports_the_agreed_termination() {
        // Arrange + Act — the accepted draw offer (user decision 8,
        // wired by the game-flow subtask).
        let outcome = GameOutcome::Draw {
            reason: DrawReason::Agreed,
        };

        // Assert
        assert_eq!(outcome.result_str(), "1/2-1/2");
        assert_eq!(outcome.termination_str(), "agreed");
        assert_eq!(outcome.winner(), None);
    }

    #[test]
    fn promotion_is_detected_and_offers_all_four_roles() {
        // Arrange: a scripted run that shepherds the white d-pawn to c7,
        // where its only moves are the promotions c7xb8 / c7xd8.
        let mut game = GameState::new();
        play_uci(
            &mut game,
            &[
                "d2d4", "d7d5", "e2e4", "d5e4", "d4d5", "e7e5", "d5d6", "h7h6", "d6c7", "h6h5",
            ],
        );

        // Act
        let to_b8 = game.promotion_roles(Square::C7, Square::B8);
        let to_d8 = game.promotion_roles(Square::C7, Square::D8);
        let is_promotion = game.is_promotion(Square::C7, Square::B8);
        let normal_move = game.move_from_to(Square::C7, Square::B8);

        // Assert
        assert!(is_promotion);
        assert_eq!(to_b8.len(), 4);
        assert!(to_b8.contains(&Role::Queen));
        assert!(to_b8.contains(&Role::Rook));
        assert!(to_b8.contains(&Role::Bishop));
        assert!(to_b8.contains(&Role::Knight));
        assert_eq!(to_d8.len(), 4);
        // Every c7 → b8 move is a promotion, so the non-promotion query
        // must come back empty (the picker decides the role instead).
        assert_eq!(normal_move, None);

        // Act: complete the promotion through the UCI path.
        game.apply_uci("c7b8q").expect("promotion move is legal");

        // Assert: SAN renders the capture promotion, UCI keeps the
        // lowercase promotion letter.
        let san: Vec<&str> = game.san_history().iter().map(String::as_str).collect();
        assert_eq!(san.last().copied(), Some("cxb8=Q"));
        let uci: Vec<&str> = game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci.last().copied(), Some("c7b8q"));
    }

    #[test]
    fn premove_intents_resolve_only_against_current_legal_moves_and_exact_promotion() {
        // A normal intent is resolved against the current position, not
        // captured as a Move from the earlier position.
        let fresh = GameState::new();
        let e4 = PremoveIntent {
            from: Square::E2,
            to: Square::E4,
            promotion: None,
        };
        assert_eq!(
            fresh.resolve_premove(e4).and_then(|m| m.from()),
            Some(Square::E2)
        );
        assert!(
            fresh
                .resolve_premove(PremoveIntent {
                    from: Square::E2,
                    to: Square::E5,
                    promotion: None,
                })
                .is_none()
        );

        // The same square intent is judged in the post-reply position; a
        // role other than the selected promotion is never substituted.
        let mut promotion_game = GameState::new();
        play_uci(
            &mut promotion_game,
            &[
                "d2d4", "d7d5", "e2e4", "d5e4", "d4d5", "e7e5", "d5d6", "h7h6", "d6c7",
                "h6h5",
            ],
        );
        for role in [Role::Queen, Role::Rook, Role::Bishop, Role::Knight] {
            let intent = PremoveIntent {
                from: Square::C7,
                to: Square::B8,
                promotion: Some(role),
            };
            assert!(
                promotion_game
                    .resolve_premove(intent)
                    .is_some_and(|m| m.promotion() == Some(role)),
                "the selected {role:?} role must resolve exactly"
            );
        }
        assert!(
            promotion_game
                .resolve_premove(PremoveIntent {
                    promotion: None,
                    from: Square::C7,
                    to: Square::B8,
                })
                .is_none()
        );
    }

    #[test]
    fn castling_is_queried_by_king_landing_square_and_recorded_as_san() {
        // Arrange: an Italian-style opening clears f1/g1 so that white
        // may castle kingside.
        let mut game = GameState::new();
        play_uci(
            &mut game,
            &["e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5"],
        );

        // Act: the UI finds the castle move with a plain e1 → g1 query,
        // even though shakmaty's `Move::to()` would report the rook
        // square for castling.
        let castle = game
            .move_from_to(Square::E1, Square::G1)
            .expect("kingside castling is legal here");

        // Assert
        assert!(castle.is_castle());
        assert_eq!(castle.from(), Some(Square::E1));
        assert!(game.moves_from(Square::E1).contains(&castle));

        // Act: apply it through the UCI path.
        game.apply_uci("e1g1").expect("castling UCI is legal");

        // Assert: SAN spells it O-O; UCI stays king-from → king-to.
        let san: Vec<&str> = game.san_history().iter().map(String::as_str).collect();
        assert_eq!(san.last().copied(), Some("O-O"));
        let uci: Vec<&str> = game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci.last().copied(), Some("e1g1"));
    }

    #[test]
    fn chess_from_fen_validates_its_input() {
        // Act + Assert: garbage and kingless boards are rejected; the
        // startpos FEN round-trips to the default position.
        assert_eq!(
            chess_from_fen("not a fen"),
            Err(GameError::InvalidFen("not a fen".into()))
        );
        assert_eq!(
            chess_from_fen("8/8/8/8/8/8/8/8 w - - 0 1"),
            Err(GameError::InvalidFen("8/8/8/8/8/8/8/8 w - - 0 1".into()))
        );

        let pos =
            chess_from_fen("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1")
                .expect("startpos FEN is valid");
        assert_eq!(pos, Chess::default());
    }

    #[test]
    fn game_fen_roundtrip_uses_standard_and_chess960_castling_modes() {
        let standard_fen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let standard =
            GameState::from_fen(standard_fen, CastlingMode::Standard).expect("standard FEN parses");
        assert_eq!(standard.to_fen(), standard_fen);
        assert_eq!(standard.initial_fen(), standard_fen);
        assert_eq!(standard.castling_mode(), CastlingMode::Standard);

        let chess960_fen = "4k3/8/8/8/8/8/8/RK4R1 w AG - 0 1";
        let chess960 = GameState::from_fen(chess960_fen, CastlingMode::Chess960)
            .expect("Chess960 file-letter castling rights parse");
        let serialized = chess960.to_fen();
        assert_eq!(chess960.initial_fen(), serialized);

        let restored = GameState::from_fen(&serialized, CastlingMode::Chess960)
            .expect("serialized Chess960 FEN parses again");
        assert_eq!(restored.position(), chess960.position());
        assert_eq!(restored.castling_mode(), CastlingMode::Chess960);
    }

    #[test]
    fn standard_and_chess960_castling_keep_san_but_encode_uci_by_mode() {
        let mut standard = GameState::new();
        play_uci(
            &mut standard,
            &["e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5"],
        );
        let standard_castle =
            parse_legal_san(standard.position(), "O-O").expect("standard SAN castle resolves");
        assert!(standard_castle.is_castle());
        standard
            .apply_move(standard_castle)
            .expect("standard castle applies");
        assert_eq!(
            standard.san_history().last().map(String::as_str),
            Some("O-O")
        );
        assert_eq!(
            standard.uci_history().last().map(String::as_str),
            Some("e1g1")
        );

        let mut chess960 =
            GameState::from_fen("4k3/8/8/8/8/8/8/RK4R1 w AG - 0 1", CastlingMode::Chess960)
                .expect("Chess960 castling position parses");
        let chess960_castle =
            parse_legal_san(chess960.position(), "O-O").expect("Chess960 SAN castle resolves");
        assert!(chess960_castle.is_castle());
        assert_eq!(
            parse_legal_uci(chess960.position(), "b1g1"),
            Ok(chess960_castle)
        );
        chess960
            .apply_move(chess960_castle)
            .expect("Chess960 castle applies");
        assert_eq!(
            chess960.san_history().last().map(String::as_str),
            Some("O-O")
        );
        assert_eq!(
            chess960.uci_history().last().map(String::as_str),
            Some("b1g1")
        );
    }

    #[test]
    fn scharnagl_index_518_is_the_standard_start() {
        let position = chess960_from_scharnagl(518).expect("518 is a valid Scharnagl index");
        let placement = Fen::from_position(&position, EnPassantMode::Legal)
            .to_string()
            .split_whitespace()
            .next()
            .expect("FEN contains a piece placement")
            .to_owned();

        assert_eq!(placement, "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR");
    }

    #[test]
    fn scharnagl_index_rejects_values_above_the_defined_range() {
        assert_eq!(
            chess960_from_scharnagl(960),
            Err(GameError::InvalidScharnaglIndex(960))
        );
        assert_eq!(
            chess960_from_scharnagl(usize::MAX),
            Err(GameError::InvalidScharnaglIndex(usize::MAX))
        );
    }

    #[test]
    fn every_scharnagl_index_produces_a_unique_valid_chess960_start() {
        let mut placements = std::collections::HashSet::with_capacity(960);

        for index in 0..960 {
            let position = chess960_from_scharnagl(index).unwrap_or_else(|error| {
                panic!("index {index} did not produce a position: {error}")
            });
            let placement = Fen::from_position(&position, EnPassantMode::Legal)
                .to_string()
                .split_whitespace()
                .next()
                .expect("FEN contains a piece placement")
                .to_owned();
            assert!(
                placements.insert(placement.clone()),
                "index {index} duplicated placement {placement}"
            );

            let back_rank: Vec<char> = placement
                .rsplit('/')
                .next()
                .expect("FEN has a white back rank")
                .chars()
                .collect();
            assert_eq!(back_rank.len(), 8, "index {index} has a full back rank");
            let bishop_files: Vec<usize> = back_rank
                .iter()
                .enumerate()
                .filter_map(|(file, piece)| (*piece == 'B').then_some(file))
                .collect();
            assert_eq!(bishop_files.len(), 2, "index {index} has two bishops");
            assert_ne!(
                bishop_files[0] % 2,
                bishop_files[1] % 2,
                "index {index} bishops occupy opposite-colored squares"
            );

            let king_file = back_rank
                .iter()
                .position(|piece| *piece == 'K')
                .expect("index has a white king");
            let rook_files: Vec<usize> = back_rank
                .iter()
                .enumerate()
                .filter_map(|(file, piece)| (*piece == 'R').then_some(file))
                .collect();
            assert_eq!(rook_files.len(), 2, "index {index} has two rooks");
            assert!(
                rook_files[0] < king_file && king_file < rook_files[1],
                "index {index} king is between its rooks"
            );
        }

        assert_eq!(placements.len(), 960);
    }

    #[test]
    fn take_back_undoes_a_full_move_pair_to_the_startpos() {
        // Arrange: the player (White) played f3, the engine replied e5.
        let mut game = GameState::new();
        play_uci(&mut game, &["f2f3", "e7e5"]);
        assert_eq!(game.turn(), Color::White);

        // Act
        game.take_back(Color::White).expect("White is on turn");

        // Assert: the rebuilt game is the pristine startpos, histories
        // empty and repetition tracking reset to the single initial
        // occurrence.
        assert_eq!(game.position(), &Chess::default());
        assert_eq!(game.turn(), Color::White);
        assert!(game.san_history().is_empty());
        assert!(game.uci_history().is_empty());
        assert!(game.move_numbers().is_empty());
        assert_eq!(game.uci_moves_line(), "");
        assert_eq!(game.outcome(), None);
        let fresh = GameState::new();
        assert_eq!(game.repetition_counts, fresh.repetition_counts);
    }

    #[test]
    fn take_back_as_black_keeps_only_the_engine_opening() {
        // Arrange: the engine (White) opened, the player (Black)
        // replied, the engine answered — Black to move.
        let mut game = GameState::new();
        play_uci(&mut game, &["e2e4", "e7e5", "g1f3"]);
        assert_eq!(game.turn(), Color::Black);

        // Act
        game.take_back(Color::Black).expect("Black is on turn");

        // Assert: the player's e5 and the engine's Nf3 are gone; the
        // engine's opening ply stays, Black to move.
        let uci: Vec<&str> = game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, ["e2e4"]);
        let san: Vec<&str> = game.san_history().iter().map(String::as_str).collect();
        assert_eq!(san, ["e4"]);
        assert_eq!(game.move_numbers().to_vec(), [1]);
        assert_eq!(game.turn(), Color::Black);
        assert_eq!(game.uci_moves_line(), "e2e4");
        assert_eq!(game.outcome(), None);
    }

    #[test]
    fn take_back_is_refused_while_the_engine_is_to_move() {
        // Arrange: the player (White) moved but the engine (Black) has
        // not replied — the single-ply moment mid-game.
        let mut game = GameState::new();
        play_uci(&mut game, &["e2e4"]);
        let position = game.position().clone();
        let repetitions = game.repetition_counts.clone();

        // Act
        let error = game.take_back(Color::White).expect_err("engine to move");

        // Assert: typed refusal, nothing popped or replayed.
        assert_eq!(error, TakebackError::NotPlayerTurn { turn: Color::Black });
        assert_eq!(game.position(), &position);
        assert_eq!(game.repetition_counts, repetitions);
        assert_eq!(game.uci_moves_line(), "e2e4");
        let san: Vec<&str> = game.san_history().iter().map(String::as_str).collect();
        assert_eq!(san, ["e4"]);
    }

    #[test]
    fn take_back_is_refused_while_the_engine_thinks_as_white() {
        // Arrange: the engine (White) is to move at game start; the
        // player is Black.
        let mut game = GameState::new();

        // Act
        let error = game.take_back(Color::Black).expect_err("engine to move");

        // Assert
        assert_eq!(error, TakebackError::NotPlayerTurn { turn: Color::White });
        assert_eq!(game.position(), &Chess::default());
        assert!(game.uci_history().is_empty());
    }

    #[test]
    fn take_back_on_an_empty_history_has_nothing_to_undo() {
        // Arrange: a fresh game, the player White to move.
        let mut game = GameState::new();

        // Act
        let error = game.take_back(Color::White).expect_err("nothing played yet");

        // Assert
        assert_eq!(error, TakebackError::NothingToUndo);
        assert_eq!(game.position(), &Chess::default());
        assert!(game.san_history().is_empty());
        assert!(game.uci_history().is_empty());
        assert!(game.move_numbers().is_empty());
        assert_eq!(game.uci_moves_line(), "");
    }

    #[test]
    fn take_back_after_only_the_engine_opening_has_nothing_to_undo() {
        // Arrange: the engine (White) made the only move so far; the
        // player (Black) is on turn with no ply of their own to undo.
        let mut game = GameState::new();
        play_uci(&mut game, &["e2e4"]);
        let position = game.position().clone();
        let repetitions = game.repetition_counts.clone();

        // Act
        let error = game.take_back(Color::Black).expect_err("no player ply yet");

        // Assert: typed refusal, the engine's opening stays on the
        // board and in the histories.
        assert_eq!(error, TakebackError::NothingToUndo);
        assert_eq!(game.position(), &position);
        assert_eq!(game.repetition_counts, repetitions);
        assert_eq!(game.uci_moves_line(), "e2e4");
        let san: Vec<&str> = game.san_history().iter().map(String::as_str).collect();
        assert_eq!(san, ["e4"]);
        assert_eq!(game.turn(), Color::Black);
    }

    #[test]
    fn take_back_clears_a_threefold_repetition_no_longer_reached() {
        // Arrange: two full knight-shuffle cycles return the startpos
        // for the third time — an automatic threefold draw.
        let mut game = GameState::new();
        let cycle = ["b1c3", "b8c6", "c3b1", "c6b8"];
        play_uci(&mut game, &cycle);
        play_uci(&mut game, &cycle);
        assert_eq!(
            game.outcome(),
            Some(GameOutcome::Draw {
                reason: DrawReason::ThreefoldRepetition,
            })
        );

        // Act: the player (White) takes back the last pair.
        game.take_back(Color::White).expect("White is on turn");

        // Assert: the replayed history reaches the startpos and the
        // current position only twice, so the threefold is gone.
        assert_eq!(game.outcome(), None);
        assert_eq!(
            game.repetition_counts.get(&repetition_key(&Chess::default())),
            Some(&2),
            "the startpos must be a second occurrence again, not a third"
        );
        let uci: Vec<&str> = game.uci_history().iter().map(String::as_str).collect();
        assert_eq!(uci, ["b1c3", "b8c6", "c3b1", "c6b8", "b1c3", "b8c6"]);
        assert_eq!(game.turn(), Color::White);
    }

    #[test]
    fn take_back_leaves_state_identical_to_a_fresh_replay_of_the_rest() {
        // Arrange: pawn opening moves (halfmove clock resets) followed
        // by knight shuffles (clock growth); the last pair — the
        // player's d4 and the engine's d5 — will be undone.
        let mut game = GameState::new();
        play_uci(
            &mut game,
            &["e2e4", "e7e5", "b1c3", "b8c6", "c3b1", "c6b8", "d2d4", "d7d5"],
        );
        assert_eq!(game.turn(), Color::White);

        // Act
        game.take_back(Color::White).expect("White is on turn");

        // Assert: every tracked quantity equals a freshly constructed
        // game replaying only the remaining six moves.
        let mut fresh = GameState::new();
        play_uci(&mut fresh, &["e2e4", "e7e5", "b1c3", "b8c6", "c3b1", "c6b8"]);

        assert_eq!(game.uci_history, fresh.uci_history);
        assert_eq!(game.san_history, fresh.san_history);
        assert_eq!(game.move_numbers, fresh.move_numbers);
        assert_eq!(game.position(), fresh.position());
        assert_eq!(game.position().halfmoves(), fresh.position().halfmoves());
        assert_eq!(game.repetition_counts, fresh.repetition_counts);

        // The halfmove clock was truly rebuilt: the dropped pawn pair
        // had reset it, the kept knight shuffles grow it back to 4.
        assert_eq!(game.position().halfmoves(), 4);
        let san: Vec<&str> = game.san_history().iter().map(String::as_str).collect();
        assert_eq!(san, ["e4", "e5", "Nc3", "Nc6", "Nb1", "Nb8"]);
    }

    #[test]
    fn take_back_is_unlimited_and_walks_back_to_the_startpos() {
        // Arrange: a six-ply game, the player as White.
        let mut game = GameState::new();
        play_uci(
            &mut game,
            &["e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5"],
        );

        // Act + Assert: three successive takebacks strip the game to
        // the startpos, each landing on the player's turn again.
        game.take_back(Color::White).expect("first pair");
        assert_eq!(game.uci_moves_line(), "e2e4 e7e5 g1f3 b8c6");
        assert_eq!(game.turn(), Color::White);

        game.take_back(Color::White).expect("second pair");
        assert_eq!(game.uci_moves_line(), "e2e4 e7e5");
        assert_eq!(game.turn(), Color::White);

        game.take_back(Color::White).expect("third pair");
        assert_eq!(game.uci_moves_line(), "");
        assert_eq!(game.position(), &Chess::default());

        // A takeback past the game start is refused.
        assert_eq!(
            game.take_back(Color::White),
            Err(TakebackError::NothingToUndo)
        );
    }

    // ---- position browsing (pure, for the Review screen) ----

    #[test]
    fn position_at_ply_zero_is_the_startpos_with_no_move_squares() {
        // Arrange — a game with history, queried before its first ply.
        let mut game = GameState::new();
        play_uci(&mut game, &["e2e4", "e7e5"]);

        // Act + Assert — the pristine startpos, no last-move overlay.
        assert_eq!(game.position_at_ply(0), Some((Chess::default(), None)));
        // A pristine game accepts ply 0 as its only view.
        assert_eq!(
            GameState::new().position_at_ply(0),
            Some((Chess::default(), None))
        );
    }

    #[test]
    fn position_at_ply_replays_every_prefix_with_its_last_move() {
        // Arrange — a scripted game whose intermediate positions are
        // easy to assert: 1. e4 e5 2. Nf3.
        let mut game = GameState::new();
        play_uci(&mut game, &["e2e4", "e7e5", "g1f3"]);

        // Act + Assert — each prefix's position and from/to squares.
        let (after_e4, last) = game.position_at_ply(1).expect("ply 1 is in range");
        assert_eq!(last, Some((Square::E2, Square::E4)));
        assert!(!after_e4.board().occupied().contains(Square::E2));
        let pawn = after_e4.board().piece_at(Square::E4).expect("the pawn arrived");
        assert_eq!((pawn.color, pawn.role), (Color::White, Role::Pawn));
        assert_eq!(after_e4.turn(), Color::Black);

        let (after_e5, last) = game.position_at_ply(2).expect("ply 2 is in range");
        assert_eq!(last, Some((Square::E7, Square::E5)));
        let pawn = after_e5.board().piece_at(Square::E5).expect("the pawn arrived");
        assert_eq!((pawn.color, pawn.role), (Color::Black, Role::Pawn));
        assert_eq!(after_e5.turn(), Color::White);

        // The final ply equals the live position, squares included.
        let (final_pos, last) = game.position_at_ply(3).expect("the final ply is in range");
        assert_eq!(last, Some((Square::G1, Square::F3)));
        assert_eq!(&final_pos, game.position());

        // Pure: the game itself is untouched by any browsing.
        assert_eq!(game.uci_moves_line(), "e2e4 e7e5 g1f3");
    }

    #[test]
    fn position_at_ply_reports_castling_by_the_king_landing_square() {
        // Arrange — the Italian-style script that clears f1/g1 so White
        // may castle kingside on ply 7.
        let mut game = GameState::new();
        play_uci(
            &mut game,
            &["e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5", "e1g1"],
        );

        // Act + Assert — the overlay squares follow the UI convention
        // (king from → king landing), never the rook square shakmaty's
        // `Move::to()` reports for castling.
        let (after_castle, last) = game.position_at_ply(7).expect("ply 7 is in range");
        assert_eq!(last, Some((Square::E1, Square::G1)));
        assert!(after_castle.board().occupied().contains(Square::G1));
        assert!(after_castle.board().occupied().contains(Square::F1));
    }

    #[test]
    fn position_at_ply_is_none_beyond_the_history() {
        // Arrange — a three-ply game and a pristine one.
        let mut game = GameState::new();
        play_uci(&mut game, &["e2e4", "e7e5", "g1f3"]);

        // Act + Assert — every ply past the end is out of range, the
        // empty history has none beyond 0.
        assert_eq!(game.position_at_ply(4), None);
        assert_eq!(game.position_at_ply(usize::MAX), None);
        assert_eq!(GameState::new().position_at_ply(1), None);
    }
}
