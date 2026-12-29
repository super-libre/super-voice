// SPDX-License-Identifier: GPL-3.0-only
//! Windows' half of [`super::screen_text`]: UI Automation's selected text,
//! the clipboard, and Ctrl+Insert as a key press.
//!
//! Windows' clipboard history (Win+V) keeps a copy that stays on the
//! clipboard for some 200 ms or more. The selection's copy is replaced within
//! some 10 ms, so it is not kept. What is put back in its place says to leave
//! it out: the history has it from when the user copied it.

use super::screen_text::Screen;
use std::time::Duration;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{GetEnhMetaFileBits, HENHMETAFILE, SetEnhMetaFileBits};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardFormatNameW, GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{
    CF_BITMAP, CF_ENHMETAFILE, CF_GDIOBJLAST, CF_METAFILEPICT, CF_OWNERDISPLAY, CF_PALETTE,
    CF_UNICODETEXT, CLIPBOARD_FORMAT,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationElement, IUIAutomationTextPattern,
    UIA_TextPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
};
use windows::core::{Result, w};

/// How long UI Automation waits on an app before giving up, in milliseconds.
/// Its default is longer than a person waits for the whole read.
const APP_TIMEOUT_MS: u32 = 1000;

/// How long another program may keep the clipboard open before it counts as
/// one the daemon can't have.
const CLIPBOARD_WAIT: Duration = Duration::from_millis(500);

/// The Windows desktop, as [`super::screen_text`] reads it: one read, on one
/// thread.
pub(super) struct Desktop {
    /// What has the focus, unless UI Automation doesn't say.
    focus: Option<IUIAutomationElement>,
    /// The most characters read from a selection.
    max_chars: i32,
    /// Last, so it is dropped after what it made.
    _com: Com,
}

/// COM on this thread, while it lives. `false` on a thread that had it
/// already, in the other threading model, which does as well.
struct Com(bool);

impl Com {
    fn start() -> Self {
        // SAFETY: no arguments but the model; `drop` undoes it.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: undoes this thread's own `CoInitializeEx`.
            unsafe { CoUninitialize() };
        }
    }
}

/// The element that has the focus.
fn focused() -> Result<IUIAutomationElement> {
    // SAFETY: COM runs on this thread, as `Desktop::now` started it.
    unsafe {
        let automation: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        automation.SetConnectionTimeout(APP_TIMEOUT_MS)?;
        automation.SetTransactionTimeout(APP_TIMEOUT_MS)?;
        automation.GetFocusedElement()
    }
}

impl Desktop {
    /// The desktop as it is now, a selection on it read up to `max_bytes`
    /// characters.
    pub(super) fn now(max_bytes: u64) -> Self {
        let com = Com::start();
        let focus = focused()
            .inspect_err(|e| log::debug!("UI Automation doesn't say what has the focus: {e}"))
            .ok();
        Self {
            focus,
            max_chars: i32::try_from(max_bytes).unwrap_or(i32::MAX),
            _com: com,
        }
    }

    /// Whether the focus is in a password field, or in one that doesn't say
    /// whether it is.
    pub(super) fn in_password_field(&self) -> bool {
        self.focus.as_ref().is_some_and(|focus| {
            // SAFETY: a query of a live element.
            unsafe { focus.CurrentIsPassword() }.map_or(true, windows::core::BOOL::as_bool)
        })
    }
}

/// The text selected in `element`, up to `max_chars` of each part. `None`
/// when it has no text, or none of it is selected.
fn selected_in(element: &IUIAutomationElement, max_chars: i32) -> Option<String> {
    // SAFETY: queries of live objects.
    let parts = unsafe {
        let pattern: IUIAutomationTextPattern =
            element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
        let ranges = pattern.GetSelection().ok()?;
        (0..ranges.Length().ok()?)
            .map(|i| Ok(ranges.GetElement(i)?.GetText(max_chars)?.to_string()))
            .collect::<Result<Vec<_>>>()
            .ok()?
    };
    Some(parts.join("\n")).filter(|text| !text.trim().is_empty())
}

/// The clipboard, open on this thread while it lives.
struct Clipboard;

#[expect(
    clippy::unused_self,
    reason = "a value of this type is what says the clipboard is open"
)]
impl Clipboard {
    /// Open it, for `owner` to write. `None` when another program keeps it
    /// open.
    fn open(owner: Option<HWND>) -> Option<Self> {
        let deadline = std::time::Instant::now() + CLIPBOARD_WAIT;
        // SAFETY: `owner` is a window of this thread; `drop` closes it.
        while unsafe { OpenClipboard(owner) }.is_err() {
            if std::time::Instant::now() >= deadline {
                log::debug!("Another program keeps the clipboard open");
                return None;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        Some(Self)
    }

    /// What it holds as `format`, as bytes.
    fn get(&self, format: u32) -> Option<Vec<u8>> {
        // SAFETY: the clipboard is open. It owns the data, which is only
        // read, before it is closed.
        unsafe {
            let data = GetClipboardData(format).ok()?;
            if format == number(CF_ENHMETAFILE) {
                let picture = HENHMETAFILE(data.0);
                let mut bytes = vec![0; GetEnhMetaFileBits(picture, None) as usize];
                GetEnhMetaFileBits(picture, Some(&mut bytes));
                return Some(bytes);
            }
            let memory = HGLOBAL(data.0);
            let at = GlobalLock(memory);
            if at.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(at.cast::<u8>(), GlobalSize(memory)).to_vec();
            let _ = GlobalUnlock(memory);
            Some(bytes)
        }
    }

    /// Put `bytes` on it as `format`.
    fn set(&self, format: u32, bytes: &[u8]) -> Result<()> {
        // SAFETY: the clipboard is open, emptied and owned by this thread's
        // window. The memory is this function's own until the clipboard
        // takes it.
        unsafe {
            if format == number(CF_ENHMETAFILE) {
                let picture = SetEnhMetaFileBits(bytes);
                SetClipboardData(format, Some(HANDLE(picture.0)))?;
                return Ok(());
            }
            let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
            let at = GlobalLock(memory);
            if !at.is_null() {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), at.cast::<u8>(), bytes.len());
                let _ = GlobalUnlock(memory);
            }
            SetClipboardData(format, Some(HANDLE(memory.0))).inspect_err(|_| {
                let _ = GlobalFree(Some(memory));
            })?;
            Ok(())
        }
    }

    /// Everything it holds that can be put back.
    fn contents(&self) -> Vec<(u32, Vec<u8>)> {
        // SAFETY: the clipboard is open.
        let next = |last: u32| Some(unsafe { EnumClipboardFormats(last) }).filter(|&f| f != 0);
        std::iter::successors(next(0), |&last| next(last))
            .filter(|&format| can_be_put_back(format))
            .filter_map(|format| Some((format, self.get(format)?)))
            .collect()
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: this thread opened it.
        if let Err(e) = unsafe { CloseClipboard() } {
            log::debug!("Could not close the clipboard: {e}");
        }
    }
}

fn number(format: CLIPBOARD_FORMAT) -> u32 {
    u32::from(format.0)
}

/// Whether what the clipboard holds as `format` can be copied and put back.
/// Not a bitmap, a palette or an old metafile, which are handles: Windows
/// makes them again from the forms of the same picture that are put back. Not
/// what only the app that copied can draw or read. And not `DataObject`, which
/// points OLE at that app for what the clipboard no longer has from it.
fn can_be_put_back(format: u32) -> bool {
    let handles = [CF_BITMAP, CF_PALETTE, CF_METAFILEPICT].map(number);
    let the_apps_own = number(CF_OWNERDISPLAY)..=number(CF_GDIOBJLAST);
    let mut name = [0; 16];
    // SAFETY: `name` is valid for writes. A predefined format has no name.
    let length = unsafe { GetClipboardFormatNameW(format, &mut name) };
    let name = &name[..usize::try_from(length).unwrap_or(0)];
    !handles.contains(&format)
        && !the_apps_own.contains(&format)
        && !name.iter().copied().eq("DataObject".encode_utf16())
}

impl Screen for Desktop {
    type Saved = Option<Vec<(u32, Vec<u8>)>>;

    /// The text selected in the element that has the focus. Not in what that
    /// is in: a web page can still have a selection elsewhere, which is not
    /// what a copy would copy, and which can be in a password field.
    fn selected_text(&self) -> Option<String> {
        selected_in(self.focus.as_ref()?, self.max_chars)
    }

    /// Only a Mac has secure keyboard entry.
    fn secure_input_on(&self) -> bool {
        false
    }

    fn wait_for_the_user(&self) -> std::result::Result<(), String> {
        crate::output::keyboard::wait_for_the_user().map_err(|e| e.to_string())
    }

    fn change_count(&self) -> isize {
        // SAFETY: no arguments and no preconditions.
        isize::try_from(unsafe { GetClipboardSequenceNumber() }).unwrap_or(isize::MAX)
    }

    fn save_clipboard(&self) -> Self::Saved {
        Clipboard::open(None).map(|clipboard| clipboard.contents())
    }

    fn restore_clipboard(&self, saved: Self::Saved) {
        if let Err(e) = put_back(saved) {
            log::warn!("Could not put the clipboard back after copying the selection: {e}");
        }
    }

    fn clipboard_text(&self) -> Option<String> {
        clipboard_text()
    }

    fn post_copy(&self) -> std::result::Result<(), String> {
        crate::output::keyboard::press_copy().map_err(|e| e.to_string())
    }
}

/// The clipboard's text, if it has any.
pub(super) fn clipboard_text() -> Option<String> {
    let bytes = Clipboard::open(None)?.get(number(CF_UNICODETEXT))?;
    let (units, _) = bytes.as_chunks();
    let units = units
        .iter()
        .map(|unit| u16::from_le_bytes(*unit))
        .take_while(|&unit| unit != 0);
    Some(
        char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect(),
    )
}

/// Empty the clipboard and put `saved` on it.
fn put_back(saved: Option<Vec<(u32, Vec<u8>)>>) -> std::result::Result<(), String> {
    let saved = saved.ok_or("what it held could not be read")?;
    // The clipboard is written for a window, so this makes one nobody sees.
    // SAFETY: `STATIC` is a class every process has.
    let window = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            None,
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    }
    .map_err(|e| e.to_string())?;
    let written = write(window, &saved);
    // SAFETY: this thread's own window. The clipboard keeps what it holds.
    if let Err(e) = unsafe { DestroyWindow(window) } {
        log::debug!("Could not close the clipboard's window: {e}");
    }
    written
}

/// [`put_back`], for `window`.
fn write(window: HWND, saved: &[(u32, Vec<u8>)]) -> std::result::Result<(), String> {
    let clipboard = Clipboard::open(Some(window)).ok_or("another program keeps it open")?;
    // SAFETY: the clipboard is open.
    unsafe { EmptyClipboard() }.map_err(|e| e.to_string())?;
    if saved.is_empty() {
        return Ok(());
    }
    let mut result = Ok(());
    for (format, bytes) in saved {
        if let Err(e) = clipboard.set(*format, bytes) {
            result = Err(format!("format {format}: {e}"));
        }
    }
    // Any data in this format keeps the rest out of the clipboard history and
    // off the user's other devices.
    // SAFETY: a constant name.
    let unlisted =
        unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
    if let Err(e) = clipboard.set(unlisted, &[0]) {
        log::debug!("The clipboard history may list again what was put back: {e}");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text, pictures and files are put back. What stands for them by handle,
    /// and what only the app that copied can read, is not.
    #[test]
    fn what_can_be_put_back() {
        // SAFETY: constant names.
        let (html, data_object) = unsafe {
            (
                RegisterClipboardFormatW(w!("HTML Format")),
                RegisterClipboardFormatW(w!("DataObject")),
            )
        };
        // Text, a DIB, files, and an enhanced metafile.
        for format in [13, 8, 15, 14, html] {
            assert!(can_be_put_back(format), "{format}");
        }
        for format in [2, 3, 9, 0x80, 0x82, 0x200, 0x3FF, data_object] {
            assert!(!can_be_put_back(format), "{format}");
        }
    }
}
