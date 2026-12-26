// SPDX-License-Identifier: GPL-3.0-only
//! `v1/pipeline` — the stages a transcript passes through: the backend filling
//! one, the model it runs, and that model's device and language.

use serde_json::json;

use super::fake_daemon::{FakeDaemon, Reply};
use crate::daemon::client::v1::pipeline::{
    self, backend, device, language, model, stage, word_confidence,
};
use crate::pages::model_language as language_page;
use crate::state::Stage;
use crate::state::language::ModelLanguages;
use super_voice_shared::word_confidence::{ModelWordConfidence, ScaleState};

const SOURCE: &str = "github.com/super-stt/openai";

/// A `/stt/pipeline/{stage}` envelope. Every field is required on the wire, so the
/// fixture carries them all and each test varies the one it is about.
fn stage_envelope(source: Option<&str>, enabled: bool) -> serde_json::Value {
    json!({
        "status": "success",
        "stage": {
            "stage": 1,
            "role": "transcription",
            "source": source,
            "name": source.map(|_| "OpenAI"),
            "enabled": enabled,
        },
    })
}

#[tokio::test]
async fn reading_a_stage_reports_the_backend_filling_it() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&stage_envelope(Some(SOURCE), true)));

    let filled = stage::get_stage(Stage::Transcription)
        .await
        .expect("stage read");

    let request = daemon.request();
    assert_eq!(request.method, "GET");
    assert_eq!(request.path(), "/stt/pipeline/1");
    assert_eq!(filled.source.as_deref(), Some(SOURCE));
    assert_eq!(filled.name.as_deref(), Some("OpenAI"));
    assert!(filled.enabled);
}

/// Text to speech's stage reports a `synthesis` role, which the shared
/// response type's speech-to-text roles cannot hold. The stage read takes it
/// anyway, off that feature's route.
#[tokio::test]
async fn text_to_speechs_stage_is_read_off_its_own_route() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&json!({
        "status": "success",
        "stage": {
            "stage": 1,
            "role": "synthesis",
            "source": "github.com/super-libre/super-voice-kokoro",
            "name": "Kokoro",
            "enabled": true,
        },
    })));

    let filled = stage::get_stage(Stage::Synthesis)
        .await
        .expect("stage read");

    assert_eq!(daemon.request().path(), "/tts/pipeline/1");
    assert_eq!(filled.name.as_deref(), Some("Kokoro"));
    assert!(filled.enabled);
}

/// Every stage answers the same path, so the position is the only thing that
/// distinguishes the two requests. It used to be a `&str` constant per stage
/// and the copies drifted.
#[tokio::test]
async fn each_stage_is_addressed_by_its_position() {
    let daemon = FakeDaemon::start().await;
    daemon
        .reply(Reply::json(&stage_envelope(Some(SOURCE), true)))
        .reply(Reply::json(&stage_envelope(None, false)));

    stage::get_stage(Stage::Transcription)
        .await
        .expect("stage 1 read");
    stage::get_stage(Stage::PostProcessing)
        .await
        .expect("stage 2 read");

    let requests = daemon.requests();
    assert_eq!(requests[0].path(), "/stt/pipeline/1");
    assert_eq!(requests[1].path(), "/stt/pipeline/2");
}

/// A daemon that predates the pipeline omits the object entirely. Reading that
/// as "empty, nothing selected" keeps the settings page loading; failing the
/// read would blank it.
#[tokio::test]
async fn a_stage_missing_from_the_envelope_reads_as_empty() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&json!({ "status": "success" })));

    let filled = stage::get_stage(Stage::Transcription)
        .await
        .expect("stage read");

    assert_eq!(filled, stage::StageBackend::default());
}

#[tokio::test]
async fn selecting_a_backend_posts_the_source_to_the_stage() {
    let daemon = FakeDaemon::start().await;

    stage::set_stage_backend(Stage::PostProcessing, SOURCE.to_string())
        .await
        .expect("backend selected");

    let request = daemon.request();
    assert_eq!(request.method, "POST");
    assert_eq!(request.path(), "/stt/pipeline/2");
    assert_eq!(request.json(), json!({ "source": SOURCE }));
}

#[tokio::test]
async fn deselecting_a_backend_deletes_the_stage() {
    let daemon = FakeDaemon::start().await;

    stage::clear_stage_backend(Stage::PostProcessing)
        .await
        .expect("stage emptied");

    let request = daemon.request();
    assert_eq!(request.method, "DELETE");
    assert_eq!(request.path(), "/stt/pipeline/2");
}

#[tokio::test]
async fn the_backends_offered_for_a_stage_come_from_the_daemon() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&json!({
        "status": "success",
        "backends": [{
            "source": SOURCE,
            "name": "OpenAI",
            "models": [],
            "secrets": [],
            "options": [],
        }],
    })));

    let offered = backend::list_stage_backends(Stage::PostProcessing)
        .await
        .expect("menu read");

    let request = daemon.request();
    assert_eq!(request.path(), "/stt/pipeline/2/backend/list");
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].source, SOURCE);
}

/// A menu this cannot read is an empty menu. `list_backends` answers the same
/// malformed payload with an error instead — the two wrappers differ, and the
/// difference shows up here rather than in whichever view notices first.
#[tokio::test]
async fn a_stage_menu_that_cannot_be_parsed_offers_nothing() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&json!({
        "status": "success",
        "backends": [{ "source": SOURCE }],
    })));

    let offered = backend::list_stage_backends(Stage::PostProcessing)
        .await
        .expect("menu read");

    assert!(offered.is_empty());
}

/// The resolution block is deserialized at the boundary so the views are not
/// poking at a `Value` field by field. One the daemon sent in a shape this
/// build does not know becomes the empty default — the language row renders as
/// unset rather than the page failing to load.
#[tokio::test]
async fn a_language_block_in_an_unknown_shape_reads_as_unset() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&json!({
        "status": "success",
        "language": "en",
    })));

    let resolution = language::get_model_language(Stage::Transcription, "whisper".to_string())
        .await
        .expect("language read");

    assert_eq!(resolution.effective, None);
    assert_eq!(resolution.source, "");
    assert_eq!(resolution.primary, "");
}

/// Turning a model's word confidence off, and the state it answers with. A
/// model that reports none answers without `enabled`: there is no setting to
/// show.
#[tokio::test]
async fn a_models_word_confidence_is_set_and_read() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&json!({
        "status": "success",
        "word_confidence": {
            "reported": true,
            "scale": "measuring",
            "clips_done": 12,
            "total_clips": 67,
            "enabled": false
        },
    })));
    let model = "org/whisper".to_string();
    let state = word_confidence::set_model_word_confidence(model.clone(), false)
        .await
        .expect("set");
    let request = daemon.request();
    assert_eq!(request.method, "POST");
    assert_eq!(
        request.path(),
        "/stt/pipeline/1/model/org%2Fwhisper/word_confidence"
    );
    assert_eq!(request.json(), json!({ "enabled": false }));
    assert_eq!(
        state,
        ModelWordConfidence {
            reported: true,
            scale: Some(ScaleState::Measuring),
            clips_done: Some(12),
            total_clips: Some(67),
            enabled: Some(false)
        }
    );

    daemon.reply(Reply::json(&json!({
        "status": "success",
        "word_confidence": { "reported": false },
    })));
    let state = word_confidence::get_model_word_confidence(model)
        .await
        .expect("read");
    let requests = daemon.requests();
    assert_eq!(requests.last().expect("a request").method, "GET");
    assert_eq!(state, ModelWordConfidence::default());
}

/// The model slot's envelope names the slot `model`, where the shared
/// `DaemonResponse` names its own field `stage_model`. Parsing this one off the
/// shared type failed soft — `None` on every call, no error, a card that came
/// up with nothing selected — so the wrapper parses its own envelope and this
/// checks it against the key the daemon actually sends.
#[tokio::test]
async fn the_model_slot_is_read_from_the_envelopes_own_key() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&json!({
        "status": "success",
        "model": {
            "model": "whisper-large-v3",
            "loaded": true,
            "device": { "preference": "gpu", "resolved_accel": "cuda" },
        },
    })));

    let slot = model::get_stage_model(Stage::Transcription)
        .await
        .expect("slot read");

    let request = daemon.request();
    assert_eq!(request.method, "GET");
    assert_eq!(request.path(), "/stt/pipeline/1/model");
    assert_eq!(slot.model.as_deref(), Some("whisper-large-v3"));
    assert!(slot.loaded);
    assert_eq!(slot.running_device(), Some("cuda"));
}

/// The selection survives an unload, so the card can offer to load the same
/// model again. `loaded` is the only thing that says whether it is up — and an
/// unloaded model is on no device at all, whatever the last resolution said.
#[tokio::test]
async fn an_unloaded_model_keeps_its_selection_and_reports_no_device() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&json!({
        "status": "success",
        "model": {
            "model": "whisper-large-v3",
            "loaded": false,
            "device": { "preference": "gpu", "resolved_accel": "cuda" },
        },
    })));

    let slot = model::get_stage_model(Stage::Transcription)
        .await
        .expect("slot read");

    assert_eq!(slot.model.as_deref(), Some("whisper-large-v3"));
    assert!(!slot.loaded);
    assert_eq!(slot.running_device(), None);
}

/// Whether an unloaded model is idle is the daemon's to say, so the slot
/// carries it as read. A daemon that predates `state` reads as not loaded.
#[tokio::test]
async fn the_daemon_says_when_a_model_is_idle() {
    let daemon = FakeDaemon::start().await;
    daemon
        .reply(Reply::json(&json!({
            "status": "success",
            "model": { "model": "whisper-tiny", "loaded": false, "state": "idle" },
        })))
        .reply(Reply::json(&json!({
            "status": "success",
            "model": { "model": "whisper-tiny", "loaded": false },
        })));

    let idle = model::get_stage_model(Stage::Transcription)
        .await
        .expect("slot read");
    let older = model::get_stage_model(Stage::Transcription)
        .await
        .expect("slot read");

    assert_eq!(idle.state, model::ModelState::Idle);
    assert_eq!(older.state, model::ModelState::NotLoaded);
}

#[tokio::test]
async fn a_slot_read_that_the_daemon_did_not_call_a_success_is_an_error() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&json!({ "status": "error", "model": {} })));

    let error = model::get_stage_model(Stage::Transcription)
        .await
        .expect_err("slot read failed");

    assert!(
        error.to_string().contains("daemon answered error"),
        "got {error}"
    );
}

/// Loading is `POST` with the model, and `source` only when the caller has one
/// — omitted, the daemon resolves the name against the backend already filling
/// the stage.
#[tokio::test]
async fn loading_a_model_sends_the_source_only_when_there_is_one() {
    let daemon = FakeDaemon::start().await;

    model::set_stage_model(
        Stage::Transcription,
        "whisper-large-v3".to_string(),
        Some(SOURCE.to_string()),
    )
    .await
    .expect("model loaded");
    model::set_stage_model(Stage::PostProcessing, "qwen3".to_string(), None)
        .await
        .expect("model loaded");

    let requests = daemon.requests();
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path(), "/stt/pipeline/1/model");
    assert_eq!(
        requests[0].json(),
        json!({ "model": "whisper-large-v3", "source": SOURCE })
    );
    assert_eq!(requests[1].path(), "/stt/pipeline/2/model");
    assert_eq!(requests[1].json(), json!({ "model": "qwen3" }));
}

#[tokio::test]
async fn unloading_keeps_the_stage_and_cancel_is_addressed_to_it() {
    let daemon = FakeDaemon::start().await;

    model::unload_stage_model(Stage::PostProcessing)
        .await
        .expect("model unloaded");
    model::cancel_download(Stage::PostProcessing)
        .await
        .expect("download cancelled");

    let requests = daemon.requests();
    assert_eq!(requests[0].method, "DELETE");
    assert_eq!(requests[0].path(), "/stt/pipeline/2/model");
    assert_eq!(requests[1].method, "POST");
    assert_eq!(requests[1].path(), "/stt/pipeline/2/model/cancel");
    assert_eq!(requests[1].json(), json!({}));
}

/// The polled download is composed out of the slot's `switch` sub-object, and
/// the stage it belongs to is the stage that was asked — the slot reports only
/// its own. A post-processor's progress bar reading stage 1 would put a
/// transcription download's bytes under the wrong card.
#[tokio::test]
async fn a_polled_download_is_attributed_to_the_stage_that_was_asked() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&json!({
        "status": "success",
        "model": {
            "model": "qwen3",
            "loaded": false,
            "switch": {
                "phase": "downloading",
                "target": { "model": "qwen3", "source": SOURCE },
                "started_at": "2026-09-14T00:00:00Z",
                "download": {
                    "current_file": "model.safetensors",
                    "file_index": 1,
                    "total_files": 3,
                    "bytes_downloaded": 1024,
                    "total_bytes": 4096,
                    "percentage": 25.0,
                    "eta_seconds": 30,
                },
            },
        },
    })));

    let progress = model::get_download_status(Stage::PostProcessing)
        .await
        .expect("status read")
        .expect("a download is in flight");

    assert_eq!(daemon.request().path(), "/stt/pipeline/2/model");
    assert_eq!(progress.stage, 2);
    assert_eq!(progress.model_name, "qwen3");
    assert_eq!(progress.source, SOURCE);
    assert_eq!(progress.current_file, "model.safetensors");
    assert_eq!(progress.status, "downloading");
    assert_eq!(progress.eta_seconds, Some(30));
    assert!(
        progress.error.is_none(),
        "the polled shape carries no error detail"
    );
}

/// A stage with nothing in flight, and one mid-switch but not downloading, are
/// both "no progress to draw" rather than a zeroed bar.
#[tokio::test]
async fn no_switch_and_no_download_both_report_nothing_in_flight() {
    let daemon = FakeDaemon::start().await;
    daemon
        .reply(Reply::json(&json!({
            "status": "success",
            "model": { "model": "qwen3", "loaded": true },
        })))
        .reply(Reply::json(&json!({
            "status": "success",
            "model": {
                "model": "qwen3",
                "loaded": false,
                "switch": { "phase": "loading", "target": {} },
            },
        })));

    assert!(
        model::get_download_status(Stage::Transcription)
            .await
            .expect("status read")
            .is_none()
    );
    assert!(
        model::get_download_status(Stage::Transcription)
            .await
            .expect("status read")
            .is_none()
    );
}

#[tokio::test]
async fn reading_a_models_device_addresses_it_through_the_stage() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&json!({
        "status": "success",
        "device": "gpu",
        "resolved_accel": "cuda",
        "available_devices": ["cpu", "gpu"],
    })));

    let read = device::get_model_device(Stage::Transcription, "whisper-large-v3".to_string())
        .await
        .expect("device read");

    let request = daemon.request();
    assert_eq!(request.method, "GET");
    assert_eq!(
        request.path(),
        "/stt/pipeline/1/model/whisper-large-v3/device"
    );
    assert_eq!(read.device, "gpu");
    assert_eq!(read.resolved_accel.as_deref(), Some("cuda"));
    assert_eq!(read.available_devices, vec!["cpu", "gpu"]);
}

#[tokio::test]
async fn setting_a_models_device_posts_the_preference() {
    let daemon = FakeDaemon::start().await;

    device::set_model_device(
        Stage::Transcription,
        "whisper-large-v3".to_string(),
        "cpu".to_string(),
    )
    .await
    .expect("device set");

    let request = daemon.request();
    assert_eq!(request.method, "POST");
    assert_eq!(
        request.path(),
        "/stt/pipeline/1/model/whisper-large-v3/device"
    );
    assert_eq!(request.json(), json!({ "device": "cpu" }));
}

/// Two lists, two paths: what one model can run on, and what the stage's
/// backend can run anything on. They are separate endpoints because they are
/// separate questions, and a picker that asked the wrong one would offer a
/// device the load then refuses.
#[tokio::test]
async fn the_two_device_lists_are_separate_paths() {
    let daemon = FakeDaemon::start().await;
    daemon
        .reply(Reply::json(&json!({
            "status": "success",
            "available_devices": ["cpu"],
        })))
        .reply(Reply::json(&json!({
            "status": "success",
            "available_devices": ["cpu", "gpu"],
        })));

    let for_model =
        device::list_model_devices(Stage::Transcription, "whisper-large-v3".to_string())
            .await
            .expect("model devices listed");
    let for_stage = device::list_stage_devices(Stage::Transcription)
        .await
        .expect("stage devices listed");

    let requests = daemon.requests();
    assert_eq!(
        requests[0].path(),
        "/stt/pipeline/1/model/whisper-large-v3/device/list"
    );
    assert_eq!(requests[1].path(), "/stt/pipeline/1/device/list");
    assert_eq!(for_model, vec!["cpu"]);
    assert_eq!(for_stage, vec!["cpu", "gpu"]);
}

/// An online model has no local compute and the daemon answers with no list at
/// all. Empty is the answer, not a failure.
#[tokio::test]
async fn a_model_with_no_devices_lists_none() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&json!({ "status": "success" })));

    let listed = device::list_model_devices(Stage::Transcription, "gpt-4o-transcribe".to_string())
        .await
        .expect("devices listed");

    assert!(listed.is_empty());
}

/// A model name is not a path segment until it is encoded: the ones that carry
/// a `/` are the HuggingFace-style repo ids, which is most of them.
#[tokio::test]
async fn a_model_name_with_a_slash_is_encoded_into_the_language_path() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&json!({
        "status": "success",
        "language": { "effective": "en", "source": "override", "primary": "en" },
    })));

    let resolution =
        language::get_model_language(Stage::Transcription, "openai/whisper-large-v3".to_string())
            .await
            .expect("language read");

    let request = daemon.request();
    assert_eq!(
        request.path(),
        "/stt/pipeline/1/model/openai%2Fwhisper-large-v3/language"
    );
    assert_eq!(resolution.effective.as_deref(), Some("en"));
    assert_eq!(resolution.source, "override");
}

#[tokio::test]
async fn setting_and_clearing_a_language_override_share_the_path() {
    let daemon = FakeDaemon::start().await;
    let resolved = json!({
        "status": "success",
        "language": { "effective": "es", "source": "override", "primary": "en" },
    });
    let cleared = json!({
        "status": "success",
        "language": { "effective": "en", "source": "global", "primary": "en" },
    });
    daemon
        .reply(Reply::json(&resolved))
        .reply(Reply::json(&cleared));

    let after_set = language::set_model_language(
        Stage::Transcription,
        "whisper".to_string(),
        "es".to_string(),
    )
    .await
    .expect("override set");
    let after_clear = language::clear_model_language(Stage::Transcription, "whisper".to_string())
        .await
        .expect("override cleared");

    let requests = daemon.requests();
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path(), "/stt/pipeline/1/model/whisper/language");
    assert_eq!(requests[0].json(), json!({ "language": "es" }));
    assert_eq!(requests[1].method, "DELETE");
    assert_eq!(requests[1].path(), "/stt/pipeline/1/model/whisper/language");
    assert_eq!(after_set.effective.as_deref(), Some("es"));
    assert_eq!(after_clear.source, "global");
}

/// A monolingual model offers nothing to choose, and that empty list is what
/// tells the picker not to render itself.
#[tokio::test]
async fn the_languages_on_offer_are_a_separate_list() {
    let daemon = FakeDaemon::start().await;
    daemon
        .reply(Reply::json(&json!({
            "status": "success",
            "available_languages": ["auto", "en", "es"],
        })))
        .reply(Reply::json(&json!({ "status": "success" })));

    let multilingual = language::list_model_languages(Stage::Transcription, "whisper".to_string())
        .await
        .expect("languages listed");
    let monolingual = language::list_model_languages(Stage::Transcription, "parakeet".to_string())
        .await
        .expect("languages listed");

    assert_eq!(
        daemon.requests()[0].path(),
        "/stt/pipeline/1/model/whisper/language/list"
    );
    assert_eq!(multilingual, vec!["auto", "en", "es"]);
    assert!(monolingual.is_empty());
}

/// A card draws a stage's backend and its model together, and those are two
/// endpoints — so the view is two requests, in that order, joined here.
#[tokio::test]
async fn a_stage_view_joins_the_backend_and_the_model_slot() {
    let daemon = FakeDaemon::start().await;
    daemon
        .reply(Reply::json(&stage_envelope(Some(SOURCE), true)))
        .reply(Reply::json(&json!({
            "status": "success",
            "model": {
                "model": "whisper-large-v3",
                "loaded": true,
                "device": { "preference": "gpu", "resolved_accel": "cuda" },
            },
        })));

    let view = pipeline::get_stage_view(Stage::Transcription)
        .await
        .expect("stage view read");

    let requests = daemon.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].path(), "/stt/pipeline/1");
    assert_eq!(requests[1].path(), "/stt/pipeline/1/model");
    assert_eq!(view.source.as_deref(), Some(SOURCE));
    assert_eq!(view.name.as_deref(), Some("OpenAI"));
    assert!(view.enabled);
    assert_eq!(
        view.selection(),
        Some(("whisper-large-v3".to_string(), SOURCE.to_string()))
    );
    assert_eq!(view.running_device(), Some("cuda"));
}

/// A half-drawn card is worse than one that says it could not load, so a
/// failure in either half fails the view — and the second request is never
/// made.
#[tokio::test]
async fn a_stage_view_fails_whole_when_its_first_half_fails() {
    let daemon = FakeDaemon::start().await;
    daemon.reply(Reply::json(&json!({
        "status": "error",
        "message": "no such stage",
    })));

    let error = pipeline::get_stage_view(Stage::PostProcessing)
        .await
        .expect_err("stage view failed");

    assert_eq!(error.to_string(), "no such stage");
    assert_eq!(daemon.requests().len(), 1, "the model slot is never asked");
}

/// A model slot says why its last load failed. One from a daemon that predates
/// the field reads as no failure, with the rest as it was.
#[tokio::test]
async fn a_model_slot_says_why_its_load_failed() {
    let slot = |failure: Option<serde_json::Value>| {
        let mut slot = json!({
            "stage": 1, "model": "whisper-1", "loaded": false, "state": "idle",
            "device": null, "switch": null,
        });
        if let Some(failure) = failure {
            slot["load_failure"] = failure;
        }
        Reply::json(&json!({ "status": "success", "model": slot }))
    };
    let daemon = FakeDaemon::start().await;
    daemon
        .reply(slot(Some(
            json!({"model": "whisper-1", "error": "no memory"}),
        )))
        .reply(slot(Some(serde_json::Value::Null)))
        .reply(slot(None));

    let failed = model::get_stage_model(Stage::Transcription)
        .await
        .expect("slot read");
    let failure = failed.load_failure.expect("a failure");
    assert_eq!(failure.model, "whisper-1");
    assert_eq!(failure.error, "no memory");
    for _ in 0..2 {
        let read = model::get_stage_model(Stage::Transcription)
            .await
            .expect("slot read");
        assert_eq!(read.load_failure, None);
        assert_eq!(read.state, model::ModelState::Idle);
    }
}

/// Only a language that was not stored is told as one. A model whose backend
/// was uninstalled is still read again when the primary language changes, and
/// the daemon has no such model to answer for.
#[tokio::test]
async fn a_language_that_cannot_be_read_is_not_a_failed_save() {
    let daemon = FakeDaemon::start().await;
    let (mut languages, mut focus) = (ModelLanguages::default(), language_page::Focus::default());
    let mut update = |input| language_page::update(&mut languages, Some(&mut focus), input);
    let key = language_page::ModelKey::new(Stage::Transcription, SOURCE, "whisper");
    let gone = || {
        Reply::status(
            400,
            &json!({ "status": "error", "error_code": "invalid_backend" }),
        )
    };
    update(language_page::Input::Focus(key.clone()));
    assert_eq!(
        update(language_page::Input::PrimaryChanged).effects,
        [language_page::Effect::Read(key.clone())]
    );

    daemon.reply(gone());
    let read = language_page::run_read(key.clone()).await;
    assert_eq!(update(read), language_page::Outcome::default());

    for tag in [Some("fr".to_string()), None] {
        daemon.reply(gone());
        let save = language_page::run_save(key.clone(), tag).await;
        assert!(
            matches!(
                update(save).notice,
                Some(language_page::Notice::CouldNotSaveLanguage(_))
            ),
            "a language that was not stored went unsaid"
        );
    }
}
