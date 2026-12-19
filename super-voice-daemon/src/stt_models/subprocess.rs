// SPDX-License-Identifier: GPL-3.0-only
//! Host for STT backends shipped as sandboxed native subprocesses.
//!
//! [`SubprocessBackend`] provisions a backend's model files (downloading from
//! `HuggingFace` into the per-backend directory), has
//! [`super_engine_daemon::subprocess`] spawn the backend binary into a sandbox
//! and load the model, and presents the result through the daemon's
//! [`Transcribe`] trait. The sandbox, the socket and the `/v1` handshake are
//! the engine's; what is here is what a transcription backend is asked. The
//! backend itself is fully self-contained and shares no code with the daemon.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use async_trait::async_trait;
use log::info;
use super_engine_daemon::subprocess::{self as engine, Start, json_headers};
use super_voice_shared::models::protocol::LoadProgress;

use super_voice_shared::utils::audio::{ResampleQuality, resample};

use crate::backend_headers::{self, Feature};
use crate::stt_models::backends::manifest::{FileSpec, Manifest};
use crate::stt_models::download::DownloadItem;
use crate::stt_models::subprocess_realtime::{STOP_IDLE_TIMEOUT, relay};
use crate::stt_models::transcribe::{
    ModelInfo, ModelInfoData, ModelState, Transcribe, dictation_context,
};
use futures::StreamExt as _;
use super_engine_daemon::realtime::ConsumerStreamTransport;
use super_voice_shared::models::contexts::{DictationContext, ExtraContext};

const SAMPLE_RATE: u32 = 16000;

/// How long [`SubprocessBackend::has_exited`] waits for a ping's answer. A
/// backend that has not answered by then is running and busy: only a
/// connection that fails means it has exited.
const EXIT_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// A running, sandboxed subprocess backend usable as a [`Transcribe`] model.
pub struct SubprocessBackend {
    backend: engine::SubprocessBackend,
    model_id: String,
    info: ModelInfoData,
    /// The user's dictation context, whose headers the engine adds to every
    /// request, kept whole so a dictation's own can be added to it. `None`
    /// when the model takes no context.
    user_context: parking_lot::RwLock<Option<DictationContext>>,
}

impl SubprocessBackend {
    /// Provision the selected model, spawn the sandboxed backend, and load it.
    ///
    /// `backend_dir` holds `backend.toml` and the `entrypoint` binary; model
    /// files are downloaded into `<backend_dir>/<dest>`. `device_pref` is the
    /// resolved accelerator (`"cpu"`, `"cuda"`, `"rocm"`, `"metal"`,
    /// `"vulkan"`), or empty when none resolved, which leaves the backend to
    /// select for itself. `context_headers` are the already-formed
    /// `x-voice-secret-*` / `x-voice-option-*` pairs to inject on every
    /// request, each under its former name too.
    ///
    /// A model that declares `prepare_files` has those downloaded first. Its
    /// backend is then started and sent `POST /v1/prepare`, so it builds its
    /// GPU kernels while the rest of the files download, and the load after
    /// the download is an ordinary one.
    ///
    /// # Errors
    /// Returns an error if provisioning, spawning, or loading fails.
    pub async fn spawn(
        backend_dir: &Path,
        model_name: &str,
        device_pref: &str,
        tracker: Option<&Arc<crate::download_progress::DownloadProgressTracker>>,
        context_headers: Vec<(String, String)>,
    ) -> Result<Self> {
        let manifest = Manifest::load(backend_dir)?;

        let model = manifest
            .models
            .iter()
            .find(|m| m.name == model_name)
            .ok_or_else(|| anyhow!("model {model_name} not declared in backend.toml"))?;

        // Provision ONLY the selected model's files (lazy per model). The
        // tracker (when present) reports per-file and per-byte progress through
        // `DownloadStateManager` so the app's progress bar updates in
        // real time. Each file carries its own URL and destination; `parse`
        // already validated every `destination` as a safe relative path, so the
        // join below cannot escape the backend dir. The files a prepare reads
        // go first, in the order the manifest lists them.
        let (prepare_files, rest_files): (Vec<_>, Vec<_>) = model
            .files
            .iter()
            .partition(|spec| model.prepare_files.contains(&spec.destination));
        let item = |spec: &FileSpec| DownloadItem {
            url: spec.url.clone(),
            destination: backend_dir.join(&spec.destination),
            sha256: spec.sha256.clone(),
        };
        let prepare_items: Vec<_> = prepare_files.into_iter().map(item).collect();
        let rest_items: Vec<_> = rest_files.into_iter().map(item).collect();
        info!(
            "provisioning {model_name}: {} files into {}",
            prepare_items.len() + rest_items.len(),
            backend_dir.display()
        );

        // Once every file is on disk, spawning the sandboxed unit and loading
        // weights onto the device is the slow tail (tens of seconds for a
        // multi-GB model on GPU) but isn't byte-tracked — flip the tracker
        // to "loading_model" so the app swaps the full download
        // bar for a "Loading model into memory…" indicator instead of
        // freezing on a full bar.
        let mark_loading = || {
            if let Some(t) = tracker {
                t.mark_loading();
                t.broadcast_progress();
            }
        };

        let start = Start {
            backend_dir,
            entrypoint: &manifest.backend.entrypoint,
            model: model_name,
            provider: model.provider.as_deref(),
            devices: &model.supported_devices,
            device_pref,
            context_headers,
        };
        let mut backend = if model.prepare_files.is_empty() {
            provision(model_name, &rest_items, tracker, 0).await?;
            mark_loading();
            engine::SubprocessBackend::start(&super_voice_shared::SUPER_VOICE, start).await?
        } else {
            provision(model_name, &prepare_items, tracker, 0).await?;
            // Dropping the backend stops it, so a download that fails or is
            // cancelled below takes the prepare down with it.
            let backend =
                engine::SubprocessBackend::start(&super_voice_shared::SUPER_VOICE, start).await?;
            backend.prepare().await;
            provision(model_name, &rest_items, tracker, prepare_items.len()).await?;
            mark_loading();
            backend
        };

        // What the backend reports of its own load goes to the tracker, so the
        // card can say what the load is doing rather than sit on a full bar.
        let forward = tracker.map(|t| {
            move |load: LoadProgress| {
                t.set_load_progress(load);
                t.broadcast_progress();
            }
        });
        backend
            .load(
                forward
                    .as_ref()
                    .map(|f| f as &(dyn Fn(LoadProgress) + Send + Sync)),
            )
            .await?;

        let interval = model
            .processing_interval_ms
            .map_or_else(|| Duration::from_secs(2), Duration::from_millis);
        let info = ModelInfoData::new(
            model_name,
            manifest.backend.source.clone(),
            model.multilingual,
            model.is_online(),
            interval,
        );

        Ok(Self {
            backend,
            model_id: model_name.to_string(),
            info,
            user_context: parking_lot::RwLock::new(None),
        })
    }

    /// The user's dictation context the model was loaded with, which a
    /// dictation's own is added to. See [`BackendContext::context`].
    ///
    /// [`BackendContext::context`]: crate::stt_models::transcribe::BackendContext::context
    #[must_use]
    pub fn with_user_context(self, context: Option<DictationContext>) -> Self {
        *self.user_context.write() = context;
        self
    }

    /// The headers a model request carries: the JSON body, then
    /// [`Self::session_headers`].
    fn model_headers(&self, extra: Option<&ExtraContext>) -> Vec<(String, String)> {
        let mut headers = json_headers();
        headers.extend(self.session_headers(extra));
        headers
    }

    /// Which model a request is for, and a dictation's own context when it
    /// brought one. The engine sends a header the request names in place of the
    /// instance's, so that context replaces the user's for this request alone.
    /// No content type: a realtime session has no body.
    fn session_headers(&self, extra: Option<&ExtraContext>) -> Vec<(String, String)> {
        let mut headers = Vec::new();
        backend_headers::push(
            &mut headers,
            Feature::SpeechToText,
            "model",
            self.model_id.clone(),
        );
        if let Some(context) = dictation_context(self.user_context.read().as_ref(), extra) {
            backend_headers::push_context(&mut headers, &context);
        }
        headers
    }
}

/// Download `items` for `model_name`, numbering them from `first` on the
/// tracker so a load provisioned in two parts counts its files once.
async fn provision(
    model_name: &str,
    items: &[DownloadItem],
    tracker: Option<&Arc<crate::download_progress::DownloadProgressTracker>>,
    first: usize,
) -> Result<()> {
    crate::stt_models::download::download_files(items, tracker, first)
        .await
        .with_context(|| format!("provisioning {model_name}"))
}

impl ModelInfo for SubprocessBackend {
    fn info(&self) -> &ModelInfoData {
        &self.info
    }
}

impl ModelState for SubprocessBackend {
    /// Device label the backend reported at load time (e.g. `"cuda"`).
    fn device(&self) -> String {
        self.backend.device().to_string()
    }

    fn pid(&self) -> Option<u32> {
        self.backend.pid()
    }
}

#[async_trait]
impl Transcribe for SubprocessBackend {
    /// Swap the injected secret/option pairs. The next `/v1` request carries
    /// them; one already in flight keeps the set it was built with.
    ///
    /// `user_allowed_hosts` is ignored, and there is nothing here to ignore it
    /// with: the sandbox gives a subprocess backend no network, so it has no
    /// egress to authorize and `base_url` means nothing to it.
    fn reconfigure(&self, context: crate::stt_models::transcribe::BackendContext) {
        self.backend.set_context_headers(context.headers);
        *self.user_context.write() = context.context;
    }

    /// Stop the sandboxed backend asynchronously and remove the socket file.
    /// Called by the daemon before the
    /// [`LoadedModel`](crate::daemon::types::LoadedModel) is dropped — gives
    /// us a real `.await` instead of blocking the runtime in `Drop`. After
    /// this returns, the synchronous `Drop` path is a no-op and stays for
    /// crash paths and tests.
    async fn shutdown(&mut self) -> Result<()> {
        self.backend.shutdown().await;
        Ok(())
    }

    async fn transcribe_audio(
        &mut self,
        audio: &[f32],
        sample_rate: u32,
        language: Option<&str>,
        extra: Option<&ExtraContext>,
    ) -> Result<String> {
        // The daemon owns resampling; backends receive 16 kHz.
        let audio16 = resample(audio, sample_rate, SAMPLE_RATE, ResampleQuality::Fast)?;
        let body = crate::stt_models::v1::build_transcribe_body(&audio16, SAMPLE_RATE, language)?;
        let (status, resp) = self
            .backend
            .request("POST", "/v1/transcribe", &self.model_headers(extra), body)
            .await?;
        crate::stt_models::v1::parse_transcribe_response(status, &resp)
    }

    async fn process_text(
        &mut self,
        text: &str,
        language: Option<&str>,
        extra: Option<&ExtraContext>,
    ) -> Result<String> {
        let body = crate::stt_models::v1::build_process_body(text, language)?;
        let (status, resp) = self
            .backend
            .request("POST", "/v1/process", &self.model_headers(extra), body)
            .await?;
        crate::stt_models::v1::parse_process_response(status, &resp)
    }

    /// Run one realtime session: a WebSocket to the backend's
    /// `/v1/transcribe/realtime`, relayed to the recording loop. The headers are
    /// read once, at session start, so a context edited mid-take applies to the
    /// next session.
    ///
    /// # Errors
    /// Returns an error if the backend cannot be dialed, or if the session ends
    /// any way but the backend's `done`.
    async fn realtime_session(
        &self,
        transport: ConsumerStreamTransport,
        extra: Option<&ExtraContext>,
    ) -> Result<()> {
        let socket = self
            .backend
            .websocket("/v1/transcribe/realtime", &self.session_headers(extra))
            .await?;
        let (to_backend, from_backend) = socket.split();
        relay(to_backend, from_backend, transport, STOP_IDLE_TIMEOUT).await
    }

    /// Whether the backend's process has exited: its socket is gone, or
    /// refuses the connection. A backend that takes the connection is
    /// running, whether its ping answers in time or not, since one busy on a
    /// long decode may answer late, and stopping it would end that decode.
    async fn has_exited(&self) -> bool {
        let ping = self.backend.request("GET", "/v1/ping", &[], Vec::new());
        match tokio::time::timeout(EXIT_PROBE_TIMEOUT, ping).await {
            Ok(Err(e)) => is_connection_failure(&e),
            Ok(Ok(_)) | Err(_) => false,
        }
    }
}

/// Whether `error` is a connection to a backend that could not be made: no
/// socket, or nothing listening on it. What a backend whose process has exited
/// gives, at once.
fn is_connection_failure(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.downcast_ref::<std::io::Error>().is_some_and(|io| {
            matches!(
                io.kind(),
                std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
            )
        })
    })
}

/// Stop backends left behind by a previous daemon run. See
/// [`super_engine_daemon::subprocess::cleanup_orphans`].
pub async fn cleanup_orphan_units() {
    engine::cleanup_orphans(&super_voice_shared::SUPER_VOICE).await;
}

/// Remove what the sandboxes of the backends that were in `dirs` keep, once
/// those folders are gone: on Windows, each one's `AppContainer` profile. See
/// [`super_engine_daemon::subprocess::remove_sandbox`].
///
/// A profile that cannot be removed is logged and left: the backend is gone
/// either way, and a later install of it into the same folder reuses it.
pub fn remove_sandboxes(dirs: &[std::path::PathBuf]) {
    for name in dirs
        .iter()
        .filter_map(|dir| dir.file_name().and_then(|n| n.to_str()))
    {
        if let Err(e) = engine::remove_sandbox(&super_voice_shared::SUPER_VOICE, name) {
            log::warn!("Failed to remove the sandbox of backend {name}: {e}");
        }
    }
}
