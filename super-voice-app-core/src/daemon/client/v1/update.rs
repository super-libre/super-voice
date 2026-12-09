// SPDX-License-Identifier: GPL-3.0-only
//! GET /v1/update and POST /v1/update/check.
//! Contract: docs/protocol/endpoints/v1/update.md

use crate::daemon::client::internal::transport;
use super_voice_shared::daemon::http_client::{HttpError, HttpResult};
use super_voice_shared::models::self_update::SelfUpdateStatus;

use crate::daemon::client::internal::session::with_settings_token;

/// `Ok(None)` when the daemon predates `/v1/update` (404).
pub async fn get_update_status() -> HttpResult<Option<SelfUpdateStatus>> {
    with_settings_token(|socket, token| async move {
        match transport::get_json::<SelfUpdateStatus>(socket, &token, "/update").await {
            Ok(s) => Ok(Some(s)),
            Err(e) if is_not_found(&e) => Ok(None),
            Err(e) => Err(e),
        }
    })
    .await
}

/// `Ok(None)` when the daemon predates `/v1/update` (404) — same fallback
/// as `get_update_status`, since a daemon old enough to lack the `GET` route
/// lacks this `POST` one too.
pub async fn check_update_now() -> HttpResult<Option<SelfUpdateStatus>> {
    with_settings_token(|socket, token| async move {
        match transport::post_json::<SelfUpdateStatus>(
            socket,
            &token,
            "/update/check",
            &serde_json::json!({}),
        )
        .await
        {
            Ok(s) => Ok(Some(s)),
            Err(e) if is_not_found(&e) => Ok(None),
            Err(e) => Err(e),
        }
    })
    .await
}

/// True for a "route not found" 404 — the signal that the connected daemon
/// predates `/v1/update` entirely. An old daemon has no `/update` route at all,
/// so axum's default fallback answers with no JSON body; a known route
/// refusing with a classified 404 would carry a code. Both are the daemon's
/// answer with status 404, which is what this reads.
fn is_not_found(e: &HttpError) -> bool {
    e.status() == Some(404)
}

#[cfg(test)]
mod tests {
    use super::is_not_found;
    use super_voice_shared::daemon::http_client::HttpError;

    fn answer(status: u16, code: Option<&str>) -> HttpError {
        HttpError::Daemon {
            status,
            code: code.map(str::to_string),
            message: None,
        }
    }

    /// The shape an *old* daemon (no `/update` route registered) actually
    /// produces: axum's default fallback has no body, so the answer has a
    /// status and nothing else.
    #[test]
    fn detects_undetailed_404() {
        assert!(is_not_found(&answer(404, None)));
    }

    /// The shape a *known* route's classified 404 would produce, if this
    /// endpoint ever grew one.
    #[test]
    fn detects_detailed_404() {
        assert!(is_not_found(&answer(404, Some("not_found"))));
    }

    #[test]
    fn does_not_match_other_statuses_or_variants() {
        assert!(!is_not_found(&answer(500, None)));
        assert!(!is_not_found(&HttpError::InvalidSession {
            reason: "expired".to_string()
        }));
        // Text that names the status is not the daemon's answer.
        assert!(!is_not_found(&HttpError::Other(
            "daemon returned HTTP 404".to_string()
        )));
    }
}
