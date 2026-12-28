//! Mock UCI engine: a tiny, std-only stand-in for a real chess engine so
//! GuzGan can be developed and tested without an external UCI engine.
//!
//! It speaks exactly the UCI subset GuzGan uses:
//! - `uci` → `id name MockGuzganEngine`, the option declarations, `uciok`
//! - `isready` → `readyok`
//! - `go` → the scripted eval line(s) if any (see `--score-cp` /
//!   `--score-mate` below), then `bestmove <next scripted move>`
//!   (`bestmove 0000` once the script is exhausted)
//! - `setoption` / `ucinewgame` / `position` are consumed silently, per
//!   the UCI rule that uninteresting input must be ignored
//! - `quit` or EOF ends the process
//!
//! CLI flags (all optional, validated up front):
//! - `--moves a,b,c` — scripted bestmoves in order; default: a small
//!   opening sequence. `ucinewgame` resets the index, so every game
//!   replays the script from the start.
//! - `--no-limit-strength` — omit the `UCI_LimitStrength` + `UCI_Elo`
//!   declarations; GuzGan must refuse to start games in this mode.
//! - `--no-chess960` — omit the `UCI_Chess960` declaration; standard games
//!   remain supported, but GuzGan must refuse Chess960 games.
//! - `--no-personality` — omit the Personality combo declaration.
//! - `--no-own-book` / `--own-book-spin` — omit `OwnBook` or declare it with
//!   the wrong type, for capability-aware native-search tests.
//! - `--score-cp N` — eval scripting: every `go` emits a final
//!   `info depth 1 score cp N` line immediately before `bestmove` (the
//!   standing evaluation the GUI parses for draw-offer judgment).
//! - `--score-mate M` — likewise, with `info depth 1 score mate M`.
//!   Both eval flags may be combined: the cp line is sent first and the
//!   mate line last, mirroring a search whose cp score is promoted into
//!   a mate announcement — the line closest to `bestmove` is the
//!   engine's final, last-known evaluation.
//! - `--log FILE` — record every received line to FILE. A test
//!   observability aid: it changes nothing about the UCI replies.
//!
//! stdout is flushed per line so the GUI side can read replies as soon
//! as they are produced.

use std::env;
use std::fs::File;
use std::io::{self, BufRead, Write};
use std::process::ExitCode;

/// Default script when `--moves` is absent: a short, sensible opening so
/// manual engineless runs of the app look like a real game.
const DEFAULT_MOVES: &[&str] = &["e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "g8f6"];

/// Parsed CLI flags.
struct MockConfig {
    moves: Vec<String>,
    declare_strength: bool,
    declare_chess960: bool,
    declare_personality: bool,
    declare_own_book: bool,
    own_book_check: bool,
    /// Eval scripting: a cp score announced right before every reply.
    score_cp: Option<i32>,
    /// Eval scripting: a mate score announced right before every reply.
    score_mate: Option<i32>,
    log_path: Option<String>,
}

fn main() -> ExitCode {
    let config = match parse_args(env::args().skip(1)) {
        Ok(config) => config,
        Err(message) => {
            eprintln!("mock_engine: {message}");
            eprintln!(
                "usage: mock_engine [--moves e2e4,e7e5,...] [--no-limit-strength] \
                 [--no-chess960] [--no-personality] [--no-own-book] [--own-book-spin] \
                 [--score-cp N] [--score-mate M] [--log FILE]"
            );
            return ExitCode::from(2);
        }
    };
    match run(&config) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("mock_engine: {error}");
            ExitCode::FAILURE
        }
    }
}

/// The UCI loop: read a line, answer it, repeat until `quit` or EOF.
fn run(config: &MockConfig) -> io::Result<()> {
    let mut log = open_log(&config.log_path)?;
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let mut next_move = 0usize;
    for line in stdin.lock().lines() {
        let line = line?; // EOF ends the loop, not an error
        let line = line.trim();
        log_line(&mut log, line)?;
        match line.split_whitespace().next().unwrap_or_default() {
            "uci" => reply_handshake(&mut out, config)?,
            "isready" => send(&mut out, "readyok")?,
            "go" => {
                let bestmove = match config.moves.get(next_move) {
                    Some(scripted) => {
                        next_move += 1;
                        scripted.clone()
                    }
                    // Script exhausted: the UCI null move.
                    None => "0000".to_owned(),
                };
                // Optional eval scripting: the final score line(s) right
                // before the reply, like a real engine's last info of a
                // search. With both flags set the mate line goes last, so
                // the line nearest `bestmove` is the standing evaluation.
                if let Some(cp) = config.score_cp {
                    send(&mut out, &format!("info depth 1 score cp {cp}"))?;
                }
                if let Some(mate) = config.score_mate {
                    send(&mut out, &format!("info depth 1 score mate {mate}"))?;
                }
                send(&mut out, &format!("bestmove {bestmove}"))?;
            }
            // A fresh game replays the script from its start.
            "ucinewgame" => next_move = 0,
            "quit" => break,
            // setoption / position / anything else: consumed silently.
            _ => {}
        }
    }
    Ok(())
}

/// The `uci` reply: engine name, option declarations, `uciok`.
fn reply_handshake(out: &mut impl Write, config: &MockConfig) -> io::Result<()> {
    send(out, "id name MockGuzganEngine")?;
    send(out, "option name Hash type spin default 16 min 1 max 33554432")?;
    send(out, "option name Threads type spin default 1 min 1 max 1024")?;
    if config.declare_strength {
        send(out, "option name UCI_LimitStrength type check default false")?;
        send(out, "option name UCI_Elo type spin default 1500 min 1320 max 3190")?;
    }
    if config.declare_chess960 {
        send(out, "option name UCI_Chess960 type check default false")?;
    }
    if config.declare_personality {
        send(
            out,
            "option name Personality type combo default Dynamic var Dynamic var Balanced var Amanda",
        )?;
    }
    if config.declare_own_book {
        let option_type = if config.own_book_check { "check" } else { "spin" };
        send(
            out,
            &format!("option name OwnBook type {option_type} default false"),
        )?;
    }
    send(out, "uciok")
}

/// One protocol line, flushed immediately: the GUI side reads line by line.
fn send(out: &mut impl Write, line: &str) -> io::Result<()> {
    writeln!(out, "{line}")?;
    out.flush()
}

/// Parse CLI flags. Unknown input is a hard error — this is a test tool,
/// so strictness beats tolerance here.
fn parse_args(args: impl Iterator<Item = String>) -> Result<MockConfig, String> {
    let mut config = MockConfig {
        moves: DEFAULT_MOVES.iter().map(|m| (*m).to_owned()).collect(),
        declare_strength: true,
        declare_chess960: true,
        declare_personality: true,
        declare_own_book: true,
        own_book_check: true,
        score_cp: None,
        score_mate: None,
        log_path: None,
    };
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--no-limit-strength" => config.declare_strength = false,
            "--no-chess960" => config.declare_chess960 = false,
            "--no-personality" => config.declare_personality = false,
            "--no-own-book" => config.declare_own_book = false,
            "--own-book-spin" => config.own_book_check = false,
            "--moves" => {
                let list = args
                    .next()
                    .ok_or("--moves needs a comma-separated list, e.g. --moves e2e4,e7e5")?;
                config.moves = list
                    .split(',')
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .map(str::to_owned)
                    .collect();
            }
            "--score-cp" => config.score_cp = Some(next_int(&mut args, "--score-cp")?),
            "--score-mate" => config.score_mate = Some(next_int(&mut args, "--score-mate")?),
            "--log" => {
                config.log_path = Some(args.next().ok_or("--log needs a file path")?);
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(config)
}

/// Take the next argument as an integer flag value, with a contextual
/// error naming the flag — malformed input is a hard error, like every
/// other mock_engine CLI mistake (strictness beats tolerance here).
fn next_int(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<i32, String> {
    let value = args
        .next()
        .ok_or_else(|| format!("{flag} needs an integer, e.g. {flag} 25"))?;
    value
        .parse::<i32>()
        .map_err(|_| format!("{flag} needs an integer, got {value:?}"))
}

/// Open the receive-log if requested (truncating any stale file).
fn open_log(path: &Option<String>) -> io::Result<Option<File>> {
    path.as_deref().map(File::create).transpose()
}

/// Record one received line, flushed so a test can read while we run.
fn log_line(log: &mut Option<File>, line: &str) -> io::Result<()> {
    if let Some(log) = log.as_mut() {
        writeln!(log, "{line}")?;
        log.flush()?;
    }
    Ok(())
}
