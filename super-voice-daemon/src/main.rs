// SPDX-License-Identifier: GPL-3.0-only
//! `super-voice-daemon`, the service both features run in.

// A background service, not a console program: no console window comes up
// with it. Its log goes to a file there (`super_voice_shared::logging`).
#![cfg_attr(windows, windows_subsystem = "windows")]

use anyhow::Result;

#[tokio::main]
async fn main() -> Result<()> {
    // Started by the daemon itself to ask macOS whether it may record: answer
    // and exit, before anything a serving daemon does (see `self_check`).
    if let Some(code) = super_voice_daemon::input::microphone::answer_check() {
        std::process::exit(code);
    }
    // The same for typing.
    if let Some(code) = super_voice_daemon::output::keyboard::answer_check() {
        std::process::exit(code);
    }
    super_voice_daemon::install_crypto_provider();
    super_voice_daemon::run().await?;
    Ok(())
}
