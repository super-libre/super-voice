// SPDX-License-Identifier: GPL-3.0-only
//! Client half of `POST /v1/tts/speak`, `POST /v1/tts/speak/read` and
//! `POST /v1/tts/speak/stop`: text to speech's own endpoints, on the daemon's
//! one transport.
//!
//! Speaking is fire-and-forget by design: the daemon answers `202` as soon as
//! the utterance is queued and keeps playing after the connection closes, so
//! there is no streaming variant here. A client that wants to follow the
//! utterance subscribes to the `speaking_state` / `speech_progress` topics on
//! `GET /events` instead — those outlive any one request, which is what a
//! status widget actually needs.
//!
//! The request is `text` and nothing else. A voice, a language and a rate are
//! settings the user owns, reached through the settings endpoints; an utterance
//! reads them, it does not choose them.

use std::path::PathBuf;

use super_engine_client::http_client::transport;
use super_engine_client::http_client::{HttpError, HttpResult};

use crate::tts::models::protocol::{DaemonResponse, ErrorCode};

/// Whether `error` is the daemon refusing more text than one utterance may
/// be: from `POST /tts/speak`, `POST /tts/speak/read` or `POST /tts/synthesize`.
///
/// The code is `text_too_long`. A daemon older than that code answered
/// `invalid_value` and said `text_too_long` in its message, so under that code
/// alone the message is read too.
#[must_use]
pub fn is_text_too_long(error: &HttpError) -> bool {
    match crate::daemon::http_client::error_code(error) {
        Some(ErrorCode::TextTooLong) => true,
        Some(ErrorCode::InvalidValue) => matches!(
            error,
            HttpError::Daemon { message: Some(message), .. } if message == "text_too_long"
        ),
        _ => false,
    }
}

/// `POST /tts/speak` — synthesize `text` with the active model and play it.
///
/// Returns once the utterance is *queued*, not once it finishes: the response
/// carries `utterance_id`, which is what correlates the playback events with
/// this call.
///
/// `text` is the whole request. How it is spoken — the voice, the language, the
/// rate — is configuration, set through the settings endpoints and read by the
/// daemon per utterance, not something a speaking client chooses. See
/// `docs/protocol/endpoints/v1/tts/speak.md`.
///
/// # Errors
/// Returns an error if the daemon HTTP listener isn't reachable or the
/// response can't be parsed.
pub async fn speak(socket_path: PathBuf, token: &str, text: &str) -> HttpResult<DaemonResponse> {
    // No header timeout: the daemon answers once the utterance is queued,
    // which follows a model load when it unloads idle models.
    transport::post_json_no_timeout(
        socket_path,
        token,
        "/tts/speak",
        &serde_json::json!({ "text": text }),
    )
    .await
}

/// `POST /tts/speak/read` — speak the selected or the copied text, whichever
/// the user's read method names. The daemon reads it from the screen, so the
/// request carries no text. See `docs/protocol/endpoints/v1/tts/speak/read.md`.
///
/// # Errors
/// Returns an error if the daemon HTTP listener isn't reachable or the
/// response can't be parsed.
pub async fn speak_read(socket_path: PathBuf, token: &str) -> HttpResult<DaemonResponse> {
    // No header timeout, for the reason `speak` gives: the daemon answers once
    // the text is synthesized, and a long selection can take longer than any
    // fixed limit. Giving up early would only report a failure for speech
    // that carries on.
    transport::post_json_no_timeout(
        socket_path,
        token,
        "/tts/speak/read",
        &serde_json::json!({}),
    )
    .await
}

/// `POST /tts/speak/stop` — stop the current utterance and drop queued audio.
///
/// Succeeds whether or not anything was speaking, so a client cancelling on a
/// keypress doesn't have to win a race to get a clean result.
///
/// # Errors
/// Returns an error if the daemon HTTP listener isn't reachable or the
/// response can't be parsed.
pub async fn speak_stop(socket_path: PathBuf, token: &str) -> HttpResult<DaemonResponse> {
    transport::post_json(
        socket_path,
        token,
        "/tts/speak/stop",
        &serde_json::json!({}),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: u16, code: &str, message: &str) -> HttpError {
        HttpError::Daemon {
            status,
            code: Some(code.to_string()),
            message: Some(message.to_string()),
        }
    }

    /// The code this daemon sends, and the shape an older one sent.
    #[test]
    fn too_much_text_is_read_by_its_code_or_an_older_daemons_message() {
        assert!(is_text_too_long(&answer(
            400,
            "text_too_long",
            "text_too_long"
        )));
        assert!(is_text_too_long(&answer(
            400,
            "invalid_value",
            "text_too_long"
        )));
    }

    /// The message counts only under `invalid_value`, the code it came with.
    #[test]
    fn words_alone_are_not_too_much_text() {
        assert!(!is_text_too_long(&answer(
            400,
            "invalid_value",
            "empty_text"
        )));
        assert!(!is_text_too_long(&answer(500, "internal", "text_too_long")));
        assert!(!is_text_too_long(&HttpError::Other(
            "invalid_value: text_too_long (HTTP 400)".to_string()
        )));
    }
}
