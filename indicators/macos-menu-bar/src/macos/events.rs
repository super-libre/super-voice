// SPDX-License-Identifier: GPL-3.0-only
//! What the daemon says as it happens: the core's event stream
//! (`super_voice_app_core::events`), read on a tokio runtime of the item's
//! own and handed to the main thread, where the item lives, through the main
//! dispatch queue.
//!
//! The stream heals itself when the daemon goes away and comes back. It ends
//! only when the user refuses the item, which, as one of Super Voice's own
//! clients in the app bundle, the daemon doesn't ask about.

use std::sync::LazyLock;

use dispatch2::DispatchQueue;
use futures_util::StreamExt as _;
use super_voice_app_core::events::{self, Event};

/// The runtime the stream is read on.
static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("super-voice-menu-bar")
        .enable_all()
        .build()
        .expect("the item's tokio runtime starts")
});

/// Read the daemon's events, and call `heard` with each on the main thread.
pub fn start(heard: fn(Event)) {
    RUNTIME.spawn(async move {
        let mut stream = std::pin::pin!(events::subscribe());
        while let Some(event) = stream.next().await {
            let refused = matches!(event, Event::Blocked(_));
            DispatchQueue::main().exec_async(move || heard(event));
            if refused {
                log::warn!("the daemon refused the menu bar item; it shows no activity");
                return;
            }
        }
    });
}
