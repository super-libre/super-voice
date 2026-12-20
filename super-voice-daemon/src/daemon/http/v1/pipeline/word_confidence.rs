// SPDX-License-Identifier: GPL-3.0-only
//! `/stt/pipeline/{stage}/model/{model}/word_confidence`: whether a model's raw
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

/// Whether to use the model's raw word confidence.
#[derive(Deserialize, utoipa::ToSchema)]
struct WordConfidenceBody {
    /// `true` to use it, `false` to leave it out.
    use_raw: bool,
}

#[utoipa::path(
    get,
    path = "/pipeline/{stage}/model/{model}/word_confidence",
    tag = "pipeline",
    summary = "Read whether a model's raw word confidence is used",
    description = "\
What the confidence this model puts on each word is, and for a `raw` one whether the \
daemon uses it. `use_raw` is absent for a `calibrated` model, whose confidence is always \
used, and for one that reports none (`none`): neither has a setting to show.",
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
    summary = "Set whether a model's raw word confidence is used",
    description = "\
On by default. Off, the daemon does not ask the model for its words, and the \
post-processor gets the transcript alone. It applies from the next take, with no reload.

Only a `raw` model has the setting; any other is refused.",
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
        (status = 400, description = "The model's word confidence is not raw (`invalid_value`), or the stage has no backend selected (`invalid_backend`).", body = ErrorEnvelope),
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
            "source": source, "model": model, "use_raw": body.use_raw
        })),
    );
    let resp = dispatch(&s.daemon, req).await;
    narrowed(resp, ModelWordConfidenceState::from_daemon)
}
