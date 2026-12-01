// SPDX-License-Identifier: GPL-3.0-only
//! Whether the daemon may record from the microphone, for `GET /status`'s
//! `stt.can_record`.
//!
//! On macOS the answer is the Microphone permission, which macOS keeps for
//! the app bundle the daemon runs inside: the app asks for it, and the
//! daemon only reads it. Elsewhere the daemon can't tell without opening the
//! device.

/// Whether macOS lets the daemon record: `false` while the user said no,
/// something else restricts it, or macOS hasn't asked yet.
///
/// Asked afresh on each call, so a switch flipped in System Settings, or a
/// yes to the app's prompt, shows at the next read.
#[cfg(target_os = "macos")]
#[must_use]
pub fn recording_allowed() -> Option<bool> {
    Some(macos::authorization_status() == macos::AUTHORIZED)
}

/// See the macOS one: elsewhere the daemon can't tell without trying.
#[cfg(not(target_os = "macos"))]
#[must_use]
pub const fn recording_allowed() -> Option<bool> {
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
