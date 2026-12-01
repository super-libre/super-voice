// SPDX-License-Identifier: GPL-3.0-only
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::{Activity, Showing};
use crate::events::Event;
use crate::visualizer::Feature;

/// The instant every test starts from. `Instant` has no constructor, so one
/// is taken once and each test passes it (plus an offset) to the phases.
fn t0() -> Instant {
    static BASE: OnceLock<Instant> = OnceLock::new();
    *BASE.get_or_init(Instant::now)
}

mod recording_state_tests {
    use super::super::RecordingState;

    #[test]
    fn mic_start_always_enters_recording() {
        for state in [
            RecordingState::Idle,
            RecordingState::Recording,
            RecordingState::Processing,
        ] {
            assert_eq!(state.with_recording_flag(true), RecordingState::Recording);
        }
    }

    #[test]
    fn mic_stop_from_recording_enters_processing() {
        assert_eq!(
            RecordingState::Recording.with_recording_flag(false),
            RecordingState::Processing,
        );
    }

    #[test]
    fn mic_stop_after_transcribing_started_stays_processing() {
        // Regression guard: `transcribing_started` and
        // `recording_state{is_recording:false}` race on the wire, and when the
        // transcribing frame lands first this event used to knock the menu bar item
        // back to `Idle`, so the transcribing animation never appeared. Which
        // way the race falls is per connection, so with two menu bar items on the
        // panel one side would animate and the other would not.
        assert_eq!(
            RecordingState::Processing.with_recording_flag(false),
            RecordingState::Processing,
        );
    }

    #[test]
    fn mic_stop_while_idle_stays_idle() {
        assert_eq!(
            RecordingState::Idle.with_recording_flag(false),
            RecordingState::Idle,
        );
    }
}

mod recording_phase_tests {
    //! The daemon publishes the events of one cycle in a fixed order but
    //! forwards each topic on its own task, so the menu bar item can see them in any
    //! order. These tests drive the orderings the wire can actually produce
    //! and pin two properties: the animation is up for the whole transcribing
    //! phase, and it is never left running once the cycle closes.
    use super::super::{
        CycleEvent,
        CycleEvent::{RecordingFlag, TranscribingStarted, TranscribingStopped},
        RecordingPhase,
    };
    use super::t0;

    /// The three events that close a cycle, in the order the daemon publishes
    /// them. Each is its own topic, so any permutation can reach the menu bar item.
    const CLOSING_ORDERS: [[CycleEvent; 3]; 6] = [
        [
            RecordingFlag(false),
            TranscribingStarted,
            TranscribingStopped,
        ],
        [
            RecordingFlag(false),
            TranscribingStopped,
            TranscribingStarted,
        ],
        [
            TranscribingStarted,
            RecordingFlag(false),
            TranscribingStopped,
        ],
        [
            TranscribingStarted,
            TranscribingStopped,
            RecordingFlag(false),
        ],
        [
            TranscribingStopped,
            RecordingFlag(false),
            TranscribingStarted,
        ],
        [
            TranscribingStopped,
            TranscribingStarted,
            RecordingFlag(false),
        ],
    ];

    /// A phase that has just seen `recording_state{is_recording:true}`.
    fn recording() -> RecordingPhase {
        let mut phase = RecordingPhase::default();
        let change = phase.apply(RecordingFlag(true), t0());
        assert!(phase.is_recording());
        assert!(!change.animation_restarted);
        phase
    }

    #[test]
    fn transcribing_animation_runs_whichever_way_the_mic_stop_race_falls() {
        // The regression this suite exists for: `transcribing_started` and
        // `recording_state{is_recording:false}` are published microseconds
        // apart on two topics, so either can arrive first. Both menu bar items on a
        // panel hold their own `/events` connection and so race separately,
        // which is what made the animation show up on one side only.
        for order in [
            [RecordingFlag(false), TranscribingStarted],
            [TranscribingStarted, RecordingFlag(false)],
        ] {
            let mut phase = recording();
            let restarts = order
                .iter()
                .filter(|event| phase.apply(**event, t0()).animation_restarted)
                .count();

            assert!(
                phase.is_transcribing(),
                "{order:?} left the transcribing animation off",
            );
            assert!(
                phase.animation_elapsed_ms(t0()).is_some(),
                "{order:?} left the animation clock stopped",
            );
            assert!(
                !phase.is_recording(),
                "{order:?} kept drawing the audio visualization",
            );
            assert_eq!(restarts, 1, "{order:?} restarted the animation {restarts}x");
        }
    }

    #[test]
    fn every_interleaving_of_a_cycle_ends_idle() {
        // The mirror property: no ordering may leave the menu bar item animating
        // forever, which is what dropping the `transcribing_started` guard
        // would cause when `transcribing_stopped` arrives first.
        for order in CLOSING_ORDERS {
            let mut phase = recording();
            for event in order {
                phase.apply(event, t0());
            }

            assert!(!phase.is_transcribing(), "{order:?} stayed in transcribing");
            assert!(!phase.is_recording(), "{order:?} stayed in recording");
            assert!(
                phase.animation_elapsed_ms(t0()).is_none(),
                "{order:?} left the animation clock running",
            );
        }
    }

    #[test]
    fn every_interleaving_clears_the_visualization() {
        // Whichever event ends the cycle has to retire the audio bars, or the
        // menu bar item redraws the last frame of a finished take.
        for order in CLOSING_ORDERS {
            let mut phase = recording();
            let cleared = order
                .iter()
                .any(|event| phase.apply(*event, t0()).visualization_stale);

            assert!(cleared, "{order:?} never marked the visualization stale");
        }
    }

    #[test]
    fn a_late_transcribing_started_is_ignored() {
        let mut phase = recording();
        phase.apply(TranscribingStopped, t0());

        let change = phase.apply(TranscribingStarted, t0());

        assert!(!phase.is_transcribing(), "a closed cycle came back to life");
        assert!(!change.animation_restarted);
        assert!(phase.animation_elapsed_ms(t0()).is_none());
    }

    #[test]
    fn a_silent_take_closes_without_animating() {
        // Nothing was spoken, so the daemon skips `transcribing_started`
        // entirely and closes the cycle straight after the mic stops.
        let mut phase = recording();

        assert!(phase.apply(RecordingFlag(false), t0()).visualization_stale);
        assert!(phase.is_transcribing());
        phase.apply(TranscribingStopped, t0());

        assert!(!phase.is_transcribing());
        assert!(phase.animation_elapsed_ms(t0()).is_none());
    }

    #[test]
    fn each_cycle_restarts_the_animation() {
        let mut phase = recording();
        for event in CLOSING_ORDERS[0] {
            phase.apply(event, t0());
        }

        phase.apply(RecordingFlag(true), t0());
        let change = phase.apply(TranscribingStarted, t0());

        assert!(
            change.animation_restarted,
            "the second cycle reused the first cycle's animation clock",
        );
    }

    #[test]
    fn a_stray_mic_stop_while_idle_changes_nothing() {
        let mut phase = RecordingPhase::default();

        let change = phase.apply(RecordingFlag(false), t0());

        assert!(!phase.is_recording());
        assert!(!phase.is_transcribing());
        assert_eq!(change, super::super::PhaseChange::default());
    }
}

mod speech_phase_tests {
    use super::super::{
        SpeechEvent, SpeechEvent::Progress, SpeechEvent::SpeakingFlag, SpeechPhase,
    };
    use super::t0;

    #[test]
    fn an_accepted_utterance_waits_for_audio_before_the_visualizer() {
        let mut phase = SpeechPhase::default();
        let change = phase.apply(SpeakingFlag(true), t0());
        assert!(phase.is_synthesizing());
        assert!(change.animation_restarted);
        assert!(phase.animation_elapsed_ms(t0()).is_some());

        // Progress with nothing played yet is still the gap.
        phase.apply(Progress { spoken_ms: 0 }, t0());
        assert!(phase.is_synthesizing());

        phase.apply(Progress { spoken_ms: 40 }, t0());
        assert!(phase.is_speaking());
        assert!(phase.animation_elapsed_ms(t0()).is_none());
    }

    #[test]
    fn the_end_of_an_utterance_returns_to_idle_from_either_phase() {
        for events in [
            vec![SpeakingFlag(true)],
            vec![SpeakingFlag(true), Progress { spoken_ms: 40 }],
        ] {
            let mut phase = SpeechPhase::default();
            for event in events {
                phase.apply(event, t0());
            }
            let was_speaking = phase.is_speaking();
            let change = phase.apply(SpeakingFlag(false), t0());
            assert!(!phase.is_speaking() && !phase.is_synthesizing());
            assert!(phase.animation_elapsed_ms(t0()).is_none());
            assert_eq!(change.visualization_stale, was_speaking);
        }
    }

    /// A progress frame from an utterance that already ended must not bring
    /// the visualizer back: nothing would take it down again.
    #[test]
    fn a_straggling_progress_frame_does_not_resurrect_an_utterance() {
        let mut phase = SpeechPhase::default();
        for event in [
            SpeakingFlag(true),
            Progress { spoken_ms: 40 },
            SpeakingFlag(false),
            Progress { spoken_ms: 80 },
        ] {
            phase.apply(event, t0());
        }
        assert!(!phase.is_speaking() && !phase.is_synthesizing());
    }

    /// A second `speaking_state{true}` mid-utterance keeps the animation
    /// clock, rather than restarting the animation.
    #[test]
    fn a_repeated_start_does_not_restart_the_animation() {
        let mut phase = SpeechPhase::default();
        phase.apply(SpeakingFlag(true), t0());
        let change = phase.apply(SpeakingFlag(true), t0());
        assert!(!change.animation_restarted);
        assert!(phase.is_synthesizing());
    }

    #[test]
    fn progress_while_idle_is_ignored() {
        let mut phase = SpeechPhase::default();
        let change = phase.apply(SpeechEvent::Progress { spoken_ms: 40 }, t0());
        assert!(!phase.is_speaking() && !phase.is_synthesizing());
        assert_eq!(change, super::super::PhaseChange::default());
    }
}

#[cfg(test)]
mod phase_tests {
    //! [`Phase`] is what the panel asks of either product: live audio to
    //! draw, a wait to animate, or neither. Each product's stages have to map
    //! onto the same three answers.
    use super::super::{CycleEvent, Phase, RecordingPhase, SpeechEvent, SpeechPhase};
    use super::t0;

    /// (live audio, working, active, animation clock running)
    fn answers(phase: &Phase) -> (bool, bool, bool, bool) {
        (
            phase.has_live_audio(),
            phase.is_working(),
            phase.is_active(),
            phase.animation_elapsed_ms(t0()).is_some(),
        )
    }

    fn recording(events: &[CycleEvent]) -> Phase {
        let mut phase = RecordingPhase::default();
        for event in events {
            phase.apply(*event, t0());
        }
        Phase::Recording(phase)
    }

    fn speech(events: &[SpeechEvent]) -> Phase {
        let mut phase = SpeechPhase::default();
        for event in events {
            phase.apply(*event, t0());
        }
        Phase::Speech(phase)
    }

    #[test]
    fn an_idle_product_asks_for_nothing() {
        assert_eq!(answers(&recording(&[])), (false, false, false, false));
        assert_eq!(answers(&speech(&[])), (false, false, false, false));
    }

    #[test]
    fn recording_and_speaking_are_live_audio() {
        let recording = recording(&[CycleEvent::RecordingFlag(true)]);
        let speaking = speech(&[
            SpeechEvent::SpeakingFlag(true),
            SpeechEvent::Progress { spoken_ms: 40 },
        ]);
        assert_eq!(answers(&recording), (true, false, true, false));
        assert_eq!(answers(&speaking), (true, false, true, false));
    }

    #[test]
    fn transcribing_and_synthesizing_are_a_wait_with_a_running_clock() {
        let transcribing = recording(&[
            CycleEvent::RecordingFlag(true),
            CycleEvent::RecordingFlag(false),
        ]);
        let synthesizing = speech(&[SpeechEvent::SpeakingFlag(true)]);
        assert_eq!(answers(&transcribing), (false, true, true, true));
        assert_eq!(answers(&synthesizing), (false, true, true, true));
    }
}

mod activity_tests {
    use super::t0;
    use super::*;
    use crate::visualizer::phase::PhaseChange;

    pub(super) fn both_active(now: Instant) -> Activity {
        let mut activity = Activity::default();
        activity.apply(&Event::Recording(true), now);
        activity.apply(
            &Event::Speaking {
                is_speaking: true,
                utterance_id: None,
            },
            now,
        );
        activity.apply(&Event::SpeechProgress { spoken_ms: 40 }, now);
        activity
    }

    #[test]
    fn activity_alternates_every_3_s() {
        let t = t0();
        let activity = both_active(t);
        assert_eq!(activity.showing(t), Showing::Live(Feature::Stt));
        assert_eq!(
            activity.showing(t + Duration::from_secs(3)),
            Showing::Live(Feature::Tts)
        );
        assert_eq!(
            activity.showing(t + Duration::from_secs(6)),
            Showing::Live(Feature::Stt)
        );
    }

    #[test]
    fn alternation_starts_when_the_second_feature_became_active() {
        let t = t0();
        let mut activity = Activity::default();
        activity.apply(&Event::Recording(true), t);
        let later = t + Duration::from_secs(10);
        activity.apply(
            &Event::Speaking {
                is_speaking: true,
                utterance_id: None,
            },
            later,
        );
        activity.apply(&Event::SpeechProgress { spoken_ms: 40 }, later);
        assert_eq!(activity.showing(later), Showing::Live(Feature::Stt));
    }

    #[test]
    fn working_reports_elapsed() {
        let t = t0();
        let mut activity = Activity::default();
        activity.apply(&Event::Recording(true), t);
        activity.apply(&Event::Transcribing(true), t);
        assert_eq!(
            activity.showing(t + Duration::from_millis(500)),
            Showing::Working {
                feature: Feature::Stt,
                elapsed_ms: 500.0
            }
        );
    }

    #[test]
    fn both_active_while_both_features_are() {
        let t = t0();
        let mut activity = Activity::default();
        assert!(!activity.both_active());
        activity.apply(&Event::Recording(true), t);
        assert!(!activity.both_active());
        assert!(both_active(t).both_active());
        let mut both = both_active(t);
        both.apply(&Event::Transcribing(false), t);
        assert!(!both.both_active());
    }

    #[test]
    fn a_disconnect_rests() {
        let t = t0();
        let mut activity = Activity::default();
        activity.apply(&Event::Recording(true), t);
        assert_eq!(activity.showing(t), Showing::Live(Feature::Stt));
        activity.apply(&Event::Disconnected, t);
        assert_eq!(activity.showing(t), Showing::Rest);
    }

    /// The daemon refusing the app ends its stream as a drop does: nothing
    /// will say the take ended, so the item rests now.
    #[test]
    fn a_refusal_rests() {
        let t = t0();
        let mut activity = both_active(t);
        let change = activity.apply(&Event::Blocked("user_denied".into()), t);
        assert!(change.visualization_stale);
        assert_eq!(activity.showing(t), Showing::Rest);
        assert!(!activity.both_active());
    }

    #[test]
    fn other_events_are_ignored() {
        let t = t0();
        let mut activity = Activity::default();
        let change = activity.apply(
            &Event::MicrophoneLevel {
                level: 1.0,
                is_speech: true,
                bands: vec![],
                total_energy: 1.0,
            },
            t,
        );
        assert_eq!(change, PhaseChange::default());
        assert_eq!(activity.showing(t), Showing::Rest);
    }
}

mod feature_state_tests {
    use super::t0;
    use super::*;
    use crate::visualizer::phase::FeatureState;

    fn states(activity: &Activity) -> (FeatureState, FeatureState) {
        (activity.state(Feature::Stt), activity.state(Feature::Tts))
    }

    #[test]
    fn both_features_start_ready() {
        assert_eq!(
            states(&Activity::default()),
            (FeatureState::Ready, FeatureState::Ready)
        );
    }

    #[test]
    fn speech_to_text_listens_then_transcribes() {
        let t = t0();
        let mut activity = Activity::default();
        activity.apply(&Event::Recording(true), t);
        assert_eq!(
            states(&activity),
            (FeatureState::Listening, FeatureState::Ready)
        );
        activity.apply(&Event::Recording(false), t);
        activity.apply(&Event::Transcribing(true), t);
        assert_eq!(
            states(&activity),
            (FeatureState::Transcribing, FeatureState::Ready)
        );
        activity.apply(&Event::Transcribing(false), t);
        assert_eq!(
            states(&activity),
            (FeatureState::Ready, FeatureState::Ready)
        );
    }

    #[test]
    fn text_to_speech_prepares_then_speaks() {
        let t = t0();
        let mut activity = Activity::default();
        activity.apply(
            &Event::Speaking {
                is_speaking: true,
                utterance_id: None,
            },
            t,
        );
        assert_eq!(
            states(&activity),
            (FeatureState::Ready, FeatureState::Preparing)
        );
        activity.apply(&Event::SpeechProgress { spoken_ms: 40 }, t);
        assert_eq!(
            states(&activity),
            (FeatureState::Ready, FeatureState::Speaking)
        );
    }

    /// While both are active the item alternates, but each status line keeps
    /// its own feature's state.
    #[test]
    fn each_feature_keeps_its_state_while_the_item_alternates() {
        let t = t0();
        let activity = activity_tests::both_active(t);
        assert_eq!(
            activity.showing(t + Duration::from_secs(3)),
            Showing::Live(Feature::Tts)
        );
        assert_eq!(
            states(&activity),
            (FeatureState::Listening, FeatureState::Speaking)
        );
    }

    /// What the item shows reads as the shown feature's state: the word
    /// `VoiceOver` says.
    #[test]
    fn what_shows_reads_as_its_features_state() {
        for (showing, state) in [
            (Showing::Rest, FeatureState::Ready),
            (Showing::Live(Feature::Stt), FeatureState::Listening),
            (
                Showing::Working {
                    feature: Feature::Stt,
                    elapsed_ms: 0.0,
                },
                FeatureState::Transcribing,
            ),
            (
                Showing::Working {
                    feature: Feature::Tts,
                    elapsed_ms: 0.0,
                },
                FeatureState::Preparing,
            ),
            (Showing::Live(Feature::Tts), FeatureState::Speaking),
        ] {
            assert_eq!(showing.state(), state, "{showing:?}");
        }
    }

    /// Shown alone, a feature reads as its own state.
    #[test]
    fn a_feature_shown_alone_reads_as_itself() {
        let t = t0();
        let mut activity = Activity::default();
        activity.apply(&Event::Recording(true), t);
        assert_eq!(activity.showing(t).state(), activity.state(Feature::Stt));
        activity.apply(&Event::Recording(false), t);
        assert_eq!(activity.showing(t).state(), activity.state(Feature::Stt));
    }
}
