// SPDX-License-Identifier: GPL-3.0-only
//! Asking macOS about one of Super Voice's permissions in a process of its
//! own.
//!
//! macOS keeps the first answer a process gets about a permission for the
//! life of that process, for the microphone (`AVCaptureDevice`) and for
//! Device Control (`AXIsProcessTrusted`) alike, and the daemon starts before
//! the user answers the app's prompt. So the daemon asks in a new process
//! each time: itself, started with the question's argument, which answers in
//! its exit code and exits. A process the daemon starts is the daemon's to
//! macOS, so it gets the daemon's answer, as it stands now.

#[cfg(target_os = "macos")]
use std::sync::Mutex;
#[cfg(target_os = "macos")]
use std::time::{Duration, Instant};

/// In a daemon started with `arg`, the exit code that answers: 0 while
/// `allowed` says yes, 1 while it says no. `None` in a daemon started to
/// serve, which goes on.
#[must_use]
pub fn answer(arg: &str, allowed: impl FnOnce() -> bool) -> Option<i32> {
    if std::env::args().nth(1).as_deref() != Some(arg) {
        return None;
    }
    Some(i32::from(!allowed()))
}

/// One question the daemon asks in a process of its own, with its last
/// answer, kept for a second so that clients reading the status at once
/// start one process between them.
#[cfg(target_os = "macos")]
pub struct Question {
    arg: &'static str,
    last: Mutex<Option<(Instant, bool)>>,
}

#[cfg(target_os = "macos")]
impl Question {
    const KEPT_FOR: Duration = Duration::from_secs(1);
    const WAIT_FOR: Duration = Duration::from_secs(5);

    #[must_use]
    pub const fn new(arg: &'static str) -> Self {
        Self {
            arg,
            last: Mutex::new(None),
        }
    }

    /// The answer as it stands now. If the process can't be started, or
    /// doesn't answer in time, `here` answers in the daemon's own process,
    /// which may be out of date.
    pub async fn ask(&self, here: impl FnOnce() -> bool) -> bool {
        if let Some((at, allowed)) = *self.lock()
            && at.elapsed() < Self::KEPT_FOR
        {
            return allowed;
        }
        let asked = async {
            tokio::process::Command::new(std::env::current_exe().ok()?)
                .arg(self.arg)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true)
                .status()
                .await
                .ok()
        };
        let allowed = match tokio::time::timeout(Self::WAIT_FOR, asked).await {
            Ok(Some(status)) if matches!(status.code(), Some(0 | 1)) => status.code() == Some(0),
            outcome => {
                log::warn!(
                    "couldn't ask {} in a process of its own ({outcome:?}); answering from the daemon's own, which may be out of date",
                    self.arg
                );
                here()
            }
        };
        *self.lock() = Some((Instant::now(), allowed));
        allowed
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<(Instant, bool)>> {
        self.last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
