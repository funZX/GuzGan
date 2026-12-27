//! TOML configuration: load, validate, and create the default file.
//!
//! On non-Windows platforms the config lives at
//! `~/.config/guzgan/config.toml` (XDG semantics: `$XDG_CONFIG_HOME`
//! overrides, `$HOME/.config` is the fallback). On Windows, config and
//! mutable data live under `%LOCALAPPDATA%\\GuzGan`. On the very first run
//! GuzGan writes a documented default file; on every start the file is parsed
//! and validated at this boundary so the rest of the app can rely on a sound
//! [`Config`]. Every failure is reported as a [`ConfigError`] value for the
//! startup error UI to surface — never a panic.
//!
//! Design: parsing + validation ([`parse_config`], [`Config::validate`]) are
//! pure string-in/result-out functions, separated from disk I/O
//! ([`load_config`], [`create_default_config`]) so both halves are
//! independently unit-testable. File paths are injected parameters, never
//! ambient; the only environment reads happen in the platform path helpers.

// dead_code note: `default_config` — the in-memory shape of the shipped
// default file — is test-facing only: the boot sequence writes the
// generated default file text and parses it, so no non-test code calls the
// function. The unit tests pin the generated text and the parsed shape
// together through it; this is a binary crate, so `pub` alone does not make
// it reachable from outside and the lint is silenced here, scoped to this
// module only.
#![allow(dead_code)]

use std::env;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Directory name GuzGan uses inside the XDG config root.
const APP_DIR: &str = "guzgan";
/// Directory name GuzGan uses in the Windows local application data root.
const WINDOWS_APP_DIR: &str = "GuzGan";
/// File name of the configuration inside the config directory.
const CONFIG_FILE: &str = "config.toml";
/// Subdirectory of the config dir that receives one PGN file per game.
const GAMES_DIR: &str = "games";
/// Legacy per-control rating file retained as a user backup.
const LEGACY_RATING_FILE: &str = "rating.json";
/// Separate four-category rating state; never read the legacy file.
const CATEGORY_RATING_FILE: &str = "rating_categories.json";
/// Default Polyglot opening book file name beside the application executable.
const POLYGLOT_BOOK_FILE: &str = "rodent.bin";
/// Persisted scale must match the responsive layout's supported range.
const MIN_WINDOW_SCALE: f32 = 0.5;
const MAX_WINDOW_SCALE: f32 = 1.5;
/// Keep persisted logical-point positions within a generous but finite range.
const MAX_WINDOW_POSITION: i32 = 1_000_000;

/// Immutable, build-time configuration used only by the browser target.
#[cfg(any(target_arch = "wasm32", test))]
const WEB_CONFIG_TOML: &str = include_str!("web-config.toml");

/// Engine executable name shipped next to the application.
const ENGINE_EXE_NAME: &str = "rodent";

/// Pure: the engine command pointing at the `rodent` executable in the same
/// directory as `exe_path` (the platform separator comes from `Path::join`).
/// Falls back to the bare name when the path has no usable parent directory.
fn default_engine_command_from_exe(exe_path: &Path) -> String {
    match exe_path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        Some(directory) => directory
            .join(ENGINE_EXE_NAME)
            .to_string_lossy()
            .into_owned(),
        None => ENGINE_EXE_NAME.to_owned(),
    }
}

/// The default engine command for this process: `rodent` next to the running
/// executable, or the bare name resolved via `PATH` if the executable path
/// cannot be determined.
fn default_engine_command() -> String {
    env::current_exe()
        .ok()
        .map(|exe| default_engine_command_from_exe(&exe))
        .unwrap_or_else(|| ENGINE_EXE_NAME.to_owned())
}

/// Pure: the default Polyglot book path beside `exe_path`.
fn default_openings_book_path_from_exe(exe_path: &Path) -> PathBuf {
    exe_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join(POLYGLOT_BOOK_FILE)
}

/// Default Polyglot book path for this process. `current_exe` supplies an
/// absolute executable path; current-directory fallback is used only if the
/// operating system cannot report it.
fn default_openings_book_path() -> PathBuf {
    env::current_exe()
        .ok()
        .map(|exe| default_openings_book_path_from_exe(&exe))
        .or_else(|| {
            env::current_dir()
                .ok()
                .map(|directory| directory.join(POLYGLOT_BOOK_FILE))
        })
        .unwrap_or_else(|| PathBuf::from(std::path::MAIN_SEPARATOR.to_string()).join(POLYGLOT_BOOK_FILE))
}

/// Resolve a configured path against the directory from which GuzGan was
/// launched, keeping absolute paths unchanged.
pub(crate) fn resolve_launch_relative_path(path: &Path, launch_dir: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        launch_dir.join(path)
    }
}

/// Pure: escape a value for a TOML basic (double-quoted) string.
fn escape_toml_basic_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// Pure: the documented default config file with `engine_command` filled in.
/// The comments are part of the file: they document every option for the
/// user, which is the only documentation surface the UI offers (engine
/// options are not editable from the UI by design).
fn default_config_toml(engine_command: &str) -> String {
    let engine_command = escape_toml_basic_string(engine_command);
    let openings_book_path =
        escape_toml_basic_string(&default_openings_book_path().to_string_lossy());
    format!(
        r#"# GuzGan configuration
engine_command = "{engine_command}"   # absolute/launch-relative engine path or name found on PATH
player_name = "Player"         # used in PGN headers
sound = true                   # play a wooden click when the engine moves
chess960 = true                # show the Chess960 new-game toolbar option
adaptive_engine_time_cap = true # cap engine move time according to the game clock
openings_book_enabled = false  # use the optional Polyglot opening book for engine moves
openings_book_path = "{openings_book_path}" # rodent.bin beside the GuzGan executable

# Engine parameters sent once after the UCI handshake at startup (NOT editable from the UI)
[[engine_option]]
name = "Hash"
value = "64"

[[engine_option]]
name = "Threads"
value = "1"

[[engine_option]]
name = "Ponder"
value = "true"
"#
    )
}

/// One `[[engine_option]]` entry: a `setoption name <name> value <value>`
/// command applied to the engine once after the UCI handshake at startup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineOption {
    /// UCI option name, e.g. `"Hash"`; must be non-empty for the resulting
    /// `setoption` command to be well-formed.
    pub name: String,
    /// Value for the option, e.g. `"256"`. Deliberately kept a string: the
    /// meaning of values is engine-specific, so no type or range is assumed.
    /// Empty values are allowed (some string options legitimately accept
    /// them), which is why only the name is validated.
    pub value: String,
}

/// Parsed contents of `config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// Engine executable: an absolute path, a path relative to GuzGan's
    /// launch directory, or a bare name checked there before `$PATH`.
    /// Required; an empty command could never spawn an engine, so
    /// validation rejects it at the load boundary.
    pub engine_command: String,
    /// Player display name used in PGN headers. Optional; defaults to
    /// `"Player"`.
    #[serde(default = "default_player_name")]
    pub player_name: String,
    /// Whether the wooden click plays when the engine moves. Optional;
    /// defaults to enabled so older configs get sound automatically.
    #[serde(default = "default_sound_enabled")]
    pub sound: bool,
    /// Whether the Chess960 new-game toolbar option is available. Optional;
    /// defaults to enabled so older configs retain access to Chess960.
    #[serde(default = "default_chess960_enabled")]
    pub chess960: bool,
    /// Whether engine searches use an adaptive time cap. Optional; defaults
    /// to enabled so older configs get the cap automatically.
    #[serde(default = "default_adaptive_engine_time_cap_enabled")]
    pub adaptive_engine_time_cap: bool,
    /// Whether engine-side opening moves may be selected from a Polyglot
    /// book. Optional; defaults to disabled.
    #[serde(default)]
    pub openings_book_enabled: bool,
    /// Polyglot `.bin` book path. Optional; defaults to `rodent.bin` beside the
    /// running executable. Config loading does not require the file to exist.
    #[cfg_attr(
        not(target_arch = "wasm32"),
        serde(default = "default_openings_book_path")
    )]
    #[cfg_attr(
        target_arch = "wasm32",
        serde(default = "default_web_openings_book_path")
    )]
    pub openings_book_path: PathBuf,
    /// `[[engine_option]]` entries applied via `setoption` once during
    /// engine initialization, before its initial readiness barrier.
    /// Optional; defaults to empty. The TOML key is singular
    /// `engine_option`, hence the rename.
    #[serde(rename = "engine_option", default)]
    pub engine_options: Vec<EngineOption>,
    /// Optional saved window geometry. Older configs omit this section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowState>,
}

/// Last known logical scale and outer-window top-left position.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    /// Scale multiplier supported by the responsive layout.
    pub scale: f32,
    /// Outer-window position in logical points; negative coordinates support
    /// displays arranged to the left of or above the primary display.
    pub outer_position: [i32; 2],
}

/// Serde default for the optional `player_name` field.
fn default_player_name() -> String {
    "Player".to_owned()
}

/// Serde default for the optional `sound` field.
fn default_sound_enabled() -> bool {
    true
}

/// Serde default for the optional `chess960` field.
fn default_chess960_enabled() -> bool {
    true
}

/// Serde default for the optional adaptive engine time cap field.
fn default_adaptive_engine_time_cap_enabled() -> bool {
    true
}

/// The web config intentionally has no GuzGan Polyglot path.
#[cfg(target_arch = "wasm32")]
fn default_web_openings_book_path() -> PathBuf {
    PathBuf::new()
}

/// Everything that can go wrong while resolving paths, reading, parsing, or
/// validating the configuration. Hand-rolled (no thiserror) to keep the
/// dependency tree minimal; messages are human-readable because they end up
/// in the startup error UI.
#[derive(Debug)]
pub enum ConfigError {
    /// Reading or writing the config file failed (missing file, permissions).
    Io(io::Error),
    /// The file is not valid TOML or does not match the expected schema; the
    /// string carries the parser's message, including line/column details.
    Parse(String),
    /// The file parsed, but a value failed semantic validation (e.g. an
    /// empty `engine_command`).
    Invalid(String),
    /// Neither `$XDG_CONFIG_HOME` nor `$HOME` is set, so no config directory
    /// can be resolved at all.
    MissingHomeDir,
    /// `%LOCALAPPDATA%` is not set, so no Windows data directory can be
    /// resolved.
    MissingLocalAppData,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "could not read or write the config file: {error}"),
            Self::Parse(message) => write!(f, "invalid config file: {message}"),
            Self::Invalid(message) => write!(f, "invalid configuration: {message}"),
            Self::MissingHomeDir => write!(
                f,
                "cannot determine the config directory: \
                 neither $XDG_CONFIG_HOME nor $HOME is set"
            ),
            Self::MissingLocalAppData => write!(
                f,
                "cannot determine the GuzGan data directory: \
                 %LOCALAPPDATA% is not set"
            ),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for ConfigError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl Config {
    /// Semantic validation run at the load boundary. Structural problems are
    /// already rejected by the parser; this catches values that would only
    /// break later — an empty `engine_command` could never spawn a process,
    /// an empty option name could never form a `setoption` line. Returns a
    /// descriptive error instead of panicking.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.engine_command.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "engine_command must not be empty — set it to the path or name of a \
                 UCI engine executable"
                    .to_owned(),
            ));
        }
        if self.openings_book_path.as_os_str().is_empty()
            && (cfg!(not(target_arch = "wasm32")) || self.openings_book_enabled)
        {
            return Err(ConfigError::Invalid(
                "openings_book_path must not be empty".to_owned(),
            ));
        }
        for option in &self.engine_options {
            if option.name.trim().is_empty() {
                return Err(ConfigError::Invalid(format!(
                    "engine_option with value {value:?} has an empty name; a \
                     setoption command needs a non-empty option name",
                    value = option.value
                )));
            }
        }
        if let Some(window) = self.window {
            if !window.scale.is_finite()
                || !(MIN_WINDOW_SCALE..=MAX_WINDOW_SCALE).contains(&window.scale)
            {
                return Err(ConfigError::Invalid(format!(
                    "window.scale must be finite and between {MIN_WINDOW_SCALE} and \
                     {MAX_WINDOW_SCALE}"
                )));
            }
            if window
                .outer_position
                .iter()
                .any(|coordinate| coordinate.unsigned_abs() > MAX_WINDOW_POSITION as u32)
            {
                return Err(ConfigError::Invalid(format!(
                    "window.outer_position coordinates must be between -{MAX_WINDOW_POSITION} \
                     and {MAX_WINDOW_POSITION}"
                )));
            }
        }
        Ok(())
    }
}

/// The in-memory default: exactly what parsing the generated default file for
/// `engine_command` yields. A unit test keeps the two in sync.
pub fn default_config() -> Config {
    default_config_with_engine_command(&default_engine_command())
}

/// Pure shape of the default config for a given engine command.
fn default_config_with_engine_command(engine_command: &str) -> Config {
    Config {
        engine_command: engine_command.to_owned(),
        player_name: default_player_name(),
        sound: default_sound_enabled(),
        chess960: default_chess960_enabled(),
        adaptive_engine_time_cap: default_adaptive_engine_time_cap_enabled(),
        openings_book_enabled: false,
        openings_book_path: default_openings_book_path(),
        engine_options: vec![
            EngineOption {
                name: "Hash".to_owned(),
                value: "64".to_owned(),
            },
            EngineOption {
                name: "Threads".to_owned(),
                value: "1".to_owned(),
            },
            EngineOption {
                name: "Ponder".to_owned(),
                value: "true".to_owned(),
            },
        ],
        window: None,
    }
}

/// Pure: parse config text and validate it. No file I/O, so tests feed
/// strings directly. Bad TOML or a missing required field becomes `Parse`;
/// content that parses but makes no sense becomes `Invalid`.
pub fn parse_config(text: &str) -> Result<Config, ConfigError> {
    let config: Config =
        toml::from_str(text).map_err(|error| ConfigError::Parse(error.to_string()))?;
    config.validate()?;
    Ok(config)
}

/// Parse the browser's immutable compile-time configuration.
///
/// This path deliberately avoids all native config and data path resolution
/// and performs no filesystem access.
#[cfg(target_arch = "wasm32")]
pub fn load_web_config() -> Result<Config, ConfigError> {
    parse_config(WEB_CONFIG_TOML)
}

/// Where GuzGan keeps its configuration: `%LOCALAPPDATA%\\GuzGan` on
/// Windows; elsewhere, the XDG config base plus the `guzgan` subdirectory.
#[cfg(windows)]
pub fn config_dir() -> Result<PathBuf, ConfigError> {
    windows_data_dir()
}

/// Where GuzGan keeps its configuration, per the XDG base-directory
/// spec — `$XDG_CONFIG_HOME` when set to a non-empty value, otherwise
/// `$HOME/.config` — plus the `guzgan` subdirectory.
#[cfg(not(windows))]
pub fn config_dir() -> Result<PathBuf, ConfigError> {
    resolve_xdg_base()
        .map(|base| base.join(APP_DIR))
        .ok_or(ConfigError::MissingHomeDir)
}

/// Where GuzGan keeps mutable, regenerated data (PGN games and the category
/// rating file): `%LOCALAPPDATA%\\GuzGan` on Windows; elsewhere, the XDG cache base
/// plus the `guzgan` subdirectory.
#[cfg(windows)]
pub fn cache_dir() -> Result<PathBuf, ConfigError> {
    windows_data_dir()
}

/// Where GuzGan keeps mutable, regenerated data (PGN games and the
/// category-rating file), per the XDG base-directory spec:
/// `$XDG_CACHE_HOME` when set to a non-empty value, otherwise
/// `$HOME/.cache` — plus the `guzgan` subdirectory.
#[cfg(not(windows))]
pub fn cache_dir() -> Result<PathBuf, ConfigError> {
    resolve_xdg_cache_base()
        .map(|base| base.join(APP_DIR))
        .ok_or(ConfigError::MissingHomeDir)
}

/// Pure helper: the XDG cache root according to the environment.
#[cfg(not(windows))]
fn resolve_xdg_cache_base() -> Option<PathBuf> {
    if let Some(xdg) = non_empty_var("XDG_CACHE_HOME") {
        return Some(PathBuf::from(xdg));
    }
    non_empty_var("HOME").map(|home| PathBuf::from(home).join(".cache"))
}

/// Full path of the untouched legacy rating backup: `cache_dir()/rating.json`.
///
/// Runtime rating persistence uses [`category_rating_file`] instead.
pub fn rating_file() -> Result<PathBuf, ConfigError> {
    Ok(cache_dir()?.join(LEGACY_RATING_FILE))
}

/// Full path of the independent four-category state file. The legacy
/// `rating.json` is intentionally neither read nor modified.
pub fn category_rating_file() -> Result<PathBuf, ConfigError> {
    Ok(cache_dir()?.join(CATEGORY_RATING_FILE))
}

/// Pure: expand a leading `~` (bare) or `~/` prefix to `home`. `~user`
/// forms stay verbatim (documented behavior), as does everything else —
/// no other shell-like expansion happens.
fn expand_tilde_with(home: Option<&str>, path: &str) -> String {
    if path == "~" {
        return home.unwrap_or("~").to_owned();
    }
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = home
    {
        return format!("{home}/{rest}");
    }
    path.to_owned()
}

/// [`expand_tilde_with`] reading `$HOME`. The engine boundary applies
/// this — spawn command tokens and `setoption` values — because the
/// kernel never expands `~` and hand-edited config files naturally
/// contain home-relative paths.
pub fn expand_tilde(path: &str) -> String {
    expand_tilde_with(std::env::var("HOME").ok().as_deref(), path)
}

/// Pure helper: the XDG config root according to the environment.
#[cfg(not(windows))]
fn resolve_xdg_base() -> Option<PathBuf> {
    if let Some(xdg) = non_empty_var("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(xdg));
    }
    non_empty_var("HOME").map(|home| PathBuf::from(home).join(".config"))
}

/// Resolve the one Windows directory shared by config and mutable data. An
/// empty value is treated as missing, and non-UTF-8 paths remain supported.
#[cfg(windows)]
fn windows_data_dir() -> Result<PathBuf, ConfigError> {
    non_empty_var("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|base| base.join(WINDOWS_APP_DIR))
        .ok_or(ConfigError::MissingLocalAppData)
}

/// Env read that treats an empty value as unset and never fails on non-UTF-8
/// values (`var_os`, not `var`).
fn non_empty_var(key: &str) -> Option<OsString> {
    env::var_os(key).filter(|value| !value.is_empty())
}

/// Where each finished game is auto-saved as PGN: `cache_dir()/games`
/// (regenerated data lives under the platform's mutable-data root).
/// Pure path computation; the PGN writer creates the directory on first save.
pub fn games_dir() -> Result<PathBuf, ConfigError> {
    Ok(cache_dir()?.join(GAMES_DIR))
}

/// Full path of the config file: `config_dir()/config.toml`.
pub fn config_path() -> Result<PathBuf, ConfigError> {
    Ok(config_dir()?.join(CONFIG_FILE))
}

/// Read and parse the config file at `path`. The path is injected so tests
/// can point at a temp directory instead of the real config dir. A missing
/// or unreadable file yields an `Io` error, which the caller may want to
/// distinguish from invalid content (see [`load_or_create_config`]).
pub fn load_config(path: &Path) -> Result<Config, ConfigError> {
    let text = fs::read_to_string(path)?;
    parse_config(&text)
}

/// Persist only the saved window geometry, editing the existing TOML document
/// so user settings, comments, and formatting outside those values survive.
pub fn save_window_state(path: &Path, state: WindowState) -> Result<(), ConfigError> {
    let text = fs::read_to_string(path)?;
    let mut document = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| ConfigError::Parse(error.to_string()))?;

    let window = document
        .as_table_mut()
        .entry("window")
        .or_insert(toml_edit::table());
    let Some(window) = window.as_table_mut() else {
        return Err(ConfigError::Invalid(
            "window must be a TOML table to save window state".to_owned(),
        ));
    };

    window["scale"] = toml_edit::value(f64::from(state.scale));
    let mut position = toml_edit::Array::new();
    position.push(i64::from(state.outer_position[0]));
    position.push(i64::from(state.outer_position[1]));
    window["outer_position"] = toml_edit::value(position);

    fs::write(path, document.to_string())?;
    Ok(())
}

/// Write the documented default config to `path`, creating parent
/// directories as needed (first-run behavior). Idempotent-safe: an existing
/// file is left untouched, so a user's edited configuration is never
/// clobbered by a re-run.
pub fn create_default_config(path: &Path) -> Result<(), ConfigError> {
    if path.is_file() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, default_config_toml(&default_engine_command()))?;
    Ok(())
}

/// Startup entry point for the boot sequence: load the config at `path`, or
/// — on the very first run — write the documented default file and load
/// that. An existing but invalid file stays an error (surfaced in the GUI)
/// rather than being silently replaced with defaults.
pub fn load_or_create_config(path: &Path) -> Result<Config, ConfigError> {
    if !path.is_file() {
        create_default_config(path)?;
    }
    load_config(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    // ---- pure parsing / validation (no I/O) ----

    #[test]
    fn parse_config_reads_the_default_file_shape() {
        // Arrange – the generated default content, comments included.
        let text = default_config_toml("stockfish");
        // Act
        let config = parse_config(&text).expect("default must parse");
        assert!(text.contains("openings_book_enabled = false"));
        assert!(text.contains("openings_book_path = "));
        // Assert
        assert_eq!(config, default_config_with_engine_command("stockfish"));
        assert_eq!(config.engine_command, "stockfish");
        assert_eq!(config.player_name, "Player");
        assert_eq!(
            config.engine_options,
            vec![
                EngineOption {
                    name: "Hash".to_owned(),
                    value: "64".to_owned()
                },
                EngineOption {
                    name: "Threads".to_owned(),
                    value: "1".to_owned()
                },
                EngineOption {
                    name: "Ponder".to_owned(),
                    value: "true".to_owned()
                },
            ]
        );
        assert!(
            !text.contains("Personality"),
            "the default config must not ship engine-specific options"
        );
    }

    #[test]
    fn embedded_web_config_selects_rodent_dynamic_and_disables_polyglot() {
        let config = parse_config(WEB_CONFIG_TOML).expect("embedded web config parses");

        assert_eq!(config.engine_command, "rodent");
        assert!(!config.openings_book_enabled);
        assert!(WEB_CONFIG_TOML.contains("openings_book_enabled = false"));
        assert!(
            !WEB_CONFIG_TOML.contains("openings_book_path"),
            "the web input must not name an app-side Polyglot file"
        );
        assert_eq!(
            config
                .engine_options
                .iter()
                .find(|option| option.name == "Personality")
                .map(|option| option.value.as_str()),
            Some("Dynamic")
        );
        assert_eq!(
            config
                .engine_options
                .iter()
                .find(|option| option.name == "Ponder")
                .map(|option| option.value.as_str()),
            Some("false")
        );
        assert!(config.sound);
        assert!(config.chess960);
        assert!(config.adaptive_engine_time_cap);
        assert_eq!(config.player_name, "Player");
        assert!(
            !["/home/", "/Users/", "C:\\", "~/.", "/private/"]
                .iter()
                .any(|private_path| WEB_CONFIG_TOML.contains(private_path)),
            "the web input must not embed machine-specific paths"
        );
        #[cfg(target_arch = "wasm32")]
        assert!(config.openings_book_path.as_os_str().is_empty());
    }

    #[cfg(target_arch = "wasm32")]
    #[test]
    fn web_loader_returns_the_embedded_config_without_native_book_paths() {
        let config = load_web_config().expect("compile-time web config loads");

        assert_eq!(config.engine_command, "rodent");
        assert!(!config.openings_book_enabled);
        assert!(config.openings_book_path.as_os_str().is_empty());
        assert!(config
            .engine_options
            .iter()
            .any(|option| option.name == "Personality" && option.value == "Dynamic"));
        assert!(config
            .engine_options
            .iter()
            .any(|option| option.name == "Ponder" && option.value == "false"));
    }

    #[test]
    fn native_default_config_keeps_its_polyglot_path_and_ponder_behavior() {
        let config = default_config();
        let executable = env::current_exe().expect("test executable path is available");
        let expected_book = default_openings_book_path_from_exe(&executable);

        assert_eq!(config.openings_book_path, expected_book);
        assert!(!config.openings_book_enabled);
        assert_eq!(
            config
                .engine_options
                .iter()
                .find(|option| option.name == "Ponder")
                .map(|option| option.value.as_str()),
            Some("true")
        );
    }

    #[test]
    fn parse_config_rejects_a_missing_engine_command() {
        // Arrange – valid TOML, but the required field is absent.
        let text = "player_name = \"Ana\"\n";
        // Act
        let error = parse_config(text).unwrap_err();
        // Assert – surfaced as a parse error that names the missing field.
        assert!(matches!(error, ConfigError::Parse(_)));
        assert!(error.to_string().contains("engine_command"));
    }

    #[test]
    fn parse_config_rejects_an_empty_engine_command() {
        // Arrange – parses fine as TOML; fails semantic validation.
        let text = "engine_command = \"\"\n";
        // Act
        let error = parse_config(text).unwrap_err();
        // Assert
        assert!(matches!(error, ConfigError::Invalid(_)));
        assert!(error.to_string().contains("engine_command"));
    }

    #[test]
    fn parse_config_rejects_a_whitespace_only_engine_command() {
        // Arrange – only spaces: still empty for validation purposes.
        let text = "engine_command = \"   \"\n";
        // Act + Assert
        assert!(matches!(parse_config(text), Err(ConfigError::Invalid(_))));
    }

    #[test]
    fn missing_player_name_defaults_to_player() {
        // Arrange
        let text = "engine_command = \"stockfish\"\n";
        // Act
        let config = parse_config(text).expect("player_name is optional");
        // Assert
        assert_eq!(config.player_name, "Player");
    }

    #[test]
    fn missing_sound_option_defaults_to_enabled() {
        let config = parse_config("engine_command = \"stockfish\"\n")
            .expect("older configs without sound remain valid");

        assert!(config.sound);
    }

    #[test]
    fn missing_chess960_option_defaults_to_enabled() {
        let config = parse_config("engine_command = \"stockfish\"\n")
            .expect("older configs without chess960 remain valid");

        assert!(config.chess960);
    }

    #[test]
    fn missing_adaptive_engine_time_cap_option_defaults_to_enabled() {
        let config = parse_config("engine_command = \"stockfish\"\n")
            .expect("older configs without adaptive_engine_time_cap remain valid");

        assert!(config.adaptive_engine_time_cap);
        assert!(
            !config.openings_book_enabled,
            "older configs keep the opt-in book disabled"
        );
        assert_eq!(config.openings_book_path, default_openings_book_path());
    }

    #[test]
    fn openings_book_settings_accept_an_explicit_toml_override() {
        let config = parse_config(
            "engine_command = \"stockfish\"\n\
             openings_book_enabled = true\n\
             openings_book_path = \"/books/training.bin\"\n",
        )
        .expect("configured Polyglot book settings parse");

        assert!(config.openings_book_enabled);
        assert_eq!(
            config.openings_book_path,
            PathBuf::from("/books/training.bin")
        );
    }

    #[test]
    fn openings_book_settings_reject_invalid_values_without_checking_file() {
        let invalid_path_type = parse_config(
            "engine_command = \"stockfish\"\nopenings_book_path = true\n",
        )
        .unwrap_err();
        assert!(matches!(invalid_path_type, ConfigError::Parse(_)));

        let empty_path =
            parse_config("engine_command = \"stockfish\"\nopenings_book_path = \"\"\n")
                .unwrap_err();
        assert!(matches!(empty_path, ConfigError::Invalid(_)));

        // A non-existent but non-empty path remains valid; book availability
        // is handled by book loading, not config parsing.
        let unavailable = parse_config(
            "engine_command = \"stockfish\"\n\
             openings_book_path = \"/no/such/book.bin\"\n",
        )
        .expect("book-file availability is not a config-load requirement");
        assert_eq!(
            unavailable.openings_book_path,
            PathBuf::from("/no/such/book.bin")
        );
    }

    #[test]
    fn adaptive_engine_time_cap_option_accepts_explicit_false() {
        let config = parse_config(
            "engine_command = \"stockfish\"\nadaptive_engine_time_cap = false\n",
        )
        .expect("explicit adaptive engine time cap setting parses");

        assert!(!config.adaptive_engine_time_cap);
    }

    #[test]
    fn chess960_option_accepts_explicit_false() {
        let config = parse_config("engine_command = \"stockfish\"\nchess960 = false\n")
            .expect("explicit chess960 setting parses");

        assert!(!config.chess960);
    }

    #[test]
    fn default_config_documents_and_enables_chess960() {
        let text = default_config_toml("stockfish");

        assert!(text.contains("chess960 = true"));
        let config = parse_config(&text).expect("default template parses");
        assert!(config.chess960);
        assert!(default_config_with_engine_command("stockfish").chess960);
    }

    #[test]
    fn default_config_documents_and_enables_adaptive_engine_time_cap() {
        let text = default_config_toml("stockfish");

        assert!(text.contains("adaptive_engine_time_cap = true"));
        let config = parse_config(&text).expect("default template parses");
        assert!(config.adaptive_engine_time_cap);
        assert!(default_config_with_engine_command("stockfish").adaptive_engine_time_cap);
    }

    #[test]
    fn sound_option_accepts_explicit_false() {
        let config = parse_config("engine_command = \"stockfish\"\nsound = false\n")
            .expect("explicit sound setting parses");

        assert!(!config.sound);
    }

    #[test]
    fn default_config_documents_the_sound_option() {
        let text = default_config_toml("stockfish");

        assert!(text.contains("sound = true"));
        let config = parse_config(&text).expect("default template parses");
        assert!(config.sound);
    }

    #[test]
    fn missing_engine_option_list_defaults_to_empty() {
        // Arrange
        let text = "engine_command = \"stockfish\"\nplayer_name = \"Ana\"\n";
        // Act
        let config = parse_config(text).expect("engine_option is optional");
        // Assert
        assert!(config.engine_options.is_empty());
    }

    #[test]
    fn missing_window_state_defaults_to_none() {
        let config = parse_config("engine_command = \"stockfish\"\n")
            .expect("older config without a window table remains valid");

        assert_eq!(config.window, None);
    }

    #[test]
    fn window_state_accepts_scale_and_negative_outer_position() {
        let text = concat!(
            "engine_command = \"stockfish\"\n",
            "\n[window]\n",
            "scale = 1.25\n",
            "outer_position = [-1920, 80]\n",
        );

        let config = parse_config(text).expect("valid saved window state parses");

        assert_eq!(
            config.window,
            Some(WindowState {
                scale: 1.25,
                outer_position: [-1920, 80],
            })
        );
    }

    #[test]
    fn window_state_rejects_non_finite_or_out_of_range_values() {
        for (scale, position, reason) in [
            ("nan", "[0, 0]", "non-finite scale"),
            ("inf", "[0, 0]", "infinite scale"),
            ("0.49", "[0, 0]", "scale below supported range"),
            ("1.51", "[0, 0]", "scale above supported range"),
            ("1.0", "[1000001, 0]", "unsafe outer position"),
            ("1.0", "[-2147483648, 0]", "minimum integer outer position"),
        ] {
            let text = format!(
                "engine_command = \"stockfish\"\n\n[window]\nscale = {scale}\n\
                 outer_position = {position}\n"
            );
            let error = parse_config(&text).unwrap_err();

            assert!(
                matches!(error, ConfigError::Invalid(_)),
                "{reason} should fail semantic validation: {error}"
            );
        }
    }

    #[test]
    fn window_state_round_trips_through_toml() {
        let mut config = default_config();
        config.window = Some(WindowState {
            scale: 0.75,
            outer_position: [-640, 120],
        });

        let text = toml::to_string(&config).expect("config serializes");
        let reparsed = parse_config(&text).expect("serialized config parses");

        assert!(text.contains("[window]"));
        assert_eq!(reparsed, config);
    }

    #[test]
    fn parse_config_rejects_an_engine_option_with_an_empty_name() {
        // Arrange – the option list parses, but one name is empty.
        let text = "engine_command = \"stockfish\"\n\n[[engine_option]]\nname = \"\"\nvalue = \"7\"\n";
        // Act
        let error = parse_config(text).unwrap_err();
        // Assert
        assert!(matches!(error, ConfigError::Invalid(_)));
        assert!(error.to_string().contains("engine_option"));
    }

    #[test]
    fn engine_options_round_trip_through_toml() {
        // Arrange – arbitrary options, not just the defaults.
        let config = Config {
            engine_command: "myengine".to_owned(),
            player_name: "Ana".to_owned(),
            sound: false,
            chess960: true,
            adaptive_engine_time_cap: false,
            openings_book_enabled: true,
            openings_book_path: PathBuf::from("/books/custom.bin"),
            engine_options: vec![
                EngineOption {
                    name: "Hash".to_owned(),
                    value: "128".to_owned(),
                },
                EngineOption {
                    name: "OwnBook".to_owned(),
                    value: "false".to_owned(),
                },
                EngineOption {
                    name: "UCI_Chess960".to_owned(),
                    value: "true".to_owned(),
                },
            ],
            window: None,
        };
        // Act – serialize with the serde derives, then parse back.
        let text = toml::to_string(&config).expect("config serializes");
        let reparsed = parse_config(&text).expect("serialized config parses");
        // Assert – the [[engine_option]] rename is symmetric and lossless.
        assert!(text.contains("[[engine_option]]"));
        assert_eq!(reparsed, config);
    }

    // ---- file I/O (paths injected; unique temp dirs, cleaned up on drop) ----

    /// Unique temp directory per test, removed on drop even when an
    /// assertion panics — tests stay independent and leave nothing behind.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let pid = std::process::id();
            let path = env::temp_dir().join(format!("guzgan-config-{tag}-{pid}"));
            // Create eagerly: tests seed files straight into the directory.
            fs::create_dir_all(&path).expect("unique test directory is created");
            Self(path)
        }

        /// Path of the config file inside this test directory.
        fn config_file(&self) -> PathBuf {
            self.0.join("config.toml")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn create_default_config_writes_the_documented_content() {
        // Arrange
        let dir = TempDir::new("create-default");
        let path = dir.config_file();
        // Act
        create_default_config(&path).expect("default config is written");
        // Assert – byte-for-byte the generated default, comments included,
        // with the engine command pointing next to the running executable.
        let written = fs::read_to_string(&path).expect("file exists");
        assert_eq!(written, default_config_toml(&default_engine_command()));
    }

    #[test]
    fn default_engine_command_is_the_sibling_rodent_executable() {
        // Arrange – an absolute executable path in an arbitrary directory.
        let exe = Path::new("/opt/guzgan/guzgan");

        // Act
        let command = default_engine_command_from_exe(exe);

        // Assert – same directory, platform separator from `Path::join`.
        assert_eq!(
            command,
            Path::new("/opt/guzgan").join(ENGINE_EXE_NAME).to_string_lossy()
        );
        let expected_suffix = format!("{sep}{ENGINE_EXE_NAME}", sep = std::path::MAIN_SEPARATOR);
        assert!(command.ends_with(&expected_suffix), "{command}");
    }

    #[test]
    fn default_engine_command_without_a_directory_falls_back_to_the_name() {
        assert_eq!(
            default_engine_command_from_exe(Path::new("guzgan")),
            ENGINE_EXE_NAME
        );
    }

    #[test]
    fn default_openings_book_path_is_absolute_beside_the_executable() {
        let exe = env::current_exe().expect("test executable path is available");
        assert!(exe.is_absolute(), "{exe:?}");

        let book_path = default_openings_book_path_from_exe(&exe);

        assert!(book_path.is_absolute(), "{book_path:?}");
        assert_eq!(book_path.parent(), exe.parent());
        assert_eq!(
            book_path.file_name().and_then(|name| name.to_str()),
            Some("rodent.bin")
        );
        assert_eq!(
            book_path,
            exe.parent().expect("executable parent").join("rodent.bin")
        );
    }

    #[test]
    fn configured_relative_paths_resolve_from_launch_directory() {
        let launch_dir = env::temp_dir().join("guzgan-launch");
        let relative = Path::new("books/openings.bin");
        let absolute = launch_dir.join("books").join("openings.bin");

        assert_eq!(
            resolve_launch_relative_path(relative, &launch_dir),
            launch_dir.join(relative)
        );
        assert_eq!(
            resolve_launch_relative_path(&absolute, &launch_dir),
            absolute
        );
    }

    #[test]
    fn generated_default_escapes_paths_for_toml() {
        // Arrange – Windows-style separators and a quote must stay literal
        // after TOML parsing.
        let command = r"C:\Games\GuzGan\rodent";
        let quoted = "C:\\Games\\\"quoted\"\\rodent";

        // Act + Assert
        let config = parse_config(&default_config_toml(command)).expect("escaped path parses");
        assert_eq!(config.engine_command, command);
        let config =
            parse_config(&default_config_toml(quoted)).expect("escaped quote parses");
        assert_eq!(config.engine_command, quoted);
        assert_eq!(escape_toml_basic_string("a\nb\tc"), "a\\nb\\tc");
    }

    #[test]
    fn first_run_config_uses_the_executable_relative_engine_command() {
        // Arrange
        let dir = TempDir::new("first-run-engine-path");
        let path = dir.config_file();

        // Act
        let config = load_or_create_config(&path).expect("first run bootstraps");

        // Assert
        assert_eq!(config.engine_command, default_engine_command());
        assert_eq!(config, default_config());
        let sibling = std::env::current_exe()
            .ok()
            .map(|exe| default_engine_command_from_exe(&exe))
            .unwrap_or_else(|| ENGINE_EXE_NAME.to_owned());
        assert_eq!(config.engine_command, sibling);
    }

    #[test]
    fn create_default_config_never_clobbers_an_existing_file() {
        // Arrange – a user-edited config already sits at the path.
        let dir = TempDir::new("no-clobber");
        let path = dir.config_file();
        fs::write(&path, "engine_command = \"myengine\"\n").expect("seed file");
        // Act
        create_default_config(&path).expect("existing file is left alone");
        // Assert – the user's configuration is intact.
        let content = fs::read_to_string(&path).expect("file exists");
        assert_eq!(content, "engine_command = \"myengine\"\n");
    }

    #[test]
    fn load_config_parses_a_written_file() {
        // Arrange
        let dir = TempDir::new("load");
        let path = dir.config_file();
        fs::write(&path, default_config_toml("stockfish")).expect("seed file");
        // Act
        let config = load_config(&path).expect("valid file loads");
        // Assert
        assert_eq!(config, default_config_with_engine_command("stockfish"));
    }

    #[test]
    fn save_window_state_preserves_existing_config_and_comments() {
        let dir = TempDir::new("save-window-existing");
        let path = dir.config_file();
        let original = concat!(
            "# Keep this header comment.\n",
            "engine_command = \"my-engine\" # Keep the engine command.\n",
            "player_name = \"Ana\"\n",
            "unrelated = \"untouched\" # Keep unrelated settings.\n",
            "\n[[engine_option]]\n",
            "name = \"Hash\"\n",
            "value = \"512\"\n",
            "\n# Keep this window comment.\n",
            "[window]\n",
            "scale = 0.75\n",
            "outer_position = [-100, 25]\n",
            "custom = \"keep me\"\n",
        );
        fs::write(&path, original).expect("seed existing config");

        save_window_state(
            &path,
            WindowState {
                scale: 1.25,
                outer_position: [80, -40],
            },
        )
        .expect("window state is saved");

        let saved = fs::read_to_string(&path).expect("read saved config");
        assert!(saved.contains("# Keep this header comment."));
        assert!(saved.contains("# Keep the engine command."));
        assert!(saved.contains("# Keep unrelated settings."));
        assert!(saved.contains("# Keep this window comment."));
        assert!(saved.contains("engine_command = \"my-engine\""));
        assert!(saved.contains("unrelated = \"untouched\""));
        assert!(saved.contains("custom = \"keep me\""));
        let config = parse_config(&saved).expect("saved config remains valid");
        assert_eq!(config.engine_options[0].value, "512");
        assert_eq!(
            config.window,
            Some(WindowState {
                scale: 1.25,
                outer_position: [80, -40],
            })
        );
    }

    #[test]
    fn save_window_state_creates_a_missing_window_section() {
        let dir = TempDir::new("save-window-new");
        let path = dir.config_file();
        fs::write(&path, default_config_toml("stockfish")).expect("seed default config");

        save_window_state(
            &path,
            WindowState {
                scale: 0.9,
                outer_position: [640, 120],
            },
        )
        .expect("window section is added");

        let config = load_config(&path).expect("updated config remains valid");
        assert_eq!(config.engine_command, "stockfish");
        assert_eq!(
            config.engine_options,
            default_config_with_engine_command("stockfish").engine_options
        );
        assert_eq!(
            config.window,
            Some(WindowState {
                scale: 0.9,
                outer_position: [640, 120],
            })
        );
    }

    #[test]
    fn save_window_state_reports_write_errors() {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new("save-window-write-error");
        let path = dir.config_file();
        fs::write(&path, default_config_toml("stockfish")).expect("seed config");
        let mut permissions = fs::metadata(&path)
            .expect("config metadata")
            .permissions();
        #[cfg(unix)]
        permissions.set_mode(0o400);
        #[cfg(not(unix))]
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).expect("make config read-only");

        let result = save_window_state(
            &path,
            WindowState {
                scale: 1.0,
                outer_position: [0, 0],
            },
        );

        let mut permissions = fs::metadata(&path)
            .expect("config metadata after failed save")
            .permissions();
        #[cfg(unix)]
        permissions.set_mode(0o600);
        #[cfg(not(unix))]
        {
            // On Windows this clears the read-only attribute for temp cleanup;
            // Unix restores explicit permission bits above.
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
        }
        fs::set_permissions(&path, permissions).expect("restore config permissions");
        assert!(matches!(result, Err(ConfigError::Io(_))));
    }

    #[test]
    fn load_or_create_config_bootstraps_on_first_run() {
        // Arrange – the path does not exist yet.
        let dir = TempDir::new("bootstrap");
        let path = dir.config_file();
        assert!(!path.is_file());
        // Act – first run: the default file is created and returned…
        let first = load_or_create_config(&path).expect("first run bootstraps");
        // Assert
        assert_eq!(first, default_config());
        assert!(path.is_file());
        // …and a second run loads that same file from disk.
        let second = load_or_create_config(&path).expect("second run loads");
        assert_eq!(second, first);
    }

    #[test]
    fn load_config_reports_a_missing_file_as_io() {
        // Arrange
        let dir = TempDir::new("missing");
        let path = dir.config_file();
        // Act
        let error = load_config(&path).unwrap_err();
        // Assert – a missing file is an Io (NotFound) error, not a panic.
        match error {
            ConfigError::Io(io_error) => assert_eq!(io_error.kind(), ErrorKind::NotFound),
            other => panic!("expected Io error, got {other:?}"),
        }
    }

    #[test]
    fn load_config_reports_broken_toml_as_parse() {
        // Arrange – not valid TOML syntax.
        let dir = TempDir::new("broken");
        let path = dir.config_file();
        fs::write(&path, "not valid toml [").expect("seed file");
        // Act
        let error = load_config(&path).unwrap_err();
        // Assert
        assert!(matches!(error, ConfigError::Parse(_)));
    }

    #[test]
    fn load_config_validates_content_from_disk() {
        // Arrange – valid TOML, but an empty engine command.
        let dir = TempDir::new("invalid");
        let path = dir.config_file();
        fs::write(&path, "engine_command = \"\"\n").expect("seed file");
        // Act
        let error = load_config(&path).unwrap_err();
        // Assert – boundary validation reaches the full load path.
        assert!(matches!(error, ConfigError::Invalid(_)));
    }

    // ---- Platform path resolution (the only env-mutating test; see note) ----

    #[test]
    #[cfg(not(windows))]
    fn config_cache_and_games_dirs_follow_xdg_environment() {
        // The environment is process-global and Rust runs tests in parallel,
        // so this is the single env-mutating test of the module: all env
        // scenarios run serially in here and the ambient values are restored
        // at the end. Other tests inject paths instead of reading the env.
        // Arrange – capture the ambient environment for restoration.
        let restore = EnvRestore::new(&["XDG_CONFIG_HOME", "XDG_CACHE_HOME", "HOME"]);

        // Act + Assert – fallback: $HOME/.config / $HOME/.cache when the
        // XDG variables are unset.
        unsafe { env::remove_var("XDG_CONFIG_HOME") };
        unsafe { env::remove_var("XDG_CACHE_HOME") };
        unsafe { env::set_var("HOME", "/home/guzgan-user") };
        let expected = PathBuf::from("/home/guzgan-user/.config/guzgan");
        let expected_cache = PathBuf::from("/home/guzgan-user/.cache/guzgan");
        assert_eq!(config_dir().unwrap(), expected);
        assert_eq!(games_dir().unwrap(), expected_cache.join("games"));
        assert_eq!(rating_file().unwrap(), expected_cache.join("rating.json"));
        assert_eq!(
            category_rating_file().unwrap(),
            expected_cache.join("rating_categories.json")
        );
        assert_eq!(config_path().unwrap(), expected.join("config.toml"));

        // $XDG_CONFIG_HOME / $XDG_CACHE_HOME take precedence when set to
        // non-empty values.
        unsafe { env::set_var("XDG_CONFIG_HOME", "/custom/xdg") };
        unsafe { env::set_var("XDG_CACHE_HOME", "/custom/cache") };
        assert_eq!(config_dir().unwrap(), PathBuf::from("/custom/xdg/guzgan"));
        assert_eq!(cache_dir().unwrap(), PathBuf::from("/custom/cache/guzgan"));
        assert_eq!(
            games_dir().unwrap(),
            PathBuf::from("/custom/cache/guzgan/games")
        );
        assert_eq!(
            rating_file().unwrap(),
            PathBuf::from("/custom/cache/guzgan/rating.json")
        );
        assert_eq!(
            category_rating_file().unwrap(),
            PathBuf::from("/custom/cache/guzgan/rating_categories.json")
        );

        // An empty $XDG_CONFIG_HOME counts as unset (XDG spec).
        unsafe { env::set_var("XDG_CONFIG_HOME", "") };
        assert_eq!(config_dir().unwrap(), expected);

        // With neither variable usable, resolution fails with a descriptive
        // error instead of a panic or a bogus path.
        unsafe { env::remove_var("XDG_CONFIG_HOME") };
        unsafe { env::remove_var("HOME") };
        assert!(matches!(config_dir(), Err(ConfigError::MissingHomeDir)));

        // The guard restores the ambient environment even if an assertion
        // above fails.
        drop(restore);
    }

    #[test]
    #[cfg(windows)]
    fn config_cache_and_games_dirs_follow_local_app_data() {
        // The environment is process-global. Capture and restore its prior
        // value so this test remains isolated from its caller.
        let restore = EnvRestore::new(&["LOCALAPPDATA"]);
        unsafe { env::set_var("LOCALAPPDATA", r"C:\Users\guzgan-user\AppData\Local") };

        let expected = PathBuf::from(r"C:\Users\guzgan-user\AppData\Local")
            .join(WINDOWS_APP_DIR);
        assert_eq!(config_dir().unwrap(), expected);
        assert_eq!(cache_dir().unwrap(), expected);
        assert_eq!(config_path().unwrap(), expected.join("config.toml"));
        assert_eq!(rating_file().unwrap(), expected.join("rating.json"));
        assert_eq!(
            category_rating_file().unwrap(),
            expected.join("rating_categories.json")
        );
        assert_eq!(games_dir().unwrap(), expected.join("games"));

        // Even if XDG/HOME values happen to exist, Windows requires its
        // platform data root and must not silently fall back elsewhere.
        unsafe { env::remove_var("LOCALAPPDATA") };
        let error = config_path().unwrap_err();
        assert!(matches!(error, ConfigError::MissingLocalAppData));
        assert!(error.to_string().contains("LOCALAPPDATA"));
        assert!(matches!(
            config_dir(),
            Err(ConfigError::MissingLocalAppData)
        ));
        assert!(matches!(
            cache_dir(),
            Err(ConfigError::MissingLocalAppData)
        ));
        assert!(matches!(
            rating_file(),
            Err(ConfigError::MissingLocalAppData)
        ));
        assert!(matches!(
            category_rating_file(),
            Err(ConfigError::MissingLocalAppData)
        ));
        assert!(matches!(
            games_dir(),
            Err(ConfigError::MissingLocalAppData)
        ));
        drop(restore);
    }

    /// Restores every captured process environment value when the test ends,
    /// including when an assertion unwinds.
    struct EnvRestore(Vec<(&'static str, Option<OsString>)>);

    impl EnvRestore {
        fn new(keys: &[&'static str]) -> Self {
            Self(
                keys.iter()
                    .map(|key| (*key, env::var_os(key)))
                    .collect(),
            )
        }
    }

    impl Drop for EnvRestore {
        fn drop(&mut self) {
            for (key, value) in &self.0 {
                match value {
                    Some(value) => unsafe { env::set_var(key, value) },
                    None => unsafe { env::remove_var(key) },
                }
            }
        }
    }

    #[test]
    fn tilde_expansion_covers_the_documented_forms() {
        // Arrange
        let home = Some("/home/p");
        // Act + Assert: bare ~ and ~/… expand to the home directory.
        assert_eq!(expand_tilde_with(home, "~"), "/home/p");
        assert_eq!(
            expand_tilde_with(home, "~/.config/guzgan/rodent"),
            "/home/p/.config/guzgan/rodent"
        );
        // `~user` is unsupported and stays verbatim, as do interior
        // tildes and absolute paths.
        assert_eq!(expand_tilde_with(home, "~user/x"), "~user/x");
        assert_eq!(expand_tilde_with(home, "x/~/y"), "x/~/y");
        assert_eq!(expand_tilde_with(home, "/abs/path"), "/abs/path");
        // Without a home nothing expands.
        assert_eq!(expand_tilde_with(None, "~/x"), "~/x");
        assert_eq!(expand_tilde_with(None, "~"), "~");
    }
}
