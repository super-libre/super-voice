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
//! A Mac has no primary selection. The highlighted text is asked of
//! Accessibility first: the focused element's selected text. Many apps
//! (browsers, Electron apps) don't answer, so then it is copied: the
//! clipboard is saved, ⌘C is sent to the frontmost app, the copy is read, and
//! the clipboard is put back. The clipboard itself is the general pasteboard.
//! The daemon holds Device Control (Accessibility before macOS 27), which both
//! the question and the key press need.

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

/// Read the text `method` names, or `None` when there is none: nothing
/// selected or copied, or only something that is not text, like an image.
///
/// Reads at most `max_bytes`; the caller decides what more than that means.
/// Blocks until the app that owns the text has written it, so call it off the
/// async runtime.
///
/// # Errors
///
/// When there is no Wayland session, the compositor offers no data-control
/// protocol, or the transfer fails.
#[cfg(target_os = "linux")]
pub fn read(method: ReadMethod, max_bytes: u64) -> Result<Option<String>, ReadError> {
    use std::io::Read;
    use wl_clipboard_rs::paste::{self, ClipboardType, MimeType, Seat};

    let clipboard = match method {
        ReadMethod::Selection => ClipboardType::Primary,
        ReadMethod::Clipboard => ClipboardType::Regular,
    };
    let pipe = match paste::get_contents(clipboard, Seat::Unspecified, MimeType::Text) {
        Ok((pipe, _)) => pipe,
        Err(paste::Error::ClipboardEmpty | paste::Error::NoMimeType) => return Ok(None),
        Err(e) => return Err(ReadError::Failed(e.to_string())),
    };
    let mut bytes = Vec::new();
    pipe.take(max_bytes)
        .read_to_end(&mut bytes)
        .map_err(|e| ReadError::Failed(e.to_string()))?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok((!text.trim().is_empty()).then_some(text))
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
pub fn read(method: ReadMethod, max_bytes: u64) -> Result<Option<String>, ReadError> {
    let desktop = super::mac_screen::Desktop;
    let read = match method {
        // Without the permission Accessibility answers nothing and the key
        // press goes nowhere, which would read as nothing selected.
        ReadMethod::Selection if crate::output::keyboard::typing_allowed() == Some(false) => {
            return Err(ReadError::NotAllowed);
        }
        ReadMethod::Selection => read_selection(&desktop, COPY_WAIT)?,
        ReadMethod::Clipboard => desktop.clipboard_text().map(|text| (text, Way::Clipboard)),
    };
    let Some((text, way)) = read else {
        log::info!("Found no text in the {method}");
        return Ok(None);
    };
    // Which way, never what: the text is the user's.
    log::info!("Read the {method} {way}");
    let text = at_most(text, max_bytes);
    Ok((!text.trim().is_empty()).then_some(text))
}

/// Only Wayland and macOS have the selection and clipboard this reads.
///
/// # Errors
///
/// Always.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn read(_method: ReadMethod, _max_bytes: u64) -> Result<Option<String>, ReadError> {
    Err(ReadError::Failed(
        "reading the screen's text is not supported on this platform".to_string(),
    ))
}

/// How long the frontmost app has to answer ⌘C: what a person waits for a
/// shortcut without noticing. An app that takes longer counts as having
/// nothing selected.
#[cfg(target_os = "macos")]
const COPY_WAIT: std::time::Duration = std::time::Duration::from_millis(300);

/// How often the clipboard is looked at while the copy is awaited.
#[cfg(any(target_os = "macos", test))]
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

/// What a Mac's selection is read through: Accessibility, the general
/// pasteboard and ⌘C. A trait so the order the daemon tries them in, and
/// that the clipboard is put back, are tested on every platform.
#[cfg(any(target_os = "macos", test))]
pub(crate) trait Screen {
    /// What the clipboard held before a copy, to put back after it.
    type Saved;
    /// The focused element's selected text, as Accessibility has it. `None`
    /// when the app does not say.
    fn selected_text(&self) -> Option<String>;
    /// Whether another app has secure keyboard entry on, which drops the ⌘C.
    fn secure_input_on(&self) -> bool;
    /// The clipboard's change count, which moves on every write to it.
    fn change_count(&self) -> isize;
    /// Everything on the clipboard now.
    fn save_clipboard(&self) -> Self::Saved;
    /// Put `saved` back on the clipboard, in place of what is there.
    fn restore_clipboard(&self, saved: Self::Saved);
    /// The clipboard's text, if it has any.
    fn clipboard_text(&self) -> Option<String>;
    /// Send ⌘C to the frontmost app.
    ///
    /// # Errors
    /// When the key press could not be made.
    fn post_copy(&self) -> Result<(), String>;
}

/// The way the text came, for the log.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// Accessibility had it.
    Accessibility,
    /// Copied with ⌘C, the clipboard put back after.
    Copied,
    /// The clipboard, as it was.
    Clipboard,
}

#[cfg(any(target_os = "macos", test))]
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
#[cfg(any(target_os = "macos", test))]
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
/// held. `None` when the clipboard did not change within `wait`: nothing
/// selected, or an app that copies nothing. What it held is put back only
/// when something wrote to it, so a copy that never came leaves it as it was.
#[cfg(any(target_os = "macos", test))]
fn copy_selection<S: Screen>(
    screen: &S,
    wait: std::time::Duration,
) -> Result<Option<String>, String> {
    let before = screen.change_count();
    let saved = screen.save_clipboard();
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
#[cfg(any(target_os = "macos", test))]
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
        /// What the frontmost app copies, if anything, and after how many
        /// looks at the clipboard.
        copies: Option<(String, u32)>,
        clipboard: RefCell<Option<String>>,
        count: Cell<isize>,
        posted: Cell<bool>,
        looks: Cell<u32>,
        restored: Cell<bool>,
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
