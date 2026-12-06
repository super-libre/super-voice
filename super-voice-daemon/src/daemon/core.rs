// SPDX-License-Identifier: GPL-3.0-only

use crate::assistants::sessions::Who;
use crate::{daemon::types::SuperSTTDaemon, output::keyboard::Simulator, output::typer::Typer};
use super_voice_shared::models::contexts::ExtraContext;
use super_voice_shared::models::protocol::{Command, DaemonRequest, DaemonResponse, ErrorCode};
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
        // A dictation typed while the user is in an assistant's session is
        // that session's.
        let (context, session) = if write_mode {
            self.focused_session(context).await
        } else {
            (context, None)
        };

        let mut typer = match (simulator, unable) {
            (Some(simulator), _) => Typer::new(simulator),
            (None, Some(why)) => Typer::unable(why),
            (None, None) => Typer::without_keyboard(),
        };
        let response = self
            .handle_record_internal(
                &mut typer,
                write_mode,
                crate::daemon::recording::TakeSettings {
                    stop_mode: effective_mode,
                    preview_typing,
                    cue_theme,
                    context,
                    session,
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

    /// The assistant session the user is in as a dictation starts, as its
    /// plugin last claimed ([`crate::assistants::focus`]), and the take's
    /// context: `own`, the request's, then what the session brings. The
    /// session brings nothing when the user turned the conversation's context
    /// off for its assistant, and the take is still its own. No session when
    /// no claim holds.
    async fn focused_session(
        &self,
        own: Option<ExtraContext>,
    ) -> (Option<ExtraContext>, Option<Who>) {
        let assistants = &self.assistants;
        let Some(claim) = assistants.focus.current(std::time::Instant::now()) else {
            return (own, None);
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
        log::info!(
            "This dictation is for an assistant's session{}",
            if uses_context {
                ", with its context"
            } else {
                ", without its context: the user turned the conversation's context off"
            }
        );
        (context, Some(claim.who))
    }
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
