// SPDX-License-Identifier: GPL-3.0-only
//! The messages waiting for the assistants' sessions: what a client asked to
//! send one with `POST /v1/assistants/messages`, and the dictations that go
//! to the session the user picked as the target.
//!
//! Super Voice cannot reach into an assistant. Its plugin takes the messages
//! instead, with the `session` tool's `inbox` event, sends each as a prompt,
//! and says how that went with its `delivered` event. Claude Code's plugin
//! asks for its own session's on each check-in; `OpenCode`'s server part asks
//! for every session in its folder, as it can send a prompt to any of them.
//! A session takes messages while its plugin keeps asking
//! ([`TAKER_FRESH`]): those are the sessions a client may send to.
//!
//! A message is handed out once: a plugin that took it and then went away
//! never says, and it expires. The outbox lives in memory, so a restart
//! drops every message.

use super::calls::Caller;
use super::sessions::Who;
use parking_lot::Mutex;
use std::time::{Duration, Instant};
use super_voice_shared::models::assistants::{AssistantId, MessageState};

/// How many messages may wait for one session.
pub const OUTBOX_LIMIT: usize = 10;

/// How long a message may wait for its plugin to take it and say how its
/// prompt went.
pub const MESSAGE_EXPIRES: Duration = Duration::from_mins(10);

/// How long a session counts as taking messages after its plugin last
/// asked for them. Claude Code's plugin asks every 5 seconds and `OpenCode`'s
/// every 3: this is three of the slower one's, so one slow check-in does
/// not drop it.
pub const TAKER_FRESH: Duration = Duration::from_secs(15);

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
    /// The prompt.
    pub text: String,
    /// Whether it counts as said aloud: its reply is read aloud.
    pub spoken: bool,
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

/// The outbox could not take another message for the session.
#[derive(Debug, PartialEq, Eq)]
pub struct Full;

/// How a plugin's prompt went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The assistant took the prompt.
    Sent,
    /// The assistant would not take it.
    Refused,
}

/// Every message waiting, and who asked for them last.
#[derive(Default)]
pub struct Outbox {
    messages: Mutex<Vec<Message>>,
    askers: Mutex<Vec<(Asking, Instant)>>,
}

impl Outbox {
    /// Queue `text` for `who`'s session, which works in `folder`: its id.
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
            queued_at: Instant::now(),
            taken: false,
        });
        Ok(id)
    }

    /// The messages `asking` asks for that no plugin took yet, oldest
    /// first, now taken. Its sessions take messages from now
    /// ([`Self::accepts`]).
    pub fn take(&self, asking: &Asking) -> Vec<Message> {
        self.take_at(asking, Instant::now())
    }

    fn take_at(&self, asking: &Asking, now: Instant) -> Vec<Message> {
        {
            let mut askers = self.askers.lock();
            askers.retain(|(asker, _)| asker != asking);
            askers.push((asking.clone(), now));
        }
        let mut messages = self.messages.lock();
        messages
            .iter_mut()
            .filter(|message| !message.taken && asks_for(asking, message))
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
        let state = match outcome {
            Outcome::Sent => MessageState::Delivered,
            Outcome::Refused => MessageState::Refused,
        };
        Some((message, state))
    }

    /// Whether `who`'s session, working in `folder`, takes messages at
    /// `now`: its plugin asked for them within [`TAKER_FRESH`].
    #[must_use]
    pub fn accepts(&self, who: &Who, folder: Option<&str>, now: Instant) -> bool {
        self.askers.lock().iter().any(|(asking, at)| {
            now.saturating_duration_since(*at) < TAKER_FRESH
                && match asking {
                    Asking::Session(asker) => asker.is_same_session(who),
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
        self.askers
            .lock()
            .retain(|(_, at)| now.saturating_duration_since(*at) < TAKER_FRESH);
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
        self.askers.lock().retain(|(asking, _)| match asking {
            Asking::Session(who) => who.caller != *caller,
            Asking::Folder { caller: asker, .. } => asker != caller,
        });
        gone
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
            .take(&Asking::Session(one.clone()))
            .into_iter()
            .map(|message| message.id)
            .collect();
        assert_eq!(taken, [first, second]);
        assert!(outbox.take(&Asking::Session(one)).is_empty(), "once");
        let theirs = outbox.take(&Asking::Session(two));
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
        let taken = outbox.take(&Asking::Folder {
            caller: Caller::Key("k".into()),
            folder: "/here".into(),
        });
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
        outbox.take_at(&Asking::Session(one.clone()), now);
        assert!(outbox.accepts(&one, Some("/p"), now + Duration::from_secs(5)));
        assert!(!outbox.accepts(&who("k", "s2"), Some("/p"), now));
        assert!(!outbox.accepts(&one, Some("/p"), now + TAKER_FRESH));

        let folder = Asking::Folder {
            caller: Caller::Key("k".into()),
            folder: "/p".into(),
        };
        outbox.take_at(&folder, now);
        assert!(outbox.accepts(&who("k", "s9"), Some("/p"), now));
        assert!(!outbox.accepts(&who("k", "s9"), Some("/q"), now));
        assert!(!outbox.accepts(&who("k", "s9"), None, now));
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
        outbox.take(&Asking::Session(one.clone()));
        let now = Instant::now();
        let expired = outbox.expire(now, |who| who.is_same_session(&two));
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].text, "Gone.");
        let expired = outbox.expire(now + MESSAGE_EXPIRES, |_| false);
        assert_eq!(expired.len(), 1);
        assert_eq!(expired[0].text, "Old.");
    }
}
