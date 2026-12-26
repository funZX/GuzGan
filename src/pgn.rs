//! PGN construction and per-game autosave.
//!
//! Every finished game — rated or abandoned — is auto-saved as one PGN
//! file. [`PgnGame`] is the pure record the app fills in when a game ends
//! (names, Elo values, time control, outcome, SAN history and the UTC
//! moment the game began); [`PgnGame::to_pgn`] renders it
//! deterministically and [`write_game`] persists it.
//!
//! Header set (exact, from the session design): Event "GuzGan rated
//! game", Site "GuzGan", Date + Time (UTC of the game start), Round "-",
//! White / Black, Result, TimeControl ("180+2" / "300+3" / "600+5" / "900+10" via
//! [`crate::clock::TimeControl::pgn_time_control`]), WhiteElo / BlackElo
//! (rounded ints; the player's side carries the player's rating for the
//! time control, the engine's side the selected max rating), Termination
//! ("normal" / "time forfeit" / "resignation" / "abandoned") and the
//! custom GuzGanTC tag ("3+2" / "5+3" / "10+5" / "15+10" via
//! [`crate::clock::TimeControl::label`]). Result and Termination both
//! derive from the single [`crate::game::GameOutcome`], so the header
//! Result and the movetext's closing result token can never disagree.
//! GuzGanAdaptiveCap* tags record the cap toggle, selected/clamped UCI_Elo,
//! declared bounds, scaling policy/version, per-control ceilings, clock
//! budget formula, and response-time headroom subtracted from movetime.
//! GuzGanRatingNote makes explicit that capped games remain rated by user
//! choice even though practical engine strength may be below displayed Elo.
//! Chess960 games additionally carry the PGN `Variant`, `SetUp` and
//! starting `FEN` tags; standard games keep the original header bytes.
//!
//! Movetext: numbered SAN pairs wrapped at ≤ 80 columns with the result
//! token appended at the end. The SAN strings arrive fully rendered by
//! `game.rs` (check/mate suffixes included); this module never touches a
//! chess position.
//!
//! Files: [`write_game`] creates the target directory on first save and
//! writes `YYYY-MM-DD_HH-MM-SS.pgn` (UTC, from the game's start stamp).
//! Same-second games — the only way two names can collide — get a
//! monotonically growing `-2`, `-3`, … suffix before the extension,
//! probing candidates in order until a free name is found; the probe
//! budget turns a pathological directory into a reported error instead
//! of an endless scan.
//!
//! Time injection: the module never reads a wall clock. The one
//! timestamp it consumes travels inside [`PgnGame::started_utc`],
//! supplied by the caller when the record is built — pure and testable
//! end to end.
//!
//! Header safety: a tag value containing `]`, an unescaped `\`, an
//! unescaped `"` or a newline would break out of its `[Key "Value"]`
//! line. [`sanitize_header_value`] escapes `\` and `"`, replaces `]`
//! (the PGN standard defines no escape for it) and collapses control
//! characters to spaces — applied uniformly to every header value.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
#[cfg(target_arch = "wasm32")]
use web_time::{SystemTime, UNIX_EPOCH};
#[cfg(not(target_arch = "wasm32"))]
use std::time::{SystemTime, UNIX_EPOCH};

use crate::clock::TimeControl;
use crate::game::GameOutcome;

/// `Event` header value: every GuzGan game is a rated training game.
const EVENT_VALUE: &str = "GuzGan rated game";
/// `Site` header value: GuzGan plays locally; there is no site URL.
const SITE_VALUE: &str = "GuzGan";
/// `Round` header value: standalone games, no tournament rounds.
const ROUND_VALUE: &str = "-";
/// Movetext lines are soft-wrapped so they never exceed this width
/// (PGN's conventional 80-column line limit).
const MAX_MOVETEXT_LINE: usize = 80;
/// Candidate file names one save may probe before giving up: the plain
/// stamp, then `-2` … `-<N>`. Far beyond any realistic same-second burst;
/// the cap exists so a pathological directory yields
/// [`PgnError::FilenameExhausted`] instead of an endless scan.
const MAX_FILENAME_ATTEMPTS: u32 = 9_999;
const SECS_PER_DAY: u64 = 86_400;

/// One finished game, ready to be rendered as PGN — the pure record the
/// app fills in the moment a game ends.
#[derive(Debug, Clone, PartialEq)]
pub struct PgnGame {
    /// UTC moment the game began. Stamps the `Date`/`Time` headers and the
    /// file name; supplied by the caller (the app records it at game
    /// start), which is this module's only time source — nothing in here
    /// reads a wall clock.
    pub started_utc: SystemTime,
    /// Name of the White player (player name or engine id name).
    pub white: String,
    /// Name of the Black player.
    pub black: String,
    /// White's Elo for the headers, rounded on rendering: the player's
    /// rating for this time control when the player is White, otherwise
    /// the selected maximum engine rating.
    pub white_elo: f64,
    /// Black's Elo, same assignment rule mirrored to Black.
    pub black_elo: f64,
    /// The control the game was played under — drives the `TimeControl`
    /// and `GuzGanTC` headers.
    pub time_control: TimeControl,
    /// Whether this game's engine search used the adaptive movetime cap.
    pub adaptive_cap_enabled: bool,
    /// Engine-clamped UCI_Elo selected for this game, and the engine's
    /// declared bounds used by the adaptive scaling policy.
    pub selected_elo: i64,
    pub elo_bounds: (i64, i64),
    /// Chess variant and, when needed, the initial position for PGN setup
    /// tags. Standard games intentionally omit these tags for compatibility.
    pub variant: PgnVariant,
    /// How the game ended — the single source of the `Result` header, the
    /// `Termination` header and the movetext's closing result token, so
    /// all three can never disagree.
    pub outcome: GameOutcome,
    /// Every played move in SAN, check/mate suffixes included, exactly as
    /// `game.rs` recorded them.
    pub san_moves: Vec<String>,
}

/// Variant metadata needed to reconstruct a game's starting position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PgnVariant {
    /// Ordinary chess begins at the implicit standard start position.
    Standard,
    /// Chess960 requires its initial position as well as a variant marker.
    Chess960 { initial_fen: String },
}

impl PgnGame {
    /// The complete PGN document: standard tags (and Chess960 setup tags),
    /// a blank line, then wrapped movetext ending in the result token with
    /// a trailing newline. Deterministic — the same record always renders
    /// to the same bytes.
    #[must_use]
    pub fn to_pgn(&self) -> String {
        format!("{}\n\n{}\n", self.header_block(self.started_secs()), self.movetext())
    }

    /// Seconds since the UNIX epoch of the game start. A pre-epoch
    /// timestamp would be a caller bug; saturating at the epoch keeps the
    /// save itself working (stamped 1970.01.01) instead of failing it.
    fn started_secs(&self) -> u64 {
        self.started_utc
            .duration_since(UNIX_EPOCH)
            .map(|since| since.as_secs())
            .unwrap_or(0)
    }

    /// The standard headers in their existing order, followed by any
    /// variant-specific setup tags.
    fn header_block(&self, secs: u64) -> String {
        let mut tags = vec![
            ("Event", EVENT_VALUE.to_owned()),
            ("Site", SITE_VALUE.to_owned()),
            ("Date", pgn_date(secs)),
            ("Time", pgn_time(secs)),
            ("Round", ROUND_VALUE.to_owned()),
            ("White", self.white.clone()),
            ("Black", self.black.clone()),
            ("Result", self.outcome.result_str().to_owned()),
            ("TimeControl", self.time_control.pgn_time_control().to_owned()),
            ("WhiteElo", format_elo(self.white_elo)),
            ("BlackElo", format_elo(self.black_elo)),
            ("Termination", self.outcome.termination_str().to_owned()),
            ("GuzGanTC", self.time_control.label().to_owned()),
            (
                "GuzGanAdaptiveCapEnabled",
                self.adaptive_cap_enabled.to_string(),
            ),
            ("GuzGanAdaptiveCapPolicy", "elo-scaled-v1".to_owned()),
            (
                "GuzGanAdaptiveCapScale",
                "0.5 + 0.5 * clamp((selected_uci_elo - min_elo) / (max_elo - min_elo), 0, 1); equal bounds = 1.0".to_owned(),
            ),
            (
                "GuzGanAdaptiveCapElo",
                format!(
                    "selected={};min={};max={}",
                    self.selected_elo, self.elo_bounds.0, self.elo_bounds.1
                ),
            ),
            (
                "GuzGanAdaptiveCapCeilings",
                "3+2=5s;5+3=8s;10+5=12s;15+10=15s".to_owned(),
            ),
            (
                "GuzGanAdaptiveCapBudget",
                "min(control ceiling, (remaining time + 20 increments) / 30, remaining time - reserve); reserve up to 500ms, scaled down at low clocks".to_owned(),
            ),
            (
                "GuzGanAdaptiveCapHeadroom",
                "min(100ms, max(1ms, 10% of pre-margin cap)); zero cap stays zero".to_owned(),
            ),
            (
                "GuzGanRatingNote",
                "completed games remain rated by user choice; adaptive-cap games may have practical engine strength below displayed UCI_Elo".to_owned(),
            ),
        ];
        if let PgnVariant::Chess960 { initial_fen } = &self.variant {
            tags.extend([
                ("Variant", "Chess960".to_owned()),
                ("SetUp", "1".to_owned()),
                ("FEN", initial_fen.clone()),
            ]);
        }
        tags.iter()
            .map(|(key, value)| tag_line(key, value))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Numbered SAN pairs soft-wrapped at [`MAX_MOVETEXT_LINE`] columns,
    /// with the game result as the final token.
    fn movetext(&self) -> String {
        // One result string feeds both the header and this trailing
        // token, so the two can never disagree.
        let tokens = movetext_tokens(&self.san_moves, self.outcome.result_str());
        wrap_tokens(&tokens, MAX_MOVETEXT_LINE)
    }
}

/// Everything that can go wrong while saving a game as PGN. Hand-rolled
/// (no thiserror) to keep the dependency tree minimal; messages are
/// human-readable because the app surfaces them to the user.
#[derive(Debug)]
pub enum PgnError {
    /// Creating the games directory, probing a name or writing the file
    /// failed (missing permissions, disk full, path not a directory…).
    Io(io::Error),
    /// Every candidate file name for the game's second-stamp already
    /// exists; the stem is included for an actionable message.
    FilenameExhausted {
        /// The `YYYY-MM-DD_HH-MM-SS` stem that ran out of candidates.
        stem: String,
    },
}

impl fmt::Display for PgnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "could not save the PGN file: {error}"),
            Self::FilenameExhausted { stem } => write!(
                f,
                "no free file name for the game stamped `{stem}`: every \
                 candidate name is already taken"
            ),
        }
    }
}

impl std::error::Error for PgnError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::FilenameExhausted { .. } => None,
        }
    }
}

impl From<io::Error> for PgnError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Save `game` as one PGN file inside `dir`, creating the directory if it
/// does not exist yet (in the app `dir` is `config::games_dir()`; it is an
/// injected parameter so the writer stays testable). Returns the path
/// actually written.
///
/// Uniqueness strategy: the file name is the game's start stamp,
/// `YYYY-MM-DD_HH-MM-SS.pgn` (UTC). Two games can only collide when they
/// began in the same UTC second; such saves grow a monotonic `-2`, `-3`,
/// … suffix before the extension, probing candidates in order until a
/// free name is found (see [`MAX_FILENAME_ATTEMPTS`] for the budget).
/// The exists-then-write probe is not atomic, but GuzGan is a
/// single-user desktop app with a single writer, so the simple probe is
/// enough.
pub fn write_game(dir: &Path, game: &PgnGame) -> Result<PathBuf, PgnError> {
    fs::create_dir_all(dir)?;
    let stem = filename_stem(game.started_secs());
    let path = unique_path(dir, &stem, MAX_FILENAME_ATTEMPTS)?;
    fs::write(&path, game.to_pgn())?;
    Ok(path)
}

/// First free file name for `stem` inside `dir`: the plain `<stem>.pgn`,
/// then `<stem>-2.pgn` … `<stem>-<attempts>.pgn`. `attempts` is the total
/// number of candidates probed (always at least the plain name).
fn unique_path(dir: &Path, stem: &str, attempts: u32) -> Result<PathBuf, PgnError> {
    let candidates = std::iter::once(dir.join(format!("{stem}.pgn"))).chain(
        (2..=attempts.max(1)).map(|attempt| dir.join(format!("{stem}-{attempt}.pgn"))),
    );
    for candidate in candidates {
        if !candidate.try_exists()? {
            return Ok(candidate);
        }
    }
    Err(PgnError::FilenameExhausted {
        stem: stem.to_owned(),
    })
}

/// `[Key "Value"]` with the value made safe for a PGN tag pair (see
/// [`sanitize_header_value`]).
fn tag_line(key: &str, value: &str) -> String {
    format!("[{key} \"{}\"]", sanitize_header_value(value))
}

/// Escape or replace the characters a PGN tag value must never contain
/// verbatim: `\` becomes `\\` and `"` becomes `\"` (the standard's escape
/// mechanism), `]` — for which the standard defines no escape, and which
/// would terminate the tag early — becomes `)`, and control characters
/// (newlines, tabs…) collapse to spaces so one header stays one line.
fn sanitize_header_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            ']' => out.push(')'),
            ch if ch.is_control() => out.push(' '),
            ch => out.push(ch),
        }
    }
    out
}

/// A PGN Elo header is an integer: round half away from zero (`f64::round`)
/// and render; the cast saturates, so absurd inputs clamp instead of
/// misbehaving.
fn format_elo(rating: f64) -> String {
    (rating.round() as u64).to_string()
}

/// Movetext whitespace tokens: White's ply `n` joins its move number into
/// one `"n. SAN"` token (so a line break can never fall between a number
/// and its move), Black's ply stays bare, and the result closes the list.
/// Games always start from the startpos with White to move, so the ply
/// index alone determines the numbering.
fn movetext_tokens(sans: &[String], result: &str) -> Vec<String> {
    let mut tokens: Vec<String> = sans
        .iter()
        .enumerate()
        .map(|(ply, san)| {
            if ply % 2 == 0 {
                format!("{}. {}", ply / 2 + 1, san)
            } else {
                san.clone()
            }
        })
        .collect();
    tokens.push(result.to_owned());
    tokens
}

/// Soft-wrap `tokens` (all ASCII — SAN and results only) so no line
/// exceeds `max_line` columns; a single token longer than the limit is
/// still emitted rather than split.
fn wrap_tokens(tokens: &[String], max_line: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for token in tokens {
        if current.is_empty() {
            current.push_str(token);
        } else if current.len() + 1 + token.len() <= max_line {
            current.push(' ');
            current.push_str(token);
        } else {
            lines.push(std::mem::take(&mut current));
            current.push_str(token);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines.join("\n")
}

/// Broken-down UTC calendar time.
struct Utc {
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
}

/// Split seconds-since-epoch into UTC calendar fields. Pure — the only
/// time conversion in the crate, kept local because the dependency list
/// is deliberately minimal (no chrono).
fn utc_parts(secs: u64) -> Utc {
    let days = secs / SECS_PER_DAY;
    let day_secs = secs % SECS_PER_DAY;
    let (year, month, day) = civil_from_days(days);
    Utc {
        year,
        month,
        day,
        hour: (day_secs / 3_600) as u32,
        minute: ((day_secs % 3_600) / 60) as u32,
        second: (day_secs % 60) as u32,
    }
}

/// Days since 1970-01-01 to a (year, month, day) triple in the proleptic
/// Gregorian calendar — Howard Hinnant's civil-from-days algorithm. Only
/// non-negative day counts occur here (seconds since the epoch), so the
/// original's negative-input branch drops out.
fn civil_from_days(days: u64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097; // day of era, [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // day of year, [0, 365]
    let mp = (5 * doy + 2) / 153; // month index, [0, 11], March = 0
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32; // [1, 12]
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year as i64, month, day)
}

/// PGN `Date` header value: `YYYY.MM.DD` in UTC.
fn pgn_date(secs: u64) -> String {
    let Utc {
        year, month, day, ..
    } = utc_parts(secs);
    format!("{year:04}.{month:02}.{day:02}")
}

/// PGN `Time` header value: `HH:MM:SS` in UTC.
fn pgn_time(secs: u64) -> String {
    let Utc {
        hour, minute, second, ..
    } = utc_parts(secs);
    format!("{hour:02}:{minute:02}:{second:02}")
}

/// File-name stem for a game that began at `secs` (UTC):
/// `YYYY-MM-DD_HH-MM-SS`.
fn filename_stem(secs: u64) -> String {
    let Utc {
        year,
        month,
        day,
        hour,
        minute,
        second,
    } = utc_parts(secs);
    format!("{year:04}-{month:02}-{day:02}_{hour:02}-{minute:02}-{second:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{DrawReason, WinReason};
    use shakmaty::Color;
    use std::time::Duration;

    /// 2026-12-22T18:30:05Z — the fixed start stamp of the sample games.
    const SAMPLE_SECS: u64 = 1_797_964_205;

    /// A `SystemTime` at `secs` after the UNIX epoch.
    fn ts(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    /// Unique temp directory per test, removed on drop even when an
    /// assertion panics — tests stay independent and leave nothing
    /// behind. Not created eagerly: the directory-creation test needs a
    /// path that is still missing.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let pid = std::process::id();
            let path = std::env::temp_dir().join(format!("guzgan-pgn-{tag}-{pid}"));
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// The shared sample record: a 3+2 game Adrian won with mate.
    fn sample_game() -> PgnGame {
        PgnGame {
            started_utc: ts(SAMPLE_SECS),
            white: "Adrian".to_owned(),
            black: "Stockfish dev-20261222".to_owned(),
            white_elo: 1512.6,
            black_elo: 1600.0,
            time_control: TimeControl::Blitz3Plus2,
            adaptive_cap_enabled: true,
            selected_elo: 1600,
            elo_bounds: (1320, 3190),
            variant: PgnVariant::Standard,
            outcome: GameOutcome::Win {
                winner: Color::White,
                reason: WinReason::Mate,
            },
            san_moves: vec!["e4".to_owned(), "e5".to_owned(), "Nf3".to_owned()],
        }
    }

    /// Whether a whitespace token is a PGN move number like `12.`.
    fn is_move_number(token: &str) -> bool {
        let digits = &token[..token.len() - 1];
        token.ends_with('.')
            && !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
    }

    #[test]
    fn sample_game_renders_the_exact_documented_header_set_and_movetext() {
        // Arrange
        let game = sample_game();

        // Act
        let text = game.to_pgn();

        // Assert — the exact header set from the session design, in
        // order, then a blank line and the numbered movetext ending in
        // the result, with a trailing newline.
        let expected = concat!(
            "[Event \"GuzGan rated game\"]\n",
            "[Site \"GuzGan\"]\n",
            "[Date \"2026.12.22\"]\n",
            "[Time \"18:30:05\"]\n",
            "[Round \"-\"]\n",
            "[White \"Adrian\"]\n",
            "[Black \"Stockfish dev-20261222\"]\n",
            "[Result \"1-0\"]\n",
            "[TimeControl \"180+2\"]\n",
            "[WhiteElo \"1513\"]\n",
            "[BlackElo \"1600\"]\n",
            "[Termination \"normal\"]\n",
            "[GuzGanTC \"3+2\"]\n",
            "[GuzGanAdaptiveCapEnabled \"true\"]\n",
            "[GuzGanAdaptiveCapPolicy \"elo-scaled-v1\"]\n",
            "[GuzGanAdaptiveCapScale \"0.5 + 0.5 * clamp((selected_uci_elo - min_elo) / (max_elo - min_elo), 0, 1); equal bounds = 1.0\"]\n",
            "[GuzGanAdaptiveCapElo \"selected=1600;min=1320;max=3190\"]\n",
            "[GuzGanAdaptiveCapCeilings \"3+2=5s;5+3=8s;10+5=12s;15+10=15s\"]\n",
            "[GuzGanAdaptiveCapBudget \"min(control ceiling, (remaining time + 20 increments) / 30, remaining time - reserve); reserve up to 500ms, scaled down at low clocks\"]\n",
            "[GuzGanAdaptiveCapHeadroom \"min(100ms, max(1ms, 10% of pre-margin cap)); zero cap stays zero\"]\n",
            "[GuzGanRatingNote \"completed games remain rated by user choice; adaptive-cap games may have practical engine strength below displayed UCI_Elo\"]\n",
            "\n",
            "1. e4 e5 2. Nf3 1-0\n",
        );
        assert_eq!(text, expected);
    }

    #[test]
    fn chess960_game_includes_variant_setup_and_initial_fen_headers() {
        let mut game = sample_game();
        let initial_fen = "4k3/8/8/8/8/8/8/RK4R1 w AG - 0 1";
        game.variant = PgnVariant::Chess960 {
            initial_fen: initial_fen.to_owned(),
        };

        let text = game.to_pgn();
        let variant = "[Variant \"Chess960\"]\n";
        let setup = "[SetUp \"1\"]\n";
        let fen = format!("[FEN \"{initial_fen}\"]\n");

        assert!(text.contains(variant));
        assert!(text.contains(setup));
        assert!(text.contains(&fen));
        assert!(text.find(variant).unwrap() < text.find(setup).unwrap());
        assert!(text.find(setup).unwrap() < text.find(&fen).unwrap());
        assert!(text.ends_with("\n\n1. e4 e5 2. Nf3 1-0\n"));
    }

    #[test]
    fn time_control_headers_map_every_preset_for_standard_and_chess960() {
        // Arrange — the closed preset set and both PGN variant forms.
        let cases = [
            (TimeControl::Blitz3Plus2, "180+2", "3+2"),
            (TimeControl::Blitz5Plus3, "300+3", "5+3"),
            (TimeControl::Rapid10Plus5, "600+5", "10+5"),
            (TimeControl::Rapid15Plus10, "900+10", "15+10"),
        ];
        let variants = [
            PgnVariant::Standard,
            PgnVariant::Chess960 {
                initial_fen: "rkrbbqnn/pppppppp/8/8/8/8/PPPPPPPP/RKRBBQNN w ACac - 0 1".to_owned(),
            },
        ];

        for variant in variants {
            for (tc, pgn_value, label) in cases {
                // Act
                let mut game = sample_game();
                game.time_control = tc;
                game.variant = variant.clone();
                let text = game.to_pgn();

                // Assert — actual base+increment and label survive either variant.
                assert!(
                    text.contains(&format!("[TimeControl \"{pgn_value}\"]\n")),
                    "{variant:?} {tc:?} must map TimeControl to {pgn_value}"
                );
                assert!(
                    text.contains(&format!("[GuzGanTC \"{label}\"]\n")),
                    "{variant:?} {tc:?} must map GuzGanTC to {label}"
                );
            }
        }
    }

    #[test]
    fn result_header_and_movetext_token_stay_consistent_for_every_outcome_kind() {
        // Arrange — one representative outcome per result/termination pair.
        let cases = [
            (
                GameOutcome::Win {
                    winner: Color::White,
                    reason: WinReason::Mate,
                },
                "1-0",
                "normal",
            ),
            (
                GameOutcome::Win {
                    winner: Color::Black,
                    reason: WinReason::Timeout,
                },
                "0-1",
                "time forfeit",
            ),
            (
                GameOutcome::Win {
                    winner: Color::White,
                    reason: WinReason::Resignation,
                },
                "1-0",
                "resignation",
            ),
            (
                GameOutcome::Draw {
                    reason: DrawReason::Stalemate,
                },
                "1/2-1/2",
                "normal",
            ),
            (GameOutcome::Abandoned, "*", "abandoned"),
        ];

        for (outcome, result, termination) in cases {
            // Act
            let mut game = sample_game();
            game.outcome = outcome;
            let text = game.to_pgn();

            // Assert — header pair, and the same result closing the text.
            assert!(text.contains(&format!("[Result \"{result}\"]\n")));
            assert!(text.contains(&format!("[Termination \"{termination}\"]\n")));
            let movetext = text.split("\n\n").nth(1).expect("movetext section exists");
            let last_token = movetext.trim_end().rsplit(' ').next().expect("result token");
            assert_eq!(last_token, result, "movetext must end with {result}");
        }
    }

    #[test]
    fn elo_headers_render_as_rounded_integers() {
        // Arrange — a fractional rating and a .5 half case.
        let mut game = sample_game();
        game.white_elo = 1_499.5;
        game.black_elo = 1_598.4;

        // Act
        let text = game.to_pgn();

        // Assert — round half away from zero, exactly as f64::round does.
        assert!(text.contains("[WhiteElo \"1500\"]\n"));
        assert!(text.contains("[BlackElo \"1598\"]\n"));
    }

    #[test]
    fn header_values_escape_or_replace_pgn_breaking_characters() {
        // Arrange — a name containing everything that would break a tag
        // pair: `]` ends the tag, `\` is the escape introducer, `"`
        // closes the value, and a newline would split the header line.
        let mut game = sample_game();
        game.white = "A]B\"C\\D\nE".to_owned();

        // Act
        let text = game.to_pgn();

        // Assert — backslash doubled, quote escaped, `]` replaced, the
        // newline collapsed to a space, all inside one header line (so
        // the header section still has exactly 21 lines + blank +
        // movetext = 23).
        assert!(text.contains("[White \"A)B\\\"C\\\\D E\"]\n"));
        assert_eq!(text.lines().count(), 23);
    }

    #[test]
    fn movetext_wraps_within_80_columns_and_keeps_numbering_and_result() {
        // Arrange — 45 SAN moves (22 full pairs plus White's 23rd, a mate).
        let sans: Vec<String> = [
            "e4", "e5", "Nf3", "Nc6", "Bc4", "Bc5", "c3", "Nf6", "d4", "exd4",
            "cxd4", "Bb4+", "Bd2", "Bxd2+", "Nbxd2", "d5", "exd5", "Nxd5", "O-O", "O-O",
            "Re1", "Re8", "h3", "h6", "Nf1", "Ne7", "Ng3", "Ng6", "d5", "Nb4",
            "Bb3", "a5", "a4", "Ba2", "Nd4", "Nxd4", "Qxd4", "Qd6", "Ne4", "Nxe4",
            "Qxe4", "c6", "Nd5", "Qd7", "Qxf7#",
        ]
        .iter()
        .map(|san| (*san).to_owned())
        .collect();
        let mut game = sample_game();
        game.san_moves = sans.clone();

        // Act
        let text = game.to_pgn();

        // Assert — the movetext section only.
        let movetext = text.split("\n\n").nth(1).expect("movetext section exists");
        let lines: Vec<&str> = movetext.trim_end().split('\n').collect();
        assert!(lines.len() > 1, "45 moves must wrap onto several lines");
        for line in &lines {
            assert!(line.len() <= 80, "line exceeds 80 columns: {line:?}");
        }
        assert!(lines[0].starts_with("1. e4"));
        assert!(lines.last().expect("non-empty").ends_with("1-0"));

        // Numbering: the move numbers 1. … 23. appear once each, in order.
        let numbers: Vec<String> = lines
            .iter()
            .flat_map(|line| line.split_whitespace())
            .filter(|token| is_move_number(token))
            .map(str::to_owned)
            .collect();
        let expected_numbers: Vec<String> = (1..=23).map(|n| format!("{n}.")).collect();
        assert_eq!(numbers, expected_numbers);

        // The SAN sequence survives the wrap unchanged, in order.
        let reconstructed: Vec<&str> = lines
            .iter()
            .flat_map(|line| line.split_whitespace())
            .filter(|token| !is_move_number(token) && *token != "1-0")
            .collect();
        assert_eq!(reconstructed, sans.iter().map(String::as_str).collect::<Vec<_>>());
    }

    #[test]
    fn a_game_abandoned_before_any_move_renders_only_the_result_token() {
        // Arrange
        let mut game = sample_game();
        game.outcome = GameOutcome::Abandoned;
        game.san_moves = Vec::new();

        // Act
        let text = game.to_pgn();

        // Assert — abort headers, movetext reduced to the lone result.
        assert!(text.contains("[Result \"*\"]\n"));
        assert!(text.contains("[Termination \"abandoned\"]\n"));
        assert_eq!(text.split("\n\n").nth(1), Some("*\n"));
    }

    #[test]
    fn utc_formatting_covers_the_epoch_a_leap_day_and_a_modern_date() {
        // Arrange — 1970-01-01T00:00:00Z, the leap day 2024-02-29T12:00:00Z
        // and 2026-12-22T18:30:05Z, as seconds since the epoch.
        let cases = [
            (0_u64, "1970.01.01", "00:00:00", "1970-01-01_00-00-00"),
            (1_709_208_000_u64, "2024.02.29", "12:00:00", "2024-02-29_12-00-00"),
            (SAMPLE_SECS, "2026.12.22", "18:30:05", "2026-12-22_18-30-05"),
        ];

        for (secs, date, time, stem) in cases {
            // Act + Assert
            assert_eq!(pgn_date(secs), date, "Date header for {secs}s");
            assert_eq!(pgn_time(secs), time, "Time header for {secs}s");
            assert_eq!(filename_stem(secs), stem, "file-name stem for {secs}s");
        }
    }

    #[test]
    fn write_game_creates_a_missing_directory_and_the_expected_file() {
        // Arrange — the games directory does not exist yet.
        let dir = TempDir::new("create-dir");
        let games = dir.path().join("games");
        assert!(!games.exists());
        let game = sample_game();

        // Act
        let written = write_game(&games, &game).expect("game is saved");

        // Assert — directory created, file under the stamped name.
        assert!(games.is_dir());
        let expected_path = games.join("2026-12-22_18-30-05.pgn");
        assert_eq!(written, expected_path);
        assert!(expected_path.is_file());
    }

    #[test]
    fn a_written_file_reads_back_identical() {
        // Arrange — a pre-created games directory in a temp location.
        let dir = TempDir::new("round-trip");
        let games = dir.path().join("games");
        fs::create_dir_all(&games).expect("games dir is created");
        let game = sample_game();

        // Act
        let path = write_game(&games, &game).expect("game is saved");
        let read_back = fs::read_to_string(&path).expect("saved file is readable");

        // Assert — byte-for-byte round trip, headers and movetext intact.
        assert_eq!(read_back, game.to_pgn());
        assert!(read_back.starts_with("[Event \"GuzGan rated game\"]\n"));
        assert!(read_back.ends_with("1. e4 e5 2. Nf3 1-0\n"));
    }

    #[test]
    fn same_second_saves_get_distinct_sequential_filenames() {
        // Arrange — a shared games dir; every game began in the same second.
        let dir = TempDir::new("collisions");
        let games = dir.path().join("games");
        fs::create_dir_all(&games).expect("games dir is created");
        let game = sample_game();

        // Act — three saves stamped with the identical second.
        let first = write_game(&games, &game).expect("first save");
        let second = write_game(&games, &game).expect("second save");
        let third = write_game(&games, &game).expect("third save");

        // Assert — plain name, then -2, then -3, all as separate files.
        assert_eq!(first, games.join("2026-12-22_18-30-05.pgn"));
        assert_eq!(second, games.join("2026-12-22_18-30-05-2.pgn"));
        assert_eq!(third, games.join("2026-12-22_18-30-05-3.pgn"));
        for path in [&first, &second, &third] {
            assert!(path.is_file(), "{path:?} must exist");
        }
    }

    #[test]
    fn unique_path_reports_an_error_once_the_attempt_budget_is_spent() {
        // Arrange — the plain and the -2 names are taken, budget = 2.
        let dir = TempDir::new("exhausted");
        fs::create_dir_all(dir.path()).expect("dir exists");
        let stem = "2026-12-22_18-30-05";
        fs::write(dir.path().join(format!("{stem}.pgn")), "x").expect("seed plain name");
        fs::write(dir.path().join(format!("{stem}-2.pgn")), "x").expect("seed -2 name");

        // Act
        let error = unique_path(dir.path(), stem, 2).unwrap_err();

        // Assert — a descriptive error naming the exhausted stem.
        assert!(matches!(error, PgnError::FilenameExhausted { .. }));
        assert!(error.to_string().contains(stem));
    }

    #[test]
    fn write_game_surfaces_io_errors_instead_of_panicking() {
        // Arrange — the "directory" is actually a regular file.
        let dir = TempDir::new("io-error");
        fs::create_dir_all(dir.path()).expect("dir exists");
        let blocker = dir.path().join("not-a-dir");
        fs::write(&blocker, "file").expect("seed blocker");

        // Act
        let result = write_game(&blocker, &sample_game());

        // Assert — directory creation fails as a reported Io error.
        assert!(matches!(result, Err(PgnError::Io(_))));
    }
}
