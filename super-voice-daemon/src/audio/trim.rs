// SPDX-License-Identifier: GPL-3.0-only

//! Trim the non-speech tail off a finished take before the final decode.
//!
//! A take ends when the user presses the stop shortcut or falls silent, so
//! its last second is a breath, the click of the key, and room noise. A
//! batch model asked to transcribe that invents words for it: whisper's
//! favourites are "you" and "Thank you.", and one take ended "…everything
//! works. you". The previews never see this tail — near-silent windows are
//! skipped — so only the final transcript carried it.

/// Audio kept after the last speech, so a final consonant is not clipped.
const PAD: std::time::Duration = std::time::Duration::from_millis(300);

/// A tail shorter than this is not worth cutting.
const MIN_TRIM: std::time::Duration = std::time::Duration::from_millis(200);

/// `samples`, at `sample_rate`, without what follows `voice_end`, when the
/// recorder last heard the user's voice: unchanged when the take heard no
/// voice, or the tail is too short to matter.
#[must_use]
pub fn trim_trailing_silence(
    samples: &[f32],
    sample_rate: u32,
    voice_end: Option<std::time::Duration>,
) -> &[f32] {
    let Some(voice_end) = voice_end else {
        return samples;
    };
    let at = |time: std::time::Duration| {
        usize::try_from(time.as_millis() * u128::from(sample_rate) / 1000).unwrap_or(usize::MAX)
    };
    let keep = at(voice_end + PAD).min(samples.len());
    if samples.len() - keep < at(MIN_TRIM) {
        return samples;
    }
    &samples[..keep]
}

#[cfg(test)]
#[path = "trim_tests.rs"]
mod tests;
