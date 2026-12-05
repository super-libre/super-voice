// SPDX-License-Identifier: GPL-3.0-only
//! The app's update, run the way the app runs it: in a process that never
//! installed a TLS crypto provider. A test binary of its own, because the
//! provider is global to a process, and the updater's unit tests install
//! one.

use futures_util::StreamExt;
use super_voice_app_core::updater::{UpdateRunEvent, run_update_stream};
use super_voice_shared::models::self_update::InstallerAsset;

/// Pressing Update downloaded the installer with an HTTPS client, which
/// panicked with "No rustls crypto provider is configured" and took the app
/// down. The run must end with an event instead: here a refused checksum,
/// since the mock serves bytes that don't match it.
#[tokio::test]
async fn an_update_runs_in_a_process_with_no_tls_setup() {
    let cache = tempfile::tempdir().unwrap();
    // SAFETY: this test binary has one test, so no other thread reads the
    // environment while it is set.
    unsafe { std::env::set_var("XDG_CACHE_HOME", cache.path()) };

    let mut server = mockito::Server::new_async().await;
    server
        .mock("GET", "/super-voice-install")
        .with_status(200)
        .with_body("not the installer")
        .create_async()
        .await;
    let asset = InstallerAsset {
        name: "super-voice-install".to_string(),
        url: format!("{}/super-voice-install", server.url()),
        size: 17,
        sha256: "0".repeat(64),
    };

    let events: Vec<UpdateRunEvent> = run_update_stream(asset, "v0.3.0".to_string())
        .collect()
        .await;

    assert!(
        events
            .iter()
            .any(|e| matches!(e, UpdateRunEvent::Failed(m) if m == "installer checksum mismatch")),
        "{events:?}"
    );
}
