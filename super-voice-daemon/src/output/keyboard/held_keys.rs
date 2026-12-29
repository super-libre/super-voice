// SPDX-License-Identifier: GPL-3.0-only
//! Typing waits, on Windows, while the user holds a key that would change
//! what is typed.
//!
//! `SendInput` puts the daemon's keys in the same stream as the user's. With
//! Win and Alt still down from the shortcut, a typed letter reaches the app
//! in front as Win+Alt and that letter, and a typed space is Win+Alt+Space:
//! the shortcut again. The `MOD_NOREPEAT` the shortcut is registered with
//! leaves out only the repeats of the user's own Space.
//!
//! So every key the daemon sends waits until the user has let go of all of
//! these. The daemon doesn't let go of Win and Alt for them: the Space the
//! user still holds would then repeat into the app as text.
//!
//! A key that goes down in the instant between the look and the send is still
//! too late. Typing without a pause, that took 2 of 72 presses of Win.
//!
//! Only Windows waits. On macOS each event says it goes with no modifiers,
//! whatever the user holds, and Wayland tells no app which keys are down.

use anyhow::{Result, bail};
use std::time::{Duration, Instant};

/// How long a key waits for the user to let go. Words that waited longer are
/// not typed: a dictation's go to the clipboard.
#[cfg(not(test))]
pub const LIMIT: Duration = Duration::from_secs(10);
#[cfg(test)]
pub const LIMIT: Duration = Duration::from_millis(100);

/// How often the keys are looked at meanwhile.
const LOOK_EVERY: Duration = Duration::from_millis(5);

/// Wait until the user holds none of the keys.
///
/// # Errors
/// When they still hold one after [`LIMIT`].
pub fn wait() -> Result<()> {
    wait_while(any_down)
}

/// [`wait`], while `down` says one is down.
pub fn wait_while(down: impl Fn() -> bool) -> Result<()> {
    let deadline = Instant::now() + LIMIT;
    while down() {
        if Instant::now() >= deadline {
            bail!("a key such as Win, Alt, Ctrl or Shift was held down all along");
        }
        std::thread::sleep(LOOK_EVERY);
    }
    Ok(())
}

/// Whether the user holds a modifier or Space now. Space too: held on after
/// Win and Alt came up, it repeats into the app between the typed words.
#[cfg(windows)]
#[must_use]
pub fn any_down() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_SPACE,
    };
    // Win and Alt last, closest to the key that is sent next: with them a
    // letter does something in Windows itself.
    [VK_SPACE, VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
        .into_iter()
        // SAFETY: a plain query. The sign bit is set while the key is down.
        .any(|key| unsafe { GetAsyncKeyState(i32::from(key)) } < 0)
}

/// See the Windows one.
#[cfg(not(windows))]
#[must_use]
pub const fn any_down() -> bool {
    false
}
