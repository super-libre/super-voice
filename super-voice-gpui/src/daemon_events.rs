// SPDX-License-Identifier: GPL-3.0-only
//! What the daemon says as it happens: the core's event stream
//! (`super_voice_app_core::events`), read on the core's runtime and handed to
//! the UI thread as a GPUI event of this model's.
//!
//! The window starts it once the daemon answers and hands each event to
//! every page (`PageView::heard`), so a page never subscribes itself.
//! Starting it again is a no-op. The stream heals itself; it ends only when the user refuses the app, and
//! [`DaemonEvents::restart`] starts it again after Retry authorization. A
//! stream that drops says so ([`Event::Disconnected`]), as does one that ends
//! any other way, so the window asks the daemon at once whether it is gone.

use futures_util::{Stream, StreamExt as _};
use gpui_kit::{Context, EventEmitter, Task};
use super_voice_app_core::events::{self, Event};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::runtime;

/// Something the daemon said.
#[derive(Debug, Clone)]
pub struct DaemonEvent(pub Event);

/// The event stream, as a GPUI model.
#[derive(Default)]
pub struct DaemonEvents {
    /// The reading on the core's runtime; aborted when replaced or dropped.
    reader: Option<tokio::task::AbortHandle>,
    /// The hand-over on the UI thread.
    forward: Option<Task<()>>,
}

impl EventEmitter<DaemonEvent> for DaemonEvents {}

impl DaemonEvents {
    /// Not reading yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the stream is being read.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.reader.is_some()
    }

    /// Read the stream, if it isn't read already.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        if !self.is_running() {
            self.restart(cx);
        }
    }

    /// Read the stream from a new subscription.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        self.stop();
        let (reader, mut rx) = read(events::subscribe());
        self.reader = Some(reader);
        self.forward = Some(cx.spawn(async move |this, cx| {
            let mut refused = false;
            while let Some(event) = rx.recv().await {
                refused = matches!(event, Event::Blocked(_));
                if this
                    .update(cx, |_, cx| cx.emit(DaemonEvent(event)))
                    .is_err()
                {
                    return;
                }
                if refused {
                    break;
                }
            }
            _ = this.update(cx, |events, cx| {
                events.reader = None;
                // Ended without the user refusing the app: the reading
                // failed, and the daemon may be gone.
                if !refused {
                    cx.emit(DaemonEvent(Event::Disconnected));
                }
            });
        }));
    }

    fn stop(&mut self) {
        if let Some(reader) = self.reader.take() {
            reader.abort();
        }
        self.forward = None;
    }
}

impl Drop for DaemonEvents {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What each loaded backend uses (`events::subscribe_backend_memory`), as a
/// GPUI model. The daemon measures while this is read, so the window reads it
/// only while a Models page is shown.
#[derive(Default)]
pub struct MemoryEvents {
    /// The reading on the core's runtime, and the hand-over on the UI thread.
    reading: Option<(tokio::task::AbortHandle, Task<()>)>,
}

impl EventEmitter<DaemonEvent> for MemoryEvents {}

impl MemoryEvents {
    /// Read the stream while `shown`, and stop otherwise. One that ended, as
    /// an older daemon's does, is started again by the next call.
    pub fn read_while(&mut self, shown: bool, cx: &mut Context<Self>) {
        if !shown {
            if self.stop() {
                // Nobody measures now, so nothing is known.
                cx.emit(DaemonEvent(Event::BackendMemory(Vec::new())));
            }
            return;
        }
        if self
            .reading
            .as_ref()
            .is_some_and(|(reader, _)| !reader.is_finished())
        {
            return;
        }
        let (reader, mut rx) = read(events::subscribe_backend_memory());
        let forward = cx.spawn(async move |this, cx| {
            while let Some(event) = rx.recv().await {
                if this
                    .update(cx, |_, cx| cx.emit(DaemonEvent(event)))
                    .is_err()
                {
                    return;
                }
            }
        });
        self.reading = Some((reader, forward));
    }

    /// Stop reading. Whether it was.
    fn stop(&mut self) -> bool {
        let Some((reader, _)) = self.reading.take() else {
            return false;
        };
        reader.abort();
        true
    }
}

impl Drop for MemoryEvents {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Read `stream` on the core's runtime, its events to be received on the UI
/// thread.
fn read(
    stream: impl Stream<Item = Event> + Send + 'static,
) -> (tokio::task::AbortHandle, UnboundedReceiver<Event>) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let reader = runtime::spawn(async move {
        let mut stream = std::pin::pin!(stream);
        while let Some(event) = stream.next().await {
            if tx.send(event).is_err() {
                return;
            }
        }
    });
    (reader.abort_handle(), rx)
}
