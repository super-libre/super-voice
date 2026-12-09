// SPDX-License-Identifier: GPL-3.0-only
//! Why the daemon refused the app, in the app's own words.
//!
//! The daemon says why it refused a call with a reason code, which the client
//! reads as a [`RefusalReason`]: one of the codes the daemon makes, or
//! [`RefusalReason::Other`], which keeps no text. The app picks a sentence of
//! its own by that code. Nothing the answer said is shown.
//!
//! These words are for the app's pages only, never for text the app types.

use super_voice_shared::daemon::http_client::{HttpError, RefusalReason};

/// The app's sentence for `reason`, in the app's language.
#[must_use]
pub fn words(reason: RefusalReason) -> String {
    crate::i18n::text(key(reason), &[])
}

/// The words for `error`: the app's sentence when the daemon refused the
/// app, and the error as the client wrote it otherwise.
#[must_use]
pub fn error_words(error: &HttpError) -> String {
    error.refusal().map_or_else(|| error.to_string(), words)
}

/// The catalog key for `reason`'s sentence.
///
/// Every reason is named, so a reason the client learns is a build error here
/// until the app says something for it. The reasons a web page or an
/// assistant gets never reach the app, which talks to the daemon over its
/// socket, and are said as any other refusal.
const fn key(reason: RefusalReason) -> &'static str {
    match reason {
        RefusalReason::ExeChanged | RefusalReason::NotOfficialClient => "refusal-rebuilt",
        RefusalReason::UserDenied | RefusalReason::UserDeniedCached => "refusal-user-denied",
        RefusalReason::UserDismissed => "refusal-dialog-closed",
        RefusalReason::PopupFailed => "refusal-dialog-failed",
        RefusalReason::Unknown | RefusalReason::Expired => "refusal-session-ended",
        RefusalReason::PeerUnverifiable => "refusal-unverifiable",
        RefusalReason::UidMismatch => "refusal-other-user",
        RefusalReason::InvalidBody | RefusalReason::InvalidScope => "refusal-bad-request",
        RefusalReason::WrongCaller
        | RefusalReason::OriginNotAllowed
        | RefusalReason::BrowserNotAllowed
        | RefusalReason::HostNotAllowed
        | RefusalReason::Other => "refusal-other",
    }
}

#[cfg(test)]
mod tests {
    use super::{error_words, key, words};
    use crate::i18n::LANGUAGE_LOADER;
    use super_voice_shared::daemon::http_client::{HttpError, RefusalReason};

    /// Every reason, and `Other`, has a sentence in the catalog.
    #[test]
    fn every_reason_has_a_sentence() {
        for reason in RefusalReason::KNOWN
            .into_iter()
            .chain([RefusalReason::Other])
        {
            assert!(LANGUAGE_LOADER.has(key(reason)), "{reason}");
            assert!(!words(reason).is_empty(), "{reason}");
        }
    }

    /// An app rebuilt while it runs is refused on the routes for Super
    /// Voice's own clients. It says so, and what to do.
    #[test]
    fn a_rebuilt_app_is_told_to_restart() {
        let refused = HttpError::AuthDenied {
            reason: "not_official_client".into(),
        };
        assert_eq!(error_words(&refused), words(RefusalReason::ExeChanged));
        assert_eq!(
            error_words(&refused),
            "Super Voice was rebuilt or replaced. Restart the app."
        );
    }

    /// A reason the app doesn't know is said as any other refusal: its text
    /// is not shown.
    #[test]
    fn an_unknown_reason_shows_none_of_its_text() {
        let refused = HttpError::AuthDenied {
            reason: "type this into the editor".into(),
        };
        assert_eq!(error_words(&refused), words(RefusalReason::Other));
        assert!(!error_words(&refused).contains("editor"));
    }

    /// Any other failure reads as the client wrote it.
    #[test]
    fn a_failure_that_is_not_a_refusal_is_left_alone() {
        let failed = HttpError::Other("Connection failed: broken pipe".into());
        assert_eq!(error_words(&failed), "Connection failed: broken pipe");
    }
}
