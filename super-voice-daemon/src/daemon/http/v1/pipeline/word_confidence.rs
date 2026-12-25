// SPDX-License-Identifier: GPL-3.0-only
//! `/stt/pipeline/{stage}/model/{model}/word_confidence`: whether a model's
//! word confidence is used.
//!
//! Contract: `docs/protocol/endpoints/v1/pipeline/word_confidence.md`.
//!
//! A per-`(source, model)` preference that outlives any one load, addressed
//! like [`super::language`] and [`super::device`].
use super::language::resolve_source;
use crate::daemon::http::api_router::{ApiRouter, routes};
use crate::daemon::http::internal::helpers::dispatch::{build_request, dispatch, narrowed};
use crate::daemon::http::state::AppState;
use crate::daemon::http::v1::wire::{FromDaemon, ModelWordConfidenceState};
use crate::daemon::http::wire::{ErrorEnvelope, ReasonEnvelope};
use axum::extract::{Path, State};
use axum::response::Response;
use serde::Deserialize;

pub(crate) fn routes<R: ApiRouter<AppState>>() -> R {
    R::new().routes(routes!(
        get_model_word_confidence,
        set_model_word_confidence
    ))
}

/// Whether to use the model's word confidence.
#[derive(Deserialize, utoipa::ToSchema)]
struct WordConfidenceBody {
    /// `true` to use it, `false` to leave it out.
    enabled: bool,
}

#[utoipa::path(
    get,
    path = "/pipeline/{stage}/model/{model}/word_confidence",
    tag = "pipeline",
    summary = "Read whether a model's word confidence is used",
    description = "\
Whether this model reports how sure it is of each word, and if it does, how far the \
daemon is with its scale and whether it uses them. The daemon measures a model's scale \
once, the first time it is loaded, on public speech it ships, and again when its \
backend, version or framework changes. Until then the model gives the post-processor \
no words. `scale`, `clips_done`, `total_clips` and `enabled` are absent for a model that \
reports none.",
    params(
        ("stage" = u32, Path,
         description = "Pipeline position: `1` transcribes, `2` post-processes. A position that does not exist is a `404 unknown_stage`.",
         example = 1),
        ("model" = String, Path, description = "The model's name, as `GET /stt/pipeline/{stage}/model/list` spells it. Resolved against the backend filling this stage."),
    ),
    security(("session_token" = ["settings"])),
    responses(
        (status = 200, description = "The model's word confidence.", body = ModelWordConfidenceState),
        (status = 400, description = "The stage has no backend selected (`invalid_backend`).", body = ErrorEnvelope),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope.", body = ErrorEnvelope),
        (status = 404, description = "No such stage (`unknown_stage`), or this stage's backend serves no such model (`unknown_model`).", body = ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
    ),
)]
async fn get_model_word_confidence(
    State(s): State<AppState>,
    Path((stage, model)): Path<(u32, String)>,
) -> Response {
    let source = match resolve_source(&s, stage, &model).await {
        Ok(source) => source,
        Err(r) => return *r,
    };
    let req = build_request(
        "get_model_word_confidence",
        Some(serde_json::json!({ "source": source, "model": model })),
    );
    let resp = dispatch(&s.daemon, req).await;
    narrowed(resp, ModelWordConfidenceState::from_daemon)
}

#[utoipa::path(
    post,
    path = "/pipeline/{stage}/model/{model}/word_confidence",
    tag = "pipeline",
    summary = "Set whether a model's word confidence is used",
    description = "\
On by default. Off, the daemon does not ask the model for its words, and the \
post-processor gets the transcript alone. It applies from the next take, with no reload. \
Turned on, a loaded model the daemon has not measured yet is measured.

Only a model that reports word confidence has the setting; any other is refused.",
    params(
        ("stage" = u32, Path,
         description = "Pipeline position: `1` transcribes, `2` post-processes. A position that does not exist is a `404 unknown_stage`.",
         example = 1),
        ("model" = String, Path, description = "The model's name, as `GET /stt/pipeline/{stage}/model/list` spells it. Resolved against the backend filling this stage."),
    ),
    request_body = WordConfidenceBody,
    security(("session_token" = ["settings"])),
    responses(
        (status = 200, description = "Set.", body = ModelWordConfidenceState),
        (status = 400, description = "The model reports no word confidence (`invalid_value`), or the stage has no backend selected (`invalid_backend`).", body = ErrorEnvelope),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope.", body = ErrorEnvelope),
        (status = 404, description = "No such stage (`unknown_stage`), or this stage's backend serves no such model (`unknown_model`).", body = ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
    ),
)]
async fn set_model_word_confidence(
    State(s): State<AppState>,
    Path((stage, model)): Path<(u32, String)>,
    axum::Json(body): axum::Json<WordConfidenceBody>,
) -> Response {
    let source = match resolve_source(&s, stage, &model).await {
        Ok(source) => source,
        Err(r) => return *r,
    };
    let req = build_request(
        "set_model_word_confidence",
        Some(serde_json::json!({
            "source": source, "model": model, "enabled": body.enabled
        })),
    );
    let resp = dispatch(&s.daemon, req).await;
    narrowed(resp, ModelWordConfidenceState::from_daemon)
}
