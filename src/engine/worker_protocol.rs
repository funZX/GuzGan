//! Pure serialization and protocol decoding for the pinned Rodent Worker
//! interface. Kept separate from browser callbacks so the wire contract can
//! be tested on native targets too.

use serde::Deserialize;

use super::{EngineEvent, parse_line};

const STARTUP_COMMANDS: &[&str] = &["setoption name Ponder value false"];

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum WorkerMessage {
    #[serde(rename = "uci")]
    Uci { line: String },
    #[serde(rename = "error")]
    Error { message: String },
    #[serde(rename = "data-ready")]
    DataReady,
    #[serde(rename = "finished")]
    Finished,
    #[serde(rename = "stage")]
    Stage { stage: String },
}

pub(super) fn startup_message() -> Result<String, serde_json::Error> {
    serde_json::to_string(&serde_json::json!({
        "type": "run",
        "commands": STARTUP_COMMANDS,
    }))
}

pub(super) fn command_message(line: &str) -> Result<String, serde_json::Error> {
    serde_json::to_string(&serde_json::json!({
        "type": "command",
        "line": line,
    }))
}

/// Converts one fork-owned Worker event. Unknown UCI lines remain governed
/// by GuzGan's existing parser; malformed Worker envelopes are explicit
/// errors rather than silently discarded.
pub(super) fn decode_message(payload: &str) -> Result<Option<EngineEvent>, String> {
    let message: WorkerMessage = serde_json::from_str(payload)
        .map_err(|error| format!("invalid Rodent Worker message: {error}"))?;

    Ok(match message {
        WorkerMessage::Uci { line } => parse_line(&line),
        WorkerMessage::Error { message } => Some(EngineEvent::TransportError(message)),
        WorkerMessage::DataReady => Some(EngineEvent::WorkerDataReady),
        WorkerMessage::Finished => Some(EngineEvent::WorkerFinished),
        WorkerMessage::Stage { stage } => Some(EngineEvent::WorkerStage(stage)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn startup_payload_matches_pinned_worker_run_protocol() {
        let payload = startup_message().expect("startup payload serializes");
        let parsed: serde_json::Value =
            serde_json::from_str(&payload).expect("startup payload is JSON");

        assert_eq!(
            parsed,
            serde_json::json!({
                "type": "run",
                "commands": ["setoption name Ponder value false"],
            })
        );
    }

    #[test]
    fn command_payload_matches_pinned_worker_command_protocol() {
        let payload = command_message("position startpos")
            .expect("command payload serializes");
        let parsed: serde_json::Value =
            serde_json::from_str(&payload).expect("command payload is JSON");

        assert_eq!(
            parsed,
            serde_json::json!({
                "type": "command",
                "line": "position startpos",
            })
        );
    }

    #[test]
    fn uci_output_uses_the_existing_parser() {
        assert_eq!(
            decode_message(r#"{"type":"uci","line":"bestmove e2e4 ponder e7e5"}"#)
                .expect("valid Worker output"),
            Some(EngineEvent::BestMove {
                uci: "e2e4".to_owned(),
                elapsed: Duration::ZERO,
            })
        );
    }

    #[test]
    fn worker_events_preserve_startup_diagnostics_and_errors() {
        assert_eq!(
            decode_message(r#"{"type":"data-ready"}"#).expect("data-ready is valid"),
            Some(EngineEvent::WorkerDataReady)
        );
        assert_eq!(
            decode_message(r#"{"type":"stage","stage":"runtime-ready"}"#)
                .expect("stage is valid"),
            Some(EngineEvent::WorkerStage("runtime-ready".to_owned()))
        );
        assert_eq!(
            decode_message(r#"{"type":"error","message":"asset missing"}"#)
                .expect("error is valid"),
            Some(EngineEvent::TransportError("asset missing".to_owned()))
        );
        assert_eq!(
            decode_message(r#"{"type":"finished"}"#).expect("finished is valid"),
            Some(EngineEvent::WorkerFinished)
        );
    }

    #[test]
    fn malformed_worker_envelopes_are_reported() {
        assert!(
            decode_message(r#"{"type":"uci"}"#)
                .expect_err("missing line is malformed")
                .contains("invalid Rodent Worker message")
        );
        assert!(
            decode_message(r#"{"type":"unknown"}"#)
                .expect_err("unknown message kind is malformed")
                .contains("invalid Rodent Worker message")
        );
    }
}
