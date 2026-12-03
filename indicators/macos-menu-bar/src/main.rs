// SPDX-License-Identifier: GPL-3.0-only
//! `super-voice-menu-bar`: Super Voice's item in the macOS menu bar, the
//! counterpart of the COSMIC applet.
//!
//! A program of its own, with no Dock icon, rather than part of the app: an
//! app with a Dock icon can't show a status item's menu over another app's
//! full-screen Space. A launch agent runs it from login
//! (`launchd/org.superlibre.super-voice.menu-bar.plist`), from the app
//! bundle's `Contents/Helpers`, and the app registers that agent while its
//! "Show in the menu bar" setting is on.

mod bundle;
#[cfg(target_os = "macos")]
mod i18n;
#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
fn main() {
    macos::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("super-voice-menu-bar is Super Voice's macOS menu bar item; it runs only on macOS.");
    std::process::exit(1);
}
