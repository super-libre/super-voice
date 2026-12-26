// SPDX-License-Identifier: GPL-3.0-only
//! Speech held until its turn: while the user records, and while other
//! speech plays.
//!
//! A request to speak that comes while a take is under way would be heard by
//! the microphone. It used to be refused, and the reply it carried was lost.
//! It is held here instead, and said once the take ends:
//!
//! 1. A take is under way from the moment it reserves the microphone until
//!    its words are out: dictation from the shortcut, `/stt/transcribe` from
//!    the daemon's microphone, an assistant's `listen`. Every daemon take is
//!    one, so a take that keeps listening after its transcript does not hear
//!    the speech either.
//! 2. Held requests are said first come, first said, each once the one before
//!    has played to its end, through the same path as any request: the same
//!    voice, the same events, under the id its caller was given.
//! 3. A request that comes while held speech is still being said waits behind
//!    it, so the order holds.
//! 4. At most [`MOST_HELD`] are held, and none for longer than
//!    [`HELD_AT_MOST`].
//! 5. The user's stop ([`handle_stop_speaking`]) drops whatever is held.
//! 6. A request that asks the user something, as a `listen`'s question or a
//!    reply Talk answers, is followed by the user's answer: the next
//!    assistant speech waits until that take has started, within
//!    [`ANSWER_STARTS_WITHIN`], and ended. Held or not: a reply that comes
//!    in the gap between a question's end and the take that answers it would
//!    be heard before the user could answer.
//!
//! Speech that comes while other speech plays waits too, by who asks for it
//! ([`Speaker`]): an assistant's session waits its turn in the same line,
//! under the same limits, and what the user asks to hear plays at once.
//!
//! What a take cuts off as it starts is another matter: see [`CutOffSpeech`].
//!
//! [`handle_stop_speaking`]: crate::tts::daemon::types::SuperTTSDaemon::handle_stop_speaking

use log::info;
use parking_lot::Mutex;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;
use super_voice_shared::tts::models::protocol::DaemonResponse;
use tokio::time::Instant;

use crate::tts::daemon::types::SuperTTSDaemon;

/// The most requests held at once. A few replies said one after another once
/// a take ends is what the user waits for; more is a backlog, so the oldest
/// is dropped.
pub(crate) const MOST_HELD: usize = 8;

/// How long a request is held before it is dropped. A reply older than this
/// is about something the user has moved on from.
pub(crate) const HELD_AT_MOST: Duration = Duration::from_mins(4);

/// How long the next held request waits, after one that expects an answer,
/// for the take that records the answer to start. A `listen` starts it at
/// once; Talk's plugin opens the microphone once it sees the speech end. Past
/// this, nobody is answering, and the next is said.
pub(crate) const ANSWER_STARTS_WITHIN: Duration = Duration::from_secs(5);

/// How often held speech looks again while it waits for the take to end or
/// for the speech before it to finish playing.
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// What a successful `speak` that was held for a take says, besides its
/// utterance id.
pub(crate) const HELD_MESSAGE: &str = "held until the recording ends";

/// What a successful `speak` held behind other speech says.
pub(crate) const AFTER_SPEECH_MESSAGE: &str = "held until the speech before it has played";

/// What a successful `speak` held for the user's answer says.
pub(crate) const AFTER_ANSWER_MESSAGE: &str = "held until the user has answered";

/// Who asks for speech, which decides whether it cuts off the speech that
/// plays or waits its turn.
///
/// The rule is by caller. What the user asks to hear, they mean to hear now:
/// a selection read aloud, a reply read again with `/read`, the app's test of
/// a voice, any `POST /tts/speak` from the user's own clients. It plays at
/// once and cuts off what plays; only a take holds it, since the microphone
/// would hear it. What an assistant's session says of its own accord, as the
/// model's `speak`, a reply read aloud, a `listen`'s question or an
/// announcement, waits its turn instead: it is held while other speech plays
/// or waits to, while held speech is still to be said, and while the user's
/// answer to a question is awaited, and is said after, first come, first
/// said. Over its own session's speech it is said at once, as one session's
/// newer speech always was: a session's `speak`, `listen` and reply already
/// wait for its own speech to end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Speaker {
    /// The user, through one of their own clients or by asking an
    /// assistant's plugin for it.
    User,
    /// An assistant's session, by a key that tells it from every other.
    Session(String),
}

/// What a request is held for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeldFor {
    /// A take is under way.
    Recording,
    /// Other speech plays, waits for its model, or is held before it.
    Speech,
    /// The user's answer to a question is awaited.
    Answer,
}

impl HeldFor {
    /// What a `speak` held for this answers, besides its utterance id.
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Recording => HELD_MESSAGE,
            Self::Speech => AFTER_SPEECH_MESSAGE,
            Self::Answer => AFTER_ANSWER_MESSAGE,
        }
    }

    /// What a `speak` that answered `message` was held for, if it was held.
    pub(crate) fn of(message: Option<&str>) -> Option<Self> {
        [Self::Recording, Self::Speech, Self::Answer]
            .into_iter()
            .find(|held| Some(held.message()) == message)
    }

    /// Until what, for the log.
    fn until(self) -> &'static str {
        match self {
            Self::Recording => "the recording ends",
            Self::Speech => "the speech before it has played",
            Self::Answer => "the user has answered",
        }
    }
}

/// What becomes of speech a take cuts off as it starts: one playing, or one
/// waiting for its model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CutOffSpeech {
    /// It stays cut off: talking over speech asks it to stop.
    Drop,
    /// It is said again from its start once the take ends, ahead of what was
    /// held during the take.
    ReplayAfterRecording,
}

/// The cut-off policy the daemon runs with. Not a setting: change this line
/// to replay cut-off speech. [`HeldSpeech::with_policy`] is how the tests run
/// the other one.
pub(crate) const CUT_OFF_SPEECH: CutOffSpeech = CutOffSpeech::Drop;

/// One held request.
#[derive(Debug, Clone)]
pub(crate) struct Held {
    /// The utterance id its caller was given, which it plays under.
    pub(crate) id: String,
    pub(crate) text: String,
    /// Who asked for it.
    pub(crate) speaker: Speaker,
    /// When it was first held, which its age counts from.
    pub(crate) since: Instant,
}

#[derive(Debug, Default)]
struct Line {
    waiting: VecDeque<Held>,
    /// The request taken from the line and being said, until it has started
    /// or failed: still held, as far as its caller can tell.
    starting: Option<String>,
    /// Whether a task is saying what is held.
    draining: bool,
    /// How many times the user's stop dropped what was held.
    stops: u64,
    /// Held utterances the user's answer is recorded after.
    answered: std::collections::HashSet<String>,
}

/// The held requests, and what becomes of speech a take cuts off.
#[derive(Debug)]
pub struct HeldSpeech {
    line: Mutex<Line>,
    /// The last utterance that started, and its text: what a cut-off one is
    /// said again from.
    last_started: Mutex<Option<(String, String)>>,
    pub(crate) cut_off: CutOffSpeech,
    /// Who asked for each utterance on its way or playing, by its id. Kept to
    /// those, as each is noted.
    speakers: Mutex<HashMap<String, Speaker>>,
    /// Taken from the look at what plays to the announcement of what will,
    /// so two requests that come at once cannot both find it quiet.
    turn: Mutex<()>,
    /// The answers the next assistant speech waits for, by who asked the
    /// question: each to a question that played, whose answer's take has
    /// not yet started and ended.
    answers: Arc<Mutex<Vec<Speaker>>>,
}

/// An answer to `speaker`'s question awaited, until it is dropped.
struct AwaitedAnswer {
    answers: Arc<Mutex<Vec<Speaker>>>,
    speaker: Speaker,
}

impl Drop for AwaitedAnswer {
    fn drop(&mut self) {
        let mut answers = self.answers.lock();
        if let Some(at) = answers.iter().position(|asker| *asker == self.speaker) {
            answers.remove(at);
        }
    }
}

impl Default for HeldSpeech {
    fn default() -> Self {
        Self::with_policy(CUT_OFF_SPEECH)
    }
}

impl HeldSpeech {
    /// Nothing held, and `cut_off` for speech a take cuts off.
    pub(crate) fn with_policy(cut_off: CutOffSpeech) -> Self {
        Self {
            line: Mutex::default(),
            last_started: Mutex::default(),
            cut_off,
            speakers: Mutex::default(),
            turn: Mutex::default(),
            answers: Arc::default(),
        }
    }

    /// Hold `held` at the back of the line, `until` its turn. Returns whether
    /// a task must be started to say it.
    pub(crate) fn hold(&self, held: Held, until: HeldFor, now: Instant) -> bool {
        let mut line = self.line.lock();
        drop_expired(&mut line.waiting, now);
        while line.waiting.len() >= MOST_HELD {
            if let Some(oldest) = line.waiting.pop_front() {
                info!(
                    "Dropped held utterance {}: more than {MOST_HELD} were held",
                    oldest.id
                );
            }
        }
        info!(
            "Holding utterance {} until {} ({} held)",
            held.id,
            until.until(),
            line.waiting.len() + 1
        );
        line.waiting.push_back(held);
        !std::mem::replace(&mut line.draining, true)
    }

    /// Hold `held` at the front of the line, `until` its turn: speech a take
    /// cut off, which came before anything held during it, or held speech
    /// something else got ahead of as it was about to start. Past
    /// [`MOST_HELD`], the last in line is dropped. Returns whether a task
    /// must be started to say it.
    pub(crate) fn hold_first(&self, held: Held, until: HeldFor, now: Instant) -> bool {
        let mut line = self.line.lock();
        drop_expired(&mut line.waiting, now);
        info!(
            "Holding utterance {} until {}, first in line",
            held.id,
            until.until()
        );
        line.waiting.push_front(held);
        while line.waiting.len() > MOST_HELD {
            if let Some(last) = line.waiting.pop_back() {
                info!(
                    "Dropped held utterance {}: more than {MOST_HELD} were held",
                    last.id
                );
            }
        }
        !std::mem::replace(&mut line.draining, true)
    }

    /// The next request to say, past those held too long. It counts as held
    /// until [`started`](Self::started).
    fn next(&self, now: Instant) -> Option<Held> {
        let mut line = self.line.lock();
        drop_expired(&mut line.waiting, now);
        let next = line.waiting.pop_front()?;
        line.starting = Some(next.id.clone());
        Some(next)
    }

    /// The request [`next`](Self::next) gave has started, or will not.
    fn started(&self) {
        self.line.lock().starting = None;
    }

    /// End the task saying what is held, when nothing is. Under the line's
    /// lock, so a request held meanwhile starts a task of its own.
    fn finish_draining(&self) -> bool {
        let mut line = self.line.lock();
        if line.waiting.is_empty() {
            line.draining = false;
            true
        } else {
            false
        }
    }

    /// Whether held speech is waiting, or being said.
    pub(crate) fn is_draining(&self) -> bool {
        self.line.lock().draining
    }

    /// Whether any utterance is held: waiting, or taken to be said and not
    /// yet started.
    pub(crate) fn is_holding(&self) -> bool {
        let line = self.line.lock();
        line.starting.is_some() || !line.waiting.is_empty()
    }

    /// Whether the utterance `id` is held: waiting, or taken to be said and
    /// not yet started.
    pub(crate) fn contains(&self, id: &str) -> bool {
        let line = self.line.lock();
        line.starting.as_deref() == Some(id) || line.waiting.iter().any(|held| held.id == id)
    }

    /// The held utterance `id` asks the user something, and their answer is
    /// recorded once it has played: nothing held after it is said until that
    /// take is over. Nothing when `id` is not held. Returns whether it is.
    pub(crate) fn expect_answer(&self, id: &str) -> bool {
        let mut line = self.line.lock();
        let held =
            line.starting.as_deref() == Some(id) || line.waiting.iter().any(|held| held.id == id);
        if held {
            line.answered.insert(id.to_string());
        }
        held
    }

    /// Whether the user's answer to a question that played is awaited.
    pub(crate) fn answer_awaited(&self) -> bool {
        !self.answers.lock().is_empty()
    }

    /// Whether the user's answer to a question `speaker` asked, that played,
    /// is awaited.
    pub(crate) fn answer_awaited_by(&self, speaker: &Speaker) -> bool {
        self.answers.lock().contains(speaker)
    }

    /// Await an answer to `speaker`'s question until the returned guard is
    /// dropped.
    fn await_answer(&self, speaker: Speaker) -> AwaitedAnswer {
        self.answers.lock().push(speaker.clone());
        AwaitedAnswer {
            answers: Arc::clone(&self.answers),
            speaker,
        }
    }

    /// `speaker` asked for the utterance `id`. Whoever asked for one no
    /// longer in `in_flight` is forgotten.
    fn note_speaker(&self, id: &str, speaker: Speaker, in_flight: &[String]) {
        let mut speakers = self.speakers.lock();
        speakers.retain(|id, _| in_flight.contains(id));
        speakers.insert(id.to_string(), speaker);
    }

    /// Who asked for the utterance `id`, if it was noted.
    fn speaker_of(&self, id: &str) -> Option<Speaker> {
        self.speakers.lock().get(id).cloned()
    }

    /// Whether `id` is the last utterance that started.
    fn started_last(&self, id: &str) -> bool {
        self.last_started
            .lock()
            .as_ref()
            .is_some_and(|(started, _)| started == id)
    }

    /// Whether the user's answer is recorded after `id`, which has played.
    /// Asked once.
    fn takes_answer(&self, id: &str) -> bool {
        self.line.lock().answered.remove(id)
    }

    /// Drop the held utterance `id`, if it still waits. Returns whether it
    /// did.
    pub(crate) fn withdraw(&self, id: &str) -> bool {
        let mut line = self.line.lock();
        let before = line.waiting.len();
        line.waiting.retain(|held| held.id != id);
        let withdrawn = line.waiting.len() < before;
        line.answered.remove(id);
        if withdrawn {
            info!("Dropped held utterance {id}: its caller stopped it");
        }
        withdrawn
    }

    /// Drop everything held: the user stopped speech. Returns how many.
    pub(crate) fn clear(&self) -> usize {
        let mut line = self.line.lock();
        line.stops += 1;
        let dropped = line.waiting.len();
        line.waiting.clear();
        line.answered.clear();
        dropped
    }

    /// How many times the user's stop has dropped what was held: a request
    /// overtaken while this stayed the same was not overtaken by a stop.
    pub(crate) fn stops(&self) -> u64 {
        self.line.lock().stops
    }

    /// The utterance `id` started, saying `text`.
    pub(crate) fn note_started(&self, id: &str, text: &str) {
        *self.last_started.lock() = Some((id.to_string(), text.to_string()));
    }

    /// The text of the utterance `id`, when it is the last that started.
    fn text_of(&self, id: &str) -> Option<String> {
        self.last_started
            .lock()
            .as_ref()
            .filter(|(started, _)| started == id)
            .map(|(_, text)| text.clone())
    }
}

/// Drop from `waiting` what has been held longer than [`HELD_AT_MOST`].
fn drop_expired(waiting: &mut VecDeque<Held>, now: Instant) {
    waiting.retain(|held| {
        let fresh = now.saturating_duration_since(held.since) <= HELD_AT_MOST;
        if !fresh {
            info!(
                "Dropped held utterance {}: held longer than {} s",
                held.id,
                HELD_AT_MOST.as_secs()
            );
        }
        fresh
    });
}

/// A fresh utterance id, as the speech engine makes them.
pub(crate) fn utterance_id() -> String {
    format!("utt_{}", uuid::Uuid::new_v4())
}

impl SuperTTSDaemon {
    /// What a request to speak from `speaker` that comes now is held for, if
    /// it is: a take is under way, for anyone; for an assistant's session,
    /// also speech of another's plays or is on its way, held speech is still
    /// to be said before it, or the user's answer to a question is awaited.
    /// See [`Speaker`].
    pub(crate) fn hold_for(&self, speaker: &Speaker) -> Option<HeldFor> {
        if self.recording.is_busy() {
            return Some(HeldFor::Recording);
        }
        if *speaker == Speaker::User {
            return None;
        }
        if self.held.is_draining() || self.speech_of_another(speaker) {
            return Some(HeldFor::Speech);
        }
        self.held.answer_awaited().then_some(HeldFor::Answer)
    }

    /// Whether speech that `speaker` did not ask for plays or is on its way.
    fn speech_of_another(&self, speaker: &Speaker) -> bool {
        self.speech
            .in_flight()
            .iter()
            .any(|id| self.held.speaker_of(id).as_ref() != Some(speaker))
    }

    /// Hold `text`, from `speaker`, until its turn, as the utterance `id`,
    /// telling `begun` that id. Answers as a `speak` that started does, with
    /// what it is held for.
    pub(crate) fn hold_speech(
        &self,
        id: String,
        text: String,
        speaker: Speaker,
        until: HeldFor,
        begun: Option<impl FnOnce(&str)>,
    ) -> DaemonResponse {
        if let Some(begun) = begun {
            begun(&id);
        }
        let held = Held {
            id: id.clone(),
            text,
            speaker,
            since: Instant::now(),
        };
        if self.held.hold(held, until, Instant::now()) {
            self.spawn_saying_held();
        }
        DaemonResponse::success()
            .with_utterance_id(id)
            .with_message(until.message().to_string())
    }

    /// Hold `held` first in line, `until` its turn. See
    /// [`HeldSpeech::hold_first`].
    pub(crate) fn hold_speech_first(&self, held: Held, until: HeldFor) {
        if self.held.hold_first(held, until, Instant::now()) {
            self.spawn_saying_held();
        }
    }

    /// Announce the request holding `ticket` as the utterance `id`, asked
    /// for by `speaker`, unless it must wait its turn: then it is held, and
    /// what to answer for it is the error. `held_since` is when a request
    /// said from the line was first held: it is not held again for what
    /// holds a new one, only put back first in line when a take or other
    /// speech got ahead of it as it was taken.
    ///
    /// One look under [`HeldSpeech::turn`], to the announcement, so two
    /// requests that come at once cannot both find nothing playing.
    pub(crate) fn take_turn(
        &self,
        ticket: u64,
        id: &str,
        text: &str,
        speaker: &Speaker,
        held_since: Option<Instant>,
        begun: &mut Option<impl FnOnce(&str)>,
    ) -> Result<crate::tts::daemon::speech::Announcement<'_>, Box<DaemonResponse>> {
        let _turn = self.held.turn.lock();
        let in_flight = self.speech.in_flight();
        match held_since {
            None => {
                if let Some(until) = self.hold_for(speaker) {
                    return Err(Box::new(self.hold_speech(
                        id.to_string(),
                        text.to_string(),
                        speaker.clone(),
                        until,
                        begun.take(),
                    )));
                }
            }
            Some(since) if self.recording.is_busy() || !in_flight.is_empty() => {
                let until = if self.recording.is_busy() {
                    HeldFor::Recording
                } else {
                    HeldFor::Speech
                };
                self.hold_speech_first(
                    Held {
                        id: id.to_string(),
                        text: text.to_string(),
                        speaker: speaker.clone(),
                        since,
                    },
                    until,
                );
                return Err(Box::new(
                    DaemonResponse::success()
                        .with_utterance_id(id.to_string())
                        .with_message(until.message().to_string()),
                ));
            }
            Some(_) => {}
        }
        self.held.note_speaker(id, speaker.clone(), &in_flight);
        Ok(self.speech.announce_as(ticket, id.to_string()))
    }

    /// The utterance `id`, which `speaker` asked for, asks the user
    /// something, and their answer is recorded once it has played: a
    /// `listen`'s question, or a reply Talk answers. The next assistant
    /// speech waits until that take has started, within
    /// [`ANSWER_STARTS_WITHIN`] of the end of `id`, and ended: held, once
    /// `id` has played; playing, or the last that played, from now. Nothing
    /// for an utterance another has followed.
    pub(crate) fn expect_answer(&self, id: &str, speaker: &Speaker) {
        if self.held.expect_answer(id) {
            return;
        }
        if !self.speech.in_flight().iter().any(|playing| playing == id)
            && !self.held.started_last(id)
        {
            return;
        }
        self.await_answer_to(id.to_string(), speaker.clone());
    }

    /// Await the user's answer to `id`, `speaker`'s question, from the end
    /// of `id` until the take that records it has started, within
    /// [`ANSWER_STARTS_WITHIN`], and ended.
    fn await_answer_to(&self, id: String, speaker: Speaker) {
        let awaited = self.held.await_answer(speaker);
        let daemon = self.clone();
        tokio::spawn(async move {
            let _awaited = awaited;
            while daemon.speech.in_flight().contains(&id) {
                tokio::time::sleep(LOOK_AGAIN).await;
            }
            daemon.wait_for_answer(&id).await;
            while daemon.recording.is_busy() {
                tokio::time::sleep(LOOK_AGAIN).await;
            }
        });
    }

    /// Silence speech for a take about to open the microphone: what plays is
    /// cut off, and what waits for its model does not start. What was held
    /// stays held. Returns the id of the utterance it cut off, if one was
    /// playing.
    ///
    /// Under [`CutOffSpeech::ReplayAfterRecording`] the utterance cut off is
    /// held first in line, to be said again from its start.
    pub async fn cut_off_for_recording(&self) -> Option<String> {
        self.speech.overrule_waiting();
        let id = self.speech.cancel().await?;
        if self.held.cut_off == CutOffSpeech::ReplayAfterRecording
            && let Some(text) = self.held.text_of(&id)
        {
            self.hold_speech_first(
                Held {
                    id: id.clone(),
                    text,
                    speaker: self.held.speaker_of(&id).unwrap_or(Speaker::User),
                    since: Instant::now(),
                },
                HeldFor::Recording,
            );
        }
        Some(id)
    }

    /// Say what is held, on a task of its own.
    fn spawn_saying_held(&self) {
        let daemon = self.clone();
        tokio::spawn(async move { daemon.say_held().await });
    }

    /// Say what is held, one request at a time, each once the take is over
    /// and the speech before it has played to its end.
    async fn say_held(&self) {
        loop {
            self.wait_for_quiet().await;
            let Some(held) = self.held.next(Instant::now()) else {
                if self.held.finish_draining() {
                    return;
                }
                continue;
            };
            info!(
                "Saying held utterance {}, held for {:.1} s",
                held.id,
                held.since.elapsed().as_secs_f32()
            );
            let id = held.id.clone();
            let speaker = held.speaker.clone();
            let ticket = self.speech.arrival();
            let response = self
                .speak_now(
                    ticket,
                    held.text,
                    held.speaker,
                    Some((id.clone(), held.since)),
                    |_| {},
                )
                .await;
            self.held.started();
            // Put back first in line: it has not played yet.
            if HeldFor::of(response.message.as_deref()).is_some() {
                continue;
            }
            if response.status == "success" {
                // The next must not start over this one.
                while self.speech.current().as_deref() == Some(id.as_str()) {
                    tokio::time::sleep(LOOK_AGAIN).await;
                }
            }
            if self.held.takes_answer(&id) {
                self.await_answer_to(id, speaker);
            }
        }
    }

    /// Wait for the take that records the answer to `id` to start.
    async fn wait_for_answer(&self, id: &str) {
        let deadline = Instant::now() + ANSWER_STARTS_WITHIN;
        while !self.recording.is_busy() {
            if Instant::now() >= deadline {
                info!(
                    "No answer to utterance {id} started within {} s; saying the next",
                    ANSWER_STARTS_WITHIN.as_secs()
                );
                return;
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }

    /// Wait until no take is under way, nothing plays or is on its way, and
    /// no answer is awaited.
    async fn wait_for_quiet(&self) {
        while self.recording.is_busy()
            || !self.speech.in_flight().is_empty()
            || self.held.answer_awaited()
        {
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }
}

#[cfg(test)]
#[path = "held_tests.rs"]
mod tests;
