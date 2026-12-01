// SPDX-License-Identifier: GPL-3.0-only
//! `/shortcuts` — Super Voice's keyboard shortcuts on this desktop. The daemon
//! owns them, so the app never writes desktop settings itself.

use crate::daemon::client::internal::session::with_settings_token;
use crate::daemon::client::internal::transport;
use super_voice_shared::daemon::http_client::HttpResult;
use super_voice_shared::models::shortcuts::{ShortcutId, ShortcutList, ShortcutPause};

/// `GET /shortcuts` — every shortcut, where it stands, and the method.
pub async fn list_shortcuts() -> HttpResult<ShortcutList> {
    with_settings_token(|socket, token| async move {
        transport::get_json(socket, &token, "/shortcuts").await
    })
    .await
}

/// `POST /shortcuts/{id}` — add the shortcut. Answers the list.
pub async fn add_shortcut(id: ShortcutId) -> HttpResult<ShortcutList> {
    let path = format!("/shortcuts/{id}");
    with_settings_token(move |socket, token| {
        let path = path.clone();
        async move { transport::post_json(socket, &token, &path, &serde_json::json!({})).await }
    })
    .await
}

/// `DELETE /shortcuts/{id}` — remove the shortcut. Answers the list.
pub async fn remove_shortcut(id: ShortcutId) -> HttpResult<ShortcutList> {
    let path = format!("/shortcuts/{id}");
    with_settings_token(move |socket, token| {
        let path = path.clone();
        async move { transport::delete_json(socket, &token, &path).await }
    })
    .await
}

/// `POST /shortcuts/pause` — pause the macOS shortcut listener while the app
/// records a shortcut's new keys, so every key press reaches the app. Renew it
/// every [`PAUSE_RENEW_SECONDS`](super_voice_shared::models::shortcuts::PAUSE_RENEW_SECONDS):
/// it ends on its own once it is not renewed.
pub async fn pause_shortcuts() -> HttpResult<ShortcutPause> {
    with_settings_token(|socket, token| async move {
        transport::post_json(socket, &token, "/shortcuts/pause", &serde_json::json!({})).await
    })
    .await
}

/// `DELETE /shortcuts/pause` — end the pause: the listener takes its keys again.
pub async fn resume_shortcuts() -> HttpResult<ShortcutPause> {
    with_settings_token(|socket, token| async move {
        transport::delete_json(socket, &token, "/shortcuts/pause").await
    })
    .await
}
