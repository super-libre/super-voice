// SPDX-License-Identifier: GPL-3.0-only
//! `super-voice-consent`: the consent dialog the daemon shows when a client
//! asks for a token. On Linux a libcosmic window ([`linux`]), on Windows the
//! system's own task dialog ([`windows`]); both ask the same question in the
//! same words ([`request`]). macOS asks through `osascript` instead (see the
//! engine's `spawn_consent_dialog`), so there this binary only says so and
//! fails.

// A dialog, not a console program: no console window comes up with it.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(target_os = "linux", windows))]
mod request;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
fn main() -> cosmic::iced::Result {
    linux::main()
}

#[cfg(windows)]
fn main() {
    windows::main();
}

#[cfg(not(any(target_os = "linux", windows)))]
fn main() {
    eprintln!("super-voice-consent: the daemon asks for consent through osascript here");
    std::process::exit(1);
}
