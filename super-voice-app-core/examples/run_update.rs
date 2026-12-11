// SPDX-License-Identifier: GPL-3.0-only
//! Run an update the way the app's Update button does, with no window:
//! the same `updater::run_update_stream`, which downloads the installer,
//! checks it against its SHA-256, runs it with `--non-interactive
//! --json-progress --version=<tag>` and reads its progress. Each event is
//! printed as it comes.
//!
//! For trying an update against releases that are not published, a stand-in
//! GitHub API on this machine, say, which the installer reaches through
//! `GITHUB_API_BASE`:
//!
//! ```text
//! run_update <installer url> <installer sha256> <tag>
//! ```

use futures_util::StreamExt as _;
use super_voice_app_core::updater::{UpdateRunEvent, run_update_stream};
use super_voice_shared::models::self_update::InstallerAsset;

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [url, sha256, tag] = args.as_slice() else {
        eprintln!("usage: run_update <installer url> <installer sha256> <tag>");
        return std::process::ExitCode::from(2);
    };
    super_engine_forge::install_crypto_provider();
    let name = url.rsplit('/').next().unwrap_or("installer").to_string();
    let asset = InstallerAsset {
        name,
        url: url.clone(),
        size: 0,
        sha256: sha256.clone(),
    };
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let finished_ok = runtime.block_on(async {
        let mut events = std::pin::pin!(run_update_stream(asset, tag.clone()));
        let mut ok = false;
        while let Some(event) = events.next().await {
            println!("{event:?}");
            if let UpdateRunEvent::Finished { exit_ok, .. } = event {
                ok = exit_ok;
            }
        }
        ok
    });
    if finished_ok {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
