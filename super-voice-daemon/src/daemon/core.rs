// SPDX-License-Identifier: GPL-3.0-only

use crate::assistants::focus::{
    Claim, NUDGE_ANSWER_WAIT, RELEASE_SETTLE, SHORTCUT_KEYS_UP, SHORTCUT_RELEASE_WAIT,
};
use crate::daemon::recording::{FindFocus, TakeFocus};
use crate::daemon::take_context::{How, TakeFor, session_name};
use crate::shortcuts::held::Release;
use crate::{daemon::types::SuperSTTDaemon, output::keyboard::Simulator, output::typer::Typer};
use std::time::Instant;
use super_voice_shared::models::contexts::ExtraContext;
use super_voice_shared::models::protocol::{Command, DaemonRequest, DaemonResponse, ErrorCode};
use super_voice_shared::models::shortcuts::ShortcutId;
use super_voice_shared::theme::AudioTheme;

impl SuperSTTDaemon {
    /// Main command handler - routes commands to appropriate handlers
    // A flat table with one arm per wire command: its length is the
    // protocol's, and the exhaustive match is what makes a new command a
    // compile error rather than a silent gap. Splitting it would only hide
    // the table.
    #[allow(clippy::too_many_lines)]
    pub async fn handle_command(&self, request: DaemonRequest) -> DaemonResponse {
        // A request that does not parse is the caller's mistake — an unknown
        // token, a value out of range, a missing field — so it answers `400`,
        // not the `500` an uncoded error maps to.
        let command = match Command::try_from(request) {
            Ok(cmd) => cmd,
            Err(e) => return DaemonResponse::error_with_code(ErrorCode::InvalidValue, &e),
        };

        match command {
            Command::Transcribe {
                audio_data,
                sample_rate,
                client_id,
                language,
                context,
            } => {
                self.handle_transcribe(audio_data, sample_rate, client_id, language, context)
                    .await
            }
            Command::Ping { client_id } => self.handle_ping(client_id),
            Command::Status => self.handle_status().await,
            Command::Record {
                write_mode,
                stop_mode,
                preview,
                language,
                audio_cues,
                context,
                ..
            } => {
                self.handle_record_command(
                    write_mode, stop_mode, preview, language, audio_cues, context,
                )
                .await
            }
            Command::SetAudioTheme { theme } => self.handle_set_audio_theme(theme),
            Command::GetAudioTheme => self.handle_get_audio_theme(),
            Command::TestAudioTheme => self.handle_test_audio_theme().await,
            Command::SetModel { model, source } => self.handle_set_model(model, source).await,
            Command::GetModel => {
                self.handle_get_stage_model(
                    crate::daemon::device_management::PipelineStage::Transcription,
                )
                .await
            }
            Command::ListModels => self.handle_list_stage_models(false).await,
            Command::ListPostProcessorModels => self.handle_list_stage_models(true).await,
            cmd @ (Command::SetModelDevice { .. }
            | Command::GetModelDevice { .. }
            | Command::SetPostProcessorDevice { .. }
            | Command::GetPostProcessorDevice { .. }
            | Command::ListModelDevices { .. }
            | Command::ListActiveBackendDevices
            | Command::ListPostProcessorDevices { .. }
            | Command::ListPostProcessorBackendDevices) => self.handle_model_device(cmd).await,
            Command::GetConfig => self.handle_get_config().await,
            Command::CancelDownload => self.handle_cancel_download(
                crate::daemon::device_management::PipelineStage::Transcription,
            ),
            Command::CancelPostProcessorDownload => self.handle_cancel_download(
                crate::daemon::device_management::PipelineStage::PostProcessor,
            ),
            // Routeless: every client reads a stage's in-flight load from
            // `GET /stt/pipeline/{stage}`, which asks per stage. Kept as the
            // transcription stage's for the internal callers that predate it.
            Command::GetDownloadStatus => self.handle_get_download_status(
                crate::daemon::device_management::PipelineStage::Transcription,
            ),
            Command::ListAudioThemes => self.handle_list_audio_themes(),
            Command::SetPreviewTyping { enabled } => self.handle_set_preview_typing(enabled).await,
            Command::GetPreviewTyping => self.handle_get_preview_typing(),
            Command::SetHotkey { shortcut, binding } => {
                self.handle_set_hotkey(shortcut, &binding).await
            }
            Command::GetHotkey { shortcut } => self.handle_get_hotkey(shortcut).await,
            Command::ClearHotkey { shortcut } => self.handle_clear_hotkey(shortcut).await,
            Command::SetPostProcessor { model, source } => {
                self.handle_set_post_processor(model, source).await
            }
            Command::GetPostProcessor => {
                self.handle_get_stage_model(
                    crate::daemon::device_management::PipelineStage::PostProcessor,
                )
                .await
            }
            Command::ClearPostProcessor => self.handle_clear_post_processor().await,
            Command::SetPostProcessorBackend { source } => {
                self.handle_set_post_processor_backend(source).await
            }
            Command::ClearPostProcessorBackend => self.handle_clear_post_processor_backend().await,
            Command::ReloadPostProcessor => self.handle_reload_post_processor().await,
            Command::GetPipeline => self.handle_get_pipeline().await,
            Command::SetRecordingStopMode { mode } => {
                self.handle_set_recording_stop_mode(mode).await
            }
            Command::GetRecordingStopMode => self.handle_get_recording_stop_mode().await,
            Command::SetStopAfterSilence { after_ms } => {
                self.handle_set_stop_after_silence(after_ms).await
            }
            Command::GetStopAfterSilence => self.handle_get_stop_after_silence().await,
            Command::SetCorrections { corrections } => {
                self.handle_set_corrections(corrections).await
            }
            Command::GetCorrections => self.handle_get_corrections().await,
            Command::SetPronunciations { pronunciations } => {
                self.handle_set_pronunciations(pronunciations).await
            }
            Command::GetPronunciations => self.handle_get_pronunciations().await,
            Command::GetVoiceCommands => self.handle_get_voice_commands().await,
            Command::SetVoiceCommand { command, phrases } => {
                self.handle_set_voice_command(command, phrases).await
            }
            Command::SetWriteMethod { method } => self.handle_set_write_method(method).await,
            Command::GetWriteMethod => self.handle_get_write_method().await,
            Command::TestWriteMethod => self.handle_test_write_method().await,
            Command::SetReadMethod { method } => self.handle_set_read_method(method).await,
            Command::GetReadMethod => self.handle_get_read_method().await,
            Command::SetNotificationMethod { method } => {
                self.handle_set_notification_method(method).await
            }
            Command::GetNotificationMethod => self.handle_get_notification_method().await,
            Command::SetUpdateCheckEnabled { enabled } => {
                self.handle_set_update_check_enabled(enabled).await
            }
            Command::GetUpdateCheckEnabled => self.handle_get_update_check_enabled().await,
            Command::SetReadyNotifications { enabled } => {
                self.handle_set_ready_notifications(enabled).await
            }
            Command::GetReadyNotifications => self.handle_get_ready_notifications().await,
            Command::SetTypeSpaceToFindSession { enabled } => {
                self.handle_set_type_space_to_find_session(enabled).await
            }
            Command::GetTypeSpaceToFindSession => {
                self.handle_get_type_space_to_find_session().await
            }
            Command::SetAssistantsMuted { enabled } => {
                self.handle_set_assistants_muted(enabled).await
            }
            Command::GetAssistantsMuted => self.handle_get_assistants_muted().await,
            Command::SetUpdateBetaOptin { value } => self.handle_set_update_beta_optin(value).await,
            Command::GetUpdateBetaOptin => self.handle_get_update_beta_optin().await,
            Command::SetVolume { volume } => self.handle_set_volume(volume),
            Command::GetVolume => self.handle_get_volume(),
            Command::SetIdleUnload { after_secs } => self.handle_set_idle_unload(after_secs).await,
            Command::GetIdleUnload => self.handle_get_idle_unload().await,
            Command::SetPrimaryLanguage { language } => {
                self.handle_set_primary_language(language).await
            }
            Command::GetPrimaryLanguage => self.handle_get_primary_language().await,
            Command::ClearPrimaryLanguage => self.handle_clear_primary_language().await,
            Command::ListPrimaryLanguages => self.handle_list_primary_languages(),
            cmd @ (Command::SetModelLanguage { .. }
            | Command::GetModelLanguage { .. }
            | Command::ClearModelLanguage { .. }
            | Command::ListModelLanguages { .. }) => self.handle_model_language(cmd).await,
            Command::GetModelWordConfidence { source, model } => {
                self.handle_get_model_word_confidence(&source, &model).await
            }
            Command::SetModelWordConfidence {
                source,
                model,
                enabled,
            } => {
                self.handle_set_model_word_confidence(source, model, enabled)
                    .await
            }
            Command::ListBackends => self.handle_list_backends().await,
            Command::ListTranscriptionBackends => self.handle_list_stage_backends(false).await,
            Command::ListPostProcessorBackends => self.handle_list_stage_backends(true).await,
            Command::ReloadActiveModel => self.handle_reload_active_model().await,
            Command::UnloadActiveModel => self.handle_unload_active_model().await,
            Command::SetBackendOption {
                source,
                name,
                value,
            } => self.handle_set_backend_option(source, name, value).await,
            Command::SetActiveBackend { source } => self.handle_set_active_backend(source).await,
            Command::GetActiveBackend => self.handle_get_active_backend().await,
            Command::GetGpuInfo => Self::handle_get_gpu_info().await,
            Command::ClearActiveBackend => self.handle_clear_active_backend().await,
            Command::SetContext { context } => self.handle_set_context(context).await,
            Command::DeleteContext { id } => self.handle_delete_context(id).await,
            Command::SetActiveContext { id } => self.handle_set_active_context(id).await,
            Command::SetBackendContext { source, id } => {
                self.handle_set_backend_context(source, id).await
            }
        }
    }

    /// Handle a record command — resolve mode, toggle stop, or start recording.
    async fn handle_record_command(
        &self,
        write_mode: bool,
        stop_mode: Option<super_voice_shared::models::recording_stop_mode::RecordingStopMode>,
        preview: Option<bool>,
        language: Option<String>,
        audio_cues: Option<bool>,
        context: Option<super_voice_shared::models::contexts::ExtraContext>,
    ) -> DaemonResponse {
        // Resolve effective mode: per-request override or daemon config default
        let effective_mode = if let Some(mode) = stop_mode {
            mode
        } else {
            let config = self.config.read().await;
            config.transcription.recording_stop_mode
        };

        // A second start while one is starting is refused, and leaves it
        // starting: only a stop cancels it. Refused here, before a keyboard is
        // built for a recording that will not run.
        if self.recording.is_starting() {
            log::warn!("Recording request rejected - one is starting");
            return DaemonResponse::error_with_code(
                ErrorCode::RecordingInProgress,
                "A recording is already starting.",
            );
        }
        // Toggle behaviour: if one is recording, stop it (if mode allows)
        if self.recording.is_busy() {
            return self.stop_recording(effective_mode.manual_stop_enabled());
        }
        // A dictation while the user picked a session as the target goes to
        // it, and types nothing: no keyboard is built, and no space finds
        // the session the user is in.
        if write_mode && let Some(target) = self.assistants.target() {
            return self
                .record_for_target(target, effective_mode, language, audio_cues, context)
                .await;
        }
        // Only a write-mode recording types: previews, the final transcript and
        // failure notices are all gated on it. Any other recording skips the
        // keyboard entirely, because building one is not free. With the portal
        // backend it puts a permission dialog in front of the user and waits
        // for the answer, which stalled every such request by 10 s and threw
        // the dialog at a user who had asked for nothing to be typed.
        //
        // A keyboard that can't be built no longer refuses the take: it
        // records, transcribes, and its words go to the clipboard
        // (`recover_untyped`), with a notice saying so. Refusing it lost the
        // words of everyone whose permission to type was off, which on macOS
        // is everyone on their first dictation.
        let (simulator, unable) = if write_mode {
            let cached = self.simulator.write().await.take();
            if let Some(s) = cached {
                (Some(s), None)
            } else {
                let write_method = {
                    let config = self.config.read().await;
                    config.transcription.write_method
                };
                match Simulator::new(write_method).await {
                    Ok(s) => (Some(s), None),
                    Err(e) => {
                        log::error!("Failed to create keyboard simulator: {e}");
                        log::warn!("This dictation goes to the clipboard instead");
                        (None, Some(format!("{e:#}")))
                    }
                }
            }
        } else {
            (None, None)
        };
        // The per-request override applies to this recording only. It used to
        // be written into the daemon-wide flag for the recording's duration and
        // restored afterwards, which also reverted any `/settings/preview_typing`
        // write that landed in between — the user's toggle did not stick.
        // Nothing to type previews with when the keyboard could not be built.
        let preview_typing = unable.is_none()
            && preview.unwrap_or_else(|| {
                self.preview_typing_enabled
                    .load(std::sync::atomic::Ordering::Relaxed)
            });
        // Same discipline: the override picks this take's cues without
        // touching the configured theme.
        let cue_theme = take_cue_theme(self.get_audio_theme(), audio_cues);
        let mut typer = match (simulator, unable) {
            (Some(simulator), _) => Typer::new(simulator),
            (None, Some(why)) => Typer::unable(why),
            (None, None) => Typer::without_keyboard(),
        };
        // A dictation typed while the user is in an assistant's session is
        // that session's. With the setting on, the session is found by a
        // space typed into the focused window as the microphone opens.
        let focus = if !write_mode {
            FindFocus::Known(Box::new(TakeFocus {
                context,
                session: None,
                assistant: None,
                heard_for: TakeFor::Nobody,
            }))
        } else if typer.has_keyboard()
            && self
                .config
                .read()
                .await
                .assistants
                .type_space_to_find_session
        {
            FindFocus::AfterNudge { own: context }
        } else {
            FindFocus::Known(Box::new(self.focused_session(context).await))
        };
        let response = self
            .handle_record_internal(
                &mut typer,
                write_mode,
                crate::daemon::recording::TakeSettings {
                    stop_mode: effective_mode,
                    preview_typing,
                    cue_theme,
                    focus,
                },
                language.as_deref(),
            )
            .await;
        // Return the simulator to the cache for reuse, unless this backend
        // goes stale while idle (see `Simulator::is_cacheable`) — in which
        // case it is dropped here and the next recording builds a fresh one.
        if let Some(simulator) = typer.take_simulator()
            && simulator.is_cacheable()
        {
            *self.simulator.write().await = Some(simulator);
        }
        response
    }

    /// A dictation for `target`, the session the user picked: heard with its
    /// context as a dictation typed into it is, and its words sent to it as
    /// a spoken prompt rather than typed. When the session has as many
    /// messages waiting as it may, they go to the clipboard instead.
    async fn record_for_target(
        &self,
        target: crate::assistants::Target,
        stop_mode: super_voice_shared::models::recording_stop_mode::RecordingStopMode,
        language: Option<String>,
        audio_cues: Option<bool>,
        context: Option<ExtraContext>,
    ) -> DaemonResponse {
        let claim = Claim {
            who: target.who.clone(),
            assistant: Some(target.assistant),
            terms: Vec::new(),
        };
        let focus = self
            .take_focus(context, Some((claim, How::Pinned)), TakeFor::NoSession)
            .await;
        let mut typer = Typer::without_keyboard();
        let response = self
            .handle_record_internal(
                &mut typer,
                false,
                crate::daemon::recording::TakeSettings {
                    stop_mode,
                    preview_typing: false,
                    cue_theme: take_cue_theme(self.get_audio_theme(), audio_cues),
                    focus: FindFocus::Known(Box::new(focus)),
                },
                language.as_deref(),
            )
            .await;
        let said = response
            .transcription
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty());
        if let Some(text) = said {
            self.send_to_target(&target, text).await;
        }
        response
    }

    /// Send `text`, a dictation for `target`, the session the user picked,
    /// to it as a spoken prompt. When the session has as many messages
    /// waiting as it may, it goes to the clipboard instead.
    pub(crate) async fn send_to_target(&self, target: &crate::assistants::Target, text: &str) {
        let folder = self
            .assistants
            .sessions
            .listed(&target.who.caller, target.who.named.id.as_deref())
            .and_then(|session| session.folder);
        if self
            .queue_message(&target.who, target.assistant, folder, text, true)
            .is_err()
        {
            log::warn!(
                "The target has as many messages waiting as it may: this dictation goes \
                 to the clipboard instead"
            );
            if let Err(e) = crate::output::clipboard::copy(text.to_string()).await {
                log::warn!("This dictation could not be copied either: {e:#}");
            }
        }
    }

    /// The assistant session the user is in as a dictation starts, as its
    /// plugin last claimed ([`crate::assistants::focus`]), the take's
    /// context: `own`, the request's, then what the session brings, and who
    /// the take is for, for the log. The session brings nothing when the user
    /// turned the conversation's context off for its assistant, and the take
    /// is still its own. No session when no claim holds.
    async fn focused_session(&self, own: Option<ExtraContext>) -> TakeFocus {
        let claim = self.assistants.focus.current(Instant::now());
        self.take_focus(
            own,
            claim.map(|claim| (claim, How::Dictation)),
            TakeFor::NoSession,
        )
        .await
    }

    /// The assistant session the user is in, found by typing a space into
    /// the focused window: when it is an assistant's prompt box, the key
    /// makes its plugin claim the focus at once. Only a claim that arrives
    /// after the space counts, so a session the user typed in a few seconds
    /// before does not win. When none answers, one from within a second
    /// before the space does: its plugin let the key go by
    /// ([`Focus::just_before`]). The take's context and who it is for, as
    /// [`Self::focused_session`] gives them.
    ///
    /// The space waits first until the user let go of the shortcut that
    /// started the take ([`Self::shortcut_keys_up`]). When that takes too
    /// long, the take types no space, and is for the session that holds the
    /// focus ([`Self::focused_session`]).
    ///
    /// One backspace erases the space: as soon as a session answers it, or
    /// when [`NUDGE_ANSWER_WAIT`] ends with no answer, so the space is not
    /// left in a window that is no assistant's. It goes before any of the
    /// take's words, which are typed through the same `typer` once this
    /// returns. A take that typed no space sends no backspace.
    ///
    /// [`Focus::just_before`]: crate::assistants::focus::Focus::just_before
    pub(crate) async fn session_after_nudge(
        &self,
        own: Option<ExtraContext>,
        typer: &mut Typer,
    ) -> TakeFocus {
        let focus = &self.assistants.focus;
        let Some(keys_up) = self.shortcut_keys_up().await else {
            return self.focused_session(own).await;
        };
        let nudged = Instant::now();
        let wait = focus.space_typed(nudged);
        if let Err(e) = typer.press_space().await {
            log::warn!("Could not type the space that finds the assistant session: {e:#}");
            drop(wait);
            return self.focused_session(own).await;
        }
        match keys_up {
            KeysUp::Released(up) => log::info!(
                "Typed a space to find the assistant session the user is in, {} ms after \
                 the desktop said the shortcut's keys were up",
                nudged.saturating_duration_since(up).as_millis()
            ),
            KeysUp::Waited => log::info!(
                "Typed a space to find the assistant session the user is in, after the \
                 fixed {} ms wait for the shortcut's keys: the desktop does not say when \
                 they are up",
                SHORTCUT_KEYS_UP.as_millis()
            ),
        }
        let answer = focus.claimed_since(nudged, NUDGE_ANSWER_WAIT).await;
        drop(wait);
        match (typer.press_backspace().await, answer.is_some()) {
            (Ok(()), true) => log::info!("Erased the space a session answered"),
            (Ok(()), false) => log::info!(
                "Erased the space: no session answered it within {} ms",
                NUDGE_ANSWER_WAIT.as_millis()
            ),
            (Err(e), _) => {
                log::warn!("Could not erase the space typed to find the assistant session: {e:#}");
            }
        }
        let found = match answer {
            Some(claim) => Some((claim, How::Nudged)),
            None => focus
                .just_before(nudged, Instant::now())
                .map(|claim| (claim, How::Dictation)),
        };
        self.take_focus(own, found, TakeFor::NoneAnswered).await
    }

    /// Wait until the keys of the shortcut that started the take are up, so
    /// the space typed next is not lost and does not make the shortcut
    /// again. A take the `GlobalShortcuts` portal's shortcut started waits
    /// for the portal to say so, then [`RELEASE_SETTLE`], up to
    /// [`SHORTCUT_RELEASE_WAIT`] from the press: `None` when the keys were
    /// still down then, or the desktop said the shortcut was pressed again
    /// first, its release lost, and no space should be typed. Any other take
    /// waits the fixed [`SHORTCUT_KEYS_UP`], since nothing tells it.
    async fn shortcut_keys_up(&self) -> Option<KeysUp> {
        let held = &self.shortcuts.held;
        let Some(press) = held.take(ShortcutId::Dictate, Instant::now()) else {
            tokio::time::sleep(SHORTCUT_KEYS_UP).await;
            return Some(KeysUp::Waited);
        };
        let up = match held
            .released_by(press, press.down() + SHORTCUT_RELEASE_WAIT)
            .await
        {
            Release::Up(up) => up,
            Release::StillDown => {
                log::info!(
                    "Typed no space to find the assistant session: the desktop did not say \
                     the shortcut's keys were up within {} ms of the press, and a space typed \
                     later could land in another window",
                    SHORTCUT_RELEASE_WAIT.as_millis()
                );
                return None;
            }
            Release::PressedAgain => {
                log::info!(
                    "Typed no space to find the assistant session: the desktop said the \
                     shortcut was pressed again before it said its keys were up"
                );
                return None;
            }
        };
        tokio::time::sleep_until(tokio::time::Instant::from_std(up + RELEASE_SETTLE)).await;
        Some(KeysUp::Released(up))
    }

    /// The take's context and who it is for, from `found`, the claim of the
    /// session the user is in and how the take came to be its own: `own`,
    /// then what the session brings, unless the user turned the
    /// conversation's context off for its assistant. `none` says who it is
    /// for when no session is found: then `own` is joined by what the keys
    /// made by hand kept, which have no session to claim a take.
    async fn take_focus(
        &self,
        own: Option<ExtraContext>,
        found: Option<(Claim, How)>,
        none: TakeFor,
    ) -> TakeFocus {
        let assistants = &self.assistants;
        let Some((claim, how)) = found else {
            return TakeFocus {
                context: crate::assistants::context::joined(own, assistants.key_contexts.all()),
                session: None,
                assistant: None,
                heard_for: none,
            };
        };
        let uses_context = match claim.assistant {
            Some(id) => self
                .config
                .read()
                .await
                .assistants
                .uses_conversation_context(id),
            None => true,
        };
        let context = if uses_context {
            let session = crate::assistants::context::session_context(
                &assistants.sessions,
                &claim.who,
                claim.assistant,
                &claim.terms,
            );
            crate::assistants::context::joined(own, session)
        } else {
            own
        };
        let heard_for = TakeFor::Session {
            how,
            session: session_name(&assistants.sessions, &claim.who, claim.assistant),
            uses_context,
        };
        TakeFocus {
            context,
            session: Some(claim.who),
            assistant: claim.assistant,
            heard_for,
        }
    }
}

/// How a take knew the keys of the shortcut that started it were up
/// ([`SuperSTTDaemon::shortcut_keys_up`]).
enum KeysUp {
    /// The desktop said so, at this moment.
    Released(Instant),
    /// Nothing said so: the take waited [`SHORTCUT_KEYS_UP`].
    Waited,
}

/// The theme whose cues play around one take: the configured one, unless the
/// request's `audio_cues` overrides it. `silent` has no cues of its own, so
/// asking for them under it plays the default theme's.
fn take_cue_theme(configured: AudioTheme, audio_cues: Option<bool>) -> AudioTheme {
    match audio_cues {
        Some(false) => AudioTheme::Silent,
        Some(true) if configured == AudioTheme::Silent => AudioTheme::default(),
        None | Some(true) => configured,
    }
}

#[cfg(test)]
#[path = "core_tests.rs"]
mod tests;
