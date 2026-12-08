// SPDX-License-Identifier: GPL-3.0-only
//! `/settings/voice_commands` — the phrases each voice command listens for.
//!
//! Two commands, each with a list of phrases: `repeat`, a take that is only
//! one of its phrases asks for the last thing said again, and
//! `keep_listening`, a take that stops on silence and ends with one of its
//! phrases goes on recording. A command uses the defaults for the language
//! until its list is set, and again once it is reset.

use super::super::wire::VoiceCommandsState;
use super_voice_shared::models::voice_commands::VoiceCommand;

settings_dispatch!(
    get_voice_commands,
    "get_voice_commands",
    get "/settings/voice_commands",
    VoiceCommandsState,
    "Read the voice commands' phrases",
    "Answers with each voice command's phrases, and whether they are the defaults for \
`language`: the primary language when one is set, else the system's, and English when \
Super Voice has no defaults for either."
);

/// Set a voice command's phrases, or go back to the defaults.
#[derive(serde::Deserialize, utoipa::ToSchema)]
pub(crate) struct SetVoiceCommandBody {
    /// The command: `repeat` or `keep_listening`.
    pub(crate) command: VoiceCommand,
    /// The phrases, or `null` for the defaults for the language. Required
    /// either way, so a body that leaves it out never resets a list.
    #[serde(deserialize_with = "phrases_or_null")]
    #[schema(required = true, nullable, example = json!(["hang on", "one moment"]))]
    pub(crate) phrases: Option<Vec<String>>,
}

/// `phrases` must be there, as a list or `null`.
fn phrases_or_null<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<String>>, D::Error> {
    <Option<Vec<String>> as serde::Deserialize>::deserialize(deserializer)
}

#[utoipa::path(
    post,
    path = "/settings/voice_commands",
    tag = "settings",
    summary = "Set a voice command's phrases",
    description = "Sets the phrases `command` listens for, or with `phrases: null` goes back to \
the defaults for the language, which then follow it. Phrases are kept as written, trimmed, \
without empty ones or ones with the same words as one before; an empty list turns the \
command off. Matching ignores case and punctuation and takes whole words only. Refused with \
`400 invalid_value`, changing nothing: a phrase with no words, one longer than 8 words or 80 \
characters, more than 20 phrases, or a phrase the other command has too. The answer is every \
command's phrases, as `GET` gives them, and `settings_changed` names `voice_commands`.",
    request_body = SetVoiceCommandBody,
    security(("session_token" = ["settings"])),
    responses(
        (status = 200, description = "Applied.", body = VoiceCommandsState),
        (status = 400, description = "`invalid_value`: the list was refused, and why.",
         body = crate::daemon::http::wire::ErrorEnvelope),
        (status = 401, description = "Token unknown, expired, or its binary changed.",
         body = crate::daemon::http::wire::ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope.",
         body = crate::daemon::http::wire::ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.",
         body = crate::daemon::http::wire::ErrorEnvelope),
    ),
)]
pub(crate) async fn set_voice_command(
    axum::extract::State(s): axum::extract::State<crate::daemon::http::state::AppState>,
    axum::Json(body): axum::Json<SetVoiceCommandBody>,
) -> axum::response::Response {
    use crate::daemon::http::internal::helpers::dispatch;
    use crate::daemon::http::v1::wire::FromDaemon;
    let req = dispatch::build_request(
        "set_voice_command",
        Some(serde_json::json!({ "command": body.command, "phrases": body.phrases })),
    );
    let resp = dispatch::dispatch(&s.daemon, req).await;
    dispatch::narrowed(resp, VoiceCommandsState::from_daemon)
}
