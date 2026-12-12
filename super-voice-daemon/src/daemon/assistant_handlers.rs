// SPDX-License-Identifier: GPL-3.0-only
//! `/assistants`' work: connecting and disconnecting an assistant, updating
//! its plugin, its switches, and the keys made by hand. What the assistants are and how
//! Super Voice gets into their configs and installs their plugins is
//! [`crate::assistants`].

use crate::assistants::calls::Caller;
use crate::assistants::focus::FOCUS_HOLDS;
use crate::assistants::outbox::{Outbox, Outcome};
use crate::assistants::plugin_versions::{self, Stamp};
use crate::assistants::sessions::{Named, SessionView, Who};
use crate::assistants::{self, Error, KEY_SCOPES, MCP_PATH, Target};
use crate::daemon::events::{AssistantsEvent, SessionName};
use crate::daemon::types::SuperSTTDaemon;
use chrono::SecondsFormat;
use log::{info, warn};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use super_engine_daemon::auth::{AssistantKey, Auth};
use super_voice_shared::models::assistants::{
    Assistant, AssistantFocus, AssistantId, AssistantList, AssistantPlugin, AssistantSession,
    AssistantState, CustomKey, FocusBy, MessageState, NewKey, QueuedMessage, SessionRef,
};

/// How long a dictation an assistant session claimed waits for the
/// session's plugin to put it in the prompt box, before it is typed instead.
/// The plugin waits for it with an `inbox` call of its own, so it has it
/// within milliseconds of the take's end, and putting it in the box and
/// saying so takes tens more. This leaves room for a busy assistant. It is
/// all the user waits when the plugin is gone without a word, as an
/// assistant that quit a moment ago: nothing is lost, it comes later.
pub const PROMPT_BOX_WAIT: Duration = Duration::from_millis(1500);

/// A change to an assistant's switches: each `None` is left as it is.
#[derive(Debug, Default, Clone, Copy)]
pub struct AssistantSwitches {
    /// Whether Super Voice says aloud when it needs the user.
    pub announce_when_needed: Option<bool>,
    /// Whether its `listen` calls are heard with the context they bring.
    pub conversation_context: Option<bool>,
    /// Whether its plugin shows Talk above the prompt.
    pub show_talk: Option<bool>,
    /// Whether its plugin sends a prompt dictated into it by itself.
    pub autosend_dictated_prompts: Option<bool>,
    /// Whether its sessions speak aloud.
    pub speaks_aloud: Option<bool>,
}

impl AssistantSwitches {
    /// Whether it changes nothing.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.announce_when_needed.is_none()
            && self.conversation_context.is_none()
            && self.show_talk.is_none()
            && self.autosend_dictated_prompts.is_none()
            && self.speaks_aloud.is_none()
    }
}

/// Whose a session is: an assistant's, or a key made by hand's, by its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Owner {
    Assistant(AssistantId),
    CustomKey(String),
}

impl Owner {
    /// Whose `key` is.
    fn of(key: &AssistantKey) -> Self {
        key.name
            .parse::<AssistantId>()
            .map_or_else(|_| Self::CustomKey(key.id.clone()), Self::Assistant)
    }

    /// Session `id` of this owner, as the `assistants` topic names it.
    pub(crate) fn name(&self, id: Option<String>) -> SessionName {
        match self {
            Self::Assistant(assistant) => SessionName {
                assistant: Some(*assistant),
                custom_key: None,
                session: id,
            },
            Self::CustomKey(key) => SessionName {
                assistant: None,
                custom_key: Some(key.clone()),
                session: id,
            },
        }
    }
}

/// What the daemon holds in memory of the sessions, as the list shows it:
/// the focus, and each session with whose it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Live {
    pub(crate) focus: Option<AssistantFocus>,
    pub(crate) sessions: Vec<(Owner, AssistantSession)>,
}

/// The session `view` names, as calls name theirs.
fn who_of(view: &SessionView) -> Who {
    Who {
        caller: view.caller.clone(),
        named: Named {
            id: view.id.clone(),
            ..Named::default()
        },
        connection: None,
    }
}

/// What `listed` reads besides the session itself.
struct ListContext<'a> {
    /// The utterance now playing.
    playing: Option<&'a str>,
    /// The session a shortcut dictation records for.
    dictating: Option<&'a Who>,
    outbox: &'a Outbox,
    now: Instant,
}

/// The key the daemon made for `id`, if it holds one. It names an
/// assistant's key by the assistant's wire id.
fn key_of(keys: &[AssistantKey], id: AssistantId) -> Option<&AssistantKey> {
    keys.iter().find(|key| key.name == id.as_wire_str())
}

/// Whether `name` is an assistant's, whose key the daemon names itself.
fn is_assistant_name(name: &str) -> bool {
    name.parse::<AssistantId>().is_ok()
}

fn key_scopes() -> Vec<String> {
    KEY_SCOPES
        .iter()
        .map(|scope| (*scope).to_string())
        .collect()
}

/// The assistant key `key_id` was made for, or `None` for a key made by hand.
#[must_use]
pub(crate) fn key_assistant(auth: &Auth, key_id: &str) -> Option<AssistantId> {
    auth.assistant_keys()
        .into_iter()
        .find(|key| key.id == key_id)
        .and_then(|key| key.name.parse::<AssistantId>().ok())
}

/// Whether the daemon's environment names another place for `id`'s plugin
/// than its own: then it is never out of date.
fn plugin_elsewhere(id: AssistantId) -> bool {
    id == AssistantId::ClaudeCode && assistants::claude_marketplace_from_env().is_some()
}

/// A session as the list shows it.
fn listed(session: &SessionView, context: &ListContext<'_>) -> AssistantSession {
    let who = who_of(session);
    let speaking = session.utterance.is_some() && session.utterance.as_deref() == context.playing;
    AssistantSession {
        id: session.id.clone(),
        folder: session.folder.clone(),
        name: session.name.clone(),
        agents: session.agents,
        speaking,
        utterance_id: session.utterance.clone().filter(|_| speaking),
        listening: session.listening,
        dictating: context
            .dictating
            .is_some_and(|dictating| dictating.is_same_session(&who)),
        muted: session.muted,
        accepts_messages: context
            .outbox
            .accepts(&who, session.folder.as_deref(), context.now),
        started_at: session
            .started_at
            .to_rfc3339_opts(SecondsFormat::Secs, true),
        last_used_at: session
            .last_used_at
            .map(|at| at.to_rfc3339_opts(SecondsFormat::Secs, true)),
        plugin_version: session.plugin_version.clone(),
    }
}

impl SuperSTTDaemon {
    /// Where an MCP client reaches Super Voice: the MCP server on the
    /// daemon's TCP listener.
    pub async fn mcp_address(&self) -> String {
        let port = self.config.read().await.http.tcp.port;
        format!("http://127.0.0.1:{port}{MCP_PATH}")
    }

    /// Every assistant and where it stands, every key made by hand, and the
    /// address.
    pub async fn list_assistants(&self, auth: &Auth) -> AssistantList {
        let keys = auth.assistant_keys();
        let has_key: Vec<(AssistantId, bool)> = AssistantId::ALL
            .iter()
            .map(|id| (*id, key_of(&keys, *id).is_some()))
            .collect();
        // Reading the configs and looking for the programs is file I/O. A
        // connected one's program and plugin files too, for its plugin.
        let states = tokio::task::spawn_blocking(move || {
            has_key
                .into_iter()
                .map(|(id, has_key)| {
                    let state = assistants::state(id, has_key);
                    let plugin = (state == AssistantState::Connected)
                        .then(|| (assistants::find_program(id), plugin_versions::stamp(id)));
                    (id, state, plugin)
                })
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_else(|e| {
            warn!("Could not look for the assistants: {e}");
            Vec::new()
        });
        let live = self.live_sessions(&keys);
        let sessions_of = |key: Option<&AssistantKey>| -> Vec<AssistantSession> {
            let Some(key) = key else {
                return Vec::new();
            };
            let owner = Owner::of(key);
            live.sessions
                .iter()
                .filter(|(whose, _)| *whose == owner)
                .map(|(_, session)| session.clone())
                .collect()
        };
        let config = self.config.read().await;
        let assistants = states
            .into_iter()
            .map(|(id, state, plugin)| Assistant {
                id,
                state,
                plugin: plugin.and_then(|(program, stamp)| self.plugin_known(id, program, stamp)),
                announce_when_needed: config.assistants.announces_when_needed(id),
                conversation_context: config.assistants.uses_conversation_context(id),
                show_talk: config.assistants.shows_talk(id),
                autosend_dictated_prompts: config.assistants.autosends_dictated_prompts(id),
                speaks_aloud: config.assistants.speaks_aloud(id),
                sessions: sessions_of(key_of(&keys, id)),
            })
            .collect();
        let muted = config.assistants.muted;
        drop(config);
        let custom_keys = keys
            .iter()
            .filter(|key| !is_assistant_name(&key.name))
            .map(|key| CustomKey {
                id: key.id.clone(),
                name: key.name.clone(),
                created_at: key.created_at.to_rfc3339_opts(SecondsFormat::Secs, true),
                sessions: sessions_of(Some(key)),
            })
            .collect();
        AssistantList {
            assistants,
            custom_keys,
            address: self.mcp_address().await,
            focus: live.focus,
            muted,
        }
    }

    /// The sessions of `keys`, the keys the daemon holds, as the list shows
    /// them, and the focus: what the `assistants` topic follows.
    pub(crate) fn live_sessions(&self, keys: &[AssistantKey]) -> Live {
        let assistants = &self.assistants;
        let playing = self.tts.speech.current();
        let dictating = assistants.dictating();
        let context = ListContext {
            playing: playing.as_deref(),
            dictating: dictating.as_ref(),
            outbox: &assistants.outbox,
            now: Instant::now(),
        };
        let views = assistants.sessions.list();
        let mut sessions = Vec::new();
        for key in keys {
            let caller = Caller::Key(key.id.clone());
            let owner = Owner::of(key);
            sessions.extend(
                views
                    .iter()
                    .filter(|view| view.caller == caller)
                    .map(|view| (owner.clone(), listed(view, &context))),
            );
        }
        Live {
            focus: self.focus_now(),
            sessions,
        }
    }

    /// The session a shortcut dictation goes to now: the target, or else
    /// the session whose claim holds.
    fn focus_now(&self) -> Option<AssistantFocus> {
        let assistants = &self.assistants;
        if let Some(target) = assistants.target() {
            return Some(AssistantFocus {
                assistant: target.assistant,
                session: target.who.named.id,
                by: FocusBy::Pin,
                until: None,
            });
        }
        let now = Instant::now();
        let (claim, at) = assistants.focus.current_since(now)?;
        let left = (at + FOCUS_HOLDS).saturating_duration_since(now);
        let until = chrono::Utc::now() + chrono::Duration::from_std(left).unwrap_or_default();
        Some(AssistantFocus {
            assistant: claim.assistant?,
            session: claim.who.named.id,
            by: FocusBy::Claim,
            until: Some(until.to_rfc3339_opts(SecondsFormat::Secs, true)),
        })
    }

    /// The session `which` names, while it is listed: who it is, and how
    /// the list shows it.
    ///
    /// # Errors
    ///
    /// [`Error::NotConnected`] when its assistant has no key, and
    /// [`Error::UnknownSession`] when it has no such session listed.
    fn find_session(&self, auth: &Auth, which: &SessionRef) -> Result<(Who, SessionView), Error> {
        let keys = auth.assistant_keys();
        let key = key_of(&keys, which.assistant).ok_or(Error::NotConnected)?;
        let caller = Caller::Key(key.id.clone());
        let view = self
            .assistants
            .sessions
            .listed(&caller, which.session.as_deref())
            .ok_or(Error::UnknownSession)?;
        Ok((who_of(&view), view))
    }

    /// Whether `who`'s session, shown as `view`, takes messages now.
    fn takes_messages(&self, who: &Who, view: &SessionView) -> bool {
        self.assistants
            .outbox
            .accepts(who, view.folder.as_deref(), Instant::now())
    }

    /// Pick the session `which` names as the target: a dictation started
    /// with Super Voice's shortcut goes to it as a spoken prompt, and is not
    /// typed. It holds until cleared, until the session ends or leaves the
    /// list, or until the daemon restarts.
    ///
    /// # Errors
    ///
    /// As [`Self::find_session`], and [`Error::CannotTakeMessages`] when
    /// the session does not take messages now.
    pub async fn pick_target(
        &self,
        auth: &Auth,
        which: &SessionRef,
    ) -> Result<AssistantList, Error> {
        let (who, view) = self.find_session(auth, which)?;
        if !self.takes_messages(&who, &view) {
            return Err(Error::CannotTakeMessages);
        }
        info!(
            "The user picked {} as the target of their dictations",
            crate::daemon::take_context::session_name(
                &self.assistants.sessions,
                &who,
                Some(which.assistant)
            )
        );
        self.assistants.set_target(Some(Target {
            who,
            assistant: which.assistant,
        }));
        Ok(self.list_assistants(auth).await)
    }

    /// Clear the target: dictations go where the user types again.
    pub async fn clear_target(&self, auth: &Auth) -> AssistantList {
        if self.assistants.target().is_some() {
            info!("The user cleared the target of their dictations");
        }
        self.assistants.set_target(None);
        self.list_assistants(auth).await
    }

    /// Mute or unmute the session `which` names. Muting stops its speech at
    /// once.
    ///
    /// # Errors
    ///
    /// As [`Self::find_session`].
    pub async fn mute_session(
        &self,
        auth: &Auth,
        which: &SessionRef,
        muted: bool,
    ) -> Result<AssistantList, Error> {
        let (who, _) = self.find_session(auth, which)?;
        self.assistants.sessions.set_muted(&who, muted);
        if muted && self.silence_session(&who).await {
            info!("Stopped the speech of a session the user muted");
        }
        Ok(self.list_assistants(auth).await)
    }

    /// Send `text` to the session `which` names, as a prompt its plugin
    /// sends the assistant: said aloud when `spoken`, so its reply is read
    /// aloud.
    ///
    /// # Errors
    ///
    /// [`Error::TextRequired`] for blank text, as [`Self::find_session`],
    /// [`Error::CannotTakeMessages`] when the session does not take
    /// messages now, and [`Error::OutboxFull`] when it has as many waiting
    /// as it may.
    pub fn send_message(
        &self,
        auth: &Auth,
        which: &SessionRef,
        text: &str,
        spoken: bool,
    ) -> Result<QueuedMessage, Error> {
        let text = text.trim();
        if text.is_empty() {
            return Err(Error::TextRequired);
        }
        let (who, view) = self.find_session(auth, which)?;
        if !self.takes_messages(&who, &view) {
            return Err(Error::CannotTakeMessages);
        }
        let id = self.queue_message(&who, which.assistant, view.folder, text, spoken)?;
        Ok(QueuedMessage {
            id,
            state: MessageState::Queued,
        })
    }

    /// Queue `text` for `who`'s session of `assistant`, which works in
    /// `folder`, and say so on the `assistants` topic: its id.
    ///
    /// # Errors
    ///
    /// [`Error::OutboxFull`] when the session has as many waiting as it may.
    pub(crate) fn queue_message(
        &self,
        who: &Who,
        assistant: AssistantId,
        folder: Option<String>,
        text: &str,
        spoken: bool,
    ) -> Result<String, Error> {
        let id = self
            .assistants
            .outbox
            .queue(who, assistant, folder, text.to_string(), spoken)
            .map_err(|_| Error::OutboxFull)?;
        info!(
            "Queued message {id} for {}{}",
            crate::daemon::take_context::session_name(
                &self.assistants.sessions,
                who,
                Some(assistant)
            ),
            if spoken { ", as spoken" } else { "" }
        );
        self.events
            .publish_assistants(AssistantsEvent::MessageState {
                id: id.clone(),
                session: Owner::Assistant(assistant).name(who.named.id.clone()),
                state: MessageState::Queued,
            });
        Ok(id)
    }

    /// Have the plugin of `who`'s session, of `assistant`, put `text`, a
    /// dictation the session claimed, in its prompt box rather than have it
    /// typed: whether it did. Not when the plugin does not take dictations,
    /// as one from before Super Voice delivered them, or another
    /// assistant's, nor when it does not say it put them there within
    /// [`PROMPT_BOX_WAIT`]: then the dictation is taken back, to be typed.
    pub(crate) async fn put_in_prompt_box(
        &self,
        who: &Who,
        assistant: Option<AssistantId>,
        text: &str,
    ) -> bool {
        let assistants = &self.assistants;
        let session =
            crate::daemon::take_context::session_name(&assistants.sessions, who, assistant);
        let folder = assistants
            .sessions
            .listed(&who.caller, who.named.id.as_deref())
            .and_then(|view| view.folder)
            .or_else(|| who.named.folder.clone());
        let takes = assistants
            .outbox
            .takes_dictations(who, folder.as_deref(), Instant::now());
        let Some(assistant) = assistant.filter(|_| takes) else {
            info!("Typing this dictation: the plugin of {session} does not take dictations");
            return false;
        };
        let Ok((id, told)) =
            assistants
                .outbox
                .queue_dictation(who, assistant, folder, text.to_string())
        else {
            info!("Typing this dictation: {session} has as many messages waiting as it may");
            return false;
        };
        let queued = Instant::now();
        match tokio::time::timeout(PROMPT_BOX_WAIT, told).await {
            Ok(Ok(Outcome::Sent)) => {
                info!(
                    "Put this dictation in the prompt box of {session}, in {} ms",
                    queued.elapsed().as_millis()
                );
                true
            }
            Ok(Ok(Outcome::Refused)) => {
                info!(
                    "Typing this dictation: the plugin of {session} could not put it in the prompt box"
                );
                false
            }
            Ok(Err(_)) => {
                info!(
                    "Typing this dictation: its message to {session} went before it was delivered"
                );
                false
            }
            Err(_) => {
                let handed_out = assistants
                    .outbox
                    .withdraw(&id)
                    .is_some_and(|message| message.taken);
                info!(
                    "Typing this dictation: the plugin of {session} {} within {} ms",
                    if handed_out {
                        "took it, and did not say it was in the prompt box"
                    } else {
                        "did not take it"
                    },
                    PROMPT_BOX_WAIT.as_millis()
                );
                false
            }
        }
    }

    /// Stop the speech of every session, of every assistant and every key
    /// made by hand, that still plays or is on its way. How many had any.
    pub(crate) async fn silence_every_session(&self) -> usize {
        let mut silenced = 0;
        let assistants = self.assistants.sessions.list();
        for view in assistants
            .iter()
            .filter(|view| matches!(view.caller, Caller::Key(_)))
        {
            if self.silence_session(&who_of(view)).await {
                silenced += 1;
            }
        }
        silenced
    }

    /// Stop `who`'s own speech, if it still plays or is on its way. Another
    /// session's is left alone. Whether there was any.
    pub(crate) async fn silence_session(&self, who: &Who) -> bool {
        let sessions = &self.assistants.sessions;
        // Each stop is counted before the speech ends, so a speech of the
        // session's waiting its turn sees why it ended.
        let making = sessions.speaking(who);
        if let Some(task) = &making {
            sessions.speech_stopped(who);
            task.abort();
        }
        // Held until a recording ends counts too: it is dropped from the
        // line, and only what plays is silenced.
        let playing = sessions.utterance(who).filter(|utterance| {
            self.tts.speech.current().as_deref() == Some(utterance)
                || self.tts.held.contains(utterance)
        });
        if let Some(utterance) = &playing {
            sessions.speech_stopped(who);
            if !self.tts.held.withdraw(utterance) {
                let _ = self.tts.stop_speaking().await;
            }
        }
        making.is_some() || playing.is_some()
    }

    /// What the daemon last read of connected assistant `id`'s plugin, its
    /// files now at `stamp`; a read starts with `program` when there is
    /// none yet, or they changed. `None` until the first read answers.
    fn plugin_known(
        &self,
        id: AssistantId,
        program: Option<PathBuf>,
        stamp: Stamp,
    ) -> Option<AssistantPlugin> {
        let installed = self.assistants.plugin_versions.known(id, program, stamp)?;
        Some(plugin_versions::plugin_of(&installed, plugin_elsewhere(id)))
    }

    /// Read `id`'s plugin again now, after a connect or an update, so the
    /// list that answers it says the new one.
    async fn reread_plugin(&self, id: AssistantId) {
        let program = tokio::task::spawn_blocking(move || assistants::find_program(id))
            .await
            .ok()
            .flatten();
        self.assistants.plugin_versions.refresh(id, program).await;
    }

    /// Update connected assistant `id`'s plugin: write and install this
    /// release's again, as connecting does, with the key it has. Its key,
    /// its entry and its switches stay. A Claude Code plugin installed from
    /// GitHub, as releases before this one did, moves to the daemon's own
    /// copy.
    ///
    /// # Errors
    ///
    /// [`Error::NotConnected`] when it is not connected, [`Error::NotFound`]
    /// when Claude Code's program is gone, and [`Error::Plugin`] when the
    /// files cannot be written or a command fails or runs too long: the
    /// plugin it had stays, as far as the assistant kept it.
    pub async fn update_assistant_plugin(
        &self,
        auth: &Auth,
        id: AssistantId,
    ) -> Result<AssistantList, Error> {
        let _changing = self.assistants.changing().await;
        let keys = auth.assistant_keys();
        let secret = key_of(&keys, id).and_then(|key| auth.assistant_key_secret(&key.id));
        let connected = tokio::task::spawn_blocking(move || assistants::has_entry(id))
            .await
            .unwrap_or(false);
        let Some(secret) = secret.filter(|_| connected) else {
            return Err(Error::NotConnected);
        };
        let program = tokio::task::spawn_blocking(move || assistants::find_program(id))
            .await
            .ok()
            .flatten();
        let url = self.mcp_address().await;
        info!("Updating {}'s plugin", id.display_name());
        let updated = assistants::install_plugin(id, program.as_deref(), &url, &secret).await;
        self.reread_plugin(id).await;
        updated?;
        Ok(self.list_assistants(auth).await)
    }

    /// Connect assistant `id`: make it a key, or use the one it has, and
    /// write Super Voice into its config. Connecting one that is connected
    /// already writes its entry again, which changes nothing.
    ///
    /// # Errors
    ///
    /// See [`Error`]. When the rest fails, a key made for this connect is
    /// revoked again, and the entry naming it taken back out: an entry left
    /// behind would have the assistant ask for a key it no longer has.
    pub async fn connect_assistant(
        &self,
        auth: &Auth,
        id: AssistantId,
    ) -> Result<AssistantList, Error> {
        let _changing = self.assistants.changing().await;
        let found = tokio::task::spawn_blocking(move || assistants::is_found(id))
            .await
            .unwrap_or(false);
        if !found {
            return Err(Error::NotFound);
        }
        let keys = auth.assistant_keys();
        let held = key_of(&keys, id)
            .and_then(|key| Some((key.id.clone(), auth.assistant_key_secret(&key.id)?)));
        let (key_id, secret, minted) = if let Some((key_id, secret)) = held {
            (key_id, secret, false)
        } else {
            let (secret, key) = auth
                .mint_assistant_key(id.as_wire_str(), &key_scopes())
                .await
                .map_err(|e| Error::Key(e.to_string()))?;
            info!("Made a key for {}: {}", id.display_name(), key.id);
            (key.id, secret, true)
        };
        if let Err(e) = self.write_assistant_entry(id, &secret).await {
            if minted {
                self.remove_assistant_entry(id).await;
                // What went wrong first is the answer; a key that cannot be
                // revoked as well is logged.
                if let Err(revoking) = self.revoke_keys(auth, &[key_id]).await {
                    warn!("{revoking:?}");
                }
            }
            return Err(e);
        }
        self.reread_plugin(id).await;
        Ok(self.list_assistants(auth).await)
    }

    /// Put Super Voice in the config of `id`, with `secret`, its key, and its
    /// plugin in the assistant. Claude Code's plugin is its entry, and has
    /// the key as an option. Another's is installed with its program, so one
    /// found only by its config gets the entry alone.
    async fn write_assistant_entry(&self, id: AssistantId, secret: &str) -> Result<(), Error> {
        let program = tokio::task::spawn_blocking(move || assistants::find_program(id))
            .await
            .ok()
            .flatten();
        let url = self.mcp_address().await;
        if id != AssistantId::ClaudeCode {
            let (url, secret) = (url.clone(), secret.to_string());
            tokio::task::spawn_blocking(move || assistants::write_entry(id, &url, &secret))
                .await
                .unwrap_or_else(|e| Err(Error::Config(e.to_string())))?;
        }
        assistants::install_plugin(id, program.as_deref(), &url, secret).await
    }

    /// Take the entry a connect that failed wrote back out of `id`'s config.
    /// Claude Code's entry is its plugin, which a failed install left out.
    async fn remove_assistant_entry(&self, id: AssistantId) {
        if id == AssistantId::ClaudeCode {
            return;
        }
        let removed = tokio::task::spawn_blocking(move || assistants::remove_entry(id))
            .await
            .unwrap_or_else(|e| Err(Error::Config(e.to_string())));
        if let Err(e) = removed {
            warn!(
                "Could not take Super Voice back out of {}: {e:?}",
                id.display_name()
            );
        }
    }

    /// Disconnect assistant `id`: take Super Voice out of its config, revoke
    /// its key, and cancel its calls in flight. Disconnecting one that is not
    /// connected changes nothing.
    ///
    /// The key is revoked even when the config cannot be changed: without it
    /// the entry left behind does nothing.
    ///
    /// # Errors
    ///
    /// See [`Error`]. [`Error::Key`] when the key could not be revoked, and
    /// still works.
    pub async fn disconnect_assistant(
        &self,
        auth: &Auth,
        id: AssistantId,
    ) -> Result<AssistantList, Error> {
        let _changing = self.assistants.changing().await;
        let program = tokio::task::spawn_blocking(move || assistants::find_program(id))
            .await
            .ok()
            .flatten();
        let plugin = assistants::uninstall_plugin(id, program.as_deref()).await;
        let removed = if id == AssistantId::ClaudeCode {
            plugin
        } else {
            let entry = tokio::task::spawn_blocking(move || assistants::remove_entry(id))
                .await
                .unwrap_or_else(|e| Err(Error::Config(e.to_string())));
            plugin.and(entry)
        };
        let keys: Vec<String> = auth
            .assistant_keys()
            .into_iter()
            .filter(|key| key.name == id.as_wire_str())
            .map(|key| key.id)
            .collect();
        let revoked = self.revoke_keys(auth, &keys).await;
        self.assistants.plugin_versions.forget(id);
        removed?;
        revoked?;
        Ok(self.list_assistants(auth).await)
    }

    /// Revoke each of `keys`, cancel its calls in flight, and forget its
    /// sessions and the context it kept.
    ///
    /// # Errors
    ///
    /// [`Error::Key`] when a key could not be revoked: the secrets file could
    /// not be written, and the key still works. The others are revoked all
    /// the same.
    async fn revoke_keys(&self, auth: &Auth, keys: &[String]) -> Result<(), Error> {
        let mut failed = Ok(());
        for key in keys {
            match auth.revoke_assistant_key(key).await {
                Ok(_) => info!("Revoked key {key}"),
                Err(e) => {
                    warn!("Could not revoke key {key}: {e}");
                    failed = Err(Error::Key(format!("could not revoke key {key}: {e}")));
                }
            }
            let caller = Caller::Key(key.clone());
            self.assistants.sessions.forget(&caller);
            self.assistants.outbox.forget(&caller);
            self.assistants.key_contexts.forget(key);
            self.assistants
                .clear_target_if(|target| target.who.caller == caller);
            let cancelled = self.assistants.calls.cancel_caller(&caller);
            if cancelled > 0 {
                info!("Cancelled {cancelled} calls made with key {key}");
            }
        }
        failed
    }

    /// Keep assistant `id`'s switches: whether Super Voice says aloud when it
    /// needs the user, whether its `listen` calls are heard with the context
    /// they bring, and whether its plugin shows Talk. `None` leaves one as it
    /// is. The next call reads them.
    pub async fn change_assistant(
        &self,
        auth: &Auth,
        id: AssistantId,
        change: AssistantSwitches,
    ) -> AssistantList {
        let saved = self
            .set_config_field(|c| {
                if let Some(on) = change.announce_when_needed {
                    c.assistants.set_announces_when_needed(id, on);
                }
                if let Some(on) = change.conversation_context {
                    c.assistants.set_uses_conversation_context(id, on);
                }
                if let Some(on) = change.show_talk {
                    c.assistants.set_shows_talk(id, on);
                }
                if let Some(on) = change.autosend_dictated_prompts {
                    c.assistants.set_autosends_dictated_prompts(id, on);
                }
                if let Some(on) = change.speaks_aloud {
                    c.assistants.set_speaks_aloud(id, on);
                }
            })
            .await;
        if let Err(e) = saved {
            warn!("{} changed but config save failed: {e}", id.display_name());
        }
        // Muted, its sessions stop speaking at once.
        if change.speaks_aloud == Some(false)
            && let Some(key) = key_of(&auth.assistant_keys(), id)
        {
            for who in self.assistants.sessions.of(&Caller::Key(key.id.clone())) {
                self.silence_session(&who).await;
            }
        }
        self.events
            .publish_assistants(AssistantsEvent::AssistantsChanged);
        self.list_assistants(auth).await
    }

    /// Make a key by hand, named `name`, for an MCP client that is not one
    /// of the assistants. The key itself is in the answer, and nowhere else
    /// later.
    ///
    /// # Errors
    ///
    /// [`Error::NameRequired`] for a blank name, [`Error::NameReserved`] for
    /// an assistant's, [`Error::Key`] when the secrets file cannot be written.
    pub async fn create_assistant_key(&self, auth: &Auth, name: &str) -> Result<NewKey, Error> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::NameRequired);
        }
        if is_assistant_name(name) {
            return Err(Error::NameReserved);
        }
        let (secret, key) = auth
            .mint_assistant_key(name, &key_scopes())
            .await
            .map_err(|e| Error::Key(e.to_string()))?;
        info!("Made key {} for {name}", key.id);
        Ok(NewKey {
            id: key.id,
            name: key.name,
            key: secret,
            address: self.mcp_address().await,
        })
    }

    /// Revoke the key made by hand with id `key_id`, and cancel its calls in
    /// flight. An assistant's key is not one: disconnecting the assistant
    /// revokes it.
    ///
    /// # Errors
    ///
    /// [`Error::UnknownKey`] when no key made by hand has that id, and
    /// [`Error::Key`] when it could not be revoked, and still works.
    pub async fn revoke_custom_key(
        &self,
        auth: &Auth,
        key_id: &str,
    ) -> Result<AssistantList, Error> {
        let known = auth
            .assistant_keys()
            .into_iter()
            .any(|key| key.id == key_id && !is_assistant_name(&key.name));
        if !known {
            return Err(Error::UnknownKey);
        }
        self.revoke_keys(auth, &[key_id.to_string()]).await?;
        Ok(self.list_assistants(auth).await)
    }

    /// The key assistant `id` sends, or `None` when it has none.
    #[must_use]
    pub fn assistant_key(&self, auth: &Auth, id: AssistantId) -> Option<String> {
        key_of(&auth.assistant_keys(), id).and_then(|key| auth.assistant_key_secret(&key.id))
    }
}
