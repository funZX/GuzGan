//! Nonblocking UCI lifecycle for the browser Worker transport.
//!
//! The Worker bridge reports readiness and protocol messages through a
//! channel, but browser startup and game setup must never wait synchronously.
//! This client advances one protocol stage at a time from the app's `logic`
//! pass and uses only `try_recv`.

use std::collections::BTreeMap;
use std::sync::mpsc::TryRecvError;
use std::time::Duration;
#[cfg(target_arch = "wasm32")]
use web_time::Instant;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;

use crate::config::EngineOption;

use super::{
    EngineClockTimes, EngineEvent, OptionDecl, OptionType, UciTransport, clamp_elo,
    declared_chess960, declared_elo_bounds, declared_limit_strength, go_command,
    position_command, setoption_line,
};

const STAGE_TIMEOUT: Duration = Duration::from_secs(10);

/// Observable events from the frame-driven Worker client.
#[derive(Debug, Clone, PartialEq)]
pub enum WebClientEvent {
    /// Startup options were applied and the engine passed its initial barrier.
    Ready,
    /// Per-game options were applied and `ucinewgame` passed its barrier.
    GameReady,
    /// Search information or a completed engine reply.
    Engine(EngineEvent),
    /// An asynchronous transport/protocol failure or stage timeout.
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    WaitingForWorker,
    Handshake,
    InitialReady,
    Ready,
    GameReady,
    GameReadyBarrier,
    Searching,
    Stopping,
    Failed,
    Closed,
}

/// UCI protocol lifecycle layered over any target-local transport.
///
/// The generic transport makes transitions deterministic in native tests;
/// the WebAssembly app supplies `WorkerTransport`, which is intentionally
/// `!Send`.
pub struct WebUciClient<T: UciTransport> {
    transport: T,
    stage: Stage,
    deadline: Instant,
    engine_name: Option<String>,
    options: BTreeMap<String, OptionDecl>,
    config_options: Vec<EngineOption>,
    error: Option<String>,
}

impl<T: UciTransport> WebUciClient<T> {
    /// Start waiting for Worker data readiness. `uci` is sent only after
    /// `WorkerDataReady`, never during Worker initialization.
    pub fn new(transport: T, config_options: &[EngineOption]) -> Self {
        Self {
            transport,
            stage: Stage::WaitingForWorker,
            deadline: Instant::now() + STAGE_TIMEOUT,
            engine_name: None,
            options: BTreeMap::new(),
            config_options: config_options.to_vec(),
            error: None,
        }
    }

    /// Whether the initial engine handshake and config barrier completed.
    pub fn is_ready(&self) -> bool {
        matches!(self.stage, Stage::Ready | Stage::GameReady | Stage::Searching | Stage::Stopping)
    }

    /// Whether a configured game is ready for search.
    pub fn game_is_ready(&self) -> bool {
        matches!(self.stage, Stage::GameReady | Stage::Searching | Stage::Stopping)
    }

    /// Whether a new per-game option sequence can be started immediately.
    pub fn can_start_game(&self) -> bool {
        matches!(self.stage, Stage::Ready | Stage::GameReady)
    }

    /// Whether the app should schedule another frame to poll a pending
    /// Worker response or an active search.
    pub fn requires_polling(&self) -> bool {
        matches!(
            self.stage,
            Stage::WaitingForWorker
                | Stage::Handshake
                | Stage::InitialReady
                | Stage::GameReadyBarrier
                | Stage::Searching
                | Stage::Stopping
        )
    }

    /// Engine name collected during the asynchronous UCI handshake.
    pub fn engine_name(&self) -> Option<&str> {
        self.engine_name.as_deref()
    }

    /// UCI option declaration collected during the asynchronous handshake.
    pub fn option_declaration(&self, name: &str) -> Option<&OptionDecl> {
        self.options.get(&name.to_ascii_lowercase())
    }

    /// Declared bounded `UCI_Elo` range, if usable.
    pub fn elo_bounds(&self) -> Option<(i64, i64)> {
        declared_elo_bounds(&self.options)
    }

    /// Any terminal startup/runtime error.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Advance all currently queued Worker events without waiting.
    pub fn poll(&mut self) -> Vec<WebClientEvent> {
        self.poll_at(Instant::now())
    }

    fn poll_at(&mut self, now: Instant) -> Vec<WebClientEvent> {
        let mut output = Vec::new();
        if self.stage == Stage::Failed || self.stage == Stage::Closed {
            return output;
        }
        if now >= self.deadline && self.waiting_for_response() {
            let stage = match self.stage {
                Stage::WaitingForWorker => "Worker data",
                Stage::Handshake => "`uciok`",
                Stage::InitialReady | Stage::GameReadyBarrier => "`readyok`",
                Stage::Stopping => "stopped search",
                _ => "engine response",
            };
            self.fail(format!("timed out waiting for {stage}"));
            output.push(WebClientEvent::Error(self.error.clone().unwrap_or_default()));
            return output;
        }

        loop {
            let event = match self.transport.events().try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.fail("Worker event channel closed unexpectedly".to_owned());
                    output.push(WebClientEvent::Error(self.error.clone().unwrap_or_default()));
                    break;
                }
            };
            match self.handle_event(event, now, &mut output) {
                Ok(()) => {}
                Err(error) => {
                    self.fail(error);
                    output.push(WebClientEvent::Error(self.error.clone().unwrap_or_default()));
                    break;
                }
            }
            if self.stage == Stage::Failed {
                break;
            }
        }
        output
    }

    fn waiting_for_response(&self) -> bool {
        matches!(
            self.stage,
            Stage::WaitingForWorker
                | Stage::Handshake
                | Stage::InitialReady
                | Stage::GameReadyBarrier
                | Stage::Stopping
        )
    }

    fn handle_event(
        &mut self,
        event: EngineEvent,
        now: Instant,
        output: &mut Vec<WebClientEvent>,
    ) -> Result<(), String> {
        match event {
            EngineEvent::WorkerDataReady if self.stage == Stage::WaitingForWorker => {
                self.send("uci")?;
                self.transition(Stage::Handshake, now);
            }
            EngineEvent::IdName(name) if self.stage == Stage::Handshake => {
                self.engine_name = Some(name);
            }
            EngineEvent::Option(option) if self.stage == Stage::Handshake => {
                self.options.insert(option.name.to_ascii_lowercase(), option);
            }
            EngineEvent::UciOk if self.stage == Stage::Handshake => {
                let config_options = self.config_options.clone();
                for option in config_options {
                    if option.name.eq_ignore_ascii_case("Personality")
                        && !valid_personality_value(
                            self.options.get("personality"),
                            &option.value,
                        )
                    {
                        continue;
                    }
                    self.send(&setoption_line(&option.name, &option.value))?;
                }
                self.send("isready")?;
                self.transition(Stage::InitialReady, now);
            }
            EngineEvent::ReadyOk if self.stage == Stage::InitialReady => {
                self.transition(Stage::Ready, now);
                output.push(WebClientEvent::Ready);
            }
            EngineEvent::ReadyOk if self.stage == Stage::GameReadyBarrier => {
                self.transition(Stage::GameReady, now);
                output.push(WebClientEvent::GameReady);
            }
            EngineEvent::BestMove { .. } if self.stage == Stage::Stopping => {
                self.transition(Stage::GameReady, now);
            }
            EngineEvent::BestMove { .. } if self.stage == Stage::Searching => {
                self.transition(Stage::GameReady, now);
                output.push(WebClientEvent::Engine(event));
            }
            EngineEvent::Score { .. } if self.stage == Stage::Searching => {
                output.push(WebClientEvent::Engine(event));
            }
            EngineEvent::TransportError(message) => return Err(message),
            EngineEvent::WorkerFinished => {
                return Err("Rodent Worker exited unexpectedly".to_owned());
            }
            EngineEvent::WorkerStage(_)
            | EngineEvent::WorkerDataReady
            | EngineEvent::IdName(_)
            | EngineEvent::Option(_)
            | EngineEvent::UciOk
            | EngineEvent::ReadyOk
            | EngineEvent::Score { .. }
            | EngineEvent::BestMove { .. } => {}
        }
        Ok(())
    }

    /// Apply strength/variant settings and complete the async game barrier.
    /// The returned Elo is exactly the clamped value sent to the engine.
    pub fn start_game(
        &mut self,
        requested_elo: i64,
        chess960: bool,
        personality: Option<&str>,
    ) -> Result<i64, String> {
        if !self.can_start_game() {
            return Err("the engine is not ready to start a game".to_owned());
        }
        let Some(limit_strength) = declared_limit_strength(&self.options) else {
            return Err(self.strength_error());
        };
        let limit_strength_name = limit_strength.name.clone();
        let Some((min_elo, max_elo)) = self.elo_bounds() else {
            return Err(self.strength_error());
        };
        if chess960 && declared_chess960(&self.options).is_none() {
            let name = self.engine_name.as_deref().unwrap_or("the engine");
            return Err(format!(
                "{name} does not support Chess960: its `uci` handshake did not declare \
                 `UCI_Chess960` as a check option"
            ));
        }
        let selected_elo = clamp_elo(requested_elo, min_elo, max_elo);
        if declared_chess960(&self.options).is_some() {
            self.send(&setoption_line(
                "UCI_Chess960",
                if chess960 { "true" } else { "false" },
            ))?;
        }
        self.send(&setoption_line("UCI_Elo", &selected_elo.to_string()))?;
        self.send(&setoption_line(&limit_strength_name, "true"))?;
        if let Some(personality) = personality
            && valid_personality_value(self.options.get("personality"), personality)
        {
            self.send(&setoption_line("Personality", personality))?;
        }
        self.send("ucinewgame")?;
        self.send("isready")?;
        self.transition(Stage::GameReadyBarrier, Instant::now());
        Ok(selected_elo)
    }

    /// Send position and clock-managed search commands from an idle game.
    pub fn search(
        &mut self,
        initial_fen: Option<&str>,
        uci_moves: &[&str],
        times: EngineClockTimes,
        movetime: Option<Duration>,
        allow_own_book: bool,
    ) -> Result<(), String> {
        if self.stage != Stage::GameReady {
            return Err("the engine is not idle for a new search".to_owned());
        }
        if self
            .options
            .get("ownbook")
            .is_some_and(|option| option.option_type == OptionType::Check)
        {
            self.send(&setoption_line(
                "OwnBook",
                if allow_own_book { "true" } else { "false" },
            ))?;
        }
        self.send(&position_command(initial_fen, uci_moves))?;
        self.send(&go_command(
            times.white_ms,
            times.black_ms,
            times.white_increment_ms,
            times.black_increment_ms,
            movetime,
        ))?;
        self.transition(Stage::Searching, Instant::now());
        Ok(())
    }

    /// Cancel an active search without blocking; the matching `bestmove`
    /// ends the stopping stage and is deliberately not applied to the game.
    pub fn stop_search(&mut self) -> Result<(), String> {
        if self.stage != Stage::Searching {
            return Ok(());
        }
        self.send("stop")?;
        self.transition(Stage::Stopping, Instant::now());
        Ok(())
    }

    /// Send quit if possible and immediately release the backend.
    pub fn shutdown(&mut self) {
        if !matches!(self.stage, Stage::Closed | Stage::Failed) {
            let _ = self.send("quit");
            self.stage = Stage::Closed;
        }
        self.transport.shutdown();
    }

    fn strength_error(&self) -> String {
        let mut missing = Vec::new();
        if declared_limit_strength(&self.options).is_none() {
            missing.push("`UCI_LimitStrength` (type check)");
        }
        if self.elo_bounds().is_none() {
            missing.push("`UCI_Elo` (type spin with declared min and max)");
        }
        format!(
            "{} does not support strength limiting: its `uci` handshake declared no {}. \
             GuzGan refuses to start rated games without both options",
            self.engine_name.as_deref().unwrap_or("the engine"),
            missing.join(" and ")
        )
    }

    fn send(&mut self, command: &str) -> Result<(), String> {
        self.transport
            .send(command)
            .map_err(|error| format!("could not send `{command}` to Rodent: {error}"))
    }

    fn transition(&mut self, stage: Stage, now: Instant) {
        self.stage = stage;
        self.deadline = now + STAGE_TIMEOUT;
    }

    fn fail(&mut self, error: String) {
        self.error = Some(error);
        self.stage = Stage::Failed;
        self.transport.shutdown();
    }
}

fn valid_personality_value(declaration: Option<&OptionDecl>, value: &str) -> bool {
    declaration.is_some_and(|declaration| {
        declaration.name.eq_ignore_ascii_case("Personality")
            && declaration.option_type == OptionType::Combo
            && declaration.vars.iter().any(|choice| choice == value)
    })
}

impl<T: UciTransport> Drop for WebUciClient<T> {
    fn drop(&mut self) {
        self.transport.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{Arc, Mutex};

    struct MockTransport {
        events: Receiver<EngineEvent>,
        commands: Arc<Mutex<Vec<String>>>,
        stopped: Arc<Mutex<bool>>,
    }

    struct MockClient {
        client: WebUciClient<MockTransport>,
        sender: Sender<EngineEvent>,
        commands: Arc<Mutex<Vec<String>>>,
        stopped: Arc<Mutex<bool>>,
    }

    impl UciTransport for MockTransport {
        fn send(&mut self, command: &str) -> io::Result<()> {
            self.commands.lock().unwrap().push(command.to_owned());
            Ok(())
        }

        fn events(&self) -> &Receiver<EngineEvent> {
            &self.events
        }

        fn shutdown(&mut self) {
            *self.stopped.lock().unwrap() = true;
        }
    }

    fn mock_client() -> MockClient {
        mock_client_with_options(&[EngineOption {
            name: "Hash".to_owned(),
            value: "64".to_owned(),
        }])
    }

    fn mock_client_with_options(config_options: &[EngineOption]) -> MockClient {
        let (sender, events) = mpsc::channel();
        let commands = Arc::new(Mutex::new(Vec::new()));
        let stopped = Arc::new(Mutex::new(false));
        MockClient {
            client: WebUciClient::new(
                MockTransport {
                    events,
                    commands: Arc::clone(&commands),
                    stopped: Arc::clone(&stopped),
                },
                config_options,
            ),
            sender,
            commands,
            stopped,
        }
    }

    fn complete_handshake(
        client: &mut WebUciClient<MockTransport>,
        sender: &Sender<EngineEvent>,
    ) {
        complete_handshake_with_own_book(client, sender, None);
    }

    fn complete_handshake_with_own_book(
        client: &mut WebUciClient<MockTransport>,
        sender: &Sender<EngineEvent>,
        own_book_type: Option<super::super::OptionType>,
    ) {
        let extra_options = own_book_type
            .map(|option_type| {
                vec![OptionDecl {
                    name: "OwnBook".to_owned(),
                    option_type,
                    default: Some("true".to_owned()),
                    min: None,
                    max: None,
                    vars: Vec::new(),
                }]
            })
            .unwrap_or_default();
        complete_handshake_with_options(client, sender, &extra_options);
    }

    fn complete_handshake_with_options(
        client: &mut WebUciClient<MockTransport>,
        sender: &Sender<EngineEvent>,
        extra_options: &[OptionDecl],
    ) {
        sender.send(EngineEvent::WorkerDataReady).unwrap();
        assert!(client.poll().is_empty());
        sender
            .send(EngineEvent::IdName("Mock Rodent".to_owned()))
            .unwrap();
        for option in [
            OptionDecl {
                name: "UCI_LimitStrength".to_owned(),
                option_type: super::super::OptionType::Check,
                default: Some("false".to_owned()),
                min: None,
                max: None,
                vars: Vec::new(),
            },
            OptionDecl {
                name: "UCI_Elo".to_owned(),
                option_type: super::super::OptionType::Spin,
                default: Some("1500".to_owned()),
                min: Some(1000),
                max: Some(2500),
                vars: Vec::new(),
            },
            OptionDecl {
                name: "UCI_Chess960".to_owned(),
                option_type: super::super::OptionType::Check,
                default: Some("false".to_owned()),
                min: None,
                max: None,
                vars: Vec::new(),
            },
        ] {
            sender.send(EngineEvent::Option(option)).unwrap();
        }
        for option in extra_options {
            sender.send(EngineEvent::Option(option.clone())).unwrap();
        }
        sender.send(EngineEvent::UciOk).unwrap();
        assert!(client.poll().is_empty());
        sender.send(EngineEvent::ReadyOk).unwrap();
        assert_eq!(client.poll(), vec![WebClientEvent::Ready]);
    }

    #[test]
    fn asynchronous_handshake_waits_for_worker_then_applies_config_and_ready() {
        let MockClient {
            mut client,
            sender,
            commands,
            ..
        } = mock_client();
        assert!(client.poll().is_empty());
        assert!(commands.lock().unwrap().is_empty());

        complete_handshake(&mut client, &sender);

        assert!(client.is_ready());
        assert_eq!(client.engine_name(), Some("Mock Rodent"));
        assert_eq!(client.elo_bounds(), Some((1000, 2500)));
        assert_eq!(
            *commands.lock().unwrap(),
            vec![
                "uci".to_owned(),
                "setoption name Hash value 64".to_owned(),
                "isready".to_owned(),
            ]
        );
    }

    #[test]
    fn game_setup_clamps_strength_sets_chess960_and_waits_for_readyok() {
        let MockClient {
            mut client,
            sender,
            commands,
            ..
        } = mock_client();
        complete_handshake(&mut client, &sender);

        assert_eq!(client.start_game(5000, true, None).unwrap(), 2500);
        assert!(!client.game_is_ready());
        assert_eq!(
            &commands.lock().unwrap()[3..],
            &[
                "setoption name UCI_Chess960 value true".to_owned(),
                "setoption name UCI_Elo value 2500".to_owned(),
                "setoption name UCI_LimitStrength value true".to_owned(),
                "ucinewgame".to_owned(),
                "isready".to_owned(),
            ]
        );
        sender.send(EngineEvent::ReadyOk).unwrap();
        assert_eq!(client.poll(), vec![WebClientEvent::GameReady]);
        assert!(client.game_is_ready());
    }

    #[test]
    fn personality_selection_uses_valid_config_then_sends_committed_choice_before_newgame() {
        let configured = EngineOption {
            name: "Personality".to_owned(),
            value: "Dynamic".to_owned(),
        };
        let MockClient {
            mut client,
            sender,
            commands,
            ..
        } = mock_client_with_options(&[configured]);
        let declaration = OptionDecl {
            name: "Personality".to_owned(),
            option_type: OptionType::Combo,
            default: Some("Balanced".to_owned()),
            min: None,
            max: None,
            vars: vec!["Dynamic".to_owned(), "Balanced".to_owned()],
        };
        complete_handshake_with_options(&mut client, &sender, &[declaration]);

        assert_eq!(
            client
                .option_declaration("personality")
                .map(|option| option.default.as_deref()),
            Some(Some("Balanced"))
        );
        let mut selection = crate::rodent::PersonalitySelection::new(
            client.option_declaration("Personality"),
            Some("Dynamic"),
        );
        assert_eq!(selection.committed(), Some("Dynamic"));
        assert!(selection.select("Balanced"));
        selection.commit();

        client
            .start_game(1700, false, selection.committed())
            .expect("supported personality and strength options start");

        let sent = commands.lock().unwrap();
        let personality = sent
            .iter()
            .rposition(|line| line == "setoption name Personality value Balanced")
            .expect("accepted choice is sent for the next game");
        let new_game = sent
            .iter()
            .position(|line| line == "ucinewgame")
            .expect("new game begins after its options");
        assert!(personality < new_game);
        assert!(
            sent.iter()
                .any(|line| line == "setoption name Personality value Dynamic"),
            "the valid embedded config initializes the engine"
        );
    }

    #[test]
    fn personality_falls_back_to_declared_default_and_cancel_keeps_committed_choice() {
        let configured = EngineOption {
            name: "Personality".to_owned(),
            value: "Not declared".to_owned(),
        };
        let MockClient {
            mut client,
            sender,
            commands,
            ..
        } = mock_client_with_options(&[configured]);
        let declaration = OptionDecl {
            name: "Personality".to_owned(),
            option_type: OptionType::Combo,
            default: Some("Balanced".to_owned()),
            min: None,
            max: None,
            vars: vec!["Balanced".to_owned(), "Dynamic".to_owned()],
        };
        complete_handshake_with_options(&mut client, &sender, &[declaration]);
        let mut selection = crate::rodent::PersonalitySelection::new(
            client.option_declaration("Personality"),
            Some("Not declared"),
        );
        assert_eq!(selection.committed(), Some("Balanced"));
        assert!(selection.select("Dynamic"));
        selection.cancel();
        assert_eq!(selection.committed(), Some("Balanced"));

        client
            .start_game(1700, false, selection.committed())
            .expect("default choice remains supported");

        let sent = commands.lock().unwrap();
        assert!(
            !sent
                .iter()
                .any(|line| line == "setoption name Personality value Not declared"),
            "invalid config values are not sent"
        );
        assert!(
            !sent
                .iter()
                .any(|line| line == "setoption name Personality value Dynamic"),
            "cancelled draft choices are not sent"
        );
        let personality = sent
            .iter()
            .position(|line| line == "setoption name Personality value Balanced")
            .expect("declared default is the session's active choice");
        let new_game = sent
            .iter()
            .position(|line| line == "ucinewgame")
            .expect("new game starts");
        assert!(personality < new_game);
    }

    #[test]
    fn personality_commands_are_omitted_when_option_is_unsupported_or_not_a_combo() {
        for declaration in [
            None,
            Some(OptionDecl {
                name: "Personality".to_owned(),
                option_type: OptionType::String,
                default: Some("Balanced".to_owned()),
                min: None,
                max: None,
                vars: vec!["Balanced".to_owned()],
            }),
            Some(OptionDecl {
                name: "Personality".to_owned(),
                option_type: OptionType::Combo,
                default: Some("Balanced".to_owned()),
                min: None,
                max: None,
                vars: vec!["Dynamic".to_owned()],
            }),
        ] {
            let MockClient {
                mut client,
                sender,
                commands,
                ..
            } = mock_client_with_options(&[EngineOption {
                name: "Personality".to_owned(),
                value: "Balanced".to_owned(),
            }]);
            complete_handshake_with_options(
                &mut client,
                &sender,
                declaration.as_slice(),
            );
            client
                .start_game(1700, false, Some("Balanced"))
                .expect("Personality does not affect strength requirements");

            let sent = commands.lock().unwrap();
            assert!(
                !sent.iter().any(|line| line.starts_with("setoption name Personality ")),
                "unsupported or invalid Personality is never sent"
            );
        }
    }

    #[test]
    fn search_delivers_scores_and_bestmove_without_blocking() {
        let MockClient {
            mut client,
            sender,
            commands,
            ..
        } = mock_client();
        complete_handshake(&mut client, &sender);
        client.start_game(1700, false, None).unwrap();
        sender.send(EngineEvent::ReadyOk).unwrap();
        client.poll();

        client
            .search(
                Some("fen"),
                &["e2e4"],
                EngineClockTimes {
                    white_ms: 10_000,
                    black_ms: 9_000,
                    white_increment_ms: 2_000,
                    black_increment_ms: 2_000,
                },
                Some(Duration::from_secs(3)),
                false,
            )
            .unwrap();
        sender
            .send(EngineEvent::Score {
                cp: 42,
                mate: None,
            })
            .unwrap();
        sender
            .send(EngineEvent::BestMove {
                uci: "e7e5".to_owned(),
                elapsed: Duration::from_millis(25),
            })
            .unwrap();
        assert_eq!(
            client.poll(),
            vec![
                WebClientEvent::Engine(EngineEvent::Score {
                    cp: 42,
                    mate: None
                }),
                WebClientEvent::Engine(EngineEvent::BestMove {
                    uci: "e7e5".to_owned(),
                    elapsed: Duration::from_millis(25)
                }),
            ]
        );
        assert!(client.game_is_ready());
        let sent = commands.lock().unwrap();
        assert!(sent.iter().any(|line| line == "position fen fen moves e2e4"));
        assert!(
            sent.iter()
                .any(|line| line == "go wtime 10000 btime 9000 winc 2000 binc 2000 movetime 3000")
        );
    }

    #[test]
    fn search_sets_declared_own_book_before_position_and_go() {
        for (allow_own_book, value) in [(true, "true"), (false, "false")] {
            let MockClient {
                mut client,
                sender,
                commands,
                ..
            } = mock_client();
            complete_handshake_with_own_book(
                &mut client,
                &sender,
                Some(super::super::OptionType::Check),
            );
            client.start_game(1700, false, None).unwrap();
            sender.send(EngineEvent::ReadyOk).unwrap();
            client.poll();

            client
                .search(
                    None,
                    &["e2e4"],
                    EngineClockTimes {
                        white_ms: 10_000,
                        black_ms: 9_000,
                        white_increment_ms: 2_000,
                        black_increment_ms: 2_000,
                    },
                    None,
                    allow_own_book,
                )
                .unwrap();

            let sent = commands.lock().unwrap();
            let own_book = sent
                .iter()
                .position(|command| command == &format!("setoption name OwnBook value {value}"))
                .expect("declared boolean OwnBook is sent");
            let position = sent
                .iter()
                .position(|command| command == "position startpos moves e2e4")
                .expect("search position is sent");
            let go = sent
                .iter()
                .position(|command| command.starts_with("go wtime "))
                .expect("search command is sent");
            assert!(own_book < position && position < go);
        }
    }

    #[test]
    fn search_omits_own_book_when_missing_or_not_a_boolean_check() {
        for own_book_type in [None, Some(super::super::OptionType::Spin)] {
            let MockClient {
                mut client,
                sender,
                commands,
                ..
            } = mock_client();
            complete_handshake_with_own_book(&mut client, &sender, own_book_type);
            client.start_game(1700, false, None).unwrap();
            sender.send(EngineEvent::ReadyOk).unwrap();
            client.poll();

            client
                .search(
                    None,
                    &[],
                    EngineClockTimes {
                        white_ms: 1,
                        black_ms: 1,
                        white_increment_ms: 0,
                        black_increment_ms: 0,
                    },
                    None,
                    false,
                )
                .unwrap();

            let sent = commands.lock().unwrap();
            assert!(!sent.iter().any(|command| command.starts_with("setoption name OwnBook ")));
            assert!(sent.iter().any(|command| command == "position startpos"));
            assert!(sent.iter().any(|command| command.starts_with("go wtime ")));
        }
    }

    #[test]
    fn stop_waits_for_bestmove_and_discards_cancelled_result() {
        let MockClient {
            mut client,
            sender,
            commands,
            ..
        } = mock_client();
        complete_handshake(&mut client, &sender);
        client.start_game(1700, false, None).unwrap();
        sender.send(EngineEvent::ReadyOk).unwrap();
        client.poll();
        client
            .search(
                None,
                &[],
                EngineClockTimes {
                    white_ms: 1,
                    black_ms: 1,
                    white_increment_ms: 0,
                    black_increment_ms: 0,
                },
                None,
                false,
            )
            .unwrap();

        client.stop_search().unwrap();
        sender
            .send(EngineEvent::BestMove {
                uci: "e2e4".to_owned(),
                elapsed: Duration::ZERO,
            })
            .unwrap();
        assert!(client.poll().is_empty());
        assert!(client.game_is_ready());
        assert_eq!(commands.lock().unwrap().last().unwrap(), "stop");
    }

    #[test]
    fn worker_errors_and_stage_timeouts_are_reported_and_shutdown() {
        let MockClient {
            mut client,
            sender,
            stopped,
            ..
        } = mock_client();
        sender
            .send(EngineEvent::TransportError("worker failed".to_owned()))
            .unwrap();
        assert_eq!(
            client.poll(),
            vec![WebClientEvent::Error("worker failed".to_owned())]
        );
        assert!(*stopped.lock().unwrap());
        assert_eq!(client.error(), Some("worker failed"));

        let MockClient {
            client: mut timed_out,
            stopped: timed_out_stopped,
            ..
        } = mock_client();
        let now = Instant::now();
        timed_out.deadline = now;
        assert_eq!(
            timed_out.poll_at(now),
            vec![WebClientEvent::Error(
                "timed out waiting for Worker data".to_owned()
            )]
        );
        assert!(*timed_out_stopped.lock().unwrap());
    }

    #[test]
    fn worker_stage_is_diagnostic_and_worker_exit_is_terminal() {
        let MockClient {
            mut client,
            sender,
            stopped,
            ..
        } = mock_client();
        sender
            .send(EngineEvent::WorkerStage("worker-script-loaded".to_owned()))
            .unwrap();
        assert!(client.poll().is_empty());
        sender.send(EngineEvent::WorkerFinished).unwrap();
        assert_eq!(
            client.poll(),
            vec![WebClientEvent::Error(
                "Rodent Worker exited unexpectedly".to_owned()
            )]
        );
        assert!(*stopped.lock().unwrap());
    }

    #[test]
    fn game_start_refuses_missing_strength_options() {
        let MockClient {
            mut client, sender, ..
        } = mock_client();
        sender.send(EngineEvent::WorkerDataReady).unwrap();
        client.poll();
        sender.send(EngineEvent::UciOk).unwrap();
        client.poll();
        sender.send(EngineEvent::ReadyOk).unwrap();
        client.poll();

        assert!(
            client
                .start_game(1600, false, None)
                .unwrap_err()
                .contains("does not support strength limiting")
        );
    }
}
