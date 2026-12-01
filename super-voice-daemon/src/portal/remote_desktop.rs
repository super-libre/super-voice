// SPDX-License-Identifier: GPL-3.0-only
//! The daemon's one `RemoteDesktop` portal session.
//!
//! A session is what lets the daemon press keys on a desktop whose compositor
//! offers no virtual keyboard, such as GNOME. Opening one puts the desktop's
//! permission dialog in front of the user, so the daemon opens one and keeps
//! it: the typing write method (`output::keyboard::xdg_portal_backend`) uses
//! it for every recording. One per process, not one per user of it, because
//! every new session asks again.
//!
//! The session lasts as long as the connection that opened it, or until the
//! desktop closes it: GNOME lets the user stop it from the top bar. A closed
//! session is noticed from its `Closed` signal, and the next caller opens a
//! new one, which asks again.

use crate::portal::{PORTAL_BUS, PORTAL_PATH, next_handle_token, portal_call, register};
use anyhow::{Context, Result};
use futures::StreamExt;
use log::{debug, info};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use zbus::zvariant::{OwnedObjectPath, Value};

const REMOTE_DESKTOP_IFACE: &str = "org.freedesktop.portal.RemoteDesktop";
const SESSION_IFACE: &str = "org.freedesktop.portal.Session";

/// `SelectDevices`' `types` bit for a keyboard.
const KEYBOARD: u32 = 1;

/// How long a call may take, other than `Start`.
const TIMEOUT_SECS: u64 = 10;

/// How long `Start` may take: the desktop asks the user first, in a dialog.
const START_TIMEOUT_SECS: u64 = 30;

/// Where the daemon keeps its session.
pub(crate) struct RemoteDesktop {
    session: tokio::sync::Mutex<Option<Arc<Session>>>,
}

/// The daemon's session holder. A static rather than a field of the daemon:
/// the desktop grants the session to the process, and the write method finds
/// it from a keyboard built far from the daemon's state.
pub(crate) fn shared() -> &'static RemoteDesktop {
    static SHARED: OnceLock<RemoteDesktop> = OnceLock::new();
    SHARED.get_or_init(|| RemoteDesktop {
        session: tokio::sync::Mutex::new(None),
    })
}

impl RemoteDesktop {
    /// The open session, or a new one when there is none or the desktop
    /// closed it. A new one shows the desktop's permission dialog and waits
    /// for the answer. Two callers at once open one session between them.
    ///
    /// # Errors
    ///
    /// When the portal fails, or the user turns the dialog down.
    pub(crate) async fn session(&self) -> Result<Arc<Session>> {
        let mut slot = self.session.lock().await;
        if let Some(session) = slot.as_ref().filter(|s| !s.is_closed()) {
            return Ok(Arc::clone(session));
        }
        let session = Arc::new(Session::open().await?);
        *slot = Some(Arc::clone(&session));
        Ok(session)
    }
}

/// An open `RemoteDesktop` session. Closed when dropped, since the
/// connection that opened it, which its proxy holds, goes with it.
pub(crate) struct Session {
    /// The `RemoteDesktop` proxy, built once and reused for every key press.
    /// Typing issues two calls per character, and a proxy per call meant
    /// constant D-Bus match-rule churn on the interactive path.
    remote_desktop: zbus::Proxy<'static>,
    handle: OwnedObjectPath,
    /// Set when the desktop closes the session.
    closed: Arc<AtomicBool>,
    /// Watches for the session's `Closed` signal.
    watcher: tokio::task::JoinHandle<()>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.watcher.abort();
    }
}

impl Session {
    /// Open a session that can press keys: `CreateSession`, `SelectDevices`,
    /// then `Start`, which shows the desktop's permission dialog.
    async fn open() -> Result<Self> {
        let conn = zbus::Connection::session()
            .await
            .context("Failed to connect to session D-Bus")?;
        // So the desktop's dialog names Super Voice.
        register(&conn).await;
        let remote_desktop = zbus::Proxy::new(&conn, PORTAL_BUS, PORTAL_PATH, REMOTE_DESKTOP_IFACE)
            .await
            .context("Failed to create RemoteDesktop proxy")?;

        let handle = create_session(&conn, &remote_desktop).await?;
        debug!("Portal session created: {handle}");

        // Listening before `Start`, so a session the desktop closes at once
        // is not taken for an open one.
        let closed = Arc::new(AtomicBool::new(false));
        let watcher = watch_closed(&conn, &handle, Arc::clone(&closed)).await?;

        let token = next_handle_token();
        let mut options = HashMap::<&str, Value<'_>>::new();
        options.insert("handle_token", Value::from(token.as_str()));
        options.insert("types", Value::U32(KEYBOARD));
        portal_call(
            &conn,
            &remote_desktop,
            "SelectDevices",
            &token,
            &(handle.as_ref(), options),
            TIMEOUT_SECS,
        )
        .await?;
        debug!("Portal keyboard device selected");

        let token = next_handle_token();
        let mut options = HashMap::<&str, Value<'_>>::new();
        options.insert("handle_token", Value::from(token.as_str()));
        portal_call(
            &conn,
            &remote_desktop,
            "Start",
            &token,
            &(handle.as_ref(), "", options),
            START_TIMEOUT_SECS,
        )
        .await?;
        info!("Portal session started, keyboard input authorised (session: {handle})");

        Ok(Self {
            remote_desktop,
            handle,
            closed,
            watcher,
        })
    }

    /// Whether the desktop has closed the session.
    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// Press (`pressed`) or release a key, by the keysym it types.
    ///
    /// # Errors
    ///
    /// When the call cannot be sent.
    pub(crate) async fn notify_keysym(&self, keysym: i32, pressed: bool) -> Result<()> {
        let options: HashMap<&str, Value<'_>> = HashMap::new();
        self.remote_desktop
            .call_noreply(
                "NotifyKeyboardKeysym",
                &(self.handle.as_ref(), options, keysym, u32::from(pressed)),
            )
            .await
            .map_err(|e| anyhow::anyhow!("NotifyKeyboardKeysym failed: {e}"))
    }
}

/// A `session_handle_token` no other session from this process is using.
fn next_session_token() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "superstt_s{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

async fn create_session(
    conn: &zbus::Connection,
    remote_desktop: &zbus::Proxy<'_>,
) -> Result<OwnedObjectPath> {
    let token = next_handle_token();
    let session_token = next_session_token();
    let mut options = HashMap::<&str, Value<'_>>::new();
    options.insert("handle_token", Value::from(token.as_str()));
    options.insert("session_handle_token", Value::from(session_token.as_str()));
    let results = portal_call(
        conn,
        remote_desktop,
        "CreateSession",
        &token,
        &(options,),
        TIMEOUT_SECS,
    )
    .await?;
    results
        .get("session_handle")
        .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
        .and_then(|s| OwnedObjectPath::try_from(s).ok())
        .context("No session_handle in CreateSession response")
}

/// Set `closed` when the session at `handle` sends `Closed`.
async fn watch_closed(
    conn: &zbus::Connection,
    handle: &OwnedObjectPath,
    closed: Arc<AtomicBool>,
) -> Result<tokio::task::JoinHandle<()>> {
    let session = zbus::Proxy::new(conn, PORTAL_BUS, handle.clone(), SESSION_IFACE)
        .await
        .context("Failed to create Session proxy")?;
    let mut signals = session
        .receive_signal("Closed")
        .await
        .context("Failed to listen for the session closing")?;
    let handle = handle.clone();
    Ok(tokio::spawn(async move {
        if signals.next().await.is_some() {
            info!("The desktop closed the portal session {handle}");
            closed.store(true, Ordering::Relaxed);
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_tokens_are_not_reused() {
        let first = next_session_token();
        let second = next_session_token();
        assert_ne!(first, second);
        // The portal accepts only [A-Za-z0-9_] in a token.
        assert!(
            first.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "{first}"
        );
    }
}
