// SPDX-License-Identifier: GPL-3.0-only
//! `/status` — what the daemon is currently running.
//!
//! Contract: `docs/protocol/endpoints/v1/status.md`.
//!
//! A summary for a client with the `status` scope alone, one per feature: the
//! loaded model, the device under it, and whether the feature is at work. The
//! per-stage detail behind it is `settings`-scoped, under each feature's
//! pipeline.

use crate::daemon::http::internal::helpers::dispatch::{build_request, dispatch, narrowed};
use crate::daemon::http::state::AppState;
use crate::daemon::http::wire::{ErrorEnvelope, ReasonEnvelope};
use axum::extract::State;
use axum::response::Response;
use super_voice_shared::models::status::{FeatureStatus, VoiceStatus};

#[utoipa::path(
    get,
    path = "/status",
    tag = "health",
    summary = "Each feature's model and device",
    description = "\
A snapshot of what the daemon is running, one part per feature: which model is \
loaded, on which accelerator, and whether the feature is at work — a recording \
cycle for `stt`, an utterance for `tts`. `stt.can_type` says whether the daemon \
may type into other apps (macOS: Device Control, called Accessibility before \
macOS 27); it is absent where the daemon can't tell without trying. \
`stt.can_record` says whether it may record from the microphone (macOS: the \
Microphone permission), absent where it can't tell. `commit` is \
the git commit the daemon was built from, absent when its build didn't know it.

Subscriber introspection and other operator detail are not exposed here — see \
`GET /stt/pipeline/1` and `GET /tts/pipeline/1`, which need the `settings` scope.",
    security(("session_token" = ["status"])),
    responses(
        (status = 200, description = "The daemon's current state.", body = VoiceStatus),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `status` scope.", body = ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
    ),
)]
pub(crate) async fn status(State(s): State<AppState>) -> Response {
    let stt = dispatch(&s.daemon, build_request("status", None)).await;
    let tts = s.daemon.tts.handle_status().await;
    // The selection and where it stands, as each feature's first stage reports
    // them on its pipeline route.
    let stt_slot = s
        .daemon
        .stage_model(crate::daemon::device_management::PipelineStage::Transcription)
        .await;
    let tts_slot = s.daemon.tts.stage_model().await;
    // Each `handle_status` fills all four on every success; the fallbacks keep
    // the endpoint answering its own shape rather than a partial one if a
    // future command path ever forgets.
    let tts = FeatureStatus {
        device: tts.device.unwrap_or_else(|| "unknown".to_string()),
        model_loaded: tts.model_loaded.unwrap_or(false),
        current_model: tts.current_model,
        model_state: Some(tts_slot.state),
        selected_model: tts_slot.model,
        busy: tts.busy.unwrap_or(false),
        can_type: None,
        can_record: None,
    };
    // Asked of macOS on every read, not kept: the user switches it on in
    // System Settings while the app asks every 2 s.
    let can_type = crate::output::keyboard::typing_allowed().await;
    let can_record = crate::input::microphone::recording_allowed().await;
    narrowed(stt, |r| VoiceStatus {
        status: "success".to_string(),
        stt: FeatureStatus {
            device: r.device.unwrap_or_else(|| "unknown".to_string()),
            model_loaded: r.model_loaded.unwrap_or(false),
            current_model: r.current_model,
            model_state: Some(stt_slot.state),
            selected_model: stt_slot.model,
            busy: r.busy.unwrap_or(false),
            can_type,
            can_record,
        },
        tts,
        commit: built_from(),
    })
}

/// The commit this daemon was built from, when its build knew it.
fn built_from() -> Option<String> {
    let commit = env!("SUPER_VOICE_GIT_SHA");
    (!commit.is_empty()).then(|| commit.to_string())
}
