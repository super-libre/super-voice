// SPDX-License-Identifier: GPL-3.0-only
//! Timing an assistant's exchanges from the daemon's own events, so neither
//! the speech nor the recording does any work for it.
//!
//! 1. Speech ([`watch_speech`]): a task of its own reads `speech_progress`
//!    and `speaking_state` for one utterance. Its first audio is the first
//!    progress that has played some of it, less what has played; it ends
//!    when `speaking_state` says so, or when its progress stops, as it does
//!    when a newer utterance takes its place.
//! 2. A take ([`CaptureWatch`]): `recording_started` and `recording_stopped`
//!    carry when they happened, and are read once the take is over.
//!
//! 3. Where a model stood as a wait began ([`model_state_now`]): read from
//!    its slot without waiting on it, as the app's model states are.
//!
//! What was said is never read: only the events' times and ids.

use crate::daemon::events::{EventBus, RecordingStartedEvent, RecordingStoppedEvent};
use crate::daemon::pipeline_handlers::model_state;
use chrono::{DateTime, Utc};
use std::time::Duration;
use super_engine_daemon::stage::{Stage, StageExt};
use super_voice_shared::models::protocol::ModelState;
use tokio::sync::broadcast::{self, error::RecvError, error::TryRecvError};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;

/// The longest one utterance is watched: from being asked for, through the
/// model's load, to the end of its playing.
const LONGEST: Duration = Duration::from_mins(15);

/// How long an utterance that has played some may go without progress
/// before it is over: its ticker reports four times a second, and stops when
/// a newer utterance takes the speakers.
const QUIET: Duration = Duration::from_secs(1);

/// How one utterance was heard, from when it was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct SpeechTimes {
    /// From being asked for to the first of it heard. `None` when none of it
    /// played.
    pub(crate) first_audio_ms: Option<u64>,
    /// How long it played, to its end or until it was stopped.
    pub(crate) played_ms: Option<u64>,
}

/// Where `stage`'s model stands now, as the app shows it: `loaded`, `idle`
/// when the next request loads it, or `not_loaded`. Read without waiting on
/// the model: `None` while a load or an unload holds it.
pub(crate) async fn model_state_now(stage: &impl Stage) -> Option<ModelState> {
    let loaded = stage.slot().try_read().ok()?.is_some();
    let on_demand = !loaded && stage.loads_on_demand().await;
    Some(model_state(loaded, on_demand))
}

/// Milliseconds in `duration`.
pub(crate) fn ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Watch the utterance whose id comes on the returned sender, which speech
/// asked for `since` says the moment it starts. Subscribed now, before the
/// speech is asked for, so none of its events is missed. `None` when the
/// sender is dropped unsaid: the speech never started.
pub(crate) fn watch_speech(
    events: &EventBus,
    since: Instant,
) -> (oneshot::Sender<String>, JoinHandle<Option<SpeechTimes>>) {
    let (note, utterance) = oneshot::channel::<String>();
    let (states, progress) = events.subscribe_speech();
    let watch = tokio::spawn(async move {
        let deadline = since + LONGEST;
        let id = tokio::time::timeout_at(deadline, utterance)
            .await
            .ok()?
            .ok()?;
        Some(follow(&id, since, deadline, states, progress).await)
    });
    (note, watch)
}

/// Follow the utterance `id` until it ends.
async fn follow(
    id: &str,
    since: Instant,
    deadline: Instant,
    mut states: broadcast::Receiver<crate::tts::daemon::events::SpeakingStateEvent>,
    mut progress: broadcast::Receiver<crate::tts::daemon::events::SpeechProgressEvent>,
) -> SpeechTimes {
    let mut first: Option<Instant> = None;
    let mut last: Option<Instant> = None;
    let mut ended = None;
    loop {
        // Over once it goes quiet, after it has played some.
        let quiet_at = last.map_or(deadline, |last| (last + QUIET).min(deadline));
        tokio::select! {
            biased;
            state = states.recv() => match state {
                Ok(state) if state.utterance_id.as_deref() == Some(id) && !state.is_speaking => {
                    ended = Some(Instant::now());
                    break;
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
            report = progress.recv() => match report {
                Ok(report) if report.utterance_id == id && report.spoken_ms > 0 => {
                    let now = Instant::now();
                    if first.is_none() {
                        let played = Duration::from_millis(report.spoken_ms);
                        first = Some(now.checked_sub(played).unwrap_or(since).max(since));
                    }
                    last = Some(now);
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
            () = tokio::time::sleep_until(quiet_at) => break,
        }
    }
    let ended = ended.or(last);
    SpeechTimes {
        first_audio_ms: first.map(|first| ms(first - since)),
        played_ms: first
            .zip(ended)
            .map(|(first, ended)| ms(ended.saturating_duration_since(first))),
    }
}

/// When one take's capture began and ended, read from the events once the
/// take is over. Subscribed before the take starts.
pub(crate) struct CaptureWatch {
    started: broadcast::Receiver<RecordingStartedEvent>,
    stopped: broadcast::Receiver<RecordingStoppedEvent>,
}

/// How long a take recorded, and how long its words took after.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct CaptureTimes {
    pub(crate) recording_ms: Option<u64>,
    /// From the end of the recording to `done`.
    pub(crate) transcript_ms: Option<u64>,
}

impl CaptureWatch {
    pub(crate) fn new(events: &EventBus) -> Self {
        let (started, stopped) = events.subscribe_capture();
        Self { started, stopped }
    }

    /// The take's times, its words having come back at `done`. Only one take
    /// records at a time, so the first start since the watch began, and the
    /// first stop after it, are the take's.
    pub(crate) fn times(mut self, done: DateTime<Utc>) -> CaptureTimes {
        let Some(started) = first_at(&mut self.started, |event| &event.timestamp, None) else {
            return CaptureTimes::default();
        };
        let stopped = first_at(&mut self.stopped, |event| &event.timestamp, Some(started));
        let between = |from: DateTime<Utc>, to: DateTime<Utc>| (to - from).to_std().ok().map(ms);
        CaptureTimes {
            recording_ms: stopped.and_then(|stopped| between(started, stopped)),
            transcript_ms: stopped.and_then(|stopped| between(stopped, done)),
        }
    }
}

/// When the first event waiting on `events` happened, not before `after`.
fn first_at<T: Clone>(
    events: &mut broadcast::Receiver<T>,
    timestamp: impl Fn(&T) -> &String,
    after: Option<DateTime<Utc>>,
) -> Option<DateTime<Utc>> {
    loop {
        match events.try_recv() {
            Ok(event) => {
                let Ok(at) = DateTime::parse_from_rfc3339(timestamp(&event)) else {
                    continue;
                };
                let at = at.with_timezone(&Utc);
                if after.is_none_or(|after| at >= after) {
                    return Some(at);
                }
            }
            Err(TryRecvError::Lagged(_)) => {}
            Err(TryRecvError::Empty | TryRecvError::Closed) => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::events::EventBus;

    /// The first audio is when the first of the utterance played, and it
    /// plays until `speaking_state` says it stopped. Another utterance's
    /// events are not its.
    #[tokio::test(start_paused = true)]
    async fn speech_is_timed_from_its_events() {
        let bus = EventBus::new();
        let since = Instant::now();
        let (note, watch) = watch_speech(&bus, since);
        tokio::time::sleep(Duration::from_millis(300)).await;
        note.send("utt_1".into()).expect("watching");
        tokio::task::yield_now().await;
        bus.publish_speaking_state(true, Some("utt_1".into()));
        bus.publish_speech_progress("utt_1".into(), 0, 500);
        tokio::time::sleep(Duration::from_millis(600)).await;
        bus.publish_speech_progress("utt_0".into(), 900, 0);
        // 100 ms of it played by now, so it was first heard 100 ms ago.
        bus.publish_speech_progress("utt_1".into(), 100, 400);
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(250)).await;
        bus.publish_speech_progress("utt_1".into(), 350, 150);
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        bus.publish_speaking_state(false, Some("utt_0".into()));
        bus.publish_speaking_state(false, Some("utt_1".into()));
        let times = watch.await.expect("joined").expect("it started");
        assert_eq!(times.first_audio_ms, Some(800));
        assert_eq!(times.played_ms, Some(650));
    }

    /// Speech that never started is not timed; one overtaken before any of
    /// it played has no first audio; one whose progress stops is over.
    #[tokio::test(start_paused = true)]
    async fn speech_that_never_plays_has_no_first_audio() {
        let bus = EventBus::new();
        let (note, watch) = watch_speech(&bus, Instant::now());
        drop(note);
        assert_eq!(watch.await.expect("joined"), None);

        let (note, watch) = watch_speech(&bus, Instant::now());
        note.send("utt_2".into()).expect("watching");
        tokio::task::yield_now().await;
        bus.publish_speaking_state(false, Some("utt_2".into()));
        assert_eq!(watch.await.expect("joined"), Some(SpeechTimes::default()));

        let since = Instant::now();
        let (note, watch) = watch_speech(&bus, since);
        note.send("utt_3".into()).expect("watching");
        tokio::task::yield_now().await;
        bus.publish_speech_progress("utt_3".into(), 200, 0);
        tokio::task::yield_now().await;
        // A newer utterance took the speakers: its progress stops.
        tokio::time::sleep(Duration::from_secs(5)).await;
        let times = watch.await.expect("joined").expect("it started");
        assert_eq!(times.first_audio_ms, Some(0));
        assert_eq!(times.played_ms, Some(0));
    }

    /// A take's recording runs from its start to its stop, and its words
    /// take from its stop to when they came back. A stop before the take's
    /// start is another take's.
    #[test]
    fn a_take_is_timed_from_its_events() {
        let bus = EventBus::new();
        let watch = CaptureWatch::new(&bus);
        let at = |s: &str| s.to_string();
        bus.publish_recording_stopped(RecordingStoppedEvent {
            client_id: "daemon".into(),
            timestamp: at("2026-12-07T09:00:00Z"),
        });
        bus.publish_recording_started(RecordingStartedEvent {
            client_id: "daemon".into(),
            timestamp: at("2026-12-07T09:00:01Z"),
            write_mode: false,
        });
        bus.publish_recording_stopped(RecordingStoppedEvent {
            client_id: "daemon".into(),
            timestamp: at("2026-12-07T09:00:05.200Z"),
        });
        let done = DateTime::parse_from_rfc3339("2026-12-07T09:00:05.600Z")
            .expect("a time")
            .with_timezone(&Utc);
        assert_eq!(
            watch.times(done),
            CaptureTimes {
                recording_ms: Some(4_200),
                transcript_ms: Some(400),
            }
        );
        // A take refused before it captured has nothing.
        assert_eq!(CaptureWatch::new(&bus).times(done), CaptureTimes::default());
    }
}
