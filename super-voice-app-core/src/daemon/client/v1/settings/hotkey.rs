// SPDX-License-Identifier: GPL-3.0-only
//! `/settings/hotkey` and `/settings/read_aloud_hotkey` — the keys the macOS
//! shortcut listener dictates and reads aloud with.
//!
//! Each shortcut's setting names the field a change is sent in and the field
//! every answer carries ([`setting_for`]), as well as its path. Every call answers with
//! the binding the daemon now has: the one set, or the shortcut's default
//! when none is.

use crate::daemon::client::internal::response::require_success;
use crate::daemon::client::internal::session::with_settings_token;
use crate::daemon::client::internal::transport;
use super_voice_shared::daemon::http_client::HttpResult;
use super_voice_shared::models::hotkey::{default_binding_for, setting_for};
use super_voice_shared::models::protocol::DaemonResponse;
use super_voice_shared::models::shortcuts::ShortcutId;

fn binding(shortcut: ShortcutId, resp: &DaemonResponse) -> String {
    resp.hotkey_for(shortcut)
        .unwrap_or(default_binding_for(shortcut))
        .to_string()
}

/// Written out, so `path_contract` checks each against the daemon.
const fn path(shortcut: ShortcutId) -> &'static str {
    match shortcut {
        ShortcutId::Dictate => "/settings/hotkey",
        ShortcutId::ReadAloud => "/settings/read_aloud_hotkey",
    }
}

/// Read `shortcut`'s binding (HTTP `GET /settings/hotkey` or
/// `/settings/read_aloud_hotkey`).
pub async fn get_hotkey(shortcut: ShortcutId) -> HttpResult<String> {
    with_settings_token(move |socket, token| async move {
        let resp = require_success(
            transport::settings_get(socket, &token, path(shortcut)).await?,
            "get_hotkey",
        )?;
        Ok(binding(shortcut, &resp))
    })
    .await
}

/// Set `shortcut`'s binding (HTTP `POST`). The daemon refuses one the
/// listener could not use, or the other shortcut's, saying why.
pub async fn set_hotkey(shortcut: ShortcutId, hotkey: String) -> HttpResult<String> {
    let mut body = serde_json::Map::new();
    body.insert(setting_for(shortcut).to_string(), hotkey.into());
    let body = serde_json::Value::Object(body);
    with_settings_token(move |socket, token| {
        let body = body.clone();
        async move {
            let resp = require_success(
                transport::settings_post(socket, &token, path(shortcut), &body).await?,
                "set_hotkey",
            )?;
            Ok(binding(shortcut, &resp))
        }
    })
    .await
}

/// Go back to `shortcut`'s default binding (HTTP `DELETE`).
pub async fn clear_hotkey(shortcut: ShortcutId) -> HttpResult<String> {
    with_settings_token(move |socket, token| async move {
        let resp = require_success(
            transport::settings_delete(socket, &token, path(shortcut)).await?,
            "clear_hotkey",
        )?;
        Ok(binding(shortcut, &resp))
    })
    .await
}
