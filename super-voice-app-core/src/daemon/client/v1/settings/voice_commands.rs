// SPDX-License-Identifier: GPL-3.0-only
//! `/settings/voice_commands` — the phrases each voice command listens for.
//! Every call answers with every command's phrases as the daemon now has
//! them.

use crate::daemon::client::internal::response::require_success;
use crate::daemon::client::internal::session::with_settings_token;
use crate::daemon::client::internal::transport;
use super_voice_shared::daemon::http_client::{HttpError, HttpResult};
use super_voice_shared::models::protocol::DaemonResponse;
use super_voice_shared::models::voice_commands::{VoiceCommand, VoiceCommandsSettings};

const PATH: &str = "/settings/voice_commands";

fn settings(resp: DaemonResponse) -> HttpResult<VoiceCommandsSettings> {
    resp.voice_commands.ok_or_else(|| {
        HttpError::Other("the daemon answered without the voice commands".to_string())
    })
}

/// Read every voice command's phrases (HTTP `GET`).
pub async fn get_voice_commands() -> HttpResult<VoiceCommandsSettings> {
    with_settings_token(|socket, token| async move {
        settings(require_success(
            transport::settings_get(socket, &token, PATH).await?,
            "get_voice_commands",
        )?)
    })
    .await
}

/// Set `command`'s phrases, or with `None` go back to the defaults for the
/// language (HTTP `POST`). The daemon refuses a list it can't keep, saying
/// why.
pub async fn set_voice_command(
    command: VoiceCommand,
    phrases: Option<Vec<String>>,
) -> HttpResult<VoiceCommandsSettings> {
    let body = serde_json::json!({ "command": command, "phrases": phrases });
    with_settings_token(move |socket, token| {
        let body = body.clone();
        async move {
            settings(require_success(
                transport::settings_post(socket, &token, PATH, &body).await?,
                "set_voice_command",
            )?)
        }
    })
    .await
}
