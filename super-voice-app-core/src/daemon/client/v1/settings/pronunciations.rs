// SPDX-License-Identifier: GPL-3.0-only
//! `/settings/pronunciations` — how text to speech says words it would
//! otherwise read as spelled.

use super_voice_shared::daemon::http_client::HttpResult;
use super_voice_shared::models::word_rules::PronunciationRule;

settings_getter!(
    get_pronunciations -> Vec<PronunciationRule>, "/settings/pronunciations", "get_pronunciations",
    |resp| resp.pronunciations.unwrap_or_default()
);

/// Store `rules`, replacing the list. Answers with the list as the daemon
/// stored it: blank and repeated rules dropped, each side trimmed.
pub async fn set_pronunciations(
    rules: Vec<PronunciationRule>,
) -> HttpResult<Vec<PronunciationRule>> {
    let body = serde_json::json!({ "pronunciations": rules });
    crate::daemon::client::internal::session::with_settings_token(move |socket, token| {
        let body = body.clone();
        async move {
            let resp = crate::daemon::client::internal::response::require_success(
                crate::daemon::client::internal::transport::settings_post(
                    socket,
                    &token,
                    "/settings/pronunciations",
                    &body,
                )
                .await?,
                "set_pronunciations",
            )?;
            Ok(resp.pronunciations.unwrap_or_default())
        }
    })
    .await
}
