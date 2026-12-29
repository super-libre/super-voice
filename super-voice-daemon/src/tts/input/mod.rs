// SPDX-License-Identifier: GPL-3.0-only
//! Where text to speech takes text from the screen. The twin of
//! [`crate::output`], which puts speech to text's text on it.

#[cfg(target_os = "macos")]
mod mac_screen;
#[cfg(target_os = "linux")]
mod portal_screen;
pub mod screen_text;
#[cfg(windows)]
mod windows_screen;
