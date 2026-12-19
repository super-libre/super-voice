// SPDX-License-Identifier: GPL-3.0-only
//! The daemon's own handlers and the engine's loads, with made-up models that
//! fail when a test says: what the stage's slot reports, and what its event
//! carries.

use super::LoadFailures;
use crate::daemon::device_management::PipelineStage;
use crate::daemon::events::{AnyReceiver, Topic};
use crate::daemon::ready_notices::tests::{
    OTHER_TRANSCRIBER, Rig, SOURCE, TIDY, TRANSCRIBER, VOICE,
};
use serde_json::{Value, json};
use super_engine_daemon::stage::{ModelId, StageEvent, StageExt};
use super_voice_shared::models::protocol::{LoadFailure, ModelState};

/// A stage of either feature.
#[derive(Debug, Clone, Copy)]
enum Any {
    SpeechToText(PipelineStage),
    Synthesis,
}

const STAGES: [Any; 3] = [
    Any::SpeechToText(PipelineStage::Transcription),
    Any::SpeechToText(PipelineStage::PostProcessor),
    Any::Synthesis,
];

impl Any {
    const fn model(self) -> &'static str {
        match self {
            Self::SpeechToText(PipelineStage::Transcription) => TRANSCRIBER,
            Self::SpeechToText(PipelineStage::PostProcessor) => TIDY,
            Self::Synthesis => VOICE,
        }
    }

    /// What its Load asks of the daemon. How it ends is the test's to read.
    async fn load(self, rig: &Rig) {
        let (model, source) = (self.model().to_string(), SOURCE.to_string());
        let _ = match self {
            Self::SpeechToText(PipelineStage::Transcription) => {
                rig.daemon.handle_set_model(model, source).await.status
            }
            Self::SpeechToText(PipelineStage::PostProcessor) => {
                rig.daemon
                    .handle_set_post_processor(model, source)
                    .await
                    .status
            }
            Self::Synthesis => rig.daemon.tts.handle_set_model(model, source).await.status,
        };
    }

    /// What a request that needs its model does: a dictation, or a speak.
    async fn wake(self, rig: &Rig) -> Result<(), String> {
        match self {
            Self::SpeechToText(stage) => rig.daemon.stage(stage).ensure_loaded().await,
            Self::Synthesis => rig.daemon.tts.stage().ensure_loaded().await,
        }
    }

    async fn unload(self, rig: &Rig) {
        let status = match self {
            Self::SpeechToText(PipelineStage::Transcription) => {
                rig.daemon.handle_unload_active_model().await.status
            }
            Self::SpeechToText(PipelineStage::PostProcessor) => {
                rig.daemon.handle_clear_post_processor().await.status
            }
            Self::Synthesis => rig.daemon.tts.handle_unload_active_model().await.status,
        };
        assert_eq!(status, "success", "{self:?}");
    }

    /// Where its slot says its model stands, and why its load failed.
    async fn slot(self, rig: &Rig) -> (ModelState, Option<LoadFailure>) {
        match self {
            Self::SpeechToText(stage) => {
                let slot = rig.daemon.stage_model(stage).await;
                (slot.state, slot.load_failure)
            }
            Self::Synthesis => {
                let slot = rig.daemon.tts.stage_model().await;
                (slot.state, slot.load_failure)
            }
        }
    }

    async fn failure(self, rig: &Rig) -> Option<LoadFailure> {
        self.slot(rig).await.1
    }

    fn out_of_memory(self) -> LoadFailure {
        LoadFailure {
            model: self.model().to_string(),
            error: "out of memory".to_string(),
        }
    }
}

/// A daemon whose models sleep when idle, as they do unless the user says
/// otherwise.
async fn rig() -> Rig {
    let rig = Rig::new().await;
    // A test's text to speech has a config of its own.
    for config in [&rig.daemon.config, &rig.daemon.tts.config] {
        config.write().await.idle_unload.after_secs = 60;
    }
    rig
}

/// The last `ready` published so far.
async fn last_ready(events: &mut AnyReceiver) -> Value {
    let mut last = Value::Null;
    while let Ok(Ok((_topic, event))) =
        tokio::time::timeout(std::time::Duration::from_millis(1), events.recv_json()).await
    {
        if event["status"] == "ready" {
            last = event;
        }
    }
    last
}

/// The reported bug: a model that failed to load read as `idle` and nothing
/// more. Its slot and the event its load ends with now say why, and it is
/// still the model the next request loads.
#[tokio::test(start_paused = true)]
async fn a_failed_load_is_told_and_remembered() {
    for stage in STAGES {
        let rig = rig().await;
        let mut events = rig.daemon.events.subscribe(Topic::DaemonStatusChanged);
        // A test's text to speech has a bus of its own.
        let mut tts_events = rig.daemon.tts.events.subscribe(Topic::DaemonStatusChanged);
        rig.fails(stage.model(), 120);

        stage.load(&rig).await;

        assert_eq!(
            stage.slot(&rig).await,
            (ModelState::Idle, Some(stage.out_of_memory())),
            "{stage:?}"
        );
        let event = match stage {
            Any::SpeechToText(_) => last_ready(&mut events).await,
            Any::Synthesis => last_ready(&mut tts_events).await,
        };
        assert_eq!(event["model_state"], "idle", "{stage:?}");
        assert_eq!(
            event["load_failure"],
            json!({"model": stage.model(), "error": "out of memory"}),
            "{stage:?}"
        );
    }
}

/// A request that wakes the model and finds it won't load is remembered just
/// the same, and the next one tries again: while that load runs the failure
/// is gone, and it stays gone once the model is up.
#[tokio::test(start_paused = true)]
async fn the_next_request_tries_again() {
    for stage in STAGES {
        let rig = rig().await.transcribing().await.tidying().await;
        rig.daemon
            .tts
            .config
            .write()
            .await
            .update_synthesis_model(VOICE.into(), SOURCE.into());

        for _ in 0..2 {
            rig.fails(stage.model(), 1);
            assert!(stage.wake(&rig).await.is_err(), "{stage:?}");
            assert_eq!(
                stage.failure(&rig).await,
                Some(stage.out_of_memory()),
                "{stage:?}"
            );
        }

        rig.loads(stage.model(), 10, "cpu");
        let (woken, during) = tokio::join!(stage.wake(&rig), async {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            stage.failure(&rig).await
        });
        assert_eq!(woken, Ok(()), "{stage:?}");
        assert_eq!(during, None, "{stage:?}: while it loads again");
        assert_eq!(
            stage.slot(&rig).await,
            (ModelState::Loaded, None),
            "{stage:?}"
        );
    }
}

/// Unloading a stage whose model failed ends it: the user is done with it.
#[tokio::test(start_paused = true)]
async fn an_unload_ends_it() {
    for stage in STAGES {
        let rig = rig().await;
        rig.fails(stage.model(), 1);
        stage.load(&rig).await;
        assert!(stage.failure(&rig).await.is_some(), "{stage:?}");

        stage.unload(&rig).await;
        assert_eq!(
            stage.slot(&rig).await,
            (ModelState::NotLoaded, None),
            "{stage:?}"
        );
        // Not only for the selection being gone.
        let Any::SpeechToText(at) = stage else {
            assert_eq!(rig.daemon.tts.load_failures.of(1, VOICE, SOURCE), None);
            continue;
        };
        let known = rig
            .daemon
            .load_failures
            .of(at.position(), stage.model(), SOURCE);
        assert_eq!(known, None, "{stage:?}");
    }
}

/// So does deselecting the backend, or choosing another model: the failure
/// was the last one's.
#[tokio::test(start_paused = true)]
async fn another_selection_ends_it() {
    let transcription = Any::SpeechToText(PipelineStage::Transcription);
    for stage in STAGES {
        let rig = rig().await;
        rig.fails(stage.model(), 1);
        stage.load(&rig).await;
        match stage {
            Any::SpeechToText(PipelineStage::Transcription) => {
                rig.daemon.handle_clear_active_backend().await;
            }
            Any::SpeechToText(PipelineStage::PostProcessor) => {
                rig.daemon.handle_clear_post_processor_backend().await;
            }
            Any::Synthesis => {
                rig.daemon.tts.handle_clear_active_backend().await;
            }
        }
        assert_eq!(stage.failure(&rig).await, None, "{stage:?}");
    }

    let rig = rig().await;
    rig.fails(TRANSCRIBER, 1);
    transcription.load(&rig).await;
    rig.loads(OTHER_TRANSCRIBER, 1, "cpu");
    rig.daemon
        .handle_set_model(OTHER_TRANSCRIBER.into(), SOURCE.into())
        .await;
    assert_eq!(transcription.slot(&rig).await, (ModelState::Loaded, None));
}

/// One stage's failure is its own.
#[tokio::test(start_paused = true)]
async fn a_failure_is_its_stages_alone() {
    let rig = rig().await.tidying().await;
    rig.fails(TRANSCRIBER, 1);
    Any::SpeechToText(PipelineStage::Transcription)
        .load(&rig)
        .await;
    let post = Any::SpeechToText(PipelineStage::PostProcessor);
    assert_eq!(post.failure(&rig).await, None);
    assert_eq!(Any::Synthesis.failure(&rig).await, None);
}

/// A load the user cancelled ends as a failed one does, and is not one. The
/// cancel is that load's alone: the next one to fail counts.
#[test]
fn a_cancelled_load_did_not_fail() {
    let failures = LoadFailures::default();
    let model = ModelId::new(TRANSCRIBER, SOURCE);
    let loading = StageEvent::Loading { model: &model };
    let failed = StageEvent::LoadFailed {
        model: &model,
        error: "download cancelled",
        loads_on_demand: true,
    };

    failures.heard(1, &loading);
    failures.cancelled(1);
    assert_eq!(failures.heard(1, &failed), None);
    assert_eq!(failures.of(1, TRANSCRIBER, SOURCE), None);

    failures.heard(1, &loading);
    assert!(failures.heard(1, &failed).is_some());
    assert!(failures.of(1, TRANSCRIBER, SOURCE).is_some());
}
