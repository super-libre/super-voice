// SPDX-License-Identifier: GPL-3.0-only
//! `super-voice-consent`: the consent dialog the daemon shows when a client
//! asks for a token: a libcosmic window ([`linux`]). macOS asks through
//! `osascript` instead (see the engine's `spawn_consent_dialog`), and Windows
//! has no dialog yet, so there this binary only says so and fails.

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
fn main() -> cosmic::iced::Result {
    linux::main()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("super-voice-consent: there is no consent dialog here yet");
    std::process::exit(1);
}
