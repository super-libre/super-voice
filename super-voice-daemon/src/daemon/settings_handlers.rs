// SPDX-License-Identifier: GPL-3.0-only

use crate::config::{DaemonConfig, STOP_AFTER_SILENCE_MS};
use crate::daemon::types::SuperSTTDaemon;
use crate::output::keyboard::Simulator;
use log::{info, warn};
use super_voice_shared::models::hotkey;
use super_voice_shared::models::notification_method::NotificationMethod;
use super_voice_shared::models::protocol::{DaemonResponse, ErrorCode};
use super_voice_shared::models::read_method::ReadMethod;
use super_voice_shared::models::recording_stop_mode::RecordingStopMode;
use super_voice_shared::models::shortcuts::ShortcutId;
use super_voice_shared::models::update_beta_optin::UpdateBetaOptIn;
use super_voice_shared::models::voice_commands::{self, VoiceCommand};
use super_voice_shared::models::word_rules::{self, CorrectionRule, PronunciationRule};
use super_voice_shared::models::write_method::WriteMethod;

impl SuperSTTDaemon {
    /// What `POST /write_method/test` types. Fixed and documented in
    /// `docs/protocol/endpoints/v1/settings/write_method/test.md`, so a client can tell
    /// the user what to expect; kept ASCII so a pass means the common case
    /// works rather than exercising high-keysym paths a backend may not map.
    const WRITE_METHOD_TEST_TEXT: &str = "Super Voice input test 123";

    /// Mutate the config under the write lock, then persist it. Centralizes the
    /// lock → mutate → persist sequence so a settings handler can't hand-roll it
    /// and forget the persist (see Tier 1 #3). Returns the persist outcome so the
    /// caller can fold a save failure into its response.
    pub(in crate::daemon) async fn set_config_field<F>(&self, mutate: F) -> anyhow::Result<()>
    where
        F: FnOnce(&mut DaemonConfig),
    {
        {
            let mut config = self.config.write().await;
            mutate(&mut config);
        }
        self.persist_config().await
    }

    /// Fold a persist outcome into a settings response. `base` already carries
    /// the setting-specific `.with_*` field and `message` is the success text.
    /// A save failure keeps the (already-applied) in-memory change — the daemon
    /// stays authoritative for the process lifetime — and appends the error to
    /// the message, logging a warning.
    pub(in crate::daemon) fn settings_saved(
        base: DaemonResponse,
        message: String,
        persist: anyhow::Result<()>,
    ) -> DaemonResponse {
        match persist {
            Ok(()) => base.with_message(message),
            Err(e) => {
                warn!("Setting changed but config save failed: {e}");
                base.with_message(format!("{message} (save failed: {e})"))
            }
        }
    }
    /// Handle set preview typing command - enable or disable preview typing
    #[must_use]
    pub async fn handle_set_preview_typing(&self, enabled: bool) -> DaemonResponse {
        // Update the in-memory setting.
        self.preview_typing_enabled
            .store(enabled, std::sync::atomic::Ordering::Relaxed);

        let persist = self
            .set_config_field(|c| c.transcription.preview_typing_enabled = enabled)
            .await;
        self.publish_settings_changed("preview_typing");

        let state = if enabled { "enabled" } else { "disabled" };
        info!("Preview typing {state}");
        Self::settings_saved(
            DaemonResponse::success().with_preview_typing_enabled(enabled),
            format!("Preview typing {state}"),
            persist,
        )
    }

    /// Handle get preview typing command - return current preview typing setting
    #[must_use]
    pub fn handle_get_preview_typing(&self) -> DaemonResponse {
        let enabled = self
            .preview_typing_enabled
            .load(std::sync::atomic::Ordering::Relaxed);

        DaemonResponse::success()
            .with_preview_typing_enabled(enabled)
            .with_message("Preview typing setting retrieved successfully".to_string())
    }

    /// Set the keys the macOS shortcut listener listens for, for `shortcut`.
    /// A binding the listener could not register, or one the other shortcut
    /// has, is refused with `invalid_value` (HTTP 400) and the reason, before
    /// anything is stored. The default is stored as no binding, and every
    /// other one in the one way
    /// [`Binding`](super_voice_shared::models::hotkey::Binding) writes it.
    ///
    /// Stored on every platform, so a client can set it before the listener
    /// is running; only the macOS listener reads it.
    pub async fn handle_set_hotkey(&self, shortcut: ShortcutId, binding: &str) -> DaemonResponse {
        let others = self.other_hotkeys(shortcut).await;
        let others: Vec<(ShortcutId, &str)> = others
            .iter()
            .map(|(id, keys)| (*id, keys.as_str()))
            .collect();
        let parsed = match hotkey::validate_for(shortcut, binding, &others) {
            Ok(parsed) => parsed,
            Err(e) => {
                return DaemonResponse::error_with_code(
                    ErrorCode::InvalidValue,
                    &format!("`{binding}` cannot be the shortcut. {e}."),
                );
            }
        };
        let stored = (!parsed.is_default_for(shortcut)).then(|| parsed.to_string());
        let persist = self
            .set_config_field(|c| c.shortcuts.stored_hotkey_mut(shortcut).clone_from(&stored))
            .await;
        self.publish_hotkey_changed(shortcut);

        let effective = stored.unwrap_or_else(|| hotkey::default_binding_for(shortcut).to_string());
        info!("Shortcut listener's {shortcut} keys set to {effective}");
        Self::settings_saved(
            DaemonResponse::success().with_hotkey_for(shortcut, effective.clone()),
            format!("Shortcut set to {effective}"),
            persist,
        )
    }

    /// The keys the macOS shortcut listener listens for, for `shortcut`: the
    /// ones set, or the default.
    pub async fn handle_get_hotkey(&self, shortcut: ShortcutId) -> DaemonResponse {
        let binding = self
            .config
            .read()
            .await
            .shortcuts
            .hotkey_for(shortcut)
            .to_string();
        DaemonResponse::success().with_hotkey_for(shortcut, binding)
    }

    /// Go back to `shortcut`'s default keys. Refused, like a change, when
    /// the other shortcut has them.
    pub async fn handle_clear_hotkey(&self, shortcut: ShortcutId) -> DaemonResponse {
        let default = hotkey::default_binding_for(shortcut);
        let others = self.other_hotkeys(shortcut).await;
        let others: Vec<(ShortcutId, &str)> = others
            .iter()
            .map(|(id, keys)| (*id, keys.as_str()))
            .collect();
        if let Err(e) = hotkey::validate_for(shortcut, default, &others) {
            return DaemonResponse::error_with_code(
                ErrorCode::InvalidValue,
                &format!("`{default}` cannot be the shortcut. {e}."),
            );
        }
        let persist = self
            .set_config_field(|c| *c.shortcuts.stored_hotkey_mut(shortcut) = None)
            .await;
        self.publish_hotkey_changed(shortcut);
        info!("Shortcut listener's {shortcut} keys back to {default}");
        Self::settings_saved(
            DaemonResponse::success().with_hotkey_for(shortcut, default.to_string()),
            format!("Shortcut set to {default}"),
            persist,
        )
    }

    /// The keys the listener's other shortcuts have, which `shortcut` may
    /// not take.
    async fn other_hotkeys(&self, shortcut: ShortcutId) -> Vec<(ShortcutId, String)> {
        let config = self.config.read().await;
        ShortcutId::ALL
            .into_iter()
            .filter(|other| *other != shortcut)
            .map(|other| (other, config.shortcuts.hotkey_for(other).to_string()))
            .collect()
    }

    /// Announce that `shortcut`'s keys changed, naming the feature it belongs
    /// to: dictating is speech to text's, reading aloud text to speech's.
    fn publish_hotkey_changed(&self, shortcut: ShortcutId) {
        let setting = hotkey::setting_for(shortcut);
        match shortcut {
            ShortcutId::Dictate => self.publish_settings_changed(setting),
            ShortcutId::ReadAloud => self.tts.publish_settings_changed(setting),
        }
    }

    /// Handle set recording stop mode command
    pub async fn handle_set_recording_stop_mode(&self, mode: RecordingStopMode) -> DaemonResponse {
        let persist = self
            .set_config_field(|c| c.transcription.recording_stop_mode = mode)
            .await;
        self.publish_settings_changed("recording_stop_mode");

        info!("Recording stop mode set to {mode}");
        Self::settings_saved(
            DaemonResponse::success().with_recording_stop_mode(mode.to_string()),
            format!("Recording stop mode set to {mode}"),
            persist,
        )
    }

    /// Handle get recording stop mode command
    pub async fn handle_get_recording_stop_mode(&self) -> DaemonResponse {
        let config = self.config.read().await;
        let mode = config.transcription.recording_stop_mode;
        DaemonResponse::success().with_recording_stop_mode(mode.to_string())
    }

    /// Set how long the user stays silent, after speaking, before a take
    /// stops by itself. A value outside [`STOP_AFTER_SILENCE_MS`] is refused
    /// with `invalid_value` (HTTP 400) and changes nothing, rather than being
    /// stored and clamped on every read.
    pub async fn handle_set_stop_after_silence(&self, after_ms: u32) -> DaemonResponse {
        if !STOP_AFTER_SILENCE_MS.contains(&after_ms) {
            return DaemonResponse::error_with_code(
                ErrorCode::InvalidValue,
                &format!(
                    "`after_ms` must be between {} and {}, not `{after_ms}`.",
                    STOP_AFTER_SILENCE_MS.start(),
                    STOP_AFTER_SILENCE_MS.end()
                ),
            );
        }
        let persist = self
            .set_config_field(|c| c.transcription.stop_after_silence_ms = after_ms)
            .await;
        self.publish_settings_changed("stop_after_silence");

        info!("A take stops after {after_ms} ms of silence");
        Self::settings_saved(
            DaemonResponse::success().with_stop_after_silence_ms(after_ms),
            format!("A take stops after {after_ms} ms of silence"),
            persist,
        )
    }

    /// Handle get stop-after-silence command. Answers the value a take uses,
    /// so a stored value outside the range reads back as the one in force.
    pub async fn handle_get_stop_after_silence(&self) -> DaemonResponse {
        let after_ms = self
            .config
            .read()
            .await
            .transcription
            .stop_after_silence_ms();
        DaemonResponse::success().with_stop_after_silence_ms(after_ms)
    }

    /// Store how to write the words the model keeps mishearing, replacing
    /// the list stored. Cleaned first (rules with nothing heard and repeated
    /// rules dropped, each side trimmed; one with nothing written takes its
    /// words out, so it stays); a list over the limits is refused with `invalid_value`
    /// (HTTP 400) and changes nothing. Applies from the next transcript,
    /// previews included: [`apply_corrections`](Self::apply_corrections)
    /// reads the config each time.
    pub async fn handle_set_corrections(&self, rules: Vec<CorrectionRule>) -> DaemonResponse {
        if let Err(e) = word_rules::check(&rules) {
            return DaemonResponse::error_with_code(ErrorCode::InvalidValue, &e);
        }
        let rules = word_rules::clean(&rules);
        let count = rules.len();
        let stored = rules.clone();
        let persist = self
            .set_config_field(move |c| c.transcription.corrections = stored)
            .await;
        self.publish_settings_changed("corrections");

        info!("{count} correction(s) stored");
        Self::settings_saved(
            DaemonResponse::success().with_corrections(rules),
            format!("{count} correction(s) stored"),
            persist,
        )
    }

    /// The corrections in force: the stored list, cleaned, so a hand-edited
    /// file reads back as what is applied.
    pub async fn handle_get_corrections(&self) -> DaemonResponse {
        let rules = word_rules::clean(&self.config.read().await.transcription.corrections);
        DaemonResponse::success().with_corrections(rules)
    }

    /// Store how to say the words text to speech would read as spelled,
    /// replacing the list stored. Text to speech's setting, stored here
    /// because every setting is; the speech engine is handed the new list at
    /// once, and an utterance already speaking keeps the one it began with.
    /// Cleaned and limited as [`handle_set_corrections`](Self::handle_set_corrections)
    /// is.
    pub async fn handle_set_pronunciations(&self, rules: Vec<PronunciationRule>) -> DaemonResponse {
        if let Err(e) = word_rules::check(&rules) {
            return DaemonResponse::error_with_code(ErrorCode::InvalidValue, &e);
        }
        let rules = word_rules::clean(&rules);
        let count = rules.len();
        self.tts.speech.set_pronunciations(&rules);
        let stored = rules.clone();
        let persist = self
            .set_config_field(move |c| c.synthesis.pronunciations = stored)
            .await;
        // Text to speech's setting, so its announcement names that feature.
        self.tts.publish_settings_changed("pronunciations");

        info!("{count} pronunciation(s) stored");
        Self::settings_saved(
            DaemonResponse::success().with_pronunciations(rules),
            format!("{count} pronunciation(s) stored"),
            persist,
        )
    }

    /// The pronunciations in force: the stored list, cleaned.
    pub async fn handle_get_pronunciations(&self) -> DaemonResponse {
        let rules = word_rules::clean(&self.config.read().await.synthesis.pronunciations);
        DaemonResponse::success().with_pronunciations(rules)
    }

    /// Every voice command's phrases: the user's own, or the defaults for
    /// the language.
    pub async fn handle_get_voice_commands(&self) -> DaemonResponse {
        let settings = self.config.read().await.voice_commands_settings();
        DaemonResponse::success().with_voice_commands(settings)
    }

    /// The phrases `command` listens for now.
    pub(crate) async fn voice_command_phrases(&self, command: VoiceCommand) -> Vec<String> {
        self.config.read().await.voice_command_phrases(command)
    }

    /// Set `command`'s phrases, kept as written (trimmed, without blank rows
    /// or repeats), or with `None` go back to the defaults for the language.
    /// Refused with `invalid_value` (HTTP 400), changing nothing, when a
    /// phrase has no words or is too long, when there are too many, or when
    /// a phrase is the other command's too.
    pub async fn handle_set_voice_command(
        &self,
        command: VoiceCommand,
        phrases: Option<Vec<String>>,
    ) -> DaemonResponse {
        let phrases = match phrases.as_deref().map(voice_commands::clean_phrases) {
            None => None,
            Some(Ok(phrases)) => Some(phrases),
            Some(Err(refused)) => {
                return DaemonResponse::error_with_code(
                    ErrorCode::InvalidValue,
                    &refused.to_string(),
                );
            }
        };
        let other = VoiceCommand::ALL
            .into_iter()
            .find(|other| *other != command)
            .unwrap_or(command);
        if let Some(phrases) = &phrases {
            let others = self.voice_command_phrases(other).await;
            if let Some(shared) = voice_commands::shared_phrase(phrases, &others) {
                return DaemonResponse::error_with_code(
                    ErrorCode::InvalidValue,
                    &format!("`{shared}` is already a phrase of `{other}`."),
                );
            }
        }
        let message = match &phrases {
            None => format!("{command} uses the defaults for the language"),
            Some(phrases) => format!("{command} listens for {} phrases", phrases.len()),
        };
        let persist = self
            .set_config_field(|c| c.voice_commands.set(command, phrases))
            .await;
        self.publish_shared_setting_changed("voice_commands");
        info!("{message}");
        let settings = self.config.read().await.voice_commands_settings();
        Self::settings_saved(
            DaemonResponse::success().with_voice_commands(settings),
            message,
            persist,
        )
    }

    /// Set where the read-aloud shortcut takes its text from. Text to
    /// speech's setting, stored here because every setting is, and read by
    /// [`SuperTTSDaemon::handle_speak_read`](crate::tts::daemon::types::SuperTTSDaemon::handle_speak_read).
    pub async fn handle_set_read_method(&self, method: ReadMethod) -> DaemonResponse {
        let persist = self
            .set_config_field(|c| c.synthesis.read_method = method)
            .await;
        // Text to speech's setting, so its announcement names that feature.
        self.tts.publish_settings_changed("read_method");

        info!("Read method set to {method}");
        Self::settings_saved(
            DaemonResponse::success().with_read_method(method.to_string()),
            format!("Read method set to {method}"),
            persist,
        )
    }

    /// Where the read-aloud shortcut takes its text from.
    pub async fn handle_get_read_method(&self) -> DaemonResponse {
        let method = self.config.read().await.synthesis.read_method;
        DaemonResponse::success().with_read_method(method.to_string())
    }

    /// Handle set write method command
    pub async fn handle_set_write_method(&self, method: WriteMethod) -> DaemonResponse {
        let persist = self
            .set_config_field(|c| c.transcription.write_method = method)
            .await;
        self.publish_settings_changed("write_method");
        // Invalidate the cached simulator so the next recording creates a fresh one.
        *self.simulator.write().await = None;

        info!("Write method set to {method}");
        Self::settings_saved(
            DaemonResponse::success().with_write_method(method.to_string()),
            format!("Write method set to {method}"),
            persist,
        )
    }

    /// Handle test write method command: type a fixed string with the
    /// configured method so the user can see whether it reaches their focused
    /// window. Contract: `docs/protocol/endpoints/v1/settings/write_method/test.md`.
    pub async fn handle_test_write_method(&self) -> DaemonResponse {
        if self.recording.is_busy() {
            return DaemonResponse::error_with_code(
                ErrorCode::RecordingInProgress,
                "recording_in_progress",
            );
        }

        let method = self.config.read().await.transcription.write_method;

        // Borrow the cached simulator rather than building a second one: a
        // fresh portal session costs three D-Bus round-trips and may re-prompt
        // for authorization, and the test would leave that session behind.
        let cached = self.simulator.write().await.take();
        let mut simulator = match cached {
            Some(s) => s,
            None => match Simulator::new(method).await {
                Ok(s) => s,
                Err(e) => {
                    warn!("Write-method test could not build a simulator: {e}");
                    return DaemonResponse::error_with_code(
                        ErrorCode::WriteMethodUnavailable,
                        &format!("Couldn't set up typing with the {method} write method: {e}"),
                    );
                }
            },
        };

        let resolved = simulator.resolved_method();
        let result = simulator.type_text(Self::WRITE_METHOD_TEST_TEXT).await;

        // Same cache discipline as a recording (see `Simulator::is_cacheable`).
        if simulator.is_cacheable() {
            *self.simulator.write().await = Some(simulator);
        }

        match result {
            Ok(()) => {
                info!("Write-method test typed via {resolved}");
                DaemonResponse::success()
                    .with_message(format!("Typed test text via {}", resolved.pretty_name()))
                    .with_write_method(method.to_string())
                    .with_resolved_write_method(resolved.to_string())
            }
            Err(e) => {
                warn!("Write-method test failed to type via {resolved}: {e}");
                DaemonResponse::error_with_code(
                    ErrorCode::TypingFailed,
                    &format!("Typing via {} failed: {e}", resolved.pretty_name()),
                )
            }
        }
    }

    /// Handle get write method command
    pub async fn handle_get_write_method(&self) -> DaemonResponse {
        let config = self.config.read().await;
        let method = config.transcription.write_method;
        DaemonResponse::success().with_write_method(method.to_string())
    }

    /// Handle set notification method command. An unknown method name is
    /// rejected with `invalid_notification_method` (HTTP 400) per
    /// `docs/protocol/endpoints/v1/settings/notification_method.md`, rather than
    /// silently applying the default and reporting success.
    pub async fn handle_set_notification_method(&self, method_str: String) -> DaemonResponse {
        let Ok(method) = method_str.parse::<NotificationMethod>() else {
            return DaemonResponse::error_with_code(
                ErrorCode::InvalidValue,
                "invalid_notification_method",
            );
        };

        let persist = self
            .set_config_field(|c| c.notification_method = method)
            .await;
        // Both features' failures are reported this way.
        self.publish_shared_setting_changed("notification_method");

        info!("Notification method set to {method}");
        Self::settings_saved(
            DaemonResponse::success().with_notification_method(method.to_string()),
            format!("Notification method set to {method}"),
            persist,
        )
    }

    /// Handle get notification method command
    pub async fn handle_get_notification_method(&self) -> DaemonResponse {
        let config = self.config.read().await;
        let method = config.notification_method;
        DaemonResponse::success().with_notification_method(method.to_string())
    }

    /// Handle set ready-notifications command: whether a desktop notification
    /// says when a feature's models are ready
    /// ([`crate::daemon::ready_notices`]). The next one reads it.
    pub async fn handle_set_ready_notifications(&self, enabled: bool) -> DaemonResponse {
        let persist = self
            .set_config_field(|c| c.ready_notifications = enabled)
            .await;
        // Both features' models are told of this way.
        self.publish_shared_setting_changed("ready_notifications");
        let message = format!(
            "Saying when models are ready {}",
            if enabled { "enabled" } else { "disabled" }
        );
        info!("{message}");
        Self::settings_saved(
            DaemonResponse::success().with_ready_notifications(enabled),
            message,
            persist,
        )
    }

    /// Handle get ready-notifications command
    pub async fn handle_get_ready_notifications(&self) -> DaemonResponse {
        let enabled = self.config.read().await.ready_notifications;
        DaemonResponse::success().with_ready_notifications(enabled)
    }

    /// Handle set update-check-enabled command
    pub async fn handle_set_update_check_enabled(&self, enabled: bool) -> DaemonResponse {
        let persist = self
            .set_config_field(|c| c.update.check_enabled = enabled)
            .await;
        self.publish_shared_setting_changed("update_check_enabled");
        info!(
            "Update checks {}",
            if enabled { "enabled" } else { "disabled" }
        );
        Self::settings_saved(
            DaemonResponse::success().with_update_check_enabled(enabled),
            format!(
                "Update checks {}",
                if enabled { "enabled" } else { "disabled" }
            ),
            persist,
        )
    }

    /// Handle get update-check-enabled command
    pub async fn handle_get_update_check_enabled(&self) -> DaemonResponse {
        let enabled = self.config.read().await.update.check_enabled;
        DaemonResponse::success().with_update_check_enabled(enabled)
    }

    /// Handle set type-space-to-find-session command: whether a dictation
    /// started with Super Voice's shortcut types a space, then erases it, so
    /// the assistant session the user is in claims it
    /// ([`crate::assistants::focus`]). The next dictation reads it.
    pub async fn handle_set_type_space_to_find_session(&self, enabled: bool) -> DaemonResponse {
        let persist = self
            .set_config_field(|c| c.assistants.type_space_to_find_session = enabled)
            .await;
        // The app shows it with the settings both features share.
        self.publish_shared_setting_changed("type_space_to_find_session");
        let message = format!(
            "Typing a space to find the session {}",
            if enabled { "enabled" } else { "disabled" }
        );
        info!("{message}");
        Self::settings_saved(
            DaemonResponse::success().with_type_space_to_find_session(enabled),
            message,
            persist,
        )
    }

    /// Handle get type-space-to-find-session command
    pub async fn handle_get_type_space_to_find_session(&self) -> DaemonResponse {
        let enabled = self
            .config
            .read()
            .await
            .assistants
            .type_space_to_find_session;
        DaemonResponse::success().with_type_space_to_find_session(enabled)
    }

    /// Handle set assistants-muted command: whether every assistant's
    /// sessions stay quiet, as a muted session does. Muting stops the speech
    /// they are making now. Their next call reads it.
    pub async fn handle_set_assistants_muted(&self, muted: bool) -> DaemonResponse {
        let persist = self.set_config_field(|c| c.assistants.muted = muted).await;
        if muted {
            let silenced = self.silence_every_session().await;
            if silenced > 0 {
                info!("Stopped the speech of {silenced} assistant sessions");
            }
        }
        self.publish_shared_setting_changed("assistants_muted");
        self.events
            .publish_assistants(crate::daemon::events::AssistantsEvent::AssistantsChanged);
        let message = format!(
            "Every assistant {}",
            if muted { "muted" } else { "unmuted" }
        );
        info!("{message}");
        Self::settings_saved(
            DaemonResponse::success().with_assistants_muted(muted),
            message,
            persist,
        )
    }

    /// Handle get assistants-muted command
    pub async fn handle_get_assistants_muted(&self) -> DaemonResponse {
        let muted = self.config.read().await.assistants.muted;
        DaemonResponse::success().with_assistants_muted(muted)
    }

    /// Handle set idle-unload command: `after_secs` is how long a model may
    /// sit unused before it is unloaded, and `0` keeps models loaded.
    ///
    /// Turning it off loads the selected models, as a start with it off would:
    /// one unloaded for being idle would otherwise stay unloaded, with nothing
    /// left to bring it back.
    pub async fn handle_set_idle_unload(&self, after_secs: u64) -> DaemonResponse {
        // Counted from now, not from a last use that predates the setting, and
        // reset before the idle check can read the new time.
        let stages = self.all_stages();
        stages.touch();
        let persist = self
            .set_config_field(|c| c.idle_unload.after_secs = after_secs)
            .await;
        self.publish_shared_setting_changed("idle_unload");
        let message = if after_secs == 0 {
            // Each logs its own failure; nobody is waiting on this.
            tokio::spawn(async move { stages.load_selected().await });
            "Models stay loaded".to_string()
        } else {
            format!("Models are unloaded after {after_secs}s idle")
        };
        info!("{message}");
        Self::settings_saved(
            DaemonResponse::success().with_idle_unload_after_secs(after_secs),
            message,
            persist,
        )
    }

    /// Handle get idle-unload command
    pub async fn handle_get_idle_unload(&self) -> DaemonResponse {
        let after_secs = self.config.read().await.idle_unload.after_secs;
        DaemonResponse::success().with_idle_unload_after_secs(after_secs)
    }

    /// Handle set update-beta-optin command. An unknown value is rejected
    /// with `invalid_update_beta_optin` (HTTP 400) per
    /// `docs/protocol/endpoints/v1/settings/update_beta_optin.md`, rather than
    /// silently applying the default and reporting success.
    pub async fn handle_set_update_beta_optin(&self, value: String) -> DaemonResponse {
        let Ok(optin) = value.parse::<UpdateBetaOptIn>() else {
            return DaemonResponse::error_with_code(
                ErrorCode::InvalidValue,
                "invalid_update_beta_optin",
            );
        };
        let persist = self.set_config_field(|c| c.update.beta_optin = optin).await;
        self.publish_shared_setting_changed("update_beta_optin");
        info!("Update beta opt-in set to {optin}");
        Self::settings_saved(
            DaemonResponse::success().with_update_beta_optin(optin.to_string()),
            format!("Update beta opt-in set to {optin}"),
            persist,
        )
    }

    /// Handle get update-beta-optin command
    pub async fn handle_get_update_beta_optin(&self) -> DaemonResponse {
        let optin = self.config.read().await.update.beta_optin;
        DaemonResponse::success().with_update_beta_optin(optin.to_string())
    }
}
