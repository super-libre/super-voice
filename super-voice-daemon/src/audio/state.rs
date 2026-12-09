// SPDX-License-Identifier: GPL-3.0-only

use crate::audio::voice::VoiceDetector;
use std::time::{Duration, Instant};

// Audio recording configuration constants
pub const GRACE_PERIOD: Duration = Duration::from_secs(2);
pub const NO_SPEECH_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub struct RecordingState {
    pub silence_start: Option<Instant>,
    pub stop_requested: bool,
    pub recording_start: Option<Instant>,
    /// How long the user stays silent, after speaking, before the take
    /// stops. None stops it only by an external signal.
    pub stop_after_silence: Option<Duration>,
    /// Whether the microphone hears the user's voice, and whether the take
    /// has heard it: a one-way latch, so a take that ends without it held no
    /// speech.
    pub voice: VoiceDetector,
    /// How long the take waits for the user's first words before it stops:
    /// [`NO_SPEECH_TIMEOUT`], or longer for a take that goes on after the
    /// user asked it to keep listening.
    pub no_speech_wait: Duration,
    /// Whether the take stopped because the user went silent after speaking,
    /// rather than by a stop signal or for hearing no speech.
    pub stopped_on_silence: bool,
}

impl Default for RecordingState {
    fn default() -> Self {
        Self::new()
    }
}

impl RecordingState {
    #[must_use]
    pub fn new() -> Self {
        Self {
            silence_start: None,
            stop_requested: false,
            recording_start: None,
            stop_after_silence: None,
            voice: VoiceDetector::new(),
            no_speech_wait: NO_SPEECH_TIMEOUT,
            stopped_on_silence: false,
        }
    }

    #[must_use]
    pub fn should_stop(&self) -> bool {
        self.stop_requested
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::processing::process_audio_samples;
    use crate::audio::voice::speech_fixture;
    use parking_lot::Mutex;
    use std::collections::VecDeque;
    use std::sync::Arc;
    use tokio::sync::broadcast;

    /// Feeds `samples`, at `rate`, in 10 ms chunks as the microphone hands
    /// them over, and returns the take's state after them.
    fn after(chunks: &[Vec<f32>], rate: u32) -> Arc<Mutex<RecordingState>> {
        let buffer = Arc::new(Mutex::new(VecDeque::new()));
        let state = Arc::new(Mutex::new(RecordingState::new()));
        let (level_tx, _rx) = broadcast::channel(64);
        for samples in chunks {
            let chunk = usize::try_from(rate / 100).expect("a chunk");
            for c in samples.chunks(chunk) {
                process_audio_samples(c, rate, &buffer, &state, &level_tx);
            }
        }
        state
    }

    /// The whole silence gate rests on this: a take with no speech must leave
    /// `recording` false, so the daemon can skip transcription.
    #[test]
    fn latch_stays_false_through_pure_silence() {
        let state = after(&[vec![0.0; 48_000]], 48_000);
        assert!(
            !state.lock().voice.heard(),
            "silence must never flip the speech latch"
        );
    }

    /// An empty chunk, or a misbehaving device's NaN samples, must not panic
    /// the capture thread or count as speech.
    #[test]
    fn non_finite_samples_do_not_panic_or_count_as_speech() {
        let state = after(
            &[vec![f32::NAN; 4_800], vec![f32::INFINITY; 4_800], vec![]],
            48_000,
        );
        assert!(!state.lock().voice.heard());
    }

    /// And the converse: a voice must flip it, or the gate would swallow
    /// genuine speech.
    #[test]
    fn latch_flips_on_speech() {
        let state = after(&[speech_fixture()], 16_000);
        assert!(
            state.lock().voice.heard(),
            "speech must flip the speech latch"
        );
    }

    /// The latch is one-way within a take: speech followed by trailing silence
    /// still reports that speech happened.
    #[test]
    fn latch_stays_true_after_speech_then_silence() {
        let state = after(&[speech_fixture(), vec![0.0; 32_000]], 16_000);
        assert!(
            state.lock().voice.heard(),
            "trailing silence must not clear the latch"
        );
    }
}
