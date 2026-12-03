// SPDX-License-Identifier: GPL-3.0-only
//! Whether the daemon may record from the microphone, for `GET /status`'s
//! `stt.can_record`.
//!
//! On macOS the answer is the Microphone permission, which macOS keeps for
//! the app bundle the daemon runs inside: the app asks for it, and the
//! daemon only reads it. Elsewhere the daemon can't tell without opening the
//! device.
//!
//! `AVCaptureDevice`, which answers it, keeps the first answer a process
//! gets for the life of that process, and the daemon starts before the
//! app's prompt is answered. So the daemon asks in a process of its own each
//! time: itself, started with [`CHECK_ARG`], which answers and exits. A
//! process the daemon starts is the daemon's to macOS, so it gets the
//! daemon's answer, as it stands now.

/// The argument that makes the daemon answer whether it may record, in its
/// exit code, and exit: see [`answer_check`].
pub const CHECK_ARG: &str = "--microphone-allowed";

/// In a daemon started with [`CHECK_ARG`], the exit code that answers: 0
/// while macOS lets it record, 1 while it doesn't. `None` in a daemon started
/// to serve, which goes on.
#[must_use]
pub fn answer_check() -> Option<i32> {
    if std::env::args().nth(1).as_deref() != Some(CHECK_ARG) {
        return None;
    }
    #[cfg(target_os = "macos")]
    let allowed = macos::authorization_status() == macos::AUTHORIZED;
    #[cfg(not(target_os = "macos"))]
    let allowed = false;
    Some(i32::from(!allowed))
}

/// Whether macOS lets the daemon record: `false` while the user said no,
/// something else restricts it, or macOS hasn't asked yet.
///
/// Asked in a process of its own (see the module), so a yes to the app's
/// prompt, or a switch flipped in System Settings, shows at the next read.
/// An answer is kept for a second, so that clients reading the status at
/// once start one process between them. If the process can't be started,
/// or doesn't answer in time, the daemon answers for itself.
#[cfg(target_os = "macos")]
pub async fn recording_allowed() -> Option<bool> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    const KEPT_FOR: Duration = Duration::from_secs(1);
    const WAIT_FOR: Duration = Duration::from_secs(5);

    if let Some((at, allowed)) = *LAST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        && at.elapsed() < KEPT_FOR
    {
        return Some(allowed);
    }
    let asked = async {
        tokio::process::Command::new(std::env::current_exe().ok()?)
            .arg(CHECK_ARG)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .status()
            .await
            .ok()
    };
    let allowed = match tokio::time::timeout(WAIT_FOR, asked).await {
        Ok(Some(status)) if matches!(status.code(), Some(0 | 1)) => status.code() == Some(0),
        outcome => {
            log::warn!(
                "couldn't ask whether the microphone is allowed in a process of its own ({outcome:?}); answering from the daemon's own, which may be out of date"
            );
            macos::authorization_status() == macos::AUTHORIZED
        }
    };
    *LAST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((Instant::now(), allowed));
    Some(allowed)
}

/// See the macOS one: elsewhere the daemon can't tell without trying.
#[cfg(not(target_os = "macos"))]
#[allow(
    clippy::unused_async,
    reason = "the same signature as the macOS one, which waits"
)]
pub async fn recording_allowed() -> Option<bool> {
    None
}

#[cfg(target_os = "macos")]
mod macos {
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;

    /// `AVAuthorizationStatusAuthorized`.
    pub const AUTHORIZED: isize = 3;

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {
        /// `AVMediaTypeAudio`, a constant string `AVFoundation` defines.
        static AVMediaTypeAudio: &'static NSString;
    }

    /// `[AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio]`:
    /// 0 not determined, 1 restricted, 2 denied, 3 authorized. Never prompts.
    pub fn authorization_status() -> isize {
        // SAFETY: a class method that takes a media type and returns an
        // `NSInteger`; `AVMediaTypeAudio` is a live constant of the linked
        // framework, which also loads the class.
        unsafe {
            msg_send![
                class!(AVCaptureDevice),
                authorizationStatusForMediaType: AVMediaTypeAudio
            ]
        }
    }
}
