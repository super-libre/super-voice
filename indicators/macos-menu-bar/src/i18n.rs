// SPDX-License-Identifier: GPL-3.0-only
//! The item's words: the core's catalogs, as the app reads them.

use super_voice_app_core::i18n;

/// The message `key` in the user's language.
#[must_use]
pub fn t(key: &str) -> String {
    i18n::text(key, &[])
}
