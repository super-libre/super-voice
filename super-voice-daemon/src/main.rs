// SPDX-License-Identifier: GPL-3.0-only
use anyhow::Result;

#[tokio::main]
async fn main() -> Result<()> {
    // Started by the daemon itself to ask macOS whether it may record: answer
    // and exit, before anything a serving daemon does.
    if let Some(code) = super_voice_daemon::input::microphone::answer_check() {
        std::process::exit(code);
    }
    super_voice_daemon::install_crypto_provider();
    super_voice_daemon::run().await?;
    Ok(())
}
