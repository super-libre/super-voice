// SPDX-License-Identifier: GPL-3.0-only
//! The `assistants` topic: the assistants' sessions, live.
//!
//! One task watches what the daemon holds of the sessions and says what
//! changed: the focus (`focus_changed`), what each session is doing
//! (`session_state`), and anything else the list shows (`assistants_changed`).
//! It looks when something tells it, when speech starts or stops, and once a
//! second for what time alone changes: a claim running out, a plugin that
//! stopped asking for its messages, a session gone quiet. Each time it also
//! clears a target whose session left the list, and expires the messages no
//! plugin took in time, or whose session is gone (`message_state`).
//!
//! A message's other moves are said where they happen: queued by
//! `POST /assistants/messages` or a dictation to the target, delivered or
//! refused by its plugin.
//!
//! Contract: `docs/protocol/endpoints/v1/events.md`.

use crate::daemon::assistant_handlers::{Live, Owner};
use crate::daemon::events::{AssistantsEvent, SessionState};
use crate::daemon::types::SuperSTTDaemon;
use std::sync::Arc;
use std::time::{Duration, Instant};
use super_engine_daemon::auth::Auth;
use super_voice_shared::models::assistants::{AssistantFocus, AssistantSession, MessageState};
use tokio::sync::broadcast;

/// How often the watcher looks with nothing telling it to.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// Start the watcher on `handle`, until `shutdown`. `auth` says whose each
/// key is.
pub(crate) fn spawn(
    handle: &tokio::runtime::Handle,
    daemon: Arc<SuperSTTDaemon>,
    auth: Auth,
    mut shutdown: broadcast::Receiver<()>,
) {
    handle.spawn(async move {
        let (mut speech, _) = daemon.events.subscribe_speech();
        let mut hearing_speech = true;
        let mut tick = tokio::time::interval(LOOK_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last: Option<Live> = None;
        loop {
            tokio::select! {
                _ = shutdown.recv() => return,
                () = daemon.assistants.sessions.changed.notified() => {}
                heard = speech.recv(), if hearing_speech => {
                    if matches!(heard, Err(broadcast::error::RecvError::Closed)) {
                        hearing_speech = false;
                    }
                }
                _ = tick.tick() => {}
            }
            let now = tend(&daemon, &auth);
            if let Some(before) = &last {
                for event in changes(before, &now) {
                    daemon.events.publish_assistants(event);
                }
            }
            last = Some(now);
        }
    });
}

/// Clear a target whose session left the list, expire the messages that
/// waited too long or lost their session, and read what the sessions are
/// doing now.
fn tend(daemon: &SuperSTTDaemon, auth: &Auth) -> Live {
    let assistants = &daemon.assistants;
    let sessions = &assistants.sessions;
    let is_gone = |who: &crate::assistants::sessions::Who| {
        sessions
            .listed(&who.caller, who.named.id.as_deref())
            .is_none()
    };
    if assistants.clear_target_if(|target| is_gone(&target.who)) {
        log::info!("The target of the user's dictations left the list, so none is picked now");
    }
    // A dictation is no client's message: whoever queued it hears it went.
    let expired = assistants.outbox.expire(Instant::now(), is_gone);
    for message in expired
        .into_iter()
        .filter(|message| message.kind == crate::assistants::outbox::Kind::Prompt)
    {
        log::info!("Message {} expired: no plugin sent it", message.id);
        daemon
            .events
            .publish_assistants(AssistantsEvent::MessageState {
                id: message.id,
                session: Owner::Assistant(message.assistant).name(message.who.named.id),
                state: MessageState::Expired,
            });
    }
    daemon.live_sessions(&auth.assistant_keys())
}

/// The events that say how `after` differs from `before`.
pub(crate) fn changes(before: &Live, after: &Live) -> Vec<AssistantsEvent> {
    let mut events = Vec::new();
    if focus_key(before.focus.as_ref()) != focus_key(after.focus.as_ref()) {
        events.push(AssistantsEvent::FocusChanged {
            focus: after.focus.clone(),
        });
    }
    let key = |(owner, session): &(Owner, AssistantSession)| (owner.clone(), session.id.clone());
    let mut listed_changed = before.sessions.len() != after.sessions.len();
    for now in &after.sessions {
        let Some(then) = before.sessions.iter().find(|then| key(then) == key(now)) else {
            listed_changed = true;
            continue;
        };
        let (owner, session) = now;
        if state_of(&then.1) != state_of(session) {
            events.push(AssistantsEvent::SessionState {
                session: owner.name(session.id.clone()),
                state: state_of(session),
            });
        }
        if shown(&then.1) != shown(session) {
            listed_changed = true;
        }
    }
    if listed_changed {
        events.push(AssistantsEvent::AssistantsChanged);
    }
    events
}

/// Who holds the focus and how: a claim that moves `until` alone, as each
/// key the user types does, is the same focus.
fn focus_key(focus: Option<&AssistantFocus>) -> Option<(String, Option<&str>, String)> {
    focus.map(|focus| {
        (
            focus.assistant.to_string(),
            focus.session.as_deref(),
            focus.by.to_string(),
        )
    })
}

/// What `session_state` says of a session.
fn state_of(session: &AssistantSession) -> SessionState {
    SessionState {
        speaking: session.speaking,
        utterance_id: session.utterance_id.clone(),
        listening: session.listening,
        dictating: session.dictating,
        muted: session.muted,
    }
}

/// What else the list shows of a session, which `assistants_changed` says
/// moved. Not when it was last used: that moves with every exchange.
fn shown(
    session: &AssistantSession,
) -> (
    &Option<String>,
    &Option<String>,
    &Option<String>,
    usize,
    bool,
) {
    (
        &session.folder,
        &session.name,
        &session.plugin_version,
        session.agents,
        session.accepts_messages,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use super_voice_shared::models::assistants::{AssistantId, FocusBy};

    fn session(id: &str) -> (Owner, AssistantSession) {
        (
            Owner::Assistant(AssistantId::ClaudeCode),
            AssistantSession {
                id: Some(id.to_string()),
                folder: Some("/p".into()),
                name: None,
                agents: 0,
                speaking: false,
                utterance_id: None,
                listening: false,
                dictating: false,
                muted: false,
                accepts_messages: false,
                started_at: "2026-12-09T09:00:00Z".into(),
                last_used_at: None,
                plugin_version: None,
            },
        )
    }

    fn focus(session: &str, by: FocusBy, until: Option<&str>) -> Option<AssistantFocus> {
        Some(AssistantFocus {
            assistant: AssistantId::ClaudeCode,
            session: Some(session.into()),
            by,
            until: until.map(str::to_string),
        })
    }

    /// Nothing changed, nothing said; a claim that only moves its end is
    /// the same focus, and a new session or `by` is not.
    #[test]
    fn the_focus_is_said_when_who_holds_it_changes() {
        let before = Live {
            focus: focus("s1", FocusBy::Claim, Some("2026-12-09T09:00:10Z")),
            sessions: vec![session("s1")],
        };
        assert_eq!(changes(&before, &before), []);
        let later = Live {
            focus: focus("s1", FocusBy::Claim, Some("2026-12-09T09:00:11Z")),
            ..before.clone()
        };
        assert_eq!(changes(&before, &later), []);
        let pinned = Live {
            focus: focus("s1", FocusBy::Pin, None),
            ..before.clone()
        };
        assert_eq!(
            changes(&before, &pinned),
            [AssistantsEvent::FocusChanged {
                focus: pinned.focus.clone()
            }]
        );
        let none = Live {
            focus: None,
            ..before.clone()
        };
        assert_eq!(
            changes(&before, &none),
            [AssistantsEvent::FocusChanged { focus: None }]
        );
    }

    /// A session that starts speaking says so, with its utterance; one that
    /// came or begins taking messages makes the list change.
    #[test]
    fn a_sessions_state_and_the_list_are_said_apart() {
        let before = Live {
            focus: None,
            sessions: vec![session("s1")],
        };
        let mut speaking = session("s1");
        speaking.1.speaking = true;
        speaking.1.utterance_id = Some("utt_1".into());
        let after = Live {
            focus: None,
            sessions: vec![speaking],
        };
        assert_eq!(
            changes(&before, &after),
            [AssistantsEvent::SessionState {
                session: Owner::Assistant(AssistantId::ClaudeCode).name(Some("s1".into())),
                state: SessionState {
                    speaking: true,
                    utterance_id: Some("utt_1".into()),
                    listening: false,
                    dictating: false,
                    muted: false,
                },
            }]
        );

        let mut taking = session("s1");
        taking.1.accepts_messages = true;
        let after = Live {
            focus: None,
            sessions: vec![taking],
        };
        assert_eq!(
            changes(&before, &after),
            [AssistantsEvent::AssistantsChanged]
        );
        let more = Live {
            focus: None,
            sessions: vec![session("s1"), session("s2")],
        };
        assert_eq!(
            changes(&before, &more),
            [AssistantsEvent::AssistantsChanged]
        );
        assert_eq!(
            changes(&more, &before),
            [AssistantsEvent::AssistantsChanged]
        );
        let mut used = session("s1");
        used.1.last_used_at = Some("2026-12-09T09:01:00Z".into());
        let after = Live {
            focus: None,
            sessions: vec![used],
        };
        assert_eq!(changes(&before, &after), [], "a use is not a change");
    }
}
