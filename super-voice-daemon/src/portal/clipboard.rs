// SPDX-License-Identifier: GPL-3.0-only
//! The `Clipboard` portal, on the daemon's `RemoteDesktop` session: how the
//! daemon reads the clipboard on a desktop whose compositor offers no
//! data-control protocol, such as GNOME.
//!
//! The portal reaches the clipboard only, never the primary selection, and
//! only through a session that asked for it before it started
//! (`RequestClipboard`), which adds a switch to the desktop's permission
//! dialog. The session hears every change of owner (`SelectionOwnerChanged`),
//! reads the clipboard through a pipe (`SelectionRead`), and can own it
//! itself (`SetSelection`): it then hands its content to whoever pastes, one
//! `SelectionTransfer` at a time, until something else is copied.
//!
//! GNOME says who owns the clipboard as the session starts, but that first
//! word can arrive before the portal counts the session as having the
//! clipboard, and be dropped. KDE never says it: it speaks only of changes
//! after the session asked for the clipboard. So until the next change the
//! owner's types are unknown ([`Owner::mime_types`] is `None`), not taken for
//! an empty clipboard.
//!
//! A portal answers a read at once, with a pipe the owner then writes into.
//! KDE's never answers a read of a type nobody offers, an empty clipboard
//! included. So a read of a type the owner is not known to offer waits for
//! that answer only briefly ([`UNOFFERED_ANSWER_WAIT`]).

use crate::portal::PORTAL_BUS;
use crate::portal::PORTAL_PATH;
use anyhow::{Context, Result};
use futures::StreamExt;
use log::{debug, warn};
use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const CLIPBOARD_IFACE: &str = "org.freedesktop.portal.Clipboard";

/// How long a call may take.
const TIMEOUT: Duration = Duration::from_secs(5);

/// How long a read of a type the owner is not known to offer may wait for
/// the portal's answer. One that offers it is answered within milliseconds;
/// KDE leaves one nobody offers unanswered (see the module docs), and the
/// whole read of the selection must not wait on it.
const UNOFFERED_ANSWER_WAIT: Duration = Duration::from_millis(500);

/// The types an app copies text as, in the order they are read in. GTK and
/// Qt apps offer the first; X11 apps, through Xwayland, the X11 names.
pub(crate) const TEXT_TYPES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];

/// X11's bookkeeping targets, which an X11 owner may list beside its real
/// types. They hold nothing worth keeping.
const X11_TARGETS: [&str; 5] = ["TARGETS", "TIMESTAMP", "MULTIPLE", "SAVE_TARGETS", "DELETE"];

/// Whether the portal offers the `Clipboard` interface: it does when the
/// desktop's portal backend implements it. GNOME's and KDE's do, COSMIC's
/// does not.
pub(crate) async fn offered(conn: &zbus::Connection) -> bool {
    let Ok(proxy) = zbus::Proxy::new(conn, PORTAL_BUS, PORTAL_PATH, CLIPBOARD_IFACE).await else {
        return false;
    };
    match tokio::time::timeout(TIMEOUT, proxy.get_property::<u32>("version")).await {
        Ok(Ok(version)) => {
            debug!("Clipboard portal: version {version}");
            true
        }
        Ok(Err(e)) => {
            debug!("Clipboard portal: not offered ({e})");
            false
        }
        Err(_) => {
            debug!("Clipboard portal: no answer");
            false
        }
    }
}

/// Whether the compositor offers a data-control protocol, which reads the
/// clipboard with no portal and no dialog. Blocks on a Wayland round trip.
pub(crate) fn compositor_has_data_control() -> bool {
    use wl_clipboard_rs::paste::{self, ClipboardType, Seat};
    match paste::get_mime_types(ClipboardType::Regular, Seat::Unspecified) {
        Ok(_) => true,
        Err(e) => !lacks_data_control(&e),
    }
}

/// Whether `e` says the session has no data-control protocol to read
/// through: the compositor does not offer one, or there is no Wayland
/// session to ask. Then the portal is the way left.
pub(crate) fn lacks_data_control(e: &wl_clipboard_rs::paste::Error) -> bool {
    use wl_clipboard_rs::paste::Error;
    matches!(
        e,
        Error::MissingProtocol { .. } | Error::WaylandConnection(_) | Error::SocketOpenError(_)
    )
}

/// Ask for the clipboard on the session at `handle`. Before `Start`, which
/// then shows the dialog's switch for it.
pub(crate) async fn request(conn: &zbus::Connection, handle: &OwnedObjectPath) -> Result<()> {
    let proxy = zbus::Proxy::new(conn, PORTAL_BUS, PORTAL_PATH, CLIPBOARD_IFACE)
        .await
        .context("Failed to create Clipboard proxy")?;
    let options = HashMap::<&str, Value<'_>>::new();
    tokio::time::timeout(
        TIMEOUT,
        proxy.call::<_, _, ()>("RequestClipboard", &(handle.as_ref(), options)),
    )
    .await
    .context("The clipboard portal did not answer")?
    .context("RequestClipboard failed")
}

/// Who owns the clipboard, as the portal last said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Owner {
    /// How many times the owner has changed. Moves on every change, so a copy
    /// is seen even when the app that owned the clipboard copies again.
    pub changes: u64,
    /// The types the owner offers, empty when nothing owns the clipboard.
    /// `None` until the portal has said (see the module docs).
    pub mime_types: Option<Vec<String>>,
    /// Whether this session owns it: it put content back after a copy.
    pub ours: bool,
}

impl Owner {
    /// How long the portal may take to answer a read of `mime_type`: at
    /// most [`UNOFFERED_ANSWER_WAIT`] unless the owner is known to offer it.
    fn answer_wait(&self, mime_type: &str) -> Duration {
        let offered = self
            .mime_types
            .as_ref()
            .is_some_and(|types| types.iter().any(|kind| kind == mime_type));
        if offered {
            TIMEOUT
        } else {
            UNOFFERED_ANSWER_WAIT
        }
    }

    /// The owner after a `SelectionOwnerChanged` carrying `options`. No
    /// `mime_types` means nothing owns the clipboard now.
    fn changed(&self, options: &HashMap<String, OwnedValue>) -> Self {
        let mime_types = options
            .get("mime_types")
            .and_then(|v| Vec::<String>::try_from(v.try_clone().ok()?).ok())
            .unwrap_or_default();
        let ours = options
            .get("session_is_owner")
            .and_then(|v| bool::try_from(v.try_clone().ok()?).ok())
            .unwrap_or(false);
        Self {
            changes: self.changes + 1,
            mime_types: Some(mime_types),
            ours,
        }
    }
}

/// Content by type, as the clipboard holds it.
pub(crate) type Contents = Vec<(String, Vec<u8>)>;

/// The bytes `contents` holds as `mime_type`.
fn content_for(contents: &Contents, mime_type: &str) -> Option<Vec<u8>> {
    contents
        .iter()
        .find(|(kind, _)| kind == mime_type)
        .map(|(_, bytes)| bytes.clone())
}

/// Whether a type an owner lists holds content, rather than X11's
/// bookkeeping.
pub(crate) fn holds_content(mime_type: &str) -> bool {
    !X11_TARGETS.contains(&mime_type)
}

/// The type to read `offered` text as: the first of [`TEXT_TYPES`] it has.
pub(crate) fn text_type(offered: &[String]) -> Option<&'static str> {
    TEXT_TYPES
        .into_iter()
        .find(|kind| offered.iter().any(|o| o == kind))
}

/// The clipboard of one started session that was given it.
pub(crate) struct Clipboard {
    proxy: zbus::Proxy<'static>,
    handle: OwnedObjectPath,
    owner: watch::Receiver<Owner>,
    /// What the session hands over while it owns the clipboard.
    held: Arc<Mutex<Option<Contents>>>,
    /// Held across a whole read, copy included: the desktop refuses two reads
    /// at once, and two copies at once would put back each other's text.
    in_use: Mutex<()>,
    listeners: [tokio::task::JoinHandle<()>; 2],
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        for listener in &self.listeners {
            listener.abort();
        }
    }
}

impl Clipboard {
    /// Listen for the clipboard signals of the session at `handle`. Before
    /// `Start`, so the first word of who owns the clipboard has a listener.
    pub(crate) async fn listen(conn: &zbus::Connection, handle: &OwnedObjectPath) -> Result<Self> {
        let proxy = zbus::Proxy::new(conn, PORTAL_BUS, PORTAL_PATH, CLIPBOARD_IFACE)
            .await
            .context("Failed to create Clipboard proxy")?;
        let mut owner_changes = proxy
            .receive_signal("SelectionOwnerChanged")
            .await
            .context("Failed to listen for clipboard owners")?;
        let mut transfers = proxy
            .receive_signal("SelectionTransfer")
            .await
            .context("Failed to listen for clipboard transfers")?;

        let (owner_tx, owner) = watch::channel(Owner::default());
        let held: Arc<Mutex<Option<Contents>>> = Arc::default();

        let ours = handle.clone();
        let dropped = Arc::clone(&held);
        let owners = tokio::spawn(async move {
            while let Some(signal) = owner_changes.next().await {
                let Ok((session, options)) = signal
                    .body()
                    .deserialize::<(OwnedObjectPath, HashMap<String, OwnedValue>)>()
                else {
                    continue;
                };
                if session != ours {
                    continue;
                }
                let before = owner_tx.borrow().clone();
                let after = before.changed(&options);
                // Something else was copied over what the session put back:
                // nobody can paste it any more.
                if before.ours && !after.ours {
                    lock(&dropped).take();
                }
                // The types only, never the content: that is the user's.
                debug!(
                    "Clipboard owner changed (types {:?}, ours: {})",
                    after.mime_types.as_deref().unwrap_or_default(),
                    after.ours
                );
                owner_tx.send_replace(after);
            }
        });

        let ours = handle.clone();
        let served = Arc::clone(&held);
        let answerer = proxy.clone();
        let handovers = tokio::spawn(async move {
            while let Some(signal) = transfers.next().await {
                let Ok((session, mime_type, serial)) = signal
                    .body()
                    .deserialize::<(OwnedObjectPath, String, u32)>()
                else {
                    continue;
                };
                if session != ours {
                    continue;
                }
                let content = lock(&served)
                    .as_ref()
                    .and_then(|c| content_for(c, &mime_type));
                // Apart, so a paste that reads slowly holds up no other.
                tokio::spawn(hand_over(answerer.clone(), ours.clone(), serial, content));
            }
        });

        Ok(Self {
            proxy,
            handle: handle.clone(),
            owner,
            held,
            in_use: Mutex::new(()),
            listeners: [owners, handovers],
        })
    }

    /// Who owns the clipboard now.
    pub(crate) fn owner(&self) -> Owner {
        self.owner.borrow().clone()
    }

    /// Wait, at most `wait`, for the desktop's first word of who owns the
    /// clipboard, once the session has started. GNOME sends it as the
    /// session starts, and it can arrive after `Start` has answered: read in
    /// the middle of a copy, it would pass for the copy. Nothing comes when
    /// nothing owns the clipboard, or when the word was lost (see the module
    /// docs), so the wait is short.
    pub(crate) async fn settle(&self, wait: Duration) {
        let mut owner = self.owner.clone();
        if tokio::time::timeout(wait, owner.changed()).await.is_err() {
            debug!("No word yet of who owns the clipboard");
        }
    }

    /// What the session hands over while it owns the clipboard.
    pub(crate) fn held(&self) -> Option<Contents> {
        lock(&self.held).clone()
    }

    /// Take the clipboard for one read, copy included. See `in_use`.
    pub(crate) fn begin(&self) -> MutexGuard<'_, ()> {
        self.in_use.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The clipboard's content as `mime_type`, at most `max_bytes` of it,
    /// waiting at most `wait` for the owner to hand it over.
    ///
    /// # Errors
    ///
    /// When nothing owns the clipboard, the session owns it, the owner does
    /// not offer `mime_type`, or it does not hand the content over in time.
    pub(crate) async fn read(
        &self,
        mime_type: &str,
        max_bytes: u64,
        wait: Duration,
    ) -> Result<Vec<u8>> {
        let fd: zbus::zvariant::OwnedFd = tokio::time::timeout(
            self.owner().answer_wait(mime_type),
            self.proxy
                .call("SelectionRead", &(self.handle.as_ref(), mime_type)),
        )
        .await
        .context("The clipboard portal did not answer")?
        .context("SelectionRead failed")?;
        read_pipe(fd.into(), max_bytes, wait)
            .await
            .context("Reading the clipboard failed")
    }

    /// Own the clipboard with `contents`, handing each type over to whoever
    /// pastes it until something else is copied. No types empties it.
    ///
    /// # Errors
    ///
    /// When the portal refuses.
    pub(crate) async fn offer(&self, contents: Contents) -> Result<()> {
        let types: Vec<String> = contents.iter().map(|(kind, _)| kind.clone()).collect();
        // Held before the session owns the clipboard: a paste can ask the
        // moment it does.
        *lock(&self.held) = Some(contents);
        let mut options = HashMap::<&str, Value<'_>>::new();
        options.insert("mime_types", Value::from(types));
        let set = tokio::time::timeout(
            TIMEOUT,
            self.proxy
                .call::<_, _, ()>("SetSelection", &(self.handle.as_ref(), options)),
        )
        .await
        .context("The clipboard portal did not answer")
        .and_then(|set| set.context("SetSelection failed"));
        if set.is_err() {
            // Not the owner after all: nothing will ask for it.
            lock(&self.held).take();
        }
        set
    }
}

/// Answer one `SelectionTransfer`: write `content` into the pipe the portal
/// gives, or say there is none.
async fn hand_over(
    proxy: zbus::Proxy<'static>,
    handle: OwnedObjectPath,
    serial: u32,
    content: Option<Vec<u8>>,
) {
    let written = match content {
        Some(bytes) => {
            let wrote = async {
                let fd: zbus::zvariant::OwnedFd = proxy
                    .call("SelectionWrite", &(handle.as_ref(), serial))
                    .await
                    .context("SelectionWrite failed")?;
                write_pipe(fd.into(), &bytes).await
            };
            match wrote.await {
                Ok(()) => true,
                Err(e) => {
                    warn!("Could not hand over the clipboard: {e:#}");
                    false
                }
            }
        }
        None => false,
    };
    if let Err(e) = proxy
        .call::<_, _, ()>("SelectionWriteDone", &(handle.as_ref(), serial, written))
        .await
    {
        debug!("SelectionWriteDone failed: {e}");
    }
}

/// What `fd`, the read end of a pipe, holds until its writer closes it: at
/// most `max_bytes`, and only what comes within `wait`.
async fn read_pipe(fd: OwnedFd, max_bytes: u64, wait: Duration) -> Result<Vec<u8>> {
    let pipe = tokio::net::unix::pipe::Receiver::from_owned_fd(fd)?;
    let mut bytes = Vec::new();
    tokio::time::timeout(wait, pipe.take(max_bytes).read_to_end(&mut bytes))
        .await
        .context("The app holding the clipboard did not hand it over")??;
    Ok(bytes)
}

/// Write `bytes` into `fd`, the write end of a pipe, and close it.
async fn write_pipe(fd: OwnedFd, bytes: &[u8]) -> Result<()> {
    let mut pipe = tokio::net::unix::pipe::Sender::from_owned_fd(fd)?;
    pipe.write_all(bytes).await?;
    Ok(())
}

/// `mutex`'s guard, poisoned or not: what it guards stays whole.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(mime_types: Option<&[&str]>, ours: Option<bool>) -> HashMap<String, OwnedValue> {
        let mut options = HashMap::new();
        if let Some(types) = mime_types {
            let types: Vec<String> = types.iter().map(ToString::to_string).collect();
            options.insert(
                "mime_types".to_string(),
                OwnedValue::try_from(Value::from(types)).unwrap(),
            );
        }
        if let Some(ours) = ours {
            options.insert(
                "session_is_owner".to_string(),
                OwnedValue::try_from(Value::from(ours)).unwrap(),
            );
        }
        options
    }

    /// Every change counts, the types are kept, and whether the session
    /// owns the clipboard is read from the portal's word for it.
    #[test]
    fn an_owner_change_is_counted_and_kept() {
        let start = Owner::default();
        assert_eq!(start.mime_types, None);

        let copied = start.changed(&options(Some(&["text/plain;charset=utf-8"]), Some(false)));
        assert_eq!(copied.changes, 1);
        assert_eq!(
            copied.mime_types.as_deref(),
            Some(&["text/plain;charset=utf-8".to_string()][..])
        );
        assert!(!copied.ours);

        let put_back = copied.changed(&options(Some(&["text/html"]), Some(true)));
        assert_eq!(put_back.changes, 2);
        assert!(put_back.ours);
    }

    /// A read is waited on in full only for a type the owner is known to
    /// offer. Before the portal has said what it offers, after it said
    /// nothing owns the clipboard, or for a type it does not offer, KDE's
    /// portal never answers, so the wait is short.
    #[test]
    fn only_an_offered_type_is_waited_on_in_full() {
        let unknown = Owner::default();
        assert_eq!(
            unknown.answer_wait("text/plain;charset=utf-8"),
            UNOFFERED_ANSWER_WAIT
        );

        let empty = unknown.changed(&options(None, None));
        assert_eq!(
            empty.answer_wait("text/plain;charset=utf-8"),
            UNOFFERED_ANSWER_WAIT
        );

        let text = unknown.changed(&options(Some(&["text/plain"]), Some(false)));
        assert_eq!(text.answer_wait("text/plain"), TIMEOUT);
        assert_eq!(
            text.answer_wait("text/plain;charset=utf-8"),
            UNOFFERED_ANSWER_WAIT
        );
    }

    /// An owner that leaves (its app quit) leaves an empty clipboard, not an
    /// unknown one.
    #[test]
    fn no_types_is_an_empty_clipboard() {
        let gone = Owner::default().changed(&options(None, None));
        assert_eq!(gone.mime_types, Some(Vec::new()));
        assert!(!gone.ours);
    }

    #[test]
    fn text_is_read_as_the_best_type_offered() {
        let offered = |types: &[&str]| types.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(
            text_type(&offered(&[
                "text/html",
                "text/plain",
                "text/plain;charset=utf-8"
            ])),
            Some("text/plain;charset=utf-8")
        );
        assert_eq!(
            text_type(&offered(&["TARGETS", "STRING", "UTF8_STRING"])),
            Some("UTF8_STRING")
        );
        assert_eq!(text_type(&offered(&["image/png"])), None);
        assert_eq!(text_type(&[]), None);
    }

    #[test]
    fn x11_bookkeeping_holds_no_content() {
        assert!(!holds_content("TARGETS"));
        assert!(!holds_content("TIMESTAMP"));
        assert!(holds_content("UTF8_STRING"));
        assert!(holds_content("image/png"));
    }

    #[test]
    fn content_is_found_by_its_exact_type() {
        let contents: Contents = vec![
            ("text/plain".to_string(), b"plain".to_vec()),
            ("text/html".to_string(), b"<b>html</b>".to_vec()),
        ];
        assert_eq!(
            content_for(&contents, "text/html"),
            Some(b"<b>html</b>".to_vec())
        );
        assert_eq!(content_for(&contents, "image/png"), None);
    }

    /// A missing protocol, or no Wayland session at all, sends the read to
    /// the portal. A failure of a compositor that has the protocol does not.
    #[test]
    fn only_a_missing_protocol_falls_back() {
        use wl_clipboard_rs::paste::Error;
        assert!(lacks_data_control(&Error::MissingProtocol {
            name: "ext_data_control_manager_v1",
            version: 1,
        }));
        assert!(lacks_data_control(&Error::SocketOpenError(
            std::io::Error::other("no socket")
        )));
        assert!(!lacks_data_control(&Error::PrimarySelectionUnsupported));
        assert!(!lacks_data_control(&Error::ClipboardEmpty));
        assert!(!lacks_data_control(&Error::NoSeats));
    }

    /// A pipe is read to its end, cut at the limit.
    #[tokio::test]
    async fn a_pipe_is_read_to_its_end_and_cut_at_the_limit() {
        let (reader, mut writer) = std::io::pipe().unwrap();
        std::io::Write::write_all(&mut writer, b"Hello there.").unwrap();
        drop(writer);
        let read = read_pipe(reader.into(), 5, Duration::from_secs(1)).await;
        assert_eq!(read.unwrap(), b"Hello");

        let (reader, mut writer) = std::io::pipe().unwrap();
        std::io::Write::write_all(&mut writer, b"Hi.").unwrap();
        drop(writer);
        let read = read_pipe(reader.into(), 100, Duration::from_secs(1)).await;
        assert_eq!(read.unwrap(), b"Hi.");
    }

    /// An owner that never closes its end is given up on, rather than
    /// holding the read open for good.
    #[tokio::test]
    async fn a_pipe_that_never_ends_is_given_up_on() {
        let (reader, writer) = std::io::pipe().unwrap();
        let read = read_pipe(reader.into(), 100, Duration::from_millis(50)).await;
        assert!(read.is_err());
        drop(writer);
    }

    /// What is written reaches the other end whole.
    #[tokio::test]
    async fn a_pipe_is_written_whole() {
        let (reader, writer) = std::io::pipe().unwrap();
        let bytes = vec![7u8; 200_000];
        let reading = tokio::spawn(read_pipe(reader.into(), u64::MAX, Duration::from_secs(5)));
        write_pipe(writer.into(), &bytes).await.unwrap();
        assert_eq!(reading.await.unwrap().unwrap(), bytes);
    }
}
