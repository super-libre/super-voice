// SPDX-License-Identifier: GPL-3.0-only
//! Typing a character on Windows, as the key a person would press for it.
//!
//! Each character is one `SendInput` call: Shift down when the layout needs
//! it, the key down and up, Shift up. One call is one batch in the input
//! stream, so neither the user's own keys nor the target's reading of the
//! keyboard can come between Shift and the key. Sent as separate calls, as
//! enigo sends them, Notepad typed "Hello world" for "Hello World": it read
//! the second capital's key after Shift was already up.
//!
//! A character the layout has no key for, or reaches only with Ctrl or
//! Alt Gr, goes as itself (`KEYEVENTF_UNICODE`), down and up in one call.

use anyhow::{Result, bail};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MapVirtualKeyExW, SendInput, VK_CONTROL,
    VK_INSERT, VK_SHIFT, VkKeyScanExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

/// Type `c` into the focused window.
///
/// # Errors
/// When Windows takes none or only part of the batch, as when another
/// program's window that this process may not send to has the focus, or when
/// the user held a key such as Win all along ([`super::held_keys`]).
pub fn type_character(c: char) -> Result<()> {
    let layout = focused_layout();
    let mut units = [0u16; 2];
    let units = c.encode_utf16(&mut units);
    let mut batch = Vec::with_capacity(4);
    let keyed = match units {
        [unit] => layout_key(*unit, layout),
        _ => None,
    };
    if let Some((vk, shift)) = keyed {
        let shift_key = key(VK_SHIFT, layout);
        if shift {
            batch.push(shift_key[0]);
        }
        batch.extend(key(vk, layout));
        if shift {
            batch.push(shift_key[1]);
        }
    } else {
        for &unit in units.iter() {
            batch.push(event(0, unit, KEYEVENTF_UNICODE));
            batch.push(event(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
        }
    }
    send(&batch).map_err(|e| anyhow::anyhow!("Failed to type {c:?}: {e}"))
}

/// Press Ctrl+Insert in the app in front, which copies its selection, once the
/// user holds no key that would make it another. Not Ctrl+C, which in a
/// terminal with nothing selected interrupts the program running there.
///
/// # Errors
/// When the user held such a key all along, or as [`type_character`].
pub fn press_copy() -> Result<()> {
    let [ctrl_down, ctrl_up] = key(VK_CONTROL, focused_layout());
    // The Insert key itself: without the flag it is the number pad's 0.
    let insert = |flags| event(VK_INSERT, 0x52, KEYEVENTF_EXTENDEDKEY | flags);
    send(&[ctrl_down, insert(0), insert(KEYEVENTF_KEYUP), ctrl_up])
}

/// The keyboard layout of the window that has the focus: the one its keys
/// are read with, which can be another language's than the daemon's.
fn focused_layout() -> HKL {
    // SAFETY: plain queries; with no foreground window the thread is 0,
    // whose layout is this thread's own.
    unsafe {
        GetKeyboardLayout(GetWindowThreadProcessId(
            GetForegroundWindow(),
            std::ptr::null_mut(),
        ))
    }
}

/// The virtual key `layout` types `unit` with, and whether Shift goes with
/// it. `None` when the layout has no key for it, or needs Ctrl or Alt (Alt
/// Gr is both) as well.
fn layout_key(unit: u16, layout: HKL) -> Option<(u16, bool)> {
    // SAFETY: a plain query.
    let scan = unsafe { VkKeyScanExW(unit, layout) };
    let [vk, modifiers] = scan.to_le_bytes();
    // -1: no key. Bit 1 is Shift; 2 is Ctrl, 4 is Alt.
    if scan == -1 || modifiers & !1 != 0 {
        return None;
    }
    Some((u16::from(vk), modifiers & 1 != 0))
}

/// Key `vk` going down and coming up, with its scan code in `layout`.
fn key(vk: u16, layout: HKL) -> [INPUT; 2] {
    // SAFETY: a plain query.
    let scan = unsafe { MapVirtualKeyExW(u32::from(vk), MAPVK_VK_TO_VSC, layout) };
    let scan = u16::try_from(scan).unwrap_or(0);
    [event(vk, scan, 0), event(vk, scan, KEYEVENTF_KEYUP)]
}

fn event(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Send `batch` in one `SendInput` call, once the user holds no key that would
/// change it. Looked at here, right before the call, since a key that goes
/// down in between still changes the batch.
fn send(batch: &[INPUT]) -> Result<()> {
    let count = u32::try_from(batch.len())?;
    let size = i32::try_from(std::mem::size_of::<INPUT>())?;
    super::held_keys::wait()?;
    // SAFETY: `batch` is `count` initialized events of `size` bytes each.
    let sent = unsafe { SendInput(count, batch.as_ptr(), size) };
    if sent != count {
        bail!(
            "Windows took {sent} of {count} key events: {}",
            std::io::Error::last_os_error()
        );
    }
    Ok(())
}
