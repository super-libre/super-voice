// SPDX-License-Identifier: GPL-3.0-only
//! `/assistants`' work: connecting and disconnecting an assistant, updating
//! its plugin, its switches, and the keys made by hand. What the assistants are and how
//! Super Voice gets into their configs and installs their plugins is
//! [`crate::assistants`].

use crate::assistants::calls::Caller;
use crate::assistants::plugin_versions::{self, Stamp};
use crate::assistants::sessions::SessionView;
use crate::assistants::{self, Error, KEY_SCOPES, MCP_PATH};
use crate::daemon::types::SuperSTTDaemon;
use chrono::SecondsFormat;
use log::{info, warn};
use std::path::PathBuf;
use super_engine_daemon::auth::{AssistantKey, Auth};
use super_voice_shared::models::assistants::{
    Assistant, AssistantId, AssistantList, AssistantPlugin, AssistantSession, AssistantState,
    CustomKey, NewKey,
};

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
}

impl AssistantSwitches {
    /// Whether it changes nothing.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.announce_when_needed.is_none()
            && self.conversation_context.is_none()
            && self.show_talk.is_none()
            && self.autosend_dictated_prompts.is_none()
    }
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

/// A session as the list shows it. `playing` is the utterance now playing.
fn listed(session: &SessionView, playing: Option<&str>) -> AssistantSession {
    AssistantSession {
        id: session.id.clone(),
        folder: session.folder.clone(),
        name: session.name.clone(),
        agents: session.agents,
        speaking: session.utterance.is_some() && session.utterance.as_deref() == playing,
        listening: session.listening,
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
        let sessions = self.assistants.sessions.list();
        let playing = self.tts.speech.current();
        let sessions_of = |key: Option<&AssistantKey>| -> Vec<AssistantSession> {
            let Some(key) = key else {
                return Vec::new();
            };
            let caller = Caller::Key(key.id.clone());
            sessions
                .iter()
                .filter(|session| session.caller == caller)
                .map(|session| listed(session, playing.as_deref()))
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
                sessions: sessions_of(key_of(&keys, id)),
            })
            .collect();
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
        }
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
    /// sessions.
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
            })
            .await;
        if let Err(e) = saved {
            warn!("{} changed but config save failed: {e}", id.display_name());
        }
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
