// SPDX-License-Identifier: GPL-3.0-only
//! `/status` — each feature's model and device, and whether the daemon may
//! record and type into other apps.
//!
//! The app reads per-stage detail from [`super::pipeline`]; it reads this for
//! what only the status says: `stt.can_record` and `stt.can_type`.

use crate::daemon::client::internal::session::with_settings_token;
use crate::daemon::client::internal::transport;
use super_voice_shared::daemon::http_client::HttpResult;
use super_voice_shared::models::status::VoiceStatus;

/// The daemon's status (HTTP `GET /status`).
pub async fn get_status() -> HttpResult<VoiceStatus> {
    with_settings_token(|socket, token| async move { transport::status(socket, &token).await })
        .await
}

/// What macOS lets the daemon do for speech to text. Each is `None` when it
/// can't tell (Linux), and from a daemon older than the field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Permissions {
    /// It may type into other apps.
    pub can_type: Option<bool>,
    /// It may record from the microphone.
    pub can_record: Option<bool>,
}

/// Whether the daemon may record and type into other apps.
pub async fn get_permissions() -> HttpResult<Permissions> {
    get_status().await.map(|status| Permissions {
        can_type: status.stt.can_type,
        can_record: status.stt.can_record,
    })
}
