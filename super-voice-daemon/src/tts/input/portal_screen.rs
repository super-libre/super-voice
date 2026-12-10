// SPDX-License-Identifier: GPL-3.0-only
//! The desktop portal's half of [`super::screen_text`], for a compositor with
//! no data-control protocol (GNOME): the clipboard of the daemon's
//! `RemoteDesktop` session, and Ctrl+Insert pressed through it.
//!
//! The portal has no primary selection and no Accessibility to ask, so the
//! selection is always copied. Putting the clipboard back means the session
//! owning it with what it held, and handing that over to whoever pastes until
//! something else is copied. Only what could be read is put back: every type
//! the owner offered, within [`SAVE_LIMIT`].
//!
//! [`super::screen_text::Screen`] is synchronous, for the Mac's sake, and the
//! portal is not: each call here blocks on the runtime, from the blocking
//! thread the read runs on.

use super::screen_text::Screen;
use crate::portal::clipboard::{Clipboard, Contents, Owner, TEXT_TYPES, holds_content, text_type};
use crate::portal::remote_desktop::Session;
use log::{debug, warn};
use std::sync::{Arc, MutexGuard};
use std::time::Duration;

/// The most the clipboard may hold for it to be put back after a copy. More
/// is left as the copy, rather than held in the daemon's memory.
const SAVE_LIMIT: u64 = 32 * 1024 * 1024;

/// How long the app that owns the clipboard has to hand one type over.
const HANDOVER_WAIT: Duration = Duration::from_secs(1);

/// What the clipboard held before a copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Saved {
    /// Its content, by type. Empty when nothing owned the clipboard.
    Known(Contents),
    /// Not known: too much, or nothing the owner offered could be read. It is
    /// not put back, and the copy stays on the clipboard.
    Unknown,
}

/// The portal's screen, as [`super::screen_text`] reads it.
pub(super) struct PortalScreen {
    session: Arc<Session>,
    runtime: tokio::runtime::Handle,
    max_bytes: u64,
}

impl PortalScreen {
    /// The screen of `session`, which has the clipboard, read at most
    /// `max_bytes` at a time. Its calls block on `runtime`, so it is used off
    /// the runtime, on a blocking thread.
    pub(super) fn new(
        session: Arc<Session>,
        runtime: tokio::runtime::Handle,
        max_bytes: u64,
    ) -> Self {
        Self {
            session,
            runtime,
            max_bytes,
        }
    }

    fn clipboard(&self) -> Option<&Clipboard> {
        self.session.clipboard()
    }

    /// Take the clipboard for the whole read: the desktop refuses two reads
    /// at once.
    pub(super) fn begin(&self) -> Option<MutexGuard<'_, ()>> {
        self.clipboard().map(Clipboard::begin)
    }
}

impl Screen for PortalScreen {
    type Saved = Saved;

    /// The portal has no Accessibility to ask.
    fn selected_text(&self) -> Option<String> {
        None
    }

    /// Only a Mac has secure keyboard entry.
    fn secure_input_on(&self) -> bool {
        false
    }

    fn change_count(&self) -> isize {
        self.clipboard().map_or(0, |c| {
            isize::try_from(c.owner().changes).unwrap_or(isize::MAX)
        })
    }

    fn save_clipboard(&self) -> Saved {
        let Some(clipboard) = self.clipboard() else {
            return Saved::Unknown;
        };
        save(&clipboard.owner(), clipboard.held(), |kind, limit| {
            self.runtime
                .block_on(clipboard.read(kind, limit, HANDOVER_WAIT))
        })
    }

    fn restore_clipboard(&self, saved: Saved) {
        let Some(clipboard) = self.clipboard() else {
            return;
        };
        match saved {
            Saved::Known(contents) => {
                if let Err(e) = self.runtime.block_on(clipboard.offer(contents)) {
                    warn!("Could not put the clipboard back after copying the selection: {e:#}");
                }
            }
            Saved::Unknown => {
                warn!(
                    "The clipboard was not put back after copying the selection: what it held could not be kept"
                );
            }
        }
    }

    fn clipboard_text(&self) -> Option<String> {
        let clipboard = self.clipboard()?;
        let owner = clipboard.owner();
        let bytes = if owner.ours {
            // The desktop does not let a session read what it owns, and it
            // holds that itself.
            let held = clipboard.held()?;
            let types: Vec<String> = held.iter().map(|(kind, _)| kind.clone()).collect();
            let kind = text_type(&types)?;
            held.into_iter().find(|(k, _)| k == kind)?.1
        } else {
            let kind = match &owner.mime_types {
                Some(types) => text_type(types)?,
                // Not told yet: ask for text, and an owner without it hands
                // over nothing.
                None => TEXT_TYPES[0],
            };
            match self
                .runtime
                .block_on(clipboard.read(kind, self.max_bytes, HANDOVER_WAIT))
            {
                Ok(bytes) => bytes,
                Err(e) => {
                    debug!("No text on the clipboard: {e:#}");
                    return None;
                }
            }
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        (!text.is_empty()).then_some(text)
    }

    fn post_copy(&self) -> Result<(), String> {
        self.runtime
            .block_on(self.session.press_copy())
            .map_err(|e| format!("{e:#}"))
    }
}

/// What the clipboard holds, as `owner` describes it, to put back after a
/// copy. `held` is what the session itself hands over while it owns it, and
/// `read` reads one type, at most the limit it is given.
fn save(
    owner: &Owner,
    held: Option<Contents>,
    mut read: impl FnMut(&str, u64) -> anyhow::Result<Vec<u8>>,
) -> Saved {
    if owner.ours {
        return held.map_or(Saved::Unknown, Saved::Known);
    }
    let Some(types) = &owner.mime_types else {
        // Not told yet what the owner offers: keep its text, if it has any.
        // An owner without text, or no owner, can't be told from here, and
        // KDE's portal never answers then: the read gives up on it quickly.
        return match read(TEXT_TYPES[0], SAVE_LIMIT) {
            Ok(bytes) if !bytes.is_empty() && fits(&bytes, SAVE_LIMIT) => Saved::Known(
                TEXT_TYPES
                    .iter()
                    .map(|kind| ((*kind).to_string(), bytes.clone()))
                    .collect(),
            ),
            Ok(bytes) => {
                debug!(
                    "The clipboard's text could not be kept ({} bytes)",
                    bytes.len()
                );
                Saved::Unknown
            }
            Err(e) => {
                debug!("The clipboard's text could not be kept: {e:#}");
                Saved::Unknown
            }
        };
    };
    let mut contents = Contents::new();
    let mut left = SAVE_LIMIT;
    // Firefox lists some types twice. Each is read and offered once.
    let mut seen = std::collections::HashSet::new();
    for kind in types
        .iter()
        .filter(|kind| holds_content(kind) && seen.insert(kind.as_str()))
    {
        match read(kind, left) {
            Ok(bytes) if !fits(&bytes, left) => {
                debug!("The clipboard holds too much to keep");
                return Saved::Unknown;
            }
            Ok(bytes) => {
                left -= bytes.len() as u64;
                contents.push((kind.clone(), bytes));
            }
            Err(e) => debug!("Could not keep the clipboard's {kind}: {e:#}"),
        }
    }
    if contents.is_empty() && types.iter().any(|kind| holds_content(kind)) {
        return Saved::Unknown;
    }
    Saved::Known(contents)
}

/// Whether `bytes`, read with a limit of `limit`, is all there was. A read
/// that filled the limit may have been cut.
fn fits(bytes: &[u8], limit: u64) -> bool {
    (bytes.len() as u64) < limit
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner(types: Option<&[&str]>, ours: bool) -> Owner {
        Owner {
            changes: 1,
            mime_types: types.map(|t| t.iter().map(ToString::to_string).collect()),
            ours,
        }
    }

    /// A type listed twice, as Firefox lists some, is read and kept once.
    #[test]
    fn a_type_listed_twice_is_kept_once() {
        let mut asked = Vec::new();
        let saved = save(
            &owner(Some(&["text/plain", "text/html", "text/plain"]), false),
            None,
            |kind, _| {
                asked.push(kind.to_string());
                Ok(b"x".to_vec())
            },
        );
        assert_eq!(asked, ["text/plain", "text/html"]);
        let Saved::Known(contents) = saved else {
            panic!("kept");
        };
        assert_eq!(contents.len(), 2);
    }

    /// Every type the owner offers is kept, X11's bookkeeping left out.
    #[test]
    fn every_type_is_kept() {
        let mut asked = Vec::new();
        let saved = save(
            &owner(Some(&["text/html", "TARGETS", "text/plain"]), false),
            None,
            |kind, _| {
                asked.push(kind.to_string());
                Ok(format!("as {kind}").into_bytes())
            },
        );
        assert_eq!(asked, ["text/html", "text/plain"]);
        assert_eq!(
            saved,
            Saved::Known(vec![
                ("text/html".to_string(), b"as text/html".to_vec()),
                ("text/plain".to_string(), b"as text/plain".to_vec()),
            ])
        );
    }

    /// Nothing owning the clipboard is an empty clipboard, put back empty.
    #[test]
    fn an_empty_clipboard_is_kept_empty() {
        let saved = save(&owner(Some(&[]), false), None, |_, _| {
            panic!("nothing to read")
        });
        assert_eq!(saved, Saved::Known(Vec::new()));
    }

    /// What the session owns is what it holds: the desktop would refuse the
    /// read.
    #[test]
    fn what_the_session_owns_is_kept_from_what_it_holds() {
        let held = vec![("text/plain".to_string(), b"held".to_vec())];
        let saved = save(
            &owner(Some(&["text/plain"]), true),
            Some(held.clone()),
            |_, _| panic!("a session can't read what it owns"),
        );
        assert_eq!(saved, Saved::Known(held));
    }

    /// Too much is not kept, and so not put back.
    #[test]
    fn too_much_is_not_kept() {
        let saved = save(&owner(Some(&["image/png"]), false), None, |_, limit| {
            Ok(vec![0; usize::try_from(limit).unwrap()])
        });
        assert_eq!(saved, Saved::Unknown);
    }

    /// An owner that hands nothing over is not taken for an empty clipboard.
    #[test]
    fn an_owner_that_hands_nothing_over_is_unknown() {
        let saved = save(&owner(Some(&["image/png"]), false), None, |_, _| {
            Err(anyhow::anyhow!("no answer"))
        });
        assert_eq!(saved, Saved::Unknown);
    }

    /// Before the desktop has said what the owner offers, its text is kept
    /// under every text type; without text, nothing is known.
    #[test]
    fn an_owner_not_yet_described_keeps_its_text() {
        let saved = save(&owner(None, false), None, |kind, _| {
            assert_eq!(kind, "text/plain;charset=utf-8");
            Ok(b"Before.".to_vec())
        });
        let Saved::Known(contents) = saved else {
            panic!("the text is kept");
        };
        assert_eq!(contents.len(), TEXT_TYPES.len());
        assert!(contents.iter().all(|(_, bytes)| bytes == b"Before."));

        let saved = save(&owner(None, false), None, |_, _| Ok(Vec::new()));
        assert_eq!(saved, Saved::Unknown);
    }
}
