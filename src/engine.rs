//! UCI engine bridge: process lifecycle, boot handshake, option
//! declarations, strength limiting and non-blocking move requests.
//!
//! The module is deliberately free of GUI concerns (no egui imports) so
//! the whole bridge is headless-testable. A reader thread owns the
//! child's stdout from the moment of spawn, turns every protocol line
//! into an [`EngineEvent`] and forwards it over a `std::sync::mpsc`
//! channel; the application layer owns the other end of the channel and
//! wires repaints. Nothing here may block the UI indefinitely: the boot
//! handshake and every `isready` barrier are bounded waits that give up
//! with an [`EngineError`] instead of hanging, and every failure path
//! kills and reaps the child process so no zombie is ever left behind.
//!
//! Strength limiting follows the user-approved design: GuzGan only ever
//! plays limited-strength games via `UCI_LimitStrength` + `UCI_Elo`, and
//! refuses to start a game against an engine that does not declare both
//! options — no fallback (no time scaling, no hidden defaults).
//!
//! Pure vs. I/O: line/declaration/score parsing ([`parse_line`],
//! [`parse_option_line`], [`parse_info_score_line`]) and the declaration
//! lookups ([`declared_limit_strength`], [`declared_elo_bounds`]) are pure
//! functions fed raw strings, so they are unit-tested without a process;
//! [`UciEngine`] is the thin stateful shell around them.

// dead_code note: the generic declaration introspection `find_option` and
// `elo_option` are test-facing only — the production start flow uses the
// composed lookups (`limit_strength_option` + `elo_bounds`), and the
// mock-engine integration tests assert what the handshake collected
// through these two. Binary crate: `pub` alone does not make them
// reachable from outside, so the lint is silenced here, scoped to this
// module only.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::env;
use std::fmt;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
#[cfg(target_arch = "wasm32")]
use web_time::{Instant, SystemTime};
#[cfg(not(target_arch = "wasm32"))]
use std::time::{Instant, SystemTime};
#[cfg(windows)]
use std::os::windows::process::CommandExt;

use crate::config::EngineOption;

/// How long the boot handshake waits for `uciok` before giving up.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long each `isready` barrier of the game-start sequence may take.
const READY_TIMEOUT: Duration = Duration::from_secs(10);
/// Grace period after `quit` before the child is killed as a fallback.
const QUIT_TIMEOUT: Duration = Duration::from_secs(2);
/// Poll interval of the graceful-quit wait loop.
const QUIT_POLL_INTERVAL: Duration = Duration::from_millis(10);
/// Windows flag that prevents console-subsystem engines from opening a window.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// One `option ...` declaration from the engine's `uci` handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionDecl {
    /// Declared option name, joined back together if the engine split it
    /// over several tokens (e.g. `"Clear Hash"`).
    pub name: String,
    /// Declared UCI type; drives what GuzGan accepts as valid.
    pub option_type: OptionType,
    /// Declared default value, if any (`button` options have none).
    pub default: Option<String>,
    /// Declared lower bound (`spin` only).
    pub min: Option<i64>,
    /// Declared upper bound (`spin` only).
    pub max: Option<i64>,
    /// Declared choices (`combo` only), in declaration order.
    pub vars: Vec<String>,
}

/// The five UCI option types GuzGan needs to distinguish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionType {
    Check,
    Spin,
    Combo,
    Button,
    String,
}

/// A parsed line from the engine, as forwarded by the reader thread.
/// `registration` and `copyprotection` lines never become events, and
/// `info` lines only when they carry a score (see [`EngineEvent::Score`]);
/// all other `info` chatter stays ignored.
#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    /// `id name <x>` — engine name (used in PGN headers and error text).
    IdName(String),
    /// `option name <id> type <t> ...` — one declared option.
    Option(OptionDecl),
    /// `uciok` — handshake complete.
    UciOk,
    /// `readyok` — an `isready` barrier was passed.
    ReadyOk,
    /// `info ... score cp <n>` / `info ... score mate <m>` — the engine's
    /// current evaluation of the position it is searching, in centipawns
    /// from the perspective of the side to move in that position (the
    /// engine itself while it thinks); positive = good for the engine.
    ///
    /// A mate announcement carries no centipawn reading, so it arrives
    /// as `cp: 0` + `mate: Some(m)` (positive `m` = the engine delivers
    /// mate in `m`, negative = the engine gets mated in `|m|`). A
    /// `mate: Some(_)` is decisive regardless of the placeholder `cp`,
    /// and consumers MUST check `mate` first — a `cp` of 0 beside a mate
    /// is NOT a dead draw.
    ///
    /// Last-known-wins: engines stream `info ... score` lines
    /// continuously during a search and each event supersedes the
    /// previous — the consumer keeps the LATEST event as the engine's
    /// standing evaluation. Staleness: scores arrive while the engine
    /// thinks about ITS OWN reply, so the standing score always
    /// describes the position as of the engine's turn; the app layer
    /// holds it for draw-offer judgment (accept iff `|cp| <= 30` and no
    /// forced mate, per the approved design decision 8).
    Score { cp: i32, mate: Option<i32> },
    /// `bestmove <move>` — the engine's reply to `go`, carrying the wall
    /// time measured from when `go` was sent to when the line arrived.
    /// (Process timing only — game clocks live in the `clock` module.)
    BestMove { uci: String, elapsed: Duration },
    /// The Worker finished loading its Emscripten data package. Web startup
    /// uses this signal to begin the UCI handshake without blocking the UI.
    WorkerDataReady,
    /// Worker-side diagnostic stage, preserved for app startup diagnostics.
    WorkerStage(String),
    /// The engine Worker exited; an unexpected exit is accompanied by a
    /// `TransportError` immediately before this event.
    WorkerFinished,
    /// A Worker/protocol failure delivered asynchronously to the app.
    TransportError(String),
}

/// Remaining clocks and increments sent with a UCI `go` request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineClockTimes {
    pub white_ms: u64,
    pub black_ms: u64,
    pub white_increment_ms: u64,
    pub black_increment_ms: u64,
}

/// Everything that can go wrong around engine startup and communication.
/// Hand-rolled (no thiserror) to keep the dependency tree minimal; messages
/// are human-readable because they end up in the GUI.
#[derive(Debug)]
pub enum EngineError {
    /// The engine process could not be started at all.
    Spawn { command: String, source: io::Error },
    /// A command could not be delivered to the engine — the peer most likely
    /// exited already.
    Write(io::Error),
    /// No `uciok` within [`HANDSHAKE_TIMEOUT`]; dropping the transport
    /// cleans up its backend resources.
    HandshakeTimeout,
    /// No `readyok` within [`READY_TIMEOUT`]; the engine may have exited.
    ReadyTimeout,
    /// The engine cannot limit its strength via `UCI_LimitStrength` +
    /// `UCI_Elo`; the game start is refused (no fallback limiting).
    StrengthLimitingUnsupported(String),
    /// Chess960 requires a declared `UCI_Chess960` check option.
    Chess960Unsupported(String),
}

/// Command/event boundary for a running UCI peer.
///
/// The application and protocol lifecycle depend only on this interface;
/// a backend may deliver events from native pipes or a message-based
/// transport without exposing its I/O mechanism to callers.
pub trait UciTransport: 'static {
    /// Send one complete UCI command (without its line terminator).
    fn send(&mut self, command: &str) -> io::Result<()>;

    /// Events received from the peer, in transport delivery order.
    fn events(&self) -> &Receiver<EngineEvent>;

    /// Finish backend-specific shutdown after `quit` has been sent.
    fn shutdown(&mut self);
}

#[cfg(not(target_arch = "wasm32"))]
type BoxedUciTransport = Box<dyn UciTransport + Send>;
#[cfg(target_arch = "wasm32")]
type BoxedUciTransport = Box<dyn UciTransport>;

#[cfg(any(target_arch = "wasm32", test))]
#[path = "engine/worker_protocol.rs"]
mod worker_protocol;
#[cfg(target_arch = "wasm32")]
#[path = "engine/worker.rs"]
pub mod worker;
#[cfg(any(target_arch = "wasm32", test))]
#[path = "engine/web_client.rs"]
pub mod web_client;

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn { command, source } => {
                write!(f, "could not start the engine process `{command}`: {source}")
            }
            Self::Write(source) => write!(
                f,
                "could not send a command to the engine: {source} (it may have exited)"
            ),
            Self::HandshakeTimeout => write!(
                f,
                "the engine did not answer `uci` with `uciok` within {HANDSHAKE_TIMEOUT:?} \
                 and has been killed — is this really a UCI engine?"
            ),
            Self::ReadyTimeout => write!(
                f,
                "the engine did not answer `isready` within {READY_TIMEOUT:?} — \
                 it may have exited"
            ),
            Self::StrengthLimitingUnsupported(message) | Self::Chess960Unsupported(message) => {
                write!(f, "{message}")
            }
        }
    }
}

impl std::error::Error for EngineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Spawn { source, .. } | Self::Write(source) => Some(source),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Pure protocol parsing
// ---------------------------------------------------------------------------

/// Pure: turn one raw engine line into an event, or `None` for everything
/// GuzGan ignores (`info` lines without a score, `registration`,
/// `copyprotection`, unknown lines, blank lines). Whitespace between
/// tokens is arbitrary per the UCI spec.
pub fn parse_line(line: &str) -> Option<EngineEvent> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    match tokens.first().copied() {
        Some("uciok") => Some(EngineEvent::UciOk),
        Some("readyok") => Some(EngineEvent::ReadyOk),
        Some("id") => parse_id_line(&tokens),
        Some("option") => parse_option_line(line).map(EngineEvent::Option),
        // Scored info lines become Score events; unscored ones come back
        // as None from the score parser and are dropped like the rest of
        // the info chatter.
        Some("info") => parse_info_score_line(line),
        Some("bestmove") => parse_bestmove_line(&tokens),
        _ => None,
    }
}

/// Pure: `id name <engine name>` (the name may span several words).
/// `id author` and any other `id` line is ignored.
fn parse_id_line(tokens: &[&str]) -> Option<EngineEvent> {
    if tokens.get(1) != Some(&"name") {
        return None;
    }
    let name = tokens[2..].join(" ");
    if name.is_empty() {
        None
    } else {
        Some(EngineEvent::IdName(name))
    }
}

/// Pure: `bestmove <move>` — a trailing `ponder <move>` (and anything
/// else on the line) is ignored. The parser reports zero elapsed time;
/// the reader thread replaces it with the measured `go` → `bestmove`
/// latency.
fn parse_bestmove_line(tokens: &[&str]) -> Option<EngineEvent> {
    let uci = tokens.get(1).copied()?.to_owned();
    Some(EngineEvent::BestMove {
        uci,
        elapsed: Duration::ZERO,
    })
}

/// Pure: the evaluation payload of an `info ... score cp <n> ...` or
/// `info ... score mate <m> ...` line. The `score` pair may sit anywhere
/// among the other info fields (`depth`, `nodes`, `pv`, ...), all of
/// which are ignored; a `mate` score maps to the documented
/// `cp: 0` + `mate: Some(m)` shape (a mate announcement has no
/// centipawn reading). Lines without a `score cp/mate` pair — or with a
/// malformed value — yield `None`, so the caller drops them like any
/// other unscored `info` chatter.
fn parse_info_score_line(line: &str) -> Option<EngineEvent> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.first() != Some(&"info") {
        return None;
    }
    // `score` followed by a known kind, anywhere after the leading
    // `info` token; both tokens must exist, so a trailing `score` word
    // with nothing after it never matches.
    let score_at = (1..tokens.len().saturating_sub(1))
        .find(|&i| tokens[i] == "score" && matches!(tokens[i + 1], "cp" | "mate"))?;
    let value = tokens.get(score_at + 2)?.parse::<i32>().ok()?;
    let (cp, mate) = if tokens[score_at + 1] == "cp" {
        (value, None)
    } else {
        // Mate: the 0 placeholder is by construction, not a reading.
        (0, Some(value))
    };
    Some(EngineEvent::Score { cp, mate })
}

/// Pure: parse an
/// `option name <id> type <check|spin|combo|button|string> [default <d>]
/// [min <x>] [max <y>] [var <v>]...` declaration. The name may span
/// several tokens (e.g. `"Clear Hash"`); it ends at the first `type`
/// token followed by a known option type. Keywords after the type are
/// keyword/value pairs in any order; unknown tokens are skipped (UCI's
/// tolerance rule). Malformed lines yield `None` and are ignored.
fn parse_option_line(line: &str) -> Option<OptionDecl> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    // Shortest well-formed line: option name <id> type <t> (5 tokens).
    if tokens.len() < 5 || tokens[0] != "option" || tokens[1] != "name" {
        return None;
    }
    let type_at = (2..tokens.len() - 1)
        .find(|&i| tokens[i] == "type" && parse_option_type(tokens[i + 1]).is_some())?;
    let name = tokens[2..type_at].join(" ");
    if name.is_empty() {
        return None;
    }
    let mut decl = OptionDecl {
        name,
        option_type: parse_option_type(tokens[type_at + 1])?,
        default: None,
        min: None,
        max: None,
        vars: Vec::new(),
    };
    let rest = &tokens[type_at + 2..];
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            "default" => {
                decl.default = rest.get(i + 1).copied().map(str::to_owned);
                i += 2;
            }
            "min" => {
                decl.min = rest.get(i + 1).copied().and_then(|t| t.parse::<i64>().ok());
                i += 2;
            }
            "max" => {
                decl.max = rest.get(i + 1).copied().and_then(|t| t.parse::<i64>().ok());
                i += 2;
            }
            "var" => {
                if let Some(value) = rest.get(i + 1).copied() {
                    decl.vars.push(value.to_owned());
                }
                i += 2;
            }
            _ => i += 1,
        }
    }
    Some(decl)
}

/// Pure: the five UCI option types.
fn parse_option_type(token: &str) -> Option<OptionType> {
    match token {
        "check" => Some(OptionType::Check),
        "spin" => Some(OptionType::Spin),
        "combo" => Some(OptionType::Combo),
        "button" => Some(OptionType::Button),
        "string" => Some(OptionType::String),
        _ => None,
    }
}

/// Pure: the `setoption` wire format for a name/value pair.
fn setoption_line(name: &str, value: &str) -> String {
    format!("setoption name {name} value {value}")
}

/// Pure: clamp a rating into the engine's declared `UCI_Elo` bounds. Done
/// by hand because `Ord::clamp` panics when min > max, and a broken engine
/// declaration must never take the app down (the documented behavior for
/// reversed bounds is to prefer the minimum).
fn clamp_elo(rating: i64, min: i64, max: i64) -> i64 {
    if rating < min {
        min
    } else if rating > max {
        max
    } else {
        rating
    }
}

// ---------------------------------------------------------------------------
// Pure declaration lookups (free functions so unit tests can exercise the
// exact "feed raw lines, find the strength options" behavior without a
// live process; the UciEngine methods are thin delegations)
// ---------------------------------------------------------------------------

/// Pure: case-insensitive lookup of a declared option by name (UCI option
/// name matching is case-insensitive).
fn declared_option<'a>(
    options: &'a BTreeMap<String, OptionDecl>,
    name: &str,
) -> Option<&'a OptionDecl> {
    options.values().find(|decl| decl.name.eq_ignore_ascii_case(name))
}

/// Pure: the declared `UCI_LimitStrength`, but only if it is a `check` —
/// anything else cannot be set to `true` meaningfully.
fn declared_limit_strength(options: &BTreeMap<String, OptionDecl>) -> Option<&OptionDecl> {
    let decl = declared_option(options, "UCI_LimitStrength")?;
    (decl.option_type == OptionType::Check).then_some(decl)
}

/// Pure: the declared `UCI_Chess960`, but only if it is a `check`.
fn declared_chess960(options: &BTreeMap<String, OptionDecl>) -> Option<&OptionDecl> {
    let decl = declared_option(options, "UCI_Chess960")?;
    (decl.option_type == OptionType::Check).then_some(decl)
}

/// Pure: the declared `OwnBook`, but only if it is a boolean check.
fn declared_own_book(options: &BTreeMap<String, OptionDecl>) -> Option<&OptionDecl> {
    let decl = declared_option(options, "OwnBook")?;
    (decl.option_type == OptionType::Check).then_some(decl)
}

/// Keep an optional Personality value capability-aware: only declared combo
/// choices can be sent, and UCI combo values are matched exactly.
fn declared_personality_value<'a>(
    declaration: Option<&OptionDecl>,
    selected: Option<&'a str>,
) -> Option<&'a str> {
    let declaration = declaration.filter(|decl| {
        decl.name.eq_ignore_ascii_case("Personality") && decl.option_type == OptionType::Combo
    })?;
    selected.filter(|value| {
        declaration
            .vars
            .iter()
            .any(|choice| choice.as_str() == *value)
    })
}

/// Pure: the Chess960 setting for this game, if the engine declared it.
fn variant_option_value(chess960: bool, option_declared: bool) -> Option<&'static str> {
    option_declared.then_some(if chess960 { "true" } else { "false" })
}

/// Pure: the engine-book setting only when the handshake declared support.
fn own_book_option_value(allow_book: bool, option_declared: bool) -> Option<&'static str> {
    option_declared.then_some(if allow_book { "true" } else { "false" })
}

/// Build a protocol position command. FEN starts are always explicit;
/// standard starts retain the legacy `startpos` spelling.
fn position_command(initial_fen: Option<&str>, uci_moves: &[&str]) -> String {
    let start = initial_fen.map_or_else(
        || "position startpos".to_owned(),
        |fen| format!("position fen {fen}"),
    );
    if uci_moves.is_empty() {
        start
    } else {
        format!("{start} moves {}", uci_moves.join(" "))
    }
}

/// Format the clock-managed `go` command, appending an optional hard
/// movetime cap without changing the uncapped wire representation.
fn go_command(
    wtime_ms: u64,
    btime_ms: u64,
    winc_ms: u64,
    binc_ms: u64,
    movetime: Option<Duration>,
) -> String {
    let clocks = format!("go wtime {wtime_ms} btime {btime_ms} winc {winc_ms} binc {binc_ms}");
    match movetime {
        Some(cap) => format!("{clocks} movetime {}", cap.as_millis()),
        None => clocks,
    }
}

/// Pure: the declared `UCI_Elo`, but only if it is a `spin` with both
/// bounds declared — anything else cannot be clamped against.
fn declared_elo(options: &BTreeMap<String, OptionDecl>) -> Option<&OptionDecl> {
    let decl = declared_option(options, "UCI_Elo")?;
    let bounded_spin =
        decl.option_type == OptionType::Spin && decl.min.is_some() && decl.max.is_some();
    bounded_spin.then_some(decl)
}

/// Pure: the declared `UCI_Elo` bounds as `(min, max)`; `None` unless the
/// option is a spin with both bounds. The UI's max-rating selector uses
/// this range.
fn declared_elo_bounds(options: &BTreeMap<String, OptionDecl>) -> Option<(i64, i64)> {
    let decl = declared_elo(options)?;
    Some((decl.min?, decl.max?))
}

// ---------------------------------------------------------------------------
// Shared go → bestmove timing
// ---------------------------------------------------------------------------

/// Stamp the moment `go` is sent (shared with the reader thread). The
/// mutex cannot be poisoned by this code, but recovering the data beats
/// propagating a panic across threads.
fn store_go_start(state: &Arc<Mutex<Option<Instant>>>) {
    let mut go_start = state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *go_start = Some(Instant::now());
}

/// Take (and clear) the `go` stamp, so a stray `bestmove` without a `go`
/// measures zero instead of a stale interval.
fn take_go_start(state: &Arc<Mutex<Option<Instant>>>) -> Option<Instant> {
    let mut go_start = state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    go_start.take()
}

// ---------------------------------------------------------------------------
// UciEngine
// ---------------------------------------------------------------------------

/// A running UCI peer plus everything learned from its handshake. The
/// backend owns its resources and cleans them up when dropped.
pub struct UciEngine {
    /// Backend-neutral command/event endpoint.
    transport: BoxedUciTransport,
    /// Engine name from `id name` (kept for PGN headers and error text).
    name: Option<String>,
    /// Option declarations from the handshake, keyed by declared name.
    options: BTreeMap<String, OptionDecl>,
}

impl UciEngine {
    /// Start the engine and run the boot lifecycle with no custom options.
    /// Sends `uci`, collects declarations until `uciok`, then passes an
    /// initialization `isready` barrier.
    ///
    /// `command` is split on whitespace into program + arguments, so
    /// `"mock_engine --moves e2e4,e7e5"` works. No shell is involved.
    pub fn spawn(command: &str) -> Result<Self, EngineError> {
        Self::spawn_with_options(command, &[])
    }

    /// Start the engine, complete its UCI handshake, apply each configured
    /// option once, then wait for the engine's initialization `readyok`.
    /// Options are applied only after `uciok`, when declarations are known,
    /// and before the readiness barrier.
    pub fn spawn_with_options(
        command: &str,
        config_options: &[EngineOption],
    ) -> Result<Self, EngineError> {
        let transport = NativeProcessTransport::spawn(command)?;
        Self::from_transport_with_options(transport, config_options)
    }

    /// Initialize an engine over an already-created transport. This is the
    /// integration point for alternate backends; it runs the same UCI
    /// handshake and readiness barrier as [`Self::spawn`].
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_transport<T: UciTransport + Send>(transport: T) -> Result<Self, EngineError> {
        Self::from_transport_with_options(transport, &[])
    }

    /// Initialize an engine over an already-created transport and apply
    /// configured options before its initial readiness barrier.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_transport_with_options<T: UciTransport + Send>(
        transport: T,
        config_options: &[EngineOption],
    ) -> Result<Self, EngineError> {
        Self::initialize_transport(Box::new(transport), config_options)
    }

    /// Initialize an engine over a target-local transport on single-threaded
    /// targets where transport handles need not implement `Send`.
    #[cfg(target_arch = "wasm32")]
    pub fn from_transport<T: UciTransport>(transport: T) -> Result<Self, EngineError> {
        Self::from_transport_with_options(transport, &[])
    }

    /// Target-local variant of [`Self::from_transport_with_options`].
    #[cfg(target_arch = "wasm32")]
    pub fn from_transport_with_options<T: UciTransport>(
        transport: T,
        config_options: &[EngineOption],
    ) -> Result<Self, EngineError> {
        Self::initialize_transport(Box::new(transport), config_options)
    }

    fn initialize_transport(
        transport: BoxedUciTransport,
        config_options: &[EngineOption],
    ) -> Result<Self, EngineError> {
        let mut engine = Self {
            transport,
            name: None,
            options: BTreeMap::new(),
        };
        if let Err(error) = engine.handshake() {
            // Dropping the transport cleans up native children and releases
            // alternate backends on every failed initialization path.
            drop(engine);
            return Err(error);
        }
        let initialization = engine
            .apply_config_options(config_options)
            .and_then(|()| engine.wait_ready());
        if let Err(error) = initialization {
            drop(engine);
            return Err(error);
        }
        Ok(engine)
    }

    /// Engine name from `id name`, if the engine sent one.
    pub fn engine_name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Case-insensitive lookup of a declared option by name.
    pub fn find_option(&self, name: &str) -> Option<&OptionDecl> {
        declared_option(&self.options, name)
    }

    /// The declared `UCI_LimitStrength` option, but only if it is a check.
    pub fn limit_strength_option(&self) -> Option<&OptionDecl> {
        declared_limit_strength(&self.options)
    }

    /// The declared `UCI_Elo` option, but only if it is a bounded spin.
    pub fn elo_option(&self) -> Option<&OptionDecl> {
        declared_elo(&self.options)
    }

    /// Declared `UCI_Elo` bounds `(min, max)` for the max-rating selector.
    pub fn elo_bounds(&self) -> Option<(i64, i64)> {
        declared_elo_bounds(&self.options)
    }

    /// The declared `UCI_Chess960` option, but only if it is a check.
    pub fn chess960_option(&self) -> Option<&OptionDecl> {
        declared_chess960(&self.options)
    }

    /// The declared `OwnBook` option, but only if it is a check.
    pub fn own_book_option(&self) -> Option<&OptionDecl> {
        declared_own_book(&self.options)
    }

    /// Per-game setup: validate strength support, set `UCI_Chess960` when
    /// declared, then set the clamped `UCI_Elo` and
    /// `UCI_LimitStrength=true`, send `ucinewgame`, then pass an `isready`
    /// barrier. Configured options are applied once during spawn and are
    /// not replayed for each game.
    ///
    /// `max_elo` is clamped to the engine's declared `UCI_Elo` bounds.
    ///
    /// If the strength limiting is not usable — `UCI_LimitStrength`
    /// missing or not a check, `UCI_Elo` missing or without declared
    /// bounds — the game start is refused before anything is sent:
    /// GuzGan never falls back to another limiting method (user decision).
    pub fn start_new_game(&mut self, max_elo: i64) -> Result<(), EngineError> {
        self.start_new_game_for_variant(max_elo, false)
    }

    /// Start a game in standard chess or Chess960 mode.
    ///
    /// Chess960 requires a declared `UCI_Chess960` check option. If the
    /// option exists, its value is set before `ucinewgame`; engines without
    /// it retain the standard-game sequence.
    pub fn start_new_game_for_variant(
        &mut self,
        max_elo: i64,
        chess960: bool,
    ) -> Result<(), EngineError> {
        self.start_new_game_for_variant_with_personality(max_elo, chess960, None)
    }

    /// Start a game and apply a committed session-only personality when the
    /// engine declared that exact value in its Personality combo.
    pub fn start_new_game_for_variant_with_personality(
        &mut self,
        max_elo: i64,
        chess960: bool,
        personality: Option<&str>,
    ) -> Result<(), EngineError> {
        let (elo_min, elo_max) = match (self.limit_strength_option().is_some(), self.elo_bounds()) {
            (true, Some(bounds)) => bounds,
            _ => {
                return Err(EngineError::StrengthLimitingUnsupported(
                    self.strength_gap_message(),
                ))
            }
        };
        if chess960 && self.chess960_option().is_none() {
            return Err(EngineError::Chess960Unsupported(
                self.chess960_gap_message(),
            ));
        }
        if let Some(value) = variant_option_value(chess960, self.chess960_option().is_some()) {
            self.send(&setoption_line("UCI_Chess960", value))?;
        }
        if let Some(value) =
            declared_personality_value(self.find_option("Personality"), personality)
        {
            self.send(&setoption_line("Personality", value))?;
        }
        self.send(&setoption_line(
            "UCI_Elo",
            &clamp_elo(max_elo, elo_min, elo_max).to_string(),
        ))?;
        self.send(&setoption_line("UCI_LimitStrength", "true"))?;
        log::debug!("UCI sending ucinewgame at {:?}", SystemTime::now());
        self.send("ucinewgame")?;
        let ready_started_at = Instant::now();
        log::debug!(
            "UCI per-game readiness barrier started at {:?}",
            SystemTime::now()
        );
        let result = self.wait_ready();
        log::debug!(
            "UCI per-game readiness barrier finished at {:?}: elapsed={:?}, result={result:?}",
            SystemTime::now(),
            ready_started_at.elapsed()
        );
        result
    }

    /// Apply configured engine options in file order. Values may be
    /// hand-edited home-relative paths; the engine receives them expanded
    /// because the kernel never expands `~`. Personality is session-only:
    /// the app validates it against the handshake and sends it at game start.
    fn apply_config_options(&mut self, config_options: &[EngineOption]) -> Result<(), EngineError> {
        for option in config_options {
            if option.name.eq_ignore_ascii_case("Personality") {
                continue;
            }
            self.send(&setoption_line(
                &option.name,
                &crate::config::expand_tilde(&option.value),
            ))?;
        }
        Ok(())
    }

    /// Ask the engine to move and return immediately (non-blocking): the
    /// reply arrives later as an [`EngineEvent::BestMove`] on the event
    /// channel, carrying the wall time from `go` to `bestmove`.
    ///
    /// All four clock values are passed through verbatim into the `go`
    /// line; the caller must put the ENGINE's own remaining time in the
    /// field matching its color (`wtime` if the engine plays White) —
    /// the bridge itself is color-agnostic.
    pub fn request_move(
        &mut self,
        uci_moves: &[&str],
        times: EngineClockTimes,
    ) -> Result<(), EngineError> {
        self.request_move_with_cap(uci_moves, times, None)
    }

    /// Ask the engine to move with an optional maximum search duration.
    /// When present, `movetime` is appended after the existing clock
    /// parameters; `None` preserves the legacy `go` command exactly.
    pub fn request_move_with_cap(
        &mut self,
        uci_moves: &[&str],
        times: EngineClockTimes,
        movetime: Option<Duration>,
    ) -> Result<(), EngineError> {
        self.request_move_from_fen_with_cap(None, uci_moves, times, movetime)
    }

    /// Request a move from a standard start position or a supplied initial
    /// FEN. Chess960 callers provide the retained GameState start FEN and
    /// its already mode-aware UCI history.
    pub fn request_move_from_fen(
        &mut self,
        initial_fen: Option<&str>,
        uci_moves: &[&str],
        times: EngineClockTimes,
    ) -> Result<(), EngineError> {
        self.request_move_from_fen_with_cap(initial_fen, uci_moves, times, None)
    }

    /// Request a move with an optional maximum search duration from a
    /// standard start position or supplied initial FEN.
    pub fn request_move_from_fen_with_cap(
        &mut self,
        initial_fen: Option<&str>,
        uci_moves: &[&str],
        times: EngineClockTimes,
        movetime: Option<Duration>,
    ) -> Result<(), EngineError> {
        self.request_move_from_fen_with_options(initial_fen, uci_moves, times, movetime, None)
    }

    /// Request a move while setting the engine's optional internal-book
    /// check before the position and search. Unsupported option declarations
    /// are ignored rather than sending an undeclared command.
    pub fn request_move_from_fen_with_cap_and_own_book(
        &mut self,
        initial_fen: Option<&str>,
        uci_moves: &[&str],
        times: EngineClockTimes,
        movetime: Option<Duration>,
        allow_book: bool,
    ) -> Result<(), EngineError> {
        self.request_move_from_fen_with_options(
            initial_fen,
            uci_moves,
            times,
            movetime,
            Some(allow_book),
        )
    }

    fn request_move_from_fen_with_options(
        &mut self,
        initial_fen: Option<&str>,
        uci_moves: &[&str],
        times: EngineClockTimes,
        movetime: Option<Duration>,
        allow_book: Option<bool>,
    ) -> Result<(), EngineError> {
        if let Some(allow_book) = allow_book
            && let Some(value) = own_book_option_value(allow_book, self.own_book_option().is_some())
        {
            self.send(&setoption_line("OwnBook", value))?;
        }
        let position = position_command(initial_fen, uci_moves);
        self.send(&position)?;
        // Stamp before `go` leaves so a fast reply can never race the stamp.
        let go = go_command(
            times.white_ms,
            times.black_ms,
            times.white_increment_ms,
            times.black_increment_ms,
            movetime,
        );
        log::debug!("UCI sending go at {:?}: {go}", SystemTime::now());
        self.send(&go)
    }

    /// The event channel end owned by the UI; drain with `try_recv` in the
    /// GUI loop. The reader thread never blocks on this side.
    pub fn events(&self) -> &Receiver<EngineEvent> {
        self.transport.events()
    }

    /// Terminate the engine by sending `quit` and delegating backend-specific
    /// shutdown behavior to its transport.
    pub fn quit(&mut self) -> Result<(), EngineError> {
        let write_result = self.send("quit");
        self.transport.shutdown();
        write_result
    }

    /// Human-readable explanation of which strength options are missing —
    /// ends up verbatim in the UI's game-start error.
    fn strength_gap_message(&self) -> String {
        let mut missing: Vec<&str> = Vec::new();
        if self.limit_strength_option().is_none() {
            missing.push("`UCI_LimitStrength` (type check)");
        }
        if self.elo_bounds().is_none() {
            missing.push("`UCI_Elo` (type spin with declared min and max)");
        }
        let engine = self.name.as_deref().unwrap_or("the engine");
        format!(
            "{engine} does not support strength limiting: its `uci` handshake declared \
             no {missing} option. GuzGan limits strength only via UCI_LimitStrength \
             + UCI_Elo and refuses to start the game instead of falling back to \
             another method",
            missing = missing.join(" and ")
        )
    }

    /// Human-readable explanation for engines that cannot play Chess960.
    fn chess960_gap_message(&self) -> String {
        let engine = self.name.as_deref().unwrap_or("the engine");
        format!(
            "{engine} does not support Chess960: its `uci` handshake did not declare \
             `UCI_Chess960` as a check option"
        )
    }

    /// One protocol command delivered through the active transport.
    fn send(&mut self, command: &str) -> Result<(), EngineError> {
        self.transport.send(command).map_err(EngineError::Write)
    }

    /// Boot handshake: send `uci` and gather `id name` + option
    /// declarations until `uciok`, bounded by [`HANDSHAKE_TIMEOUT`].
    /// A dead engine shows up as a disconnected channel, which lands in
    /// the same `HandshakeTimeout` error (killed on the way out).
    fn handshake(&mut self) -> Result<(), EngineError> {
        self.send("uci")?;
        let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(EngineError::HandshakeTimeout);
            }
            match self.transport.events().recv_timeout(remaining) {
                Ok(EngineEvent::IdName(name)) => self.name = Some(name),
                Ok(EngineEvent::Option(decl)) => {
                    self.options.insert(decl.name.clone(), decl);
                }
                Ok(EngineEvent::UciOk) => return Ok(()),
                // A stray readyok/bestmove during the handshake is ignored.
                Ok(_) => {}
                Err(_) => return Err(EngineError::HandshakeTimeout),
            }
        }
    }

    /// An `isready` barrier: send `isready`, then wait for the matching
    /// `readyok`, bounded by [`READY_TIMEOUT`]. Lines arriving in between
    /// are dropped — the engine is idle while a game is being prepared.
    fn wait_ready(&mut self) -> Result<(), EngineError> {
        self.send("isready")?;
        let deadline = Instant::now() + READY_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(EngineError::ReadyTimeout);
            }
            match self.transport.events().recv_timeout(remaining) {
                Ok(EngineEvent::ReadyOk) => return Ok(()),
                Ok(_) => {}
                // Disconnected: the reader hit EOF, the engine has exited.
                Err(_) => return Err(EngineError::ReadyTimeout),
            }
        }
    }
}

/// Launch the engine process with piped stdin/stdout. Stderr is discarded:
/// an engine's chatter must never corrupt the GUI's terminal. The returned
/// child has its stdin/stdout handles already taken (owned by the caller /
/// the reader thread).
fn spawn_process(command: &str) -> Result<(Child, ChildStdin, ChildStdout), EngineError> {
    let mut words = command.split_whitespace();
    let program = words.next().ok_or_else(|| EngineError::Spawn {
        command: command.to_owned(),
        source: io::Error::new(io::ErrorKind::InvalidInput, "the engine command is empty"),
    })?;
    let expanded_program = crate::config::expand_tilde(program);
    let executable = resolve_executable(&expanded_program);
    let mut process = Command::new(
        executable
            .as_deref()
            .unwrap_or_else(|| Path::new(&expanded_program)),
    );
    if let Some(executable) = &executable
        && let Some(directory) = executable.parent()
    {
        process.current_dir(directory);
    }
    process
        .args(words.map(crate::config::expand_tilde))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    process.creation_flags(CREATE_NO_WINDOW);
    let mut child = process
        .spawn()
        .map_err(|source| EngineError::Spawn { command: command.to_owned(), source })?;
    // piped() guarantees both handles; these take() failures are kept
    // defensive anyway so a stdlib surprise becomes an error, not a panic.
    let stdin = take_pipe(&mut child.stdin, command, "engine stdin was not piped")?;
    let stdout = take_pipe(&mut child.stdout, command, "engine stdout was not piped")?;
    Ok((child, stdin, stdout))
}

/// Native implementation of the command/event boundary. The reader thread
/// owns stdout; this value owns stdin and the child lifecycle.
struct NativeProcessTransport {
    child: Child,
    stdin: ChildStdin,
    events: Receiver<EngineEvent>,
    go_started: Arc<Mutex<Option<Instant>>>,
}

impl NativeProcessTransport {
    fn spawn(command: &str) -> Result<Self, EngineError> {
        let (child, stdin, stdout) = spawn_process(command)?;
        let go_started = Arc::new(Mutex::new(None));
        let (sender, events) = mpsc::channel();
        start_reader_thread(stdout, sender, Arc::clone(&go_started));
        Ok(Self {
            child,
            stdin,
            events,
            go_started,
        })
    }
}

impl UciTransport for NativeProcessTransport {
    fn send(&mut self, command: &str) -> io::Result<()> {
        if command == "go" || command.starts_with("go ") {
            store_go_start(&self.go_started);
        }
        writeln!(self.stdin, "{command}")?;
        self.stdin.flush()
    }

    fn events(&self) -> &Receiver<EngineEvent> {
        &self.events
    }

    fn shutdown(&mut self) {
        let deadline = Instant::now() + QUIT_TIMEOUT;
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => thread::sleep(QUIT_POLL_INTERVAL),
                // The child can no longer be queried: force-kill below.
                Err(_) => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for NativeProcessTransport {
    fn drop(&mut self) {
        // Safety net for every exit path, including a failed handshake or
        // an engine that ignores `quit`: never leak a child or zombie.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Resolve an executable path without changing process state. Explicit
/// relative paths are anchored to the current directory; bare names are
/// searched through PATH. A resolved absolute path lets the child use the
/// executable's parent as its working directory on all platforms.
fn resolve_executable(program: &str) -> Option<PathBuf> {
    let path = Path::new(program);
    if path.is_absolute() {
        return path.canonicalize().ok();
    }
    let launch_dir = env::current_dir().ok()?;
    let search_path = env::var_os("PATH");
    resolve_executable_from(program, &launch_dir, search_path.as_deref())
}

/// Resolve from the launch directory first. Explicit relative paths stay
/// anchored there; bare names fall back to `PATH` when no local executable
/// exists.
fn resolve_executable_from(
    program: &str,
    launch_dir: &Path,
    search_path: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    let path = Path::new(program);
    if path.is_absolute() {
        return path.canonicalize().ok();
    }

    let launch_relative = crate::config::resolve_launch_relative_path(path, launch_dir);
    if path.components().count() > 1 {
        return launch_relative.canonicalize().ok();
    }
    if let Some(local_executable) = executable_candidates(launch_relative)
        .into_iter()
        .find_map(|candidate| candidate.canonicalize().ok())
    {
        return Some(local_executable);
    }

    let search_path = search_path?;
    env::split_paths(&search_path)
        .flat_map(|directory| executable_candidates(directory.join(path)))
        .find_map(|candidate| candidate.canonicalize().ok())
}

/// Candidate paths used when looking up a bare executable name. Windows
/// permits PATHEXT-based lookup for names without an explicit extension.
fn executable_candidates(path: PathBuf) -> Vec<PathBuf> {
    if path.is_file() {
        return vec![path];
    }

    #[cfg(windows)]
    if path.extension().is_none() {
        let extensions = env::var_os("PATHEXT").unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());
        return extensions
            .to_string_lossy()
            .split(';')
            .filter(|extension| !extension.is_empty())
            .map(|extension| path.with_extension(extension.trim_start_matches('.')))
            .collect();
    }

    Vec::new()
}

/// Extract a piped child handle with a contextual error if it is missing.
fn take_pipe<T>(pipe: &mut Option<T>, command: &str, message: &str) -> Result<T, EngineError> {
    pipe.take().ok_or_else(|| EngineError::Spawn {
        command: command.to_owned(),
        source: io::Error::new(io::ErrorKind::BrokenPipe, message),
    })
}

/// Own the child's stdout from spawn: read protocol lines forever, parse
/// them into events and forward them to the UI. Exits on EOF (engine
/// gone) or once the UI side has hung up. When the thread ends, the
/// sender drops and any later `recv` reports `Disconnected` instead of
/// hanging — the UI can never deadlock on a dead engine.
fn start_reader_thread(
    stdout: ChildStdout,
    sender: Sender<EngineEvent>,
    go_started: Arc<Mutex<Option<Instant>>>,
) {
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            let Some(event) = parse_line(&line) else { continue };
            // bestmove carries the go → bestmove wall time (process
            // timing, not game-clock logic).
            let event = match event {
                EngineEvent::BestMove { uci, .. } => {
                    let elapsed = take_go_start(&go_started)
                        .map_or(Duration::ZERO, |go| go.elapsed());
                    log::debug!(
                        "UCI bestmove read at {:?}: move={uci}, go-to-bestmove={elapsed:?}",
                        SystemTime::now()
                    );
                    EngineEvent::BestMove { uci, elapsed }
                }
                other => other,
            };
            if sender.send(event).is_err() {
                break;
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Unit tests — pure protocol parsing, no process needed
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static NEXT_PATH_TEST_ID: AtomicU64 = AtomicU64::new(0);

    struct RecordingTransport {
        commands: Arc<Mutex<Vec<String>>>,
        events: Receiver<EngineEvent>,
        shutdown_called: Arc<Mutex<bool>>,
    }

    impl UciTransport for RecordingTransport {
        fn send(&mut self, command: &str) -> io::Result<()> {
            self.commands
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(command.to_owned());
            Ok(())
        }

        fn events(&self) -> &Receiver<EngineEvent> {
            &self.events
        }

        fn shutdown(&mut self) {
            *self
                .shutdown_called
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
        }
    }

    fn path_test_dir(tag: &str) -> PathBuf {
        let id = NEXT_PATH_TEST_ID.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!(
            "guzgan-engine-path-{tag}-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("path-test directory is created");
        path
    }

    #[test]
    fn bare_engine_name_prefers_launch_directory_then_falls_back_to_path() {
        let launch_dir = path_test_dir("launch");
        let path_dir = path_test_dir("path");
        let local_program = launch_dir.join("stockfish");
        let path_program = path_dir.join("stockfish");
        fs::write(&local_program, b"local").expect("local engine fixture is created");
        fs::write(&path_program, b"path").expect("PATH engine fixture is created");
        let search_path = env::join_paths([path_dir.as_path()]).expect("PATH is encoded");

        assert_eq!(
            resolve_executable_from("stockfish", &launch_dir, Some(&search_path)),
            Some(local_program.canonicalize().expect("local path resolves"))
        );

        fs::remove_file(&local_program).expect("local engine fixture is removed");
        assert_eq!(
            resolve_executable_from("stockfish", &launch_dir, Some(&search_path)),
            Some(path_program.canonicalize().expect("PATH path resolves"))
        );

        fs::remove_dir_all(launch_dir).expect("launch fixture is cleaned");
        fs::remove_dir_all(path_dir).expect("PATH fixture is cleaned");
    }

    #[test]
    fn explicit_relative_engine_path_uses_launch_directory() {
        let launch_dir = path_test_dir("relative");
        let path_dir = path_test_dir("relative-path");
        let relative_program = PathBuf::from("engines").join("stockfish");
        let local_program = launch_dir.join(&relative_program);
        let path_program = path_dir.join(&relative_program);
        fs::create_dir_all(local_program.parent().expect("relative parent exists"))
            .expect("relative engine directory is created");
        fs::create_dir_all(path_program.parent().expect("PATH parent exists"))
            .expect("PATH engine directory is created");
        fs::write(&local_program, b"local").expect("relative engine fixture is created");
        fs::write(&path_program, b"path").expect("PATH engine fixture is created");
        let search_path = env::join_paths([path_dir.as_path()]).expect("PATH is encoded");

        assert_eq!(
            resolve_executable_from(
                &relative_program.to_string_lossy(),
                &launch_dir,
                Some(&search_path)
            ),
            Some(
                local_program
                    .canonicalize()
                    .expect("launch-relative path resolves")
            )
        );

        fs::remove_dir_all(launch_dir).expect("launch fixture is cleaned");
        fs::remove_dir_all(path_dir).expect("PATH fixture is cleaned");
    }

    #[test]
    fn injected_transport_runs_the_shared_handshake_and_delivers_events() {
        let (sender, events) = mpsc::channel();
        sender
            .send(EngineEvent::IdName("Injected Engine".to_owned()))
            .expect("name event is queued");
        sender
            .send(EngineEvent::Option(OptionDecl {
                name: "UCI_Elo".to_owned(),
                option_type: OptionType::Spin,
                default: Some("1500".to_owned()),
                min: Some(1000),
                max: Some(2500),
                vars: Vec::new(),
            }))
            .expect("option event is queued");
        sender.send(EngineEvent::UciOk).expect("uciok is queued");
        sender.send(EngineEvent::ReadyOk).expect("readyok is queued");
        sender
            .send(EngineEvent::Score { cp: 17, mate: None })
            .expect("post-handshake event is queued");

        let commands = Arc::new(Mutex::new(Vec::new()));
        let shutdown_called = Arc::new(Mutex::new(false));
        let transport = RecordingTransport {
            commands: Arc::clone(&commands),
            events,
            shutdown_called: Arc::clone(&shutdown_called),
        };

        let mut engine =
            UciEngine::from_transport(transport).expect("injected peer completes UCI startup");

        assert_eq!(engine.engine_name(), Some("Injected Engine"));
        assert_eq!(engine.elo_bounds(), Some((1000, 2500)));
        assert_eq!(
            engine
                .events()
                .recv_timeout(Duration::from_millis(10))
                .expect("later event remains available to the app"),
            EngineEvent::Score { cp: 17, mate: None }
        );
        assert_eq!(
            *commands.lock().unwrap_or_else(|poisoned| poisoned.into_inner()),
            vec!["uci".to_owned(), "isready".to_owned()]
        );

        engine.quit().expect("transport accepts quit");
        assert!(*shutdown_called.lock().unwrap_or_else(|p| p.into_inner()));
        assert_eq!(
            *commands.lock().unwrap_or_else(|poisoned| poisoned.into_inner()),
            vec!["uci".to_owned(), "isready".to_owned(), "quit".to_owned()]
        );
    }

    // ---- parse_line: handshake and reply lines ----

    #[test]
    fn parse_line_reads_uciok_and_readyok() {
        // Act + Assert
        assert_eq!(parse_line("uciok"), Some(EngineEvent::UciOk));
        assert_eq!(parse_line("readyok"), Some(EngineEvent::ReadyOk));
    }

    #[test]
    fn parse_line_tolerates_surrounding_whitespace() {
        // UCI allows arbitrary whitespace between tokens.
        assert_eq!(parse_line("  uciok  "), Some(EngineEvent::UciOk));
        assert_eq!(parse_line("\treadyok"), Some(EngineEvent::ReadyOk));
    }

    #[test]
    fn parse_line_reads_multi_word_id_name() {
        // Act + Assert — the name is everything after `id name`.
        assert_eq!(
            parse_line("id name Stockfish 16.1"),
            Some(EngineEvent::IdName("Stockfish 16.1".to_owned()))
        );
    }

    #[test]
    fn parse_line_ignores_id_author_and_empty_names() {
        assert_eq!(parse_line("id author T. Romstad"), None);
        assert_eq!(parse_line("id name"), None);
    }

    #[test]
    fn parse_line_reads_bestmove_and_ignores_ponder() {
        // Act + Assert — only the first move token matters; the parser
        // reports zero elapsed, the reader thread measures it.
        assert_eq!(
            parse_line("bestmove e7e8q ponder a7a6"),
            Some(EngineEvent::BestMove {
                uci: "e7e8q".to_owned(),
                elapsed: Duration::ZERO,
            })
        );
    }

    #[test]
    fn parse_line_ignores_unscored_info_registration_and_unknown_lines() {
        // Unscored `info` lines stay ignored (as do registration and
        // copyprotection lines per the UCI subset GuzGan implements), and
        // so is anything unknown or blank — scored info lines are the
        // exception, covered by the parse_info_score_line tests below.
        assert_eq!(parse_line("info depth 12 seldepth 15 nodes 12345 nps 67890"), None);
        assert_eq!(parse_line("info pv e2e4 e7e5"), None);
        assert_eq!(parse_line("info"), None);
        assert_eq!(parse_line("registration checking"), None);
        assert_eq!(parse_line("copyprotection ok"), None);
        assert_eq!(parse_line("what is this"), None);
        assert_eq!(parse_line(""), None);
    }

    // ---- parse_info_score_line: evaluations from info lines ----

    #[test]
    fn parse_line_reads_a_cp_score_among_other_info_fields() {
        // Arrange — the canonical engine shape: the score pair sits
        // mid-line and every other field (depth, nodes, pv, ...) is
        // ignored.
        let line =
            "info depth 12 seldepth 15 multipv 1 score cp 34 nodes 12345 nps 67890 pv e2e4 e7e5";
        // Act + Assert
        assert_eq!(parse_line(line), Some(EngineEvent::Score { cp: 34, mate: None }));
    }

    #[test]
    fn parse_line_reads_a_bare_cp_score_line() {
        // Arrange — the mock engine's minimal shape.
        // Act + Assert
        assert_eq!(parse_line("info score cp 30"), Some(EngineEvent::Score { cp: 30, mate: None }));
    }

    #[test]
    fn parse_line_reads_a_mate_score_as_cp_zero_with_mate() {
        // Act + Assert — a mate announcement has no centipawn reading,
        // so cp arrives as the documented 0 placeholder.
        assert_eq!(
            parse_line("info depth 1 score mate 3"),
            Some(EngineEvent::Score { cp: 0, mate: Some(3) })
        );
    }

    #[test]
    fn parse_line_reads_negative_cp_and_mate_scores() {
        // Act + Assert — negative cp = the engine is worse; negative
        // mate = the engine is getting mated in |m|.
        assert_eq!(parse_line("info score cp -50"), Some(EngineEvent::Score { cp: -50, mate: None }));
        assert_eq!(parse_line("info score mate -3"), Some(EngineEvent::Score { cp: 0, mate: Some(-3) }));
    }

    #[test]
    fn parse_line_ignores_malformed_score_lines() {
        // A `score` without kind or value, an unknown kind, a
        // non-integer value, or the pair outside an info line: all
        // ignored, never a panic and never a partial event.
        assert_eq!(parse_line("info score"), None);
        assert_eq!(parse_line("info score cp"), None);
        assert_eq!(parse_line("info score cp banana"), None);
        assert_eq!(parse_line("info score lowerbound"), None);
        assert_eq!(parse_line("score cp 30"), None);
    }

    #[test]
    fn consecutive_score_lines_supersede_each_other_last_known_wins() {
        // Arrange — one search's info stream, ending in a cp score
        // promoted into a mate announcement (what a real engine sends
        // once it finds a mating line).
        let lines = [
            "info depth 8 score cp 12",
            "info depth 10 score cp -50",
            "info depth 12 score mate 2",
        ];
        // Act — the reader thread turns every scored line into its own
        // event; the consumer keeps the latest as the standing score.
        let mut standing = None;
        for line in lines {
            let event = parse_line(line).expect("a scored info line parses");
            assert!(matches!(event, EngineEvent::Score { .. }), "not a Score event: {event:?}");
            standing = Some(event);
        }
        // Assert — the standing evaluation is the LAST line's.
        assert_eq!(standing, Some(EngineEvent::Score { cp: 0, mate: Some(2) }));
    }

    // ---- parse_option_line: option declarations ----

    #[test]
    fn parse_option_line_reads_a_bounded_spin() {
        // Arrange — the exact shape a real engine declares for UCI_Elo.
        let line = "option name UCI_Elo type spin default 1500 min 1320 max 3190";
        // Act
        let event = parse_line(line).expect("declaration line parses");
        let EngineEvent::Option(decl) = event else {
            panic!("expected an Option event, got {event:?}");
        };
        // Assert
        assert_eq!(decl.name, "UCI_Elo");
        assert_eq!(decl.option_type, OptionType::Spin);
        assert_eq!(decl.default.as_deref(), Some("1500"));
        assert_eq!(decl.min, Some(1320));
        assert_eq!(decl.max, Some(3190));
    }

    #[test]
    fn parse_option_line_reads_a_check_with_default() {
        // Arrange — single-token name, no min/max.
        let line = "option name UCI_LimitStrength type check default false";
        // Act
        let decl = parse_option_line(line).expect("declaration parses");
        // Assert
        assert_eq!(decl.name, "UCI_LimitStrength");
        assert_eq!(decl.option_type, OptionType::Check);
        assert_eq!(decl.default.as_deref(), Some("false"));
        assert_eq!(decl.min, None);
        assert_eq!(decl.max, None);
    }

    #[test]
    fn parse_option_line_handles_multi_token_names() {
        // Arrange — names like "Clear Hash" span several tokens and have
        // no default (button options take neither values nor defaults).
        let line = "option name Clear Hash type button";
        // Act
        let decl = parse_option_line(line).expect("declaration parses");
        // Assert
        assert_eq!(decl.name, "Clear Hash");
        assert_eq!(decl.option_type, OptionType::Button);
        assert_eq!(decl.default, None);
        assert!(decl.vars.is_empty());
    }

    #[test]
    fn parse_option_line_reads_combo_variables_in_order() {
        // Arrange
        let line = "option name Style type combo default Normal var Solid var Normal var Risky";
        // Act
        let decl = parse_option_line(line).expect("declaration parses");
        // Assert
        assert_eq!(decl.option_type, OptionType::Combo);
        assert_eq!(decl.default.as_deref(), Some("Normal"));
        assert_eq!(
            decl.vars,
            vec!["Solid".to_owned(), "Normal".to_owned(), "Risky".to_owned()]
        );
    }

    #[test]
    fn parse_option_line_reads_string_options() {
        // Arrange
        let line = "option name LogFile type string default log.txt";
        // Act
        let decl = parse_option_line(line).expect("declaration parses");
        // Assert
        assert_eq!(decl.option_type, OptionType::String);
        assert_eq!(decl.default.as_deref(), Some("log.txt"));
    }

    #[test]
    fn parse_option_line_rejects_malformed_declarations() {
        // No type at all, unknown type, not an option line, empty name,
        // and non-lowercase UCI keywords are all rejected (and then
        // ignored by parse_line).
        assert_eq!(parse_option_line("option name Broken"), None);
        assert_eq!(parse_option_line("option name X type widget default 1"), None);
        assert_eq!(parse_option_line("options name X type check"), None);
        assert_eq!(parse_option_line("option name type check"), None);
        assert_eq!(parse_option_line("option NAME X type check"), None);
    }

    #[test]
    fn parse_option_line_skips_broken_bounds_and_missing_values() {
        // Arrange — a non-numeric min is dropped, not fatal; a trailing
        // `default` with no value leaves the default unset.
        // Act
        let decl =
            parse_option_line("option name X type spin default 1 min abc max 10").expect("parses");
        // Assert
        assert_eq!(decl.min, None);
        assert_eq!(decl.max, Some(10));
        let decl = parse_option_line("option name X type check default").expect("parses");
        assert_eq!(decl.default, None);
    }

    // ---- declaration lookups over a map built from raw lines ----

    #[test]
    fn lookup_helpers_find_the_strength_options_from_raw_lines() {
        // Arrange — declarations exactly as engines send them, plus a
        // decoy whose name merely starts like UCI_Elo.
        let mut options = BTreeMap::new();
        for line in [
            "option name UCI_LimitStrength type check default false",
            "option name UCI_Elo type spin default 1500 min 1320 max 3190",
            "option name UCI_Elo_max type spin default 3190",
        ] {
            let decl = parse_option_line(line).expect("declaration parses");
            options.insert(decl.name.clone(), decl);
        }
        // Act + Assert — the helpers pick the right declarations.
        let limit = declared_limit_strength(&options).expect("UCI_LimitStrength is found");
        assert_eq!(limit.option_type, OptionType::Check);
        assert_eq!(declared_elo_bounds(&options), Some((1320, 3190)));
        // A UCI_Elo without declared bounds cannot be clamped against.
        options.insert(
            "UCI_Elo".to_owned(),
            parse_option_line("option name UCI_Elo type spin default 1500").expect("parses"),
        );
        assert_eq!(declared_elo(&options), None);
        // A UCI_LimitStrength of the wrong type is rejected too.
        options.insert(
            "UCI_LimitStrength".to_owned(),
            parse_option_line("option name UCI_LimitStrength type spin default 0 min 0 max 1")
                .expect("parses"),
        );
        assert_eq!(declared_limit_strength(&options), None);
    }

    #[test]
    fn chess960_option_requires_a_check_and_resets_by_variant() {
        let valid = parse_option_line("option name uci_chess960 type check default false")
            .expect("declaration parses");
        let mut options = BTreeMap::new();
        options.insert(valid.name.clone(), valid);
        assert_eq!(
            declared_chess960(&options).map(|decl| decl.option_type),
            Some(OptionType::Check)
        );
        assert_eq!(variant_option_value(true, true), Some("true"));
        assert_eq!(variant_option_value(false, true), Some("false"));
        assert_eq!(variant_option_value(true, false), None);

        let wrong_type =
            parse_option_line("option name UCI_Chess960 type string default false").unwrap();
        options.insert(wrong_type.name.clone(), wrong_type);
        assert_eq!(declared_chess960(&options), None);
    }

    #[test]
    fn own_book_option_is_only_available_as_a_check() {
        let valid = parse_option_line("option name ownbook type check default true")
            .expect("declaration parses");
        let mut options = BTreeMap::new();
        options.insert(valid.name.clone(), valid);
        assert_eq!(
            declared_own_book(&options).map(|decl| decl.option_type),
            Some(OptionType::Check)
        );
        assert_eq!(own_book_option_value(true, true), Some("true"));
        assert_eq!(own_book_option_value(false, true), Some("false"));
        assert_eq!(own_book_option_value(true, false), None);

        let wrong_type =
            parse_option_line("option name OwnBook type spin default 1 min 0 max 1")
                .expect("declaration parses");
        options.insert(wrong_type.name.clone(), wrong_type);
        assert_eq!(declared_own_book(&options), None);
    }

    #[test]
    fn lookup_is_case_insensitive_per_uci() {
        // Arrange — an engine that declared the option with odd casing.
        let decl =
            parse_option_line("option name uci_elo type spin default 1500 min 1320 max 3190")
                .expect("parses");
        let mut options = BTreeMap::new();
        options.insert(decl.name.clone(), decl);
        // Act + Assert
        assert!(declared_option(&options, "UCI_ELO").is_some());
        assert!(declared_option(&options, "uci_elo").is_some());
        assert!(declared_option(&options, "UCI_Elo").is_some());
    }

    // ---- command formatting + clamping ----

    #[test]
    fn setoption_line_uses_the_wire_format() {
        assert_eq!(setoption_line("UCI_Elo", "2000"), "setoption name UCI_Elo value 2000");
    }

    #[test]
    fn position_command_uses_fen_starts_and_preserves_standard_startpos() {
        let fen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        assert_eq!(position_command(None, &[]), "position startpos");
        assert_eq!(position_command(None, &["e2e4"]), "position startpos moves e2e4");
        assert_eq!(
            position_command(Some(fen), &["b1g1", "e8e7"]),
            format!("position fen {fen} moves b1g1 e8e7")
        );
        assert_eq!(position_command(Some(fen), &[]), format!("position fen {fen}"));
    }

    #[test]
    fn clamp_elo_clamps_into_the_declared_bounds() {
        assert_eq!(clamp_elo(1000, 1320, 3190), 1320); // below min
        assert_eq!(clamp_elo(5000, 1320, 3190), 3190); // above max
        assert_eq!(clamp_elo(2000, 1320, 3190), 2000); // inside
    }

    #[test]
    fn clamp_elo_never_panics_on_reversed_bounds() {
        // A broken engine declaration (min > max) must not take the app
        // down; the documented behavior is to prefer the minimum.
        assert_eq!(clamp_elo(2000, 3190, 1320), 3190);
    }
}
