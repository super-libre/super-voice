// SPDX-License-Identifier: GPL-3.0-only
//! Per-word confidence through a take: when the daemon asks the transcription
//! backend for words, and which post-processor gets them.
//!
//! Words are asked for only on a take's final pass, and only when they will be
//! used: post-processing is on, the selected post-processor declares
//! `reads_word_confidence`, the transcription model declares a
//! `word_confidence`, and the user has not turned off a raw one. Previews never
//! ask. A take that does not ask sends every backend exactly the request it
//! always did.
//!
//! The words then follow the transcript through the daemon's own edits (see
//! [`super_voice_shared::word_confidence`]), and go to the post-processor with
//! the kind of confidence the model declares. Nothing here logs a word.

use log::warn;
use super_voice_shared::models::protocol::{DaemonResponse, ErrorCode};
use super_voice_shared::word_confidence::{ModelWordConfidence, WordConfidence};

use crate::daemon::types::SuperSTTDaemon;

impl SuperSTTDaemon {
    /// The confidence a take's final pass asks the loaded transcription model
    /// to put on each word: the kind it reports, when post-processing is on and
    /// the selected post-processor reads words; otherwise none. A raw one is
    /// left out when the user turned it off for this model.
    ///
    /// Reads the model slot, so a caller holding a guard on it must ask first.
    pub(crate) async fn words_wanted(&self) -> WordConfidence {
        if !self.config.read().await.post_processor.enabled
            || !self.post_processor_reads_words().await
        {
            return WordConfidence::None;
        }
        let (kind, source, model) = {
            let guard = self.model.read().await;
            let Some(loaded) = guard.as_ref() else {
                return WordConfidence::None;
            };
            let def = &loaded.definition;
            let kind = def.product.word_confidence;
            (kind, def.source.clone(), def.name.clone())
        };
        let config = self.config.read().await;
        if kind == WordConfidence::Raw && !config.uses_raw_word_confidence(&source, &model) {
            return WordConfidence::None;
        }
        kind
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

    /// What a model's word confidence is, and whether a raw one is used. Like
    /// the per-model language, it answers for any installed model, loaded or
    /// not.
    pub async fn handle_get_model_word_confidence(
        &self,
        source: &str,
        model: &str,
    ) -> DaemonResponse {
        let Some(def) = self.find_model_definition(source, model).await else {
            return DaemonResponse::error_with_code(ErrorCode::InvalidModel, "unknown_model");
        };
        let kind = def.product.word_confidence;
        let use_raw = match kind {
            WordConfidence::Raw => {
                let config = self.config.read().await;
                Some(config.uses_raw_word_confidence(source, model))
            }
            WordConfidence::Calibrated | WordConfidence::None => None,
        };
        DaemonResponse::success().with_word_confidence(ModelWordConfidence { kind, use_raw })
    }

    /// Set whether a model's raw word confidence is used. Refused for a model
    /// whose confidence is not raw, which has nothing to set.
    pub async fn handle_set_model_word_confidence(
        &self,
        source: String,
        model: String,
        use_raw: bool,
    ) -> DaemonResponse {
        let Some(def) = self.find_model_definition(&source, &model).await else {
            return DaemonResponse::error_with_code(ErrorCode::InvalidModel, "unknown_model");
        };
        if def.product.word_confidence != WordConfidence::Raw {
            return DaemonResponse::error_with_code(
                ErrorCode::InvalidValue,
                &format!("`{model}` reports no raw word confidence, so there is nothing to set"),
            );
        }
        {
            let mut config = self.config.write().await;
            config.update_raw_word_confidence(source.clone(), model.clone(), use_raw);
        }
        if let Err(e) = self.persist_config().await {
            warn!("Failed to persist config after word confidence change: {e}");
        }
        self.publish_settings_changed("word_confidence");
        self.handle_get_model_word_confidence(&source, &model).await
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
        HeardBy, ModelWordConfidence, Transcript, Word, WordConfidence, Words,
    };

    use crate::daemon::types::{LoadedModel, SuperSTTDaemon, put_model, test_daemon};
    use crate::stt_models::ModelDefinition;
    use crate::stt_models::backends::DiscoveredBackend;
    use crate::stt_models::transcribe::{ModelInfo, ModelInfoData, ModelState, Transcribe};

    const ASR: &str = "github.com/x/asr";
    const CLEANUP: &str = "github.com/x/cleanup";

    /// What the fake post-processor was handed: `None` until it ran, then the
    /// words it got, if any.
    type Seen = Arc<Mutex<Option<Option<Words>>>>;

    struct FakeModel {
        info: ModelInfoData,
        seen: Seen,
    }

    impl ModelInfo for FakeModel {
        fn info(&self) -> &ModelInfoData {
            &self.info
        }
    }
    impl ModelState for FakeModel {
        fn device(&self) -> String {
            "remote".to_string()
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
            words: Option<&Words>,
        ) -> anyhow::Result<String> {
            *self.seen.lock().unwrap() = Some(words.cloned());
            Ok(text.to_uppercase())
        }
    }

    fn definition(name: &str, source: &str, product: VoiceModel) -> ModelDefinition {
        ModelDefinition {
            name: name.to_string(),
            source: source.to_string(),
            is_multilingual: false,
            primary_language: "en".to_string(),
            supported_languages: vec!["en".to_string()],
            estimated_vram_bytes: 0,
            processing_interval: Duration::from_secs(1),
            supported_devices: vec![Device::None],
            realtime: false,
            product,
            provider: None,
        }
    }

    fn backend(source: &str, models: Vec<ModelDefinition>) -> DiscoveredBackend {
        DiscoveredBackend {
            description: String::new(),
            dir: std::path::PathBuf::from("/nonexistent").join(source),
            source: source.to_string(),
            id: None,
            name: source.to_string(),
            version: "1.0.0".to_string(),
            kind: "wasm".to_string(),
            entrypoint: "x.wasm".to_string(),
            allowed_hosts: Vec::new(),
            secrets: Vec::new(),
            options: Vec::new(),
            capabilities: super_voice_registry_types::manifest::Capabilities::default(),
            models,
        }
    }

    struct Setup {
        /// The transcription model's `word_confidence`.
        reports: WordConfidence,
        /// The selected post-processor reads words.
        reads: bool,
        /// Post-processing is on.
        enabled: bool,
    }

    const ALL: Setup = Setup {
        reports: WordConfidence::Raw,
        reads: true,
        enabled: true,
    };

    /// A daemon with a transcription model `asr` and a post-processor
    /// `cleanup` installed and loaded as `setup` says.
    async fn setup_daemon(setup: &Setup) -> (SuperSTTDaemon, Seen) {
        let daemon = test_daemon().await;
        let asr = definition(
            "asr",
            ASR,
            VoiceModel {
                word_confidence: setup.reports,
                ..VoiceModel::new(ModelRole::Transcription)
            },
        );
        let cleanup = definition(
            "cleanup",
            CLEANUP,
            VoiceModel {
                reads_word_confidence: setup.reads,
                ..VoiceModel::new(ModelRole::PostProcessor)
            },
        );
        *daemon.backends.write().await = vec![
            backend(ASR, vec![asr.clone()]),
            backend(CLEANUP, vec![cleanup.clone()]),
        ];
        {
            let mut config = daemon.config.write().await;
            config.post_processor.enabled = setup.enabled;
            config.post_processor.source = CLEANUP.to_string();
            config.post_processor.model = "cleanup".to_string();
        }
        let seen: Seen = Arc::default();
        let fake = |name: &str, source: &str| FakeModel {
            info: ModelInfoData::new(name, source, false, true, Duration::from_secs(1)),
            seen: Arc::clone(&seen),
        };
        put_model(
            &daemon.model,
            LoadedModel {
                definition: asr,
                instance: Box::new(fake("asr", ASR)),
            },
        )
        .await;
        put_model(
            &daemon.post_processor,
            LoadedModel {
                definition: cleanup,
                instance: Box::new(fake("cleanup", CLEANUP)),
            },
        )
        .await;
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
                    kind: WordConfidence::Raw,
                    backend: "app.x.asr".to_string(),
                    model: "asr".to_string(),
                },
                words,
            }),
        }
    }

    /// The final pass asks for what the model reports, and only when the
    /// post-processor will read it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn words_are_asked_for_only_when_they_will_be_read() {
        for (setup, asked) in [
            (ALL, WordConfidence::Raw),
            (
                Setup {
                    reports: WordConfidence::Calibrated,
                    ..ALL
                },
                WordConfidence::Calibrated,
            ),
            (
                Setup {
                    reports: WordConfidence::None,
                    ..ALL
                },
                WordConfidence::None,
            ),
            (
                Setup {
                    reads: false,
                    ..ALL
                },
                WordConfidence::None,
            ),
            (
                Setup {
                    enabled: false,
                    ..ALL
                },
                WordConfidence::None,
            ),
        ] {
            let (daemon, _) = setup_daemon(&setup).await;
            assert_eq!(daemon.words_wanted().await, asked);
        }
    }

    /// With a raw model's confidence turned off, it is not asked for words, so
    /// none reach the post-processor. Turned on again, it is.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn raw_confidence_turned_off_is_not_asked_for() {
        let (daemon, _) = setup_daemon(&ALL).await;
        let set = async |use_raw| {
            let (source, model) = (ASR.to_string(), "asr".to_string());
            let said = daemon
                .handle_set_model_word_confidence(source, model, use_raw)
                .await;
            assert_eq!(said.word_confidence.unwrap().use_raw, Some(use_raw));
        };
        set(false).await;
        assert_eq!(daemon.words_wanted().await, WordConfidence::None);
        set(true).await;
        assert_eq!(daemon.words_wanted().await, WordConfidence::Raw);
    }

    /// An "off" stored while the model was raw does nothing once it is
    /// calibrated, and there is no setting to change.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_calibrated_model_is_always_used() {
        let (daemon, _) = setup_daemon(&Setup {
            reports: WordConfidence::Calibrated,
            ..ALL
        })
        .await;
        daemon.config.write().await.update_raw_word_confidence(
            ASR.to_string(),
            "asr".to_string(),
            false,
        );
        assert_eq!(daemon.words_wanted().await, WordConfidence::Calibrated);
        let said = daemon.handle_get_model_word_confidence(ASR, "asr").await;
        let kind = WordConfidence::Calibrated;
        assert_eq!(
            said.word_confidence,
            Some(ModelWordConfidence {
                kind,
                use_raw: None
            })
        );
        let refused = daemon
            .handle_set_model_word_confidence(ASR.to_string(), "asr".to_string(), true)
            .await;
        assert_eq!(refused.error_code, Some(ErrorCode::InvalidValue));
        let config = daemon.config.read().await;
        assert!(!config.uses_raw_word_confidence(ASR, "asr"), "unchanged");
    }

    /// A post-processor that reads words gets the model's own numbers and what
    /// they are. There is no doubt about a word the user's correction wrote.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_reading_processor_gets_the_words() {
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
                "word_confidence": "raw",
                "transcription_backend": "app.x.asr",
                "transcription_model": "asr",
                "words": [
                    { "text": "ship", "confidence": 0.98 },
                    { "text": "that", "confidence": 1.0 },
                    { "text": "now", "confidence": 0.25 }
                ]
            })
        );
    }

    /// The words name the model that heard them, though the user switched to
    /// another while the take was processed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_words_name_the_model_that_heard_them() {
        let (daemon, seen) = setup_daemon(&ALL).await;
        let transcript = heard();
        let expected = transcript.words.clone().unwrap().heard_by;
        let definition = definition("other", ASR, VoiceModel::new(ModelRole::Transcription));
        let instance = Box::new(FakeModel {
            info: ModelInfoData::new("other", ASR, false, true, Duration::from_secs(1)),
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
