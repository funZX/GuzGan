//! Glicko-2 player ratings with lichess constants, one rating per time control.
//!
//! The math implements the per-game update from the lichess Glicko-2
//! reference (verified against lila's `Glicko.scala`): steps 1-10 of
//! Glickman's update plus the Illinois algorithm for the volatility
//! (tolerance 1e-6, iteration cap 100). Constants are lichess's: scale
//! 173.7178, tau 0.75, start (1500, 500, 0.09), deviation clamped to
//! [45, 500], rating clamped to [400, 4000], volatility capped at 0.1,
//! provisional while the deviation is above 110.
//!
//! Documented simplification (session design decision): each rated game is
//! its own rating period and inactivity RD inflation is NOT implemented —
//! only played games move the rating. Abandoned games (app closed
//! mid-game) simply never reach [`RatingSet::apply_result`], so they cannot
//! change a rating.
//!
//! Design: the update math is entirely pure ([`update_rating`] and its
//! helpers — same inputs, same outputs, no I/O), while persistence is JSON
//! through serde to an *injected* path ([`RatingSet::save_to`] /
//! [`RatingSet::load_from`]); the app layer wires the real
//! `~/.cache/guzgan/rating_categories.json` via the `config` module's XDG helpers.
//! Values coming off disk are clamped back into the legal ranges, and
//! unknown time-control keys are skipped, so a future or hand-edited file
//! degrades gracefully instead of failing startup.

// dead_code note: `RatingSet::set` is the test-facing seeding accessor —
// the unit tests (and the app-layer boot test) store crafted triples
// through it, while production rates exclusively via `apply_result`,
// which composes `get_or_default` + the pure update. Binary crate: `pub`
// alone does not make it reachable from outside, so the lint is silenced
// here, scoped to this module only.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize};

use crate::clock::{SpeedGroup, TimeControl};

// --- lichess constants (see the Glicko-2 reference) ---

/// Glicko-2 scale factor between the Elo-like and the internal scale.
const SCALE: f64 = 173.7178;
/// System constant governing how far volatility may move per period.
const TAU: f64 = 0.75;
/// Illinois-algorithm convergence tolerance.
const EPSILON: f64 = 0.000001;
/// Defensive cap on the Illinois iteration and the bracket search; the
/// paper's loop converges long before this for any legal input.
const MAX_ITERATIONS: u32 = 100;
/// A brand-new player's rating.
const DEFAULT_RATING: f64 = 1500.0;
/// A brand-new player's rating deviation.
const DEFAULT_DEVIATION: f64 = 500.0;
/// A brand-new player's — and the engine's — volatility.
const DEFAULT_VOLATILITY: f64 = 0.09;
/// Lowest legal rating (lichess clamp).
const MIN_RATING: f64 = 400.0;
/// Highest legal rating (lichess clamp).
const MAX_RATING: f64 = 4000.0;
/// Lowest legal rating deviation (lichess clamp).
const MIN_DEVIATION: f64 = 45.0;
/// Highest legal rating deviation (lichess clamp).
const MAX_DEVIATION: f64 = 500.0;
/// Volatility ceiling (lichess's maxVolatility).
const MAX_VOLATILITY: f64 = 0.1;
/// A player counts as provisional while the deviation is above this.
const PROVISIONAL_DEVIATION: f64 = 110.0;
/// The engine plays like a fully established player: fixed deviation 45.
const ENGINE_DEVIATION: f64 = 45.0;

/// One player's Glicko-2 triple: rating, rating deviation (uncertainty)
/// and volatility.
///
/// Every value that has passed a boundary — an [`update_rating`] result, a
/// load from disk, the engine-opponent constructor — is clamped into the
/// legal ranges. Hand-crafted literals (tests probing the clamps) may go
/// outside them; the update math stays total either way, never panicking.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Glicko2 {
    /// Player strength on the Elo-like scale, clamped to [400, 4000].
    pub rating: f64,
    /// Rating deviation (uncertainty), clamped to [45, 500].
    pub deviation: f64,
    /// Volatility, capped at 0.1.
    pub volatility: f64,
}

impl Glicko2 {
    /// Opponent entry for the engine: it plays at the user-selected max
    /// rating with a firmly established deviation of 45 and the default
    /// volatility. The selected rating is defensively clamped into the
    /// legal range so the entry always satisfies the struct's invariants.
    #[must_use]
    pub fn engine_opponent(max_rating: f64) -> Glicko2 {
        Glicko2 {
            rating: clamp_rating(max_rating),
            deviation: ENGINE_DEVIATION,
            volatility: DEFAULT_VOLATILITY,
        }
    }

    /// Provisional while the deviation is above 110 (lichess convention):
    /// results move a provisional rating a lot until enough games have
    /// settled the uncertainty.
    #[must_use]
    pub fn is_provisional(&self) -> bool {
        self.deviation > PROVISIONAL_DEVIATION
    }
}

impl Default for Glicko2 {
    /// A brand-new player: (1500, 500, 0.09) — the documented lichess start.
    fn default() -> Self {
        Glicko2 {
            rating: DEFAULT_RATING,
            deviation: DEFAULT_DEVIATION,
            volatility: DEFAULT_VOLATILITY,
        }
    }
}

/// Game score from the rated player's perspective. A closed enum rather
/// than a raw float so no invalid score (0.7, negative, …) can enter the
/// math — validation happens at this boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Score {
    /// The player won the game.
    Win,
    /// The game was drawn.
    Draw,
    /// The player lost the game.
    Loss,
}

impl Score {
    /// The Glicko-2 score value `s` in {1.0, 0.5, 0.0}.
    fn value(self) -> f64 {
        match self {
            Score::Win => 1.0,
            Score::Draw => 0.5,
            Score::Loss => 0.0,
        }
    }
}

/// Applies one rated game: a pure step 1-10 update per the lichess Glicko-2
/// reference, with a single opponent and one game = one rating period.
///
/// The result is clamped into all legal ranges. Lila additionally caps a
/// single game's rating change at 700 (maxRatingDelta); the reference marks
/// it informational, so it is deliberately NOT enforced here.
#[must_use]
pub fn update_rating(player: &Glicko2, opponent: &Glicko2, score: Score) -> Glicko2 {
    // Step 1: scale both players onto the Glicko-2 internal scale.
    let mu = (player.rating - DEFAULT_RATING) / SCALE;
    let phi = player.deviation / SCALE;
    let opponent_mu = (opponent.rating - DEFAULT_RATING) / SCALE;
    let opponent_phi = opponent.deviation / SCALE;
    let s = score.value();

    // Steps 2-5: expected score, match variance, estimated skill shift.
    let g = g_factor(opponent_phi);
    let expected = expected_score(mu, opponent_mu, g);
    let v = match_variance(g, expected);
    let delta = v * g * (s - expected);

    // Step 6 (Illinois) then steps 7-9: volatility, deviation, rating.
    let volatility = new_volatility(phi, player.volatility, v, delta);
    let phi_star = (phi * phi + volatility * volatility).sqrt();
    let phi_prime = 1.0 / (1.0 / (phi_star * phi_star) + 1.0 / v).sqrt();
    let mu_prime = mu + phi_prime * phi_prime * g * (s - expected);

    // Step 10: back to the Elo-like scale, clamped into the legal ranges.
    Glicko2 {
        rating: clamp_rating(mu_prime * SCALE + DEFAULT_RATING),
        deviation: clamp_deviation(phi_prime * SCALE),
        volatility: clamp_volatility(volatility),
    }
}

/// Glickman step 2: the weight of the opponent's deviation — the more
/// uncertain the opponent, the less their result proves about the player.
fn g_factor(phi: f64) -> f64 {
    1.0 / (1.0 + 3.0 * phi * phi / (PI * PI)).sqrt()
}

/// Glickman step 3: expected score of the player against the opponent.
fn expected_score(mu: f64, opponent_mu: f64, g: f64) -> f64 {
    1.0 / (1.0 + (-g * (mu - opponent_mu)).exp())
}

/// Glickman step 4: estimated variance of the game outcome in mu units.
fn match_variance(g: f64, expected: f64) -> f64 {
    1.0 / (g * g * expected * (1.0 - expected))
}

/// Glickman step 5, the Illinois algorithm: solves for the new volatility
/// with the modified regula-falsi iteration from the reference. Converges
/// to the 1e-6 tolerance (or the defensive iteration cap) and always
/// returns a finite, positive value for legal inputs.
fn new_volatility(phi: f64, sigma: f64, v: f64, delta: f64) -> f64 {
    let a = (sigma * sigma).ln();
    let (mut bound_a, mut bound_b) = initial_bounds(a, phi, v, delta);
    let mut f_a = illinois_f(bound_a, a, phi, v, delta);
    let mut f_b = illinois_f(bound_b, a, phi, v, delta);
    let mut iterations = 0;
    while (bound_b - bound_a).abs() > EPSILON && iterations < MAX_ITERATIONS {
        // False-position interpolation between the bracket ends. The
        // finiteness guard keeps the function total if a degenerate
        // bracket ever made the division blow up (unreachable for legal
        // inputs; crafted literals can get close).
        let c = bound_a + (bound_a - bound_b) * f_a / (f_b - f_a);
        if !c.is_finite() {
            break;
        }
        let f_c = illinois_f(c, a, phi, v, delta);
        if f_c * f_b <= 0.0 {
            // Sign change between C and B: the root lives there, so the
            // old B becomes the new A (Glickman's step 5.6).
            bound_a = bound_b;
            f_a = f_b;
        } else {
            // Illinois anti-stalling: halving f(A) pulls the next
            // interpolation away from B's side.
            f_a *= 0.5;
        }
        bound_b = c;
        f_b = f_c;
        iterations += 1;
    }
    (bound_a / 2.0).exp()
}

/// Initial false-position bracket [A, B] around the volatility root
/// (Glickman's steps 5.2-5.3). A is always `ln(sigma^2)`; B is the log of
/// the upset excess when the game evidence outweighs the prior, otherwise
/// the first `a - k*tau` point where the objective turns non-negative.
fn initial_bounds(a: f64, phi: f64, v: f64, delta: f64) -> (f64, f64) {
    if delta * delta > phi * phi + v {
        (a, (delta * delta - phi * phi - v).ln())
    } else {
        // Mathematically the objective grows like k/tau, so this exits
        // within a handful of steps for legal inputs; the cap only guards
        // against degenerate crafted values.
        let mut k: u32 = 1;
        while k < MAX_ITERATIONS
            && illinois_f(a - f64::from(k) * TAU, a, phi, v, delta) < 0.0
        {
            k += 1;
        }
        (a, a - f64::from(k) * TAU)
    }
}

/// The objective solved by the Illinois iteration (Glickman's step 5.1).
fn illinois_f(x: f64, a: f64, phi: f64, v: f64, delta: f64) -> f64 {
    let ex = x.exp();
    let spread = phi * phi + v + ex;
    let numerator = ex * (delta * delta - spread);
    numerator / (2.0 * spread * spread) - (x - a) / (TAU * TAU)
}

/// Clamps a rating into the legal lichess range [400, 4000]. Total: a
/// non-finite value (possible only from crafted literals — JSON and update
/// outputs are always finite) falls back to the default instead of
/// propagating NaN.
fn clamp_rating(rating: f64) -> f64 {
    if rating.is_finite() {
        rating.clamp(MIN_RATING, MAX_RATING)
    } else {
        DEFAULT_RATING
    }
}

/// Clamps a rating deviation into the legal lichess range [45, 500].
fn clamp_deviation(deviation: f64) -> f64 {
    if deviation.is_finite() {
        deviation.clamp(MIN_DEVIATION, MAX_DEVIATION)
    } else {
        DEFAULT_DEVIATION
    }
}

/// Clamps volatility into (0, MAX_VOLATILITY]. Non-finite or non-positive
/// values (invalid in a file, or a degenerate crafted literal) reset to the
/// default so the ln-based Illinois math stays well-defined.
fn clamp_volatility(volatility: f64) -> f64 {
    if volatility.is_finite() && volatility > 0.0 {
        volatility.min(MAX_VOLATILITY)
    } else {
        DEFAULT_VOLATILITY
    }
}

/// The four independent rating pools, keyed exactly as persisted in JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RatingCategory {
    /// Standard chess with a Blitz control.
    StandardBlitz,
    /// Standard chess with a Rapid control.
    StandardRapid,
    /// Chess960 with a Blitz control.
    Chess960Blitz,
    /// Chess960 with a Rapid control.
    Chess960Rapid,
}

impl RatingCategory {
    /// Stable category keys required by the persisted multi-category format.
    pub const ALL: [RatingCategory; 4] = [
        RatingCategory::StandardBlitz,
        RatingCategory::StandardRapid,
        RatingCategory::Chess960Blitz,
        RatingCategory::Chess960Rapid,
    ];

    /// Exact persistence key.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            RatingCategory::StandardBlitz => "standard_blitz",
            RatingCategory::StandardRapid => "standard_rapid",
            RatingCategory::Chess960Blitz => "chess960_blitz",
            RatingCategory::Chess960Rapid => "chess960_rapid",
        }
    }

    /// Parse only the four supported category keys.
    #[must_use]
    pub fn from_key(key: &str) -> Option<RatingCategory> {
        match key {
            "standard_blitz" => Some(RatingCategory::StandardBlitz),
            "standard_rapid" => Some(RatingCategory::StandardRapid),
            "chess960_blitz" => Some(RatingCategory::Chess960Blitz),
            "chess960_rapid" => Some(RatingCategory::Chess960Rapid),
            _ => None,
        }
    }

    /// The standard-chess category for a selected clock speed.
    #[must_use]
    pub const fn standard_for(tc: TimeControl) -> RatingCategory {
        match tc.speed_group() {
            SpeedGroup::Blitz => RatingCategory::StandardBlitz,
            SpeedGroup::Rapid => RatingCategory::StandardRapid,
        }
    }
}

/// One Glicko-2 triple for each of the four independent categories. The
/// private map ensures all categories are initialized even for partial files.
#[derive(Debug, Clone, PartialEq)]
pub struct RatingSet {
    ratings: BTreeMap<RatingCategory, Glicko2>,
}

impl Default for RatingSet {
    fn default() -> Self {
        Self {
            ratings: RatingCategory::ALL
                .into_iter()
                .map(|category| (category, Glicko2::default()))
                .collect(),
        }
    }
}

impl RatingSet {
    /// The rating for `tc`'s standard-chess speed group.
    #[must_use]
    pub fn get_or_default(&self, tc: TimeControl) -> Glicko2 {
        self.get_category_or_default(RatingCategory::standard_for(tc))
    }

    /// The rating for a category, defaulting defensively if a category is absent.
    #[must_use]
    pub fn get_category_or_default(&self, category: RatingCategory) -> Glicko2 {
        self.ratings.get(&category).copied().unwrap_or_default()
    }

    /// Stores `rating` in `tc`'s standard-chess speed category.
    pub fn set(&mut self, tc: TimeControl, rating: Glicko2) {
        self.set_category(RatingCategory::standard_for(tc), rating);
    }

    /// Stores a value in exactly one category.
    pub fn set_category(&mut self, category: RatingCategory, rating: Glicko2) {
        self.ratings.insert(category, rating);
    }

    /// Rates a standard-chess game in its clock's speed category.
    pub fn apply_result(
        &mut self,
        tc: TimeControl,
        opponent: &Glicko2,
        score: Score,
    ) -> Glicko2 {
        self.apply_category_result(RatingCategory::standard_for(tc), opponent, score)
    }

    /// Rates one result in exactly one independent category.
    pub fn apply_category_result(
        &mut self,
        category: RatingCategory,
        opponent: &Glicko2,
        score: Score,
    ) -> Glicko2 {
        let updated = update_rating(&self.get_category_or_default(category), opponent, score);
        self.ratings.insert(category, updated);
        updated
    }

    /// Serializes to pretty JSON at `path`, creating parent directories as
    /// needed. The path is injected: the app layer passes the XDG location,
    /// tests pass a temp directory — persistence stays separate from the
    /// pure math.
    pub fn save_to(&self, path: &Path) -> Result<(), RatingError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|error| RatingError::Json(error.to_string()))?;
        fs::write(path, json)?;
        Ok(())
    }

    /// Parses a saved [`RatingSet`] from `path`. A missing file is an
    /// `Io(NotFound)` error the caller typically turns into "no rated games
    /// yet — start from defaults"; unreadable content is a `Json` error.
    pub fn load_from(path: &Path) -> Result<RatingSet, RatingError> {
        let text = fs::read_to_string(path)?;
        serde_json::from_str(&text).map_err(|error| RatingError::Json(error.to_string()))
    }
}

/// The exact category keys are on-disk map keys, independent of Rust enum names.
impl Serialize for RatingSet {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut map = serializer.serialize_map(Some(self.ratings.len()))?;
        for category in RatingCategory::ALL {
            map.serialize_entry(category.key(), &self.get_category_or_default(category))?;
        }
        map.end()
    }
}

/// Loading accepts only the known category keys, skips unknown keys, and
/// leaves absent categories at defaults. Stored triples are clamped so
/// corrupted numbers cannot poison the math.
impl<'de> Deserialize<'de> for RatingSet {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = BTreeMap::<String, Glicko2>::deserialize(deserializer)?;
        let mut ratings = RatingSet::default().ratings;
        for (key, entry) in raw {
            if let Some(category) = RatingCategory::from_key(&key) {
                ratings.insert(category, clamped_entry(entry));
            }
        }
        Ok(RatingSet { ratings })
    }
}

/// Clamps an arbitrary (possibly corrupted-file) triple back into the
/// legal ranges.
fn clamped_entry(entry: Glicko2) -> Glicko2 {
    Glicko2 {
        rating: clamp_rating(entry.rating),
        deviation: clamp_deviation(entry.deviation),
        volatility: clamp_volatility(entry.volatility),
    }
}

/// Everything that can go wrong while loading or saving the rating file.
/// Hand-rolled (no thiserror) to keep the dependency tree minimal;
/// messages are human-readable because they surface in the UI.
#[derive(Debug)]
pub enum RatingError {
    /// Reading or writing the category rating file failed (missing file, permissions).
    Io(io::Error),
    /// The file is not valid JSON or does not match the expected shape; the
    /// string carries the parser's message.
    Json(String),
}

impl fmt::Display for RatingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "could not read or write the rating file: {error}"),
            Self::Json(message) => write!(f, "invalid rating file: {message}"),
        }
    }
}

impl std::error::Error for RatingError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Json(_) => None,
        }
    }
}

impl From<io::Error> for RatingError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;
    use std::path::PathBuf;

    /// Two triples equal to f64 precision. Clamped outputs are bit-stable,
    /// so 1e-9 is generous headroom over exact equality.
    fn assert_close(actual: Glicko2, expected: Glicko2) {
        assert!(
            (actual.rating - expected.rating).abs() < 1e-9,
            "rating mismatch: {actual:?} vs {expected:?}"
        );
        assert!(
            (actual.deviation - expected.deviation).abs() < 1e-9,
            "deviation mismatch: {actual:?} vs {expected:?}"
        );
        assert!(
            (actual.volatility - expected.volatility).abs() < 1e-9,
            "volatility mismatch: {actual:?} vs {expected:?}"
        );
    }

    /// Asserts the legal-range invariants every boundary value must keep.
    fn assert_within_clamps(rating: &Glicko2) {
        assert!(
            rating.rating >= MIN_RATING && rating.rating <= MAX_RATING,
            "rating out of range: {rating:?}"
        );
        assert!(
            rating.deviation >= MIN_DEVIATION && rating.deviation <= MAX_DEVIATION,
            "deviation out of range: {rating:?}"
        );
        assert!(
            rating.volatility > 0.0 && rating.volatility <= MAX_VOLATILITY,
            "volatility out of range: {rating:?}"
        );
    }

    /// Unique temp directory per test, removed on drop even when an
    /// assertion panics — tests stay independent and leave nothing behind
    /// (same pattern as the config module's tests).
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let pid = std::process::id();
            let path = std::env::temp_dir().join(format!("guzgan-rating-{tag}-{pid}"));
            fs::create_dir_all(&path).expect("unique test directory is created");
            Self(path)
        }

        /// Path of the rating file inside this test directory.
        fn rating_file(&self) -> PathBuf {
            self.0.join("rating_categories.json")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    // ---- constants, constructors, small predicates ----

    #[test]
    fn default_triple_is_the_documented_start() {
        // Act
        let start = Glicko2::default();
        // Assert — (1500, 500, 0.09), provisional from day one.
        assert_close(start, Glicko2 { rating: 1500.0, deviation: 500.0, volatility: 0.09 });
        assert!(start.is_provisional());
    }

    #[test]
    fn provisional_flag_follows_the_110_deviation_threshold() {
        // Arrange — only the deviation decides the flag.
        let settled = Glicko2 { rating: 1500.0, deviation: 110.0, volatility: 0.09 };
        let barely_provisional = Glicko2 { rating: 1500.0, deviation: 110.000_1, volatility: 0.09 };
        let fresh = Glicko2 { rating: 1500.0, deviation: 500.0, volatility: 0.09 };

        // Act + Assert — provisional strictly while RD > 110.
        assert!(!settled.is_provisional());
        assert!(barely_provisional.is_provisional());
        assert!(fresh.is_provisional());
    }

    #[test]
    fn score_values_map_to_the_glicko_score_scale() {
        // Act + Assert — s in {1.0, 0.5, 0.0}.
        assert!((Score::Win.value() - 1.0).abs() < 1e-12);
        assert!((Score::Draw.value() - 0.5).abs() < 1e-12);
        assert!((Score::Loss.value() - 0.0).abs() < 1e-12);
    }

    #[test]
    fn engine_opponent_plays_at_the_selected_rating_with_fixed_uncertainty() {
        // Act
        let engine = Glicko2::engine_opponent(2000.0);

        // Assert — selected max rating, established deviation, default volatility.
        assert_close(engine, Glicko2 { rating: 2000.0, deviation: 45.0, volatility: 0.09 });
        // The selected rating is defensively clamped into the legal range.
        assert!((Glicko2::engine_opponent(99_999.0).rating - MAX_RATING).abs() < 1e-9);
        assert!((Glicko2::engine_opponent(0.0).rating - MIN_RATING).abs() < 1e-9);
    }

    // ---- reference sanity property: default vs default + draw ----

    #[test]
    fn draw_between_default_players_keeps_rating_and_shrinks_deviation() {
        // Arrange — two brand-new players, both provisional while RD > 110.
        let player = Glicko2::default();
        let opponent = Glicko2::default();
        assert!(player.is_provisional());
        assert!(opponent.is_provisional());

        // Act
        let after = update_rating(&player, &opponent, Score::Draw);

        // Assert — an even draw leaves the rating at 1500 while the game
        // information shrinks the deviation.
        assert!((after.rating - 1500.0).abs() < 1e-9);
        assert!(after.deviation < 450.0);
        assert!(after.deviation < player.deviation);
        assert_within_clamps(&after);
    }

    // ---- reference sanity property: win/loss symmetry between equals ----

    #[test]
    fn win_and_loss_between_equal_established_players_move_symmetrically() {
        // Arrange — identical established players.
        let player = Glicko2 { rating: 1500.0, deviation: 45.0, volatility: 0.09 };

        // Act — the same player wins one game, loses another.
        let win_delta = update_rating(&player, &player, Score::Win).rating - 1500.0;
        let loss_delta = update_rating(&player, &player, Score::Loss).rating - 1500.0;

        // Assert — opposite directions, equal magnitude: the deltas cancel.
        assert!(win_delta > 0.0);
        assert!(loss_delta < 0.0);
        assert!((win_delta + loss_delta).abs() < 1e-9);
    }

    #[test]
    fn win_and_loss_between_equal_provisional_players_move_symmetrically() {
        // Arrange — identical fresh players (RD 500).
        let player = Glicko2 { rating: 1500.0, deviation: 500.0, volatility: 0.09 };

        // Act
        let win_delta = update_rating(&player, &player, Score::Win).rating - 1500.0;
        let loss_delta = update_rating(&player, &player, Score::Loss).rating - 1500.0;

        // Assert — the huge provisional swings are still mirror images.
        assert!(win_delta > 0.0);
        assert!(loss_delta < 0.0);
        assert!((win_delta + loss_delta).abs() < 1e-9);
    }

    // ---- reference sanity property: established vs provisional movement ----

    #[test]
    fn established_players_move_little_provisional_players_move_a_lot() {
        // Arrange — an established player and a fresh one, both beating the
        // same engine rated at their level.
        let established = Glicko2 { rating: 1500.0, deviation: 45.0, volatility: 0.09 };
        let provisional = Glicko2 { rating: 1500.0, deviation: 500.0, volatility: 0.09 };
        let engine = Glicko2::engine_opponent(1500.0);

        // Act
        let established_gain = update_rating(&established, &engine, Score::Win).rating - 1500.0;
        let provisional_gain = update_rating(&provisional, &engine, Score::Win).rating - 1500.0;

        // Assert — the settled player barely moves; the uncertain one jumps.
        assert!(established_gain > 0.0 && established_gain < 25.0);
        assert!(provisional_gain > 100.0);
        assert!(provisional_gain > 10.0 * established_gain);
    }

    // ---- reference sanity property: outputs stay within the clamps ----

    #[test]
    fn win_at_the_rating_ceiling_clamps_to_4000() {
        // Arrange — two established players already at the rating ceiling.
        let at_ceiling = Glicko2 { rating: 4000.0, deviation: 45.0, volatility: 0.09 };

        // Act
        let after = update_rating(&at_ceiling, &at_ceiling, Score::Win);

        // Assert — the raw update overshoots the ceiling; the clamp holds it.
        assert!((after.rating - MAX_RATING).abs() < 1e-9);
        assert_within_clamps(&after);
    }

    #[test]
    fn loss_at_the_rating_floor_clamps_to_400() {
        // Arrange — two established players already at the rating floor.
        let at_floor = Glicko2 { rating: 400.0, deviation: 45.0, volatility: 0.09 };

        // Act
        let after = update_rating(&at_floor, &at_floor, Score::Loss);

        // Assert
        assert!((after.rating - MIN_RATING).abs() < 1e-9);
        assert_within_clamps(&after);
    }

    #[test]
    fn tiny_volatility_draw_clamps_deviation_at_the_45_floor() {
        // Arrange — a legal but artificially tiny volatility lets the raw
        // post-draw deviation dip below the 45 floor.
        let tiny_vol = Glicko2 { rating: 1500.0, deviation: 45.0, volatility: 0.01 };
        let opponent = Glicko2 { rating: 1500.0, deviation: 45.0, volatility: 0.09 };

        // Act
        let after = update_rating(&tiny_vol, &opponent, Score::Draw);

        // Assert — the deviation floor catches the dip.
        assert!((after.deviation - MIN_DEVIATION).abs() < 1e-9);
        assert_within_clamps(&after);
    }

    #[test]
    fn wild_crafted_inputs_clamp_volatility_and_deviation_at_their_caps() {
        // Arrange — struct literals allow probing the clamps with values no
        // boundary would ever produce; a huge upset win makes the raw
        // Illinois result explode past both caps.
        let wild = Glicko2 { rating: 1500.0, deviation: 500.0, volatility: 0.5 };
        let engine = Glicko2::engine_opponent(2900.0);

        // Act
        let after = update_rating(&wild, &engine, Score::Win);

        // Assert — every output sits at or below its cap.
        assert!((after.volatility - MAX_VOLATILITY).abs() < 1e-9);
        assert!((after.deviation - MAX_DEVIATION).abs() < 1e-9);
        assert!(after.rating > 1500.0);
        assert_within_clamps(&after);
    }

    #[test]
    fn outputs_stay_within_all_clamps_across_extreme_matchups() {
        // Arrange — corner ratings and deviations, every score, plus a
        // longer career against one engine.
        let players = [
            Glicko2 { rating: 400.0, deviation: 45.0, volatility: 0.09 },
            Glicko2 { rating: 4000.0, deviation: 500.0, volatility: 0.09 },
            Glicko2 { rating: 1500.0, deviation: 500.0, volatility: 0.09 },
            Glicko2 { rating: 2500.0, deviation: 45.0, volatility: 0.09 },
            Glicko2 { rating: 3900.0, deviation: 60.0, volatility: 0.09 },
        ];
        let opponents = [
            Glicko2 { rating: 400.0, deviation: 45.0, volatility: 0.09 },
            Glicko2 { rating: 4000.0, deviation: 45.0, volatility: 0.09 },
            Glicko2 { rating: 1500.0, deviation: 45.0, volatility: 0.09 },
            Glicko2::engine_opponent(2500.0),
        ];
        let scores = [Score::Win, Score::Draw, Score::Loss];

        // Act + Assert — every single-game combination respects every clamp.
        for player in players {
            for opponent in opponents {
                for score in scores {
                    assert_within_clamps(&update_rating(&player, &opponent, score));
                }
            }
        }

        // Act — a 20-game career against one engine, mixed results.
        let engine = Glicko2::engine_opponent(1320.0);
        let career = [Score::Win, Score::Loss, Score::Draw, Score::Loss, Score::Win];
        let mut player = Glicko2::default();
        for score in career.iter().cycle().take(20) {
            player = update_rating(&player, &engine, *score);
            assert_within_clamps(&player);
        }

        // Assert — enough games settle the deviation below the provisional line.
        assert!(!player.is_provisional());
    }

    // ---- RatingSet semantics ----

    #[test]
    fn get_or_default_returns_the_default_for_unplayed_controls() {
        // Arrange — nothing played yet.
        let set = RatingSet::default();

        // Act + Assert — every supported control starts at (1500, 500, 0.09).
        for tc in TimeControl::ALL {
            assert_close(set.get_or_default(tc), Glicko2::default());
        }
    }

    #[test]
    fn set_category_changes_only_the_selected_category() {
        // Arrange
        let mut set = RatingSet::default();
        let crafted = Glicko2 { rating: 1700.0, deviation: 300.0, volatility: 0.08 };

        // Act — one control gets a stored value.
        set.set_category(RatingCategory::Chess960Blitz, crafted);

        // Assert — it comes back unchanged; the other controls stay fresh.
        assert_close(
            set.get_category_or_default(RatingCategory::Chess960Blitz),
            crafted,
        );
        for category in [
            RatingCategory::StandardBlitz,
            RatingCategory::StandardRapid,
            RatingCategory::Chess960Rapid,
        ] {
            assert_close(set.get_category_or_default(category), Glicko2::default());
        }
    }

    #[test]
    fn apply_category_result_stores_only_the_selected_category_update() {
        // Arrange — a fresh set; the engine plays at 1500.
        let mut set = RatingSet::default();
        let engine = Glicko2::engine_opponent(1500.0);

        // Act — rate one Chess960 rapid win and compare to the pure function.
        let via_set =
            set.apply_category_result(RatingCategory::Chess960Rapid, &engine, Score::Win);
        let direct = update_rating(&Glicko2::default(), &engine, Score::Win);

        // Assert — the set composes get_or_default + update exactly, stores
        // it for the played category, and leaves the others untouched.
        assert_close(via_set, direct);
        assert_close(
            set.get_category_or_default(RatingCategory::Chess960Rapid),
            direct,
        );
        for category in [
            RatingCategory::StandardBlitz,
            RatingCategory::StandardRapid,
            RatingCategory::Chess960Blitz,
        ] {
            assert_close(set.get_category_or_default(category), Glicko2::default());
        }
    }

    #[test]
    fn exact_category_keys_are_independent_when_each_receives_a_result() {
        // Arrange — each persisted category starts at a distinct value so a
        // result routed to one cannot be confused with a shared rating pool.
        let expected_keys = [
            "standard_blitz",
            "standard_rapid",
            "chess960_blitz",
            "chess960_rapid",
        ];
        let mut set = RatingSet::default();
        for (index, category) in RatingCategory::ALL.into_iter().enumerate() {
            set.set_category(
                category,
                Glicko2 {
                    rating: 1400.0 + index as f64 * 50.0,
                    deviation: 200.0 + index as f64 * 10.0,
                    volatility: 0.08 + index as f64 * 0.001,
                },
            );
        }

        // Act + Assert — exact on-disk keys are stable; an obsolete clock key
        // is not a fifth category.
        let json = serde_json::to_value(&set).expect("ratings serialize");
        let mut serialized_keys: Vec<_> = json
            .as_object()
            .expect("category state is a JSON object")
            .keys()
            .map(String::as_str)
            .collect();
        serialized_keys.sort_unstable();
        let mut expected_keys = expected_keys.to_vec();
        expected_keys.sort_unstable();
        assert_eq!(serialized_keys, expected_keys);
        assert_eq!(RatingCategory::from_key("180+2"), None);

        // Act + Assert — every exact category can receive a result without
        // changing any of the other three pools.
        let opponent = Glicko2::engine_opponent(1800.0);
        for category in RatingCategory::ALL {
            let before = set.clone();
            let after = set.apply_category_result(category, &opponent, Score::Win);

            assert_ne!(after, before.get_category_or_default(category));
            for other in RatingCategory::ALL {
                if other == category {
                    assert_close(set.get_category_or_default(other), after);
                } else {
                    assert_close(
                        set.get_category_or_default(other),
                        before.get_category_or_default(other),
                    );
                }
            }
        }
    }

    // ---- persistence (injected temp paths) ----

    #[test]
    fn save_then_load_round_trips_all_four_categories() {
        // Arrange — one distinct result per category.
        let dir = TempDir::new("round-trip");
        let path = dir.rating_file();
        let mut set = RatingSet::default();
        for (index, category) in RatingCategory::ALL.into_iter().enumerate() {
            set.set_category(
                category,
                Glicko2 {
                    rating: 1600.0 + index as f64 * 100.0,
                    deviation: 200.0 + index as f64 * 10.0,
                    volatility: 0.08 + index as f64 * 0.001,
                },
            );
        }

        // Act — persist, then read the file back.
        set.save_to(&path).expect("save writes the file");
        let text = fs::read_to_string(&path).expect("file exists");
        let loaded = RatingSet::load_from(&path).expect("save output loads back");

        // Assert — the exact category keys are on disk and every value
        // survived the round trip unchanged.
        for category in RatingCategory::ALL {
            assert!(text.contains(category.key()));
            assert_close(
                loaded.get_category_or_default(category),
                set.get_category_or_default(category),
            );
        }
    }

    #[test]
    fn save_creates_missing_parent_directories() {
        // Arrange — a path whose parents do not exist yet.
        let dir = TempDir::new("nested-parents");
        let path = dir.0.join("deep").join("nested").join("rating_categories.json");
        let mut set = RatingSet::default();
        set.apply_result(TimeControl::Blitz3Plus2, &Glicko2::engine_opponent(1500.0), Score::Draw);

        // Act
        set.save_to(&path).expect("missing parents are created");

        // Assert
        assert!(path.is_file());
    }

    #[test]
    fn load_reports_a_missing_file_as_io() {
        // Arrange — an empty test directory: no rating file anywhere.
        let dir = TempDir::new("missing-file");
        let path = dir.rating_file();

        // Act
        let error = RatingSet::load_from(&path).unwrap_err();

        // Assert — a missing file is an Io (NotFound) error the caller can
        // turn into "fresh install, start from defaults".
        match error {
            RatingError::Io(io_error) => assert_eq!(io_error.kind(), ErrorKind::NotFound),
            other => panic!("expected Io error, got {other:?}"),
        }
    }

    #[test]
    fn load_reports_broken_json_as_json_error() {
        // Arrange
        let dir = TempDir::new("broken-json");
        let path = dir.rating_file();
        fs::write(&path, "definitely not json [ {").expect("seed file");

        // Act + Assert
        assert!(matches!(RatingSet::load_from(&path), Err(RatingError::Json(_))));
    }

    #[test]
    fn load_skips_unknown_keys_and_defaults_categories_not_in_file() {
        // Arrange — known and unknown keys, with other categories omitted.
        let dir = TempDir::new("unknown-key");
        let path = dir.rating_file();
        fs::write(
            &path,
            r#"{
                "standard_blitz": { "rating": 1741.5, "deviation": 396.6, "volatility": 0.09 },
                "20+10": { "rating": 2000.0, "deviation": 100.0, "volatility": 0.09 }
            }"#,
        )
        .expect("seed file");

        // Act
        let set = RatingSet::load_from(&path).expect("unknown keys are skipped, not fatal");

        // Assert — the known entry loads; everything else plays at the default.
        assert_close(
            set.get_category_or_default(RatingCategory::StandardBlitz),
            Glicko2 { rating: 1741.5, deviation: 396.6, volatility: 0.09 },
        );
        assert_close(
            set.get_category_or_default(RatingCategory::StandardRapid),
            Glicko2::default(),
        );
        assert_close(
            set.get_category_or_default(RatingCategory::Chess960Blitz),
            Glicko2::default(),
        );
        assert_close(
            set.get_category_or_default(RatingCategory::Chess960Rapid),
            Glicko2::default(),
        );
    }

    #[test]
    fn load_clamps_out_of_range_values_into_the_legal_ranges() {
        // Arrange — a hand-edited file with nonsensical numbers; a
        // non-positive volatility cannot feed the ln-based math and resets
        // to the default instead.
        let dir = TempDir::new("out-of-range");
        let path = dir.rating_file();
        fs::write(
            &path,
            r#"{
                "chess960_blitz": { "rating": 99999.0, "deviation": -3.0, "volatility": 42.0 },
                "standard_rapid": { "rating": 2000.0, "deviation": 100.0, "volatility": -1.0 }
            }"#,
        )
        .expect("seed file");

        // Act
        let set = RatingSet::load_from(&path).expect("corrupted values are clamped, not fatal");

        // Assert — every loaded entry satisfies the struct's invariants.
        assert_close(
            set.get_category_or_default(RatingCategory::Chess960Blitz),
            Glicko2 { rating: 4000.0, deviation: 45.0, volatility: 0.1 },
        );
        assert_close(
            set.get_category_or_default(RatingCategory::StandardRapid),
            Glicko2 { rating: 2000.0, deviation: 100.0, volatility: 0.09 },
        );
        assert_close(
            set.get_category_or_default(RatingCategory::StandardBlitz),
            Glicko2::default(),
        );
    }
}
