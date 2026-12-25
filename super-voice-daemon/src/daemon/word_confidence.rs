// SPDX-License-Identifier: GPL-3.0-only
//! Per-word confidence through a take: when the daemon asks the transcription
//! backend for words, and which post-processor gets them.
//!
//! Words are asked for only on a take's final pass, and only when they will be
//! used: post-processing is on, the selected post-processor declares
//! `reads_word_confidence`, the transcription model declares
//! `reports_word_confidence`, the daemon has [measured](measure) the model's
//! scale, and the user has not turned its word confidence off. Previews never
//! ask. A take that does not ask sends every backend exactly the request it
//! always did.
//!
//! The words then follow the transcript through the daemon's own edits (see
//! [`super_voice_shared::word_confidence`]), and go to the post-processor on
//! the model's scale, with the model that heard them. Nothing here logs a word.

use log::warn;
use super_voice_shared::models::protocol::{DaemonResponse, ErrorCode};
use super_voice_shared::word_confidence::{ModelWordConfidence, Scale};

use crate::daemon::types::{LoadedModel, SuperSTTDaemon, normalize_device};

mod measure;
mod reference;
mod scales;
pub(crate) use measure::WordScales;
#[cfg(test)]
pub(crate) use measure::measured;

/// The words a take's final pass asks for: the model they are asked of, and the
/// scale its numbers go on.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WordsWanted {
    /// The model's backend's `source`.
    source: String,
    /// The model's name.
    model: String,
    /// The framework it runs on.
    framework: String,
    /// The scale its numbers go on.
    scale: Scale,
}

impl WordsWanted {
    /// The scale to ask `loaded` for its words with: this one, when `loaded` is
    /// the model they were decided for, on the same framework. Another that
    /// took the slot since is not asked: its numbers would go on another
    /// model's scale.
    pub(crate) fn scale_for(&self, loaded: &LoadedModel) -> Option<Scale> {
        let def = &loaded.definition;
        (def.source == self.source
            && def.name == self.model
            && normalize_device(&loaded.instance.device()) == self.framework)
            .then_some(self.scale)
    }
}

impl SuperSTTDaemon {
    /// The words a take's final pass asks the loaded transcription model for,
    /// if any: post-processing is on, the selected post-processor reads words,
    /// the model reports them, the daemon has measured its scale, and the user
    /// has not turned its word confidence off.
    ///
    /// Reads the model slot, so a caller holding a guard on it must ask first.
    pub(crate) async fn words_wanted(&self) -> Option<WordsWanted> {
        if !self.words_are_read().await {
            return None;
        }
        let (def, framework) = self.loaded_transcription().await?;
        if !def.product.reports_word_confidence
            || !self
                .config
                .read()
                .await
                .model_word_confidence_enabled(&def.source, &def.name)
        {
            return None;
        }
        let identity = self.identity_of(&def, &framework).await?;
        let scale = self.word_scales.scales.get(&identity)?;
        Some(WordsWanted {
            source: def.source,
            model: def.name,
            framework,
            scale,
        })
    }

    /// Whether the words a model reports would be read: post-processing is
    /// on, and its selected model declares that it reads them.
    pub(crate) async fn words_are_read(&self) -> bool {
        self.config.read().await.post_processor.enabled && self.post_processor_reads_words().await
    }

    /// Whether the selected post-processor declares that it reads words.
    pub(crate) async fn post_processor_reads_words(&self) -> bool {
        let (source, model) = {
            let config = self.config.read().await;
            let pp = &config.post_processor;
            (pp.source.clone(), pp.model.clone())
        };
        self.find_model_definition(&source, &model)
            .await
            .is_some_and(|def| def.product.reads_word_confidence)
    }

    /// Whether a model reports word confidence, how far the daemon is with its
    /// scale, and whether it is used. Like the per-model language, it answers
    /// for any installed model, loaded or not.
    pub async fn handle_get_model_word_confidence(
        &self,
        source: &str,
        model: &str,
    ) -> DaemonResponse {
        let Some(def) = self.find_model_definition(source, model).await else {
            return DaemonResponse::error_with_code(ErrorCode::InvalidModel, "unknown_model");
        };
        if !def.product.reports_word_confidence {
            return DaemonResponse::success().with_word_confidence(ModelWordConfidence::default());
        }
        let enabled = self
            .config
            .read()
            .await
            .model_word_confidence_enabled(source, model);
        let (scale, progress) = self.scale_state(&def).await;
        DaemonResponse::success().with_word_confidence(ModelWordConfidence {
            reported: true,
            scale: Some(scale),
            clips_done: progress.map(|(done, _)| done),
            total_clips: progress.map(|(_, total)| total),
            enabled: Some(enabled),
        })
    }

    /// Set whether a model's word confidence is used. Refused for a model that
    /// reports none, which has nothing to set.
    pub async fn handle_set_model_word_confidence(
        &self,
        source: String,
        model: String,
        enabled: bool,
    ) -> DaemonResponse {
        let Some(def) = self.find_model_definition(&source, &model).await else {
            return DaemonResponse::error_with_code(ErrorCode::InvalidModel, "unknown_model");
        };
        if !def.product.reports_word_confidence {
            return DaemonResponse::error_with_code(
                ErrorCode::InvalidValue,
                &format!("`{model}` reports no word confidence, so there is nothing to set"),
            );
        }
        {
            let mut config = self.config.write().await;
            config.update_model_word_confidence(source.clone(), model.clone(), enabled);
        }
        if let Err(e) = self.persist_config().await {
            warn!("Failed to persist config after word confidence change: {e}");
        }
        self.publish_settings_changed("word_confidence");
        if enabled {
            // A model not measured yet is measured now that its words are used.
            self.measure_word_confidence_soon();
        }
        self.handle_get_model_word_confidence(&source, &model).await
    }
}

/// What both test modules here build daemons from.
#[cfg(test)]
pub(crate) mod fixtures {
    use std::time::Duration;

    use super_voice_registry_types::manifest::{Device, VoiceModel};

    use super::reference::Reference;
    use crate::stt_models::ModelDefinition;
    use crate::stt_models::backends::DiscoveredBackend;

    /// A model of `source` named `name`, running on `devices`.
    pub(crate) fn definition(
        name: &str,
        source: &str,
        devices: Vec<Device>,
        product: VoiceModel,
    ) -> ModelDefinition {
        ModelDefinition {
            name: name.to_string(),
            source: source.to_string(),
            is_multilingual: true,
            primary_language: "en".to_string(),
            supported_languages: vec!["en".to_string(), "es".to_string()],
            estimated_vram_bytes: 0,
            processing_interval: Duration::from_secs(1),
            supported_devices: devices,
            realtime: false,
            product,
            provider: None,
        }
    }

    /// A backend of `source` at `version` serving `models`.
    pub(crate) fn backend(
        source: &str,
        version: &str,
        models: Vec<ModelDefinition>,
    ) -> DiscoveredBackend {
        DiscoveredBackend {
            description: String::new(),
            dir: std::path::PathBuf::from("/nonexistent").join(source),
            source: source.to_string(),
            id: None,
            name: source.to_string(),
            version: version.to_string(),
            kind: "wasm".to_string(),
            entrypoint: "x.wasm".to_string(),
            allowed_hosts: Vec::new(),
            secrets: Vec::new(),
            options: Vec::new(),
            capabilities: super_voice_registry_types::manifest::Capabilities::default(),
            models,
        }
    }

    /// How long each clip of [`reference`] is, in samples: each its own, so a
    /// model can tell which it heard.
    pub(crate) const CLIPS: [usize; 3] = [1600, 3200, 4800];

    /// The samples of [`reference`]: a saw that is not at full scale, so its
    /// preparation for a model changes it.
    pub(crate) fn samples() -> Vec<i16> {
        (0..CLIPS.iter().sum::<usize>())
            .map(|i| (i16::try_from(i % 2001).expect("small") - 1000) * 3)
            .collect()
    }

    /// A reference of three clips, [`CLIPS`] samples long.
    pub(crate) fn reference() -> Reference {
        let samples = samples();
        let (a, b, c) = (CLIPS[0], CLIPS[1], CLIPS[2]);
        Reference::from_samples(
            "test-reference",
            samples,
            vec![0..a, a..a + b, a + b..a + b + c],
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super_voice_registry_types::manifest::{Device, ModelRole, VoiceModel};
    use super_voice_shared::models::contexts::ExtraContext;
    use super_voice_shared::models::protocol::ErrorCode;
    use super_voice_shared::models::word_rules::CorrectionRule;
    use super_voice_shared::word_confidence::{
        HeardBy, ModelWordConfidence, Scale, ScaleState, ScaledWords, Transcript, Word, Words,
    };

    use super::fixtures::{backend, definition};
    use super::measured;
    use crate::daemon::test_fixtures::install_backends;
    use crate::daemon::types::{LoadedModel, SuperSTTDaemon, put_model, test_daemon};
    use crate::stt_models::transcribe::{ModelInfo, ModelInfoData, ModelState, Transcribe};

    /// A model that reports word confidence.
    const ASR: &str = "github.com/x/asr";
    const MODEL: &str = "asr-large";
    /// The scale the daemon measured for it, in the tests that say so.
    const SCALE: Scale = Scale::new(7.744, 2.643);
    const CLEANUP: &str = "github.com/x/cleanup";

    /// What the fake post-processor was handed: `None` until it ran, then the
    /// words it got, if any.
    type Seen = Arc<Mutex<Option<Option<ScaledWords>>>>;

    struct FakeModel {
        info: ModelInfoData,
        device: &'static str,
        seen: Seen,
    }

    impl ModelInfo for FakeModel {
        fn info(&self) -> &ModelInfoData {
            &self.info
        }
    }
    impl ModelState for FakeModel {
        fn device(&self) -> String {
            self.device.to_string()
        }
    }
    #[async_trait::async_trait]
    impl Transcribe for FakeModel {
        async fn transcribe_audio(
            &mut self,
            _audio: &[f32],
            _sample_rate: u32,
            _language: Option<&str>,
            _extra: Option<&ExtraContext>,
        ) -> anyhow::Result<String> {
            Ok("unused".to_string())
        }

        async fn process_words(
            &mut self,
            text: &str,
            _language: Option<&str>,
            _extra: Option<&ExtraContext>,
            words: Option<&ScaledWords>,
        ) -> anyhow::Result<String> {
            *self.seen.lock().unwrap() = Some(words.cloned());
            Ok(text.to_uppercase())
        }
    }

    struct Setup {
        /// The transcription model declares `reports_word_confidence`.
        reports: bool,
        /// The daemon has measured the transcription model's scale.
        measured: bool,
        /// The selected post-processor reads words.
        reads: bool,
        /// Post-processing is on.
        enabled: bool,
    }

    const ALL: Setup = Setup {
        reports: true,
        measured: true,
        reads: true,
        enabled: true,
    };

    /// A daemon with a transcription model and a post-processor `cleanup`
    /// installed and loaded as `setup` says.
    async fn setup_daemon(setup: &Setup) -> (SuperSTTDaemon, Seen) {
        let daemon = test_daemon().await;
        let asr = definition(
            MODEL,
            ASR,
            vec![Device::Cpu],
            VoiceModel {
                reports_word_confidence: setup.reports,
                ..VoiceModel::new(ModelRole::Transcription)
            },
        );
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
            &daemon,
            vec![
                backend(ASR, "1.0.0", vec![asr.clone()]),
                backend(CLEANUP, "1.0.0", vec![cleanup.clone()]),
            ],
        )
        .await;
        {
            let mut config = daemon.config.write().await;
            config.post_processor.enabled = setup.enabled;
            config.post_processor.source = CLEANUP.to_string();
            config.post_processor.model = "cleanup".to_string();
        }
        let seen: Seen = Arc::default();
        let fake = |name: &str, source: &str, device| FakeModel {
            info: ModelInfoData::new(name, source, false, true, Duration::from_secs(1)),
            device,
            seen: Arc::clone(&seen),
        };
        put_model(
            &daemon.model,
            LoadedModel {
                definition: asr,
                instance: Box::new(fake(MODEL, ASR, "cpu")),
            },
        )
        .await;
        put_model(
            &daemon.post_processor,
            LoadedModel {
                definition: cleanup,
                instance: Box::new(fake("cleanup", CLEANUP, "remote")),
            },
        )
        .await;
        if setup.measured {
            measured(&daemon, SCALE).await;
        }
        (daemon, seen)
    }

    /// "ship it now", the surest word first.
    fn heard() -> Transcript {
        let words = ["ship", "it", "now"]
            .iter()
            .zip([0.98, 0.5, 0.25])
            .map(|(t, confidence)| Word {
                confidence,
                ..Word::certain(*t)
            })
            .collect();
        Transcript {
            text: "ship it now".to_string(),
            words: Some(Words {
                heard_by: HeardBy {
                    backend: "app.x.asr".to_string(),
                    model: MODEL.to_string(),
                },
                scale: SCALE,
                words,
            }),
        }
    }

    /// The final pass asks for words only when the model reports them, the
    /// daemon has measured its scale, and the post-processor will read them.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn words_are_asked_for_only_when_they_will_be_read() {
        for (setup, asked) in [
            (ALL, true),
            (
                Setup {
                    reports: false,
                    ..ALL
                },
                false,
            ),
            (
                Setup {
                    measured: false,
                    ..ALL
                },
                false,
            ),
            (
                Setup {
                    reads: false,
                    ..ALL
                },
                false,
            ),
            (
                Setup {
                    enabled: false,
                    ..ALL
                },
                false,
            ),
        ] {
            let (daemon, _) = setup_daemon(&setup).await;
            let wanted = daemon.words_wanted().await;
            assert_eq!(wanted.is_some(), asked, "{wanted:?}");
        }
    }

    /// The words are asked of the model they were decided for, on the
    /// framework it was measured on, with its scale. A model that took the
    /// slot since is not asked, nor is the same model moved to another
    /// framework: their numbers are not on this scale.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn words_are_asked_only_of_the_model_they_were_decided_for() {
        let (daemon, _) = setup_daemon(&ALL).await;
        let wanted = daemon.words_wanted().await.expect("wanted");
        let guard = daemon.model.read().await;
        let loaded = guard.as_ref().expect("loaded");
        assert_eq!(wanted.scale_for(loaded), Some(SCALE));
        drop(guard);

        for (name, device) in [("asr-small", "cpu"), (MODEL, "cuda")] {
            let other = LoadedModel {
                definition: definition(
                    name,
                    ASR,
                    vec![Device::Cpu],
                    VoiceModel::new(ModelRole::Transcription),
                ),
                instance: Box::new(FakeModel {
                    info: ModelInfoData::new(name, ASR, false, false, Duration::from_secs(1)),
                    device,
                    seen: Arc::default(),
                }),
            };
            assert_eq!(wanted.scale_for(&other), None, "{name} on {device}");
        }
    }

    /// With a model's word confidence turned off, it is not asked for words, so
    /// none reach the post-processor. Turned on again, it is.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn word_confidence_turned_off_is_not_asked_for() {
        let (daemon, _) = setup_daemon(&ALL).await;
        let set = async |enabled| {
            let (source, model) = (ASR.to_string(), MODEL.to_string());
            let said = daemon
                .handle_set_model_word_confidence(source, model, enabled)
                .await;
            assert_eq!(
                said.word_confidence,
                Some(ModelWordConfidence {
                    reported: true,
                    scale: Some(ScaleState::Measured),
                    enabled: Some(enabled),
                    ..ModelWordConfidence::default()
                })
            );
        };
        set(false).await;
        assert_eq!(daemon.words_wanted().await, None);
        set(true).await;
        assert!(daemon.words_wanted().await.is_some());
    }

    /// A model the daemon has not measured says so, and keeps its setting: it
    /// takes effect once the model is measured.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_model_not_measured_says_so() {
        let (daemon, _) = setup_daemon(&Setup {
            measured: false,
            ..ALL
        })
        .await;
        let said = daemon.handle_get_model_word_confidence(ASR, MODEL).await;
        let state = ModelWordConfidence {
            reported: true,
            scale: Some(ScaleState::NotMeasured),
            enabled: Some(true),
            ..ModelWordConfidence::default()
        };
        assert_eq!(said.word_confidence, Some(state));
        let set = daemon
            .handle_set_model_word_confidence(ASR.to_string(), MODEL.to_string(), false)
            .await;
        let state = ModelWordConfidence {
            enabled: Some(false),
            ..state
        };
        assert_eq!(set.word_confidence, Some(state));
    }

    /// A model that reports no word confidence has no setting to read or
    /// change, and no scale.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_model_without_word_confidence_has_no_setting() {
        let (daemon, _) = setup_daemon(&Setup {
            reports: false,
            measured: false,
            ..ALL
        })
        .await;
        let said = daemon.handle_get_model_word_confidence(ASR, MODEL).await;
        assert_eq!(said.word_confidence, Some(ModelWordConfidence::default()));
        let refused = daemon
            .handle_set_model_word_confidence(ASR.to_string(), MODEL.to_string(), false)
            .await;
        assert_eq!(refused.error_code, Some(ErrorCode::InvalidValue));
        let config = daemon.config.read().await;
        assert!(
            config.model_word_confidence_enabled(ASR, MODEL),
            "unchanged"
        );
    }

    /// A post-processor that reads words gets each on the model's scale, not
    /// the model's own number. A word the user's correction wrote gets the top
    /// of the scale.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_reading_processor_gets_the_words_scaled() {
        let (daemon, seen) = setup_daemon(&ALL).await;
        daemon.config.write().await.transcription.corrections = vec![CorrectionRule {
            heard: "it".to_string(),
            written: "that".to_string(),
        }];
        let out = daemon.post_process_transcript(heard(), None, None).await;
        assert_eq!(out, "SHIP THAT NOW");
        let words = seen.lock().unwrap().clone().expect("ran").expect("words");
        assert_eq!(
            serde_json::to_value(words).unwrap(),
            serde_json::json!({
                "transcription_backend": "app.x.asr",
                "transcription_model": MODEL,
                "words": [
                    // What the research's code gives for 0.98, 1.0 and 0.25.
                    { "text": "ship", "scaled_confidence": SCALE.scaled(0.98) },
                    { "text": "that", "scaled_confidence": SCALE.scaled(1.0) },
                    { "text": "now", "scaled_confidence": SCALE.scaled(0.25) }
                ]
            })
        );
        assert!((SCALE.scaled(0.98) - -1.457_502_724_891_931_2).abs() < 1e-12);
        assert!((SCALE.scaled(0.25) - -3.345_672_451_255_433).abs() < 1e-12);
    }

    /// The words name the model that heard them, though the user switched to
    /// another while the take was processed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_words_name_the_model_that_heard_them() {
        let (daemon, seen) = setup_daemon(&ALL).await;
        let transcript = heard();
        let expected = transcript.words.clone().unwrap().heard_by;
        let definition = definition(
            "other",
            ASR,
            vec![Device::Cpu],
            VoiceModel::new(ModelRole::Transcription),
        );
        let instance = Box::new(FakeModel {
            info: ModelInfoData::new("other", ASR, false, true, Duration::from_secs(1)),
            device: "cpu",
            seen: Arc::default(),
        });
        let other = LoadedModel {
            definition,
            instance,
        };
        put_model(&daemon.model, other).await;
        daemon
            .config
            .write()
            .await
            .update_preferred_model("other".to_string(), ASR.to_string());
        daemon.post_process_transcript(transcript, None, None).await;
        let words = seen.lock().unwrap().clone().expect("ran").expect("words");
        assert_eq!(words.heard_by, expected);
    }

    /// A post-processor that does not declare it reads words gets the text
    /// alone, as before the field existed; so does a transcript without words.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn other_processors_get_the_text_alone() {
        let (daemon, seen) = setup_daemon(&Setup {
            reads: false,
            ..ALL
        })
        .await;
        assert_eq!(
            daemon.post_process_transcript(heard(), None, None).await,
            "SHIP IT NOW"
        );
        assert_eq!(*seen.lock().unwrap(), Some(None));

        let (plain, seen) = setup_daemon(&ALL).await;
        plain
            .post_process_final("ship it now".to_string(), None, None)
            .await;
        assert_eq!(*seen.lock().unwrap(), Some(None));
    }
}
