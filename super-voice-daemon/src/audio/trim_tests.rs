// SPDX-License-Identifier: GPL-3.0-only
use super::trim_trailing_silence;
use std::time::Duration;

const RATE: u32 = 16_000;

/// Speech that ended a second in, then two seconds of room noise and the
/// stop key: the tail goes, the speech and a short pad stay.
#[test]
fn the_tail_is_cut_after_the_voice() {
    let audio = vec![0.01; 48_000];
    let kept = trim_trailing_silence(&audio, RATE, Some(Duration::from_secs(1)));
    // One second of speech plus the 300 ms pad.
    assert_eq!(kept.len(), 16_000 + 4_800);
}

/// A take that ends while the user is still talking is left alone.
#[test]
fn a_take_ending_in_speech_is_unchanged() {
    let audio = vec![0.01; 24_000];
    for end in [1_500, 1_900] {
        let kept = trim_trailing_silence(&audio, RATE, Some(Duration::from_millis(end)));
        assert_eq!(kept.len(), audio.len());
    }
}

/// No speech at all: nothing to anchor a cut on, so nothing is cut. The
/// no-speech path upstream never decodes such a take anyway.
#[test]
fn a_take_with_no_speech_is_unchanged() {
    let audio = vec![0.01; 48_000];
    let kept = trim_trailing_silence(&audio, RATE, None);
    assert_eq!(kept.len(), audio.len());
}

/// A tail shorter than the pad plus the minimum worth cutting stays: the
/// decoder gets the same audio it always did.
#[test]
fn a_short_tail_is_unchanged() {
    let audio = vec![0.01; 22_400];
    let kept = trim_trailing_silence(&audio, RATE, Some(Duration::from_secs(1)));
    assert_eq!(kept.len(), audio.len());
}
