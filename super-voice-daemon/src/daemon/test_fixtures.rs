// SPDX-License-Identifier: GPL-3.0-only
//! Backend fixtures shared across the daemon's test modules.
//!
//! One builder per shape, so a field added to `DiscoveredBackend` or `Opt`
//! breaks a single definition instead of a hand-written literal in every module
//! that happens to need a backend.

use crate::stt_models::ModelDefinition;
use crate::stt_models::backends::DiscoveredBackend;
use crate::stt_models::backends::manifest::{Opt, OptionDefault, OptionType, Secret};

/// The cloud-backend shape the option, egress, and catalog tests all need: one
/// required secret, `api.openai.com` as declared egress, and a `base_url`
/// option.
///
/// `base_url_default` is normally `None` — a manifest may not declare a default
/// for that option, and [`Manifest::parse`] rejects one. Pass `Some` only to
/// build the state the parser forbids, where the point of the test is that the
/// daemon does not rely on that rejection.
///
/// [`Manifest::parse`]: super_voice_registry_types::manifest::Manifest::parse
pub(crate) fn openai_backend(
    source: &str,
    models: Vec<ModelDefinition>,
    base_url_default: Option<&str>,
) -> DiscoveredBackend {
    DiscoveredBackend {
        description: String::new(),
        dir: std::path::PathBuf::from("/tmp/openai"),
        source: source.to_string(),
        id: None,
        name: "OpenAI".to_string(),
        version: "1.0.0".to_string(),
        kind: "wasm".to_string(),
        entrypoint: "openai.wasm".to_string(),
        allowed_hosts: vec!["api.openai.com".to_string()],
        secrets: vec![Secret {
            name: "openai_api_key".to_string(),
            label: Some("OpenAI API key".to_string()),
            description: "key".to_string(),
            required: true,
        }],
        options: vec![Opt {
            name: "base_url".to_string(),
            label: Some("API base URL".to_string()),
            description: "Base URL".to_string(),
            r#type: Some(OptionType::String),
            default: base_url_default.map(|d| OptionDefault::String(d.to_string())),
            // An endpoint override is open-ended by nature, so no closed set.
            choices: Vec::new(),
            min: None,
            max: None,
            step: None,
            required: false,
        }],
        capabilities: Default::default(),
        models,
    }
}

/// A transcription model of `source`, online and otherwise at the manifest's
/// defaults: one that takes no dictation context unless a test says so.
pub(crate) fn transcription_model(source: &str) -> ModelDefinition {
    ModelDefinition {
        name: "whisper-1".to_string(),
        source: source.to_string(),
        is_multilingual: true,
        primary_language: "en".to_string(),
        supported_languages: vec!["en".to_string()],
        estimated_vram_bytes: 0,
        processing_interval: std::time::Duration::from_secs(1),
        supported_devices: vec![super_engine_spec::manifest::Device::None],
        realtime: false,
        product: super_voice_registry_types::manifest::VoiceModel::new(
            super_voice_registry_types::manifest::ModelRole::Transcription,
        ),
        provider: None,
    }
}

/// [`transcription_model`], declaring that it takes the dictation context.
pub(crate) fn context_model(source: &str) -> ModelDefinition {
    let mut model = transcription_model(source);
    model.product.accepts_context = true;
    model
}

/// Seed `daemon` with `all` the way a backend refresh does: the whole set,
/// and each feature's view of it.
pub(crate) async fn install_backends(
    daemon: &crate::daemon::types::SuperSTTDaemon,
    all: Vec<DiscoveredBackend>,
) {
    *daemon.backends.write().await = crate::stt_models::backends::speech_to_text(&all);
    *daemon.tts.backends.write().await = crate::tts::tts_models::backends::synthesis(&all);
    *daemon.all_backends.write().await = all;
}

/// A made-up load: how long it takes, and how it ends.
type ScriptedLoad<M> = futures::future::BoxFuture<'static, anyhow::Result<M>>;

/// Loads a test made up, by the model's name, each taken once and in order by
/// the stage's next load of that model in place of starting its backend.
pub(crate) struct ScriptedLoads<M>(
    std::sync::Arc<
        std::sync::Mutex<
            std::collections::HashMap<String, std::collections::VecDeque<ScriptedLoad<M>>>,
        >,
    >,
);

impl<M> Clone for ScriptedLoads<M> {
    fn clone(&self) -> Self {
        Self(std::sync::Arc::clone(&self.0))
    }
}

impl<M> Default for ScriptedLoads<M> {
    fn default() -> Self {
        Self(std::sync::Arc::default())
    }
}

impl<M> ScriptedLoads<M> {
    pub(crate) fn push(
        &self,
        model: &str,
        load: impl Future<Output = anyhow::Result<M>> + Send + 'static,
    ) {
        self.0
            .lock()
            .unwrap()
            .entry(model.to_string())
            .or_default()
            .push_back(Box::pin(load));
    }

    pub(crate) fn next(&self, model: &str) -> Option<ScriptedLoad<M>> {
        self.0.lock().unwrap().get_mut(model)?.pop_front()
    }
}
