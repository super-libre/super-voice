// SPDX-License-Identifier: GPL-3.0-only
//! Phase 2 for a realtime model: one live session for the whole take.
//!
//! A batch model has no incremental output, so [`run_preview_loop`] simulates
//! streaming by re-transcribing a sliding window every `processing_interval`. A
//! realtime model *does* emit incremental transcripts, so simulating them is
//! both wasteful and worse: each window re-opened a fresh upstream session
//! (`transcribe_via_realtime` buffers the whole recording, then opens a socket)
//! and every `preview` frame the backend produced was thrown away.
//!
//! This module holds one session open for the take instead, feeding captured
//! audio in as it arrives and forwarding the backend's own `preview` frames to
//! [`SuperSTTDaemon::emit_preview`] — the same place the sliding-window loop
//! publishes, so `/events`, the `/stt/transcribe` SSE stream, and preview typing all
//! work unchanged. The session's `done` frame is the final transcript, so the
//! separate Phase 4 decode is skipped entirely.
//!
//! Whether previews arrive as speech is heard is then the guest's doing. The
//! daemon's `ws-stream::subscribe` is backed by a one-frame lookahead, so a
//! guest can wait on its consumer and its upstream at once; one that instead
//! forwards all audio before draining transcripts still delivers its previews
//! in a burst after the take ends.

use std::time::Duration;

use log::{debug, info, trace, warn};
use serde_json::Value;
use super_engine_daemon::stage::{Load, StageExt};
use super_voice_shared::models::contexts::ExtraContext;
use super_voice_shared::models::protocol::PreviewSource;
use super_voice_shared::word_confidence::Transcript;

use super::RecordingSession;
use crate::daemon::device_management::PipelineStage;
use crate::daemon::model_management::idle::PipelineLoad;
use crate::daemon::types::SuperSTTDaemon;
use crate::output::typer::Typer;
use crate::stt_models::dispatch::words_from;
use crate::stt_models::v1::{Asked, build_start_frame, read_json, transcript_of};
use crate::stt_models::wasm::ws_host::{
    CONSUMER_INCOMING_CAPACITY, ConsumerStreamTransport, WsFrame,
};

/// How often to hand newly captured audio to the session. Matches the preview
/// loop's completion poll, so the end of capture is still noticed within ~100ms.
const STREAM_POLL: Duration = Duration::from_millis(100);

/// Sample rate declared in the `start` frame. The consumer contract is PCM16
/// mono at the declared rate; 16 kHz is what the rest of the daemon resamples
/// to, and a backend needing something else converts on its own side.
const TARGET_RATE: u32 = 16000;

/// The most audio one frame carries: a second. What was said while the model
/// loaded is sent at once, and past half a minute it would be more than the
/// 1 MiB many WebSocket servers take in one message.
const FRAME_SAMPLES: usize = 16_000;

/// How long the session gets to take one frame once capture has ended. One
/// that takes none for this long is stuck, and the take goes on without it.
const STUCK_AFTER: Duration = Duration::from_secs(30);

/// A take's audio on its way into the session.
struct Feed<'a> {
    session: &'a RecordingSession,
    incoming_tx: &'a tokio::sync::mpsc::Sender<WsFrame>,
    /// How much of the take's buffer the session has been handed.
    sent_samples: usize,
    /// The take ran past its limit and was stopped.
    limit_reached: bool,
}

impl SuperSTTDaemon {
    /// Capture on while the transcription model loads, until it is in, its
    /// load fails, or capture ends.
    ///
    /// A realtime session needs its model from the first frame. The take's
    /// buffer keeps everything captured, so a session started once the model
    /// is in catches up on what was said meanwhile. A failed load stops the
    /// take: nothing it captures could be transcribed.
    pub(super) async fn capture_until_loaded(
        &self,
        session: &RecordingSession,
        load: &mut PipelineLoad,
    ) {
        while load.finished().is_none() && !session.recorder_handle.is_finished() {
            tokio::time::sleep(STREAM_POLL).await;
            // The take's limit counts from the start of capture, loading
            // included, the same as the stream's.
            if self.stop_at_take_limit(session).await {
                return;
            }
        }
        if load.failure().is_some() {
            warn!("The transcription model failed to load; ending the take");
            self.recording.stop();
        }
    }

    /// Stream the take through the active model's realtime session.
    ///
    /// Returns the final transcript, or `None` when this take is not one a
    /// realtime session can serve — the active model is not realtime, or the
    /// session failed. `None` means the caller falls back to its normal Phase 4
    /// decode, so a failure here costs efficiency, never the transcription.
    pub(super) async fn run_realtime_stream_loop(
        &self,
        session: &RecordingSession,
        typer: &mut Typer,
        write_mode: bool,
        request_language: Option<&str>,
        extra: Option<&ExtraContext>,
    ) -> Option<Transcript> {
        // The language the take is transcribed in, resolved as the batch path
        // resolves it: the take's own, else the one picked for the model, else
        // the primary language. Resolved before the guard below is taken,
        // because resolving reads the model slot too, and a second read while
        // holding one can wait forever behind a queued writer. The words the
        // session's `done` should carry are decided before it for the same
        // reason.
        let language = self.resolve_active_language(request_language).await;
        let words = self.words_wanted().await;

        // Held for the session's lifetime: the model must not be swapped
        // mid-stream.
        let guard = self.model.read().await;
        let loaded = guard.as_ref()?;
        if !loaded.definition.realtime {
            return None;
        }

        // incoming: us -> guest (bounded, so capture applies backpressure
        // instead of growing memory); outgoing: guest -> us (unbounded — the
        // guest produces bounded output and must never stall).
        let (incoming_tx, incoming_rx) =
            tokio::sync::mpsc::channel::<WsFrame>(CONSUMER_INCOMING_CAPACITY);
        let (outgoing_tx, mut outgoing_rx) = tokio::sync::mpsc::unbounded_channel::<WsFrame>();
        let transport = ConsumerStreamTransport {
            incoming: incoming_rx,
            outgoing: outgoing_tx,
        };

        // The guest's session and our pump run concurrently on this task: the
        // pump feeds audio and drains frames, the session drives the backend.
        let session_fut = loaded.instance.realtime_session(transport, extra);
        let asked = Asked {
            model: loaded.instance.info(),
            words: words_from(loaded, words),
        };
        let pump = self.pump_take(
            session,
            typer,
            write_mode,
            language.as_deref(),
            &asked,
            &incoming_tx,
            &mut outgoing_rx,
        );
        // A session that stopped taking the audio is dropped with the pump's
        // error: it may never end by itself.
        let ended = tokio::try_join!(async { anyhow::Ok(session_fut.await) }, pump);
        let (result, transcript) = match ended {
            Ok((result, transcript)) => (result, transcript),
            Err(stuck) => (Err(stuck), None),
        };

        if let Err(e) = result {
            warn!("realtime streaming session ended with error: {e:#}");
            let exited = loaded.instance.has_exited().await;
            // The reload takes the slot's turn, which waits for this guard.
            drop(guard);
            if exited {
                self.reload_lost_model().await;
            }
            return None;
        }
        transcript
    }

    /// Load the transcription model again after its backend's process exited
    /// or got stuck during a take, so the take's one-shot transcription has a
    /// model to run on. The reload is the stage's own, as an option change
    /// runs it: the app sees the model loading, and a reload that fails leaves
    /// the stage empty.
    pub(super) async fn reload_lost_model(&self) -> Load {
        warn!("The transcription backend was lost during the take; loading it again");
        let load = self.stage(PipelineStage::Transcription).reload().await;
        match &load {
            Load::Loaded { model, .. } => info!("Loaded {model} again for the take"),
            Load::Failed { model, error } => {
                warn!("Could not load {model} again for the take: {error:#}");
            }
            _ => {}
        }
        load
    }

    /// Feed captured audio into the session and forward what comes back.
    /// Returns the transcript carried by the session's `done` frame, with the
    /// words it carries when they were `asked` for.
    ///
    /// # Errors
    /// The session stopped taking the audio: see [`Self::send_frame`].
    #[allow(clippy::too_many_arguments)]
    async fn pump_take(
        &self,
        session: &RecordingSession,
        typer: &mut Typer,
        write_mode: bool,
        language: Option<&str>,
        asked: &Asked<'_>,
        incoming_tx: &tokio::sync::mpsc::Sender<WsFrame>,
        outgoing_rx: &mut tokio::sync::mpsc::UnboundedReceiver<WsFrame>,
    ) -> anyhow::Result<Option<Transcript>> {
        let mut feed = Feed {
            session,
            incoming_tx,
            sent_samples: 0,
            limit_reached: false,
        };
        let start = build_start_frame(TARGET_RATE, language, asked.words);
        if !self.send_frame(&mut feed, WsFrame::Text(start)).await? {
            warn!("realtime session ended before the start frame was accepted");
            return Ok(None);
        }

        let mut transcript = None;
        loop {
            // Anything the guest has already emitted, without blocking the feed.
            while let Ok(frame) = outgoing_rx.try_recv() {
                self.handle_stream_frame(
                    &frame,
                    session,
                    typer,
                    write_mode,
                    asked,
                    &mut transcript,
                )
                .await;
            }

            if session.recorder_handle.is_finished() {
                break;
            }
            tokio::time::sleep(STREAM_POLL).await;

            // The same limit as the sliding-window loop: the recorder's stop
            // channel ends capture and the audio so far is returned, rather
            // than streaming forever.
            if self.take_limit_reached(&mut feed).await {
                break;
            }

            if !self.feed_new_audio(&mut feed).await? {
                break; // the session is gone; stop feeding it
            }
        }

        // Whatever landed between the last poll and the recorder stopping.
        self.feed_new_audio(&mut feed).await?;
        self.send_frame(&mut feed, WsFrame::Text(r#"{"type":"stop"}"#.to_string()))
            .await?;

        // Drain to completion: the guest drops its sender when the session ends,
        // which is what closes this loop.
        while let Some(frame) = outgoing_rx.recv().await {
            self.handle_stream_frame(&frame, session, typer, write_mode, asked, &mut transcript)
                .await;
        }
        Ok(transcript)
    }

    /// [`Self::stop_at_take_limit`], told to the user once in a session.
    async fn take_limit_reached(&self, feed: &mut Feed<'_>) -> bool {
        if !feed.limit_reached {
            feed.limit_reached = self.stop_at_take_limit(feed.session).await;
        }
        feed.limit_reached
    }

    /// Hand the session one frame. Returns `false` when the session is gone.
    ///
    /// A session that is slow to take the audio makes this wait, and the take
    /// still ends at its limit meanwhile.
    ///
    /// # Errors
    /// Capture has ended, and the session did not take the frame for
    /// [`STUCK_AFTER`].
    async fn send_frame(&self, feed: &mut Feed<'_>, frame: WsFrame) -> anyhow::Result<bool> {
        let incoming_tx = feed.incoming_tx;
        let sending = incoming_tx.send(frame);
        tokio::pin!(sending);
        let mut capture_ended = None;
        loop {
            tokio::select! {
                biased;
                sent = &mut sending => return Ok(sent.is_ok()),
                () = tokio::time::sleep(STREAM_POLL) => {}
            }
            if self.take_limit_reached(feed).await || feed.session.recorder_handle.is_finished() {
                let ended = *capture_ended.get_or_insert_with(tokio::time::Instant::now);
                anyhow::ensure!(
                    ended.elapsed() < STUCK_AFTER,
                    "the session took none of the take's audio for {} s",
                    STUCK_AFTER.as_secs()
                );
            }
        }
    }

    /// Hand the session every sample captured since the last call. Returns
    /// `false` once the session is no longer accepting audio.
    ///
    /// # Errors
    /// The session stopped taking the audio: see [`Self::send_frame`].
    async fn feed_new_audio(&self, feed: &mut Feed<'_>) -> anyhow::Result<bool> {
        // The take's buffer is cleared at the start and drained at the end, and
        // nothing evicts from the front, so a running index into it is stable.
        let new_samples: Vec<f32> = {
            let buffer = feed.session.preview_buffer.lock();
            let total = buffer.len();
            if total <= feed.sent_samples {
                return Ok(true);
            }
            let taken = buffer.range(feed.sent_samples..).copied().collect();
            feed.sent_samples = total;
            taken
        };

        let device_rate = feed.session.device_sample_rate;
        let samples = if device_rate == TARGET_RATE {
            new_samples
        } else {
            // Resampling is CPU work; a poll's worth of audio is ~100ms rather
            // than the sliding window's 5s, but keep it off the async worker for
            // the same reason (audit 2 Tier 3 #2).
            match tokio::task::spawn_blocking(move || {
                super_voice_shared::utils::audio::resample(
                    &new_samples,
                    device_rate,
                    TARGET_RATE,
                    super_voice_shared::audio_utils::ResampleQuality::Fast,
                )
            })
            .await
            {
                Ok(Ok(resampled)) => resampled,
                Ok(Err(e)) => {
                    warn!("Failed to resample streaming audio: {e}");
                    return Ok(true);
                }
                Err(e) => {
                    warn!("Streaming resample task panicked: {e}");
                    return Ok(true);
                }
            }
        };
        if samples.is_empty() {
            return Ok(true);
        }

        trace!(
            "Streaming {} samples to the realtime session",
            samples.len()
        );
        for samples in samples.chunks(FRAME_SAMPLES) {
            if !self
                .send_frame(feed, WsFrame::Binary(to_pcm16(samples)))
                .await?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Route one frame from the guest: previews go where every preview goes,
    /// `done` is the transcript, `error` is logged and ends with no transcript
    /// so the caller falls back.
    async fn handle_stream_frame(
        &self,
        frame: &WsFrame,
        session: &RecordingSession,
        typer: &mut Typer,
        write_mode: bool,
        asked: &Asked<'_>,
        transcript: &mut Option<Transcript>,
    ) {
        match classify_frame(frame, asked) {
            Some(StreamEvent::Preview(text)) => {
                self.emit_preview(&text, PreviewSource::Stream, session, typer, write_mode)
                    .await;
            }
            Some(StreamEvent::Done(done)) => {
                // The transcript itself is logged by `post_process_transcript`,
                // next to what the processor makes of it.
                info!("Realtime session finished");
                *transcript = Some(done);
            }
            Some(StreamEvent::Error(message)) => {
                warn!("Realtime session reported an error: {message}");
            }
            None => debug!("Ignoring unrecognized frame from the realtime session"),
        }
    }
}

/// What one consumer-protocol frame means. Split from the effects so the
/// parsing — the part with edge cases — is unit-testable without a daemon, a
/// recorder, or a microphone.
#[derive(Debug, PartialEq)]
enum StreamEvent {
    Preview(String),
    /// The final transcript, with the words the backend sent beside it,
    /// checked as a one-shot response's are.
    Done(Transcript),
    Error(String),
}

/// Classify a frame from the guest, or `None` for anything the protocol does
/// not define in this direction (binary, non-JSON, unknown or missing `type`).
fn classify_frame(frame: &WsFrame, asked: &Asked<'_>) -> Option<StreamEvent> {
    // The consumer protocol is JSON text guest -> daemon; binary only goes the
    // other way.
    let WsFrame::Text(text) = frame else {
        return None;
    };
    let event = read_json(text.as_bytes()).ok()?;
    let field = |name: &str| event.get(name).and_then(Value::as_str).map(str::to_string);
    match event.get("type").and_then(Value::as_str)? {
        // A preview with no text says nothing; there is no preview to publish.
        "preview" => field("text").map(StreamEvent::Preview),
        // A `done` without a transcription is still the end of the take: an
        // empty transcript, not a missing one.
        "done" => {
            let text = field("transcription").unwrap_or_default();
            Some(StreamEvent::Done(transcript_of(&event, &text, asked)))
        }
        "error" => Some(StreamEvent::Error(
            field("message").unwrap_or_else(|| "unknown error".to_string()),
        )),
        _ => None,
    }
}

/// f32 samples as PCM16 little-endian mono — the consumer contract's audio
/// frame.
#[allow(clippy::cast_possible_truncation)] // intentional f32 -> i16 PCM clamp
fn to_pcm16(samples: &[f32]) -> Vec<u8> {
    let mut pcm = Vec::with_capacity(samples.len() * 2);
    for &sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
        pcm.extend_from_slice(&value.to_le_bytes());
    }
    pcm
}

#[cfg(test)]
pub(super) mod tests {
    use super::{Asked, StreamEvent, Transcript, WsFrame, to_pcm16};
    use super_voice_shared::word_confidence::WordConfidence;

    /// [`super::classify_frame`], in a session that was asked for words.
    fn classify_frame(frame: &WsFrame) -> Option<StreamEvent> {
        let model = crate::stt_models::transcribe::ModelInfoData::new(
            "asr",
            "github.com/x/asr",
            false,
            false,
            std::time::Duration::from_secs(1),
        );
        let asked = Asked {
            model: &model,
            words: WordConfidence::Raw,
        };
        super::classify_frame(frame, &asked)
    }

    fn text(frame: &str) -> WsFrame {
        WsFrame::Text(frame.to_string())
    }

    /// The three frames the consumer protocol defines guest -> daemon.
    #[test]
    fn classify_frame_reads_the_protocol_frames() {
        assert_eq!(
            classify_frame(&text(r#"{"type":"preview","text":"hello wor"}"#)),
            Some(StreamEvent::Preview("hello wor".to_string()))
        );
        assert_eq!(
            classify_frame(&text(r#"{"type":"done","transcription":"hello world"}"#)),
            Some(StreamEvent::Done(Transcript::text("hello world")))
        );
        assert_eq!(
            classify_frame(&text(r#"{"type":"error","message":"upstream refused"}"#)),
            Some(StreamEvent::Error("upstream refused".to_string()))
        );
    }

    /// An escaped transcript must come back as the characters it denotes, not
    /// the source text — the reason this parses JSON rather than scanning it.
    #[test]
    fn classify_frame_decodes_escapes() {
        assert_eq!(
            classify_frame(&text(
                r#"{"type":"done","transcription":"line\none \"quoted\""}"#
            )),
            Some(StreamEvent::Done(Transcript::text("line\none \"quoted\"")))
        );
        // Non-ASCII survives too; a transcript is arbitrary UTF-8.
        assert_eq!(
            classify_frame(&text(r#"{"type":"preview","text":"café — naïve"}"#)),
            Some(StreamEvent::Preview("café — naïve".to_string()))
        );
    }

    /// A preview is its text, whatever else the backend put in the frame.
    #[test]
    fn a_previews_words_are_not_read() {
        assert_eq!(
            classify_frame(&text(
                r#"{"type":"preview","text":"hi","words":[{"text":"hi","confidence":0.9}]}"#
            )),
            Some(StreamEvent::Preview("hi".to_string()))
        );
    }

    /// A word's confidence Python wrote as a bare `NaN` is not JSON. It costs
    /// the take its words, not its transcript.
    #[test]
    fn a_nan_confidence_never_loses_the_transcript() {
        assert_eq!(
            classify_frame(&text(
                r#"{"type":"done","transcription":"hi",
                    "words":[{"text":"hi","confidence":NaN}]}"#
            )),
            Some(StreamEvent::Done(Transcript::text("hi")))
        );
    }

    /// A `done` carrying nothing still ends the take with an empty transcript;
    /// a `preview` carrying nothing has no preview to publish.
    #[test]
    fn classify_frame_handles_missing_payloads() {
        assert_eq!(
            classify_frame(&text(r#"{"type":"done"}"#)),
            Some(StreamEvent::Done(Transcript::text("")))
        );
        assert_eq!(
            classify_frame(&text(r#"{"type":"error"}"#)),
            Some(StreamEvent::Error("unknown error".to_string()))
        );
        assert_eq!(classify_frame(&text(r#"{"type":"preview"}"#)), None);
    }

    /// Anything the protocol does not define is ignored rather than guessed at:
    /// a frame the daemon misreads as `done` would truncate a recording.
    #[test]
    fn classify_frame_ignores_everything_else() {
        assert_eq!(classify_frame(&text(r#"{"type":"session.created"}"#)), None);
        assert_eq!(classify_frame(&text(r#"{"no_type":"x"}"#)), None);
        assert_eq!(classify_frame(&text("not json at all")), None);
        assert_eq!(classify_frame(&text("")), None);
        // Binary only ever goes daemon -> guest.
        assert_eq!(classify_frame(&WsFrame::Binary(vec![0, 1, 2])), None);
    }

    /// s16le mono, clamped — the audio frame the consumer contract specifies.
    #[test]
    fn to_pcm16_encodes_little_endian_and_clamps() {
        let pcm = to_pcm16(&[0.0, 1.0, -1.0, 2.0, -2.0]);
        assert_eq!(pcm.len(), 10, "2 bytes per sample");
        let sample = |i: usize| i16::from_le_bytes([pcm[i * 2], pcm[i * 2 + 1]]);
        assert_eq!(sample(0), 0);
        assert_eq!(sample(1), i16::MAX);
        assert_eq!(sample(2), -i16::MAX);
        // Out of range clamps rather than wrapping — a wrap would invert the
        // waveform and produce audible garbage upstream.
        assert_eq!(sample(3), i16::MAX);
        assert_eq!(sample(4), -i16::MAX);
    }

    #[test]
    fn to_pcm16_of_nothing_is_nothing() {
        assert!(to_pcm16(&[]).is_empty());
    }

    pub(in crate::daemon::recording) mod start_language {
        use super::super::super::RecordingSession;
        use crate::daemon::types::{LoadedModel, put_model, test_daemon};
        use crate::stt_models::ModelDefinition;
        use crate::stt_models::transcribe::{ModelInfo, ModelInfoData, ModelState, Transcribe};
        use crate::stt_models::wasm::ws_host::{ConsumerStreamTransport, WsFrame};
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};
        use std::time::Duration;
        use super_voice_registry_types::manifest::{Device, ModelRole, VoiceModel};
        use super_voice_shared::models::contexts::ExtraContext;

        const SOURCE: &str = "github.com/x/deepgram";
        const MODEL: &str = "nova-3-realtime";

        /// A realtime backend that keeps the `start` frame it was sent, then
        /// answers the take's `stop` with an empty `done`.
        struct StartFrameKeeper {
            info: ModelInfoData,
            start: Arc<Mutex<Option<serde_json::Value>>>,
        }

        impl ModelInfo for StartFrameKeeper {
            fn info(&self) -> &ModelInfoData {
                &self.info
            }
        }
        impl ModelState for StartFrameKeeper {
            fn device(&self) -> String {
                "cpu".to_string()
            }
        }
        #[async_trait::async_trait]
        impl Transcribe for StartFrameKeeper {
            async fn transcribe_audio(
                &mut self,
                _audio: &[f32],
                _sample_rate: u32,
                _language: Option<&str>,
                _extra: Option<&ExtraContext>,
            ) -> anyhow::Result<String> {
                Ok(String::new())
            }

            async fn realtime_session(
                &self,
                mut transport: ConsumerStreamTransport,
                _extra: Option<&ExtraContext>,
            ) -> anyhow::Result<()> {
                while let Some(frame) = transport.incoming.recv().await {
                    let WsFrame::Text(text) = frame else { continue };
                    let value: serde_json::Value = serde_json::from_str(&text)?;
                    match value["type"].as_str() {
                        Some("start") => *self.start.lock().unwrap() = Some(value),
                        Some("stop") => break,
                        _ => {}
                    }
                }
                let _ = transport.outgoing.send(WsFrame::Text(
                    r#"{"type":"done","transcription":""}"#.into(),
                ));
                Ok(())
            }
        }

        /// A multilingual realtime model, loaded, that keeps its `start` frame.
        fn realtime_model(start: &Arc<Mutex<Option<serde_json::Value>>>) -> LoadedModel {
            LoadedModel {
                definition: ModelDefinition {
                    name: MODEL.to_string(),
                    source: SOURCE.to_string(),
                    is_multilingual: true,
                    primary_language: "en".to_string(),
                    supported_languages: ["en", "es", "fr"].map(String::from).to_vec(),
                    estimated_vram_bytes: 0,
                    processing_interval: Duration::from_secs(1),
                    supported_devices: vec![Device::None],
                    realtime: true,
                    product: VoiceModel::new(ModelRole::Transcription),
                    provider: None,
                },
                instance: Box::new(StartFrameKeeper {
                    info: ModelInfoData::new(MODEL, SOURCE, true, true, Duration::from_secs(1)),
                    start: Arc::clone(start),
                }),
            }
        }

        /// A take whose capture has already ended, with nothing captured.
        pub(in crate::daemon::recording) async fn finished_take() -> RecordingSession {
            let recorder_handle = tokio::spawn(async { anyhow::Ok(Vec::<f32>::new()) });
            while !recorder_handle.is_finished() {
                tokio::task::yield_now().await;
            }
            RecordingSession {
                recorder_handle,
                model_processing_interval: Duration::from_secs(1),
                force_preview_support: false,
                realtime: true,
                preview_typing: false,
                actually_typed: Arc::new(std::sync::Mutex::new(String::new())),
                preview_buffer: Arc::new(parking_lot::Mutex::new(VecDeque::new())),
                speech_state: Arc::new(parking_lot::Mutex::new(
                    crate::audio::state::RecordingState::default(),
                )),
                device_sample_rate: 16_000,
                start_time: tokio::time::Instant::now(),
                take_limit: Duration::from_mins(10),
            }
        }

        /// Stream one take, with `configure` applied to the daemon's
        /// settings, and return the `start` frame the backend was sent.
        async fn start_frame(
            request_language: Option<&str>,
            configure: impl FnOnce(&mut crate::config::DaemonConfig),
        ) -> serde_json::Value {
            let daemon = test_daemon().await;
            configure(&mut *daemon.config.write().await);
            let start = Arc::new(Mutex::new(None));
            put_model(&daemon.model, realtime_model(&start)).await;
            let session = finished_take().await;
            let (sim, _screen) = crate::output::keyboard::Simulator::capture();
            let mut typer = crate::output::typer::Typer::new(sim);

            let transcript = daemon
                .run_realtime_stream_loop(&session, &mut typer, false, request_language, None)
                .await;

            assert_eq!(
                transcript.map(|t| t.text).as_deref(),
                Some(""),
                "the take streamed"
            );
            start
                .lock()
                .unwrap()
                .take()
                .expect("a start frame was sent")
        }

        /// The language picked for the model is the session's, though the
        /// take itself named none, as a shortcut take never does.
        #[tokio::test]
        async fn the_models_language_reaches_the_start_frame() {
            let frame = start_frame(None, |config| {
                config.update_model_language(SOURCE.into(), MODEL.into(), Some("fr".into()));
            })
            .await;
            assert_eq!(frame["language"], "fr", "{frame}");
        }

        /// With no language picked for the model, the primary language is.
        #[tokio::test]
        async fn the_primary_language_reaches_the_start_frame() {
            let frame = start_frame(None, |config| {
                config.update_primary_language(Some("es".into()));
            })
            .await;
            assert_eq!(frame["language"], "es", "{frame}");
        }

        /// A take's own language still comes first.
        #[tokio::test]
        async fn the_takes_own_language_comes_first() {
            let frame = start_frame(Some("fr"), |config| {
                config.update_primary_language(Some("es".into()));
            })
            .await;
            assert_eq!(frame["language"], "fr", "{frame}");
        }

        /// "Detect it" is an absent field, the same as no language at all.
        #[tokio::test]
        async fn auto_or_no_language_leaves_the_field_out() {
            let auto = start_frame(None, |config| {
                config.update_model_language(SOURCE.into(), MODEL.into(), Some("auto".into()));
            })
            .await;
            assert!(auto.get("language").is_none(), "{auto}");

            let none = start_frame(None, |_| {}).await;
            assert!(none.get("language").is_none(), "{none}");
        }
    }

    /// A realtime session that fails has its model loaded again when its
    /// backend exited with it, so the take's one-shot fallback is not sent to
    /// a dead process, and left alone when its backend still runs.
    mod exited_backend {
        use super::start_language::finished_take;
        use crate::daemon::types::{LoadedModel, put_model, test_daemon};
        use crate::stt_models::ModelDefinition;
        use crate::stt_models::transcribe::{ModelInfo, ModelInfoData, ModelState, Transcribe};
        use crate::stt_models::wasm::ws_host::ConsumerStreamTransport;
        use std::time::Duration;
        use super_voice_registry_types::manifest::{Device, ModelRole, VoiceModel};
        use super_voice_shared::models::contexts::ExtraContext;

        const SOURCE: &str = "github.com/x/local-realtime";
        const MODEL: &str = "local-realtime";

        /// A realtime backend whose every session fails, and whose process
        /// has `exited` or not.
        struct FailingSession {
            info: ModelInfoData,
            exited: bool,
        }

        impl ModelInfo for FailingSession {
            fn info(&self) -> &ModelInfoData {
                &self.info
            }
        }
        impl ModelState for FailingSession {
            fn device(&self) -> String {
                "cpu".to_string()
            }
        }
        #[async_trait::async_trait]
        impl Transcribe for FailingSession {
            async fn transcribe_audio(
                &mut self,
                _audio: &[f32],
                _sample_rate: u32,
                _language: Option<&str>,
                _extra: Option<&ExtraContext>,
            ) -> anyhow::Result<String> {
                Ok(String::new())
            }

            async fn realtime_session(
                &self,
                _transport: ConsumerStreamTransport,
                _extra: Option<&ExtraContext>,
            ) -> anyhow::Result<()> {
                anyhow::bail!("the backend went away")
            }

            async fn has_exited(&self) -> bool {
                self.exited
            }
        }

        fn failing_model(exited: bool) -> LoadedModel {
            LoadedModel {
                definition: ModelDefinition {
                    name: MODEL.to_string(),
                    source: SOURCE.to_string(),
                    is_multilingual: false,
                    primary_language: "en".to_string(),
                    supported_languages: vec!["en".to_string()],
                    estimated_vram_bytes: 0,
                    processing_interval: Duration::from_secs(1),
                    supported_devices: vec![Device::Cpu],
                    realtime: true,
                    product: VoiceModel::new(ModelRole::Transcription),
                    provider: None,
                },
                instance: Box::new(FailingSession {
                    info: ModelInfoData::new(MODEL, SOURCE, false, false, Duration::from_secs(1)),
                    exited,
                }),
            }
        }

        /// Run one take whose session fails, its backend `exited` or not.
        /// Returns how many times the model was loaded again,
        /// having checked that one whose backend runs is in the slot.
        async fn loads_after_failed_session(exited: bool) -> usize {
            let daemon = test_daemon().await;
            daemon
                .scripted_loads
                .push(MODEL, async { Ok(failing_model(false)) });
            put_model(&daemon.model, failing_model(exited)).await;
            let session = finished_take().await;
            let (sim, _screen) = crate::output::keyboard::Simulator::capture();
            let mut typer = crate::output::typer::Typer::new(sim);

            let transcript = daemon
                .run_realtime_stream_loop(&session, &mut typer, false, None, None)
                .await;
            assert_eq!(transcript, None, "a failed session falls back");
            let guard = daemon.model.read().await;
            let model = guard.as_ref().expect("a model for the one-shot");
            assert!(!model.instance.has_exited().await, "the model left is dead");
            usize::from(daemon.scripted_loads.next(MODEL).is_none())
        }

        /// The dead model is replaced by one that runs, not only unloaded.
        #[tokio::test]
        async fn an_exited_backend_is_loaded_again() {
            assert_eq!(loads_after_failed_session(true).await, 1);
        }

        /// A backend that refused the session, or lost its client, still has
        /// its model loaded: nothing is reloaded.
        #[tokio::test]
        async fn a_running_backend_is_not_loaded_again() {
            assert_eq!(loads_after_failed_session(false).await, 0);
        }
    }

    /// A take streamed through a real WASM realtime component, the way a
    /// Deepgram or Mistral model runs: the daemon records, feeds the session,
    /// publishes the component's `preview` as a live preview, and takes its
    /// `done` as the transcript. Clients see the take only through the
    /// daemon's events; none of them sends it audio.
    ///
    /// Needs the mock component (`just build-mock-wasm-realtime-backend`);
    /// without it the test skips, as `tests/wasm_mock_realtime.rs` does.
    mod wasm_component {
        use super::start_language::finished_take;
        use crate::daemon::events::Topic;
        use crate::daemon::types::{LoadedModel, put_model, test_daemon};
        use crate::stt_models::ModelDefinition;
        use crate::stt_models::wasm::WasmBackend;
        use std::path::PathBuf;
        use std::time::Duration;
        use super_voice_registry_types::manifest::{Device, ModelRole, VoiceModel};

        const SOURCE: &str = "github.com/super-stt/mock-realtime";
        const MODEL: &str = "mock-realtime-1";
        /// Pinned in the fixture component (`MOCK_REALTIME_TRANSCRIPTION`).
        const MOCK_TRANSCRIPT: &str = "mock realtime transcription";

        fn mock_component() -> Option<PathBuf> {
            let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
                "tests/fixtures/mock-wasm-realtime-backend/target/wasm32-wasip2/release/mock_wasm_realtime_backend.wasm",
            );
            p.exists().then_some(p)
        }

        fn mock_model(component: &std::path::Path) -> LoadedModel {
            let backend =
                WasmBackend::new_realtime(component, Vec::new(), MODEL.to_string(), Vec::new())
                    .expect("load mock realtime component")
                    .with_realtime();
            LoadedModel {
                definition: ModelDefinition {
                    name: MODEL.to_string(),
                    source: SOURCE.to_string(),
                    is_multilingual: false,
                    primary_language: "en".to_string(),
                    supported_languages: vec!["en".to_string()],
                    estimated_vram_bytes: 0,
                    processing_interval: Duration::from_secs(1),
                    supported_devices: vec![Device::Cpu],
                    realtime: true,
                    product: VoiceModel::new(ModelRole::Transcription),
                    provider: None,
                },
                instance: Box::new(backend),
            }
        }

        #[tokio::test]
        async fn a_take_streams_its_previews_and_its_transcript() {
            let Some(component) = mock_component() else {
                eprintln!(
                    "skipping: mock realtime component not built (run `just build-mock-wasm-realtime-backend`)"
                );
                return;
            };
            let daemon = test_daemon().await;
            put_model(&daemon.model, mock_model(&component)).await;
            let mut partials = daemon.events.subscribe(Topic::PartialStt);

            // 100 ms the recorder captured, already at the session's 16 kHz.
            let session = finished_take().await;
            session.preview_buffer.lock().extend([0.0_f32; 1600]);
            let (sim, _screen) = crate::output::keyboard::Simulator::capture();
            let mut typer = crate::output::typer::Typer::new(sim);

            let transcript = tokio::time::timeout(
                Duration::from_secs(30),
                daemon.run_realtime_stream_loop(&session, &mut typer, false, None, None),
            )
            .await
            .expect("the take ended");
            assert_eq!(transcript.map(|t| t.text).as_deref(), Some(MOCK_TRANSCRIPT));

            let (_, partial) = tokio::time::timeout(Duration::from_secs(5), partials.recv_json())
                .await
                .expect("a live preview was published")
                .expect("a live preview");
            assert_eq!(partial["source"], "stream", "{partial}");
            assert!(
                partial["text"]
                    .as_str()
                    .is_some_and(|t| t.to_lowercase().contains(MOCK_TRANSCRIPT)),
                "{partial}"
            );
        }
    }
}
