// SPDX-License-Identifier: GPL-3.0-only
//! Stable, machine-readable error identifiers carried by `DaemonResponse`
//! error responses (the `error_code` field). See `docs/protocol/transport.md`.
//!
//! `error_code` — not the free-form `message` — is the field clients switch on,
//! and the single source of truth for the code→HTTP-status mapping. Serializes
//! to `snake_case` on the wire; an unrecognized code (e.g. from a newer daemon)
//! deserializes to [`ErrorCode::Unknown`] so older clients degrade gracefully.

use serde::{Deserialize, Serialize};

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    // --- 409 Conflict: the request is well-formed but the daemon's current
    // state forbids it. ---
    /// An utterance was being synthesized or played, so a mutation that needs
    /// the model (backend switch, model switch, reload, unload, device switch)
    /// was refused.
    ///
    /// No longer emitted: those mutations now stop the utterance and go ahead,
    /// the way a new `POST /tts/speak` always preempted the current one. Kept so a
    /// client still talking to an older daemon parses it as itself rather than
    /// as [`ErrorCode::Unknown`].
    SpeechInProgress,
    /// A model download/switch is already in flight.
    DownloadInProgress,
    /// A cancel was requested but there is no switch/download to cancel
    /// (`POST /active_model/cancel`; see `active_model/cancel.md`).
    NoSwitchInProgress,
    /// No model is loaded, so nothing can be synthesized. The request is
    /// well-formed and succeeds once a model is loaded via `POST /active_model`.
    ModelNotLoaded,
    /// The framework asked for is one the model's backend has a build for, but
    /// not the build installed. The request succeeds once that build is
    /// installed (`POST /v1/registry/backend/install` with its `accel`).
    BuildNotInstalled,
    /// `POST /tts/speak/read` found no text where the read method looks:
    /// nothing selected, or nothing copied. The request succeeds once there is.
    NothingToRead,
    /// The selected model speaks only in a voice the user chooses — a cloned
    /// or described one, with no preset to fall back on — and none is chosen.
    /// The request succeeds once one is set with
    /// `POST /tts/pipeline/{stage}/model/{model}/voice`.
    VoiceRequired,
    /// A daemon-mic take is under way, so a stream is not spoken: the
    /// microphone would hear it. The request succeeds once the take ends. A
    /// `POST /tts/speak` is held until then instead.
    RecordingInProgress,
    /// `POST /tts/speak/read` on a Mac: the daemon may not read the
    /// selection, since Device Control (Accessibility before macOS 27) is
    /// switched off for it. The request succeeds once the user switches it on;
    /// `message` says where.
    NotAllowed,
    /// `POST /tts/speak/read` on a Mac: another app has secure keyboard entry
    /// on, so the selection could not be copied. The request succeeds once it
    /// is off, or with the text copied and the read method `clipboard`.
    SecureInput,

    // --- 400 Bad Request: the client gave the daemon something it couldn't
    // use. ---
    /// No installed backend serves the named model.
    InvalidModel,
    /// No installed backend has the named source.
    InvalidBackend,
    /// A CUDA device was requested but CUDA is unavailable. Reserved: the daemon
    /// currently falls back to CPU silently rather than emitting this (see
    /// `active_device.md`).
    CudaUnavailable,
    /// The requested `device` wasn't a framework the daemon accepts (`cpu`,
    /// `cuda`, `rocm`, `metal`, `vulkan`), or one the model cannot run on.
    InvalidDevice,
    /// An unrecognized audio-theme name.
    InvalidAudioTheme,
    /// A language tag the model does not support (or the model isn't
    /// multilingual).
    UnsupportedLanguage,
    /// A field failed validation (missing, wrong type, or out of range).
    InvalidValue,
    /// `POST /tts/speak`, `POST /tts/speak/read`, `POST /tts/synthesize`: more
    /// text than one utterance may be. `message` is `text_too_long` too, as it
    /// was under [`Self::InvalidValue`] from a daemon older than this code.
    TextTooLong,

    // --- Other classes. ---
    /// The addressed resource does not exist.
    NotFound,
    /// The token lacks the scope the route needs. Built by the auth guard,
    /// which also keeps the identifier in `message` for older clients.
    ScopeDenied,
    /// This client sent too many requests too fast; back off and retry.
    RateLimited,
    /// An unclassified server-side failure (the default for un-coded errors).
    Internal,

    /// An `error_code` this build does not recognize (forward compatibility).
    #[serde(other)]
    Unknown,
}

impl ErrorCode {
    /// The HTTP status this code maps to — the single source of truth for the
    /// code→status contract documented in `docs/protocol/transport.md`.
    #[must_use]
    pub fn http_status(self) -> u16 {
        match self {
            Self::SpeechInProgress
            | Self::DownloadInProgress
            | Self::NoSwitchInProgress
            | Self::ModelNotLoaded
            | Self::BuildNotInstalled
            | Self::NothingToRead
            | Self::VoiceRequired
            | Self::RecordingInProgress
            | Self::NotAllowed
            | Self::SecureInput => 409,
            Self::InvalidModel
            | Self::InvalidBackend
            | Self::CudaUnavailable
            | Self::InvalidDevice
            | Self::InvalidAudioTheme
            | Self::UnsupportedLanguage
            | Self::InvalidValue
            | Self::TextTooLong => 400,
            Self::NotFound => 404,
            Self::ScopeDenied => 403,
            Self::RateLimited => 429,
            Self::Internal | Self::Unknown => 500,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ErrorCode;

    #[test]
    fn serializes_to_snake_case() {
        let json = serde_json::to_string(&ErrorCode::SpeechInProgress).unwrap();
        assert_eq!(json, r#""speech_in_progress""#);
    }

    #[test]
    fn unknown_code_deserializes_to_unknown() {
        let code: ErrorCode = serde_json::from_str(r#""some_future_code""#).unwrap();
        assert_eq!(code, ErrorCode::Unknown);
        assert_eq!(code.http_status(), 500);
    }

    #[test]
    fn status_mapping_is_stable() {
        assert_eq!(ErrorCode::SpeechInProgress.http_status(), 409);
        assert_eq!(ErrorCode::InvalidAudioTheme.http_status(), 400);
        assert_eq!(ErrorCode::NotFound.http_status(), 404);
        assert_eq!(ErrorCode::Internal.http_status(), 500);
    }

    /// `model_not_loaded` is a state conflict, not bad input: the request is
    /// well-formed and becomes valid once a model is loaded. It shares the 409
    /// group with the other "daemon's current state forbids it" codes.
    #[test]
    fn voice_required_is_a_state_conflict() {
        assert_eq!(ErrorCode::VoiceRequired.http_status(), 409);
        assert_eq!(
            serde_json::to_string(&ErrorCode::VoiceRequired).unwrap(),
            r#""voice_required""#
        );
    }

    /// Refused while a take is under way: the request becomes valid once the
    /// take ends, so it is a state conflict too.
    #[test]
    fn recording_in_progress_is_a_state_conflict() {
        assert_eq!(ErrorCode::RecordingInProgress.http_status(), 409);
        assert_eq!(
            serde_json::to_string(&ErrorCode::RecordingInProgress).unwrap(),
            r#""recording_in_progress""#
        );
    }

    /// A missing permission and another app's secure input are the user's to
    /// change, and no fault of the request or the daemon: state conflicts,
    /// apart from `403`, which says the token lacks a scope.
    #[test]
    fn what_the_user_switches_is_a_state_conflict() {
        for (code, wire) in [
            (ErrorCode::NotAllowed, r#""not_allowed""#),
            (ErrorCode::SecureInput, r#""secure_input""#),
        ] {
            assert_eq!(code.http_status(), 409);
            assert_eq!(serde_json::to_string(&code).unwrap(), wire);
        }
    }

    /// Too much text is bad input, as it was under `invalid_value`.
    #[test]
    fn text_too_long_is_bad_input() {
        assert_eq!(ErrorCode::TextTooLong.http_status(), 400);
        assert_eq!(
            serde_json::to_string(&ErrorCode::TextTooLong).unwrap(),
            r#""text_too_long""#
        );
    }

    #[test]
    fn model_not_loaded_is_a_state_conflict() {
        assert_eq!(ErrorCode::ModelNotLoaded.http_status(), 409);
        assert_eq!(
            serde_json::to_string(&ErrorCode::ModelNotLoaded).unwrap(),
            r#""model_not_loaded""#
        );
    }
}
