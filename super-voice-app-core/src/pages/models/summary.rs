// SPDX-License-Identifier: GPL-3.0-only
//! What a stage's card says about itself in a word or a line: its status
//! (the dot and the word on its pill), and the memory its model needs or
//! uses, and whether that fits.
//!
//! Worked out from the page's own state, so an app draws the card from
//! [`ModelsState`] alone, without the full backend list the older apps
//! kept beside it.

use super_voice_shared::models::backend_memory::Amount;

use crate::daemon::backends::BackendInfo;
use crate::rules::status::{
    ModelStatus, classify_block_status, classify_model_status, speaks_in_nothing,
};
use crate::state::Stage;
use crate::state::model_operations::ModelOperationState;
use crate::state::voice::VoiceState;

use super::{ModelsState, Shown, card, idle_model, operation, running_model};

/// How ready `stage` is, as its card's pill says it: no backend, a backend
/// not set up, nothing loaded (or loading), ready, idle, failed, or for
/// synthesis no voice to speak in. `voice` is the synthesis model's voice,
/// as the card shows it.
#[must_use]
pub fn stage_status(cards: &ModelsState, stage: Stage, voice: &VoiceState) -> ModelStatus {
    let view = cards.view(stage);
    let running = running_model(cards, stage);
    let backends = cards.catalog.backends(stage);
    let status = match (stage.block(), backends) {
        (None, Some(backends)) => classify_model_status(
            view.source.as_deref(),
            backends,
            &cards.secrets,
            running.unwrap_or_default(),
            view.source.as_deref().unwrap_or_default(),
        ),
        // Before the stage's backends are read, the view alone says it.
        (None, None) if view.source.is_none() => ModelStatus::None,
        (None, None) if running.is_some() => ModelStatus::Ready,
        (None, None) => ModelStatus::NotLoaded,
        (Some(_), backends) => {
            classify_block_status(view, backends.unwrap_or_default(), &cards.secrets)
        }
    };
    let no_voice = stage == Stage::Synthesis && speaks_in_nothing(view, voice);
    crate::rules::status::stage_status(
        stage,
        &operation(cards, stage),
        status,
        idle_model(cards, stage).is_some(),
        no_voice,
    )
}

/// A card's model and memory, in bytes: what a loaded one is using, or what
/// one that isn't loaded needs, and how that stands against the GPU's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Memory {
    /// The running model, on the GPU, is using this much of its memory, as
    /// measured.
    UsingGpu(u64),
    /// The running model, on the CPU, is using this much RAM, as measured.
    UsingRam(u64),
    /// The staged model needs about this much; where it goes says nothing
    /// of fitting (the CPU, or a GPU the daemon reported nothing about).
    Needs(u64),
    /// The staged model needs `needed` on the GPU, which has `free`.
    Fits { needed: u64, free: u64 },
    /// The staged model needs more than the GPU has free: it may not load.
    MayNotFit { needed: u64, free: u64 },
}

/// What `stage`'s card says of its model's memory, or `None` when it says
/// nothing: no model, a loaded one that isn't measured or is idle, one to load
/// that declares no estimate (an online one), or one whose load failed or that
/// can't run here at all, which the card says instead.
#[must_use]
pub fn memory(cards: &ModelsState, stage: Stage) -> Option<Memory> {
    let card = card(cards, stage);
    let backend = card.backend?;
    match &card.shown {
        Shown::Running { model, .. } => measured(cards, stage, &backend.source, model),
        Shown::Staging { .. } if matches!(&*card.operation, ModelOperationState::Error { .. }) => {
            None
        }
        Shown::Staging { model: Some(model) } if !card.no_device => {
            let needed = estimate(backend, model)?;
            if let Some((needed, free)) = card.vram_shortfall {
                return Some(Memory::MayNotFit { needed, free });
            }
            let on_gpu = card.device.is_some_and(|d| !matches!(d, "cpu" | "none"));
            let free = cards
                .gpus
                .first()
                .map(|gpu| gpu.free_bytes.unwrap_or(gpu.total_bytes));
            Some(match free.filter(|_| on_gpu) {
                Some(free) => Memory::Fits { needed, free },
                None => Memory::Needs(needed),
            })
        }
        Shown::Staging { .. } | Shown::Empty => None,
    }
}

/// What `model` of `source` is using in `stage`, as the daemon measured it
/// where the model is loaded: the GPU's memory, or RAM on the CPU. `None` when
/// that one is unknown, or too little to show, and while the model isn't
/// loaded (idle), when it has no running device.
fn measured(cards: &ModelsState, stage: Stage, source: &str, model: &str) -> Option<Memory> {
    let used = cards.used_memory.iter().find(|used| {
        Stage::from_wire(Some(&used.feature), used.stage) == Some(stage)
            && used.source == source
            && used.model == model
    })?;
    let (bytes, using): (_, fn(u64) -> Memory) = match cards.view(stage).running_device()? {
        "cpu" => (used.ram_bytes, Memory::UsingRam),
        _ => (used.gpu_bytes, Memory::UsingGpu),
    };
    bytes
        .filter(|bytes| !Amount::of(*bytes).is_none())
        .map(using)
}

/// The bytes `backend` says `model` needs, when it says.
fn estimate(backend: &BackendInfo, model: &str) -> Option<u64> {
    backend
        .models
        .iter()
        .find(|m| m.name == model)
        .map(|m| m.estimated_vram_bytes)
        .filter(|bytes| *bytes > 0)
}

#[cfg(test)]
mod tests {
    use super_voice_shared::models::backend_memory::BackendMemory;
    use super_voice_shared::models::protocol::GpuInfo;

    use super::super::{Input, update};
    use super::*;
    use crate::daemon::backends::{BackendModel, BackendSecret};
    use crate::daemon::client::{ModelState, StageState};
    use crate::state::voice::VoiceResolution;

    const GIB: u64 = 1024 * 1024 * 1024;
    const SOURCE: &str = "github.com/x/whisper";

    fn backend(vram: u64) -> BackendInfo {
        BackendInfo {
            source: SOURCE.into(),
            name: "Whisper".into(),
            description: String::new(),
            version: "1.0.0".into(),
            kind: "subprocess".into(),
            allowed_hosts: Vec::new(),
            installed_accel: Vec::new(),
            local_path: None,
            models: vec![BackendModel {
                name: "large".into(),
                provider: String::new(),
                supported_devices: vec!["cpu".into(), "cuda".into()],
                estimated_vram_bytes: vram,
                multilingual: false,
                supported_languages: Vec::new(),
                primary_language: String::new(),
                realtime: false,
                role: "transcription".into(),
                accepts_context: false,
                clones_voices: false,
                reports_word_confidence: false,
            }],
            secrets: Vec::new(),
            options: Vec::new(),
            supports: Vec::new(),
        }
    }

    fn view(stage_source: Option<&str>, loaded: bool, state: ModelState) -> StageState {
        StageState {
            source: stage_source.map(String::from),
            name: stage_source.map(|_| "Whisper".into()),
            // A stage with a switch is on while its model is up; on and not
            // up reads as failed.
            enabled: loaded,
            model: stage_source.map(|_| "large".into()),
            loaded,
            state,
            load_failure: None,
            device: None,
        }
    }

    /// Whisper in `stage`, its model `large` staged on `device` (or loaded).
    fn page(stage: Stage, vram: u64, loaded: bool, device: &str) -> ModelsState {
        let mut cards = ModelsState::default();
        cards.catalog.record(stage, vec![backend(vram)]);
        let state = if loaded {
            ModelState::Loaded
        } else {
            ModelState::NotLoaded
        };
        update(
            &mut cards,
            Input::ViewLoaded(stage, Ok(view(Some(SOURCE), loaded, state))),
        );
        update(
            &mut cards,
            Input::DevicesLoaded {
                stage,
                source: SOURCE.into(),
                model: "large".into(),
                result: Ok((vec!["cpu".into(), "cuda".into()], Some(device.into()))),
            },
        );
        update(
            &mut cards,
            Input::GpusLoaded(vec![GpuInfo {
                name: "NVIDIA GeForce RTX 3090".into(),
                vendor: "nvidia".into(),
                total_bytes: 24 * GIB,
                free_bytes: Some(18 * GIB),
                used_bytes: Some(6 * GIB),
                arch_target: None,
            }]),
        );
        cards
    }

    #[test]
    fn an_empty_stage_has_no_backend() {
        let cards = ModelsState::default();
        let voice = VoiceState::default();
        for stage in Stage::ALL {
            assert_eq!(stage_status(&cards, stage, &voice), ModelStatus::None);
        }
    }

    #[test]
    fn a_loaded_model_is_ready_and_a_staged_one_not_loaded() {
        let voice = VoiceState::default();
        let ready = page(Stage::Transcription, 0, true, "cuda");
        assert_eq!(
            stage_status(&ready, Stage::Transcription, &voice),
            ModelStatus::Ready
        );
        let staged = page(Stage::PostProcessing, 0, false, "cuda");
        assert_eq!(
            stage_status(&staged, Stage::PostProcessing, &voice),
            ModelStatus::NotLoaded
        );
    }

    /// A backend chosen before its list is read reads from the view alone.
    #[test]
    fn transcription_reads_from_its_view_before_its_backends() {
        let mut cards = ModelsState::default();
        update(
            &mut cards,
            Input::ViewLoaded(
                Stage::Transcription,
                Ok(view(Some(SOURCE), true, ModelState::Loaded)),
            ),
        );
        assert_eq!(
            stage_status(&cards, Stage::Transcription, &VoiceState::default()),
            ModelStatus::Ready
        );
    }

    #[test]
    fn a_required_secret_not_stored_needs_setup() {
        let mut cards = page(Stage::Transcription, 0, false, "cuda");
        let mut with_key = backend(0);
        with_key.secrets.push(BackendSecret {
            name: "api_key".into(),
            label: Some("API key".into()),
            description: String::new(),
            required: true,
        });
        cards.catalog.record(Stage::Transcription, vec![with_key]);
        assert_eq!(
            stage_status(&cards, Stage::Transcription, &VoiceState::default()),
            ModelStatus::Blocked
        );
    }

    #[test]
    fn a_failed_load_reads_failed() {
        let mut cards = page(Stage::PostProcessing, 0, false, "cuda");
        cards.operations.set(
            Stage::PostProcessing,
            ModelOperationState::Error {
                message: "out of memory".into(),
            },
        );
        assert_eq!(
            stage_status(&cards, Stage::PostProcessing, &VoiceState::default()),
            ModelStatus::Failed
        );
    }

    /// A cloning model with no voice chosen can't speak.
    #[test]
    fn a_synthesis_model_without_a_voice_says_so() {
        let cards = page(Stage::Synthesis, 0, true, "cuda");
        let voice = VoiceState {
            resolution: Some(VoiceResolution {
                effective: None,
                model_override: None,
                default: None,
                kinds: vec!["cloned".into()],
            }),
            choices: Vec::new(),
            target: Some((SOURCE.into(), "large".into())),
        };
        assert_eq!(
            stage_status(&cards, Stage::Synthesis, &voice),
            ModelStatus::NoVoice
        );
    }

    #[test]
    fn a_staged_model_on_the_gpu_fits_or_may_not() {
        let fits = page(Stage::Transcription, 3 * GIB, false, "cuda");
        assert_eq!(
            memory(&fits, Stage::Transcription),
            Some(Memory::Fits {
                needed: 3 * GIB,
                free: 18 * GIB
            })
        );
        let too_big = page(Stage::Transcription, 22 * GIB, false, "cuda");
        assert_eq!(
            memory(&too_big, Stage::Transcription),
            Some(Memory::MayNotFit {
                needed: 22 * GIB,
                free: 18 * GIB
            })
        );
    }

    /// On the CPU the GPU's memory says nothing.
    #[test]
    fn a_staged_model_on_the_cpu_only_needs() {
        let cpu = page(Stage::Transcription, 22 * GIB, false, "cpu");
        assert_eq!(
            memory(&cpu, Stage::Transcription),
            Some(Memory::Needs(22 * GIB))
        );
    }

    /// The estimate is for a model that isn't loaded: a loaded one says what
    /// it is using, or nothing until that is measured.
    #[test]
    fn a_loaded_model_not_measured_says_nothing() {
        let running = page(Stage::Transcription, 3 * GIB, true, "cuda");
        assert_eq!(memory(&running, Stage::Transcription), None);
    }

    /// The card of a loaded model the daemon measured, on `device`.
    fn measured_on(estimate: u64, device: &str, backends: Vec<BackendMemory>) -> ModelsState {
        let mut cards = page(Stage::Transcription, estimate, true, device);
        let loaded = view_on(device, true, ModelState::Loaded);
        update(
            &mut cards,
            Input::ViewLoaded(Stage::Transcription, Ok(loaded)),
        );
        update(&mut cards, Input::MemoryMeasured(backends));
        cards
    }

    /// Whisper's view, with the device the daemon says it was loaded on.
    fn view_on(device: &str, loaded: bool, state: ModelState) -> StageState {
        StageState {
            device: serde_json::from_value(
                serde_json::json!({ "preference": device, "resolved_accel": device }),
            )
            .expect("a device"),
            ..view(Some(SOURCE), loaded, state)
        }
    }

    /// What the daemon measured of `large`.
    fn used(gpu_bytes: Option<u64>, ram_bytes: Option<u64>) -> BackendMemory {
        BackendMemory {
            feature: "stt".into(),
            stage: 1,
            source: SOURCE.into(),
            model: "large".into(),
            gpu_bytes,
            ram_bytes,
        }
    }

    /// The line of `large`, estimated at 3 GiB, loaded on `device`.
    fn line(device: &str, gpu: Option<u64>, ram: Option<u64>) -> Option<Memory> {
        memory(
            &measured_on(3 * GIB, device, vec![used(gpu, ram)]),
            Stage::Transcription,
        )
    }

    #[test]
    fn a_model_on_the_gpu_says_its_gpu_memory() {
        for device in ["cuda", "rocm", "vulkan", "metal"] {
            assert_eq!(
                line(device, Some(6 * GIB), Some(GIB)),
                Some(Memory::UsingGpu(6 * GIB)),
                "{device}"
            );
        }
    }

    #[test]
    fn a_model_on_the_cpu_says_its_ram() {
        assert_eq!(
            line("cpu", Some(GIB / 2), Some(GIB)),
            Some(Memory::UsingRam(GIB))
        );
    }

    /// Each is unknown by itself: the other number is about something else.
    /// One too small to show is as good as unknown.
    #[test]
    fn an_unknown_amount_says_nothing_whatever_the_other_is() {
        for unknown in [None, Some(0), Some(1 << 20)] {
            for (device, gpu, ram) in [
                ("cuda", unknown, Some(GIB)),
                ("cpu", Some(6 * GIB), unknown),
            ] {
                assert_eq!(line(device, gpu, ram), None, "{unknown:?} on {device}");
            }
        }
    }

    /// A model that declares no estimate still says what was measured.
    #[test]
    fn a_measure_needs_no_estimate() {
        let cards = measured_on(0, "cuda", vec![used(Some(6 * GIB), None)]);
        assert_eq!(
            memory(&cards, Stage::Transcription),
            Some(Memory::UsingGpu(6 * GIB))
        );
    }

    /// No longer measured, as when the stream dropped.
    #[test]
    fn a_forgotten_measure_is_not_shown() {
        let mut cards = measured_on(3 * GIB, "cuda", vec![used(Some(6 * GIB), None)]);
        update(&mut cards, Input::MemoryMeasured(Vec::new()));
        assert_eq!(memory(&cards, Stage::Transcription), None);
    }

    /// A value for another model, stage or backend isn't this card's.
    #[test]
    fn another_backends_value_is_not_this_ones() {
        let six = || used(Some(6 * GIB), None);
        let others = [
            BackendMemory {
                model: "small".into(),
                ..six()
            },
            BackendMemory {
                source: "github.com/x/other".into(),
                ..six()
            },
            BackendMemory { stage: 2, ..six() },
            BackendMemory {
                feature: "tts".into(),
                ..six()
            },
        ];
        for other in others {
            let cards = measured_on(3 * GIB, "cuda", vec![other.clone()]);
            assert_eq!(memory(&cards, Stage::Transcription), None, "{other:?}");
        }
    }

    /// An idle model is out of memory, whatever was last measured.
    #[test]
    fn an_idle_model_says_nothing_of_memory() {
        let mut cards = measured_on(3 * GIB, "cuda", vec![used(Some(6 * GIB), None)]);
        update(
            &mut cards,
            Input::ViewLoaded(
                Stage::Transcription,
                Ok(view_on("cuda", false, ModelState::Idle)),
            ),
        );
        assert_eq!(memory(&cards, Stage::Transcription), None);
    }

    /// A model whose load failed says why, and nothing of memory, until
    /// another is picked.
    #[test]
    fn a_failed_model_says_nothing_of_memory() {
        let stage = Stage::Transcription;
        for estimate in [3 * GIB, 22 * GIB] {
            let mut cards = page(stage, estimate, false, "cuda");
            assert!(memory(&cards, stage).is_some());
            cards.operations.set(
                stage,
                ModelOperationState::Error {
                    message: "out of memory".into(),
                },
            );
            assert_eq!(memory(&cards, stage), None);
        }
    }

    /// A model that declares no estimate says nothing.
    #[test]
    fn no_estimate_no_line() {
        let cards = page(Stage::Transcription, 0, false, "cuda");
        assert_eq!(memory(&cards, Stage::Transcription), None);
    }
}
