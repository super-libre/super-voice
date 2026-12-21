// SPDX-License-Identifier: GPL-3.0-only
//! `/stt/pipeline/{stage}/model/{model}/word_confidence`: whether the
//! confidence a speech model puts on each word is used.
//!
//! Only a transcription model reports word confidence, so these are always
//! about stage 1 of speech to text. Only a model that reports it has the
//! setting, as the installed backends' listing says and as an `enabled` in the
//! answer does.

use crate::daemon::client::internal::response::require_success;
use crate::daemon::client::internal::session::with_settings_token;
use crate::daemon::client::internal::transport;
use crate::state::Stage;
use super_voice_shared::daemon::http_client::HttpResult;
use super_voice_shared::word_confidence::ModelWordConfidence;

fn word_confidence_path(model: &str) -> String {
    let (_, stage) = Stage::Transcription.route();
    let model = urlencoding::encode(model);
    format!("/stt/pipeline/{stage}/model/{model}/word_confidence")
}

/// Whether a model reports word confidence, and whether it is used
/// (HTTP `GET /stt/pipeline/{stage}/model/{model}/word_confidence`).
pub async fn get_model_word_confidence(model: String) -> HttpResult<ModelWordConfidence> {
    with_settings_token(move |socket, token| {
        let model = model.clone();
        async move {
            let path = word_confidence_path(&model);
            let resp = require_success(
                transport::settings_get(socket, &token, &path).await?,
                "get_model_word_confidence",
            )?;
            Ok(resp.word_confidence.unwrap_or_default())
        }
    })
    .await
}

/// Set whether a model's word confidence is used
/// (HTTP `POST /stt/pipeline/{stage}/model/{model}/word_confidence`).
/// Returns the updated state.
pub async fn set_model_word_confidence(
    model: String,
    enabled: bool,
) -> HttpResult<ModelWordConfidence> {
    with_settings_token(move |socket, token| {
        let model = model.clone();
        async move {
            let path = word_confidence_path(&model);
            let resp = require_success(
                transport::settings_post(
                    socket,
                    &token,
                    &path,
                    &serde_json::json!({ "enabled": enabled }),
                )
                .await?,
                "set_model_word_confidence",
            )?;
            Ok(resp.word_confidence.unwrap_or_default())
        }
    })
    .await
}
