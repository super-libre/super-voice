// SPDX-License-Identifier: GPL-3.0-only
//! The item's words: the core's catalogs, as the app reads them.

use super_voice_app_core::i18n;

/// The message `key` in the user's language.
#[must_use]
pub fn t(key: &str) -> String {
    i18n::text(key, &[])
}

/// [`t`], with `args` filled in, without the marks Fluent puts around each
/// value to keep its direction apart (U+2068, U+2069): the languages all
/// read left to right, and the marks would ride along, unseen, into the
/// menu's text.
#[must_use]
pub fn t_with(key: &str, args: &[(&str, &str)]) -> String {
    i18n::text(key, args).replace(['\u{2068}', '\u{2069}'], "")
}
