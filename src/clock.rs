//! Pure chess-clock arithmetic and the crate-wide time-control key type.
//!
//! [`TimeControl`] is the one enum describing the time controls GuzGan
//! offers — exactly 3+2, 5+3, 10+5 and 15+10, a closed set. Every other module
//! (rating, PGN, engine, app) keys off it; no second time-control type
//! exists anywhere in the crate.
//!
//! [`Clock`] is a FIDE/Fischer clock: remaining time per side, the mover
//! gains the increment after each completed move, and White's clock runs
//! from game start. The module never reads a wall clock on purpose —
//! callers measure elapsed time themselves (egui input-time deltas, or
//! `Instant` spans around the engine's `go`/`bestmove`) and feed it to
//! [`Clock::tick`], which keeps this logic deterministic and testable
//! without sleeping.

use std::time::Duration;

use shakmaty::Color;

/// One speed category used to group supported time controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SpeedGroup {
    /// Three- or five-minute base controls.
    Blitz,
    /// Ten- or fifteen-minute base controls.
    Rapid,
}

/// The four supported time controls — the closed set GuzGan offers.
///
/// Base minutes plus a Fischer increment in seconds. No other controls
/// may exist; values coming from persisted files are validated through
/// [`TimeControl::from_key`], which rejects unknown keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TimeControl {
    /// Blitz: 3 minutes + 2 seconds Fischer increment.
    Blitz3Plus2,
    /// Blitz: 5 minutes + 3 seconds Fischer increment.
    Blitz5Plus3,
    /// Rapid: 10 minutes + 5 seconds Fischer increment.
    Rapid10Plus5,
    /// Rapid: 15 minutes + 10 seconds Fischer increment.
    Rapid15Plus10,
}

impl TimeControl {
    /// All supported controls, fastest first (the setup screen shows them
    /// in this order and rating storage enumerates them).
    pub const ALL: [TimeControl; 4] = [
        TimeControl::Blitz3Plus2,
        TimeControl::Blitz5Plus3,
        TimeControl::Rapid10Plus5,
        TimeControl::Rapid15Plus10,
    ];

    /// Speed category for this control.
    #[must_use]
    pub const fn speed_group(self) -> SpeedGroup {
        match self {
            TimeControl::Blitz3Plus2 | TimeControl::Blitz5Plus3 => SpeedGroup::Blitz,
            TimeControl::Rapid10Plus5 | TimeControl::Rapid15Plus10 => SpeedGroup::Rapid,
        }
    }

    /// Base time in seconds (180 / 300 / 600 / 900).
    #[must_use]
    pub const fn base_secs(self) -> u64 {
        match self {
            TimeControl::Blitz3Plus2 => 180,
            TimeControl::Blitz5Plus3 => 300,
            TimeControl::Rapid10Plus5 => 600,
            TimeControl::Rapid15Plus10 => 900,
        }
    }

    /// Fischer increment in seconds (2 / 3 / 5 / 10).
    #[must_use]
    pub const fn inc_secs(self) -> u64 {
        match self {
            TimeControl::Blitz3Plus2 => 2,
            TimeControl::Blitz5Plus3 => 3,
            TimeControl::Rapid10Plus5 => 5,
            TimeControl::Rapid15Plus10 => 10,
        }
    }

    /// Base time as a [`Duration`] — what a fresh clock holds per side.
    #[must_use]
    pub const fn initial_time(self) -> Duration {
        Duration::from_secs(self.base_secs())
    }

    /// Fischer increment as a [`Duration`] — what the mover's clock gains
    /// after every completed move.
    #[must_use]
    pub const fn increment(self) -> Duration {
        Duration::from_secs(self.inc_secs())
    }

    /// Stable persistence key (`"180+2"` / `"300+3"` / `"600+5"` / `"900+10"`):
    /// seconds plus increment, never reformatted — per-time-control
    /// ratings are stored under this key.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            TimeControl::Blitz3Plus2 => "180+2",
            TimeControl::Blitz5Plus3 => "300+3",
            TimeControl::Rapid10Plus5 => "600+5",
            TimeControl::Rapid15Plus10 => "900+10",
        }
    }

    /// Short human-facing label (`"3+2"` / `"5+3"` / `"10+5"` / `"15+10"`), also used
    /// as the custom PGN `GuzGanTC` tag value.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            TimeControl::Blitz3Plus2 => "3+2",
            TimeControl::Blitz5Plus3 => "5+3",
            TimeControl::Rapid10Plus5 => "10+5",
            TimeControl::Rapid15Plus10 => "15+10",
        }
    }

    /// Value for the PGN `TimeControl` header. The PGN standard expresses
    /// a control as `<base-seconds>+<increment-seconds>`, so this is the
    /// same string as [`TimeControl::key`].
    #[must_use]
    pub const fn pgn_time_control(self) -> &'static str {
        self.key()
    }

    /// Parses a persistence key produced by [`TimeControl::key`].
    ///
    /// Returns `None` for anything but the four supported controls, so a
    /// corrupted or future rating/config file surfaces as a `None` the
    /// caller can reject — never a panic.
    #[must_use]
    #[cfg(test)]
    pub fn from_key(key: &str) -> Option<TimeControl> {
        match key {
            "180+2" => Some(TimeControl::Blitz3Plus2),
            "300+3" => Some(TimeControl::Blitz5Plus3),
            "600+5" => Some(TimeControl::Rapid10Plus5),
            "900+10" => Some(TimeControl::Rapid15Plus10),
            _ => None,
        }
    }
}

/// Maximum time kept available for clock-delivery and scheduling overhead
/// when an adaptive engine move budget is calculated.
pub const ADAPTIVE_CAP_SAFETY_RESERVE: Duration = Duration::from_millis(500);
/// Maximum UCI return-time headroom subtracted from the calculated cap.
pub const ADAPTIVE_CAP_RESPONSE_MARGIN: Duration = Duration::from_millis(100);
/// Minimum response headroom for positive caps that are too small for 10%.
const ADAPTIVE_CAP_MIN_RESPONSE_MARGIN: Duration = Duration::from_millis(1);

/// Maximum opening-book depth derived from the selected engine Elo.
///
/// Finite values are plies counted from the game's starting position,
/// including both players' moves. [`BookDepth::allows_move_at_ply`] takes
/// the absolute ply count from that start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookDepth {
    /// Permit book moves while fewer than this many plies have been played.
    Plies(usize),
    /// Do not impose a depth limit.
    Unlimited,
}

impl BookDepth {
    /// Whether a book move is allowed at this absolute ply from game start.
    #[must_use]
    pub fn allows_move_at_ply(self, plies_from_game_start: usize) -> bool {
        match self {
            Self::Plies(limit) => plies_from_game_start < limit,
            Self::Unlimited => true,
        }
    }
}

/// Map selected engine Elo to an opening-book depth using the declared
/// `UCI_Elo` range.
///
/// The selected value is clamped before band selection. The valid range is
/// split into seven equal-width bands, from 4 plies through unlimited;
/// the exact maximum Elo is always unlimited. Degenerate bounds therefore
/// map to unlimited, while reversed (invalid) bounds conservatively use the
/// shallowest cap because no meaningful Elo span exists.
#[must_use]
pub fn opening_book_depth(selected_elo: i64, min_elo: i64, max_elo: i64) -> BookDepth {
    if min_elo > max_elo {
        return BookDepth::Plies(4);
    }

    let selected_elo = if selected_elo < min_elo {
        min_elo
    } else if selected_elo > max_elo {
        max_elo
    } else {
        selected_elo
    };

    if selected_elo == max_elo {
        return BookDepth::Unlimited;
    }

    let span = (i128::from(max_elo) - i128::from(min_elo)) as u128;
    let offset = (i128::from(selected_elo) - i128::from(min_elo)) as u128;
    let band = (offset * 7 / span) as usize;
    match band {
        0 => BookDepth::Plies(4),
        1 => BookDepth::Plies(6),
        2 => BookDepth::Plies(10),
        3 => BookDepth::Plies(14),
        4 => BookDepth::Plies(18),
        5 => BookDepth::Plies(24),
        _ => BookDepth::Unlimited,
    }
}

/// Returns the pre-Elo adaptive search budget for a control and remaining
/// engine clock.
///
/// The clock contributes one thirtieth of its remaining time plus twenty
/// increments, divided across an estimated thirty moves. The result is
/// capped by the control's ceiling and retains a reserve of up to
/// [`ADAPTIVE_CAP_SAFETY_RESERVE`], scaled down with very low clocks.
#[must_use]
pub fn adaptive_time_budget(time_control: TimeControl, remaining: Duration) -> Duration {
    let ceiling = Duration::from_secs(match time_control {
        TimeControl::Blitz3Plus2 => 5,
        TimeControl::Blitz5Plus3 => 8,
        TimeControl::Rapid10Plus5 => 12,
        TimeControl::Rapid15Plus10 => 15,
    });
    let clock_budget =
        remaining.saturating_add(time_control.increment().saturating_mul(20)) / 30;
    let safety_reserve = ADAPTIVE_CAP_SAFETY_RESERVE.min(remaining / 10);
    let available_after_reserve = remaining.saturating_sub(safety_reserve);

    clock_budget
        .min(ceiling)
        .min(available_after_reserve)
}

/// Scales the adaptive search budget by the selected engine-clamped UCI_Elo
/// and subtracts a small headroom because UCI movetime is approximate.
///
/// Selected Elo is normalized against the engine-declared range and clamped
/// to that range. Equal declared bounds imply a multiplier of `1.0`.
#[must_use]
pub fn adaptive_time_cap(
    time_control: TimeControl,
    remaining: Duration,
    selected_elo: i32,
    min_elo: i32,
    max_elo: i32,
) -> Duration {
    let pre_margin_cap = adaptive_time_budget(time_control, remaining)
        .mul_f64(adaptive_elo_multiplier(selected_elo, min_elo, max_elo));
    adaptive_cap_with_response_margin(pre_margin_cap)
}

fn adaptive_cap_with_response_margin(pre_margin_cap: Duration) -> Duration {
    if pre_margin_cap.is_zero() {
        return Duration::ZERO;
    }

    let proportional_margin = (pre_margin_cap / 10).max(ADAPTIVE_CAP_MIN_RESPONSE_MARGIN);
    pre_margin_cap.saturating_sub(proportional_margin.min(ADAPTIVE_CAP_RESPONSE_MARGIN))
}

    fn adaptive_elo_multiplier(selected_elo: i32, min_elo: i32, max_elo: i32) -> f64 {
    let normalized = if min_elo == max_elo {
        1.0
    } else {
        ((f64::from(selected_elo) - f64::from(min_elo))
            / (f64::from(max_elo) - f64::from(min_elo)))
        .clamp(0.0, 1.0)
    };

    0.5 + 0.5 * normalized
}

/// FIDE-style chess clock: remaining time per side plus the running side.
///
/// Pure state — the caller owns time measurement and passes the elapsed
/// [`Duration`] to [`Clock::tick`]; there is no `Instant`/`SystemTime` in
/// here on purpose. All arithmetic saturates at zero, so a fallen flag
/// stays fallen no matter how often the clock keeps ticking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    /// Control the game was started with (needed for the UCI `winc`/`binc`
    /// values and the PGN headers).
    tc: TimeControl,
    /// Side whose clock is running — White from game start (FIDE).
    active: Color,
    /// Remaining time for White; zero means flag.
    white: Duration,
    /// Remaining time for Black; zero means flag.
    black: Duration,
}

impl Clock {
    /// Fresh clock: both sides at the full base time, White's clock
    /// running (FIDE: White's clock starts at game start).
    #[must_use]
    pub fn new(tc: TimeControl) -> Clock {
        Clock {
            tc,
            active: Color::White,
            white: tc.initial_time(),
            black: tc.initial_time(),
        }
    }

    /// Time control this clock runs under.
    #[must_use]
    pub fn time_control(&self) -> TimeControl {
        self.tc
    }

    /// Side whose clock is currently running.
    #[must_use]
    pub fn active(&self) -> Color {
        self.active
    }

    /// Remaining time for `color`.
    #[must_use]
    pub fn remaining(&self, color: Color) -> Duration {
        match color {
            Color::White => self.white,
            Color::Black => self.black,
        }
    }

    /// Advances time by `elapsed` (measured by the caller): only the
    /// active side's clock is reduced, saturating at zero. Ticking an
    /// already-flagged clock is a harmless no-op.
    pub fn tick(&mut self, elapsed: Duration) {
        let left = self.remaining(self.active).saturating_sub(elapsed);
        *self.remaining_mut(self.active) = left;
    }

    /// Records that `color` completed a move (Fischer): the mover's clock
    /// gains the increment, and the opponent's clock becomes the running
    /// one.
    ///
    /// Intentionally unguarded by game-over checks — deciding whether a
    /// game continues after a flag is the state machine's job, not the
    /// clock's, so callers simply stop calling this once the game ended.
    pub fn on_move_completed(&mut self, color: Color) {
        let gained = self.remaining(color).saturating_add(self.tc.increment());
        *self.remaining_mut(color) = gained;
        self.active = color.other();
    }

    /// `color` has run out of time. A [`Duration`] cannot go negative, so
    /// "remaining <= 0" is exactly "remaining == 0".
    #[must_use]
    pub fn flag(&self, color: Color) -> bool {
        self.remaining(color).is_zero()
    }

    fn remaining_mut(&mut self, color: Color) -> &mut Duration {
        match color {
            Color::White => &mut self.white,
            Color::Black => &mut self.black,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        adaptive_cap_with_response_margin, adaptive_elo_multiplier, adaptive_time_budget,
        adaptive_time_cap, opening_book_depth, BookDepth, ADAPTIVE_CAP_RESPONSE_MARGIN,
        ADAPTIVE_CAP_SAFETY_RESERVE, Clock, SpeedGroup, TimeControl,
    };
    use shakmaty::Color;
    use std::time::Duration;

    // --- TimeControl: the closed four-variant set ---

    #[test]
    fn presets_have_their_expected_speed_groups_and_clock_values() {
        // Arrange — the complete closed set with its documented numbers.
        let offered = [
            (TimeControl::Blitz3Plus2, SpeedGroup::Blitz, 180, 2),
            (TimeControl::Blitz5Plus3, SpeedGroup::Blitz, 300, 3),
            (TimeControl::Rapid10Plus5, SpeedGroup::Rapid, 600, 5),
            (TimeControl::Rapid15Plus10, SpeedGroup::Rapid, 900, 10),
        ];

        // Act / Assert — exactly these four presets and their values.
        for (tc, group, base_secs, inc_secs) in offered {
            assert_eq!(tc.speed_group(), group);
            assert_eq!(tc.base_secs(), base_secs);
            assert_eq!(tc.inc_secs(), inc_secs);
        }
        assert_eq!(TimeControl::ALL, offered.map(|(tc, _, _, _)| tc));
        assert_eq!(TimeControl::ALL.len(), 4);
    }

    #[test]
    fn initial_time_and_increment_durations_match_the_second_counts() {
        for tc in TimeControl::ALL {
            // Act / Assert — the Duration accessors mirror the seconds.
            assert_eq!(tc.initial_time(), Duration::from_secs(tc.base_secs()));
            assert_eq!(tc.increment(), Duration::from_secs(tc.inc_secs()));
        }
    }

    #[test]
    fn key_is_the_stable_seconds_plus_increment_string() {
        // Act / Assert — persistence keys never change format.
        assert_eq!(TimeControl::Blitz3Plus2.key(), "180+2");
        assert_eq!(TimeControl::Blitz5Plus3.key(), "300+3");
        assert_eq!(TimeControl::Rapid10Plus5.key(), "600+5");
        assert_eq!(TimeControl::Rapid15Plus10.key(), "900+10");
    }

    #[test]
    fn label_is_the_short_minutes_plus_increment_string() {
        // Act / Assert — the human-facing labels (also the GuzGanTC tag).
        assert_eq!(TimeControl::Blitz3Plus2.label(), "3+2");
        assert_eq!(TimeControl::Blitz5Plus3.label(), "5+3");
        assert_eq!(TimeControl::Rapid10Plus5.label(), "10+5");
        assert_eq!(TimeControl::Rapid15Plus10.label(), "15+10");
    }

    #[test]
    fn pgn_time_control_uses_the_pgn_seconds_format() {
        // Act / Assert — PGN TimeControl header values.
        assert_eq!(TimeControl::Blitz3Plus2.pgn_time_control(), "180+2");
        assert_eq!(TimeControl::Blitz5Plus3.pgn_time_control(), "300+3");
        assert_eq!(TimeControl::Rapid10Plus5.pgn_time_control(), "600+5");
        assert_eq!(TimeControl::Rapid15Plus10.pgn_time_control(), "900+10");
    }

    #[test]
    fn from_key_round_trips_every_control() {
        for tc in TimeControl::ALL {
            // Act / Assert — key() output parses back to the same control.
            assert_eq!(TimeControl::from_key(tc.key()), Some(tc));
        }
    }

    #[test]
    fn from_key_rejects_unknown_keys() {
        // Arrange — controls GuzGan does not offer, plus garbage.
        let unknown = ["1+0", "20+10", "180+1", "3+2", ""];

        // Act / Assert — the closed set stays closed at the boundary.
        for key in unknown {
            assert_eq!(TimeControl::from_key(key), None);
        }
    }

    // --- Clock: initial state ---

    #[test]
    fn new_clock_starts_both_sides_at_base_time_with_white_running() {
        for tc in TimeControl::ALL {
            // Act
            let clock = Clock::new(tc);

            // Assert — FIDE: White's clock runs from game start.
            assert_eq!(clock.active(), Color::White);
            assert_eq!(clock.remaining(Color::White), tc.initial_time());
            assert_eq!(clock.remaining(Color::Black), tc.initial_time());
            assert!(!clock.flag(Color::White));
            assert!(!clock.flag(Color::Black));
        }
    }

    #[test]
    fn time_control_reports_the_control_the_clock_was_started_with() {
        // Arrange
        let clock = Clock::new(TimeControl::Rapid10Plus5);

        // Act / Assert
        assert_eq!(clock.time_control(), TimeControl::Rapid10Plus5);
    }

    // --- Clock: ticking ---

    #[test]
    fn tick_reduces_only_the_active_side() {
        // Arrange
        let mut clock = Clock::new(TimeControl::Blitz3Plus2);

        // Act — 5 seconds pass while White is thinking.
        clock.tick(Duration::from_secs(5));

        // Assert
        assert_eq!(clock.remaining(Color::White), Duration::from_secs(175));
        assert_eq!(clock.remaining(Color::Black), Duration::from_secs(180));
    }

    #[test]
    fn tick_accumulates_across_multiple_deltas() {
        // Arrange
        let mut clock = Clock::new(TimeControl::Blitz5Plus3);

        // Act — frame-granular deltas: 1s + 2s + 500ms.
        clock.tick(Duration::from_secs(1));
        clock.tick(Duration::from_secs(2));
        clock.tick(Duration::from_millis(500));

        // Assert — 3.5s total came off White's clock, sub-second exact.
        let expected = Duration::from_secs(300) - Duration::from_millis(3_500);
        assert_eq!(clock.remaining(Color::White), expected);
        assert_eq!(clock.remaining(Color::Black), Duration::from_secs(300));
    }

    #[test]
    fn tick_with_zero_elapsed_changes_nothing() {
        // Arrange
        let mut clock = Clock::new(TimeControl::Blitz5Plus3);

        // Act
        clock.tick(Duration::ZERO);

        // Assert
        assert_eq!(clock.remaining(Color::White), Duration::from_secs(300));
        assert_eq!(clock.remaining(Color::Black), Duration::from_secs(300));
    }

    #[test]
    fn tick_after_a_side_switch_decrements_the_new_active_side() {
        // Arrange — White moved, so Black is on the clock.
        let mut clock = Clock::new(TimeControl::Blitz3Plus2);
        clock.on_move_completed(Color::White);

        // Act — 4 seconds pass while Black is thinking.
        clock.tick(Duration::from_secs(4));

        // Assert — Black paid the time; White kept base + increment.
        assert_eq!(clock.remaining(Color::Black), Duration::from_secs(176));
        assert_eq!(clock.remaining(Color::White), Duration::from_secs(182));
    }

    // --- Clock: Fischer increment + side switching ---

    #[test]
    fn on_move_completed_adds_increment_to_the_mover_only() {
        // Arrange
        let mut clock = Clock::new(TimeControl::Blitz3Plus2);

        // Act — White completes the first move.
        clock.on_move_completed(Color::White);

        // Assert — 180 + 2 for White, Black untouched.
        assert_eq!(clock.remaining(Color::White), Duration::from_secs(182));
        assert_eq!(clock.remaining(Color::Black), Duration::from_secs(180));
    }

    #[test]
    fn on_move_completed_switches_the_running_side_to_the_opponent() {
        // Arrange
        let mut clock = Clock::new(TimeControl::Rapid10Plus5);
        assert_eq!(clock.active(), Color::White);

        // Act — White moves, then Black moves.
        clock.on_move_completed(Color::White);
        // Assert — Black's clock runs after White's move.
        assert_eq!(clock.active(), Color::Black);

        // Act — Black answers.
        clock.on_move_completed(Color::Black);
        // Assert — White's clock runs again.
        assert_eq!(clock.active(), Color::White);
    }

    #[test]
    fn on_move_completed_gives_the_increment_to_both_sides() {
        // Arrange
        let mut clock = Clock::new(TimeControl::Blitz5Plus3);

        // Act — a full move pair: White, then Black.
        clock.on_move_completed(Color::White);
        clock.on_move_completed(Color::Black);

        // Assert — both clocks gained the 3s increment.
        assert_eq!(clock.remaining(Color::White), Duration::from_secs(303));
        assert_eq!(clock.remaining(Color::Black), Duration::from_secs(303));
    }

    // --- Clock: flag detection ---

    #[test]
    fn flag_falls_at_exactly_zero() {
        // Arrange
        let mut clock = Clock::new(TimeControl::Blitz3Plus2);
        assert!(!clock.flag(Color::White));

        // Act — the whole base time elapses in one tick.
        clock.tick(Duration::from_secs(180));

        // Assert — White flagged at exactly zero, opponent unaffected.
        assert_eq!(clock.remaining(Color::White), Duration::ZERO);
        assert!(clock.flag(Color::White));
        assert!(!clock.flag(Color::Black));
    }

    #[test]
    fn flag_falls_after_burned_time_exceeds_base_plus_increment() {
        // Arrange — realistic play: White burns 120s of a 5+3 clock and
        // moves (300 - 120 + 3 = 183s left).
        let mut clock = Clock::new(TimeControl::Blitz5Plus3);
        clock.tick(Duration::from_secs(120));
        clock.on_move_completed(Color::White);
        assert_eq!(clock.remaining(Color::White), Duration::from_secs(183));

        // Act — Black burns exactly its whole base time.
        clock.tick(Duration::from_secs(300));

        // Assert — Black flagged, White did not.
        assert!(clock.flag(Color::Black));
        assert!(!clock.flag(Color::White));
    }

    #[test]
    fn tick_beyond_zero_saturates_instead_of_going_negative() {
        // Arrange — White already flagged.
        let mut clock = Clock::new(TimeControl::Blitz3Plus2);
        clock.tick(Duration::from_secs(180));
        assert!(clock.flag(Color::White));

        // Act — far more time elapses.
        clock.tick(Duration::from_secs(9_999));

        // Assert — remaining stays pinned at zero, flag still set.
        assert_eq!(clock.remaining(Color::White), Duration::ZERO);
        assert!(clock.flag(Color::White));
        assert_eq!(clock.remaining(Color::Black), Duration::from_secs(180));
    }

    // --- Adaptive engine search cap ---

    #[test]
    fn adaptive_budget_obeys_each_control_ceiling() {
        let ceilings = [
            (TimeControl::Blitz3Plus2, 5),
            (TimeControl::Blitz5Plus3, 8),
            (TimeControl::Rapid10Plus5, 12),
            (TimeControl::Rapid15Plus10, 15),
        ];

        for (time_control, ceiling_secs) in ceilings {
            let budget = adaptive_time_budget(time_control, time_control.initial_time());
            assert_eq!(budget, Duration::from_secs(ceiling_secs));
            assert!(budget <= Duration::from_secs(ceiling_secs));
        }
    }

    #[test]
    fn elo_multiplier_scales_minimum_midpoint_maximum_and_equal_bounds() {
        assert_eq!(adaptive_elo_multiplier(1_000, 1_000, 2_000), 0.5);
        assert_eq!(adaptive_elo_multiplier(1_500, 1_000, 2_000), 0.75);
        assert_eq!(adaptive_elo_multiplier(2_000, 1_000, 2_000), 1.0);
        assert_eq!(adaptive_elo_multiplier(1_500, 1_500, 1_500), 1.0);
    }

    #[test]
    fn opening_book_elo_bands_change_at_each_equal_width_boundary() {
        let expected = [
            (1_000, BookDepth::Plies(4)),
            (1_099, BookDepth::Plies(4)),
            (1_100, BookDepth::Plies(6)),
            (1_199, BookDepth::Plies(6)),
            (1_200, BookDepth::Plies(10)),
            (1_299, BookDepth::Plies(10)),
            (1_300, BookDepth::Plies(14)),
            (1_399, BookDepth::Plies(14)),
            (1_400, BookDepth::Plies(18)),
            (1_499, BookDepth::Plies(18)),
            (1_500, BookDepth::Plies(24)),
            (1_599, BookDepth::Plies(24)),
            (1_600, BookDepth::Unlimited),
            (1_700, BookDepth::Unlimited),
        ];

        for (elo, expected_depth) in expected {
            assert_eq!(opening_book_depth(elo, 1_000, 1_700), expected_depth, "{elo}");
        }
    }

    #[test]
    fn opening_book_depth_clamps_elo_and_handles_degenerate_or_reversed_bounds() {
        assert_eq!(
            opening_book_depth(500, 1_000, 1_700),
            BookDepth::Plies(4)
        );
        assert_eq!(opening_book_depth(2_000, 1_000, 1_700), BookDepth::Unlimited);

        // With no Elo span, the selected value clamps to the exact maximum.
        assert_eq!(opening_book_depth(1_000, 1_500, 1_500), BookDepth::Unlimited);

        // A reversed declaration has no usable bands; fail conservatively.
        for selected in [500, 1_500, 2_500] {
            assert_eq!(
                opening_book_depth(selected, 2_000, 1_000),
                BookDepth::Plies(4)
            );
        }
    }

    #[test]
    fn opening_book_depth_uses_plies_from_game_start_not_engine_turns() {
        let depth = BookDepth::Plies(4);

        // The cap is an absolute ply count from the initial position,
        // regardless of which side is the engine or when it next moves.
        assert!(depth.allows_move_at_ply(0));
        assert!(depth.allows_move_at_ply(1));
        assert!(depth.allows_move_at_ply(2));
        assert!(depth.allows_move_at_ply(3));
        assert!(!depth.allows_move_at_ply(4));
        assert!(BookDepth::Unlimited.allows_move_at_ply(usize::MAX));
    }

    #[test]
    fn adaptive_cap_applies_elo_multiplier_to_the_budget() {
        let remaining = Duration::from_secs(180);

        assert_eq!(
            adaptive_time_cap(TimeControl::Blitz3Plus2, remaining, 1_000, 1_000, 2_000),
            Duration::from_millis(2_400)
        );
        assert_eq!(
            adaptive_time_cap(TimeControl::Blitz3Plus2, remaining, 1_500, 1_000, 2_000),
            Duration::from_millis(3_650)
        );
        assert_eq!(
            adaptive_time_cap(TimeControl::Blitz3Plus2, remaining, 2_000, 1_000, 2_000),
            Duration::from_millis(4_900)
        );
        assert_eq!(
            adaptive_time_cap(TimeControl::Blitz3Plus2, remaining, 1_500, 1_500, 1_500),
            Duration::from_millis(4_900)
        );
    }

    #[test]
    fn response_margin_is_bounded_proportional_and_zero_safe() {
        assert_eq!(
            adaptive_cap_with_response_margin(Duration::from_secs(5)),
            Duration::from_millis(4_900)
        );
        assert_eq!(
            adaptive_cap_with_response_margin(Duration::from_millis(50)),
            Duration::from_millis(45)
        );
        assert_eq!(
            adaptive_cap_with_response_margin(Duration::from_millis(5)),
            Duration::from_millis(4)
        );
        assert_eq!(
            adaptive_cap_with_response_margin(Duration::ZERO),
            Duration::ZERO
        );
        assert_eq!(ADAPTIVE_CAP_RESPONSE_MARGIN, Duration::from_millis(100));
    }

    #[test]
    fn adaptive_cap_clamps_selected_elo_outside_declared_bounds() {
        assert_eq!(adaptive_elo_multiplier(500, 1_000, 2_000), 0.5);
        assert_eq!(adaptive_elo_multiplier(2_500, 1_000, 2_000), 1.0);
    }

    #[test]
    fn low_clock_reduces_the_budget_for_every_control() {
        for time_control in TimeControl::ALL {
            let healthy = adaptive_time_budget(time_control, Duration::from_secs(30));
            let low = adaptive_time_budget(time_control, Duration::from_secs(10));
            let critical = adaptive_time_budget(time_control, Duration::from_secs(5));

            assert!(
                healthy > low,
                "{}: {healthy:?} must exceed {low:?}",
                time_control.label()
            );
            assert!(
                low > critical,
                "{}: {low:?} must exceed {critical:?}",
                time_control.label()
            );
        }
    }

    #[test]
    fn low_clock_budget_retains_a_scaled_safety_reserve_for_every_control() {
        for remaining in [Duration::from_secs(2), Duration::from_millis(100)] {
            for time_control in TimeControl::ALL {
                let budget = adaptive_time_budget(time_control, remaining);
                let reserve = ADAPTIVE_CAP_SAFETY_RESERVE.min(remaining / 10);

                assert!(budget > Duration::ZERO, "{}", time_control.label());
                assert!(
                    remaining.saturating_sub(budget) >= reserve,
                    "{}: {budget:?} must retain {reserve:?}",
                    time_control.label()
                );
            }
        }
    }

    #[test]
    fn adaptive_budget_uses_remaining_clock_plus_twenty_increments_over_thirty_moves() {
        let remaining = Duration::from_secs(20);

        for time_control in TimeControl::ALL {
            let budget = adaptive_time_budget(time_control, remaining);
            let clock_budget =
                remaining.saturating_add(time_control.increment().saturating_mul(20)) / 30;
            let ceiling = Duration::from_secs(match time_control {
                TimeControl::Blitz3Plus2 => 5,
                TimeControl::Blitz5Plus3 => 8,
                TimeControl::Rapid10Plus5 => 12,
                TimeControl::Rapid15Plus10 => 15,
            });
            let reserve = ADAPTIVE_CAP_SAFETY_RESERVE.min(remaining / 10);
            assert_eq!(
                budget,
                clock_budget
                    .min(ceiling)
                    .min(remaining.saturating_sub(reserve)),
                "{}",
                time_control.label()
            );
        }
    }
}
