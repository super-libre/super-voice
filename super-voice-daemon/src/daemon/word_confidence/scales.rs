// SPDX-License-Identifier: GPL-3.0-only
//! The scale each model's word confidence goes on, by backend and model.
//!
//! [`word_scale`] is the one place the daemon looks a scale up, so another
//! source of scales can be added here alone. For now it knows only the models
//! in [`MEASURED`], and a model it has no scale for gives the post-processor no
//! words.

use super_voice_shared::word_confidence::Scale;

/// The scale of `model` in the backend whose `[backend].source` is `source`,
/// or `None` when the daemon has none for it.
///
/// The backend is part of the key: the same weights in another backend may
/// work their numbers out another way.
#[must_use]
pub(crate) fn word_scale(source: &str, model: &str) -> Option<Scale> {
    MEASURED
        .iter()
        .find(|(s, m, _)| *s == source && *m == model)
        .map(|(_, _, scale)| *scale)
}

/// The models whose scale was measured: their backend's `source`, their name,
/// and the centre and spread of the log-odds of their own numbers.
///
/// Measured on the 4-bit (`Q4_K_M`) builds the backends run on a GPU, with each
/// word's number as its backend returns it: the probability of the word's
/// least likely token. The words are every word that is not only punctuation
/// that each model heard in the training parts of three public sets of English
/// speech: AMI meetings (headset microphones), Common Voice Spontaneous, and
/// Earnings-22 calls. That is 305,506 words for Qwen3-ASR 1.7B, 256,925 for
/// Qwen3-ASR 0.6B, and 237,792 for Whisper large-v3-turbo.
/// No transcript is needed to measure them: the two numbers are the mean and
/// the standard deviation of the clipped log-odds of the model's own numbers.
const MEASURED: &[(&str, &str, Scale)] = &[
    (
        "github.com/super-libre/super-stt-qwen",
        "qwen3-asr-1.7b",
        Scale::new(7.744, 2.643),
    ),
    (
        "github.com/super-libre/super-stt-qwen",
        "qwen3-asr-0.6b",
        Scale::new(6.872, 3.020),
    ),
    (
        "github.com/jorge-menjivar/super-stt-whisper",
        "whisper-large-v3-turbo",
        Scale::new(4.230, 2.584),
    ),
];

#[cfg(test)]
mod tests {
    use super::word_scale;
    use super_voice_shared::word_confidence::Scale;

    /// Each measured model has its two numbers, under its own backend's
    /// `source`.
    #[test]
    fn the_measured_models_have_their_scales() {
        const QWEN: &str = "github.com/super-libre/super-stt-qwen";
        const WHISPER: &str = "github.com/jorge-menjivar/super-stt-whisper";
        for (source, model, scale) in [
            (QWEN, "qwen3-asr-1.7b", Scale::new(7.744, 2.643)),
            (QWEN, "qwen3-asr-0.6b", Scale::new(6.872, 3.020)),
            (WHISPER, "whisper-large-v3-turbo", Scale::new(4.230, 2.584)),
        ] {
            assert_eq!(word_scale(source, model), Some(scale), "{model}");
        }
    }

    /// A model nobody measured has no scale, nor has a measured model's name in
    /// another backend, which may work its numbers out another way.
    #[test]
    fn other_models_have_none() {
        for (source, model) in [
            (
                "github.com/super-libre/super-stt-qwen",
                "qwen3-asr-1.7b-fp16",
            ),
            (
                "github.com/jorge-menjivar/super-stt-whisper",
                "whisper-small",
            ),
            ("github.com/x/whisper", "whisper-large-v3-turbo"),
            (
                "github.com/jorge-menjivar/super-stt-voxtral",
                "voxtral-mini-3b-2507",
            ),
        ] {
            assert_eq!(word_scale(source, model), None, "{source} {model}");
        }
    }
}
