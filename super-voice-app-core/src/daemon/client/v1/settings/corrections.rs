// SPDX-License-Identifier: GPL-3.0-only
//! `/settings/corrections` — how to write the words the transcription model
//! keeps mishearing.

use super_voice_shared::daemon::http_client::HttpResult;
use super_voice_shared::models::word_rules::CorrectionRule;

settings_getter!(
    get_corrections -> Vec<CorrectionRule>, "/settings/corrections", "get_corrections",
    |resp| resp.corrections.unwrap_or_default()
);

/// Store `rules`, replacing the list. Answers with the list as the daemon
/// stored it: rules with nothing heard and repeated rules dropped, each side
/// trimmed.
pub async fn set_corrections(rules: Vec<CorrectionRule>) -> HttpResult<Vec<CorrectionRule>> {
    let body = serde_json::json!({ "corrections": rules });
    crate::daemon::client::internal::session::with_settings_token(move |socket, token| {
        let body = body.clone();
        async move {
            let resp = crate::daemon::client::internal::response::require_success(
                crate::daemon::client::internal::transport::settings_post(
                    socket,
                    &token,
                    "/settings/corrections",
                    &body,
                )
                .await?,
                "set_corrections",
            )?;
            Ok(resp.corrections.unwrap_or_default())
        }
    })
    .await
}
