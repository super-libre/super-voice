// SPDX-License-Identifier: GPL-3.0-only
//! `/stt/pipeline/{stage}/model/{model}/word_confidence`: whether the raw
//! confidence a speech model puts on each word is used.
//!
//! Only a transcription model reports word confidence, so these are always
//! about stage 1 of speech to text. Only a model whose `word_confidence` is raw
//! has the setting, as the installed backends' listing says and as a `use_raw`
//! in the answer does.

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

/// What a model's word confidence is, and whether a raw one is used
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

/// Set whether a model's raw word confidence is used
/// (HTTP `POST /stt/pipeline/{stage}/model/{model}/word_confidence`).
/// Returns the updated state.
pub async fn set_model_word_confidence(
    model: String,
    use_raw: bool,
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
                    &serde_json::json!({ "use_raw": use_raw }),
                )
                .await?,
                "set_model_word_confidence",
            )?;
            Ok(resp.word_confidence.unwrap_or_default())
        }
    })
    .await
}
