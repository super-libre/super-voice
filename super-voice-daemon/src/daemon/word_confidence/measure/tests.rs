// SPDX-License-Identifier: GPL-3.0-only
//! Measuring a model on the reference: when, how, and that the user goes
//! first.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super_engine_daemon::stage::{ModelId, StageExt};
use super_voice_registry_types::manifest::{Device, ModelRole, VoiceModel};
use super_voice_shared::models::contexts::ExtraContext;
use super_voice_shared::word_confidence::{
    HeardBy, ModelWordConfidence, Scale, ScaleState, ScaledWords, Transcript, Word, Words,
};
use tokio::sync::{Semaphore, mpsc};

use super::super::fixtures::{CLIPS, backend, definition, reference, samples};
use super::super::reference::clip_audio;
use super::super::scales::Identity;
use super::{Ended, WordScales};
use crate::daemon::device_management::PipelineStage;
use crate::daemon::test_fixtures::install_backends;
use crate::daemon::types::{LoadedModel, SuperSTTDaemon, put_model, test_daemon};
use crate::input::audio::AudioProcessor;
use crate::stt_models::dispatch::dispatch_transcript;
use crate::stt_models::transcribe::{ModelInfo, ModelInfoData, ModelState, Transcribe};

const ASR: &str = "github.com/x/asr";
const MODEL: &str = "asr-large";
const CLEANUP: &str = "github.com/x/cleanup";

/// The model's own numbers for the three words it hears in every clip. Their
/// log-odds are 0, 1 and -3.
fn numbers() -> [f64; 3] {
    let e = std::f64::consts::E;
    [0.5, e / (1.0 + e), 1.0 / (1.0 + e.powi(3))]
}

/// The scale [`numbers`] give, worked out by hand: their log-odds have mean
/// -2/3, and variance (0 + 1 + 9) / 3 - 4/9 = 26/9.
fn hand_scale() -> (f64, f64) {
    (-2.0 / 3.0, 26f64.sqrt() / 3.0)
}

/// One pass the fake model heard: how many samples, the audio itself, and
/// the language it was asked in.
#[derive(Debug, Clone, PartialEq)]
struct Pass {
    samples: usize,
    audio: Vec<f32>,
    language: Option<String>,
}

type Heard = Arc<Mutex<Vec<Pass>>>;

/// Holds the fake model inside each pass over a clip of the reference until a
/// test lets it go, and says when it is there.
#[derive(Clone)]
struct Gate {
    entered: mpsc::UnboundedSender<usize>,
    go: Arc<Semaphore>,
}

/// A speech model that hears three words in everything, with [`numbers`].
struct Asr {
    info: ModelInfoData,
    framework: &'static str,
    heard: Heard,
    gate: Option<Gate>,
    /// Whether it sends its words when asked.
    sends_words: bool,
}

impl ModelInfo for Asr {
    fn info(&self) -> &ModelInfoData {
        &self.info
    }
}
impl ModelState for Asr {
    fn device(&self) -> String {
        self.framework.to_string()
    }
}

#[async_trait::async_trait]
impl Transcribe for Asr {
    async fn transcribe_audio(
        &mut self,
        audio: &[f32],
        sample_rate: u32,
        language: Option<&str>,
        extra: Option<&ExtraContext>,
    ) -> anyhow::Result<String> {
        let heard = self
            .transcribe_words(audio, sample_rate, language, extra, None)
            .await?;
        Ok(heard.text)
    }

    async fn transcribe_words(
        &mut self,
        audio: &[f32],
        _sample_rate: u32,
        language: Option<&str>,
        _extra: Option<&ExtraContext>,
        words: Option<Scale>,
    ) -> anyhow::Result<Transcript> {
        self.heard.lock().unwrap().push(Pass {
            samples: audio.len(),
            audio: audio.to_vec(),
            language: language.map(str::to_string),
        });
        if let Some(gate) = &self.gate
            && CLIPS.contains(&audio.len())
        {
            let _ = gate.entered.send(audio.len());
            gate.go.acquire().await.expect("open").forget();
        }
        let text = "one two three";
        let words = words.filter(|_| self.sends_words).map(|scale| Words {
            heard_by: HeardBy {
                backend: ASR.to_string(),
                model: MODEL.to_string(),
            },
            scale,
            words: text
                .split(' ')
                .zip(numbers())
                .map(|(text, confidence)| Word {
                    confidence,
                    ..Word::certain(text)
                })
                .collect(),
        });
        Ok(Transcript {
            text: text.to_string(),
            words,
        })
    }
}

/// A post-processor that reads words, and keeps the last it was handed.
struct Reader {
    info: ModelInfoData,
    seen: Arc<Mutex<Option<ScaledWords>>>,
}

impl ModelInfo for Reader {
    fn info(&self) -> &ModelInfoData {
        &self.info
    }
}
impl ModelState for Reader {
    fn device(&self) -> String {
        "remote".to_string()
    }
}
#[async_trait::async_trait]
impl Transcribe for Reader {
    async fn transcribe_audio(
        &mut self,
        _audio: &[f32],
        _sample_rate: u32,
        _language: Option<&str>,
        _extra: Option<&ExtraContext>,
    ) -> anyhow::Result<String> {
        anyhow::bail!("a post-processor")
    }

    async fn process_words(
        &mut self,
        text: &str,
        _language: Option<&str>,
        _extra: Option<&ExtraContext>,
        words: Option<&ScaledWords>,
    ) -> anyhow::Result<String> {
        *self.seen.lock().unwrap() = words.cloned();
        Ok(text.to_string())
    }
}

/// What a test's daemon is like.
#[derive(Clone, Copy)]
struct Setup {
    /// The model declares `reports_word_confidence`.
    reports: bool,
    /// Post-processing is on.
    post_processing: bool,
    /// The selected post-processor reads words.
    reads: bool,
    /// The user left the model's word confidence on.
    turned_on: bool,
    /// The model runs online: `supported_devices = ["none"]`.
    online: bool,
}

const MEASURABLE: Setup = Setup {
    reports: true,
    post_processing: true,
    reads: true,
    turned_on: true,
    online: false,
};

fn asr_definition(setup: Setup) -> crate::stt_models::ModelDefinition {
    let devices = if setup.online {
        vec![Device::None]
    } else {
        vec![Device::Cpu, Device::Gpu]
    };
    definition(
        MODEL,
        ASR,
        devices,
        VoiceModel {
            reports_word_confidence: setup.reports,
            ..VoiceModel::new(ModelRole::Transcription)
        },
    )
}

/// A daemon with the reference, the model's backend at `version` and a
/// post-processor installed, set up as `setup` says. No model is loaded.
async fn daemon_for(setup: Setup, version: &str) -> SuperSTTDaemon {
    let daemon = test_daemon().await;
    daemon.word_scales.set_reference(reference());
    install(&daemon, setup, version).await;
    let mut config = daemon.config.write().await;
    config.post_processor.enabled = setup.post_processing;
    config.post_processor.source = CLEANUP.to_string();
    config.post_processor.model = "cleanup".to_string();
    config.update_preferred_model(MODEL.to_string(), ASR.to_string());
    if !setup.turned_on {
        config.update_model_word_confidence(ASR.to_string(), MODEL.to_string(), false);
    }
    drop(config);
    daemon
}

/// Install the model's backend at `version`, and the post-processor's.
async fn install(daemon: &SuperSTTDaemon, setup: Setup, version: &str) {
    let cleanup = definition(
        "cleanup",
        CLEANUP,
        vec![Device::None],
        VoiceModel {
            reads_word_confidence: setup.reads,
            ..VoiceModel::new(ModelRole::PostProcessor)
        },
    );
    install_backends(
        daemon,
        vec![
            backend(ASR, version, vec![asr_definition(setup)]),
            backend(CLEANUP, "1.0.0", vec![cleanup]),
        ],
    )
    .await;
}

/// The fake model, running on `framework`, keeping what it hears in `heard`.
fn asr(setup: Setup, framework: &'static str, heard: &Heard, gate: Option<Gate>) -> LoadedModel {
    LoadedModel {
        definition: asr_definition(setup),
        instance: Box::new(Asr {
            info: ModelInfoData::new(MODEL, ASR, true, setup.online, Duration::from_secs(1)),
            framework,
            heard: Arc::clone(heard),
            gate,
            sends_words: true,
        }),
    }
}

/// A daemon as `setup` says, with the fake model loaded on the CPU.
async fn loaded(setup: Setup) -> (SuperSTTDaemon, Heard) {
    let daemon = daemon_for(setup, "1.0.0").await;
    let heard = Heard::default();
    put_model(&daemon.model, asr(setup, "cpu", &heard, None)).await;
    (daemon, heard)
}

/// The model's identity on `framework` at `version`, on the test reference.
fn identity(version: &str, framework: &str) -> Identity {
    Identity {
        source: ASR.to_string(),
        version: version.to_string(),
        model: MODEL.to_string(),
        framework: framework.to_string(),
        reference: "test-reference".to_string(),
    }
}

/// How many samples each pass the model heard had.
fn lengths(heard: &Heard) -> Vec<usize> {
    heard.lock().unwrap().iter().map(|p| p.samples).collect()
}

/// Wait until `done`, for a few seconds at most.
async fn eventually(what: &str, done: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what}"));
}

fn assert_hand_scale(scale: Scale) {
    let (centre, spread) = hand_scale();
    assert!((scale.centre - centre).abs() < 1e-12, "{scale:?}");
    assert!((scale.spread - spread).abs() < 1e-12, "{scale:?}");
}

/// The first load of a model that reports word confidence measures it in the
/// background: each clip of the reference on its own, decoded as
/// `sample / 32768` and prepared as a take's final pass prepares its audio, in
/// English, and the mean and spread of its numbers' log-odds are kept. A
/// take's words then reach the post-processor on that scale.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_load_measures_the_model_then_its_words_are_scaled() {
    let daemon = daemon_for(MEASURABLE, "1.0.0").await;
    let heard = Heard::default();
    let model = asr(MEASURABLE, "cpu", &heard, None);
    daemon.scripted_loads.push(MODEL, async move { Ok(model) });
    assert_eq!(daemon.words_wanted().await, None, "nothing is loaded");

    let stage = daemon.stage(PipelineStage::Transcription);
    stage.switch_to(ModelId::new(MODEL, ASR)).await;
    eventually("the model is measured", || {
        daemon
            .word_scales
            .scales
            .get(&identity("1.0.0", "cpu"))
            .is_some()
    })
    .await;
    let scale = daemon
        .word_scales
        .scales
        .get(&identity("1.0.0", "cpu"))
        .expect("kept");
    assert_hand_scale(scale);
    let all = samples();
    let mut start = 0;
    let clips: Vec<Pass> = CLIPS
        .iter()
        .map(|&len| {
            let decoded = clip_audio(&all, start..start + len);
            start += len;
            let prepared = AudioProcessor::new()
                .process_audio(&decoded, 16000)
                .expect("prepared");
            assert_ne!(prepared, decoded, "the preparation changes the clip");
            Pass {
                samples: len,
                audio: prepared,
                language: Some("en".to_string()),
            }
        })
        .collect();
    assert_eq!(
        *heard.lock().unwrap(),
        clips,
        "each clip on its own, prepared as a final pass prepares a take, in English"
    );

    // A take now asks for words, and the post-processor gets them scaled.
    let seen = Arc::default();
    let reader = LoadedModel {
        definition: definition(
            "cleanup",
            CLEANUP,
            vec![Device::None],
            VoiceModel {
                reads_word_confidence: true,
                ..VoiceModel::new(ModelRole::PostProcessor)
            },
        ),
        instance: Box::new(Reader {
            info: ModelInfoData::new("cleanup", CLEANUP, true, true, Duration::from_secs(1)),
            seen: Arc::clone(&seen),
        }),
    };
    put_model(&daemon.post_processor, reader).await;
    let words = daemon.words_wanted().await;
    assert!(words.is_some(), "measured, the model is asked for words");
    let take = dispatch_transcript(&daemon.model, vec![0.0; 800], 16000, None, None, words)
        .await
        .ok()
        .expect("transcribed");
    daemon.post_process_transcript(take, None, None).await;
    let scaled: Vec<f64> = seen
        .lock()
        .unwrap()
        .clone()
        .expect("words")
        .words
        .iter()
        .map(|w| w.scaled_confidence)
        .collect();
    // (log-odds + 2/3) / (sqrt(26) / 3), for log-odds 0, 1 and -3.
    let root = 26f64.sqrt();
    for (got, want) in scaled.iter().zip([2.0 / root, 5.0 / root, -7.0 / root]) {
        assert!((got - want).abs() < 1e-12, "{scaled:?}");
    }
}

/// A scale kept on disk is used by the next daemon, which does not measure
/// the model again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_scale_is_used_after_a_restart() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("word-confidence-scales.json");
    let (mut first, _) = loaded(MEASURABLE).await;
    first.word_scales = Arc::new(WordScales::on_disk(path.clone()));
    first.word_scales.set_reference(reference());
    assert_eq!(
        first.measure_word_confidence().await,
        Ended::NothingToMeasure
    );

    let (mut next, heard) = loaded(MEASURABLE).await;
    next.word_scales = Arc::new(WordScales::on_disk(path));
    next.word_scales.set_reference(reference());
    assert!(
        next.words_wanted().await.is_some(),
        "the kept scale is used"
    );
    assert_eq!(
        next.measure_word_confidence().await,
        Ended::NothingToMeasure
    );
    assert!(lengths(&heard).is_empty(), "it is not measured again");
}

/// A new version of the backend, or the model on another framework, is
/// measured again: its numbers may differ.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_version_or_framework_is_measured_again() {
    let (daemon, heard) = loaded(MEASURABLE).await;
    daemon.measure_word_confidence().await;
    assert_eq!(lengths(&heard).len(), 3);

    install(&daemon, MEASURABLE, "2.0.0").await;
    assert_eq!(daemon.words_wanted().await, None, "not measured at 2.0.0");
    daemon.measure_word_confidence().await;
    assert_eq!(lengths(&heard).len(), 6, "measured again");
    assert!(
        daemon
            .word_scales
            .scales
            .get(&identity("2.0.0", "cpu"))
            .is_some()
    );

    put_model(&daemon.model, asr(MEASURABLE, "cuda", &heard, None)).await;
    assert_eq!(daemon.words_wanted().await, None, "not measured on CUDA");
    daemon.measure_word_confidence().await;
    assert_eq!(lengths(&heard).len(), 9, "measured again");
    assert!(
        daemon
            .word_scales
            .scales
            .get(&identity("2.0.0", "cuda"))
            .is_some()
    );
    assert!(daemon.words_wanted().await.is_some());
}

/// A dictation that starts while a clip is being heard gets the model as
/// soon as that clip is done: measuring stops there, and resumes later from
/// the clip it reached. While it is stopped, the model is "measuring" with
/// its progress.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dictation_goes_first_and_measuring_resumes() {
    let daemon = daemon_for(MEASURABLE, "1.0.0").await;
    let heard = Heard::default();
    let (entered, mut inside) = mpsc::unbounded_channel();
    let go = Arc::new(Semaphore::new(0));
    let gate = Gate {
        entered,
        go: Arc::clone(&go),
    };
    put_model(&daemon.model, asr(MEASURABLE, "cpu", &heard, Some(gate))).await;

    let run = tokio::spawn({
        let daemon = daemon.clone();
        async move { daemon.measure_word_confidence().await }
    });
    assert_eq!(inside.recv().await, Some(CLIPS[0]), "the first clip");

    // The user starts dictating, and stops: the take's final pass waits for
    // the model.
    let (claim, _) = daemon.recording.reserve().expect("no recording yet");
    let take = tokio::spawn({
        let model = Arc::clone(&daemon.model);
        async move { dispatch_transcript(&model, vec![0.0; 800], 16000, None, None, None).await }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    go.add_permits(1);
    assert_eq!(run.await.expect("ran"), Ended::UserFirst);
    assert!(take.await.expect("ran").is_ok(), "the take is transcribed");
    assert_eq!(
        lengths(&heard),
        [CLIPS[0], 800],
        "the take came right after the clip, and no clip after it"
    );
    let said = daemon.handle_get_model_word_confidence(ASR, MODEL).await;
    assert_eq!(
        said.word_confidence,
        Some(ModelWordConfidence {
            reported: true,
            scale: Some(ScaleState::Measuring),
            clips_done: Some(1),
            total_clips: Some(3),
            enabled: Some(true),
        })
    );

    // While the user is busy, nothing is measured.
    assert_eq!(daemon.measure_word_confidence().await, Ended::UserFirst);
    drop(claim);
    go.add_permits(2);
    assert_eq!(
        daemon.measure_word_confidence().await,
        Ended::NothingToMeasure
    );
    assert_eq!(lengths(&heard), [CLIPS[0], 800, CLIPS[1], CLIPS[2]]);
    let scale = daemon
        .word_scales
        .scales
        .get(&identity("1.0.0", "cpu"))
        .expect("measured");
    assert_hand_scale(scale);
    let said = daemon.handle_get_model_word_confidence(ASR, MODEL).await;
    assert_eq!(
        said.word_confidence.and_then(|s| s.scale),
        Some(ScaleState::Measured)
    );
}

/// An online model is not measured: that would send the reference to its
/// provider, at the user's cost.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_online_model_is_not_measured() {
    let (daemon, heard) = loaded(Setup {
        online: true,
        ..MEASURABLE
    })
    .await;
    assert_eq!(
        daemon.measure_word_confidence().await,
        Ended::NothingToMeasure
    );
    assert!(lengths(&heard).is_empty());
    let said = daemon.handle_get_model_word_confidence(ASR, MODEL).await;
    assert_eq!(
        said.word_confidence.and_then(|s| s.scale),
        Some(ScaleState::NotMeasured)
    );
}

/// Nothing is measured while the model's words would not be read: the
/// user turned its word confidence off, post-processing is off, or the
/// post-processor does not read words; nor a model that reports none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_is_measured_while_the_words_would_not_be_read() {
    for setup in [
        Setup {
            turned_on: false,
            ..MEASURABLE
        },
        Setup {
            post_processing: false,
            ..MEASURABLE
        },
        Setup {
            reads: false,
            ..MEASURABLE
        },
        Setup {
            reports: false,
            ..MEASURABLE
        },
    ] {
        let (daemon, heard) = loaded(setup).await;
        assert_eq!(
            daemon.measure_word_confidence().await,
            Ended::NothingToMeasure
        );
        assert!(lengths(&heard).is_empty());
    }
}

/// Turning a model's word confidence back on measures it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turning_word_confidence_on_measures_the_model() {
    let (daemon, heard) = loaded(Setup {
        turned_on: false,
        ..MEASURABLE
    })
    .await;
    daemon
        .handle_set_model_word_confidence(ASR.to_string(), MODEL.to_string(), true)
        .await;
    eventually("the model is measured", || lengths(&heard).len() == 3).await;
}

/// Measuring never loads a model: with none in memory, there is nothing to
/// measure, though the next dictation would load one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn measuring_never_loads_a_model() {
    let daemon = daemon_for(MEASURABLE, "1.0.0").await;
    daemon.config.write().await.idle_unload.after_secs = 60;
    let heard = Heard::default();
    let model = asr(MEASURABLE, "cpu", &heard, None);
    daemon.scripted_loads.push(MODEL, async move { Ok(model) });
    assert_eq!(
        daemon.measure_word_confidence().await,
        Ended::NothingToMeasure
    );
    assert!(!daemon.model.is_loaded().await);
    assert!(daemon.scripted_loads.next(MODEL).is_some(), "no load ran");
}

/// Measuring is not use: a model idle long enough to sleep is not measured,
/// and the time a clip takes is still counted as idle, though the idle check
/// found the model busy during it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn measuring_is_not_use() {
    let (daemon, heard) = loaded(MEASURABLE).await;
    daemon.config.write().await.idle_unload.after_secs = 60;
    daemon.model.backdate(Duration::from_secs(61));
    assert_eq!(daemon.measure_word_confidence().await, Ended::IdleTimeUp);
    assert!(lengths(&heard).is_empty());

    let daemon = daemon_for(MEASURABLE, "1.0.0").await;
    daemon.config.write().await.idle_unload.after_secs = 600;
    let (entered, mut inside) = mpsc::unbounded_channel();
    let go = Arc::new(Semaphore::new(0));
    let gate = Gate {
        entered,
        go: Arc::clone(&go),
    };
    put_model(&daemon.model, asr(MEASURABLE, "cpu", &heard, Some(gate))).await;
    daemon.model.backdate(Duration::from_secs(30));
    let run = tokio::spawn({
        let daemon = daemon.clone();
        async move { daemon.measure_word_confidence().await }
    });
    assert_eq!(inside.recv().await, Some(CLIPS[0]));
    // The idle check finds the model in use, and counts its idle time from
    // now.
    let stage = daemon.stage(PipelineStage::Transcription);
    assert!(!stage.unload_if_idle(Duration::from_secs(600)).await);
    assert!(daemon.model.idle_for() < Duration::from_secs(30));
    go.add_permits(3);
    assert_eq!(run.await.expect("ran"), Ended::NothingToMeasure);
    assert!(
        daemon.model.idle_for() >= Duration::from_secs(30),
        "the clips gave the idle time back: {:?}",
        daemon.model.idle_for()
    );
}

/// A model that gives too few numbers on the reference has no scale, gives
/// no words, and is not measured again over and over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_model_with_too_few_numbers_has_no_scale() {
    let daemon = daemon_for(MEASURABLE, "1.0.0").await;
    let heard = Heard::default();
    let mut model = asr(MEASURABLE, "cpu", &heard, None);
    model.instance = Box::new(Asr {
        info: ModelInfoData::new(MODEL, ASR, true, false, Duration::from_secs(1)),
        framework: "cpu",
        heard: Arc::clone(&heard),
        gate: None,
        sends_words: false,
    });
    put_model(&daemon.model, model).await;
    assert_eq!(
        daemon.measure_word_confidence().await,
        Ended::NothingToMeasure
    );
    assert_eq!(lengths(&heard).len(), 3);
    assert_eq!(daemon.words_wanted().await, None);
    assert_eq!(
        daemon.measure_word_confidence().await,
        Ended::NothingToMeasure
    );
    assert_eq!(lengths(&heard).len(), 3, "not measured again");
}

/// The reference is English, so a model hears it in English, in the tag its
/// manifest uses. A model that takes no English is not measured.
#[test]
fn the_reference_is_heard_in_english() {
    let of = |multilingual: bool, primary: &str, languages: &[&str]| {
        let mut def = asr_definition(MEASURABLE);
        def.is_multilingual = multilingual;
        def.primary_language = primary.to_string();
        def.supported_languages = languages.iter().map(ToString::to_string).collect();
        super::english(&def)
    };
    assert_eq!(of(true, "en", &["en", "es"]).as_deref(), Some("en"));
    assert_eq!(of(true, "es", &["es", "en-US"]).as_deref(), Some("en-US"));
    assert_eq!(of(true, "en", &[]).as_deref(), Some("en"), "takes any");
    assert_eq!(of(true, "es", &["es", "fr"]), None);
    assert_eq!(of(false, "en", &[]).as_deref(), Some("en"));
    assert_eq!(of(false, "es", &["es"]), None);
}
