// SPDX-License-Identifier: GPL-3.0-only

use super::*;

fn event(name: &str, payload: Value) -> WidgetEvent {
    WidgetEvent {
        name: name.to_string(),
        payload,
    }
}

/// Every subscribed topic must be granted by a requested scope, or the daemon
/// refuses the whole stream with `403 scope_denied`. The mapping lives in
/// super-voice-shared, pinned to the daemon's `Topic::required_scope`.
#[test]
fn the_scopes_cover_the_topics() {
    use super_voice_shared::daemon::widget_subscription::uncovered_topic;
    assert_eq!(uncovered_topic(SETTINGS_SCOPES, TOPICS), None);
    assert_eq!(uncovered_topic(SETTINGS_SCOPES, MEMORY_TOPICS), None);
}

#[test]
fn a_status_event_keeps_its_timestamp_and_data() {
    let e = event(
        "daemon_status_changed",
        serde_json::json!({
            "status": "ready",
            "model_loaded": true,
            "timestamp": "2026-05-22T12:35:14Z",
        }),
    );
    let n = notification(&e).expect("a notification");
    assert_eq!(n.event_type, "daemon_status_changed");
    assert_eq!(n.timestamp, "2026-05-22T12:35:14Z");
    assert_eq!(n.data["status"], "ready");
}

#[test]
fn a_status_event_without_a_string_timestamp_is_dropped() {
    let missing = event(
        "daemon_status_changed",
        serde_json::json!({ "status": "ready" }),
    );
    assert!(notification(&missing).is_none());
    let number = event(
        "download_progress",
        serde_json::json!({ "percentage": 25.0, "timestamp": 1_716_393_314_i64 }),
    );
    assert!(notification(&number).is_none());
}

fn status(name: &str, feature: &str) -> WidgetEvent {
    event(
        name,
        serde_json::json!({
            "feature": feature,
            "status": "ready",
            "timestamp": "2026-11-04T12:00:00Z",
        }),
    )
}

#[test]
fn each_features_status_events_are_read() {
    for name in ["daemon_status_changed", "download_progress"] {
        for feature in ["stt", "tts"] {
            assert!(
                matches!(parse(&status(name, feature)), Some(Event::Status(_))),
                "{name} from {feature} must reach the app"
            );
        }
    }
}

/// The daemon's own news names no feature, and is everyone's.
#[test]
fn the_daemons_own_status_events_are_read() {
    let e = event(
        "daemon_status_changed",
        serde_json::json!({
            "status": "settings_changed",
            "setting": "language",
            "timestamp": "2026-11-04T12:00:00Z",
        }),
    );
    assert!(matches!(parse(&e), Some(Event::Status(_))));
}

#[test]
fn an_unknown_features_status_events_are_dropped() {
    for name in ["daemon_status_changed", "download_progress"] {
        assert!(
            parse(&status(name, "ocr")).is_none(),
            "{name} from a feature the app doesn't know isn't its own"
        );
    }
}

#[test]
fn speaking_carries_its_utterance() {
    let e = event(
        "speaking_state",
        serde_json::json!({ "is_speaking": true, "utterance_id": "u1" }),
    );
    assert!(matches!(
        parse(&e),
        Some(Event::Speaking { is_speaking: true, utterance_id: Some(id) }) if id == "u1"
    ));
}

#[test]
fn a_level_is_on_the_meters_scale() {
    assert!((level_percent(0.0) - 0.0).abs() < f32::EPSILON);
    assert!((level_percent(0.1) - 1.0).abs() < f32::EPSILON);
    let speech = level_percent(0.005);
    assert!((0.55..0.6).contains(&speech), "{speech}");
    let e = event(
        "playback_frequency_bands",
        serde_json::json!({ "total_energy": 0.005 }),
    );
    assert!(matches!(
        parse(&e),
        Some(Event::PlaybackLevel {
            is_speech: true,
            ..
        })
    ));
}

/// Either feature's settings change names the setting.
#[test]
fn a_settings_change_names_its_setting() {
    let changed =
        |payload| notification(&event("daemon_status_changed", payload)).map(Event::Status);
    let stt = changed(serde_json::json!({
        "status": "settings_changed",
        "setting": "idle_unload",
        "timestamp": "2026-05-22T12:35:14Z",
    }))
    .expect("an event");
    assert_eq!(setting_changed(&stt), Some("idle_unload"));
    let tts = changed(serde_json::json!({
        "feature": "tts",
        "status": "settings_changed",
        "setting": "voice",
        "timestamp": "2026-05-22T12:35:14Z",
    }))
    .expect("an event");
    assert_eq!(setting_changed(&tts), Some("voice"));
    let ready = changed(serde_json::json!({
        "status": "ready",
        "timestamp": "2026-05-22T12:35:14Z",
    }))
    .expect("an event");
    assert_eq!(setting_changed(&ready), None);
    assert_eq!(setting_changed(&Event::Connected), None);
}

/// A dropped stream is heard, so an app can ask the daemon at once whether
/// it is gone; a token asked for again is not.
#[test]
fn a_dropped_stream_is_heard() {
    assert!(matches!(
        from_update(WidgetSubscriptionUpdate::Disconnected {
            reason: "connection reset".into()
        }),
        Some(Event::Disconnected)
    ));
    assert!(matches!(
        from_update(WidgetSubscriptionUpdate::Connected),
        Some(Event::Connected)
    ));
    assert!(
        from_update(WidgetSubscriptionUpdate::NeedsReauth {
            reason: "expired".into()
        })
        .is_none()
    );
}

/// A dictation that went to the clipboard reaches the app with its words and
/// why; a reason this app doesn't know is the plain one.
#[test]
fn a_dictation_that_was_not_typed_is_heard() {
    let e = event(
        "typing_failed",
        serde_json::json!({
            "client_id": "daemon_recorder",
            "timestamp": "2026-11-26T10:00:00Z",
            "reason": "not_allowed",
            "copied": true,
            "transcription": "Call the landlord about the heater before Friday.",
            "text": "Call the landlord about the heater before Friday.",
        }),
    );
    assert_eq!(
        typing_failed(&e),
        Some(TypingFailed {
            reason: TypingFailure::NotAllowed,
            copied: true,
            text: "Call the landlord about the heater before Friday.".to_string(),
        })
    );
    assert_eq!(
        TypingFailure::from_wire("secure_input"),
        TypingFailure::SecureInput
    );
    assert_eq!(
        TypingFailure::from_wire("a reason from later"),
        TypingFailure::Failed
    );
}

/// The words are read from `transcription`, and from `text` when a daemon
/// older than `transcription` sends only that.
#[test]
fn a_dictation_not_typed_is_read_from_transcription_then_text() {
    let words = |payload: serde_json::Value| {
        typing_failed(&event("typing_failed", payload)).map(|failed| failed.text)
    };
    assert_eq!(
        words(serde_json::json!({
            "reason": "failed",
            "copied": true,
            "transcription": "The new name.",
            "text": "The old name.",
        })),
        Some("The new name.".to_string())
    );
    assert_eq!(
        words(serde_json::json!({
            "reason": "failed",
            "copied": true,
            "text": "From an older daemon.",
        })),
        Some("From an older daemon.".to_string())
    );
}

/// The [`TypingFailed`] `e` parses to, if it is one.
fn typing_failed(e: &WidgetEvent) -> Option<TypingFailed> {
    match parse(e)? {
        Event::TypingFailed(failed) => Some(failed),
        _ => None,
    }
}

#[test]
fn only_an_unknown_topic_drops_one() {
    assert_eq!(fewer_topics("invalid_topic (HTTP 400)", 8), Some(7));
    assert_eq!(
        fewer_topics("invalid_topic: unknown topic (HTTP 400)", 3),
        Some(2)
    );
    assert_eq!(fewer_topics("stream ended", 8), None);
    assert_eq!(fewer_topics("scope_denied (HTTP 403)", 8), None);
    // The daemon refuses an empty list too: the last topic stays.
    assert_eq!(fewer_topics("invalid_topic (HTTP 400)", 1), None);
}

/// A daemon that knows every topic but the newest: it refuses the full list,
/// and takes the rest. Each subscription's topics are kept in `asked`; the
/// first one it takes drops once, as when the daemon restarts.
fn older_daemon(
    asked: std::sync::Arc<std::sync::Mutex<Vec<Vec<&'static str>>>>,
) -> impl Fn(
    &'static [&'static str],
) -> futures_util::stream::BoxStream<'static, WidgetSubscriptionUpdate>
+ Send
+ 'static {
    move |topics| {
        let mut asked = asked.lock().expect("the list of subscriptions");
        asked.push(topics.to_vec());
        let taken = asked.iter().filter(|t| t.len() < TOPICS.len()).count();
        let updates = if topics.contains(&TOPICS[TOPICS.len() - 1]) {
            vec![WidgetSubscriptionUpdate::Disconnected {
                reason: "invalid_topic (HTTP 400)".to_string(),
            }]
        } else {
            let mut updates = vec![
                WidgetSubscriptionUpdate::Connected,
                WidgetSubscriptionUpdate::Event(event(
                    "recording_state",
                    serde_json::json!({ "is_recording": true }),
                )),
            ];
            if taken == 1 {
                updates.push(WidgetSubscriptionUpdate::Disconnected {
                    reason: "stream ended".to_string(),
                });
            }
            updates
        };
        futures_util::stream::iter(updates)
            .chain(futures_util::stream::pending())
            .boxed()
    }
}

#[tokio::test]
async fn an_older_daemon_is_subscribed_to_without_the_newest_topic() {
    let asked = std::sync::Arc::default();
    let events: Vec<Event> = subscribe_with(older_daemon(std::sync::Arc::clone(&asked)))
        .take(2)
        .collect()
        .await;

    assert!(matches!(events[0], Event::Connected), "{events:?}");
    assert!(matches!(events[1], Event::Recording(true)), "{events:?}");
    let asked = asked.lock().expect("the list of subscriptions");
    assert_eq!(asked[0], TOPICS);
    assert_eq!(asked[1], TOPICS[..TOPICS.len() - 1]);
    assert_eq!(asked.len(), 2);
}

#[tokio::test]
async fn a_dropped_stream_asks_for_every_topic_again() {
    let asked = std::sync::Arc::default();
    let events: Vec<Event> = subscribe_with(older_daemon(std::sync::Arc::clone(&asked)))
        .take(5)
        .collect()
        .await;

    assert!(matches!(events[2], Event::Disconnected), "{events:?}");
    assert!(matches!(events[3], Event::Connected), "{events:?}");
    let asked = asked.lock().expect("the list of subscriptions");
    let lengths: Vec<usize> = asked.iter().map(Vec::len).collect();
    let all = TOPICS.len();
    assert_eq!(lengths, [all, all - 1, all, all - 1]);
}

/// What the memory stream says of `updates`, then whether it ended.
async fn memory_said(updates: Vec<WidgetSubscriptionUpdate>) -> (Vec<Vec<BackendMemory>>, bool) {
    let updates = futures_util::stream::iter(updates).chain(futures_util::stream::pending());
    let mut stream = std::pin::pin!(backend_memory_from(updates));
    let mut said = Vec::new();
    loop {
        match futures_util::FutureExt::now_or_never(stream.next()) {
            Some(Some(Event::BackendMemory(backends))) => said.push(backends),
            Some(Some(other)) => panic!("said {other:?}"),
            Some(None) => return (said, true),
            None => return (said, false),
        }
    }
}

fn memory_of(ram_bytes: Option<u64>) -> BackendMemory {
    BackendMemory {
        feature: "stt".into(),
        stage: 1,
        source: "github.com/x/whisper".into(),
        model: "large".into(),
        gpu_bytes: None,
        ram_bytes,
    }
}

fn disconnected(reason: &str) -> WidgetSubscriptionUpdate {
    WidgetSubscriptionUpdate::Disconnected {
        reason: reason.to_string(),
    }
}

#[tokio::test]
async fn the_memory_stream_says_each_value_and_forgets_them_when_it_drops() {
    let measured = |bytes| {
        WidgetSubscriptionUpdate::Event(event(
            "backend_memory",
            serde_json::json!({ "backends": [memory_of(bytes)] }),
        ))
    };
    let (said, ended) = memory_said(vec![
        WidgetSubscriptionUpdate::Connected,
        measured(Some(7)),
        measured(None),
        disconnected("stream ended"),
        WidgetSubscriptionUpdate::Connected,
        measured(Some(8)),
    ])
    .await;
    assert_eq!(
        said,
        [
            vec![memory_of(Some(7))],
            vec![memory_of(None)],
            vec![],
            vec![memory_of(Some(8))]
        ]
    );
    assert!(!ended, "it reconnects by itself");
}

/// A daemon older than the topic refuses it. Asking again would be refused
/// again, so the stream ends and the estimate stays shown.
#[tokio::test]
async fn the_memory_stream_ends_on_an_older_daemon() {
    let refused = vec![disconnected("invalid_topic (HTTP 400)")];
    assert_eq!(memory_said(refused).await, (vec![], true));
}

/// The main stream never asks for it: the daemon measures while anyone does.
#[test]
fn the_main_stream_leaves_memory_out() {
    assert!(!TOPICS.contains(&backend_memory::TOPIC));
}

#[test]
fn an_event_is_said_without_its_words() {
    let said = summary(&serde_json::json!({
        "reason": "not_allowed",
        "copied": true,
        "text": "Call the landlord about the heater before Friday.",
        "timestamp": "2026-11-26T10:00:00Z",
    }));
    assert_eq!(said, "reason=not_allowed, copied=true, text=49 chars");
    assert!(!said.contains("landlord"));
    assert_eq!(
        summary(&serde_json::json!({ "status": "downloading", "percentage": 42.857 })),
        "status=downloading, percentage=42.9"
    );
    assert_eq!(summary(&serde_json::json!({})), "no details");
}

#[test]
fn a_downloads_ticks_are_said_once_a_phase() {
    let mut said = Said::default();
    let tick = |status: &str, percentage: f64| {
        event(
            "download_progress",
            serde_json::json!({ "feature": "stt", "stage": 1, "status": status, "percentage": percentage }),
        )
    };
    assert_eq!(said.level(&tick("downloading", 1.0)), log::Level::Debug);
    assert_eq!(said.level(&tick("downloading", 2.0)), log::Level::Trace);
    assert_eq!(said.level(&tick("loading_model", 100.0)), log::Level::Debug);
    let meter = event(
        "frequency_bands",
        serde_json::json!({ "total_energy": 0.01 }),
    );
    assert_eq!(said.level(&meter), log::Level::Trace);
    let recording = event(
        "recording_state",
        serde_json::json!({ "is_recording": true }),
    );
    assert_eq!(said.level(&recording), log::Level::Debug);
}

/// `bands_b64` as the daemon sends it: the bands' little-endian f32s, in base64.
fn bands_payload(bands: &[f32]) -> Value {
    use base64::Engine as _;
    let bytes: Vec<u8> = bands.iter().flat_map(|b| b.to_le_bytes()).collect();
    serde_json::json!({
        "bands_b64": base64::engine::general_purpose::STANDARD.encode(bytes),
        "total_energy": 0.005,
    })
}

#[test]
fn bands_are_decoded() {
    let payload = bands_payload(&[0.5, 1.0, 2.0]);
    let Some(Event::MicrophoneLevel {
        level,
        bands,
        total_energy,
        ..
    }) = parse(&event("frequency_bands", payload.clone()))
    else {
        panic!("not a microphone level");
    };
    assert_eq!(bands, vec![0.5, 1.0, 2.0]);
    assert!((total_energy - 0.005).abs() < f32::EPSILON);
    assert!((level - level_percent(0.005)).abs() < f32::EPSILON);
    let Some(Event::PlaybackLevel {
        level,
        bands,
        total_energy,
        ..
    }) = parse(&event("playback_frequency_bands", payload))
    else {
        panic!("not a playback level");
    };
    assert_eq!(bands, vec![0.5, 1.0, 2.0]);
    assert!((total_energy - 0.005).abs() < f32::EPSILON);
    assert!((level - level_percent(0.005)).abs() < f32::EPSILON);
}

#[test]
fn bad_bands_are_empty() {
    use base64::Engine as _;
    let five = base64::engine::general_purpose::STANDARD.encode([1_u8; 5]);
    for payload in [
        serde_json::json!({ "total_energy": 0.005 }),
        serde_json::json!({ "bands_b64": "not base64!" }),
        serde_json::json!({ "bands_b64": five }),
    ] {
        let Some(Event::MicrophoneLevel { bands, .. }) = parse(&event("frequency_bands", payload))
        else {
            panic!("not a microphone level");
        };
        assert!(bands.is_empty());
    }
}

#[test]
fn transcription_is_heard() {
    let say = |name| parse(&event(name, serde_json::json!({})));
    assert!(matches!(
        say("transcribing_started"),
        Some(Event::Transcribing(true))
    ));
    assert!(matches!(
        say("transcribing_stopped"),
        Some(Event::Transcribing(false))
    ));
}

#[test]
fn speech_progress_is_heard() {
    let say = |payload| parse(&event("speech_progress", payload));
    assert!(matches!(
        say(serde_json::json!({ "spoken_ms": 120 })),
        Some(Event::SpeechProgress { spoken_ms: 120 })
    ));
    assert!(matches!(
        say(serde_json::json!({})),
        Some(Event::SpeechProgress { spoken_ms: 0 })
    ));
}
