// SPDX-License-Identifier: GPL-3.0-only
//! Whether the microphone hears the user's voice, frame by frame: what ends a
//! take once the user stops talking.
//!
//! Earshot, a small neural network, scores each 16 ms of audio at 16 kHz from
//! 0, no voice, to 1. It tells a voice from silence and from the noise a
//! loudness threshold mistakes for one: a fan, keys, a click, a breath.

use earshot::Detector;

/// The rate Earshot hears at.
const VOICE_RATE: u32 = 16_000;
/// The samples Earshot scores at once: 16 ms at [`VOICE_RATE`].
const FRAME: usize = 256;
/// The score from which a frame starts the user's voice. This and
/// [`VOICE_OFF`] were chosen by measuring Earshot 2.0 on recorded speech, so
/// measure again when a new version scores differently.
const VOICE_ON: f32 = 0.6;
/// The score below which the user's voice has stopped. Lower than
/// [`VOICE_ON`], so a voice that wavers around one score is not cut up. Lower
/// still, a loud fan would pass for a voice that goes on.
const VOICE_OFF: f32 = 0.25;
/// How many frames in a row must sound like a voice before a take has heard
/// the user: about 200 ms, so a click or a breath doesn't count as speech.
const FIRST_WORDS: u32 = 12;

/// Hears the user's voice in the microphone's samples, at the device's rate.
pub struct VoiceDetector {
    detector: Box<Detector>,
    /// The device samples since the last 16 kHz sample: their sum, how many,
    /// and how far along the step they are.
    sum: f32,
    count: u32,
    along: f64,
    /// The frame being filled, at 16 kHz.
    frame: Vec<f32>,
    /// Frames in a row that sound like a voice, while none is heard.
    run: u32,
    /// The user's voice is heard now.
    is_voice: bool,
    /// The take has heard the user's voice.
    heard: bool,
    /// The 16 kHz samples scored so far, from the start of the take.
    scored: usize,
    /// Where, in 16 kHz samples from the start of the take, the user's voice
    /// was last heard.
    voice_end: Option<usize>,
}

impl std::fmt::Debug for VoiceDetector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceDetector")
            .field("is_voice", &self.is_voice)
            .field("heard", &self.heard)
            .finish_non_exhaustive()
    }
}

impl Default for VoiceDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceDetector {
    #[must_use]
    pub fn new() -> Self {
        Self {
            detector: Detector::default_boxed(),
            sum: 0.0,
            count: 0,
            along: 0.0,
            frame: Vec::with_capacity(FRAME),
            run: 0,
            is_voice: false,
            heard: false,
            scored: 0,
            voice_end: None,
        }
    }

    /// When the user's voice was last heard, from the start of the take:
    /// what a take's trailing silence is cut after. None when the take heard
    /// no voice.
    #[must_use]
    pub fn voice_end(&self) -> Option<std::time::Duration> {
        self.voice_end.map(|samples| {
            let samples = u64::try_from(samples).unwrap_or(u64::MAX);
            std::time::Duration::from_micros(
                samples.saturating_mul(1_000_000) / u64::from(VOICE_RATE),
            )
        })
    }

    /// Whether the user's voice is heard now.
    #[must_use]
    pub fn is_voice(&self) -> bool {
        self.is_voice
    }

    /// Whether the take has heard the user's voice.
    #[must_use]
    pub fn heard(&self) -> bool {
        self.heard
    }

    /// Hear `samples`, mono at `rate`. Each 16 ms they complete is scored;
    /// what is left waits for the next samples. Allocates nothing, as it runs
    /// on the audio thread.
    pub fn hear(&mut self, samples: &[f32], rate: u32) {
        // Device samples per 16 kHz sample.
        let step = f64::from(rate.max(1)) / f64::from(VOICE_RATE);
        for &sample in samples {
            // Earshot takes samples in [-1, 1].
            let sample = if sample.is_finite() {
                sample.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            // Down to 16 kHz: each 16 kHz sample is the mean of the device
            // samples it covers, which also keeps out most of what lies
            // above 8 kHz.
            self.sum += sample;
            self.count += 1;
            self.along += 1.0;
            if self.along < step {
                continue;
            }
            let mean = self.sum / crate::num_cast::u32_to_f32(self.count);
            self.sum = 0.0;
            self.count = 0;
            // Below 16 kHz, one device sample makes more than one.
            while self.along >= step {
                self.along -= step;
                self.push(mean);
            }
        }
    }

    fn push(&mut self, sample: f32) {
        self.frame.push(sample);
        self.scored += 1;
        if self.frame.len() == FRAME {
            let score = self.detector.predict(&self.frame).as_f32();
            self.frame.clear();
            self.score(score);
            if self.is_voice {
                self.voice_end = Some(self.scored);
            }
        }
    }

    fn score(&mut self, score: f32) {
        if self.is_voice {
            self.is_voice = score >= VOICE_OFF;
            return;
        }
        if score < VOICE_ON {
            self.run = 0;
            return;
        }
        self.run += 1;
        // Once the take has heard the user, one frame is enough: they are
        // only going on.
        if self.heard || self.run >= FIRST_WORDS {
            self.is_voice = true;
            self.heard = true;
            self.run = 0;
        }
    }
}

/// A man's voice saying "Open the release notes and read me the first
/// change.", made with eSpeak NG, at 16 kHz.
#[cfg(test)]
pub(crate) fn speech_fixture() -> Vec<f32> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/audio/speech-16k.wav"
    );
    let bytes = std::fs::read(path).expect("the speech fixture");
    let wav = crate::tts::voices::wav::decode(&bytes, f32::MAX).expect("a WAV file");
    assert_eq!(wav.sample_rate, VOICE_RATE, "the fixture is at 16 kHz");
    wav.samples
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `samples` at 48 kHz, each 16 kHz sample said three times.
    fn at_48k(samples: &[f32]) -> Vec<f32> {
        samples.iter().flat_map(|&s| [s; 3]).collect()
    }

    /// Feeds `samples` in 10 ms chunks, as the microphone hands them over:
    /// whether each chunk ended with the voice heard.
    fn hear_in_chunks(detector: &mut VoiceDetector, samples: &[f32], rate: u32) -> Vec<bool> {
        let chunk = usize::try_from(rate / 100).expect("a chunk"); // 10 ms
        samples
            .chunks(chunk)
            .map(|c| {
                detector.hear(c, rate);
                detector.is_voice()
            })
            .collect()
    }

    #[test]
    fn speech_is_heard() {
        let speech = speech_fixture();
        for (samples, rate) in [(speech.clone(), 16_000), (at_48k(&speech), 48_000)] {
            let mut detector = VoiceDetector::new();
            let voice = hear_in_chunks(&mut detector, &samples, rate);
            assert!(detector.heard(), "at {rate} Hz the take heard no voice");
            let share = voice.iter().filter(|&&v| v).count() * 100 / voice.len();
            assert!(
                share >= 40,
                "at {rate} Hz, voice in only {share}% of the clip"
            );
        }
    }

    #[test]
    fn silence_and_a_steady_tone_are_not_a_voice() {
        let rate = 48_000;
        let silence = vec![0.0; 48_000 * 3];
        // A loud 120 Hz hum, as a fan or mains makes: the loudness
        // threshold took it for speech.
        let hum: Vec<f32> = (0..48_000 * 3)
            .map(|i| {
                let t = f64::from(i) / f64::from(rate);
                #[allow(clippy::cast_possible_truncation, reason = "a sample in [-0.5, 0.5]")]
                let s = (0.5 * (2.0 * std::f64::consts::PI * 120.0 * t).sin()) as f32;
                s
            })
            .collect();
        for samples in [silence, hum] {
            let mut detector = VoiceDetector::new();
            hear_in_chunks(&mut detector, &samples, rate);
            assert!(!detector.heard());
        }
    }

    #[test]
    fn a_click_does_not_start_a_take() {
        let rate = 48_000;
        let mut samples = vec![0.0; 48_000];
        // 5 ms at full scale, then silence.
        for s in &mut samples[24_000..24_240] {
            *s = 0.9;
        }
        let mut detector = VoiceDetector::new();
        hear_in_chunks(&mut detector, &samples, rate);
        assert!(!detector.heard());
    }

    #[test]
    fn a_voice_that_wavers_is_not_cut_up() {
        let mut detector = VoiceDetector::new();
        for _ in 0..FIRST_WORDS {
            assert!(!detector.is_voice());
            detector.score(0.7);
        }
        assert!(detector.is_voice());
        // A soft end of a word is still the voice; silence is not.
        detector.score(0.3);
        assert!(detector.is_voice());
        detector.score(0.1);
        assert!(!detector.is_voice());
        // What kept the voice going is not enough to start it again.
        detector.score(0.3);
        assert!(!detector.is_voice());
        detector.score(0.7);
        assert!(detector.is_voice());
    }

    #[test]
    fn speech_then_silence_ends_the_voice_but_not_what_was_heard() {
        let rate = 16_000;
        let mut samples = speech_fixture();
        let spoken = std::time::Duration::from_secs_f64(samples.len() as f64 / f64::from(rate));
        samples.extend(std::iter::repeat_n(0.0, 16_000 * 2));
        let mut detector = VoiceDetector::new();
        hear_in_chunks(&mut detector, &samples, rate);
        assert!(detector.heard());
        assert!(!detector.is_voice());
        // The voice ended in the clip, not in the silence after it.
        let end = detector.voice_end().expect("where the voice ended");
        assert!(
            end > spoken / 2 && end <= spoken + std::time::Duration::from_millis(300),
            "the voice ended at {end:?}"
        );
    }
}
