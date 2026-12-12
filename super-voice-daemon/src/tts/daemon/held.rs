// SPDX-License-Identifier: GPL-3.0-only
//! Speech held while the user records, and said once the take ends.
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
//! 6. A held request that asks the user something, as a `listen`'s question
//!    or a reply Talk answers, is followed by the user's answer: the next
//!    waits until that take has started, within [`ANSWER_STARTS_WITHIN`], and
//!    ended.
//!
//! What a take cuts off as it starts is another matter: see [`CutOffSpeech`].
//!
//! [`handle_stop_speaking`]: crate::tts::daemon::types::SuperTTSDaemon::handle_stop_speaking

use log::info;
use parking_lot::Mutex;
use std::collections::VecDeque;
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

/// What a successful `speak` that was held says, besides its utterance id.
pub(crate) const HELD_MESSAGE: &str = "held until the recording ends";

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
        }
    }

    /// Hold `held` at the back of the line. Returns whether a task must be
    /// started to say it.
    pub(crate) fn hold(&self, held: Held, now: Instant) -> bool {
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
            "Holding utterance {} until the recording ends ({} held)",
            held.id,
            line.waiting.len() + 1
        );
        line.waiting.push_back(held);
        !std::mem::replace(&mut line.draining, true)
    }

    /// Hold `held` at the front of the line: speech a take cut off, which
    /// came before anything held during it. Past [`MOST_HELD`], the last in
    /// line is dropped. Returns whether a task must be started to say it.
    pub(crate) fn hold_first(&self, held: Held, now: Instant) -> bool {
        let mut line = self.line.lock();
        drop_expired(&mut line.waiting, now);
        info!(
            "Holding utterance {} until the recording ends, first in line",
            held.id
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

    /// Whether the utterance `id` is held: waiting, or taken to be said and
    /// not yet started.
    pub(crate) fn contains(&self, id: &str) -> bool {
        let line = self.line.lock();
        line.starting.as_deref() == Some(id) || line.waiting.iter().any(|held| held.id == id)
    }

    /// The held utterance `id` asks the user something, and their answer is
    /// recorded once it has played: nothing held after it is said until that
    /// take is over. Nothing when `id` is not held.
    pub(crate) fn expect_answer(&self, id: &str) {
        let mut line = self.line.lock();
        let held =
            line.starting.as_deref() == Some(id) || line.waiting.iter().any(|held| held.id == id);
        if held {
            line.answered.insert(id.to_string());
        }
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
    /// Whether a request to speak that comes now is held: a take is under
    /// way, or held speech is still to be said before it.
    pub(crate) fn holds_speech(&self) -> bool {
        self.recording.is_busy() || self.held.is_draining()
    }

    /// Hold `text` until the take ends, telling `begun` the id it will play
    /// under. Answers as a `speak` that started does.
    pub(crate) fn hold_speech(&self, text: String, begun: impl FnOnce(&str)) -> DaemonResponse {
        let id = utterance_id();
        begun(&id);
        let held = Held {
            id: id.clone(),
            text,
            since: Instant::now(),
        };
        if self.held.hold(held, Instant::now()) {
            self.spawn_saying_held();
        }
        DaemonResponse::success()
            .with_utterance_id(id)
            .with_message(HELD_MESSAGE.to_string())
    }

    /// Hold `held` first in line. See [`HeldSpeech::hold_first`].
    pub(crate) fn hold_speech_first(&self, held: Held) {
        if self.held.hold_first(held, Instant::now()) {
            self.spawn_saying_held();
        }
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
            self.hold_speech_first(Held {
                id: id.clone(),
                text,
                since: Instant::now(),
            });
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
            let ticket = self.speech.arrival();
            let response = self
                .speak_now(ticket, held.text, Some((id.clone(), held.since)), |_| {})
                .await;
            self.held.started();
            if response.status == "success" {
                // Newest wins: the next must not start over this one.
                while self.speech.current().as_deref() == Some(id.as_str()) {
                    tokio::time::sleep(LOOK_AGAIN).await;
                }
            }
            if self.held.takes_answer(&id) {
                self.wait_for_answer(&id).await;
            }
        }
    }

    /// Wait for the take that records the answer to `id` to start, which
    /// [`wait_for_quiet`](Self::wait_for_quiet) then waits out.
    async fn wait_for_answer(&self, id: &str) {
        let deadline = Instant::now() + ANSWER_STARTS_WITHIN;
        while !self.recording.is_busy() {
            if Instant::now() >= deadline {
                info!(
                    "No answer to held utterance {id} started within {} s; saying the next",
                    ANSWER_STARTS_WITHIN.as_secs()
                );
                return;
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }

    /// Wait until no take is under way and nothing plays.
    async fn wait_for_quiet(&self) {
        while self.recording.is_busy() || self.speech.current().is_some() {
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }
}

#[cfg(test)]
#[path = "held_tests.rs"]
mod tests;
