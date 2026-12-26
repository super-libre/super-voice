// SPDX-License-Identifier: GPL-3.0-only
//! `v1/pipeline/voice` — text to speech's per-model voice.

use serde_json::json;

use super::fake_daemon::{FakeDaemon, Reply};
use crate::daemon::client::v1::pipeline::{StageState, voice};
use crate::pages::model_voice;
use crate::pages::models::{self, ModelsState};
use crate::state::{Stage, VoiceState};

fn voice_envelope(model_override: Option<&str>) -> serde_json::Value {
    json!({
        "status": "success",
        "voice": {
            "effective": model_override.unwrap_or("af_heart"),
            "override": model_override,
            "default": "af_heart",
            "kinds": ["preset"],
        },
    })
}

#[tokio::test]
async fn a_models_voice_is_read_on_the_synthesis_stage() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&voice_envelope(Some("am_adam"))));

    let block = voice::get_model_voice("kokoro/82m".to_string())
        .await
        .expect("voice read");

    let request = daemon.request();
    assert_eq!(request.method, "GET");
    assert_eq!(request.path(), "/tts/pipeline/1/model/kokoro%2F82m/voice");
    assert_eq!(block.model_override.as_deref(), Some("am_adam"));
    assert_eq!(block.default.as_deref(), Some("af_heart"));
    assert_eq!(block.kinds, ["preset"]);
}

#[tokio::test]
async fn setting_a_voice_sends_it_and_returns_the_resolution() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&voice_envelope(Some("am_adam"))));

    let block = voice::set_model_voice("kokoro-82m".to_string(), "am_adam".to_string())
        .await
        .expect("voice set");

    let request = daemon.request();
    assert_eq!(request.method, "POST");
    assert_eq!(request.path(), "/tts/pipeline/1/model/kokoro-82m/voice");
    assert_eq!(request.json(), json!({ "voice": "am_adam" }));
    assert_eq!(block.effective.as_deref(), Some("am_adam"));
}

#[tokio::test]
async fn clearing_a_voice_falls_back_to_the_models_default() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&voice_envelope(None)));

    let block = voice::clear_model_voice("kokoro-82m".to_string())
        .await
        .expect("voice cleared");

    let request = daemon.request();
    assert_eq!(request.method, "DELETE");
    assert_eq!(request.path(), "/tts/pipeline/1/model/kokoro-82m/voice");
    assert_eq!(block.model_override, None);
    assert_eq!(block.effective.as_deref(), Some("af_heart"));
}

#[tokio::test]
async fn the_voice_list_carries_presets_and_cloned_voices() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&json!({
        "status": "success",
        "available_voices": [
            { "id": "af_heart", "label": "Heart", "kind": "preset" },
            { "id": "c-1", "label": "My voice", "kind": "cloned" },
        ],
    })));

    let voices = voice::list_model_voices("kokoro-82m".to_string())
        .await
        .expect("voice list");

    assert_eq!(
        daemon.request().path(),
        "/tts/pipeline/1/model/kokoro-82m/voice/list"
    );
    let ids: Vec<&str> = voices.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(ids, ["af_heart", "c-1"]);
    assert_eq!(voices[1].kind, "cloned");
}

/// The daemon's refusal reaches the card as its own message.
#[tokio::test]
async fn a_refused_voice_reports_the_daemons_reason() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::status(
        400,
        &json!({ "status": "error", "message": "no such voice" }),
    ));

    let error = voice::set_model_voice("kokoro-82m".to_string(), "nope".to_string())
        .await
        .expect_err("refused");

    assert!(error.to_string().contains("no such voice"), "{error}");
}

/// The daemon's answer about a model whose stage has no backend any more.
fn no_backend() -> Reply {
    Reply::status(
        400,
        &json!({
            "status": "error",
            "error_code": "invalid_backend",
            "message": "This stage has no backend selected.",
        }),
    )
}

/// Uninstalling the backend of the loaded speech model has the page read that
/// model's voice once more: what the Voices tab offers follows the model, and
/// it went. The daemon has no such model to answer for, which is no error to
/// show.
#[tokio::test]
async fn the_voice_of_an_uninstalled_model_is_not_an_error() {
    let daemon = FakeDaemon::start().await;
    let (mut models, mut voice) = (ModelsState::default(), VoiceState::default());
    let loaded = StageState {
        source: Some("src".into()),
        model: Some("kokoro".into()),
        enabled: true,
        loaded: true,
        ..StageState::default()
    };
    for view in [loaded, StageState::default()] {
        let seen = models::update(
            &mut models,
            models::Input::ViewLoaded(Stage::Synthesis, Ok(view)),
        );
        for effect in seen.effects {
            if let models::Effect::Focus { source, model, .. } = effect {
                model_voice::update(&mut voice, model_voice::Input::Focus { source, model });
            } else if effect == models::Effect::VoicesChanged {
                let read = model_voice::update(&mut voice, model_voice::Input::Reload);
                assert_eq!(
                    read.effects,
                    [model_voice::Effect::Read {
                        source: "src".into(),
                        model: "kokoro".into()
                    }]
                );
            }
        }
    }

    daemon.reply(no_backend());
    let refused = model_voice::run_read("src".into(), "kokoro".into()).await;

    assert_eq!(
        model_voice::update(&mut voice, refused),
        model_voice::Outcome::default()
    );
}

/// Only a voice that was not stored is told as one: reading the voice, or the
/// voices to pick from, sets nothing.
#[tokio::test]
async fn a_voice_that_cannot_be_read_is_not_a_failed_save() {
    let daemon = FakeDaemon::start().await;
    let mut state = VoiceState::default();
    let focus = model_voice::Input::Focus {
        source: "src".into(),
        model: "kokoro".into(),
    };
    model_voice::update(&mut state, focus);
    let failed = || Reply::status(500, &json!({ "status": "error", "message": "no answer" }));

    daemon.reply(failed());
    let read = model_voice::run_read("src".into(), "kokoro".into()).await;
    assert_eq!(model_voice::update(&mut state, read).notice, None);
    daemon.reply(failed());
    let list = model_voice::run_list("src".into(), "kokoro".into()).await;
    assert_eq!(model_voice::update(&mut state, list).notice, None);

    for voice in [Some("af_heart".to_string()), None] {
        daemon.reply(failed());
        let save = model_voice::run_save("src".into(), "kokoro".into(), voice).await;
        let Some(model_voice::Notice::CouldNotSaveVoice(why)) =
            model_voice::update(&mut state, save).notice
        else {
            panic!("a voice that was not stored went unsaid");
        };
        assert!(why.contains("no answer"), "{why}");
    }
}
