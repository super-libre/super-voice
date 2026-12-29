// SPDX-License-Identifier: GPL-3.0-only
//! The text the read method names: the highlighted text or the clipboard.
//!
//! On Wayland the highlighted text is the primary selection, and the clipboard
//! is the regular selection. The daemon has no window, and a client without
//! keyboard focus cannot read either through the core protocols. The
//! data-control protocol (`ext_data_control_v1`, or wlroots'
//! `zwlr_data_control_v1`) is for exactly this kind of client, and COSMIC offers
//! both. The daemon's unit waits for `WAYLAND_DISPLAY`, so the session is there
//! to connect to.
//!
//! GNOME offers no data-control protocol. There the clipboard is read through
//! the desktop portal instead, on the daemon's `RemoteDesktop` session
//! (`portal::remote_desktop`), which the user allows once, in the same dialog
//! as typing. The portal has no primary selection, so the highlighted text is
//! copied, the way a Mac's is: the clipboard is saved, Ctrl+Insert is
//! pressed through the session, the copy is read, and the session puts the
//! saved clipboard back by owning it with the same content. Ctrl+Insert, not
//! Ctrl+C, which in a terminal interrupts the program running there. The
//! session's keyboard is a virtual one, so the user's keyboard needs no
//! Insert key (`portal::remote_desktop::Session::press_copy`).
//!
//! A Mac has no primary selection. The highlighted text is asked of
//! Accessibility first: the focused element's selected text. Many apps
//! (browsers, Electron apps) don't answer, so then it is copied: the
//! clipboard is saved, ⌘C is sent to the frontmost app, the copy is read, and
//! the clipboard is put back. The clipboard itself is the general pasteboard.
//! The daemon holds Device Control (Accessibility before macOS 27), which both
//! the question and the key press need.
//!
//! Windows has no primary selection either, and is read as a Mac is: UI
//! Automation is asked first, then the selection is copied. With Ctrl+Insert,
//! as on GNOME, once the user has let go of the shortcut's keys, since theirs
//! and the daemon's are one stream there. A password field is not read.

use super_voice_shared::models::read_method::ReadMethod;

/// Why the text could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    /// The daemon may not read the selection: Device Control (Accessibility
    /// before macOS 27) is switched off for it. The user switches it on.
    NotAllowed,
    /// Another app has secure keyboard entry on (a password field), so the
    /// ⌘C that copies the selection would not reach the app.
    SecureInput,
    /// Anything else, and why.
    Failed(String),
}

impl std::fmt::Display for ReadError {
    /// What the user is told: for the two they can fix, how.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAllowed => f.write_str(NOT_ALLOWED),
            Self::SecureInput => f.write_str(SECURE_INPUT),
            Self::Failed(detail) => f.write_str(detail),
        }
    }
}

/// How long the app that owns the text has to hand it over. An app that never
/// does would otherwise hold the request open for good. On Windows the wait for
/// the user to let go of the shortcut's keys, up to 10 seconds, is part of it.
const READ_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(if cfg!(windows) { 15 } else { 5 });

/// Read the text `method` names, or `None` when there is none: nothing
/// selected or copied, or only something that is not text, like an image.
///
/// Reads at most `max_bytes`; the caller decides what more than that means.
/// Through data-control where the compositor offers it, and through the
/// desktop portal where it does not (see the module docs). The first read
/// through the portal may wait on the desktop's permission dialog.
///
/// # Errors
///
/// When there is no way to read it here, the user did not allow the portal
/// to, or the transfer fails.
#[cfg(target_os = "linux")]
pub async fn read(method: ReadMethod, max_bytes: u64) -> Result<Option<String>, ReadError> {
    match blocking(move || read_data_control(method, max_bytes)).await? {
        Ok(text) => Ok(text),
        Err(DataControl::Missing(why)) => {
            log::debug!("No data-control protocol ({why}), reading through the desktop portal");
            read_portal(method, max_bytes).await
        }
        Err(DataControl::Failed(why)) => Err(ReadError::Failed(why)),
    }
}

/// Why data-control did not read the text.
#[cfg(target_os = "linux")]
enum DataControl {
    /// The session has no data-control protocol, so the portal is tried.
    Missing(String),
    /// It has one, and the read failed.
    Failed(String),
}

/// The text `method` names, through the data-control protocol. Blocks until
/// the app that owns the text has written it.
#[cfg(target_os = "linux")]
fn read_data_control(method: ReadMethod, max_bytes: u64) -> Result<Option<String>, DataControl> {
    use std::io::Read;
    use wl_clipboard_rs::paste::{self, ClipboardType, MimeType, Seat};

    let clipboard = match method {
        ReadMethod::Selection => ClipboardType::Primary,
        ReadMethod::Clipboard => ClipboardType::Regular,
    };
    let pipe = match paste::get_contents(clipboard, Seat::Unspecified, MimeType::Text) {
        Ok((pipe, _)) => pipe,
        Err(paste::Error::ClipboardEmpty | paste::Error::NoMimeType) => return Ok(None),
        Err(e) if crate::portal::clipboard::lacks_data_control(&e) => {
            return Err(DataControl::Missing(e.to_string()));
        }
        Err(e) => return Err(DataControl::Failed(e.to_string())),
    };
    let mut bytes = Vec::new();
    pipe.take(max_bytes)
        .read_to_end(&mut bytes)
        .map_err(|e| DataControl::Failed(e.to_string()))?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok((!text.trim().is_empty()).then_some(text))
}

/// The text `method` names, through the desktop portal: the clipboard as it
/// is, or the selection copied with Ctrl+Insert. See the module docs.
#[cfg(target_os = "linux")]
async fn read_portal(method: ReadMethod, max_bytes: u64) -> Result<Option<String>, ReadError> {
    // Outside the read's own timeout: opening the session may wait on the
    // user, in the desktop's dialog.
    let session = crate::portal::remote_desktop::shared()
        .clipboard_session()
        .await
        .map_err(|e| ReadError::Failed(e.to_string()))?;
    let runtime = tokio::runtime::Handle::current();
    let read = blocking(move || {
        let screen = super::portal_screen::PortalScreen::new(session, runtime, max_bytes);
        let _in_use = screen.begin();
        match method {
            ReadMethod::Selection => read_selection(&screen, PORTAL_COPY_WAIT),
            ReadMethod::Clipboard => Ok(screen.clipboard_text().map(|text| (text, Way::Clipboard))),
        }
    })
    .await??;
    Ok(finish(method, read, max_bytes))
}

/// See the module docs: Accessibility first, then a copy, for the
/// selection; the general pasteboard for the clipboard.
///
/// # Errors
///
/// [`ReadError::SecureInput`] when another app has secure keyboard entry on
/// and Accessibility had no selected text, since then no key reaches the app
/// to copy it; [`ReadError::NotAllowed`] when the daemon lacks Device Control.
#[cfg(target_os = "macos")]
pub async fn read(method: ReadMethod, max_bytes: u64) -> Result<Option<String>, ReadError> {
    blocking(move || read_mac(method, max_bytes)).await?
}

/// [`read`], blocking until the app that owns the text has written it.
#[cfg(target_os = "macos")]
fn read_mac(method: ReadMethod, max_bytes: u64) -> Result<Option<String>, ReadError> {
    let desktop = super::mac_screen::Desktop;
    let read = match method {
        // Without the permission Accessibility answers nothing and the key
        // press goes nowhere, which would read as nothing selected.
        ReadMethod::Selection if crate::output::keyboard::typing_allowed_here() == Some(false) => {
            return Err(ReadError::NotAllowed);
        }
        ReadMethod::Selection => read_selection(&desktop, COPY_WAIT)?,
        ReadMethod::Clipboard => desktop.clipboard_text().map(|text| (text, Way::Clipboard)),
    };
    Ok(finish(method, read, max_bytes))
}

/// See the module docs: UI Automation first, then a copy, for the selection.
/// A password field reads as nothing selected.
///
/// # Errors
///
/// [`ReadError::Failed`] when the user held the shortcut's keys all along, so
/// nothing could be copied.
#[cfg(windows)]
pub async fn read(method: ReadMethod, max_bytes: u64) -> Result<Option<String>, ReadError> {
    blocking(move || read_windows(method, max_bytes)).await?
}

/// [`read`], blocking until the app that owns the text has written it.
#[cfg(windows)]
fn read_windows(method: ReadMethod, max_bytes: u64) -> Result<Option<String>, ReadError> {
    // One at a time: a second read would save the first one's copy as what the
    // user had on the clipboard.
    static READING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _reading = READING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let read = match method {
        ReadMethod::Selection => {
            let desktop = super::windows_screen::Desktop::now(max_bytes);
            if desktop.in_password_field() {
                log::info!("The focus is in a password field, so nothing is read");
                return Ok(None);
            }
            read_selection(&desktop, COPY_WAIT)?
        }
        ReadMethod::Clipboard => {
            super::windows_screen::clipboard_text().map(|text| (text, Way::Clipboard))
        }
    };
    Ok(finish(method, read, max_bytes))
}

/// Run `work`, which blocks on the app that owns the text, off the async
/// runtime, for at most [`READ_TIMEOUT`].
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ReadError> {
    match tokio::time::timeout(READ_TIMEOUT, tokio::task::spawn_blocking(work)).await {
        Ok(Ok(done)) => Ok(done),
        Ok(Err(e)) => Err(ReadError::Failed(e.to_string())),
        Err(_) => Err(ReadError::Failed(
            "the app holding the text did not hand it over".to_string(),
        )),
    }
}

/// The text a copy or the clipboard gave, cut to `max_bytes`, and said in
/// the log by which way it came. `None` for nothing, or only blanks.
fn finish(method: ReadMethod, read: Option<(String, Way)>, max_bytes: u64) -> Option<String> {
    let Some((text, way)) = read else {
        log::info!("Found no text in the {method}");
        return None;
    };
    // Which way, never what: the text is the user's.
    log::info!("Read the {method} {way}");
    let text = at_most(text, max_bytes);
    (!text.trim().is_empty()).then_some(text)
}

/// How long the frontmost app has to answer ⌘C: what a person waits for a
/// shortcut without noticing. An app that takes longer counts as having
/// nothing selected.
#[cfg(target_os = "macos")]
const COPY_WAIT: std::time::Duration = std::time::Duration::from_millis(300);

/// [`COPY_WAIT`] on Windows. Longer, since a copy that comes after it is left
/// on the clipboard, in place of what the user had there.
#[cfg(windows)]
const COPY_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// [`COPY_WAIT`] through the portal. The key press and the news of the copy
/// each pass through the portal and the compositor, three processes more
/// than on a Mac.
#[cfg(target_os = "linux")]
const PORTAL_COPY_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// How often the clipboard is looked at while the copy is awaited.
const COPY_POLL: std::time::Duration = std::time::Duration::from_millis(10);

/// What the daemon says when it lacks the permission the selection needs.
/// No colon: an error's message is cut at the first one before it is sent.
pub(crate) const NOT_ALLOWED: &str = "Super Voice is not allowed to read the selected text. Switch on \
     Super Voice under Device Control (called Accessibility before macOS 27), in System \
     Settings › Privacy & Security.";

/// What the daemon says when it would have to copy but may not. No colon,
/// as [`NOT_ALLOWED`].
pub(crate) const SECURE_INPUT: &str = "Another app has secure keyboard entry on, so nothing was copied. \
     Select the text in an app without it, or copy it and read the clipboard.";

/// What a selection is copied through: on a Mac Accessibility, the general
/// pasteboard and ⌘C; on GNOME the portal's clipboard and Ctrl+Insert; on
/// Windows UI Automation, the clipboard and Ctrl+Insert. A trait so the order
/// the daemon tries them in, and that the clipboard is put back, are tested on
/// every platform.
pub(crate) trait Screen {
    /// What the clipboard held before a copy, to put back after it.
    type Saved;
    /// The focused element's selected text, as Accessibility has it. `None`
    /// when the app does not say.
    fn selected_text(&self) -> Option<String>;
    /// Whether another app has secure keyboard entry on, which drops the ⌘C.
    fn secure_input_on(&self) -> bool;
    /// Wait until a key sent now reaches the app as it is. Only Windows has to
    /// wait: until the user lets go of the shortcut's keys.
    ///
    /// # Errors
    /// When they still hold them after all the time they had.
    fn wait_for_the_user(&self) -> Result<(), String> {
        Ok(())
    }
    /// The clipboard's change count, which moves on every write to it.
    fn change_count(&self) -> isize;
    /// Everything on the clipboard now.
    fn save_clipboard(&self) -> Self::Saved;
    /// Put `saved` back on the clipboard, in place of what is there.
    fn restore_clipboard(&self, saved: Self::Saved);
    /// The clipboard's text, if it has any.
    fn clipboard_text(&self) -> Option<String>;
    /// Send ⌘C (Ctrl+Insert on Linux and Windows) to the frontmost app.
    ///
    /// # Errors
    /// When the key press could not be made.
    fn post_copy(&self) -> Result<(), String>;
}

/// The way the text came, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// Accessibility had it: on Windows, UI Automation.
    Accessibility,
    /// Copied with ⌘C, the clipboard put back after.
    Copied,
    /// The clipboard, as it was.
    Clipboard,
}

impl std::fmt::Display for Way {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Accessibility => "through Accessibility",
            Self::Copied => "by copying it, then putting the clipboard back",
            Self::Clipboard => "from the clipboard",
        })
    }
}

/// The selection, and the way it came: Accessibility's selected text, or
/// else a copy, unless secure keyboard entry would drop the ⌘C.
fn read_selection<S: Screen>(
    screen: &S,
    wait: std::time::Duration,
) -> Result<Option<(String, Way)>, ReadError> {
    if let Some(text) = screen
        .selected_text()
        .filter(|text| !text.trim().is_empty())
    {
        return Ok(Some((text, Way::Accessibility)));
    }
    if screen.secure_input_on() {
        return Err(ReadError::SecureInput);
    }
    Ok(copy_selection(screen, wait)
        .map_err(ReadError::Failed)?
        .map(|text| (text, Way::Copied)))
}

/// Copy the selection with ⌘C and read it, then put back what the clipboard
/// held when the key went out. `None` when the clipboard did not change within
/// `wait`: nothing selected, or an app that copies nothing. What it held is
/// put back only when something wrote to it, so a copy that never came leaves
/// it as it was.
fn copy_selection<S: Screen>(
    screen: &S,
    wait: std::time::Duration,
) -> Result<Option<String>, String> {
    // Before the clipboard is saved: what the user copies meanwhile is theirs.
    screen.wait_for_the_user()?;
    let saved = screen.save_clipboard();
    // Counted after saving, just before the key: only a change after it is
    // the copy. Through the portal, word of an earlier change can still be
    // on its way while the clipboard is saved.
    let before = screen.change_count();
    screen.post_copy()?;
    let deadline = std::time::Instant::now() + wait;
    let mut written = false;
    let mut text = None;
    loop {
        // An app may clear the clipboard first and write the text after, so
        // the count moving is not yet the text being there.
        if screen.change_count() != before {
            written = true;
            text = screen.clipboard_text();
            if text.is_some() {
                break;
            }
        }
        if std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(COPY_POLL);
    }
    if written {
        screen.restore_clipboard(saved);
    }
    Ok(text)
}

/// `text`, cut to at most `max_bytes` where a character ends.
fn at_most(mut text: String, max_bytes: u64) -> String {
    let mut end = usize::try_from(max_bytes)
        .unwrap_or(usize::MAX)
        .min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    /// A Mac's screen, made up: what Accessibility says, what an app copies
    /// on ⌘C and how many looks later, and what the clipboard holds.
    #[derive(Default)]
    struct FakeScreen {
        selected: Option<String>,
        secure_input: bool,
        /// The user never lets go of the shortcut's keys.
        held: bool,
        /// What someone copies while the daemon waits for the user to let go.
        copied_meanwhile: Option<String>,
        /// What the frontmost app copies, if anything, and after how many
        /// looks at the clipboard.
        copies: Option<(String, u32)>,
        clipboard: RefCell<Option<String>>,
        count: Cell<isize>,
        posted: Cell<bool>,
        looks: Cell<u32>,
        restored: Cell<bool>,
        /// Word of an earlier change arrives while the clipboard is saved,
        /// as the portal's can.
        late_change: bool,
    }

    impl FakeScreen {
        fn with_clipboard(text: &str) -> Self {
            Self {
                clipboard: RefCell::new(Some(text.to_string())),
                ..Self::default()
            }
        }
    }

    impl Screen for FakeScreen {
        type Saved = Option<String>;
        fn selected_text(&self) -> Option<String> {
            self.selected.clone()
        }
        fn secure_input_on(&self) -> bool {
            self.secure_input
        }
        fn wait_for_the_user(&self) -> Result<(), String> {
            if let Some(text) = &self.copied_meanwhile {
                *self.clipboard.borrow_mut() = Some(text.clone());
                self.count.set(self.count.get() + 1);
            }
            if self.held {
                return Err("still held".to_string());
            }
            Ok(())
        }
        fn change_count(&self) -> isize {
            // The app writes the copy once it has been looked for enough.
            if self.posted.get()
                && let Some((copy, after)) = &self.copies
            {
                let looks = self.looks.get() + 1;
                self.looks.set(looks);
                if looks == *after {
                    *self.clipboard.borrow_mut() = Some(copy.clone());
                    self.count.set(self.count.get() + 1);
                }
            }
            self.count.get()
        }
        fn save_clipboard(&self) -> Option<String> {
            if self.late_change {
                self.count.set(self.count.get() + 1);
            }
            self.clipboard.borrow().clone()
        }
        fn restore_clipboard(&self, saved: Option<String>) {
            *self.clipboard.borrow_mut() = saved;
            self.count.set(self.count.get() + 1);
            self.restored.set(true);
        }
        fn clipboard_text(&self) -> Option<String> {
            self.clipboard.borrow().clone()
        }
        fn post_copy(&self) -> Result<(), String> {
            self.posted.set(true);
            Ok(())
        }
    }

    const WAIT: Duration = Duration::from_millis(100);

    /// Text Accessibility has is read with no key pressed and the clipboard
    /// left alone.
    #[test]
    fn accessibility_is_asked_first() {
        let screen = FakeScreen {
            selected: Some("Hello there.".into()),
            copies: Some(("copied".into(), 1)),
            ..FakeScreen::with_clipboard("before")
        };
        assert_eq!(
            read_selection(&screen, WAIT),
            Ok(Some(("Hello there.".into(), Way::Accessibility)))
        );
        assert!(!screen.posted.get());
        assert_eq!(screen.clipboard_text().as_deref(), Some("before"));
    }

    /// An app that says nothing, or nothing but blanks, is copied from, and
    /// the clipboard holds what it held before afterwards.
    #[test]
    fn without_accessibility_the_selection_is_copied_and_the_clipboard_put_back() {
        for selected in [None, Some("  ".to_string())] {
            let screen = FakeScreen {
                selected,
                copies: Some(("From a browser.".into(), 3)),
                ..FakeScreen::with_clipboard("before")
            };
            assert_eq!(
                read_selection(&screen, WAIT),
                Ok(Some(("From a browser.".into(), Way::Copied)))
            );
            assert!(screen.posted.get());
            assert!(screen.restored.get());
            assert_eq!(screen.clipboard_text().as_deref(), Some("before"));
        }
    }

    /// With secure keyboard entry on no ⌘C is sent, and the daemon says why.
    #[test]
    fn secure_input_stops_the_copy() {
        let screen = FakeScreen {
            secure_input: true,
            copies: Some(("secret".into(), 1)),
            ..FakeScreen::with_clipboard("before")
        };
        assert_eq!(read_selection(&screen, WAIT), Err(ReadError::SecureInput));
        assert!(!screen.posted.get());
        assert!(!screen.restored.get());
        assert_eq!(screen.clipboard_text().as_deref(), Some("before"));
    }

    /// While the user holds the shortcut's keys, no copy key is sent: with
    /// them it would be another key. The clipboard is left alone.
    #[test]
    fn nothing_is_copied_while_the_shortcuts_keys_are_held() {
        let screen = FakeScreen {
            held: true,
            copies: Some(("Copied.".into(), 1)),
            ..FakeScreen::with_clipboard("before")
        };
        assert_eq!(
            read_selection(&screen, WAIT),
            Err(ReadError::Failed("still held".into()))
        );
        assert!(!screen.posted.get());
        assert!(!screen.restored.get());
        assert_eq!(screen.clipboard_text().as_deref(), Some("before"));
    }

    /// What is copied while the daemon waits for the user to let go is not
    /// the selection's copy, and is what the clipboard gets back.
    #[test]
    fn a_copy_made_during_the_wait_is_kept() {
        let selection = FakeScreen {
            copied_meanwhile: Some("Copied meanwhile.".into()),
            copies: Some(("The selection.".into(), 1)),
            ..FakeScreen::with_clipboard("before")
        };
        let nothing = FakeScreen {
            copied_meanwhile: Some("Copied meanwhile.".into()),
            ..FakeScreen::with_clipboard("before")
        };
        for (screen, read) in [
            (selection, Some(("The selection.".into(), Way::Copied))),
            (nothing, None),
        ] {
            assert_eq!(read_selection(&screen, WAIT), Ok(read));
            assert_eq!(
                screen.clipboard_text().as_deref(),
                Some("Copied meanwhile.")
            );
        }
    }

    /// Nothing selected: the clipboard never changes, nothing is read, and
    /// nothing is written back to it.
    #[test]
    fn a_copy_that_never_comes_is_nothing_to_read() {
        let screen = FakeScreen::with_clipboard("before");
        assert_eq!(read_selection(&screen, WAIT), Ok(None));
        assert!(screen.posted.get());
        assert!(!screen.restored.get());
        assert_eq!(screen.clipboard_text().as_deref(), Some("before"));
    }

    /// A change heard of while the clipboard is saved came before the key,
    /// so it is not the copy: with nothing selected, nothing is read, and
    /// the clipboard is left alone.
    #[test]
    fn a_change_before_the_key_is_not_the_copy() {
        let screen = FakeScreen {
            late_change: true,
            ..FakeScreen::with_clipboard("before")
        };
        assert_eq!(read_selection(&screen, WAIT), Ok(None));
        assert!(screen.posted.get());
        assert!(!screen.restored.get());
    }

    /// An empty clipboard is put back empty.
    #[test]
    fn an_empty_clipboard_stays_empty() {
        let screen = FakeScreen {
            copies: Some(("Copied.".into(), 1)),
            ..FakeScreen::default()
        };
        assert_eq!(
            copy_selection(&screen, WAIT),
            Ok(Some("Copied.".to_string()))
        );
        assert_eq!(screen.clipboard_text(), None);
    }

    /// The two refusals the user can fix say how, in a message the daemon's
    /// error path keeps whole: it cuts a message at its first colon.
    #[test]
    fn the_refusals_the_user_fixes_say_how() {
        assert!(ReadError::NotAllowed.to_string().contains("Device Control"));
        assert!(
            ReadError::SecureInput
                .to_string()
                .contains("secure keyboard entry")
        );
        for message in [NOT_ALLOWED, SECURE_INPUT] {
            assert!(!message.contains(':'), "{message}");
        }
        assert_eq!(ReadError::Failed("no bus".into()).to_string(), "no bus");
    }

    /// The log says which way the text came, in words.
    #[test]
    fn each_way_is_said_in_the_log() {
        assert_eq!(Way::Accessibility.to_string(), "through Accessibility");
        assert_eq!(
            Way::Copied.to_string(),
            "by copying it, then putting the clipboard back"
        );
        assert_eq!(Way::Clipboard.to_string(), "from the clipboard");
    }

    #[test]
    fn text_is_cut_where_a_character_ends() {
        assert_eq!(at_most("héllo".to_string(), 2), "h");
        assert_eq!(at_most("héllo".to_string(), 3), "hé");
        assert_eq!(at_most("hi".to_string(), 10), "hi");
    }
}
