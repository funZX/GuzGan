//! Shared native/browser app-flow orchestration.
//!
//! The native window and the browser canvas have different chrome and engine
//! transports, but the flow around the shared game core is identical: apply
//! engine-ready rating bounds and personality declarations, derive the
//! start request from the setup form and config, dispatch engine events into
//! the live session, hand a finished game to review, and route popup clicks
//! and review keyboard shortcuts. Those decisions live here once.

use shakmaty::Color;

use crate::clock::TimeControl;
use crate::config::Config;
use crate::engine::{EngineEvent, OptionDecl};
use crate::rodent::PersonalitySelection;
use crate::ui_flow::{
    Flow, Overlay, PlayableSession, ReviewState, Screen, SetupState, review_key_action,
};
use crate::ui_widgets::PopupClick;

/// User-selected values that determine a new game's setup and policy.
pub struct GameStartOptions {
    pub tc: TimeControl,
    pub player_color: Color,
    /// FIDE Elo to send as `UCI_Elo` (clamped into the engine's declared
    /// bounds at start).
    pub max_elo: i64,
    /// Slider-selected Glicko-2 strength for the post-game rating update
    /// and opening-book depth.
    pub selected_glicko: i64,
    pub player_name: String,
    pub adaptive_engine_time_cap: bool,
}

impl GameStartOptions {
    /// Derive the start request from the setup form and loaded config.
    pub fn from_setup(setup: &SetupState, config: &Config) -> Self {
        Self {
            tc: setup.tc,
            player_color: setup.player_color,
            max_elo: setup.selected_fide_elo(),
            selected_glicko: setup.selected_glicko,
            player_name: config.player_name.clone(),
            adaptive_engine_time_cap: config.adaptive_engine_time_cap,
        }
    }
}

/// The configured `Personality` engine option, if present.
pub fn configured_personality(config: &Config) -> Option<&str> {
    config
        .engine_options
        .iter()
        .find(|option| option.name.eq_ignore_ascii_case("Personality"))
        .map(|option| option.value.as_str())
}

/// Build session-only personality picker state for an engine handshake.
pub fn engine_personality_selection(
    declaration: Option<&OptionDecl>,
    config: Option<&Config>,
) -> PersonalitySelection {
    PersonalitySelection::new(declaration, config.and_then(configured_personality))
}

/// The active session personality, if the engine supports the picker.
pub fn committed_personality(selection: Option<&PersonalitySelection>) -> Option<&'static str> {
    selection.and_then(PersonalitySelection::committed)
}

/// Feed one engine event into the live session, returning whether the engine
/// moved and the caller should play the move click.
pub fn dispatch_engine_event<S: PlayableSession>(flow: &mut Flow<S>, event: EngineEvent) -> bool {
    let Some(session) = flow.playing_session_mut() else {
        return false;
    };
    let is_game_event = matches!(
        &event,
        EngineEvent::BestMove { .. } | EngineEvent::Score { .. }
    );
    is_game_event && session.on_engine_event(event)
}

/// Remove a finished game from the flow and snapshot its review state.
/// Returns `None` while no finished game is showing.
pub fn take_finished_game<S: PlayableSession>(flow: &mut Flow<S>) -> Option<(S, ReviewState)> {
    let ended = matches!(
        &flow.screen,
        Screen::Playing(session) if session.outcome().is_some()
    );
    if !ended {
        return None;
    }
    let screen = std::mem::replace(&mut flow.screen, Screen::Start);
    let session = match screen {
        Screen::Playing(session) if session.outcome().is_some() => *session,
        other => {
            flow.screen = other;
            return None;
        }
    };
    let review = ReviewState::from_session(&session);
    Some((session, review))
}

/// Apply Left/Right review navigation keys when the review screen is
/// unobstructed. Returns `true` when an action was applied.
pub fn apply_review_key<S: PlayableSession>(
    flow: &mut Flow<S>,
    left_pressed: bool,
    right_pressed: bool,
) -> bool {
    if matches!(flow.overlay, Overlay::None)
        && matches!(flow.screen, Screen::Review(_))
        && let Some(action) = review_key_action(left_pressed, right_pressed)
    {
        flow.apply_toolbar(action);
        true
    } else {
        false
    }
}

/// Apply one popup click to the flow and personality picker. Returns `true`
/// when the caller should start the game (the Play button).
pub fn dispatch_popup_click<S: PlayableSession>(
    click: PopupClick,
    flow: &mut Flow<S>,
    personality: Option<&mut PersonalitySelection>,
) -> bool {
    match click {
        PopupClick::None => {}
        PopupClick::Cancel => flow.cancel_setup(),
        PopupClick::Play => return true,
        PopupClick::Ok => flow.dismiss_result(),
        PopupClick::PersonalityCancel => {
            if let Some(selection) = personality {
                selection.cancel();
            }
            flow.dismiss_personality();
        }
        PopupClick::PersonalityOk => {
            if let Some(selection) = personality {
                selection.commit();
            }
            flow.dismiss_personality();
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use crate::board::Orientation;
    use crate::config::EngineOption;
    use crate::engine::{OptionDecl, OptionType};
    use crate::game::{GameOutcome, GameState};
    use crate::session_core::{GameFlowCore, SessionSetup};
    use crate::ui_flow::{
        FALLBACK_ELO_BOUNDS, Flow, Overlay, ResultPopup, ReviewState, Screen, glicko_slider_bounds,
    };
    use crate::ui_widgets::PopupClick;

    fn core_session(player_color: Color) -> GameFlowCore {
        GameFlowCore::new(SessionSetup {
            game: GameState::new(),
            tc: TimeControl::Blitz3Plus2,
            player_color,
            max_elo: 1500,
            selected_glicko: 1500,
            elo_bounds: FALLBACK_ELO_BOUNDS,
            adaptive_engine_time_cap: false,
            player_name: "Player".to_owned(),
            engine_name: "Engine".to_owned(),
        })
    }

    fn core_flow(player_color: Color) -> Flow<GameFlowCore> {
        let mut flow = Flow::new(FALLBACK_ELO_BOUNDS);
        flow.screen = Screen::Playing(Box::new(core_session(player_color)));
        flow
    }

    fn personality_declaration() -> OptionDecl {
        OptionDecl {
            name: "Personality".to_owned(),
            option_type: OptionType::Combo,
            default: Some("Amanda".to_owned()),
            min: None,
            max: None,
            vars: ["Amanda", "Balanced"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
        }
    }

    #[test]
    fn game_start_options_follow_the_setup_form_and_config() {
        let mut config = crate::config::default_config();
        config.player_name = "Tester".to_owned();
        config.adaptive_engine_time_cap = false;
        let mut setup = SetupState {
            tc: TimeControl::Rapid10Plus5,
            player_color: Color::Black,
            selected_glicko: 4000,
            elo_bounds: (1320, 2000),
            error: None,
            starting: false,
        };

        let options = GameStartOptions::from_setup(&setup, &config);

        assert_eq!(options.tc, TimeControl::Rapid10Plus5);
        assert_eq!(options.player_color, Color::Black);
        assert_eq!(options.selected_glicko, 4000);
        assert_eq!(options.max_elo, 2000, "fide elo clamps into bounds");
        assert_eq!(options.player_name, "Tester");
        assert!(!options.adaptive_engine_time_cap);

        setup.apply_engine_bounds((1320, 2800));
        assert_eq!(setup.elo_bounds, (1320, 2800));
        assert_eq!(
            setup.selected_glicko,
            glicko_slider_bounds((1320, 2800)).1,
            "engine-ready bounds clamp the slider"
        );
    }

    #[test]
    fn apply_engine_bounds_clamps_the_slider_into_the_new_range() {
        let mut setup = SetupState {
            tc: TimeControl::Blitz3Plus2,
            player_color: Color::White,
            selected_glicko: 3190,
            elo_bounds: FALLBACK_ELO_BOUNDS,
            error: None,
            starting: false,
        };

        setup.apply_engine_bounds((1320, 2000));

        assert_eq!(setup.elo_bounds, (1320, 2000));
        assert_eq!(setup.selected_glicko, glicko_slider_bounds((1320, 2000)).1);
    }

    #[test]
    fn personality_helpers_honor_the_configured_and_committed_profile() {
        let mut config = crate::config::default_config();
        config.engine_options.push(EngineOption {
            name: "personality".to_owned(),
            value: "Balanced".to_owned(),
        });
        let declaration = personality_declaration();

        assert_eq!(configured_personality(&config), Some("Balanced"));
        let mut selection = engine_personality_selection(Some(&declaration), Some(&config));
        assert_eq!(committed_personality(Some(&selection)), Some("Balanced"));
        assert_eq!(committed_personality(None), None);

        selection.select("Amanda");
        assert_eq!(committed_personality(Some(&selection)), Some("Balanced"));
        selection.commit();
        assert_eq!(committed_personality(Some(&selection)), Some("Amanda"));
    }

    #[test]
    fn dispatch_engine_event_routes_scores_and_moves_only_when_live() {
        let mut flow = core_flow(Color::Black);

        assert!(!dispatch_engine_event(
            &mut flow,
            EngineEvent::Score { cp: 12, mate: None },
        ));
        assert!(
            flow.playing_session_mut()
                .expect("playing")
                .standing_score
                .is_some()
        );

        assert!(dispatch_engine_event(
            &mut flow,
            EngineEvent::BestMove {
                uci: "e2e4".to_owned(),
                elapsed: Duration::ZERO,
            },
        ));
        assert_eq!(
            flow.playing_session_mut()
                .expect("playing")
                .game
                .uci_history(),
            ["e2e4".to_owned()]
        );
        assert!(!dispatch_engine_event(&mut flow, EngineEvent::ReadyOk));
    }

    #[test]
    fn dispatch_engine_event_ignores_non_game_events() {
        let mut flow = core_flow(Color::White);

        assert!(!dispatch_engine_event(
            &mut flow,
            EngineEvent::IdName("x".to_owned())
        ));
        assert!(!dispatch_engine_event(&mut flow, EngineEvent::ReadyOk));
        assert!(
            flow.playing_session_mut()
                .expect("playing")
                .game
                .uci_history()
                .is_empty()
        );
    }

    #[test]
    fn take_finished_game_leaves_live_games_and_snapshots_finished_reviews() {
        let mut live = core_flow(Color::White);
        assert!(take_finished_game(&mut live).is_none());
        assert!(matches!(live.screen, Screen::Playing(_)));

        live.playing_session_mut().expect("playing").resign();
        let (session, review) = take_finished_game(&mut live).expect("finished game is taken");

        assert_eq!(
            session.outcome,
            Some(GameOutcome::resignation(Color::White))
        );
        assert!(matches!(live.screen, Screen::Start));
        assert_eq!(review.orientation, Orientation::White);
        assert_eq!(review.view_ply, 0);
    }

    #[test]
    fn apply_review_key_steps_review_only_without_an_overlay() {
        let mut game = GameState::new();
        game.apply_uci("e2e4").expect("legal move");
        game.apply_uci("e7e5").expect("legal move");
        let mut flow = core_flow(Color::White);
        flow.screen = Screen::Review(Box::new(ReviewState {
            game,
            view_ply: 2,
            orientation: Orientation::White,
        }));

        assert!(!apply_review_key(&mut flow, false, false));
        assert!(apply_review_key(&mut flow, true, false));
        let Screen::Review(review) = &flow.screen else {
            panic!("still on review");
        };
        assert_eq!(review.view_ply, 1);

        flow.overlay = Overlay::Setup;
        assert!(!apply_review_key(&mut flow, false, true));
        let Screen::Review(review) = &flow.screen else {
            panic!("still on review");
        };
        assert_eq!(review.view_ply, 1, "modal overlay blocks navigation");
    }

    #[test]
    fn dispatch_popup_click_routes_setup_result_and_personality_actions() {
        let declaration = personality_declaration();
        let mut selection = engine_personality_selection(Some(&declaration), None);
        let mut flow = core_flow(Color::White);

        flow.overlay = Overlay::Setup;
        assert!(dispatch_popup_click(PopupClick::Play, &mut flow, None));
        assert!(
            matches!(flow.overlay, Overlay::Setup),
            "Play leaves setup open"
        );
        assert!(!dispatch_popup_click(PopupClick::Cancel, &mut flow, None));
        assert!(matches!(flow.overlay, Overlay::None));

        flow.overlay = Overlay::Result(ResultPopup {
            outcome: GameOutcome::resignation(Color::White),
            player_color: Color::White,
            persistence_note: None,
        });
        assert!(!dispatch_popup_click(PopupClick::Ok, &mut flow, None));
        assert!(matches!(flow.overlay, Overlay::None));

        flow.overlay = Overlay::Personality;
        selection.select("Balanced");
        assert!(!dispatch_popup_click(
            PopupClick::PersonalityCancel,
            &mut flow,
            Some(&mut selection),
        ));
        assert_eq!(selection.committed(), Some("Amanda"));
        assert!(matches!(flow.overlay, Overlay::None));

        flow.overlay = Overlay::Personality;
        selection.select("Balanced");
        assert!(!dispatch_popup_click(
            PopupClick::PersonalityOk,
            &mut flow,
            Some(&mut selection),
        ));
        assert_eq!(selection.committed(), Some("Balanced"));
        assert!(matches!(flow.overlay, Overlay::None));
    }
}
