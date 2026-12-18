// SPDX-License-Identifier: GPL-3.0-only

//! Super Voice's event bus for the `/events` SSE stream: one bus for both
//! features.
//!
//! The bus, the core topics every daemon publishes (`frequency_bands`,
//! `daemon_status_changed`, `download_progress`, `registry_install`) and the
//! stream itself are `super_engine_daemon::events`. What is Super Voice's is
//! the table below: speech to text's recording and transcription topics, whose
//! payloads and publishers are here, and text to speech's playback topics,
//! whose payloads and publishers are in [`crate::tts::daemon::events`].
//! [`event_topics!`] generates the [`Topic`] enum, the [`EventBus`] and the
//! [`AnyReceiver`] from these rows plus the core ones.
//!
//! The wire shape of each topic is set by the structs below and matches
//! the topic tables in `docs/protocol/endpoints/v1/events.md` exactly.
//!
//! [`event_topics!`]: super_engine_daemon::event_topics

use serde::Serialize;
use super_engine_daemon::events::STATE_BUF_CAPACITY;
use super_voice_shared::models::protocol::PreviewSource;

// ---------- Event payload types ----------------------------------------------

#[derive(Clone, Debug, Serialize)]
pub struct RecordingStartedEvent {
    pub client_id: String,
    pub timestamp: String,
    pub write_mode: bool,
}

/// `recording_stopped` — mic capture ended (before transcription).
#[derive(Clone, Debug, Serialize)]
pub struct RecordingStoppedEvent {
    pub client_id: String,
    pub timestamp: String,
}

/// `transcribing_started` — model decode of the captured audio began.
#[derive(Clone, Debug, Serialize)]
pub struct TranscribingStartedEvent {
    pub client_id: String,
    pub timestamp: String,
}

/// `transcribing_stopped` — decode + typing finished; carries the outcome.
#[derive(Clone, Debug, Serialize)]
pub struct TranscribingStoppedEvent {
    pub client_id: String,
    pub timestamp: String,
    pub transcription_success: bool,
    /// Whether the take succeeded and heard no speech, so it came to no
    /// words. `false` when it failed.
    pub no_speech: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Why a dictation was not typed: what `typing_failed`'s `reason` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TypingFailure {
    /// The daemon may not type: Device Control (Accessibility before macOS
    /// 27) is switched off for it.
    NotAllowed,
    /// Another app held secure keyboard entry (a password field).
    SecureInput,
    /// The keyboard failed for another reason, or could not be built.
    Failed,
}

/// `typing_failed` — a write-mode dictation was transcribed and could not be
/// typed. Its words went to the clipboard instead, when `copied`.
#[derive(Clone, Debug, Serialize)]
pub struct TypingFailedEvent {
    pub client_id: String,
    pub timestamp: String,
    pub reason: TypingFailure,
    /// Whether the words are on the clipboard.
    pub copied: bool,
    /// The words, as they would have been typed.
    pub transcription: String,
    /// Deprecated: the same words as `transcription`, under the name the
    /// event had first. Kept for clients released before `transcription`.
    pub text: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct RecordingStateEvent {
    pub is_recording: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct SttEvent {
    /// A partial's preview. On a final, deprecated: the same words as
    /// `transcription`, kept for clients released before it.
    pub text: String,
    /// A final's transcript, the name the rest of the protocol gives one.
    /// Set on every final, absent on a partial, whose `text` is a preview.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcription: Option<String>,
    pub confidence: f32,
    /// What a `partial_stt` text spans — set on every partial, absent on a
    /// final, which is neither kind of preview.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<PreviewSource>,
    /// Whether a final's take heard no speech, so its `text` is empty. Set
    /// on every final, absent on a partial.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_speech: Option<bool>,
}

/// One session, as the `assistants` topic's events name it: by its
/// assistant, or by the key made by hand it came with, and its id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SessionName {
    /// Its assistant. Absent for a key made by hand's session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assistant: Option<super_voice_shared::models::assistants::AssistantId>,
    /// The key made by hand it came with, by the key's id. Absent for an
    /// assistant's session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_key: Option<String>,
    /// Its id. Absent for a session that names none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

/// What a session is doing, as `session_state` says it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "a wire shape: each flag is one thing the session is doing"
)]
pub struct SessionState {
    pub speaking: bool,
    /// The utterance it speaks, while it speaks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utterance_id: Option<String>,
    pub listening: bool,
    pub dictating: bool,
    pub muted: bool,
}

/// An event of the `assistants` topic: the assistants' sessions, live. Each
/// carries `event`, what happened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum AssistantsEvent {
    /// The session a shortcut dictation goes to changed, or none holds now:
    /// `focus` is what `GET /assistants` gives, absent when none.
    FocusChanged {
        #[serde(skip_serializing_if = "Option::is_none")]
        focus: Option<super_voice_shared::models::assistants::AssistantFocus>,
    },
    /// A session started or stopped speaking, listening or dictating, or
    /// was muted or unmuted.
    SessionState {
        #[serde(flatten)]
        session: SessionName,
        #[serde(flatten)]
        state: SessionState,
    },
    /// Something else the list says changed: a session came or went, or
    /// was renamed, or began or stopped taking messages; or an assistant's
    /// switches changed. Fetch `GET /assistants` again.
    AssistantsChanged,
    /// A message sent to a session moved on.
    MessageState {
        /// The message, as `POST /assistants/messages` named it.
        id: String,
        #[serde(flatten)]
        session: SessionName,
        state: super_voice_shared::models::assistants::MessageState,
    },
}

// ---------- Topic table ------------------------------------------------------

super_engine_daemon::event_topics! {
    RecordingStarted {
        wire: "recording_started", scope: "recording_events",
        field: recording_started, payload: RecordingStartedEvent, capacity: STATE_BUF_CAPACITY,
    },
    RecordingStopped {
        wire: "recording_stopped", scope: "recording_events",
        field: recording_stopped, payload: RecordingStoppedEvent, capacity: STATE_BUF_CAPACITY,
    },
    RecordingState {
        wire: "recording_state", scope: "recording_events",
        field: recording_state, payload: RecordingStateEvent, capacity: STATE_BUF_CAPACITY,
    },
    TranscribingStarted {
        wire: "transcribing_started", scope: "recording_events",
        field: transcribing_started, payload: TranscribingStartedEvent, capacity: STATE_BUF_CAPACITY,
    },
    TranscribingStopped {
        wire: "transcribing_stopped", scope: "recording_events",
        field: transcribing_stopped, payload: TranscribingStoppedEvent, capacity: STATE_BUF_CAPACITY,
    },
    PartialStt {
        wire: "partial_stt", scope: "global_transcriptions",
        field: partial_stt, payload: SttEvent, capacity: STATE_BUF_CAPACITY,
    },
    FinalStt {
        wire: "final_stt", scope: "global_transcriptions",
        field: final_stt, payload: SttEvent, capacity: STATE_BUF_CAPACITY,
    },
    /// A dictation that could not be typed, with its words: in
    /// `global_transcriptions` because it carries them.
    TypingFailed {
        wire: "typing_failed", scope: "global_transcriptions",
        field: typing_failed, payload: TypingFailedEvent, capacity: STATE_BUF_CAPACITY,
    },
    /// Whether speech is currently coming out of the speakers.
    SpeakingState {
        wire: "speaking_state", scope: "playback_events",
        field: speaking_state, payload: crate::tts::daemon::events::SpeakingStateEvent,
        capacity: STATE_BUF_CAPACITY,
    },
    /// How far through the current utterance playback has got.
    SpeechProgress {
        wire: "speech_progress", scope: "playback_events",
        field: speech_progress, payload: crate::tts::daemon::events::SpeechProgressEvent,
        capacity: STATE_BUF_CAPACITY,
    },
    /// The frequency bands of what the daemon is speaking, for visualizers.
    /// `frequency_bands` is the microphone's; one daemon now has both.
    PlaybackFrequencyBands {
        wire: "playback_frequency_bands", scope: "audio_visualization",
        field: playback_frequency_bands, payload: super_engine_daemon::events::FrequencyBandsEvent,
        capacity: super_engine_daemon::events::AUDIO_BUF_CAPACITY,
    },
    /// The assistants' sessions, live: which one a dictation goes to, what
    /// each is doing, and the messages sent to them. In `settings`, as
    /// `GET /assistants` is.
    Assistants {
        wire: "assistants", scope: "settings",
        field: assistants, payload: AssistantsEvent, capacity: STATE_BUF_CAPACITY,
    },
    /// How much memory each loaded local backend is using, asked only while
    /// someone subscribes: see [`crate::daemon::backend_memory`].
    BackendMemory {
        wire: "backend_memory", scope: "daemon_status",
        field: backend_memory,
        payload: super_voice_shared::models::backend_memory::BackendMemoryEvent,
        capacity: STATE_BUF_CAPACITY,
    },
}

// ---------- Publish API --------------------------------------------------------

impl EventBus {
    // All `publish_*` calls are synchronous and best-effort. `broadcast::send`
    // returns `Err(SendError(_))` only when no subscribers exist; we drop it
    // because that's the steady state when no widget is connected.

    pub fn publish_recording_started(&self, evt: RecordingStartedEvent) {
        let _ = self.recording_started.send(evt);
    }

    pub fn publish_recording_stopped(&self, evt: RecordingStoppedEvent) {
        let _ = self.recording_stopped.send(evt);
    }

    /// Publish a `typing_failed` event: a dictation's words went to the
    /// clipboard instead of the focused app.
    pub fn publish_typing_failed(&self, evt: TypingFailedEvent) {
        let _ = self.typing_failed.send(evt);
    }

    /// Publish a `transcribing_started` event (paired with `publish_transcribing_stopped`).
    pub fn publish_transcribing_started(&self, evt: TranscribingStartedEvent) {
        let _ = self.transcribing_started.send(evt);
    }

    /// Publish a `transcribing_stopped` event (paired with `publish_transcribing_started`).
    pub fn publish_transcribing_stopped(&self, evt: TranscribingStoppedEvent) {
        let _ = self.transcribing_stopped.send(evt);
    }

    pub fn publish_recording_state(&self, is_recording: bool) {
        let _ = self
            .recording_state
            .send(RecordingStateEvent { is_recording });
    }

    pub fn publish_partial_stt(&self, text: String, confidence: f32, source: PreviewSource) {
        let _ = self.partial_stt.send(SttEvent {
            text,
            transcription: None,
            confidence,
            source: Some(source),
            no_speech: None,
        });
    }

    /// Publish a take's final text, and whether it heard no speech.
    pub fn publish_final_stt(&self, text: String, confidence: f32, no_speech: bool) {
        let _ = self.final_stt.send(SttEvent {
            transcription: Some(text.clone()),
            text,
            confidence,
            source: None,
            no_speech: Some(no_speech),
        });
    }

    /// Publish a typed [`DaemonStatusEvent`], injecting the `timestamp` every
    /// event carries (mirroring [`Self::publish_download_progress`]). Serializing
    /// the enum is the single construction path, so producers no longer hand-build
    /// `json!` maps whose keys can silently drift (audit 2 Tier 2 #9).
    ///
    /// The event is speech to text's, and says so in `feature`: both features
    /// number their stages from 1, and both report on this one topic.
    pub fn publish_daemon_status(
        &self,
        event: super_voice_shared::models::protocol::DaemonStatusEvent,
    ) {
        self.publish_status(event, Some("stt"));
    }

    /// [`publish_daemon_status`](Self::publish_daemon_status) for the daemon's
    /// own news rather than a feature's — an update, a change to a setting
    /// both features read. It names no feature, so every client takes it.
    pub fn publish_shared_status(
        &self,
        event: super_voice_shared::models::protocol::DaemonStatusEvent,
    ) {
        self.publish_status(event, None);
    }

    fn publish_status(
        &self,
        event: super_voice_shared::models::protocol::DaemonStatusEvent,
        feature: Option<&str>,
    ) {
        let mut payload = serde_json::to_value(event).unwrap_or_else(|_| serde_json::json!({}));
        if let Some(obj) = payload.as_object_mut() {
            obj.insert(
                "timestamp".into(),
                serde_json::Value::String(chrono::Utc::now().to_rfc3339()),
            );
            if let Some(feature) = feature {
                obj.insert("feature".into(), serde_json::Value::String(feature.into()));
            }
        }
        self.publish_daemon_status_changed(payload);
    }
}

/// The `assistants` topic's publisher.
impl EventBus {
    /// Publish an `assistants` event.
    pub fn publish_assistants(&self, event: AssistantsEvent) {
        let _ = self.assistants.send(event);
    }
}

/// The `backend_memory` topic's publisher, and whether anyone listens.
impl EventBus {
    /// Publish a `backend_memory` event.
    pub fn publish_backend_memory(
        &self,
        event: super_voice_shared::models::backend_memory::BackendMemoryEvent,
    ) {
        let _ = self.backend_memory.send(event);
    }

    /// Whether anyone subscribes to `backend_memory`.
    #[must_use]
    pub fn has_backend_memory_subscriber(&self) -> bool {
        self.backend_memory.receiver_count() > 0
    }
}

/// The topics an assistant's exchange is timed by, typed, for a watcher in
/// the daemon rather than a client of `/events`.
impl EventBus {
    /// `speaking_state` and `speech_progress`: when an utterance is first
    /// heard, and when it ends.
    #[must_use]
    pub fn subscribe_speech(
        &self,
    ) -> (
        tokio::sync::broadcast::Receiver<crate::tts::daemon::events::SpeakingStateEvent>,
        tokio::sync::broadcast::Receiver<crate::tts::daemon::events::SpeechProgressEvent>,
    ) {
        (
            self.speaking_state.subscribe(),
            self.speech_progress.subscribe(),
        )
    }

    /// `recording_started` and `recording_stopped`: when a take's capture
    /// began and ended.
    #[must_use]
    pub fn subscribe_capture(
        &self,
    ) -> (
        tokio::sync::broadcast::Receiver<RecordingStartedEvent>,
        tokio::sync::broadcast::Receiver<RecordingStoppedEvent>,
    ) {
        (
            self.recording_started.subscribe(),
            self.recording_stopped.subscribe(),
        )
    }
}

/// Text to speech's playback publishers. Here rather than with its payloads in
/// [`crate::tts::daemon::events`] because they send on the bus's fields, which
/// are this module's.
impl EventBus {
    /// Publish a `speaking_state` change.
    pub fn publish_speaking_state(&self, is_speaking: bool, utterance_id: Option<String>) {
        let _ = self
            .speaking_state
            .send(crate::tts::daemon::events::SpeakingStateEvent {
                is_speaking,
                utterance_id,
            });
    }

    /// Publish a `speech_progress` update.
    pub fn publish_speech_progress(&self, utterance_id: String, spoken_ms: u64, queued_ms: u64) {
        let _ = self
            .speech_progress
            .send(crate::tts::daemon::events::SpeechProgressEvent {
                utterance_id,
                spoken_ms,
                queued_ms,
            });
    }
    /// Publish a `playback_frequency_bands` event: the bands of what is
    /// being spoken.
    pub fn publish_playback_frequency_bands(
        &self,
        bands: &[f32],
        sample_rate: f32,
        total_energy: f32,
    ) {
        let _ = self.playback_frequency_bands.send(
            super_engine_daemon::events::FrequencyBandsEvent::new(bands, sample_rate, total_energy),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn single_subscriber_round_trip() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe(Topic::RecordingState);
        bus.publish_recording_state(true);
        let (topic, payload) = rx.recv_json().await.expect("should receive");
        assert_eq!(topic, "recording_state");
        assert_eq!(payload["is_recording"], serde_json::json!(true));
    }

    #[tokio::test]
    async fn publish_with_no_subscribers_is_silent() {
        let bus = EventBus::new();
        // No subscriber for partial_stt — call must not panic / propagate.
        bus.publish_partial_stt("hello".into(), 0.9, PreviewSource::Window);
    }

    /// `source` is what tells a client whether a preview replaces the last one
    /// or extends it, so a partial carries it on the wire — and a final does
    /// not, since a final is neither. A final says whether its take heard no
    /// speech; a partial does not.
    #[tokio::test]
    async fn a_partial_carries_its_source_and_a_final_its_no_speech() {
        let bus = EventBus::new();
        let mut partials = bus.subscribe(Topic::PartialStt);
        let mut finals = bus.subscribe(Topic::FinalStt);
        bus.publish_partial_stt("hi".into(), 1.0, PreviewSource::Window);
        bus.publish_final_stt("hi".into(), 1.0, false);
        let (_, partial) = partials.recv_json().await.expect("a partial");
        let (_, final_) = finals.recv_json().await.expect("a final");

        assert_eq!(partial["source"], "window");
        assert!(final_.get("source").is_none(), "got {final_}");
        assert_eq!(final_["no_speech"], false);
        assert!(partial.get("no_speech").is_none(), "got {partial}");
    }

    /// A final's transcript is `transcription`, as everywhere else in the
    /// protocol, and still `text` for the clients released before it. A
    /// partial's `text` is a preview, so it has no `transcription`.
    #[tokio::test]
    async fn a_final_says_its_transcription_under_both_names() {
        let bus = EventBus::new();
        let mut partials = bus.subscribe(Topic::PartialStt);
        let mut finals = bus.subscribe(Topic::FinalStt);
        bus.publish_partial_stt("call the".into(), 1.0, PreviewSource::Stream);
        bus.publish_final_stt("Call the landlord.".into(), 1.0, false);
        let (_, partial) = partials.recv_json().await.expect("a partial");
        let (_, final_) = finals.recv_json().await.expect("a final");

        assert_eq!(final_["transcription"], "Call the landlord.");
        assert_eq!(final_["text"], "Call the landlord.");
        assert_eq!(partial["text"], "call the");
        assert!(partial.get("transcription").is_none(), "got {partial}");
    }

    /// A feature's status names the feature; the daemon's own news names
    /// none, so a client of either feature takes it.
    #[tokio::test]
    async fn only_a_features_status_names_the_feature() {
        use super_voice_shared::models::protocol::DaemonStatusEvent;
        let bus = EventBus::new();
        let mut rx = bus.subscribe(Topic::DaemonStatusChanged);

        bus.publish_daemon_status(DaemonStatusEvent::SettingsChanged {
            setting: "contexts".into(),
        });
        let (_, payload) = rx.recv_json().await.expect("a status");
        assert_eq!(payload["feature"], "stt");

        bus.publish_shared_status(DaemonStatusEvent::UpdateAvailable {
            latest_version: "v1.0.0".into(),
        });
        let (_, payload) = rx.recv_json().await.expect("a status");
        assert!(payload.get("feature").is_none(), "{payload}");
        assert!(payload.get("timestamp").is_some());
    }

    #[test]
    fn topic_round_trips_through_str() {
        for &t in Topic::ALL {
            assert_eq!(Topic::from_wire(t.as_str()), Some(t));
        }
        assert_eq!(Topic::from_wire("not_a_topic"), None);
    }

    #[tokio::test]
    async fn transcribing_stopped_round_trip() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe(Topic::TranscribingStopped);
        bus.publish_transcribing_stopped(TranscribingStoppedEvent {
            client_id: "test-client".into(),
            timestamp: "2026-06-08T00:00:00Z".into(),
            transcription_success: true,
            no_speech: true,
            error: None,
        });
        let (topic, payload) = rx.recv_json().await.expect("should receive");
        assert_eq!(topic, "transcribing_stopped");
        assert_eq!(payload["client_id"], serde_json::json!("test-client"));
        assert_eq!(payload["transcription_success"], serde_json::json!(true));
        assert_eq!(payload["no_speech"], serde_json::json!(true));
        assert!(
            payload.get("error").is_none(),
            "None fields must be omitted"
        );
    }

    #[test]
    fn required_scope_maps_every_topic() {
        assert_eq!(Topic::RecordingStarted.required_scope(), "recording_events");
        assert_eq!(Topic::RecordingStopped.required_scope(), "recording_events");
        assert_eq!(Topic::RecordingState.required_scope(), "recording_events");
        assert_eq!(
            Topic::TranscribingStarted.required_scope(),
            "recording_events"
        );
        assert_eq!(
            Topic::TranscribingStopped.required_scope(),
            "recording_events"
        );
        assert_eq!(
            Topic::FrequencyBands.required_scope(),
            "audio_visualization"
        );
        assert_eq!(Topic::PartialStt.required_scope(), "global_transcriptions");
        assert_eq!(Topic::FinalStt.required_scope(), "global_transcriptions");
        assert_eq!(Topic::DaemonStatusChanged.required_scope(), "daemon_status");
        assert_eq!(Topic::DownloadProgress.required_scope(), "daemon_status");
        assert_eq!(Topic::RegistryInstall.required_scope(), "daemon_status");
        assert_eq!(Topic::SpeakingState.required_scope(), "playback_events");
        assert_eq!(Topic::SpeechProgress.required_scope(), "playback_events");
        assert_eq!(
            Topic::PlaybackFrequencyBands.required_scope(),
            "audio_visualization"
        );
        assert_eq!(Topic::Assistants.required_scope(), "settings");
        assert_eq!(Topic::BackendMemory.required_scope(), "daemon_status");
    }

    /// Each `assistants` event says what happened in `event`, and names its
    /// session flat beside it.
    #[test]
    fn an_assistants_event_says_what_happened() {
        use super_voice_shared::models::assistants::{AssistantId, MessageState};
        let session = SessionName {
            assistant: Some(AssistantId::ClaudeCode),
            custom_key: None,
            session: Some("s1".into()),
        };
        let state = serde_json::to_value(AssistantsEvent::SessionState {
            session: session.clone(),
            state: SessionState {
                speaking: true,
                utterance_id: Some("utt_1".into()),
                listening: false,
                dictating: false,
                muted: false,
            },
        })
        .expect("serializes");
        assert_eq!(
            state,
            serde_json::json!({
                "event": "session_state", "assistant": "claude-code", "session": "s1",
                "speaking": true, "utterance_id": "utt_1", "listening": false,
                "dictating": false, "muted": false,
            })
        );
        let message = serde_json::to_value(AssistantsEvent::MessageState {
            id: "msg_1".into(),
            session,
            state: MessageState::Delivered,
        })
        .expect("serializes");
        assert_eq!(
            message,
            serde_json::json!({
                "event": "message_state", "id": "msg_1", "assistant": "claude-code",
                "session": "s1", "state": "delivered",
            })
        );
        assert_eq!(
            serde_json::to_value(AssistantsEvent::FocusChanged { focus: None })
                .expect("serializes"),
            serde_json::json!({ "event": "focus_changed" })
        );
        assert_eq!(
            serde_json::to_value(AssistantsEvent::AssistantsChanged).expect("serializes"),
            serde_json::json!({ "event": "assistants_changed" })
        );
    }

    #[test]
    fn required_scope_matches_shared_mapping() {
        // The daemon enum and the client-facing helper in `super-voice-shared`
        // must agree on every topic's scope, so a client validating its
        // (scopes, topics) against the shared mapping sees the same gate the
        // daemon enforces here. This pins the two sources of truth together.
        use super_voice_shared::daemon::widget_subscription::required_scope_for_topic;
        for &topic in Topic::ALL {
            assert_eq!(
                required_scope_for_topic(topic.as_str()),
                Some(topic.required_scope()),
                "shared mapping disagrees with Topic::required_scope for {}",
                topic.as_str()
            );
        }
    }
}
