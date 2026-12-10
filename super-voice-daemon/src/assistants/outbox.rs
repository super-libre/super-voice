// SPDX-License-Identifier: GPL-3.0-only
//! The messages waiting for the assistants' sessions: what a client asked to
//! send one with `POST /v1/assistants/messages`, the dictations that go to
//! the session the user picked as the target, and the dictations a session
//! claimed, which its plugin puts in its prompt box.
//!
//! Super Voice cannot reach into an assistant. Its plugin takes the messages
//! instead, with the `session` tool's `inbox` event, sends each as a prompt,
//! or puts a dictation in the prompt box, and says how that went with its
//! `delivered` event. Claude Code's plugin asks for its own session's;
//! `OpenCode`'s server part asks for every session in its folder, as it can
//! send a prompt to any of them. A plugin that asks with `wait` is answered
//! as soon as a message comes, or after [`INBOX_WAITS`] with none, and asks
//! again at once: a message reaches it in milliseconds. A session takes
//! messages while its plugin keeps asking ([`TAKER_FRESH`]): those are the
//! sessions a client may send to.
//!
//! A message is handed out once: a plugin that took it and then went away
//! never says, and it expires. The outbox lives in memory, so a restart
//! drops every message.

use super::calls::Caller;
use super::sessions::Who;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use super_voice_shared::models::assistants::{AssistantId, MessageState};
use tokio::sync::oneshot;

/// How many messages may wait for one session.
pub const OUTBOX_LIMIT: usize = 10;

/// How long a message may wait for its plugin to take it and say how its
/// prompt went.
pub const MESSAGE_EXPIRES: Duration = Duration::from_mins(10);

/// How long a session counts as taking messages after its plugin last
/// asked for them. A plugin that waits for them asks again at least every
/// [`INBOX_WAITS`]; one that does not, every 5 seconds for Claude Code's and
/// every 3 for `OpenCode`'s. This is three of the slower one's, so one slow
/// check-in does not drop it.
pub const TAKER_FRESH: Duration = Duration::from_secs(15);

/// How long an `inbox` that asked to wait waits for a message before it
/// answers with none. Well within [`TAKER_FRESH`], so the session takes
/// messages all the while its plugin waits.
pub const INBOX_WAITS: Duration = Duration::from_secs(10);

/// What a message is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A prompt, which the plugin sends.
    Prompt,
    /// A dictation the session claimed, which the plugin puts in its prompt
    /// box. Only a plugin that asks for dictations is handed one.
    Dictation,
}

/// One message for a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// What names it, in `message_state` events and to its plugin.
    pub id: String,
    /// The session it goes to: its caller and its id.
    pub who: Who,
    /// The session's assistant.
    pub assistant: AssistantId,
    /// The folder its session works in, as the session last said, which a
    /// plugin that asks for a whole folder's messages finds it by.
    pub folder: Option<String>,
    /// The prompt, or the words dictated.
    pub text: String,
    /// Whether it counts as said aloud: its reply is read aloud.
    pub spoken: bool,
    /// A prompt, or a dictation for the prompt box.
    pub kind: Kind,
    /// When it was queued.
    pub queued_at: Instant,
    /// A plugin took it, and has not said how its prompt went yet.
    pub taken: bool,
}

/// Which messages a plugin asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asking {
    /// Its own session's.
    Session(Who),
    /// Every session of its caller that works in this folder.
    Folder { caller: Caller, folder: String },
}

/// A plugin that asked for messages: what for, whether it takes dictations
/// too, and when it asked last.
struct Asker {
    asking: Asking,
    dictations: bool,
    at: Instant,
}

/// The outbox could not take another message for the session.
#[derive(Debug, PartialEq, Eq)]
pub struct Full;

/// How a plugin's prompt went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The assistant took the prompt, or the dictation is in its prompt box.
    Sent,
    /// The assistant would not take it.
    Refused,
}

/// Every message waiting, and who asked for them last.
#[derive(Default)]
pub struct Outbox {
    messages: Mutex<Vec<Message>>,
    askers: Mutex<Vec<Asker>>,
    /// Told how a dictation went, by its id, for [`Self::queue_dictation`].
    settled: Mutex<HashMap<String, oneshot::Sender<Outcome>>>,
    /// Woken by each message queued, for [`Self::take_waiting`].
    queued: tokio::sync::Notify,
}

impl Outbox {
    /// Queue `text` for `who`'s session, which works in `folder`, as a
    /// prompt: its id.
    ///
    /// # Errors
    ///
    /// [`Full`] when [`OUTBOX_LIMIT`] messages wait for it already.
    pub fn queue(
        &self,
        who: &Who,
        assistant: AssistantId,
        folder: Option<String>,
        text: String,
        spoken: bool,
    ) -> Result<String, Full> {
        self.push(who, assistant, folder, text, spoken, Kind::Prompt)
    }

    /// Queue `text`, a dictation `who`'s session claimed, for its plugin to
    /// put in the prompt box: its id, and what says how that went. The
    /// receiver fails when the message expires or its key is revoked.
    ///
    /// # Errors
    ///
    /// [`Full`] when [`OUTBOX_LIMIT`] messages wait for it already.
    pub fn queue_dictation(
        &self,
        who: &Who,
        assistant: AssistantId,
        folder: Option<String>,
        text: String,
    ) -> Result<(String, oneshot::Receiver<Outcome>), Full> {
        let (tell, told) = oneshot::channel();
        // Listening before the message is out, so its answer is not missed.
        let id = {
            let mut settled = self.settled.lock();
            let id = self.push(who, assistant, folder, text, true, Kind::Dictation)?;
            settled.insert(id.clone(), tell);
            id
        };
        Ok((id, told))
    }

    fn push(
        &self,
        who: &Who,
        assistant: AssistantId,
        folder: Option<String>,
        text: String,
        spoken: bool,
        kind: Kind,
    ) -> Result<String, Full> {
        let mut messages = self.messages.lock();
        let waiting = messages
            .iter()
            .filter(|message| message.who.is_same_session(who))
            .count();
        if waiting >= OUTBOX_LIMIT {
            return Err(Full);
        }
        let id = format!("msg_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        messages.push(Message {
            id: id.clone(),
            who: Who {
                caller: who.caller.clone(),
                named: super::sessions::Named {
                    id: who.named.id.clone(),
                    ..Default::default()
                },
                connection: None,
            },
            assistant,
            folder,
            text,
            spoken,
            kind,
            queued_at: Instant::now(),
            taken: false,
        });
        drop(messages);
        self.queued.notify_waiters();
        Ok(id)
    }

    /// The messages `asking` asks for that no plugin took yet, oldest
    /// first, now taken: dictations too when its plugin takes them. Its
    /// sessions take messages from now ([`Self::accepts`]).
    pub fn take(&self, asking: &Asking, dictations: bool) -> Vec<Message> {
        self.take_at(asking, dictations, Instant::now())
    }

    /// As [`Self::take`], waiting up to `wait` for a message when none is
    /// there: answers as soon as one comes.
    pub async fn take_waiting(
        &self,
        asking: &Asking,
        dictations: bool,
        wait: Duration,
    ) -> Vec<Message> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            // Listening before looking, so a message between the two wakes it.
            let queued = self.queued.notified();
            tokio::pin!(queued);
            queued.as_mut().enable();
            let taken = self.take(asking, dictations);
            if !taken.is_empty() {
                return taken;
            }
            if tokio::time::timeout_at(deadline, queued).await.is_err() {
                // Asked again as it answers, so the session still takes
                // messages until the plugin's next ask.
                return self.take(asking, dictations);
            }
        }
    }

    fn take_at(&self, asking: &Asking, dictations: bool, now: Instant) -> Vec<Message> {
        {
            let mut askers = self.askers.lock();
            askers.retain(|asker| asker.asking != *asking);
            askers.push(Asker {
                asking: asking.clone(),
                dictations,
                at: now,
            });
        }
        let mut messages = self.messages.lock();
        messages
            .iter_mut()
            .filter(|message| {
                !message.taken
                    && (dictations || message.kind == Kind::Prompt)
                    && asks_for(asking, message)
            })
            .map(|message| {
                message.taken = true;
                message.clone()
            })
            .collect()
    }

    /// `caller`'s plugin says how message `id`'s prompt went: the message,
    /// gone from the outbox, and where it stands now. `None` when no message
    /// of `caller`'s has that id, as one that expired.
    pub fn settle(
        &self,
        caller: &Caller,
        id: &str,
        outcome: Outcome,
    ) -> Option<(Message, MessageState)> {
        let mut messages = self.messages.lock();
        let index = messages
            .iter()
            .position(|message| message.id == id && message.who.caller == *caller)?;
        let message = messages.remove(index);
        drop(messages);
        if let Some(tell) = self.settled.lock().remove(id) {
            let _ = tell.send(outcome);
        }
        let state = match outcome {
            Outcome::Sent => MessageState::Delivered,
            Outcome::Refused => MessageState::Refused,
        };
        Some((message, state))
    }

    /// Take message `id` back, whether a plugin took it or not: it is not
    /// to be delivered any more. The message, when it was still there.
    pub fn withdraw(&self, id: &str) -> Option<Message> {
        self.settled.lock().remove(id);
        let mut messages = self.messages.lock();
        let index = messages.iter().position(|message| message.id == id)?;
        Some(messages.remove(index))
    }

    /// Whether `who`'s session, working in `folder`, takes messages at
    /// `now`: its plugin asked for them within [`TAKER_FRESH`].
    #[must_use]
    pub fn accepts(&self, who: &Who, folder: Option<&str>, now: Instant) -> bool {
        self.asked_for(who, folder, now, false)
    }

    /// Whether `who`'s session, working in `folder`, takes dictations for
    /// its prompt box at `now`: its plugin asked for them within
    /// [`TAKER_FRESH`]. A plugin from before Super Voice delivered them
    /// never does.
    #[must_use]
    pub fn takes_dictations(&self, who: &Who, folder: Option<&str>, now: Instant) -> bool {
        self.asked_for(who, folder, now, true)
    }

    fn asked_for(&self, who: &Who, folder: Option<&str>, now: Instant, dictations: bool) -> bool {
        self.askers.lock().iter().any(|asker| {
            now.saturating_duration_since(asker.at) < TAKER_FRESH
                && (asker.dictations || !dictations)
                && match &asker.asking {
                    Asking::Session(asking) => asking.is_same_session(who),
                    Asking::Folder {
                        caller,
                        folder: asked,
                    } => *caller == who.caller && Some(asked.as_str()) == folder,
                }
        })
    }

    /// Drop the messages that waited past [`MESSAGE_EXPIRES`] by `now`, and
    /// those `is_gone` says have no session to go to any more: they expired.
    pub fn expire(&self, now: Instant, is_gone: impl Fn(&Who) -> bool) -> Vec<Message> {
        let mut expired = Vec::new();
        self.messages.lock().retain(|message| {
            let keep = now.saturating_duration_since(message.queued_at) < MESSAGE_EXPIRES
                && !is_gone(&message.who);
            if !keep {
                expired.push(message.clone());
            }
            keep
        });
        self.forget_answers(&expired);
        self.askers
            .lock()
            .retain(|asker| now.saturating_duration_since(asker.at) < TAKER_FRESH);
        expired
    }

    /// Forget every message and asker of `caller`, whose key was revoked.
    pub fn forget(&self, caller: &Caller) -> Vec<Message> {
        let mut gone = Vec::new();
        self.messages.lock().retain(|message| {
            let keep = message.who.caller != *caller;
            if !keep {
                gone.push(message.clone());
            }
            keep
        });
        self.forget_answers(&gone);
        self.askers.lock().retain(|asker| match &asker.asking {
            Asking::Session(who) => who.caller != *caller,
            Asking::Folder { caller: asker, .. } => asker != caller,
        });
        gone
    }

    /// No answer comes for `gone`: whoever waits for one hears so.
    fn forget_answers(&self, gone: &[Message]) {
        let mut settled = self.settled.lock();
        for message in gone {
            settled.remove(&message.id);
        }
    }
}

/// Whether `asking` asks for `message`.
fn asks_for(asking: &Asking, message: &Message) -> bool {
    match asking {
        Asking::Session(who) => message.who.is_same_session(who),
        Asking::Folder { caller, folder } => {
            message.who.caller == *caller && message.folder.as_deref() == Some(folder.as_str())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistants::sessions::Named;

    fn who(key: &str, id: &str) -> Who {
        Who {
            caller: Caller::Key(key.to_string()),
            named: Named {
                id: Some(id.to_string()),
                ..Named::default()
            },
            connection: None,
        }
    }

    fn queue(outbox: &Outbox, to: &Who, folder: &str, text: &str) -> String {
        outbox
            .queue(
                to,
                AssistantId::ClaudeCode,
                Some(folder.to_string()),
                text.to_string(),
                true,
            )
            .expect("queued")
    }

    /// A plugin takes its own session's messages, once each, oldest first;
    /// another session's stay.
    #[test]
    fn a_plugin_takes_its_own_sessions_messages_once() {
        let outbox = Outbox::default();
        let one = who("k", "s1");
        let two = who("k", "s2");
        let first = queue(&outbox, &one, "/p", "First.");
        let second = queue(&outbox, &one, "/p", "Second.");
        let other = queue(&outbox, &two, "/p", "Other.");
        let taken: Vec<String> = outbox
            .take(&Asking::Session(one.clone()), false)
            .into_iter()
            .map(|message| message.id)
            .collect();
        assert_eq!(taken, [first, second]);
        assert!(outbox.take(&Asking::Session(one), false).is_empty(), "once");
        let theirs = outbox.take(&Asking::Session(two), false);
        assert_eq!(theirs.len(), 1);
        assert_eq!(theirs[0].id, other);
    }

    /// A plugin that asks for a folder takes the messages of its caller's
    /// sessions there, and no other caller's.
    #[test]
    fn a_plugin_takes_its_folders_messages() {
        let outbox = Outbox::default();
        let here = queue(&outbox, &who("k", "s1"), "/here", "Here.");
        queue(&outbox, &who("k", "s2"), "/there", "There.");
        queue(&outbox, &who("other", "s3"), "/here", "Not its key.");
        let taken = outbox.take(
            &Asking::Folder {
                caller: Caller::Key("k".into()),
                folder: "/here".into(),
            },
            false,
        );
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].id, here);
    }

    /// A session takes messages while its plugin keeps asking, and stops
    /// once it has not asked for a while.
    #[test]
    fn a_session_takes_messages_while_its_plugin_asks() {
        let outbox = Outbox::default();
        let one = who("k", "s1");
        let now = Instant::now();
        assert!(!outbox.accepts(&one, Some("/p"), now));
        outbox.take_at(&Asking::Session(one.clone()), false, now);
        assert!(outbox.accepts(&one, Some("/p"), now + Duration::from_secs(5)));
        assert!(!outbox.accepts(&who("k", "s2"), Some("/p"), now));
        assert!(!outbox.accepts(&one, Some("/p"), now + TAKER_FRESH));

        let folder = Asking::Folder {
            caller: Caller::Key("k".into()),
            folder: "/p".into(),
        };
        outbox.take_at(&folder, false, now);
        assert!(outbox.accepts(&who("k", "s9"), Some("/p"), now));
        assert!(!outbox.accepts(&who("k", "s9"), Some("/q"), now));
        assert!(!outbox.accepts(&who("k", "s9"), None, now));
    }

    /// A dictation goes only to a plugin that asks for dictations: one that
    /// does not still takes the session's prompts, and the session takes
    /// dictations only while such a plugin asks.
    #[test]
    fn a_dictation_goes_only_to_a_plugin_that_takes_them() {
        let outbox = Outbox::default();
        let one = who("k", "s1");
        let asking = Asking::Session(one.clone());
        let now = Instant::now();
        let (dictated, _told) = outbox
            .queue_dictation(&one, AssistantId::ClaudeCode, None, "Hello.".into())
            .expect("queued");
        let prompt = queue(&outbox, &one, "/p", "Run it.");

        let old = outbox.take_at(&asking, false, now);
        assert_eq!(
            old.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            [prompt.as_str()]
        );
        assert!(outbox.accepts(&one, None, now));
        assert!(!outbox.takes_dictations(&one, None, now));

        let new = outbox.take_at(&asking, true, now);
        assert_eq!(new.len(), 1);
        assert_eq!(
            (new[0].id.as_str(), new[0].kind),
            (dictated.as_str(), Kind::Dictation)
        );
        assert!(new[0].spoken);
        assert!(outbox.takes_dictations(&one, None, now));
        assert!(!outbox.takes_dictations(&one, None, now + TAKER_FRESH));
    }

    /// Whoever queued a dictation hears how it went; a withdrawn one is
    /// gone, and its plugin's late answer finds nothing.
    #[tokio::test]
    async fn a_dictation_says_how_it_went() {
        let outbox = Outbox::default();
        let one = who("k", "s1");
        let caller = Caller::Key("k".into());
        let (id, told) = outbox
            .queue_dictation(&one, AssistantId::OpenCode, None, "Hello.".into())
            .expect("queued");
        assert!(outbox.settle(&caller, &id, Outcome::Sent).is_some());
        assert_eq!(told.await, Ok(Outcome::Sent));

        let (id, told) = outbox
            .queue_dictation(&one, AssistantId::OpenCode, None, "Again.".into())
            .expect("queued");
        assert_eq!(outbox.withdraw(&id).map(|m| m.text), Some("Again.".into()));
        assert!(told.await.is_err(), "no answer comes");
        assert_eq!(outbox.settle(&caller, &id, Outcome::Sent), None);
    }

    /// A plugin waiting for messages is answered as soon as one is queued,
    /// and with none once its wait is over.
    #[tokio::test(start_paused = true)]
    async fn a_waiting_plugin_is_answered_when_a_message_comes() {
        let outbox = Outbox::default();
        let one = who("k", "s1");
        let asking = Asking::Session(one.clone());
        let started = tokio::time::Instant::now();
        let (taken, ()) = tokio::join!(outbox.take_waiting(&asking, true, INBOX_WAITS), async {
            tokio::time::sleep(Duration::from_millis(30)).await;
            queue(&outbox, &one, "/p", "Now.");
        });
        assert_eq!(taken.len(), 1);
        assert_eq!(started.elapsed(), Duration::from_millis(30));

        let started = tokio::time::Instant::now();
        assert!(
            outbox
                .take_waiting(&asking, true, INBOX_WAITS)
                .await
                .is_empty()
        );
        assert_eq!(started.elapsed(), INBOX_WAITS);
    }

    /// A session has at most ten messages waiting.
    #[test]
    fn a_session_has_at_most_ten_waiting() {
        let outbox = Outbox::default();
        let one = who("k", "s1");
        for n in 0..OUTBOX_LIMIT {
            queue(&outbox, &one, "/p", &format!("{n}"));
        }
        assert_eq!(
            outbox.queue(&one, AssistantId::ClaudeCode, None, "More.".into(), false),
            Err(Full)
        );
        assert!(
            outbox
                .queue(
                    &who("k", "s2"),
                    AssistantId::ClaudeCode,
                    None,
                    "Other.".into(),
                    false
                )
                .is_ok()
        );
    }

    /// The plugin says how a prompt went, once; a message no longer there
    /// is not found.
    #[test]
    fn a_message_is_settled_once() {
        let outbox = Outbox::default();
        let one = who("k", "s1");
        let id = queue(&outbox, &one, "/p", "Hi.");
        let caller = Caller::Key("k".into());
        assert_eq!(
            outbox.settle(&Caller::Key("other".into()), &id, Outcome::Sent),
            None,
            "another caller's"
        );
        let (message, state) = outbox
            .settle(&caller, &id, Outcome::Refused)
            .expect("settled");
        assert_eq!(
            (message.text.as_str(), state),
            ("Hi.", MessageState::Refused)
        );
        assert_eq!(outbox.settle(&caller, &id, Outcome::Sent), None);
    }

    /// A message expires after ten minutes, or once its session is gone,
    /// taken or not.
    #[test]
    fn a_message_expires_in_time_or_with_its_session() {
        let outbox = Outbox::default();
        let one = who("k", "s1");
        let two = who("k", "s2");
        queue(&outbox, &one, "/p", "Old.");
        queue(&outbox, &two, "/p", "Gone.");
        outbox.take(&Asking::Session(one.clone()), false);
        let now = Instant::now();
        let expired = outbox.expire(now, |who| who.is_same_session(&two));
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].text, "Gone.");
        let expired = outbox.expire(now + MESSAGE_EXPIRES, |_| false);
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].text, "Old.");
    }
}
