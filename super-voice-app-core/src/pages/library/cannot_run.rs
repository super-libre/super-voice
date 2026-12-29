// SPDX-License-Identifier: GPL-3.0-only
//! Why this computer can't run a backend, in the user's words. The daemon
//! names the cause (`compatibility.cause`); its `reason`, in English and for
//! someone building a backend, goes to the log.

use super_voice_shared::registry::{IncompatibleCause, RegistryBackend};

use crate::i18n::text;
use crate::state::registry::System;

/// Why this computer can't run a backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CannotRun {
    /// It has no version for this system.
    System(System),
    /// It has a version for this system, on another type of processor.
    Processor,
    /// It needs a graphics card, and none it can use was found.
    Graphics,
    /// The daemon didn't say, or said something newer than this app.
    Unknown,
}

impl CannotRun {
    /// What the daemon's `cause` means on a computer running `system`.
    #[must_use]
    pub const fn new(cause: Option<IncompatibleCause>, system: System) -> Self {
        match cause {
            Some(IncompatibleCause::NoBuildForSystem) => Self::System(system),
            Some(IncompatibleCause::NoBuildForProcessor) => Self::Processor,
            Some(IncompatibleCause::NoSupportedGpu) => Self::Graphics,
            Some(IncompatibleCause::Unknown) | None => Self::Unknown,
        }
    }

    /// A sentence or two saying why, of the backend named `backend`.
    #[must_use]
    pub fn words(self, backend: &str) -> String {
        let args = [("backend", backend)];
        let words = match self {
            Self::System(system) => text(
                "library-no-version-for-system",
                &[("backend", backend), ("system", system.name())],
            ),
            Self::Processor => text("library-no-version-for-processor", &args),
            Self::Graphics => text("library-needs-graphics-card", &args),
            Self::Unknown => text("library-no-version-for-computer", &args),
        };
        words.replace(['\u{2068}', '\u{2069}'], "")
    }
}

/// What the log says of an entry the daemon can't install here: its technical
/// reason, for someone reporting a problem. `None` for one it can.
pub(crate) fn log_line(entry: &RegistryBackend) -> Option<String> {
    let reason = entry.compatibility.reason.as_deref()?;
    Some(format!(
        "{} can't be installed here: {reason}",
        entry.source
    ))
}

#[cfg(test)]
mod tests;
