// SPDX-License-Identifier: GPL-3.0-only
//! Preparing text for a synthesis backend.
//!
//! Both stages live in the daemon rather than in each backend, for the same
//! reason audio capture did on the STT side: doing it once centrally means
//! every backend benefits, and the policy is tunable per model instead of
//! being whatever each author happened to implement.
//!
//! - [`normalize`] strips markup that would otherwise be read out literally.
//! - [`chunk`] splits normalized text on sentence boundaries.
//! - [`pronounce`] says the user's words the way they asked, chunk by chunk.
//!
//! Both are streaming-first, because text arrives from an LLM a token at a
//! time and neither markup nor sentence boundaries can be resolved from a
//! prefix alone.

pub mod chunk;
pub mod normalize;
pub mod pronounce;

/// Whether `text` has something to say in it: a letter or a digit, in any
/// script.
///
/// A line of only marks, such as the dashes under a table's header, is a
/// chunk of its own. A backend asked to say it may answer with an error,
/// which ends the utterance, so it is never asked. Judge the text with the
/// user's pronunciations in: one can put words in a symbol's place.
#[must_use]
pub fn is_sayable(text: &str) -> bool {
    text.chars()
        .any(|c| c.is_alphanumeric() && !is_letter_emoji(c))
}

/// Whether `c` is an emoji drawn from a letter (`ℹ`, `Ⓜ`, `🅰`), which
/// Unicode counts as one. Nobody says it, as they say no other emoji.
fn is_letter_emoji(c: char) -> bool {
    matches!(c, 'ℹ' | 'Ⓜ' | '\u{1F100}'..='\u{1F1FF}')
}
