// SPDX-License-Identifier: GPL-3.0-only
//! The daemon's own handlers and the engine's loads, on paused time, with
//! made-up models that take as long to load as a test says, and a notifier
//! that keeps what it is asked to show.

use super::{End, ReadyNotices, Running};
use crate::daemon::device_management::PipelineStage;
use crate::daemon::test_fixtures::{install_backends, openai_backend, transcription_model};
use crate::daemon::types::{SuperSTTDaemon, test_daemon};
use crate::output::notification::Notifier;
use std::sync::Arc;
use std::time::Duration;
use super_engine_daemon::stage::StageExt;
use super_voice_registry_types::manifest::{Device, ModelRole, VoiceModel};
use super_voice_shared::models::notification_method::NotificationMethod;
use tokio::time::sleep;

pub(crate) const SOURCE: &str = "github.com/super-stt/local";
pub(crate) const TRANSCRIBER: &str = "voxtral-mini";
pub(crate) const OTHER_TRANSCRIBER: &str = "whisper-large";
pub(crate) const TIDY: &str = "tidy";
const OTHER_TIDY: &str = "s1-mini";
pub(crate) const VOICE: &str = "kokoro-82m";

type Sent = Arc<std::sync::Mutex<Vec<(String, String)>>>;

/// A model that does nothing but say where it runs.
struct Fake {
    stt: crate::stt_models::transcribe::ModelInfoData,
    tts: crate::tts::tts_models::synthesize::ModelInfoData,
    device: &'static str,
}

impl Fake {
    fn new(name: &str, device: &'static str) -> Self {
        let second = Duration::from_secs(1);
        Self {
            stt: crate::stt_models::transcribe::ModelInfoData::new(
                name, SOURCE, true, true, second,
            ),
            tts: crate::tts::tts_models::synthesize::ModelInfoData::new(
                name, SOURCE, true, true, second,
            ),
            device,
        }
    }
}

impl crate::stt_models::transcribe::ModelInfo for Fake {
    fn info(&self) -> &crate::stt_models::transcribe::ModelInfoData {
        &self.stt
    }
}

impl crate::stt_models::transcribe::ModelState for Fake {
    fn device(&self) -> String {
        self.device.to_string()
    }
}

#[async_trait::async_trait]
impl crate::stt_models::transcribe::Transcribe for Fake {
    async fn transcribe_audio(
        &mut self,
        _audio: &[f32],
        _sample_rate: u32,
        _language: Option<&str>,
        _extra: Option<&super_voice_shared::models::contexts::ExtraContext>,
    ) -> anyhow::Result<String> {
        Ok(String::new())
    }
}

impl crate::tts::tts_models::synthesize::ModelInfo for Fake {
    fn info(&self) -> &crate::tts::tts_models::synthesize::ModelInfoData {
        &self.tts
    }
}

impl crate::tts::tts_models::synthesize::ModelState for Fake {
    fn device(&self) -> String {
        self.device.to_string()
    }
}

#[async_trait::async_trait]
impl crate::tts::tts_models::synthesize::Synthesize for Fake {
    async fn synthesize(
        &self,
        _request: &crate::tts::tts_models::v1::SynthesizeRequest<'_>,
        _sink: &mut (dyn crate::tts::tts_models::v1::SynthesisSink + Send),
    ) -> anyhow::Result<()> {
        Ok(())
    }
}

/// A daemon with one backend serving every model above, all of them running
/// on the CPU or a GPU, and what its two features' notices showed.
pub(crate) struct Rig {
    pub(crate) daemon: SuperSTTDaemon,
    stt: Sent,
    tts: Sent,
}

impl Rig {
    pub(crate) async fn new() -> Self {
        let daemon = test_daemon().await;
        let model = |name: &str, role| {
            let mut model = transcription_model(SOURCE);
            model.name = name.to_string();
            model.supported_devices = vec![Device::Cpu, Device::Gpu];
            model.product = VoiceModel::new(role);
            model
        };
        let mut backend = openai_backend(
            SOURCE,
            vec![
                model(TRANSCRIBER, ModelRole::Transcription),
                model(OTHER_TRANSCRIBER, ModelRole::Transcription),
                model(TIDY, ModelRole::PostProcessor),
                model(OTHER_TIDY, ModelRole::PostProcessor),
                model(VOICE, ModelRole::Synthesis),
            ],
            None,
        );
        backend.secrets.clear();
        install_backends(&daemon, vec![backend]).await;

        let (notifier, stt) = Notifier::fake(false);
        daemon.ready.send_through(notifier).await;
        let (notifier, tts) = Notifier::fake(false);
        daemon.tts.ready.send_through(notifier).await;
        Self { daemon, stt, tts }
    }

    /// With `TRANSCRIBER` selected, as in a config saved before.
    pub(crate) async fn transcribing(self) -> Self {
        let mut config = self.daemon.config.write().await;
        config.update_preferred_model(TRANSCRIBER.into(), SOURCE.into());
        drop(config);
        self
    }

    /// With `TIDY` selected too.
    pub(crate) async fn tidying(self) -> Self {
        let mut config = self.daemon.config.write().await;
        config.enable_post_processor(TIDY.into(), SOURCE.into());
        drop(config);
        self
    }

    /// The next load of `model` takes `secs`, and runs it on `device`.
    pub(crate) fn loads(&self, model: &str, secs: u64, device: &'static str) {
        self.script(model, secs, Ok(device));
    }

    /// The next load of `model` fails after `secs`.
    pub(crate) fn fails(&self, model: &str, secs: u64) {
        self.script(model, secs, Err("out of memory"));
    }

    fn script(&self, model: &str, secs: u64, end: Result<&'static str, &'static str>) {
        let name = model.to_string();
        let takes = Duration::from_secs(secs);
        if model == VOICE {
            let backends = Arc::clone(&self.daemon.tts.backends);
            self.daemon.tts.scripted_loads.push(model, async move {
                sleep(takes).await;
                let device = end.map_err(|e| anyhow::anyhow!(e))?;
                let definition = backends.read().await[0]
                    .models
                    .iter()
                    .find(|m| m.name == name)
                    .expect("a model of the fixture")
                    .clone();
                Ok(crate::tts::daemon::types::LoadedModel::new(
                    definition,
                    Box::new(Fake::new(&name, device)),
                ))
            });
            return;
        }
        let backends = Arc::clone(&self.daemon.backends);
        self.daemon.scripted_loads.push(model, async move {
            sleep(takes).await;
            let device = end.map_err(|e| anyhow::anyhow!(e))?;
            let definition = backends.read().await[0]
                .models
                .iter()
                .find(|m| m.name == name)
                .expect("a model of the fixture")
                .clone();
            Ok(crate::daemon::types::LoadedModel {
                definition,
                instance: Box::new(Fake::new(&name, device)),
            })
        });
    }

    /// Start, and wait for every selected model.
    async fn start(&self) {
        let loads = self.daemon.load_at_startup().await;
        loads.await.expect("the loads end");
    }

    async fn transcribe_with(&self, model: &str) {
        let response = self
            .daemon
            .handle_set_model(model.into(), SOURCE.into())
            .await;
        assert_eq!(response.status, "success", "{:?}", response.message);
    }

    async fn tidy_with(&self, model: &str) {
        let response = self
            .daemon
            .handle_set_post_processor(model.into(), SOURCE.into())
            .await;
        assert_eq!(response.status, "success", "{:?}", response.message);
    }

    /// What speech to text's notices showed, once any on its way is out.
    async fn said(&self) -> Vec<(String, String)> {
        sleep(Duration::from_millis(1)).await;
        self.stt.lock().unwrap().clone()
    }

    /// Speech to text's bodies.
    async fn bodies(&self) -> Vec<String> {
        self.said()
            .await
            .into_iter()
            .map(|(_, body)| body)
            .collect()
    }

    /// Wait for any notice on its way, and forget those shown so far: the
    /// ones the loads that set a test up sent.
    async fn forget(&self) {
        sleep(Duration::from_millis(1)).await;
        self.stt.lock().unwrap().clear();
        self.tts.lock().unwrap().clear();
    }

    /// Unload speech to text's models as if nothing had used them for long.
    async fn fall_asleep(&self) {
        self.daemon.config.write().await.idle_unload.after_secs = 60;
        self.daemon.model.backdate(Duration::from_secs(120));
        self.daemon
            .post_processor
            .backdate(Duration::from_secs(120));
        self.daemon.all_stages().unload_idle().await;
        assert!(self.daemon.model.read().await.is_none());
        assert!(self.daemon.post_processor.read().await.is_none());
        self.forget().await;
    }

    /// What text to speech's notices showed.
    async fn said_by_tts(&self) -> Vec<(String, String)> {
        sleep(Duration::from_millis(1)).await;
        self.tts.lock().unwrap().clone()
    }
}

fn running(model: &str, device: &str) -> Running {
    Running {
        model: model.to_string(),
        device: device.to_string(),
    }
}

fn speech_to_text(body: &str) -> Vec<(String, String)> {
    vec![("Speech to text is ready".to_string(), body.to_string())]
}

fn text_to_speech(body: &str) -> Vec<(String, String)> {
    vec![("Text to speech is ready".to_string(), body.to_string())]
}

// ---------------------------------------------------------------------------
// 1, 2: what it says, and after what.
// ---------------------------------------------------------------------------

/// A start that loads the saved models says each feature is ready, with the
/// model and where it runs.
#[tokio::test(start_paused = true)]
async fn a_start_says_each_feature_is_ready() {
    let rig = Rig::new().await.transcribing().await;
    rig.daemon
        .tts
        .config
        .write()
        .await
        .update_synthesis_model(VOICE.into(), SOURCE.into());
    rig.loads(TRANSCRIBER, 30, "Vulkan(0)");
    rig.loads(VOICE, 12, "cpu");

    rig.start().await;

    assert_eq!(rig.said().await, speech_to_text("voxtral-mini on Vulkan"));
    assert_eq!(rig.said_by_tts().await, text_to_speech("kokoro-82m on CPU"));
}

/// So does a switch to another model, of either feature.
#[tokio::test(start_paused = true)]
async fn a_model_switch_says_the_feature_is_ready() {
    let rig = Rig::new().await;
    rig.loads(TRANSCRIBER, 8, "cuda:0");
    rig.transcribe_with(TRANSCRIBER).await;
    assert_eq!(rig.said().await, speech_to_text("voxtral-mini on CUDA"));

    rig.loads(VOICE, 8, "cpu");
    let response = rig
        .daemon
        .tts
        .handle_set_model(VOICE.into(), SOURCE.into())
        .await;
    assert_eq!(response.status, "success", "{:?}", response.message);
    assert_eq!(rig.said_by_tts().await, text_to_speech("kokoro-82m on CPU"));
    assert_eq!(rig.said().await.len(), 1, "speech to text did nothing");
}

/// And so does moving a model to another framework. The body says where it
/// ended up, not where it was asked to go.
#[tokio::test(start_paused = true)]
async fn a_device_change_says_the_feature_is_ready() {
    let rig = Rig::new().await;
    rig.loads(TRANSCRIBER, 1, "Vulkan(0)");
    rig.transcribe_with(TRANSCRIBER).await;
    rig.forget().await;
    rig.loads(TRANSCRIBER, 9, "cpu");

    let response = rig
        .daemon
        .handle_set_model_device(
            PipelineStage::Transcription,
            TRANSCRIBER.into(),
            "cpu".into(),
        )
        .await;
    assert_eq!(response.status, "success", "{:?}", response.message);
    assert_eq!(rig.said().await, speech_to_text("voxtral-mini on CPU"));

    rig.loads(VOICE, 1, "Vulkan(0)");
    rig.daemon
        .tts
        .handle_set_model(VOICE.into(), SOURCE.into())
        .await;
    rig.forget().await;
    rig.loads(VOICE, 9, "cpu");
    let response = rig
        .daemon
        .tts
        .handle_set_model_device(VOICE.into(), "cpu".into())
        .await;
    assert_eq!(response.status, "success", "{:?}", response.message);
    assert_eq!(rig.said_by_tts().await, text_to_speech("kokoro-82m on CPU"));
}

/// A request the client gave up on still loads the model, so it still ends
/// with the notice: the user may have closed the app to wait.
#[tokio::test(start_paused = true)]
async fn a_request_dropped_midway_still_says_the_feature_is_ready() {
    let rig = Rig::new().await;
    rig.loads(TRANSCRIBER, 20, "cpu");

    let dropped = tokio::time::timeout(
        Duration::from_secs(3),
        rig.daemon
            .handle_set_model(TRANSCRIBER.into(), SOURCE.into()),
    )
    .await;
    assert!(
        dropped.is_err(),
        "the load takes longer than the client waits"
    );
    sleep(Duration::from_secs(20)).await;

    assert_eq!(rig.said().await, speech_to_text("voxtral-mini on CPU"));
}

/// Loading a model again after the user unloaded it is their choice to wait,
/// as a switch is.
#[tokio::test(start_paused = true)]
async fn a_load_after_an_unload_says_the_feature_is_ready() {
    let rig = Rig::new().await;
    rig.loads(TRANSCRIBER, 1, "cpu");
    rig.transcribe_with(TRANSCRIBER).await;
    rig.forget().await;
    rig.daemon.handle_unload_active_model().await;
    assert_eq!(rig.said().await, []);

    rig.loads(TRANSCRIBER, 10, "cpu");
    rig.transcribe_with(TRANSCRIBER).await;

    assert_eq!(rig.said().await, speech_to_text("voxtral-mini on CPU"));
}

/// Every framework goes by its name, and an online model by what it is. A
/// name comes from a backend's manifest, so no markup in it gets through.
#[test]
fn the_body_names_the_model_and_where_it_runs() {
    let body = |model: &str, device: &str| super::body(&[running(model, device)]);
    assert_eq!(body("m", "cpu"), "m on CPU");
    assert_eq!(body("m", "cuda"), "m on CUDA");
    assert_eq!(body("m", "rocm"), "m on ROCm");
    assert_eq!(body("m", "metal"), "m on Metal");
    assert_eq!(body("m", "vulkan"), "m on Vulkan");
    assert_eq!(body("nova-3", "remote"), "nova-3, online");
    #[cfg(target_os = "linux")]
    assert_eq!(body("<a>m</a>\n", "cpu"), "&lt;a&gt;m&lt;/a&gt; on CPU");
}

/// Two models on one framework share it, and two on different ones each
/// name their own.
#[test]
fn the_body_names_two_models() {
    let body = |first: &str, second: &str| {
        super::body(&[running("qwen3-asr-0.6b", first), running("s1-mini", second)])
    };
    assert_eq!(
        body("vulkan", "vulkan"),
        "qwen3-asr-0.6b and s1-mini on Vulkan"
    );
    assert_eq!(
        body("vulkan", "cpu"),
        "qwen3-asr-0.6b on Vulkan, s1-mini on CPU"
    );
    assert_eq!(
        body("remote", "remote"),
        "qwen3-asr-0.6b and s1-mini, online"
    );
    assert_eq!(
        body("remote", "cpu"),
        "qwen3-asr-0.6b online, s1-mini on CPU"
    );
    assert_eq!(
        body("cuda", "remote"),
        "qwen3-asr-0.6b on CUDA, s1-mini online"
    );
}

// ---------------------------------------------------------------------------
// 3: once, when the whole feature is ready.
// ---------------------------------------------------------------------------

/// Speech to text waits for post-processing, whichever of the two is last,
/// and is said once, naming both.
#[tokio::test(start_paused = true)]
async fn speech_to_text_waits_for_post_processing() {
    for (transcriber, tidy) in [(6, 25), (25, 6)] {
        let rig = Rig::new().await.transcribing().await.tidying().await;
        rig.loads(TRANSCRIBER, transcriber, "vulkan");
        rig.loads(TIDY, tidy, "cpu");
        let loads = rig.daemon.load_at_startup().await;

        sleep(Duration::from_secs(15)).await;
        assert_eq!(rig.said().await, [], "one of the two is still loading");

        loads.await.expect("the loads end");
        assert_eq!(
            rig.said().await,
            speech_to_text("voxtral-mini on Vulkan, tidy on CPU")
        );
    }
}

/// Loading the post-processor alone makes speech to text ready again, so it
/// is said, however short the load, and it names both models.
#[tokio::test(start_paused = true)]
async fn a_post_processor_switch_names_both_models() {
    let rig = Rig::new().await;
    rig.loads(TRANSCRIBER, 1, "vulkan");
    rig.transcribe_with(TRANSCRIBER).await;
    rig.forget().await;
    rig.loads(TIDY, 2, "vulkan");
    rig.tidy_with(TIDY).await;

    assert_eq!(
        rig.said().await,
        speech_to_text("voxtral-mini and tidy on Vulkan")
    );
}

/// The post-processor is picked first and takes over a minute. Meanwhile the
/// user picks another transcription backend and a model of it, which is up
/// in two seconds. One notice, when the post-processor is in.
#[tokio::test(start_paused = true)]
async fn a_transcription_model_switched_under_a_long_post_processor_load_is_said_once() {
    let rig = Rig::new().await;
    rig.daemon
        .config
        .write()
        .await
        .update_active_backend("another".into());
    *rig.daemon.active_backend.write().await = Some("another".into());
    rig.loads(TIDY, 77, "vulkan");
    rig.loads(TRANSCRIBER, 2, "vulkan");

    tokio::join!(rig.tidy_with(TIDY), async {
        sleep(Duration::from_secs(5)).await;
        let response = rig.daemon.handle_set_active_backend(SOURCE.into()).await;
        assert_eq!(response.status, "success", "{:?}", response.message);
        sleep(Duration::from_secs(1)).await;
        rig.transcribe_with(TRANSCRIBER).await;
        sleep(Duration::from_secs(30)).await;
        assert_eq!(rig.said().await, [], "the post-processor is still loading");
    });

    assert_eq!(
        rig.said().await,
        speech_to_text("voxtral-mini and tidy on Vulkan")
    );
}

/// A model loading again for a changed option holds the notice back, though
/// nobody asked for that load: the feature isn't ready until it is in.
#[tokio::test(start_paused = true)]
async fn a_reload_under_way_holds_the_notice_back() {
    let rig = Rig::new().await;
    rig.loads(TIDY, 1, "cpu");
    rig.tidy_with(TIDY).await;
    rig.loads(TIDY, 20, "cpu");
    rig.loads(TRANSCRIBER, 10, "cpu");

    let (_, said_midway, _) = tokio::join!(
        rig.daemon.handle_reload_post_processor(),
        async {
            sleep(Duration::from_secs(15)).await;
            rig.bodies().await
        },
        rig.transcribe_with(TRANSCRIBER),
    );

    assert!(said_midway.is_empty(), "{said_midway:?}");
    assert_eq!(rig.bodies().await, ["voxtral-mini and tidy on CPU"]);
}

/// A post-processor asleep while idle doesn't hold the notice back: the next
/// dictation wakes it, and the app shows it as ready.
#[tokio::test(start_paused = true)]
async fn a_sleeping_post_processor_counts_as_ready() {
    let rig = Rig::new().await;
    rig.loads(TIDY, 1, "cpu");
    rig.tidy_with(TIDY).await;
    rig.fall_asleep().await;

    rig.loads(TRANSCRIBER, 10, "cpu");
    rig.transcribe_with(TRANSCRIBER).await;

    assert_eq!(rig.bodies().await, ["voxtral-mini on CPU"]);
}

// ---------------------------------------------------------------------------
// 4: however short the load, and only for a load.
// ---------------------------------------------------------------------------

/// A load too short to look away from is said too: at a start, for a switch
/// of either feature, and for a device change.
#[tokio::test(start_paused = true)]
async fn a_short_load_is_said_too() {
    let rig = Rig::new().await.transcribing().await;
    rig.loads(TRANSCRIBER, 0, "cpu");
    rig.start().await;
    assert_eq!(rig.bodies().await, ["voxtral-mini on CPU"]);

    rig.forget().await;
    rig.loads(OTHER_TRANSCRIBER, 1, "vulkan");
    rig.transcribe_with(OTHER_TRANSCRIBER).await;
    assert_eq!(rig.bodies().await, ["whisper-large on Vulkan"]);

    rig.forget().await;
    rig.loads(OTHER_TRANSCRIBER, 1, "cpu");
    let response = rig
        .daemon
        .handle_set_model_device(
            PipelineStage::Transcription,
            OTHER_TRANSCRIBER.into(),
            "cpu".into(),
        )
        .await;
    assert_eq!(response.status, "success", "{:?}", response.message);
    assert_eq!(rig.bodies().await, ["whisper-large on CPU"]);

    rig.loads(VOICE, 1, "cpu");
    rig.daemon
        .tts
        .handle_set_model(VOICE.into(), SOURCE.into())
        .await;
    assert_eq!(rig.said_by_tts().await, text_to_speech("kokoro-82m on CPU"));
}

/// Picking the model already up loads nothing, so there is nothing to say,
/// whichever stage it is.
#[tokio::test(start_paused = true)]
async fn picking_the_model_already_up_says_nothing() {
    let rig = Rig::new().await;
    rig.loads(TRANSCRIBER, 1, "cpu");
    rig.transcribe_with(TRANSCRIBER).await;
    rig.loads(TIDY, 1, "cpu");
    rig.tidy_with(TIDY).await;
    rig.loads(VOICE, 1, "cpu");
    let voice = || rig.daemon.tts.handle_set_model(VOICE.into(), SOURCE.into());
    voice().await;
    rig.forget().await;

    rig.transcribe_with(TRANSCRIBER).await;
    rig.tidy_with(TIDY).await;
    voice().await;

    assert_eq!(rig.said().await, []);
    assert_eq!(rig.said_by_tts().await, []);
}

/// A start with nothing selected, or with its model in already, loads
/// nothing and says nothing.
#[tokio::test(start_paused = true)]
async fn a_start_that_loads_nothing_says_nothing() {
    let rig = Rig::new().await;
    rig.start().await;
    assert_eq!(rig.said().await, []);

    rig.loads(TRANSCRIBER, 1, "cpu");
    rig.transcribe_with(TRANSCRIBER).await;
    rig.forget().await;
    rig.start().await;
    assert_eq!(rig.said().await, []);
    assert_eq!(rig.said_by_tts().await, []);
}

/// A dictation that comes right after the start can load the model before
/// the start does. The start still ends with the model in.
#[tokio::test(start_paused = true)]
async fn a_start_overtaken_by_a_dictation_says_the_feature_is_ready() {
    let rig = Rig::new().await.transcribing().await;
    rig.daemon.config.write().await.idle_unload.after_secs = 60;
    rig.loads(TRANSCRIBER, 10, "cpu");
    let stage = rig.daemon.stage(PipelineStage::Transcription);
    let dictation = tokio::spawn(async move { stage.ensure_loaded().await });
    sleep(Duration::from_secs(1)).await;

    rig.start().await;

    assert_eq!(dictation.await.unwrap(), Ok(()));
    assert_eq!(rig.bodies().await, ["voxtral-mini on CPU"]);
}

/// A request that loads nothing doesn't take the place of the load the user
/// asked of the stage before it, and one that loads does.
#[tokio::test]
async fn a_newer_load_takes_the_place_of_an_older_one() {
    let notices = ReadyNotices::new(Notifier::fake(true).0);
    let older = notices.ask(2);
    let newer = notices.ask(2);
    assert_eq!(notices.ended(newer, End::Nothing), None);
    assert!(notices.ended(older, End::Up).is_some());

    let older = notices.ask(2);
    let newer = notices.ask(2);
    assert_eq!(
        notices.ended(older, End::Up),
        None,
        "a newer one is loading"
    );
    assert!(notices.ended(newer, End::Up).is_some());

    let older = notices.ask(2);
    let newer = notices.ask(2);
    assert!(notices.ended(newer, End::Up).is_some());
    assert_eq!(notices.ended(older, End::Up), None, "said already");
}

/// Choosing the device of a model that isn't loaded only records it: it says
/// nothing, and the load under way still ends with its notice.
#[tokio::test(start_paused = true)]
async fn a_device_recorded_under_a_load_keeps_its_notice() {
    let rig = Rig::new().await;
    rig.loads(TRANSCRIBER, 1, "cpu");
    rig.transcribe_with(TRANSCRIBER).await;
    rig.forget().await;
    rig.loads(TIDY, 20, "cpu");

    tokio::join!(rig.tidy_with(TIDY), async {
        sleep(Duration::from_secs(5)).await;
        let response = rig
            .daemon
            .handle_set_model_device(
                PipelineStage::PostProcessor,
                OTHER_TIDY.into(),
                "cpu".into(),
            )
            .await;
        assert_eq!(response.status, "success", "{:?}", response.message);
        assert_eq!(rig.said().await, [], "recording a device loads nothing");
    });

    assert_eq!(rig.bodies().await, ["voxtral-mini and tidy on CPU"]);
}

// ---------------------------------------------------------------------------
// 5: never for a wake-up, a failure, or what isn't ready.
// ---------------------------------------------------------------------------

/// A model waking up after an idle unload says nothing, however long it takes.
#[tokio::test(start_paused = true)]
async fn a_wake_up_says_nothing() {
    let rig = Rig::new().await;
    rig.loads(TRANSCRIBER, 1, "cpu");
    rig.transcribe_with(TRANSCRIBER).await;
    rig.fall_asleep().await;

    rig.loads(TRANSCRIBER, 30, "cpu");
    assert_eq!(rig.daemon.ensure_pipeline_loaded().await, Ok(()));

    assert!(rig.daemon.model.read().await.is_some());
    assert_eq!(rig.said().await, []);
}

/// Turning sleep when idle off wakes every model: a wake-up too.
#[tokio::test(start_paused = true)]
async fn turning_sleep_off_says_nothing() {
    let rig = Rig::new().await;
    rig.loads(TRANSCRIBER, 1, "cpu");
    rig.transcribe_with(TRANSCRIBER).await;
    rig.fall_asleep().await;

    rig.loads(TRANSCRIBER, 30, "cpu");
    rig.daemon.handle_set_idle_unload(0).await;
    sleep(Duration::from_secs(40)).await;

    assert!(rig.daemon.model.read().await.is_some());
    assert_eq!(rig.said().await, []);
}

/// A model loaded again in place, for a changed option or key, says nothing.
#[tokio::test(start_paused = true)]
async fn a_reload_in_place_says_nothing() {
    let rig = Rig::new().await;
    rig.loads(TRANSCRIBER, 1, "cpu");
    rig.transcribe_with(TRANSCRIBER).await;
    rig.forget().await;
    rig.loads(TRANSCRIBER, 30, "cpu");

    let response = rig.daemon.handle_reload_active_model().await;

    assert_eq!(response.status, "success", "{:?}", response.message);
    assert_eq!(rig.said().await, []);
}

/// A load that fails says nothing, and neither does the rest of a feature
/// one of whose stages failed, whichever ends last.
#[tokio::test(start_paused = true)]
async fn a_failed_load_says_nothing() {
    let rig = Rig::new().await;
    rig.fails(TRANSCRIBER, 10);
    let response = rig
        .daemon
        .handle_set_model(TRANSCRIBER.into(), SOURCE.into())
        .await;
    assert_eq!(response.status, "error");
    assert_eq!(rig.said().await, []);

    for (transcriber, tidy) in [(10, 25), (25, 10)] {
        let rig = Rig::new().await.transcribing().await.tidying().await;
        rig.loads(TRANSCRIBER, transcriber, "cpu");
        rig.fails(TIDY, tidy);
        rig.start().await;
        assert_eq!(rig.said().await, [], "post-processing isn't ready");
    }
}

/// Nor with sleep when idle on, where a stage that failed to load reads as
/// idle: it would load on the next use, and it never slept.
#[tokio::test(start_paused = true)]
async fn a_failed_stage_is_not_a_sleeping_one() {
    let rig = Rig::new().await.transcribing().await.tidying().await;
    rig.daemon.config.write().await.idle_unload.after_secs = 60;
    rig.loads(TRANSCRIBER, 25, "cpu");
    rig.fails(TIDY, 10);
    rig.start().await;

    assert_eq!(rig.said().await, []);
}

/// A device change that fails puts the model back where it was: the user
/// hears about the failure, not that all is ready.
#[tokio::test(start_paused = true)]
async fn a_failed_device_change_says_nothing() {
    let rig = Rig::new().await;
    rig.loads(TRANSCRIBER, 1, "vulkan");
    rig.transcribe_with(TRANSCRIBER).await;
    rig.forget().await;
    rig.fails(TRANSCRIBER, 10);
    rig.loads(TRANSCRIBER, 10, "vulkan");

    let response = rig
        .daemon
        .handle_set_model_device(
            PipelineStage::Transcription,
            TRANSCRIBER.into(),
            "cpu".into(),
        )
        .await;

    assert_eq!(response.status, "error");
    assert!(rig.daemon.model.read().await.is_some(), "it went back");
    assert_eq!(rig.said().await, []);
}

/// A load the user cancels by unloading says nothing, though the engine lets
/// it finish first.
#[tokio::test(start_paused = true)]
async fn an_unload_midway_says_nothing() {
    let rig = Rig::new().await;
    rig.loads(TRANSCRIBER, 20, "cpu");
    tokio::join!(
        rig.daemon
            .handle_set_model(TRANSCRIBER.into(), SOURCE.into()),
        async {
            sleep(Duration::from_secs(10)).await;
            rig.daemon.handle_unload_active_model().await;
        },
    );
    assert!(rig.daemon.model.read().await.is_none());
    assert_eq!(rig.said().await, []);

    rig.loads(VOICE, 20, "cpu");
    tokio::join!(
        rig.daemon.tts.handle_set_model(VOICE.into(), SOURCE.into()),
        async {
            sleep(Duration::from_secs(10)).await;
            rig.daemon.tts.handle_unload_active_model().await;
        },
    );
    assert!(rig.daemon.tts.model.read().await.is_none());
    assert_eq!(rig.said_by_tts().await, []);
}

/// So does one cancelled by deselecting its backend.
#[tokio::test(start_paused = true)]
async fn deselecting_the_backend_midway_says_nothing() {
    let rig = Rig::new().await;
    rig.loads(TRANSCRIBER, 20, "cpu");
    tokio::join!(
        rig.daemon
            .handle_set_model(TRANSCRIBER.into(), SOURCE.into()),
        async {
            sleep(Duration::from_secs(10)).await;
            rig.daemon.handle_clear_active_backend().await;
        },
    );
    assert!(rig.daemon.model.read().await.is_none());
    assert_eq!(rig.said().await, []);
}

/// Turning post-processing off while it loads leaves the transcription model
/// to wait for: speech to text is ready once that is in, whether the unload
/// is done by then or not.
#[tokio::test(start_paused = true)]
async fn post_processing_turned_off_midway_is_not_waited_for() {
    for (transcriber, tidy) in [(30, 10), (10, 30)] {
        let rig = Rig::new().await.transcribing().await.tidying().await;
        rig.loads(TRANSCRIBER, transcriber, "cpu");
        rig.loads(TIDY, tidy, "cpu");
        tokio::join!(rig.start(), async {
            sleep(Duration::from_secs(3)).await;
            rig.daemon.handle_clear_post_processor().await;
        });

        assert!(rig.daemon.post_processor.read().await.is_none());
        assert_eq!(rig.bodies().await, ["voxtral-mini on CPU"]);
    }

    // With the transcription model in already, its notice was waiting for
    // nothing else.
    let rig = Rig::new().await.transcribing().await.tidying().await;
    rig.loads(TRANSCRIBER, 10, "cpu");
    rig.loads(TIDY, 30, "cpu");
    tokio::join!(rig.start(), async {
        sleep(Duration::from_secs(20)).await;
        rig.daemon.handle_clear_post_processor().await;
    });
    assert_eq!(rig.bodies().await, ["voxtral-mini on CPU"]);
}

/// A switch replaced by a newer one says nothing, however long it ran; the
/// newer one does.
#[tokio::test(start_paused = true)]
async fn a_replaced_switch_says_nothing() {
    let rig = Rig::new().await;
    rig.loads(TRANSCRIBER, 10, "cpu");
    rig.loads(OTHER_TRANSCRIBER, 10, "cpu");
    tokio::join!(
        rig.daemon
            .handle_set_model(TRANSCRIBER.into(), SOURCE.into()),
        async {
            sleep(Duration::from_secs(8)).await;
            rig.transcribe_with(OTHER_TRANSCRIBER).await;
        },
    );
    assert_eq!(rig.bodies().await, ["whisper-large on CPU"]);

    let rig = Rig::new().await;
    rig.loads(TRANSCRIBER, 10, "cpu");
    rig.fails(OTHER_TRANSCRIBER, 10);
    tokio::join!(
        rig.daemon
            .handle_set_model(TRANSCRIBER.into(), SOURCE.into()),
        async {
            sleep(Duration::from_secs(8)).await;
            rig.daemon
                .handle_set_model(OTHER_TRANSCRIBER.into(), SOURCE.into())
                .await;
        },
    );
    assert_eq!(rig.said().await, [], "nor when the newer one fails");
}

/// A notice still on its way out when the user switches again is dropped: by
/// the time it showed, it would name a model on its way out.
#[tokio::test(start_paused = true)]
async fn a_switch_made_while_the_notice_waits_drops_it() {
    let rig = Rig::new().await;
    let slow_desktop = rig.daemon.ready.notifier.lock().await;
    rig.loads(TRANSCRIBER, 10, "cpu");
    rig.transcribe_with(TRANSCRIBER).await;
    sleep(Duration::from_secs(1)).await;

    rig.loads(OTHER_TRANSCRIBER, 10, "cpu");
    tokio::join!(rig.transcribe_with(OTHER_TRANSCRIBER), async {
        sleep(Duration::from_secs(5)).await;
        drop(slow_desktop);
    });

    assert_eq!(rig.bodies().await, ["whisper-large on CPU"]);
}

/// A load stopped because the daemon shuts down says nothing.
#[tokio::test(start_paused = true)]
async fn a_shutdown_midway_says_nothing() {
    let rig = Rig::new().await.transcribing().await.tidying().await;
    rig.loads(TRANSCRIBER, 10, "cpu");
    rig.loads(TIDY, 30, "cpu");
    tokio::join!(rig.start(), async {
        sleep(Duration::from_secs(20)).await;
        let _ = rig.daemon.shutdown_tx.send(());
    });

    assert!(rig.daemon.post_processor.read().await.is_none());
    assert_eq!(rig.said().await, []);
}

/// A post-processor that failed stops holding the notice back once the user
/// picks one that loads.
#[tokio::test(start_paused = true)]
async fn the_feature_is_ready_once_a_failed_stage_is_replaced() {
    let rig = Rig::new().await.transcribing().await.tidying().await;
    rig.loads(TRANSCRIBER, 10, "cpu");
    rig.fails(TIDY, 10);
    rig.start().await;
    assert_eq!(rig.said().await, []);

    rig.loads(OTHER_TIDY, 10, "cpu");
    rig.tidy_with(OTHER_TIDY).await;
    assert_eq!(rig.bodies().await, ["voxtral-mini and s1-mini on CPU"]);
}

/// A transcription model asleep while idle is as good as up, as the app shows
/// it: the notice comes, naming the model that is loaded.
#[tokio::test(start_paused = true)]
async fn a_sleeping_transcription_model_counts_as_ready() {
    let rig = Rig::new().await;
    rig.loads(TRANSCRIBER, 1, "cpu");
    rig.transcribe_with(TRANSCRIBER).await;
    rig.fall_asleep().await;

    rig.loads(TIDY, 10, "vulkan");
    rig.tidy_with(TIDY).await;

    assert_eq!(rig.said().await, speech_to_text("tidy on Vulkan"));
}

/// A post-processor alone is not speech to text: with no transcription model
/// selected, or one that failed, which sleep when idle doesn't turn into one
/// asleep, there is nothing to say.
#[tokio::test(start_paused = true)]
async fn a_post_processor_without_transcription_says_nothing() {
    let rig = Rig::new().await;
    rig.loads(TIDY, 10, "cpu");
    rig.tidy_with(TIDY).await;
    assert_eq!(rig.said().await, []);

    for after_secs in [0, 60] {
        let rig = Rig::new().await;
        rig.daemon.config.write().await.idle_unload.after_secs = after_secs;
        rig.fails(TRANSCRIBER, 1);
        rig.daemon
            .handle_set_model(TRANSCRIBER.into(), SOURCE.into())
            .await;
        rig.loads(TIDY, 10, "cpu");
        rig.tidy_with(TIDY).await;
        assert_eq!(rig.said().await, [], "idle after {after_secs}");
    }
}

// ---------------------------------------------------------------------------
// 6, 7: its own setting, and only ever a desktop notification.
// ---------------------------------------------------------------------------

/// The setting turns it off, and the failure notices' setting has no say:
/// whatever that is, the notice is a desktop notification, and nothing is
/// typed.
#[tokio::test(start_paused = true)]
async fn its_own_setting_decides_and_no_other() {
    for method in [
        NotificationMethod::Auto,
        NotificationMethod::Desktop,
        NotificationMethod::Typed,
        NotificationMethod::Off,
    ] {
        let rig = Rig::new().await;
        let (simulator, typed) = crate::output::keyboard::Simulator::capture();
        *rig.daemon.simulator.write().await = Some(simulator);
        let (failures, failed) = Notifier::fake(false);
        *rig.daemon.notifier.lock().await = failures;
        rig.daemon.config.write().await.notification_method = method;

        rig.loads(TRANSCRIBER, 10, "cpu");
        rig.transcribe_with(TRANSCRIBER).await;
        assert_eq!(rig.said().await.len(), 1, "{method:?}");

        rig.daemon.config.write().await.ready_notifications = false;
        rig.loads(OTHER_TRANSCRIBER, 10, "cpu");
        rig.transcribe_with(OTHER_TRANSCRIBER).await;
        assert_eq!(rig.said().await.len(), 1, "turned off, {method:?}");

        assert_eq!(*typed.lock().unwrap(), "");
        assert!(failed.lock().unwrap().is_empty());
        assert_eq!(
            rig.daemon.config.read().await.notification_method,
            method,
            "turning it off leaves the failure notices as they were"
        );
    }
}

/// With no desktop notifications to be had, nothing shows: nothing is typed
/// instead, and the switch still succeeds.
#[tokio::test(start_paused = true)]
async fn nothing_shows_without_desktop_notifications() {
    let rig = Rig::new().await;
    let (simulator, typed) = crate::output::keyboard::Simulator::capture();
    *rig.daemon.simulator.write().await = Some(simulator);
    let (notifier, sent) = Notifier::fake(true);
    rig.daemon.ready.send_through(notifier).await;

    rig.loads(TRANSCRIBER, 10, "cpu");
    rig.transcribe_with(TRANSCRIBER).await;
    sleep(Duration::from_secs(1)).await;

    assert!(sent.lock().unwrap().is_empty());
    assert_eq!(*typed.lock().unwrap(), "");
    assert!(rig.daemon.model.read().await.is_some());
}

/// A load on demand that fails is told by whatever needed it, not here.
#[tokio::test(start_paused = true)]
async fn a_load_on_demand_that_fails_says_nothing() {
    let rig = Rig::new().await.transcribing().await;
    rig.daemon.config.write().await.idle_unload.after_secs = 60;
    rig.fails(TRANSCRIBER, 10);

    let loaded = rig
        .daemon
        .stage(PipelineStage::Transcription)
        .ensure_loaded()
        .await;

    assert!(loaded.is_err());
    assert_eq!(rig.said().await, []);
}
