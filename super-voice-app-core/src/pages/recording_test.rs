// SPDX-License-Identifier: GPL-3.0-only
//! Speech to text's recording test, on its Behavior tab: Test recording
//! records a take through the daemon, shows its words as they come, and then
//! its transcript.
//!
//! The test shares the microphone's state with every page that records: it
//! marks the microphone open the moment it starts, before the daemon says so,
//! so a second press, or another page's Record, waits for it.

use futures_util::{Stream, StreamExt};
use super_voice_shared::models::protocol::PreviewSource;

use crate::daemon::client::{
    RecordEvent, TakeError, Transcript, record_command_stream, stop_record_command,
};
use crate::state::Microphone;
use crate::state::recording_test::{Heard, RecordingTest};

/// What happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// Test recording was pressed.
    Start,
    /// Stop recording was pressed.
    Stop,
    /// The take heard this much so far.
    Preview {
        text: String,
        source: Option<PreviewSource>,
    },
    /// The take is over: its transcript, or why it failed.
    Transcribed(Result<Transcript, TakeError>),
    /// The daemon is back after the app lost it: what the test showed
    /// belonged to a session that is gone.
    Reconnected,
}

/// What the app should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Record a take: run [`take`] and hand each of its inputs back.
    Take,
    /// Ask the daemon to stop it: [`run_stop`].
    Stop,
}

/// Take in `input`, and say what to do.
pub fn update(test: &mut RecordingTest, microphone: &mut Microphone, input: Input) -> Vec<Effect> {
    match input {
        Input::Start => {
            // The daemon records one take at a time.
            if microphone.recording {
                return Vec::new();
            }
            microphone.recording = true;
            *test = RecordingTest::default();
            vec![Effect::Take]
        }
        Input::Stop => vec![Effect::Stop],
        // Previews have a line of their own; the transcript is left alone
        // until it arrives.
        Input::Preview { text, source } => {
            test.preview = text;
            test.preview_source = source;
            Vec::new()
        }
        Input::Transcribed(result) => {
            test.heard = Some(match result {
                // Hearing no speech is not a failure.
                Ok(Transcript::NoSpeech) => Heard::Nothing,
                Ok(Transcript::Words(words)) => Heard::Words(words),
                Err(e) => Heard::Failed(e.to_string()),
            });
            // The live line gives way to the transcript.
            test.preview.clear();
            test.preview_source = None;
            microphone.recording = false;
            microphone.level = 0.0;
            Vec::new()
        }
        Input::Reconnected => {
            *test = RecordingTest::default();
            Vec::new()
        }
    }
}

/// What the microphone is doing, as a message key: hearing speech, hearing
/// silence, or closed.
#[must_use]
pub const fn hearing_key(microphone: &Microphone) -> &'static str {
    match (microphone.recording, microphone.speech) {
        (true, true) => "hearing-speech",
        (true, false) => "hearing-silence",
        (false, _) => "microphone-closed",
    }
}

/// What a preview spans, as a message key.
#[must_use]
pub const fn spans_key(source: PreviewSource) -> &'static str {
    match source {
        PreviewSource::Stream => "everything-said-so-far",
        PreviewSource::Window => "the-last-few-seconds",
    }
}

/// What the test's transcript box says: the last take's words, that it heard
/// nothing or failed, or what the box is for before any take.
#[must_use]
pub fn heard_text(heard: Option<&Heard>) -> String {
    match heard {
        None => crate::i18n::text("test-transcript-shows-here", &[]),
        Some(Heard::Words(words)) => words.clone(),
        Some(Heard::Nothing) => crate::i18n::text("no-speech-detected", &[]),
        Some(Heard::Failed(e)) => crate::i18n::text("the-recording-failed", &[("error", e)])
            .replace(['\u{2068}', '\u{2069}'], ""),
    }
}

/// Record a take: what it hears so far, then its transcript. Dropping the
/// stream stops the recording.
pub fn take() -> impl Stream<Item = Input> + Send + 'static {
    record_command_stream().map(|event| match event {
        RecordEvent::Preview { text, source } => Input::Preview { text, source },
        RecordEvent::Final(result) => Input::Transcribed(result),
    })
}

/// Ask the daemon to stop the take.
pub async fn run_stop() {
    if let Err(e) = stop_record_command().await {
        log::warn!("Stopping the recording test failed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::{Effect, Input, update};
    use crate::daemon::client::{TakeError, Transcript};
    use crate::state::Microphone;
    use crate::state::recording_test::{Heard, RecordingTest};

    #[test]
    fn a_take_marks_the_microphone_open_at_once_and_ends_with_its_words() {
        let mut test = RecordingTest {
            heard: Some(Heard::Words("last time".into())),
            ..RecordingTest::default()
        };
        let mut microphone = Microphone::default();

        assert_eq!(
            update(&mut test, &mut microphone, Input::Start),
            [Effect::Take]
        );
        assert!(microphone.recording, "before the daemon says so");
        assert_eq!(test.heard, None, "the last take's words go");

        update(
            &mut test,
            &mut microphone,
            Input::Preview {
                text: "hello".into(),
                source: None,
            },
        );
        assert_eq!(test.preview, "hello");

        microphone.level = 0.7;
        update(
            &mut test,
            &mut microphone,
            Input::Transcribed(Ok(Transcript::Words("Hello there.".into()))),
        );
        assert_eq!(test.heard, Some(Heard::Words("Hello there.".into())));
        assert_eq!(test.preview, "");
        assert!(!microphone.recording);
        assert!(
            microphone.level.abs() < f32::EPSILON,
            "the meter goes quiet"
        );
    }

    #[test]
    fn a_second_press_while_recording_does_nothing() {
        let mut test = RecordingTest::default();
        let mut microphone = Microphone {
            recording: true,
            ..Microphone::default()
        };
        assert!(update(&mut test, &mut microphone, Input::Start).is_empty());
    }

    #[test]
    fn no_speech_is_nothing_heard_and_an_error_a_failure() {
        let mut test = RecordingTest::default();
        let mut microphone = Microphone::default();
        update(
            &mut test,
            &mut microphone,
            Input::Transcribed(Ok(Transcript::NoSpeech)),
        );
        assert_eq!(test.heard, Some(Heard::Nothing));
        update(
            &mut test,
            &mut microphone,
            Input::Transcribed(Err(TakeError::Failed("no model".into()))),
        );
        assert_eq!(test.heard, Some(Heard::Failed("no model".into())));
    }

    #[test]
    fn the_test_says_what_it_hears_in_words_of_its_own() {
        use super::{heard_text, hearing_key};
        let mut microphone = Microphone::default();
        assert_eq!(hearing_key(&microphone), "microphone-closed");
        microphone.recording = true;
        assert_eq!(hearing_key(&microphone), "hearing-silence");
        microphone.speech = true;
        assert_eq!(hearing_key(&microphone), "hearing-speech");
        assert_eq!(heard_text(Some(&Heard::Words("hi".into()))), "hi");
        assert_eq!(
            heard_text(Some(&Heard::Nothing)),
            crate::i18n::text("no-speech-detected", &[])
        );
        let failed = heard_text(Some(&Heard::Failed("no model".into())));
        assert!(failed.contains("no model") && !failed.contains('\u{2068}'));
        for key in [
            "hearing-speech",
            "hearing-silence",
            "microphone-closed",
            "test-transcript-shows-here",
            "no-speech-detected",
        ] {
            assert!(crate::i18n::LANGUAGE_LOADER.has(key), "no message {key}");
        }
    }

    #[test]
    fn a_reconnect_clears_the_test() {
        let mut test = RecordingTest {
            preview: "half".into(),
            heard: Some(Heard::Nothing),
            ..RecordingTest::default()
        };
        update(&mut test, &mut Microphone::default(), Input::Reconnected);
        assert_eq!(test, RecordingTest::default());
    }
}
