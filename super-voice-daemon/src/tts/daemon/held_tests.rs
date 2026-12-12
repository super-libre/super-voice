// SPDX-License-Identifier: GPL-3.0-only
//! Tests for [`super`]: speech held while the user records.

use super::{
    AFTER_ANSWER_MESSAGE, AFTER_SPEECH_MESSAGE, CutOffSpeech, HELD_AT_MOST, HELD_MESSAGE, Held,
    HeldFor, HeldSpeech, MOST_HELD, Speaker,
};
use crate::tts::daemon::types::{LoadedModel, SuperTTSDaemon, test_daemon};
use crate::tts::tts_models::ModelDefinition;
use crate::tts::tts_models::synthesize::{ModelInfo, ModelInfoData, ModelState, Synthesize};
use crate::tts::tts_models::v1::{SynthesisSink, SynthesizeRequest};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

fn held(id: &str, since: Instant) -> Held {
    Held {
        id: id.to_string(),
        text: format!("{id}."),
        speaker: Speaker::User,
        since,
    }
}

/// The ids `line` gives, in order, until it is empty.
fn said(line: &HeldSpeech, now: Instant) -> Vec<String> {
    std::iter::from_fn(|| {
        let next = line.next(now)?;
        line.started();
        Some(next.id)
    })
    .collect()
}

/// Held requests are said first come, first said, and one held first, as
/// speech a take cut off is, goes ahead of them.
#[test]
fn held_speech_keeps_its_order() {
    let line = HeldSpeech::default();
    let now = Instant::now();
    assert!(
        line.hold(held("a", now), HeldFor::Recording, now),
        "the first starts a task"
    );
    assert!(
        !line.hold(held("b", now), HeldFor::Recording, now),
        "one task says them all"
    );
    assert!(!line.hold_first(held("cut", now), HeldFor::Recording, now));

    assert_eq!(said(&line, now), ["cut", "a", "b"]);
}

/// Past the cap, the oldest held request is dropped for the newest; past it
/// when one is held first, the last in line is.
#[test]
fn past_the_cap_the_oldest_is_dropped() {
    let line = HeldSpeech::default();
    let now = Instant::now();
    let ids: Vec<String> = (0..=MOST_HELD).map(|i| format!("u{i}")).collect();
    for id in &ids {
        line.hold(held(id, now), HeldFor::Recording, now);
    }
    assert_eq!(said(&line, now), ids[1..], "the oldest went");

    for id in &ids[..MOST_HELD] {
        line.hold(held(id, now), HeldFor::Recording, now);
    }
    line.hold_first(held("cut", now), HeldFor::Recording, now);
    let mut expected = vec!["cut".to_string()];
    expected.extend_from_slice(&ids[..MOST_HELD - 1]);
    assert_eq!(said(&line, now), expected, "the last in line went");
}

/// A request held longer than the limit is dropped, not said.
#[test]
fn speech_held_too_long_is_dropped() {
    let line = HeldSpeech::default();
    let start = Instant::now();
    line.hold(held("old", start), HeldFor::Recording, start);
    line.hold(
        held("new", start + HELD_AT_MOST),
        HeldFor::Recording,
        start + HELD_AT_MOST,
    );

    let later = start + HELD_AT_MOST + Duration::from_secs(1);
    assert!(line.contains("old"), "still held until it is looked at");
    assert_eq!(said(&line, later), ["new"]);
}

/// A request taken to be said counts as held until it starts, and one still
/// waiting can be withdrawn by its caller.
#[test]
fn a_request_is_held_until_it_starts() {
    let line = HeldSpeech::default();
    let now = Instant::now();
    line.hold(held("a", now), HeldFor::Recording, now);
    line.hold(held("b", now), HeldFor::Recording, now);

    let next = line.next(now).expect("one is held");
    assert!(line.contains(&next.id), "taken, not yet started");
    line.started();
    assert!(!line.contains("a"));

    line.expect_answer("b");
    line.expect_answer("never_held");
    assert!(line.withdraw("b"));
    assert!(!line.takes_answer("b"), "withdrawn with it");
    assert!(
        !line.takes_answer("never_held"),
        "only a held one is marked"
    );
    assert!(!line.withdraw("b"), "already gone");
    assert!(line.finish_draining(), "nothing is left to say");
    assert!(!line.is_draining());
}

// --- Held and said by the daemon --------------------------------------------

/// What a [`LoggedModel`] was asked to say, and what holds it mid-way.
#[derive(Default)]
struct Said {
    texts: Mutex<Vec<String>>,
    /// Released once per request when set: holds a synthesis mid-way, so the
    /// utterance is playing when a take starts.
    gate: Option<Arc<tokio::sync::Semaphore>>,
    started: Arc<tokio::sync::Notify>,
}

/// A backend that keeps the text it is asked to say and makes no audio, so
/// an utterance ends as soon as it is made.
struct LoggedModel {
    info: ModelInfoData,
    said: Arc<Said>,
}

impl ModelInfo for LoggedModel {
    fn info(&self) -> &ModelInfoData {
        &self.info
    }
}

impl ModelState for LoggedModel {
    fn device(&self) -> String {
        "cpu".to_string()
    }
}

#[async_trait::async_trait]
impl Synthesize for LoggedModel {
    async fn synthesize(
        &self,
        request: &SynthesizeRequest<'_>,
        _sink: &mut (dyn SynthesisSink + Send),
    ) -> anyhow::Result<()> {
        self.said
            .texts
            .lock()
            .unwrap()
            .push(request.text.to_string());
        self.said.started.notify_one();
        if let Some(gate) = &self.said.gate {
            gate.acquire().await.unwrap().forget();
        }
        Ok(())
    }
}

/// A daemon speaking through a [`LoggedModel`], with `cut_off` for speech a
/// take cuts off.
async fn speaking_daemon(cut_off: CutOffSpeech, said: &Arc<Said>) -> SuperTTSDaemon {
    let mut daemon = test_daemon().await;
    daemon.held = Arc::new(HeldSpeech::with_policy(cut_off));
    daemon.speech = Arc::new(
        crate::tts::daemon::speech::SpeechEngine::detached(
            crate::tts::audio::playback::DeviceFormat {
                sample_rate: 48000,
                channels: 1,
            },
        )
        .with_events(Arc::clone(&daemon.events)),
    );
    let (name, source) = ("logged", "github.com/example/held");
    let definition = ModelDefinition {
        name: name.to_string(),
        source: source.to_string(),
        is_multilingual: true,
        primary_language: "en".to_string(),
        supported_languages: vec!["en".to_string()],
        estimated_vram_bytes: 0,
        processing_interval: Duration::from_secs(1),
        supported_devices: vec![super_voice_registry_types::manifest::Device::None],
        realtime: false,
        provider: None,
        product: super_voice_registry_types::manifest::VoiceModel::new(
            super_voice_registry_types::manifest::ModelRole::Synthesis,
        ),
    };
    let model = LoggedModel {
        info: ModelInfoData::new(name, source, true, true, Duration::from_secs(1)),
        said: Arc::clone(said),
    };
    crate::tts::daemon::types::put_model(
        &daemon.model,
        LoadedModel::new(definition, Box::new(model)),
    )
    .await;
    daemon
}

/// What the backend was asked to say so far.
fn texts(said: &Said) -> Vec<String> {
    said.texts.lock().unwrap().clone()
}

/// Wait until the backend has been asked to say `count` texts, and what is
/// held has all been said.
async fn until_said(daemon: &SuperTTSDaemon, said: &Said, count: usize) -> Vec<String> {
    tokio::time::timeout(Duration::from_secs(5), async {
        while texts(said).len() < count || daemon.held.is_draining() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("said only {:?}", texts(said)));
    texts(said)
}

/// Speech that comes during a take is held, answered as a `speak` that
/// started, and said in order once the take ends, under the ids its callers
/// were given.
#[tokio::test]
async fn speech_during_a_take_is_held_and_said_once_it_ends() {
    use crate::tts::daemon::events::Topic;
    let said = Arc::new(Said::default());
    let daemon = speaking_daemon(CutOffSpeech::Drop, &said).await;
    let mut states = daemon.events.subscribe(Topic::SpeakingState);
    let (claim, _cancelled) = daemon.recording.reserve().expect("free");

    let mut ids = Vec::new();
    for text in ["The first reply.", "The second reply."] {
        let mut told = None;
        let response = daemon
            .handle_speak_noting(text.to_string(), Speaker::User, |id| {
                told = Some(id.to_string());
            })
            .await;
        assert_eq!(response.status, "success", "{response:?}");
        assert_eq!(response.message.as_deref(), Some(HELD_MESSAGE));
        let id = response.utterance_id.expect("an utterance id");
        assert_eq!(told.as_deref(), Some(id.as_str()), "begun is told at once");
        assert!(daemon.held.contains(&id));
        ids.push(id);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(texts(&said).is_empty(), "nothing is said during the take");

    // A take that keeps listening is still under way once capture ends.
    let _stop = claim.start().expect("not cancelled");
    claim.capture_ended();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(texts(&said).is_empty(), "nor while its words are made");

    drop(claim);
    let texts = until_said(&daemon, &said, 2).await;
    assert!(
        texts[0].contains("first") && texts[1].contains("second"),
        "{texts:?}"
    );

    let mut started = Vec::new();
    while let Ok(Ok((_, json))) =
        tokio::time::timeout(Duration::from_millis(50), states.recv_json()).await
    {
        if json["is_speaking"] == true {
            started.push(
                json["utterance_id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            );
        }
    }
    assert_eq!(started, ids, "each plays under the id its caller was given");
}

/// An assistant's speech that comes while held speech is still being said
/// waits behind it.
#[tokio::test]
async fn speech_after_the_take_waits_behind_what_was_held() {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let said = Arc::new(Said {
        gate: Some(Arc::clone(&gate)),
        ..Said::default()
    });
    let daemon = speaking_daemon(CutOffSpeech::Drop, &said).await;
    let (claim, _cancelled) = daemon.recording.reserve().expect("free");
    daemon
        .handle_speak("Held during the take.".to_string())
        .await;
    drop(claim);
    // The held one is being made.
    said.started.notified().await;

    let response = speak_as(&daemon, "Asked for after.", "s").await;
    assert_eq!(
        response.message.as_deref(),
        Some(AFTER_SPEECH_MESSAGE),
        "it waits"
    );
    gate.add_permits(16);
    let texts = until_said(&daemon, &said, 2).await;
    assert!(
        texts[0].contains("during") && texts[1].contains("after"),
        "{texts:?}"
    );
}

/// The user's stop drops what is held: nothing of it is said once the take
/// ends.
#[tokio::test]
async fn the_users_stop_drops_what_is_held() {
    let said = Arc::new(Said::default());
    let daemon = speaking_daemon(CutOffSpeech::Drop, &said).await;
    let (claim, _cancelled) = daemon.recording.reserve().expect("free");
    daemon.handle_speak("Never said.".to_string()).await;
    daemon.handle_speak("Nor this.".to_string()).await;

    let response = daemon.handle_stop_speaking().await;
    assert_eq!(response.status, "success");
    drop(claim);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(texts(&said).is_empty(), "{:?}", texts(&said));
    assert!(!daemon.held.is_draining());
}

/// Speak `text`, held mid-way by the backend's gate, and start a take over
/// it, under `cut_off`. Returns the daemon, the take's claim's release and
/// the gate.
async fn cut_off_by_a_take(
    cut_off: CutOffSpeech,
) -> (
    SuperTTSDaemon,
    Arc<Said>,
    Arc<tokio::sync::Semaphore>,
    String,
) {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let said = Arc::new(Said {
        gate: Some(Arc::clone(&gate)),
        ..Said::default()
    });
    let daemon = speaking_daemon(cut_off, &said).await;
    let speaking = tokio::spawn({
        let daemon = daemon.clone();
        async move {
            daemon
                .handle_speak("Playing when the take starts.".to_string())
                .await
        }
    });
    said.started.notified().await;
    let playing = daemon.speech.current().expect("it plays");
    drop(speaking);
    (daemon, said, gate, playing)
}

/// With the default policy, speech a take cuts off as it starts stays cut
/// off, while what comes during the take is said after it.
#[tokio::test]
async fn speech_a_take_cuts_off_stays_cut_off() {
    assert_eq!(super::CUT_OFF_SPEECH, CutOffSpeech::Drop);
    let (daemon, said, gate, playing) = cut_off_by_a_take(CutOffSpeech::Drop).await;
    let (claim, _cancelled) = daemon.recording.reserve().expect("free");
    assert_eq!(daemon.cut_off_for_recording().await, Some(playing.clone()));
    assert!(!daemon.held.contains(&playing));
    daemon
        .handle_speak("A reply during the take.".to_string())
        .await;

    gate.add_permits(16);
    drop(claim);
    let texts = until_said(&daemon, &said, 2).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(texts.len(), 2, "said once, then the reply: {texts:?}");
    assert!(
        texts[0].contains("Playing") && texts[1].contains("reply"),
        "{texts:?}"
    );
}

/// Replaying cut-off speech says it again from its start once the take
/// ends, under its own id, before what came during the take.
#[tokio::test]
async fn speech_a_take_cuts_off_is_said_again_when_replayed() {
    let (daemon, said, gate, playing) = cut_off_by_a_take(CutOffSpeech::ReplayAfterRecording).await;
    let (claim, _cancelled) = daemon.recording.reserve().expect("free");
    assert_eq!(daemon.cut_off_for_recording().await, Some(playing.clone()));
    assert!(daemon.held.contains(&playing), "held to be said again");
    daemon
        .handle_speak("A reply during the take.".to_string())
        .await;

    gate.add_permits(16);
    drop(claim);
    let texts = until_said(&daemon, &said, 3).await;
    assert_eq!(texts.len(), 3, "{texts:?}");
    assert_eq!(texts[0], texts[1], "said again from its start");
    assert!(texts[2].contains("reply"), "{texts:?}");
}

/// A held request that asks the user something is followed by their answer:
/// the next held one waits for the take that records it to start, and to
/// end, before it is said.
#[tokio::test]
async fn the_next_waits_for_the_answer_to_a_held_question() {
    let said = Arc::new(Said::default());
    let daemon = speaking_daemon(CutOffSpeech::Drop, &said).await;
    let (claim, _cancelled) = daemon.recording.reserve().expect("free");
    let question = daemon
        .handle_speak("Which branch?".to_string())
        .await
        .utterance_id
        .expect("an utterance id");
    daemon.expect_answer(&question, &Speaker::User);
    daemon.handle_speak("A later reply.".to_string()).await;
    daemon.expect_answer("utt_not_held", &Speaker::User);

    drop(claim);
    let first = until_quiet_after(&said, 1).await;
    assert!(first[0].contains("branch"), "{first:?}");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(texts(&said).len(), 1, "the next waits for the answer");

    // The answer's take starts, is transcribed, and ends.
    let (answer, _cancelled) = daemon.recording.reserve().expect("free");
    let _stop = answer.start().expect("not cancelled");
    answer.capture_ended();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(texts(&said).len(), 1, "nor while the answer is transcribed");
    drop(answer);

    let texts = until_said(&daemon, &said, 2).await;
    assert!(texts[1].contains("later"), "{texts:?}");
}

/// Wait until the backend has been asked to say `count` texts.
async fn until_quiet_after(said: &Said, count: usize) -> Vec<String> {
    tokio::time::timeout(Duration::from_secs(5), async {
        while texts(said).len() < count {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("said only {:?}", texts(said)));
    texts(said)
}

// --- Waiting its turn behind other speech -----------------------------------

/// `text` asked for by the assistant session `session`.
async fn speak_as(
    daemon: &SuperTTSDaemon,
    text: &str,
    session: &str,
) -> super_voice_shared::tts::models::protocol::DaemonResponse {
    daemon
        .handle_speak_noting(text.to_string(), Speaker::Session(session.into()), |_| {})
        .await
}

/// A daemon whose backend holds each synthesis until the gate lets it go,
/// with `text` from the session `session` playing: made, and held there.
/// Returns the daemon, what it was asked to say, the gate, and the id of
/// what plays.
async fn playing_for(
    session: &str,
    text: &str,
) -> (
    SuperTTSDaemon,
    Arc<Said>,
    Arc<tokio::sync::Semaphore>,
    String,
) {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let said = Arc::new(Said {
        gate: Some(Arc::clone(&gate)),
        ..Said::default()
    });
    let daemon = speaking_daemon(CutOffSpeech::Drop, &said).await;
    tokio::spawn({
        let daemon = daemon.clone();
        let (text, session) = (text.to_string(), session.to_string());
        async move { speak_as(&daemon, &text, &session).await }
    });
    said.started.notified().await;
    let playing = daemon.speech.current().expect("it plays");
    (daemon, said, gate, playing)
}

/// Speech another session asks for while one session's plays waits its turn
/// instead of cutting it off: answered at once as held, and said after it,
/// first come, first said.
#[tokio::test]
async fn another_sessions_speech_waits_for_what_plays() {
    let (daemon, said, gate, playing) = playing_for("a", "The reply of session A.").await;

    for (text, session) in [("Session B's news.", "b"), ("Session C's news.", "c")] {
        let response = speak_as(&daemon, text, session).await;
        assert_eq!(response.status, "success", "{response:?}");
        assert_eq!(response.message.as_deref(), Some(AFTER_SPEECH_MESSAGE));
        assert!(daemon.held.contains(&response.utterance_id.expect("an id")));
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(texts(&said).len(), 1, "{:?}", texts(&said));
    assert_eq!(
        daemon.speech.current().as_deref(),
        Some(playing.as_str()),
        "what plays is not cut off"
    );

    gate.add_permits(16);
    let texts = until_said(&daemon, &said, 3).await;
    assert!(
        texts[0].contains('A') && texts[1].contains('B') && texts[2].contains('C'),
        "{texts:?}"
    );
}

/// What the user asks to hear plays at once, and cuts off a session's
/// speech that plays.
#[tokio::test]
async fn the_users_speech_cuts_in() {
    let (daemon, said, gate, playing) = playing_for("a", "The reply of session A.").await;

    let reading = tokio::spawn({
        let daemon = daemon.clone();
        async move { daemon.handle_speak("The selection.".to_string()).await }
    });
    let texts = until_quiet_after(&said, 2).await;
    assert!(texts[1].contains("selection"), "{texts:?}");
    assert_ne!(
        daemon.speech.current().as_deref(),
        Some(playing.as_str()),
        "the session's speech is cut off"
    );
    assert!(!daemon.held.is_draining(), "nothing is held");

    gate.add_permits(16);
    let response = reading.await.expect("it runs to its end");
    assert_eq!(response.status, "success", "{response:?}");
    assert_eq!(response.message, None, "said, not held");
}

/// A session's own newer speech, like an announcement over its own reply,
/// is said at once, as it always was.
#[tokio::test]
async fn a_sessions_own_newer_speech_is_said_at_once() {
    let (daemon, said, gate, playing) = playing_for("a", "The reply of session A.").await;

    let announcing = tokio::spawn({
        let daemon = daemon.clone();
        async move { speak_as(&daemon, "Session A needs your permission.", "a").await }
    });
    let texts = until_quiet_after(&said, 2).await;
    assert!(texts[1].contains("permission"), "{texts:?}");
    assert_ne!(daemon.speech.current().as_deref(), Some(playing.as_str()));

    gate.add_permits(16);
    let response = announcing.await.expect("it runs to its end");
    assert_eq!(response.message, None, "said, not held");
}

/// The user's stop silences what plays and drops what waits its turn.
#[tokio::test]
async fn the_users_stop_drops_speech_waiting_its_turn() {
    let (daemon, said, gate, _playing) = playing_for("a", "The reply of session A.").await;
    let waiting = speak_as(&daemon, "Session B's news.", "b").await;
    assert_eq!(waiting.message.as_deref(), Some(AFTER_SPEECH_MESSAGE));

    daemon.handle_stop_speaking().await;
    assert!(daemon.speech.current().is_none());
    gate.add_permits(16);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(texts(&said).len(), 1, "{:?}", texts(&said));
    assert!(!daemon.held.is_draining());
}

/// A reply that asks the user something, read aloud and not held, is
/// followed by their answer: the next assistant speech, the same session's
/// next reply or another session's, waits for the take that records the
/// answer to start and end, though it comes once the reply has played.
#[tokio::test]
async fn the_next_waits_for_the_answer_to_a_reply_that_played() {
    let said = Arc::new(Said::default());
    let daemon = speaking_daemon(CutOffSpeech::Drop, &said).await;
    let question = speak_as(&daemon, "Which branch, A?", "a").await;
    assert_eq!(question.message, None, "said at once");
    let a = Speaker::Session("a".into());
    daemon.expect_answer(&question.utterance_id.expect("an id"), &a);
    assert!(daemon.held.answer_awaited_by(&a));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(daemon.speech.current().is_none(), "the reply has played");

    // In the gap before Talk opens the microphone.
    let next = speak_as(&daemon, "The next reply of A.", "a").await;
    assert_eq!(next.message.as_deref(), Some(AFTER_ANSWER_MESSAGE));
    let other = speak_as(&daemon, "Session B's news.", "b").await;
    assert!(other.message.is_some(), "{other:?}");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(texts(&said).len(), 1, "they wait for the answer");

    // The answer's take starts, is transcribed, and ends.
    let (answer, _cancelled) = daemon.recording.reserve().expect("free");
    let _stop = answer.start().expect("not cancelled");
    answer.capture_ended();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(texts(&said).len(), 1, "nor while the answer is transcribed");
    drop(answer);

    let texts = until_said(&daemon, &said, 3).await;
    assert!(
        texts[1].contains("next") && texts[2].contains('B'),
        "{texts:?}"
    );
    assert!(!daemon.held.answer_awaited());
}

/// What the user asks to hear does not wait for an answer an assistant's
/// reply awaits.
#[tokio::test]
async fn the_users_speech_does_not_wait_for_an_answer() {
    let said = Arc::new(Said::default());
    let daemon = speaking_daemon(CutOffSpeech::Drop, &said).await;
    let question = speak_as(&daemon, "Which branch?", "a").await;
    daemon.expect_answer(
        &question.utterance_id.expect("an id"),
        &Speaker::Session("a".into()),
    );
    assert!(daemon.held.answer_awaited());

    let response = daemon.handle_speak("The selection.".to_string()).await;
    assert_eq!(response.message, None, "said, not held");
    assert_eq!(until_quiet_after(&said, 2).await.len(), 2);
}
