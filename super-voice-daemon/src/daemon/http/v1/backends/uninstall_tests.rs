// SPDX-License-Identifier: GPL-3.0-only
//! Uninstalling a backend while the daemon records or speaks: one in use is
//! refused, and any other goes.

use super::uninstall_backend;
use crate::daemon::device_management::PipelineStage;
use crate::daemon::events::{AnyReceiver, Topic};
use crate::daemon::http::state::AppState;
use crate::daemon::recording::Claim;
use crate::daemon::types::{LoadedModel, SuperSTTDaemon, put_model, test_daemon};
use crate::stt_models::transcribe::{ModelInfo, ModelInfoData, ModelState, Transcribe};
use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use super_engine_daemon::auth::consent::ConsentDialog;
use super_engine_daemon::auth::{Auth, AuthConfig};
use super_engine_daemon::stage::{Load, StageExt as _};
use super_voice_shared::models::contexts::ExtraContext;

const TRANSCRIPTION: &str = "transcription";
const POST_PROCESSOR: &str = "post_processor";
const SYNTHESIS: &str = "synthesis";

/// The daemon's backends folder, in a temporary one of its own: two backends
/// that transcribe, two that speak, one that cleans transcripts up, and one
/// that does all three. Stage 1 runs Qwen, stage 2 Cleaner, and text to
/// speech Kokoro. None has the component it names, so a load of one fails and
/// starts nothing.
struct Rig {
    daemon: SuperSTTDaemon,
    root: tempfile::TempDir,
}

/// The source of the backend called `name`.
fn source_of(name: &str) -> String {
    format!("github.com/x/{}", name.to_lowercase())
}

/// The folder name of the backend called `name`.
fn dir_of(name: &str) -> String {
    format!("app.test.{}", name.to_lowercase())
}

/// The model of the backend called `name` that has `role`.
fn model_of(name: &str, role: &str) -> String {
    format!("{}-{role}", name.to_lowercase())
}

fn write_backend(root: &std::path::Path, name: &str, roles: &[&str]) {
    use std::fmt::Write as _;
    let (source, id) = (source_of(name), dir_of(name));
    let mut manifest = format!(
        r#"
[backend]
source = "{source}"
name = "{name}"
version = "1.0.0"
kind = "wasm"
entrypoint = "run.wasm"
contract = "v4"
id = "{id}"
product = "super-voice"
description = "Test backend."
"#
    );
    for role in roles {
        let model = model_of(name, role);
        write!(
            manifest,
            r#"
[[models]]
name = "{model}"
role = "{role}"
primary_language = "en"
supported_languages = ["en"]
supported_devices = ["none"]
"#
        )
        .unwrap();
    }
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("backend.toml"), manifest).unwrap();
}

impl Rig {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        write_backend(root.path(), "Qwen", &[TRANSCRIPTION]);
        write_backend(root.path(), "Whisper", &[TRANSCRIPTION]);
        write_backend(root.path(), "Cleaner", &[POST_PROCESSOR]);
        write_backend(root.path(), "Kokoro", &[SYNTHESIS]);
        write_backend(root.path(), "Piper", &[SYNTHESIS]);
        write_backend(
            root.path(),
            "Everything",
            &[TRANSCRIPTION, POST_PROCESSOR, SYNTHESIS],
        );
        let mut daemon = test_daemon().await;
        // One config for both features, as the daemon has.
        daemon.tts.config = Arc::clone(&daemon.config);
        daemon.config.write().await.backends_dir = Some(root.path().to_string_lossy().into_owned());
        daemon.refresh_backends().await;
        assert_eq!(daemon.all_backends.read().await.len(), 6);
        let rig = Self { daemon, root };
        rig.transcribe_with("Qwen").await;
        rig.post_process_with("Cleaner").await;
        rig.speak_with("Kokoro").await;
        rig
    }

    async fn transcribe_with(&self, name: &str) {
        let mut config = self.daemon.config.write().await;
        config.update_active_backend(dir_of(name));
        config.update_preferred_model(model_of(name, TRANSCRIPTION), source_of(name));
        *self.daemon.active_backend.write().await = Some(dir_of(name));
    }

    async fn post_process_with(&self, name: &str) {
        self.daemon
            .config
            .write()
            .await
            .enable_post_processor(model_of(name, POST_PROCESSOR), source_of(name));
    }

    async fn speak_with(&self, name: &str) {
        let mut config = self.daemon.config.write().await;
        config.update_synthesis_backend(dir_of(name));
        config.update_synthesis_model(model_of(name, SYNTHESIS), source_of(name));
        *self.daemon.tts.active_backend.write().await = Some(dir_of(name));
    }

    /// A take with the microphone open, until its claim is dropped.
    fn record(&self) -> Claim<'_> {
        let (claim, _cancelled) = self.daemon.recording.reserve().expect("no take yet");
        let _stop = claim.start().expect("not cancelled");
        claim
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.root.path().join(dir_of(name))
    }

    /// `DELETE /backend/{source}`: its status and body.
    async fn uninstall(&self, name: &str) -> (StatusCode, Value) {
        // The state holds the registry's client, which is not asked anything.
        crate::install_crypto_provider();
        let daemon = Arc::new(self.daemon.clone());
        let auth = Auth::load(AuthConfig {
            dialog: ConsentDialog {
                product: &super_voice_shared::SUPER_VOICE,
                describe_scopes: super_voice_shared::consent::permissions_for_scopes,
            },
            secrets: daemon.secrets.clone(),
            resource_manager: Arc::clone(&daemon.resource_manager),
            allowed_origins: Vec::new(),
        });
        let source = urlencoding::encode(&source_of(name)).into_owned();
        let answer = uninstall_backend(State(AppState::new(daemon, auth)), AxumPath(source)).await;
        let status = answer.status();
        let body = axum::body::to_bytes(answer.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    /// Whether the catalogs of both features and the whole one list `name`.
    async fn listed(&self, name: &str) -> bool {
        let source = source_of(name);
        let mut listed = false;
        for catalog in [
            &self.daemon.all_backends,
            &self.daemon.backends,
            &self.daemon.tts.backends,
        ] {
            listed |= catalog.read().await.iter().any(|b| b.source == source);
        }
        listed
    }

    /// Uninstall `name`, which nothing under way uses, and check that it is
    /// gone and the rest is not. The answer.
    async fn goes(&self, name: &str) -> Value {
        let before = self.daemon.all_backends.read().await.len();
        let (status, body) = self.uninstall(name).await;
        assert_eq!(status, StatusCode::OK, "{name}: {body}");
        assert_eq!(body["uninstalled"], true, "{body}");
        assert!(!self.dir(name).exists(), "{name}'s folder is still there");
        assert!(!self.listed(name).await, "{name} is still listed");
        assert_eq!(self.daemon.all_backends.read().await.len(), before - 1);
        assert!(!self.daemon.uninstalling.contains(&source_of(name)));
        body
    }

    /// Uninstall `name`, which `under_way` uses, and check that it is refused
    /// and stays as it was.
    async fn stays(&self, name: &str, under_way: &str) {
        let (status, body) = self.uninstall(name).await;
        assert_eq!(status, StatusCode::CONFLICT, "{name}: {body}");
        assert_eq!(body["error_code"], "backend_busy", "{body}");
        let message = body["message"].as_str().expect("a message");
        assert!(message.contains(name), "names the backend: {message}");
        assert!(
            message.contains(under_way),
            "says {under_way} is under way: {message}"
        );
        assert!(self.dir(name).join("backend.toml").exists());
        assert!(self.listed(name).await, "{name} is no longer listed");
        assert!(!self.daemon.uninstalling.contains(&source_of(name)));
    }
}

/// A transcription model that answers nothing: only the slot it fills
/// matters.
struct Silent(ModelInfoData);

impl ModelInfo for Silent {
    fn info(&self) -> &ModelInfoData {
        &self.0
    }
}
impl ModelState for Silent {
    fn device(&self) -> String {
        "cpu".to_string()
    }
}
#[async_trait::async_trait]
impl Transcribe for Silent {
    async fn transcribe_audio(
        &mut self,
        _audio: &[f32],
        _sample_rate: u32,
        _language: Option<&str>,
        _extra: Option<&ExtraContext>,
    ) -> anyhow::Result<String> {
        Ok(String::new())
    }
}

/// The transcription model of `name`, as a load gives it.
async fn transcription_of(daemon: &SuperSTTDaemon, name: &str) -> LoadedModel {
    let definition = daemon
        .find_model_definition(&source_of(name), &model_of(name, TRANSCRIPTION))
        .await
        .expect("installed");
    let info = ModelInfoData::new(
        definition.name.clone(),
        definition.source.clone(),
        true,
        false,
        Duration::from_secs(1),
    );
    LoadedModel {
        definition,
        instance: Box::new(Silent(info)),
    }
}

/// Load the transcription model of `name` in stage 1.
async fn load_transcription(daemon: &SuperSTTDaemon, name: &str) {
    let model = transcription_of(daemon, name).await;
    put_model(&daemon.model, model).await;
}

/// Wait until `statuses` says a model is loading.
async fn loading(statuses: &mut AnyReceiver) {
    let next = tokio::time::timeout(Duration::from_secs(5), statuses.recv_json());
    let (_, status) = next.await.expect("a load begins").expect("the bus is open");
    assert_eq!(status["status"], "loading_model", "{status}");
}

/// The reported case: Whisper was installed and selected for nothing, and a
/// reply being read aloud by Kokoro kept it from being uninstalled.
#[tokio::test]
async fn an_unused_backend_goes_while_speech_plays() {
    let rig = Rig::new().await;
    let _speech = rig.daemon.tts.speech.claim_for_test("utt_1");

    let answer = rig.goes("Whisper").await;

    assert_eq!(answer["was_active"], false);
    assert_eq!(answer["was_post_processor"], false);
    assert_eq!(answer["was_synthesis"], false);
    assert_eq!(
        rig.daemon.tts.speech.current().as_deref(),
        Some("utt_1"),
        "the speech goes on"
    );
    assert!(rig.listed("Kokoro").await, "the backend speaking stays");
    rig.goes("Piper").await;
}

#[tokio::test]
async fn an_unused_backend_goes_during_a_recording() {
    let rig = Rig::new().await;
    let _take = rig.record();

    rig.goes("Whisper").await;
    rig.goes("Piper").await;

    assert!(rig.daemon.recording.is_capturing(), "the take goes on");
    for used in ["Qwen", "Cleaner"] {
        assert!(rig.listed(used).await, "{used} stays");
    }
    let config = rig.daemon.config.read().await;
    assert_eq!(config.transcription.preferred_source, source_of("Qwen"));
    assert_eq!(config.post_processor.source, source_of("Cleaner"));
}

/// A take uses its transcription backend and its post-processor from the
/// moment it is asked for, its models loaded or not.
#[tokio::test]
async fn what_a_recording_uses_stays() {
    let rig = Rig::new().await;
    let (starting, _cancelled) = rig.daemon.recording.reserve().expect("no take yet");
    rig.stays("Qwen", "recording").await;
    rig.stays("Cleaner", "recording").await;
    drop(starting);

    let take = rig.record();
    rig.stays("Qwen", "recording").await;
    rig.stays("Cleaner", "recording").await;
    // Being transcribed: the microphone is closed, and the take goes on.
    take.capture_ended();
    rig.stays("Qwen", "recording").await;
    rig.stays("Cleaner", "recording").await;
    drop(take);

    assert_eq!(rig.goes("Qwen").await["was_active"], true);
    assert_eq!(rig.goes("Cleaner").await["was_post_processor"], true);
}

#[tokio::test]
async fn the_backend_speaking_stays() {
    let rig = Rig::new().await;
    let speech = rig.daemon.tts.speech.claim_for_test("utt_1");
    rig.stays("Kokoro", "speech").await;
    drop(speech);

    assert_eq!(rig.goes("Kokoro").await["was_synthesis"], true);
}

/// Speech asked for and not yet playing uses its backend: one waiting for
/// its model, and one held until the take ends.
#[tokio::test]
async fn the_backend_speech_waits_for_stays() {
    let rig = Rig::new().await;
    let ticket = rig.daemon.tts.speech.arrival();
    let waiting = rig.daemon.tts.speech.announce(ticket);
    rig.stays("Kokoro", "speech").await;
    rig.goes("Whisper").await;
    drop(waiting);

    let take = rig.record();
    let answer = rig.daemon.tts.handle_speak("A reply.".to_string()).await;
    assert_eq!(
        answer.message.as_deref(),
        Some("held until the recording ends")
    );
    rig.stays("Kokoro", "speech").await;
    rig.goes("Piper").await;
    drop(take);
}

/// A backend selected for a stage goes when nothing under way runs that
/// stage, and the stage is emptied as it is when the daemon is quiet.
#[tokio::test]
async fn a_backend_of_a_stage_not_running_goes() {
    let rig = Rig::new().await;
    let speech = rig.daemon.tts.speech.claim_for_test("utt_1");
    assert_eq!(rig.goes("Qwen").await["was_active"], true);
    assert_eq!(rig.goes("Cleaner").await["was_post_processor"], true);
    assert_eq!(rig.daemon.tts.speech.current().as_deref(), Some("utt_1"));
    drop(speech);

    let take = rig.record();
    assert_eq!(rig.goes("Kokoro").await["was_synthesis"], true);
    drop(take);

    assert_eq!(*rig.daemon.active_backend.read().await, None);
    assert_eq!(*rig.daemon.tts.active_backend.read().await, None);
    let config = rig.daemon.config.read().await;
    assert!(config.transcription.preferred_source.is_empty());
    assert!(config.post_processor.source.is_empty());
    assert!(config.synthesis.preferred_source.is_empty());
}

/// A post-processor switched off is not in the take's way, and its selection
/// goes with it: the take does not keep the stage pointed at a folder that is
/// gone.
#[tokio::test]
async fn a_post_processor_switched_off_goes_during_a_recording() {
    let rig = Rig::new().await;
    rig.daemon.config.write().await.disable_post_processor();
    let _take = rig.record();

    let answer = rig.goes("Cleaner").await;

    assert_eq!(answer["was_post_processor"], true);
    assert!(
        rig.daemon
            .config
            .read()
            .await
            .post_processor
            .source
            .is_empty()
    );
}

/// A backend that serves several stages is in use while any of them is.
#[tokio::test]
async fn a_backend_of_several_stages_stays_while_one_runs() {
    let rig = Rig::new().await;
    rig.speak_with("Everything").await;
    rig.post_process_with("Everything").await;
    let take = rig.record();
    rig.stays("Everything", "recording").await;
    drop(take);

    let speech = rig.daemon.tts.speech.claim_for_test("utt_1");
    rig.stays("Everything", "speech").await;
    drop(speech);

    let answer = rig.goes("Everything").await;
    assert_eq!(answer["was_active"], false);
    assert_eq!(answer["was_post_processor"], true);
    assert_eq!(answer["was_synthesis"], true);
}

/// What a take runs is the model in the slot, whatever the setting says: a
/// switch asked for just before the take records its choice first and takes
/// the old model out after.
#[tokio::test]
async fn the_loaded_model_counts_and_not_only_the_selected_one() {
    let rig = Rig::new().await;
    load_transcription(&rig.daemon, "Whisper").await;
    let _take = rig.record();

    rig.stays("Whisper", "recording").await;
    // The stage loads it next, and the take goes on with it.
    rig.stays("Qwen", "recording").await;
}

/// A backend that is not installed is told so, whatever is under way.
#[tokio::test]
async fn an_unknown_backend_is_not_found_during_a_recording() {
    let rig = Rig::new().await;
    let _take = rig.record();

    let (status, body) = rig.uninstall("Missing").await;

    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error_code"], "not_found");
}

/// No recording starts on a backend being uninstalled, whether its model is
/// in memory or loads on demand: it is refused before it captures, rather
/// than lose what the user says.
#[tokio::test]
async fn no_recording_starts_on_a_backend_being_uninstalled() {
    let rig = Rig::new().await;
    rig.daemon.config.write().await.idle_unload.after_secs = 30;
    for in_memory in [false, true] {
        if in_memory {
            load_transcription(&rig.daemon, "Qwen").await;
        }
        let leaving = rig.daemon.begin_uninstall(&source_of("Qwen")).await;
        assert!(leaving.is_ok(), "nothing is under way");
        assert!(
            rig.daemon.load_for_recording().await.is_none(),
            "a recording started, its model in memory: {in_memory}"
        );
        drop(leaving);

        let other = rig.daemon.begin_uninstall(&source_of("Whisper")).await;
        assert!(other.is_ok(), "nothing is under way");
        assert!(rig.daemon.load_for_recording().await.is_some());
    }
}

/// No stage loads a model of a backend being uninstalled.
#[tokio::test]
async fn no_model_of_a_backend_being_uninstalled_loads() {
    let rig = Rig::new().await;
    for name in ["Qwen", "Cleaner", "Kokoro"] {
        let _leaving = rig.daemon.begin_uninstall(&source_of(name)).await;
        let load = match name {
            "Qwen" => {
                let stage = rig.daemon.stage(PipelineStage::Transcription);
                stage.load_selected().await
            }
            "Cleaner" => {
                let stage = rig.daemon.stage(PipelineStage::PostProcessor);
                stage.load_selected().await
            }
            _ => rig.daemon.tts.stage().load_selected().await,
        };
        let Load::Failed { error, .. } = load else {
            panic!("{name}: {load:?}");
        };
        assert_eq!(error.to_string(), format!("{name} is being uninstalled"));
    }
}

/// A backend whose model is loading goes once the load has ended and its
/// model is out: nothing runs from a folder that is gone.
#[tokio::test]
async fn uninstalling_waits_for_a_load_from_the_backend() {
    let rig = Rig::new().await;
    let (finish, finished) = tokio::sync::oneshot::channel::<()>();
    let model = transcription_of(&rig.daemon, "Qwen").await;
    let name = model_of("Qwen", TRANSCRIPTION);
    rig.daemon.scripted_loads.push(&name, async move {
        let _ = finished.await;
        Ok(model)
    });
    let mut statuses = rig.daemon.events.subscribe(Topic::DaemonStatusChanged);
    let stage = rig.daemon.stage(PipelineStage::Transcription);
    let load = tokio::spawn(async move { stage.load_selected().await });
    loading(&mut statuses).await;

    let uninstall = rig.uninstall("Qwen");
    tokio::pin!(uninstall);
    let early = tokio::time::timeout(Duration::from_millis(100), &mut uninstall).await;
    assert!(early.is_err(), "answered before the load ended: {early:?}");
    assert!(rig.dir("Qwen").exists(), "its folder went under the load");
    finish.send(()).expect("the load waits");

    let (status, body) = uninstall.await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!rig.dir("Qwen").exists());
    assert!(rig.daemon.model.read().await.is_none(), "still loaded");
    assert!(matches!(load.await, Ok(Load::Loaded { .. })));
}

/// Speech made for a client to keep uses its backend from the request on, its
/// model still loading.
#[tokio::test]
async fn the_backend_making_speech_to_keep_stays() {
    let rig = Rig::new().await;
    rig.daemon.config.write().await.idle_unload.after_secs = 30;
    let (finish, finished) = tokio::sync::oneshot::channel::<()>();
    let name = model_of("Kokoro", SYNTHESIS);
    rig.daemon.tts.scripted_loads.push(&name, async move {
        let _ = finished.await;
        anyhow::bail!("no such model")
    });
    let mut statuses = rig.daemon.tts.events.subscribe(Topic::DaemonStatusChanged);
    let tts = rig.daemon.tts.clone();
    let clip = tokio::spawn(async move { tts.handle_synthesize("Hello there.").await });
    loading(&mut statuses).await;

    tokio::time::timeout(Duration::from_secs(5), rig.stays("Kokoro", "speech"))
        .await
        .expect("it waited for the load instead of being refused");
    rig.goes("Whisper").await;

    finish.send(()).expect("the load waits");
    assert!(clip.await.expect("no panic").is_err());
    rig.goes("Kokoro").await;
}
