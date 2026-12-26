// SPDX-License-Identifier: GPL-3.0-only
//! `/backend/list` — the backends installed on this machine.
//!
//! Contract: `docs/protocol/endpoints/v1/backends.md`.
//!
//! The catalog and one backend's removal are here, at the paths they answer on;
//! the sub-resources each get their own module — [`options`] for
//! `/backend/{backend_id}/option/list`, [`secrets`] for
//! `/backend/{backend_id}/secret/list`, and [`context`] for
//! `/stt/backend/{backend_id}/context`.
//!
//! A model's language override is not here. It is a per-`(source, model)`
//! preference like its device, and both are addressed through the stage that
//! runs the model — see [`super::pipeline::language`].
//!
//! Installing is not here: that is the registry's job, at
//! [`/registry/backend/install`](super::registry::install). This module is
//! about what is already on disk.
//!
//! One split runs through the whole family: every path but the secrets ones is
//! `settings`-scoped, and secrets are `secrets`-scoped. [`routes`] gathers the
//! former; [`secrets::routes`] is wired to its own guard in [`super`].
//!
//! [`decode_source`] and [`find_backend`] are here because they are about a
//! `{backend_id}` path segment, which is this family's; the JSON envelope
//! helpers that used to sit beside them are not, and live in [`super::wire`].
pub(crate) mod context;
pub(crate) mod options;
pub(crate) mod secrets;

use crate::daemon::backend_use::UnderWay;
use crate::daemon::http::api_router::{ApiRouter, routes};
use crate::daemon::http::internal::helpers::dispatch::{build_request, dispatch, narrowed};
use crate::daemon::http::state::AppState;
use crate::daemon::http::v1::wire::{BackendCatalog, FromDaemon};
use crate::daemon::http::wire::{ErrorEnvelope, ReasonEnvelope, RegistryError};
use crate::stt_models::backends::DiscoveredBackend;
use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use log::{info, warn};
use super_voice_shared::registry::UninstallResponse;

/// `404 unknown_backend`: no installed backend has `source`.
pub(crate) fn unknown_backend(source: &str) -> Response {
    crate::daemon::http::v1::wire::json_error_msg(
        StatusCode::NOT_FOUND,
        "unknown_backend",
        &format!("No installed backend has the source `{source}`."),
    )
}

/// `404 unknown_option`: the backend declares no option `name`.
pub(crate) fn unknown_option(source: &str, name: &str) -> Response {
    crate::daemon::http::v1::wire::json_error_msg(
        StatusCode::NOT_FOUND,
        "unknown_option",
        &format!("The backend `{source}` declares no option named `{name}`."),
    )
}

/// `404 unknown_secret`: the backend declares no secret `name`.
pub(crate) fn unknown_secret(source: &str, name: &str) -> Response {
    crate::daemon::http::v1::wire::json_error_msg(
        StatusCode::NOT_FOUND,
        "unknown_secret",
        &format!("The backend `{source}` declares no secret named `{name}`."),
    )
}

/// `409 backend_busy`: `under_way` uses the backend called `name`.
fn backend_busy(name: &str, under_way: UnderWay) -> Response {
    let (what, end) = match under_way {
        UnderWay::Recording => ("a recording is under way", "the recording ends"),
        UnderWay::Speech => ("speech is under way", "the speech ends"),
    };
    crate::daemon::http::v1::registry::registry_error_msg(
        StatusCode::CONFLICT,
        "backend_busy",
        &format!("{name} is in use: {what}. Uninstall it once {end}."),
    )
}

/// Percent-decode a `{backend_id}` path segment (e.g. `github.com%2Facme%2Fx`).
pub(crate) fn decode_source(raw: &str) -> String {
    urlencoding::decode(raw).map_or_else(|_| raw.to_string(), std::borrow::Cow::into_owned)
}

/// Clone the installed backend `source`, with every model it serves, whichever
/// feature. What the `/backend/{backend_id}` routes are about: options and
/// secrets are the backend's, not a feature's.
pub(crate) async fn find_installed_backend(
    s: &AppState,
    source: &str,
) -> Option<DiscoveredBackend> {
    s.daemon
        .all_backends
        .read()
        .await
        .iter()
        .find(|b| b.source == source)
        .cloned()
}

/// Clone speech to text's catalog entry for `source`, if installed: the
/// backend with its transcription and post-processing models only.
pub(crate) async fn find_backend(s: &AppState, source: &str) -> Option<DiscoveredBackend> {
    s.daemon
        .backends
        .read()
        .await
        .iter()
        .find(|b| b.source == source)
        .cloned()
}

#[utoipa::path(
    get,
    path = "/backend/list",
    tag = "backends",
    summary = "List installed backends",
    description = "\
Every backend installed on this machine, each with the models it serves, the options \
it exposes, and which of its secrets are configured. Secret *values* are never \
returned — only whether each is set.

This is the full catalog, for both features, roles included: each model's `role` says \
which feature it serves. `GET /stt/pipeline/{stage}/model/list` and \
`GET /tts/pipeline/{stage}/model/list` are the narrower reads a stage's model picker \
wants; browsing what is *available to install* is `GET /registry/backend/list`.",
    security(("session_token" = ["settings"])),
    responses(
        (status = 200, description = "The installed catalog.", body = BackendCatalog),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope.", body = ErrorEnvelope),
        (status = 429, description = "Per-client rate limit hit; back off and retry.", body = ErrorEnvelope),
    ),
)]
pub(crate) async fn list_backends(State(s): State<AppState>) -> Response {
    let resp = dispatch(&s.daemon, build_request("list_backends", None)).await;
    narrowed(resp, BackendCatalog::from_daemon)
}

#[utoipa::path(
    delete,
    path = "/backend/{backend_id}",
    tag = "backends",
    summary = "Uninstall a backend",
    description = "\
Removes an installed backend and its files from disk.

If the backend was filling a pipeline stage of either feature, that stage is emptied \
first: any loaded model is unloaded and the selection cleared, so the daemon does not \
end up pointing at files that no longer exist. The response says which stages were \
affected.

Refused with `409 backend_busy` while something under way uses it: a recording or a \
realtime session uses the transcription backend and the post-processor, and speech, \
playing or waiting to, uses the synthesis backend. The message says which. A backend \
that nothing under way uses is uninstalled at any time.",
    params(
        ("backend_id" = String, Path,
         description = "The backend's id — its `source` as `GET /backend/list` reports it — percent-encoded, e.g. `github.com%2Facme%2Fwhisper`.",
         example = "github.com%2Facme%2Fwhisper"),
    ),
    security(("session_token" = ["settings"])),
    responses(
        (status = 200, description = "Removed.", body = UninstallResponse),
        (status = 401, description = "Token unknown, expired, or its binary changed.", body = ReasonEnvelope),
        (status = 403, description = "The token lacks the `settings` scope.", body = ErrorEnvelope),
        (status = 404, description = "No installed backend claims that `source`.", body = RegistryError),
        (status = 409, description = "A recording, a realtime session or speech under way uses the backend (`backend_busy`).", body = RegistryError),
        (status = 500, description = "The files could not be removed (`remove_failed`).", body = RegistryError),
    ),
)]
pub(crate) async fn uninstall_backend(
    State(s): State<AppState>,
    AxumPath(source_encoded): AxumPath<String>,
) -> Response {
    // Uninstall is the inverse of install, so it shares the registry error
    // envelope (`{ "error": <code> }`) rather than hand-rolling its own shape.
    use crate::daemon::http::v1::registry::registry_error_msg;

    // URL-decode the source param (e.g. "github.com%2Fjorge-menjivar%2Fsuper-stt").
    let source = urlencoding::decode(&source_encoded)
        .map_or_else(|_| source_encoded.clone(), std::borrow::Cow::into_owned);

    let Some(DiscoveredBackend { dir, name, .. }) = find_installed_backend(&s, &source).await
    else {
        return registry_error_msg(
            StatusCode::NOT_FOUND,
            "not_found",
            &format!("No installed backend has the source `{source}`."),
        );
    };

    // Refused only when something under way uses this backend. Any other goes,
    // whatever the daemon is doing: a session finds its models by source and
    // name in the catalog, so taking another backend out of it changes nothing
    // for the session, and neither does removing that backend's own folders.
    // Until `_leaving` is dropped, no recording starts on the backend and no
    // model of it loads.
    let _leaving = match s.daemon.begin_uninstall(&source).await {
        Ok(leaving) => leaving,
        Err(under_way) => return backend_busy(&name, under_way),
    };

    // Check whether this is the active backend before removing.
    let was_active = {
        let active = s.daemon.active_backend.read().await;
        active.as_deref() == dir.file_name().and_then(|n| n.to_str())
    };

    // If this is the active backend, go fully idle *before* the files vanish:
    // unload the loaded model (frees device memory / the subprocess unit and
    // keeps `GET /status` consistent with `GET /active_backend`) and clear the
    // active-backend + preferred-model config. Previously the model was left
    // loaded and only `active_backend` was cleared.
    if was_active {
        s.daemon.clear_active_backend().await;
    }
    // Stage 2 fills from the same catalog and was left behind: an uninstalled
    // backend's post-processor kept its subprocess running against deleted
    // files, and the config kept naming it. The selection is by `source`,
    // loaded or not — a stage pointed at a backend that no longer exists is
    // wrong either way.
    let was_post_processor = s.daemon.config.read().await.post_processor.source.as_str() == source;
    if was_post_processor {
        s.daemon.clear_post_processor_backend().await;
    }
    // Text to speech's stage, the same way as stage 1.
    let was_synthesis = {
        let active = s.daemon.tts.active_backend.read().await;
        active.as_deref() == dir.file_name().and_then(|n| n.to_str())
    };
    if was_synthesis {
        s.daemon.tts.handle_clear_active_backend().await;
    }

    // Remove from disk.
    if let Err(e) = tokio::fs::remove_dir_all(&dir).await {
        warn!("Failed to remove backend directory {}: {e}", dir.display());
        return registry_error_msg(
            StatusCode::INTERNAL_SERVER_ERROR,
            "remove_failed",
            &e.to_string(),
        );
    }

    // The builds an earlier switch of framework replaced, kept for a switch
    // back. Best effort: the backend is gone either way.
    if let (Some(backends_dir), Some(name)) =
        (dir.parent(), dir.file_name().and_then(|n| n.to_str()))
        && let Err(e) = super_engine_daemon::registry::kept::remove_all(backends_dir, name).await
    {
        warn!(
            "Failed to remove the builds kept for {}: {e}",
            dir.display()
        );
    }

    crate::stt_models::subprocess::remove_sandboxes(std::slice::from_ref(&dir));

    // Refresh in-memory discovery.
    s.daemon.refresh_backends().await;

    info!("Uninstalled backend {source} from {}", dir.display());

    let resp = UninstallResponse {
        uninstalled: true,
        was_active,
        was_post_processor,
        was_synthesis,
    };
    (
        StatusCode::OK,
        [("content-type", "application/json")],
        serde_json::to_string(&resp).unwrap_or_default(),
    )
        .into_response()
}

/// The `settings`-scoped `/backend/list` routes, gathered for the settings group.
///
/// [`secrets`] is deliberately absent: those paths carry their own scope and are
/// registered against their own guard in [`super`]. So is [`context`]: a
/// backend's dictation context belongs to speech to text, and is served under
/// `/stt` with the rest of that feature.
pub(crate) fn routes<R: ApiRouter<AppState>>() -> R {
    R::new()
        .routes(routes!(list_backends))
        .routes(routes!(uninstall_backend))
        .merge(options::routes())
}

#[cfg(test)]
mod uninstall_tests;
