// SPDX-License-Identifier: GPL-3.0-only
//! The daemon's one `RemoteDesktop` portal session.
//!
//! A session is what lets the daemon press keys on a desktop whose compositor
//! offers no virtual keyboard, and read the clipboard on one that offers no
//! data-control protocol: GNOME is both. Opening one puts the desktop's
//! permission dialog in front of the user, so the daemon opens one and keeps
//! it, for every use: the typing write method
//! (`output::keyboard::xdg_portal_backend`) and read aloud
//! (`tts::input::screen_text`) share it. One per process, not one per use,
//! because every new session asks again.
//!
//! The clipboard can only be asked for before the session starts, so a
//! session asks for it whenever it would be the way to read it: the portal
//! offers the `Clipboard` interface and the compositor has no data-control
//! protocol. On GNOME the one dialog then shows a switch for the clipboard
//! beside the keyboard.
//!
//! The session lasts as long as the connection that opened it, or until the
//! desktop closes it: GNOME lets the user stop it from the top bar. A closed
//! session is noticed from its `Closed` signal, and the next caller opens a
//! new one, which asks again.

use crate::portal::clipboard::{self, Clipboard};
use crate::portal::keys::{Key, Keys, SendKey};
use crate::portal::{
    PORTAL_BUS, PORTAL_PATH, RESPONSE_CANCELLED, RESPONSE_ENDED, next_handle_token, portal_call,
    portal_request, register,
};
use anyhow::{Context, Result, bail};
use futures::StreamExt;
use log::{debug, info, warn};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use zbus::{OwnedObjectPath, Variant};

const REMOTE_DESKTOP_IFACE: &str = "org.freedesktop.portal.RemoteDesktop";
const SESSION_IFACE: &str = "org.freedesktop.portal.Session";

/// `SelectDevices`' `types` bit for a keyboard.
const KEYBOARD: u32 = 1;

/// How long a call may take, other than `Start`.
const TIMEOUT_SECS: u64 = 10;

/// How long `Start` may take: the desktop asks the user first, in a dialog.
const START_TIMEOUT_SECS: u64 = 30;

/// How long a key's press or release may take to be answered. The portal
/// answers once it has passed the key on: about half a millisecond in a
/// nested GNOME 51. A portal that hangs fails the typing rather than
/// stalling it for good.
const KEY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// How long a new session waits for the first word of who owns the
/// clipboard. In a nested GNOME it came within milliseconds of `Start`.
const SETTLE: std::time::Duration = std::time::Duration::from_millis(300);

/// `Control_L`.
const KEYSYM_CONTROL: i32 = 0xFFE3;
/// `KEY_INSERT`, the Insert key's evdev keycode.
const EVDEV_INSERT: i32 = 110;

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

/// Why the session has no clipboard to read.
#[derive(Debug)]
pub(crate) enum NoClipboard {
    /// The desktop's portal has no `Clipboard` interface.
    NotOffered,
    /// The user switched clipboard access off in the desktop's dialog.
    Refused,
    /// No session could be opened: the portal failed, or the user turned the
    /// dialog down.
    Failed(anyhow::Error),
}

impl std::fmt::Display for NoClipboard {
    /// What the user is told. No colon: an error's message is cut at the
    /// first one before it is sent.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotOffered => f.write_str("This desktop has no way to read the clipboard."),
            Self::Refused => f.write_str(
                "Super Voice may not read the clipboard. Allow clipboard access when the \
                 desktop asks, then try again.",
            ),
            Self::Failed(e) => write!(f, "{e}"),
        }
    }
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

    /// The open session, or a new one, with the clipboard.
    ///
    /// A session whose clipboard the user switched off is closed and a new
    /// one asks again: reading is what the user asked for now, so the dialog
    /// is expected. Typing moves to the new session on its next key.
    ///
    /// # Errors
    ///
    /// When the session has no clipboard: see [`NoClipboard`].
    pub(crate) async fn clipboard_session(&self) -> Result<Arc<Session>, NoClipboard> {
        let mut slot = self.session.lock().await;
        let open = slot.as_ref().filter(|s| !s.is_closed()).cloned();
        let session = match open {
            Some(session) if session.clipboard.is_some() => return Ok(session),
            Some(session) if session.clipboard_asked => {
                info!("Clipboard access was switched off; asking again");
                session.close().await;
                *slot = None;
                let session = Arc::new(Session::open().await.map_err(NoClipboard::Failed)?);
                *slot = Some(Arc::clone(&session));
                session
            }
            Some(session) => session,
            None => {
                let session = Arc::new(Session::open().await.map_err(NoClipboard::Failed)?);
                *slot = Some(Arc::clone(&session));
                session
            }
        };
        match (&session.clipboard, session.clipboard_asked) {
            (Some(_), _) => Ok(session),
            (None, true) => Err(NoClipboard::Refused),
            (None, false) => Err(NoClipboard::NotOffered),
        }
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
    /// The session's keys: one call at a time, and none left down.
    keys: Keys<PortalKeys>,
    /// Whether the session asked for the clipboard.
    clipboard_asked: bool,
    /// The clipboard, when the user allowed it.
    clipboard: Option<Clipboard>,
    /// Set when the desktop closes the session, or the daemon does.
    closed: Arc<AtomicBool>,
    /// Watches for the session's `Closed` signal.
    watcher: tokio::task::JoinHandle<()>,
}

impl Drop for Session {
    /// A key still down is released first, on a task of its own: the task
    /// keeps the connection, and so the session, open until it is.
    fn drop(&mut self) {
        self.watcher.abort();
        if self.keys.held().is_empty() {
            return;
        }
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let keys = self.keys.clone();
            runtime.spawn(async move { keys.release_held().await });
        }
    }
}

/// Sends the session's keys to the portal, each call after the last one's
/// answer: see [`crate::portal::keys`].
struct PortalKeys {
    remote_desktop: zbus::Proxy<'static>,
    handle: OwnedObjectPath,
}

impl SendKey for PortalKeys {
    async fn send(&self, key: Key, pressed: bool) -> Result<()> {
        let options: HashMap<&str, Variant<'_>> = HashMap::new();
        let (method, code) = match key {
            Key::Keysym(keysym) => ("NotifyKeyboardKeysym", keysym),
            Key::Keycode(keycode) => ("NotifyKeyboardKeycode", keycode),
        };
        let body = (self.handle.as_ref(), options, code, u32::from(pressed));
        let call = self.remote_desktop.call::<_, _, ()>(method, &body);
        match tokio::time::timeout(KEY_TIMEOUT, call).await {
            Ok(answer) => answer.map_err(|e| anyhow::anyhow!("{method} failed: {e}")),
            Err(_) => bail!("{method} got no answer in {} s", KEY_TIMEOUT.as_secs()),
        }
    }
}

impl Session {
    /// Open a session that can press keys, and read the clipboard where that
    /// is the way to read it: `CreateSession`, `SelectDevices`, perhaps
    /// `RequestClipboard`, then `Start`, which shows the desktop's
    /// permission dialog.
    async fn open() -> Result<Self> {
        let conn = zbus::Connection::session()
            .await
            .context("Failed to connect to session D-Bus")?;
        // So the portal knows the caller as Super Voice.
        // Unregistered, the portal finds an id itself; nothing to do here.
        let _ = register(&conn).await;
        let remote_desktop = zbus::Proxy::new(&conn, PORTAL_BUS, PORTAL_PATH, REMOTE_DESKTOP_IFACE)
            .await
            .context("Failed to create RemoteDesktop proxy")?;
        let wants_clipboard = wants_clipboard(&conn).await;

        let handle = create_session(&conn, &remote_desktop).await?;
        debug!("Portal session created: {handle}");

        // Listening before `Start`, so a session the desktop closes at once
        // is not taken for an open one.
        let closed = Arc::new(AtomicBool::new(false));
        let watcher = watch_closed(&conn, &handle, Arc::clone(&closed)).await?;

        let token = next_handle_token();
        let mut options = HashMap::<&str, Variant<'_>>::new();
        options.insert("handle_token", Variant::from(token.as_str()));
        options.insert("types", Variant::U32(KEYBOARD));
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

        // Listening before `Start` too, which is when the desktop first
        // says who owns the clipboard. Without the clipboard the session
        // still types.
        let mut clipboard = None;
        if wants_clipboard {
            let asked = async {
                let listening = Clipboard::listen(&conn, &handle).await?;
                clipboard::request(&conn, &handle).await?;
                anyhow::Ok(listening)
            };
            match asked.await {
                Ok(listening) => clipboard = Some(listening),
                Err(e) => warn!("Could not ask for the clipboard: {e:#}"),
            }
        }
        let clipboard_asked = clipboard.is_some();

        let token = next_handle_token();
        let mut options = HashMap::<&str, Variant<'_>>::new();
        options.insert("handle_token", Variant::from(token.as_str()));
        let (code, results) = portal_request(
            &conn,
            &remote_desktop,
            "Start",
            &token,
            &(handle.as_ref(), "", options),
            START_TIMEOUT_SECS,
        )
        .await?;
        match code {
            0 => {}
            RESPONSE_CANCELLED | RESPONSE_ENDED => {
                bail!("Super Voice was not allowed to control the desktop.")
            }
            code => bail!("Portal Start failed (response code {code})"),
        }
        let clipboard_allowed = results
            .get("clipboard_enabled")
            .and_then(|v| bool::try_from(v.try_clone().ok()?).ok())
            .unwrap_or(false);
        let clipboard = clipboard.filter(|_| clipboard_allowed);
        if let Some(clipboard) = &clipboard {
            clipboard.settle(SETTLE).await;
        }
        info!(
            "Portal session started, keyboard input authorised{} (session: {handle})",
            match (clipboard_asked, clipboard.is_some()) {
                (true, true) => ", clipboard too",
                (true, false) => ", clipboard switched off",
                (false, _) => "",
            }
        );

        Ok(Self {
            keys: Keys::new(PortalKeys {
                remote_desktop: remote_desktop.clone(),
                handle: handle.clone(),
            }),
            remote_desktop,
            handle,
            clipboard_asked,
            clipboard,
            closed,
            watcher,
        })
    }

    /// Whether the desktop has closed the session.
    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// The session's clipboard, when the user allowed it.
    pub(crate) fn clipboard(&self) -> Option<&Clipboard> {
        self.clipboard.as_ref()
    }

    /// Press the key that types `keysym`, and release it, each after the
    /// portal answered the last call: see [`crate::portal::keys`].
    ///
    /// # Errors
    ///
    /// When a call fails. The key is released even then.
    pub(crate) async fn tap_keysym(&self, keysym: i32) -> Result<()> {
        self.keys.tap(Key::Keysym(keysym)).await
    }

    /// Press Ctrl+Insert, which copies in the focused app.
    ///
    /// Not Ctrl+C: in a terminal that interrupts the program running there.
    /// Ctrl+Insert copies in GTK, Qt, Firefox and Chromium, and a terminal
    /// gets an escape sequence from it, not an interrupt.
    ///
    /// The keys are the session's own virtual keyboard, not the user's, so a
    /// keyboard without an Insert key (a laptop, a compact or a Mac keyboard)
    /// does not matter. Each is sent the way that can't miss:
    /// 1. Control by its keysym. GNOME looks the keysym up in the keymap and
    ///    presses whichever key has it, which with `ctrl:swapcaps` is Caps
    ///    Lock: the Control key's own keycode would toggle Caps Lock there.
    /// 2. Insert by its evdev keycode, which needs no lookup: GNOME drops a
    ///    keysym it finds on no key of the current layout. xkb's `pc` symbols,
    ///    which every layout's keymap includes, put Insert on that key. So it
    ///    was in each keymap tried: us, de, fr and gb, their Mac variants, the
    ///    Mac models, and us plus ru.
    ///
    /// Each key waits for the portal's answer before the next is sent: an
    /// Insert that overtook its Control would switch the app to overwrite
    /// mode instead of copying.
    ///
    /// # Errors
    ///
    /// When a key cannot be sent. Both are released even then.
    pub(crate) async fn press_copy(&self) -> Result<()> {
        self.keys
            .chord(&[Key::Keysym(KEYSYM_CONTROL), Key::Keycode(EVDEV_INSERT)])
            .await
    }

    /// Close the session. Its users open a new one when they next need it.
    /// A key still down is released first: GNOME leaves it down when the
    /// session ends.
    async fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        self.keys.release_held().await;
        let closed = async {
            let session = zbus::Proxy::new(
                self.remote_desktop.connection(),
                PORTAL_BUS,
                self.handle.as_ref(),
                SESSION_IFACE,
            )
            .await?;
            session.call::<_, _, ()>("Close", &()).await
        };
        if let Err(e) = closed.await {
            debug!("Closing the portal session {}: {e}", self.handle);
        }
    }
}

/// Whether a new session should ask for the clipboard: when the portal
/// offers it and the compositor has no data-control protocol, which reads
/// the clipboard with no dialog. Elsewhere asking would only add a switch to
/// the dialog that nothing uses.
async fn wants_clipboard(conn: &zbus::Connection) -> bool {
    if !clipboard::offered(conn).await {
        return false;
    }
    let data_control = tokio::task::spawn_blocking(clipboard::compositor_has_data_control)
        .await
        .unwrap_or(true);
    debug!("Compositor data-control protocol: {data_control}");
    !data_control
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
    let mut options = HashMap::<&str, Variant<'_>>::new();
    options.insert("handle_token", Variant::from(token.as_str()));
    options.insert(
        "session_handle_token",
        Variant::from(session_token.as_str()),
    );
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
