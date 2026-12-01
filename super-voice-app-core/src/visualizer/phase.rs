// SPDX-License-Identifier: GPL-3.0-only
//! Each feature's phase, ported from the COSMIC applet, and the choice of
//! which one the menu bar item shows.

use std::time::{Duration, Instant};

use super::Feature;
use crate::events::Event;

/// Where the menu bar item believes the daemon is in a recording cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingState {
    Idle,
    Recording,
    Processing,
}

impl RecordingState {
    /// Fold a `recording_state` event into the current state.
    ///
    /// The daemon publishes `recording_state{is_recording:false}` and
    /// `transcribing_started` on two different topics, and forwards every
    /// topic of a subscription on its own task, so the two frames can reach
    /// the menu bar item in either order. When the transcribing frame wins that race
    /// the menu bar item is already `Processing`, and reading the mic stop as "not
    /// recording, so idle" would cancel the transcribing animation for the
    /// rest of the cycle. `Processing` therefore stays put here;
    /// `transcribing_stopped` is the only event that returns us to `Idle`.
    fn with_recording_flag(self, is_recording: bool) -> Self {
        match (self, is_recording) {
            (_, true) => Self::Recording,
            (Self::Recording | Self::Processing, false) => Self::Processing,
            (Self::Idle, false) => Self::Idle,
        }
    }
}

/// One lifecycle event from the daemon's `/events` stream, as the menu bar item's
/// cycle state machine sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CycleEvent {
    /// `recording_state` — mic capture started (`true`) or ended (`false`).
    RecordingFlag(bool),
    /// `transcribing_started` — model decode of the captured audio began.
    TranscribingStarted,
    /// `transcribing_stopped` — the cycle is over, success or failure.
    TranscribingStopped,
}

/// What a transition leaves for the caller to do to the drawing components,
/// which the phase itself knows nothing about.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PhaseChange {
    /// The animation clock just started, so the working-animation component
    /// has to be reset before it draws its first frame.
    pub animation_restarted: bool,
    /// Live audio has stopped, so the visualization is holding stale bars.
    pub visualization_stale: bool,
}

/// The recording cycle as the menu bar item tracks it: which phase we are in, plus
/// the clock that drives the transcribing animation.
///
/// Each event of a cycle is a separate `/events` topic and the daemon
/// forwards every topic of a subscription on its own task, so they arrive in
/// any order. [`Self::apply`] is written to be order-insensitive, and the
/// tests drive every interleaving of a cycle through it.
#[derive(Debug)]
pub struct RecordingPhase {
    state: RecordingState,
    /// Start of the current transcribing phase; `Some` only while
    /// the animation runs, used to derive its elapsed time.
    animation_start: Option<Instant>,
}

impl Default for RecordingPhase {
    fn default() -> Self {
        Self {
            state: RecordingState::Idle,
            animation_start: None,
        }
    }
}

impl RecordingPhase {
    /// Mic capture is live, so the menu bar item draws the audio visualization.
    #[must_use]
    pub fn is_recording(&self) -> bool {
        self.state == RecordingState::Recording
    }

    /// The daemon is decoding, so the menu bar item draws the working animation.
    #[must_use]
    pub fn is_transcribing(&self) -> bool {
        self.state == RecordingState::Processing
    }

    /// Either live audio or the wait is showing.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.is_recording() || self.is_transcribing()
    }

    /// How long the working animation has been running, in milliseconds.
    /// `None` whenever it isn't running.
    #[must_use]
    pub fn animation_elapsed_ms(&self, now: Instant) -> Option<f32> {
        self.animation_start
            .map(|start| now.saturating_duration_since(start).as_secs_f32() * 1000.0)
    }

    /// Fold one lifecycle event in, returning the work the caller owes the
    /// drawing components.
    pub fn apply(&mut self, event: CycleEvent, now: Instant) -> PhaseChange {
        match event {
            CycleEvent::RecordingFlag(is_recording) => {
                // Mic capture ended, so the live bars are stale whether or
                // not `transcribing_started` already moved us to Processing.
                let visualization_stale = !is_recording && self.state != RecordingState::Idle;
                let next = self.state.with_recording_flag(is_recording);
                let mut change = self.enter(next, now);
                change.visualization_stale = visualization_stale;
                change
            }
            CycleEvent::TranscribingStarted => {
                // The mirror of the race handled in `with_recording_flag`:
                // only enter Processing mid-cycle, never resurrect it after
                // `transcribing_stopped` already returned us to Idle.
                if self.state == RecordingState::Idle {
                    return PhaseChange::default();
                }
                self.enter(RecordingState::Processing, now)
            }
            CycleEvent::TranscribingStopped => {
                let mut change = self.enter(RecordingState::Idle, now);
                change.visualization_stale = true;
                change
            }
        }
    }

    /// Move to `next`, starting or stopping the animation clock with it. The
    /// clock survives a Processing → Processing transition, so a second event
    /// that lands in the same phase doesn't restart the animation mid-cycle.
    fn enter(&mut self, next: RecordingState, now: Instant) -> PhaseChange {
        let mut change = PhaseChange::default();
        if next == RecordingState::Processing {
            if self.animation_start.is_none() {
                self.animation_start = Some(now);
                change.animation_restarted = true;
            }
        } else {
            self.animation_start = None;
        }
        self.state = next;
        change
    }
}

/// What the daemon is doing with an utterance, as the menu bar item sees it.
///
/// Three states, not two, because accepting an utterance and producing audio
/// for it are separated by however long the backend takes. A remote API can
/// leave that gap seconds wide, and a panel that jumps straight to a flat
/// visualizer looks broken. `Synthesizing` is that gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeechState {
    Idle,
    Synthesizing,
    Speaking,
}

/// One event of an utterance from Super TTS's `/events` stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeechEvent {
    /// `speaking_state`: an utterance was accepted (`true`) or is over
    /// (`false`), however it ended.
    SpeakingFlag(bool),
    /// `speech_progress`: how much of the utterance has played so far.
    Progress { spoken_ms: u64 },
}

/// An utterance as the menu bar item tracks it, plus the clock behind the
/// synthesizing animation.
#[derive(Debug)]
pub struct SpeechPhase {
    state: SpeechState,
    animation_start: Option<Instant>,
}

impl Default for SpeechPhase {
    fn default() -> Self {
        Self {
            state: SpeechState::Idle,
            animation_start: None,
        }
    }
}

impl SpeechPhase {
    /// Audio is playing, so the menu bar item draws the audio visualization.
    #[must_use]
    pub fn is_speaking(&self) -> bool {
        self.state == SpeechState::Speaking
    }

    /// The backend is producing the first audio, so the menu bar item draws the
    /// working animation.
    #[must_use]
    pub fn is_synthesizing(&self) -> bool {
        self.state == SpeechState::Synthesizing
    }

    /// Either live audio or the wait is showing.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.is_speaking() || self.is_synthesizing()
    }

    #[must_use]
    pub fn animation_elapsed_ms(&self, now: Instant) -> Option<f32> {
        self.animation_start
            .map(|start| now.saturating_duration_since(start).as_secs_f32() * 1000.0)
    }

    /// Fold one utterance event in, returning the work the caller owes the
    /// drawing components.
    ///
    /// Accepting an utterance lands in `Synthesizing`, not `Speaking`: the
    /// daemon accepts it before any audio exists, so claiming speech then
    /// would put a flat visualizer up for the whole gap. A `speech_progress`
    /// with `spoken_ms > 0` is what promotes it.
    ///
    /// Progress while idle is ignored. It is either a straggler from an
    /// utterance that already ended, which must not bring the visualizer back
    /// with nothing to end it, or the first frame of one whose
    /// `speaking_state` has not arrived yet, which the next frame repeats.
    pub fn apply(&mut self, event: SpeechEvent, now: Instant) -> PhaseChange {
        match event {
            SpeechEvent::SpeakingFlag(true) => {
                if self.state == SpeechState::Idle {
                    self.enter(SpeechState::Synthesizing, now)
                } else {
                    PhaseChange::default()
                }
            }
            SpeechEvent::SpeakingFlag(false) => {
                let visualization_stale = self.state == SpeechState::Speaking;
                let mut change = self.enter(SpeechState::Idle, now);
                change.visualization_stale = visualization_stale;
                change
            }
            SpeechEvent::Progress { spoken_ms } => {
                if spoken_ms > 0 && self.state == SpeechState::Synthesizing {
                    self.enter(SpeechState::Speaking, now)
                } else {
                    PhaseChange::default()
                }
            }
        }
    }

    fn enter(&mut self, next: SpeechState, now: Instant) -> PhaseChange {
        let mut change = PhaseChange::default();
        if next == SpeechState::Synthesizing {
            if self.animation_start.is_none() {
                self.animation_start = Some(now);
                change.animation_restarted = true;
            }
        } else {
            self.animation_start = None;
        }
        self.state = next;
        change
    }
}

/// A feature's activity: speech to text records and then transcribes, Super TTS
/// synthesizes and then speaks. Either way there is a phase with live audio,
/// drawn as the visualization, and a phase of waiting, drawn as the working
/// animation.
#[derive(Debug)]
pub enum Phase {
    Recording(RecordingPhase),
    Speech(SpeechPhase),
}

impl Phase {
    /// Live audio: the microphone while recording, the speakers while
    /// speaking.
    #[must_use]
    pub fn has_live_audio(&self) -> bool {
        match self {
            Self::Recording(p) => p.is_recording(),
            Self::Speech(p) => p.is_speaking(),
        }
    }

    /// Waiting on the model: transcribing, or synthesizing the first audio.
    #[must_use]
    pub fn is_working(&self) -> bool {
        match self {
            Self::Recording(p) => p.is_transcribing(),
            Self::Speech(p) => p.is_synthesizing(),
        }
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        self.has_live_audio() || self.is_working()
    }

    #[must_use]
    pub fn animation_elapsed_ms(&self, now: Instant) -> Option<f32> {
        match self {
            Self::Recording(p) => p.animation_elapsed_ms(now),
            Self::Speech(p) => p.animation_elapsed_ms(now),
        }
    }
}

/// What the menu bar item shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Showing {
    /// Nothing is active: the resting icon.
    Rest,
    /// Live audio of this feature: the visualization.
    Live(Feature),
    /// This feature is waiting on the model: the working animation.
    Working { feature: Feature, elapsed_ms: f32 },
}

impl Showing {
    /// The shown feature's state, [`FeatureState::Ready`] at rest: the word
    /// `VoiceOver` reads for the item.
    #[must_use]
    pub fn state(self) -> FeatureState {
        match self {
            Self::Rest => FeatureState::Ready,
            Self::Live(Feature::Stt) => FeatureState::Listening,
            Self::Working {
                feature: Feature::Stt,
                ..
            } => FeatureState::Transcribing,
            Self::Working {
                feature: Feature::Tts,
                ..
            } => FeatureState::Preparing,
            Self::Live(Feature::Tts) => FeatureState::Speaking,
        }
    }
}

/// Where one feature is, whatever the item shows: what the menu's status
/// lines say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeatureState {
    /// Nothing under way.
    Ready,
    /// Speech to text records.
    Listening,
    /// Speech to text waits on its model.
    Transcribing,
    /// Text to speech waits for its first audio.
    Preparing,
    /// Text to speech plays.
    Speaking,
}

/// How long each feature stays in front while both are active.
const ALTERNATE: Duration = Duration::from_secs(3);

/// Both features' phases, and which one the menu bar item shows.
#[derive(Debug, Default)]
pub struct Activity {
    recording: RecordingPhase,
    speech: SpeechPhase,
    /// When both features became active; the alternation counts from here, so
    /// it needs no timer.
    both_since: Option<Instant>,
}

impl Activity {
    /// Fold one daemon event in. Events that are not a phase's are ignored.
    pub fn apply(&mut self, event: &Event, now: Instant) -> PhaseChange {
        let change = match event {
            Event::Recording(on) => self.recording.apply(CycleEvent::RecordingFlag(*on), now),
            Event::Transcribing(true) => self.recording.apply(CycleEvent::TranscribingStarted, now),
            Event::Transcribing(false) => {
                self.recording.apply(CycleEvent::TranscribingStopped, now)
            }
            Event::Speaking { is_speaking, .. } => self
                .speech
                .apply(SpeechEvent::SpeakingFlag(*is_speaking), now),
            Event::SpeechProgress { spoken_ms } => self.speech.apply(
                SpeechEvent::Progress {
                    spoken_ms: *spoken_ms,
                },
                now,
            ),
            // The stream is gone, dropped or refused: nothing will say the
            // activity ended, so rest now.
            Event::Disconnected | Event::Blocked(_) => {
                let was_live = self.has_live_audio();
                *self = Self::default();
                return PhaseChange {
                    animation_restarted: false,
                    visualization_stale: was_live,
                };
            }
            _ => return PhaseChange::default(),
        };
        match (self.both_active(), self.both_since) {
            (true, None) => self.both_since = Some(now),
            (false, Some(_)) => self.both_since = None,
            _ => {}
        }
        change
    }

    /// Whether both features are active, so they take turns in front.
    #[must_use]
    pub fn both_active(&self) -> bool {
        self.recording.is_active() && self.speech.is_active()
    }

    fn has_live_audio(&self) -> bool {
        self.recording.is_recording() || self.speech.is_speaking()
    }

    /// Where `feature` is. Unlike [`Self::showing`], it doesn't alternate:
    /// each feature answers for itself.
    #[must_use]
    pub fn state(&self, feature: Feature) -> FeatureState {
        match feature {
            Feature::Stt if self.recording.is_recording() => FeatureState::Listening,
            Feature::Stt if self.recording.is_transcribing() => FeatureState::Transcribing,
            Feature::Tts if self.speech.is_speaking() => FeatureState::Speaking,
            Feature::Tts if self.speech.is_synthesizing() => FeatureState::Preparing,
            Feature::Stt | Feature::Tts => FeatureState::Ready,
        }
    }

    /// What to show at `now`. With both features active, each takes a turn of
    /// three seconds, speech to text first.
    #[must_use]
    pub fn showing(&self, now: Instant) -> Showing {
        let stt = self.recording.is_active();
        let tts = self.speech.is_active();
        let feature = match (stt, tts) {
            (false, false) => return Showing::Rest,
            (true, false) => Feature::Stt,
            (false, true) => Feature::Tts,
            (true, true) => {
                let since = self.both_since.unwrap_or(now);
                let turns =
                    now.saturating_duration_since(since).as_millis() / ALTERNATE.as_millis();
                if turns.is_multiple_of(2) {
                    Feature::Stt
                } else {
                    Feature::Tts
                }
            }
        };
        match feature {
            Feature::Stt if self.recording.is_transcribing() => Showing::Working {
                feature,
                elapsed_ms: self.recording.animation_elapsed_ms(now).unwrap_or(0.0),
            },
            Feature::Tts if self.speech.is_synthesizing() => Showing::Working {
                feature,
                elapsed_ms: self.speech.animation_elapsed_ms(now).unwrap_or(0.0),
            },
            _ => Showing::Live(feature),
        }
    }
}

#[cfg(test)]
mod tests;
