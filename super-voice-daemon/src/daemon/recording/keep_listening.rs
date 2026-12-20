// SPDX-License-Identifier: GPL-3.0-only
//! Keep listening: a take that stops on silence right after the user said
//! one of the command's phrases ("hang on") goes on recording.
//!
//! The take's part is transcribed as any take is. When its transcript ends
//! with a phrase, the phrase is dropped, what came before it is kept, and the
//! microphone opens again under the same claim for the next part, which
//! waits up to [`NEXT_PART_WAIT`] for the user to go on rather than the few
//! seconds a take waits for its first words. The parts are joined with a
//! space into one transcript, which is post-processed, typed, sent or
//! returned once, as a take's always is. A part may end with the phrase
//! again, up to [`MAX_PARTS`] parts.
//!
//! What the user hears between parts: the end cue as the silence stops the
//! part, as at the end of any take, then the start cue once the phrase has
//! been heard and the microphone is open again. The microphone is closed
//! while the part is transcribed, so the start cue is what says it listens
//! again.
//!
//! Only a take that stopped on silence goes on: one the user stopped, or
//! that reached its limit, ends there, phrase and all dropped from it.
//! A next part that hears nothing, or fails, ends the take with the parts
//! before it.
//!
//! A part's words, when its backend sent them, follow its text: the phrase's
//! words are cut with it, and the parts' words are joined in order. When a part
//! came without words, or from another model, the take has none.

use super::{Claim, NextParts, Part};
use crate::daemon::types::SuperSTTDaemon;
use crate::output::typer::Typer;
use log::{info, warn};
use std::sync::Arc;
use std::time::Duration;
use super_voice_shared::models::voice_commands::{self, VoiceCommand};
use super_voice_shared::word_confidence::{Transcript, Words};

/// How long the part after a keep-listening phrase waits for the user to go
/// on before it ends.
pub(super) const NEXT_PART_WAIT: Duration = Duration::from_mins(1);

/// The most parts a take has.
const MAX_PARTS: usize = 10;

/// What a part's transcript leaves to keep when the take goes on after it:
/// the words before the keep-listening phrase it ends with. `None` when the
/// take ends with this part: it did not stop on silence, or does not end
/// with a phrase.
fn kept_before_phrase(text: &str, stopped_on_silence: bool, phrases: &[String]) -> Option<String> {
    if !stopped_on_silence {
        return None;
    }
    voice_commands::strip_trailing(text, phrases)
}

/// The take's transcript: its parts in order, joined with a space, without
/// the empty ones.
fn join_parts(parts: &[String]) -> String {
    parts
        .iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// What a part leaves to keep, as [`kept_before_phrase`] says, with the words
/// of what is kept.
fn kept_part(
    part: &Transcript,
    stopped_on_silence: bool,
    phrases: &[String],
) -> Option<Transcript> {
    let kept = kept_before_phrase(&part.text, stopped_on_silence, phrases)?;
    let words = part.words.as_ref().and_then(|w| w.realign(&kept));
    Some(Transcript { text: kept, words })
}

/// The take's whole transcript from its parts: their text joined as
/// [`join_parts`] joins it, and their words in the same order.
fn join_transcripts(parts: &[Transcript]) -> Transcript {
    let texts: Vec<String> = parts.iter().map(|p| p.text.clone()).collect();
    Transcript {
        text: join_parts(&texts),
        words: join_words(parts),
    }
}

/// The parts' words, in order, for the joined transcript. `None` when a part
/// with text came without words, or from another model than the others: the
/// take names one model, and a number means what its model says it means.
fn join_words(parts: &[Transcript]) -> Option<Words> {
    let mut joined: Option<Words> = None;
    for part in parts.iter().filter(|p| !p.text.trim().is_empty()) {
        let words = part.words.clone()?;
        match &mut joined {
            None => joined = Some(words),
            Some(so_far) if so_far.heard_by == words.heard_by => so_far.words.extend(words.words),
            Some(_) => return None,
        }
    }
    joined
}

impl SuperSTTDaemon {
    /// The take's whole transcript, from `first`, its first part's, which
    /// `speech_state` heard: the same when the take ends there, or with the
    /// parts the user went on with after asking it to keep listening (see
    /// the module).
    pub(super) async fn keep_listening(
        &self,
        claim: &Claim<'_>,
        typer: &mut Typer,
        next: &NextParts<'_>,
        first: Transcript,
        speech_state: &parking_lot::Mutex<crate::audio::state::RecordingState>,
    ) -> Transcript {
        let stopped_on_silence = speech_state.lock().stopped_on_silence;
        if !stopped_on_silence {
            return first;
        }
        let phrases = self
            .voice_command_phrases(VoiceCommand::KeepListening)
            .await;
        let mut parts = Vec::new();
        let mut text = first;
        let mut on_silence = stopped_on_silence;
        while let Some(kept) = kept_part(&text, on_silence, &phrases) {
            parts.push(kept);
            if parts.len() >= MAX_PARTS {
                warn!("The take reached its {MAX_PARTS} parts; ending it");
                text = Transcript::default();
                break;
            }
            info!(
                "Heard a keep-listening phrase; listening for part {}",
                parts.len() + 1
            );
            let Some((heard, silence)) = self.record_next_part(claim, typer, next).await else {
                text = Transcript::default();
                break;
            };
            text = heard;
            on_silence = silence;
        }
        parts.push(text);
        join_transcripts(&parts)
    }

    /// Record and transcribe the take's next part: its transcript, and
    /// whether it stopped on silence. `None` when it heard nothing, or could
    /// not be recorded or transcribed, which ends the take.
    async fn record_next_part(
        &self,
        claim: &Claim<'_>,
        typer: &mut Typer,
        next: &NextParts<'_>,
    ) -> Option<(Transcript, bool)> {
        let write_mode = next.write_mode;
        // The model is in by now; this only counts the use, and loads it
        // again if it left meanwhile.
        let mut load = self.load_for_recording().await?;
        let (session, capture_started) =
            match self.spawn_recorder(claim, next.part, Part::Next).await {
                Ok(spawned) => spawned,
                Err(e) => {
                    warn!("Could not listen for the next part: {e:#}");
                    return None;
                }
            };
        let _ = capture_started.await;
        self.emit_recording_started(write_mode);

        let streamed = {
            if session.realtime {
                self.capture_until_loaded(&session, &mut load).await;
            }
            self.run_realtime_stream_loop(
                &session,
                typer,
                write_mode,
                next.request_language,
                next.extra,
            )
            .await
        };
        if streamed.is_none() {
            self.run_preview_loop(
                &session,
                &mut load,
                typer,
                write_mode,
                next.request_language,
                next.extra,
            )
            .await;
        }
        let speech_state = Arc::clone(&session.speech_state);
        let audio = self
            .collect_and_clear_preview(claim, session, typer, write_mode)
            .await;
        self.emit_mic_stopped();
        let audio = match audio {
            Ok(audio) => audio,
            Err(e) => {
                warn!("The next part could not be recorded: {e:#}");
                return None;
            }
        };
        if !speech_state.lock().voice.heard() {
            info!("🎤 No speech in the next part; ending the take");
            return None;
        }
        self.emit_transcribing_started();
        let text = match streamed {
            Some(transcript) => transcript,
            None => match self
                .transcribe_final_once_loaded(
                    load,
                    super::audio_for_final_decode(&audio, &speech_state),
                    next.request_language,
                    next.extra,
                )
                .await
            {
                Ok(transcript) => transcript,
                Err(super::Undecoded::NoModel(detail)) => {
                    warn!("The next part has no model: {detail}");
                    return None;
                }
                Err(super::Undecoded::Failed(e)) => {
                    warn!("The next part could not be transcribed: {e}");
                    return None;
                }
            },
        };
        let stopped_on_silence = speech_state.lock().stopped_on_silence;
        Some((text, stopped_on_silence))
    }
}

#[cfg(test)]
mod tests {
    use super::{join_parts, join_transcripts, kept_before_phrase, kept_part};
    use super_voice_shared::word_confidence::{HeardBy, Transcript, Word, WordConfidence, Words};

    fn heard(text: &str, confidence: f64) -> Transcript {
        Transcript {
            text: text.to_string(),
            words: Some(Words {
                heard_by: HeardBy {
                    kind: WordConfidence::Raw,
                    backend: "app.x.asr".to_string(),
                    model: "asr".to_string(),
                },
                words: text
                    .split_whitespace()
                    .map(|w| Word {
                        confidence,
                        ..Word::certain(w)
                    })
                    .collect(),
            }),
        }
    }

    /// The phrase's words are cut with it, and the parts' words join in
    /// order, lining up with the joined text. A part that heard nothing has no
    /// words to miss.
    #[test]
    fn the_parts_words_follow_their_text() {
        let first = kept_part(&heard("Rename the module, hang on.", 0.5), true, &phrases())
            .expect("goes on");
        assert_eq!(first.text, "Rename the module");
        let joined = join_transcripts(&[first, Transcript::text(""), heard("Then run them.", 0.9)]);
        assert_eq!(joined.text, "Rename the module Then run them.");
        let words = joined.words.expect("words");
        assert!(words.aligns_with(&joined.text));
        let confidence: Vec<f64> = words.words.iter().map(|w| w.confidence).collect();
        assert_eq!(confidence, [0.5, 0.5, 0.5, 0.9, 0.9, 0.9]);
    }

    /// One part without words, or from another model, and the whole take has
    /// none.
    #[test]
    fn a_part_without_the_same_words_leaves_the_take_none() {
        let from = |change: fn(&mut HeardBy)| {
            let mut part = heard("c", 0.5);
            change(&mut part.words.as_mut().unwrap().heard_by);
            part
        };
        for second in [
            Transcript::text("c"),
            from(|by| by.kind = WordConfidence::Calibrated),
            from(|by| by.model = "asr-large".to_string()),
            from(|by| by.backend = "app.x.other".to_string()),
        ] {
            let joined = join_transcripts(&[heard("a b", 0.5), second]);
            assert_eq!(joined.text, "a b c");
            assert!(joined.words.is_none());
        }
        assert!(join_transcripts(&[Transcript::text("a b")]).words.is_none());
    }

    fn phrases() -> Vec<String> {
        ["hang on", "wait", "hold on"].map(String::from).to_vec()
    }

    /// A take that stopped on silence after the phrase goes on, with the
    /// words before the phrase kept.
    #[test]
    fn a_part_ending_with_the_phrase_goes_on() {
        assert_eq!(
            kept_before_phrase("Rename the module, hang on.", true, &phrases()).as_deref(),
            Some("Rename the module")
        );
        assert_eq!(
            kept_before_phrase("Hold on", true, &phrases()).as_deref(),
            Some("")
        );
    }

    /// One the user stopped, or with the phrase anywhere but at the end,
    /// ends there.
    #[test]
    fn a_take_stopped_by_hand_or_without_the_phrase_ends() {
        assert_eq!(
            kept_before_phrase("Rename the module, hang on.", false, &phrases()),
            None
        );
        assert_eq!(
            kept_before_phrase("Wait for the build to finish.", true, &phrases()),
            None
        );
        assert_eq!(kept_before_phrase("", true, &phrases()), None);
        assert_eq!(kept_before_phrase("hang on", true, &[]), None);
    }

    /// The parts make one transcript, joined with a space, the phrase never
    /// in it, and a part that kept nothing leaves no double space.
    #[test]
    fn the_parts_join_into_one_transcript() {
        let mut parts = Vec::new();
        for (heard, on_silence) in [
            ("Rename the module, hang on.", true),
            ("hold on", true),
            ("and update its tests. Wait!", true),
        ] {
            parts.push(kept_before_phrase(heard, on_silence, &phrases()).unwrap());
        }
        parts.push("Then run them.".to_string());
        assert_eq!(
            join_parts(&parts),
            "Rename the module and update its tests. Then run them."
        );
        assert_eq!(join_parts(&["Only this.".to_string()]), "Only this.");
        assert_eq!(join_parts(&[String::new(), String::new()]), "");
    }
}
