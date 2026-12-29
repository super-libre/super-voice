// SPDX-License-Identifier: GPL-3.0-only
//! The Library's made-up state for `just app-shot`, after the registry's live
//! index: Whisper, S1-mini, Kokoro and `OpenAI` installed (Whisper with an
//! update ready, `OpenAI` without its key); Voxtral installing from the
//! catalog, beside Qwen ASR, Qwen TTS, Mistral, Deepgram and Tidy. Whisper
//! transcribes, S1-mini post-processes (idle) and Kokoro speaks (not loaded
//! yet, as the sidebar says).
//!
//! Scenes: `library-installing` picks Voxtral, `library-update` Whisper,
//! `library-s1` S1-mini (a build to download), `library-key` `OpenAI`,
//! `library-mistral` Mistral (two kinds, online), `library-three-kinds`
//! adds and picks Sample, a made-up online backend with all three kinds
//! (with `library-key`, `OpenAI` is picked instead), `library-build` asks
//! about S1-mini's Vulkan build, `library-every-build` picks S1-mini with a
//! build for every framework Linux has (with `library-add`, what was checked
//! runs on them all), `library-add` opens "Install manually"
//! with a repository checked (`library-add-folder`, a folder whose build
//! runs on CUDA; `library-add-folder-bare`, one with no `build.json`),
//! `library-empty` searches for what isn't there, `library-uninstall` asks
//! before uninstalling Whisper,
//! `library-menu` opens Whisper's "…" menu, `library-folder` has Voxtral
//! installed from a folder, its build for CUDA, and picks it (with
//! `library-menu`, its menu is the one opened; `library-folder-bare`, its
//! build says nothing of what it runs on; `library-published`, it asks
//! before the published version replaces it), `library-states` puts a backend
//! in each state there is (failed, can't run here, needs a newer Super
//! Voice), `library-no-system`, `library-no-processor`, `library-no-gpu` and
//! `library-no-cause` pick Voxtral on a computer that can't run it (one with
//! Windows, with another type of processor, with no graphics card it can use,
//! and one the daemon doesn't explain; with `library-add`, it is what was
//! checked in "Install manually"), `library-none` picks nothing, and `library-loading` leaves the
//! page as it is before the daemon answers.

use gpui_kit::{Context, Window};
use serde_json::json;
use super_voice_app_core::daemon::backends::BackendInfo;
use super_voice_app_core::daemon::client::{ModelState, StageState};
use super_voice_app_core::pages::add_backend as add;
use super_voice_app_core::pages::library::Input;
use super_voice_app_core::state::Stage;
use super_voice_app_core::state::registry::{AddSource, RefreshOutcome, System};
use super_voice_shared::registry::events::{InstallPhase, RegistryEvent};
use super_voice_shared::registry::{
    Compatibility, IncompatibleCause, PreviewResponse, RegistryBackend, SelectedAsset,
};

use super::{LibraryPage, Msg};
use crate::effects::CorePage as _;
use crate::ui::width::{self, Inspector};

const WHISPER: &str = "github.com/super-libre/super-stt-whisper";
const S1_MINI: &str = "github.com/super-libre/super-stt-s1-mini";
const KOKORO: &str = "github.com/super-libre/super-tts-kokoro";
const OPENAI: &str = "github.com/super-libre/super-stt-openai";
const VOXTRAL: &str = "github.com/super-libre/super-stt-voxtral";
const QWEN_ASR: &str = "github.com/super-libre/super-stt-qwen-asr";
const QWEN_TTS: &str = "github.com/super-libre/super-tts-qwen";
const MISTRAL: &str = "github.com/super-libre/super-voice-mistral";
const DEEPGRAM: &str = "github.com/super-libre/super-stt-deepgram";
const TIDY: &str = "github.com/super-libre/super-stt-tidy";
/// A made-up backend with all three kinds of model, for `library-three-kinds`.
const SAMPLE: &str = "example.com/super-voice-sample";

const MB: u64 = 1_048_576;

/// Whether a backend runs online, and the address it reaches.
fn online(source: &str) -> Option<&'static str> {
    match source {
        OPENAI => Some("api.openai.com"),
        MISTRAL => Some("api.mistral.ai"),
        DEEPGRAM => Some("api.deepgram.com"),
        SAMPLE => Some("api.example.com"),
        _ => None,
    }
}

/// What a backend can do besides its models: its `supports`.
fn supports(source: &str, models: &[(&str, &str)]) -> Vec<&'static str> {
    let mut supports = if online(source).is_some() {
        vec!["online"]
    } else if source == KOKORO || source == TIDY {
        vec!["cpu"]
    } else {
        vec!["gpu", "cpu"]
    };
    if models.iter().any(|(_, role)| *role != "synthesis") && source != KOKORO {
        supports.push("dictation_context");
    }
    if source == QWEN_TTS || source == MISTRAL {
        supports.push("voice_cloning");
    }
    supports
}

/// An installed backend, running on `accel`.
fn installed(
    source: &str,
    name: &str,
    version: &str,
    description: &str,
    accel: &[&str],
    models: &[(&str, &str)],
) -> BackendInfo {
    let host = online(source);
    serde_json::from_value(json!({
        "source": source,
        "name": name,
        "description": description,
        "version": version,
        "kind": if host.is_some() { "wasm" } else { "subprocess" },
        "allowed_hosts": host.map_or_else(Vec::new, |h| vec![h]),
        "installed_accel": accel,
        "models": models.iter().map(|(name, role)| json!({
            "name": name,
            "role": role,
            "supported_devices": if host.is_some() { vec!["none"] } else { accel.to_vec() },
            "accepts_context": *role != "synthesis",
        })).collect::<Vec<_>>(),
        "secrets": if host.is_some() {
            json!([{ "name": "api_key", "label": format!("{name} API key"), "required": true }])
        } else {
            json!([])
        },
        "options": [],
        "supports": supports(source, models),
    }))
    .expect("an installed backend")
}

/// A catalog entry, with its builds for this computer: `(accel, MB, on
/// disk)`.
fn entry(
    source: &str,
    name: &str,
    version: &str,
    description: &str,
    builds: &[(&str, u64, bool)],
    models: &[(&str, &str)],
) -> RegistryBackend {
    let host = online(source);
    serde_json::from_value(json!({
        "id": name.to_lowercase().replace(' ', "-"),
        "source": source,
        "version": version,
        "name": name,
        "description": description,
        "license": "GPL-3.0-only",
        "kind": if host.is_some() { "wasm" } else { "subprocess" },
        "contract": "v4",
        "online": host.is_some(),
        "supports_gpu": host.is_none() && source != KOKORO && source != TIDY,
        "supports_cpu": host.is_none(),
        "supports": supports(source, models),
        "allowed_hosts": host.map_or_else(|| vec!["huggingface.co"], |h| vec![h]),
        "models": models.iter().map(|(name, role)| json!({
            "name": name,
            "role": role,
            "supported_devices": if host.is_some() { vec!["none"] } else { vec!["cuda", "cpu"] },
        })).collect::<Vec<_>>(),
        "secrets": if host.is_some() {
            json!([{ "name": "api_key", "label": format!("{name} API key"), "required": true }])
        } else {
            json!([])
        },
        "options": [],
        "compatibility": {
            "compatible": true,
            "selected_asset": if host.is_some() {
                json!({ "target": "wasm32-wasip2", "accel": "cpu" })
            } else {
                json!({ "target": "x86_64-linux", "accel": ["cuda", "cpu"] })
            },
        },
        "builds": builds.iter().map(|(accel, mb, on_disk)| json!({
            "accel": accel,
            "size": mb * MB,
            "on_disk": on_disk,
        })).collect::<Vec<_>>(),
        "update_available": false,
    }))
    .expect("a catalog entry")
}

const WHISPER_MODELS: &[(&str, &str)] = &[
    ("large-v3-turbo", "transcription"),
    ("large-v3", "transcription"),
    ("medium.en", "transcription"),
    ("small.en", "transcription"),
    ("base.en", "transcription"),
    ("tiny.en", "transcription"),
];
const VOXTRAL_MODELS: &[(&str, &str)] = &[
    ("voxtral-mini-3b-2507", "transcription"),
    ("voxtral-small-24b-2507", "transcription"),
];
const S1_MINI_DESCRIPTION: &str = "S1-mini by Superwhisper, a small local model that cleans up \
    dictated text. Removes fillers, resolves corrections, fixes punctuation and casing, and \
    writes out numbers and dates. English only.";
/// S1-mini's builds, one for each framework Linux has.
const EVERY_BUILD: &[(&str, u64, bool)] = &[
    ("cuda", 0, true),
    ("rocm", 48, false),
    ("vulkan", 31, false),
    ("cpu", 0, true),
];
const KOKORO_DESCRIPTION: &str = "Kokoro-82M local text-to-speech, 24 kHz, 54 preset voices.";

/// The backends installed.
fn backends() -> Vec<BackendInfo> {
    vec![
        installed(
            WHISPER,
            "Whisper",
            "0.2.1",
            "Local Whisper speech-to-text.",
            &["cuda", "cpu"],
            WHISPER_MODELS,
        ),
        installed(
            S1_MINI,
            "S1-mini",
            "0.2.2",
            S1_MINI_DESCRIPTION,
            &["cuda", "cpu"],
            &[("s1-mini-q4_k_m", "post_processor")],
        ),
        installed(
            KOKORO,
            "Kokoro",
            "0.2.0",
            KOKORO_DESCRIPTION,
            &["cpu"],
            &[("kokoro-82m", "synthesis")],
        ),
        installed(
            OPENAI,
            "OpenAI",
            "0.2.1",
            "Cloud speech-to-text via the OpenAI API.",
            &[],
            &[
                ("gpt-4o-transcribe", "transcription"),
                ("gpt-4o-mini-transcribe", "transcription"),
                ("whisper-1", "transcription"),
            ],
        ),
    ]
}

/// Voxtral as installed from a folder under the home folder, its build
/// running on `accel`.
fn voxtral_from_a_folder(accel: &[&str]) -> BackendInfo {
    let mut voxtral = installed(
        VOXTRAL,
        "Voxtral",
        "0.3.0",
        "Local Voxtral speech-to-text.",
        accel,
        VOXTRAL_MODELS,
    );
    voxtral.local_path = Some(voxtral_folder());
    voxtral
}

/// The folder Voxtral is built into, under the home folder.
fn voxtral_folder() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    format!("{home}/code/super-stt-voxtral/dist/voxtral")
}

/// What Check answers for `backend`, which would run on `runs_on`.
fn previewed(backend: RegistryBackend, runs_on: &[&str]) -> add::Input {
    add::Input::Previewed(Ok(Box::new(PreviewResponse {
        backend,
        warning: Some("unverified_source".into()),
        runs_on: runs_on.iter().map(ToString::to_string).collect(),
    })))
}

/// Whether the scenes have Voxtral installed from a folder.
fn from_a_folder(scenes: &[&str]) -> bool {
    ["library-folder", "library-folder-bare", "library-published"]
        .iter()
        .any(|scene| scenes.contains(scene))
}

/// The scenes with Voxtral on a computer that can't run it: what the daemon
/// says of it there.
fn blocked(scenes: &[&str]) -> Option<Compatibility> {
    let (cause, reason) = [
        (
            "library-no-system",
            Some(IncompatibleCause::NoBuildForSystem),
            "no asset for target `x86_64-pc-windows-msvc`",
        ),
        (
            "library-no-processor",
            Some(IncompatibleCause::NoBuildForProcessor),
            "no asset for target `aarch64-unknown-linux-gnu`",
        ),
        (
            "library-no-gpu",
            Some(IncompatibleCause::NoSupportedGpu),
            "no compatible asset for host `x86_64-unknown-linux-gnu`: cpu only",
        ),
        ("library-no-cause", None, "a reason with no cause"),
    ]
    .into_iter()
    .find_map(|(scene, cause, reason)| scenes.contains(&scene).then_some((cause, reason)))?;
    Some(Compatibility {
        compatible: false,
        selected_asset: None,
        reason: Some(reason.into()),
        needs_client_update: false,
        cause,
    })
}

/// The catalog.
fn catalog() -> Vec<RegistryBackend> {
    let mut whisper = entry(
        WHISPER,
        "Whisper",
        "0.3.0",
        "Local Whisper speech-to-text.",
        &[("cuda", 59, true), ("cpu", 20, true)],
        WHISPER_MODELS,
    );
    whisper.installed_version = Some("0.2.1".into());
    whisper.update_available = true;
    let mut s1_mini = entry(
        S1_MINI,
        "S1-mini",
        "0.2.2",
        S1_MINI_DESCRIPTION,
        &[("cuda", 0, true), ("vulkan", 31, false), ("cpu", 0, true)],
        &[("s1-mini-q4_k_m", "post_processor")],
    );
    s1_mini.installed_version = Some("0.2.2".into());
    let mut kokoro = entry(
        KOKORO,
        "Kokoro",
        "0.2.0",
        KOKORO_DESCRIPTION,
        &[("cpu", 0, true)],
        &[("kokoro-82m", "synthesis")],
    );
    kokoro.installed_version = Some("0.2.0".into());
    let mut catalog = vec![
        whisper,
        s1_mini,
        kokoro,
        entry(
            VOXTRAL,
            "Voxtral",
            "0.2.1",
            "Local Voxtral speech-to-text.",
            &[("cuda", 55, false), ("vulkan", 32, false)],
            VOXTRAL_MODELS,
        ),
        entry(
            QWEN_ASR,
            "Qwen ASR",
            "0.1.3",
            "Local Qwen3-ASR speech-to-text.",
            &[
                ("cuda", 57, false),
                ("vulkan", 33, false),
                ("cpu", 16, false),
            ],
            &[
                ("qwen3-asr-0.6b", "transcription"),
                ("qwen3-asr-1.7b", "transcription"),
            ],
        ),
        entry(
            QWEN_TTS,
            "Qwen TTS",
            "0.1.0",
            "Qwen local text-to-speech, 24 kHz, 10 languages. Serves the Qwen3-TTS \
             checkpoints: nine preset voices, or a voice built from a description.",
            &[("cuda", 56, false), ("vulkan", 33, false)],
            &[
                ("qwen3-tts-0.6b-custom-voice", "synthesis"),
                ("qwen3-tts-1.7b-custom-voice", "synthesis"),
                ("qwen3-tts-1.7b-voice-design", "synthesis"),
            ],
        ),
    ];
    catalog.extend(more_catalog());
    catalog
}

/// The rest of the catalog: Mistral, Deepgram and Tidy.
fn more_catalog() -> Vec<RegistryBackend> {
    vec![
        entry(
            MISTRAL,
            "Mistral",
            "0.3.1",
            "Cloud speech-to-text and text-to-speech via the Mistral (Voxtral) API.",
            &[],
            &[
                ("voxtral-mini-transcribe-3", "transcription"),
                ("voxtral-mini-tts-3", "synthesis"),
            ],
        ),
        entry(
            DEEPGRAM,
            "Deepgram",
            "0.2.1",
            "Cloud speech-to-text via the Deepgram API.",
            &[],
            &[("nova-3", "transcription")],
        ),
        entry(
            TIDY,
            "Tidy",
            "0.2.1",
            "Tidies up dictated text before it is typed. Removes filler sounds, collapses \
             stutters, repairs punctuation and spacing, fixes sentence casing, and spells your \
             vocabulary your way.",
            &[("cpu", 1, false)],
            &[("rules-v1", "post_processor")],
        ),
    ]
}

/// What each stage runs: Whisper transcribing, S1-mini post-processing
/// (idle), Kokoro speaking (not loaded yet).
fn stages() -> Vec<(Stage, StageState)> {
    let view = |source: &str, name: &str, model: &str, state| StageState {
        source: Some(source.into()),
        name: Some(name.into()),
        enabled: true,
        model: Some(model.into()),
        loaded: state == ModelState::Loaded,
        state,
        load_failure: None,
        device: None,
    };
    vec![
        (
            Stage::Transcription,
            view(WHISPER, "Whisper", "large-v3-turbo", ModelState::Loaded),
        ),
        (
            Stage::PostProcessing,
            view(S1_MINI, "S1-mini", "s1-mini-q4_k_m", ModelState::Idle),
        ),
        (
            Stage::Synthesis,
            view(KOKORO, "Kokoro", "kokoro-82m", ModelState::NotLoaded),
        ),
    ]
}

impl LibraryPage {
    pub(super) fn pretend_scenes(
        &mut self,
        scenes: &[&str],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if scenes.contains(&"library-loading") {
            self.sync(window, cx);
            cx.notify();
            return;
        }
        self.registry.backends = catalog();
        if scenes.contains(&"library-every-build") {
            self.pretend_every_build();
        }
        if scenes.contains(&"library-three-kinds") {
            // First of those not installed, so a short window shows it.
            let at = self
                .registry
                .backends
                .iter()
                .position(|entry| entry.source == VOXTRAL)
                .unwrap_or(0);
            self.registry.backends.insert(
                at,
                entry(
                    SAMPLE,
                    "Sample",
                    "0.1.0",
                    "A made-up online backend that transcribes, cleans up and speaks.",
                    &[],
                    &[
                        ("sample-transcribe", "transcription"),
                        ("sample-tidy", "post_processor"),
                        ("sample-speak", "synthesis"),
                    ],
                ),
            );
        }
        if scenes.contains(&"library-states") {
            for entry in &mut self.registry.backends {
                match entry.source.as_str() {
                    QWEN_ASR => {
                        entry.compatibility.compatible = false;
                        entry.compatibility.reason =
                            Some("no asset for target `aarch64-unknown-linux-gnu`".into());
                        entry.compatibility.cause = Some(IncompatibleCause::NoBuildForProcessor);
                        entry.builds.clear();
                    }
                    MISTRAL => {
                        entry.compatibility.compatible = false;
                        entry.compatibility.needs_client_update = true;
                        entry.min_client = Some("0.4.0".into());
                    }
                    _ => {}
                }
            }
            self.registry.install_errors.insert(
                QWEN_TTS.into(),
                "The download stopped: connection reset.".into(),
            );
            self.registry.filters.include_incompatible = true;
        }
        if let Some(compatibility) = blocked(scenes) {
            if scenes.contains(&"library-no-system") {
                self.registry.system = System::Windows;
            }
            for entry in &mut self.registry.backends {
                if entry.source == VOXTRAL {
                    entry.compatibility = compatibility.clone();
                    entry.builds.clear();
                }
            }
            self.registry.filters.include_incompatible = true;
        }
        self.registry.generated_at = Some("2026-12-07T18:15:00Z".into());
        self.registry.last_refresh = Some(RefreshOutcome::Ok);
        self.library.backends = backends();
        if from_a_folder(scenes) {
            let accel: &[&str] = if scenes.contains(&"library-folder-bare") {
                &[]
            } else {
                &["cuda"]
            };
            // After Whisper, so a short window shows it.
            self.library
                .backends
                .insert(1, voxtral_from_a_folder(accel));
            for entry in &mut self.registry.backends {
                if entry.source == VOXTRAL {
                    entry.installed_version = Some("0.3.0".into());
                }
            }
        }
        self.library.stages = stages().into_iter().collect();
        self.library.missing_keys.insert(OPENAI.into());
        self.pretend_rest(scenes, window, cx);
    }

    /// S1-mini with a build for every framework.
    fn pretend_every_build(&mut self) {
        let builds = entry(S1_MINI, "", "", "", EVERY_BUILD, &[]).builds;
        for entry in &mut self.registry.backends {
            if entry.source == S1_MINI {
                entry.builds.clone_from(&builds);
            }
        }
    }

    /// Voxtral, 38% through its download.
    fn pretend_download(&mut self) {
        for msg in [
            Input::InstallAccepted {
                source: VOXTRAL.into(),
                install_id: "ins_1".into(),
            },
            Input::Event(RegistryEvent::Progress {
                install_id: "ins_1".into(),
                source: VOXTRAL.into(),
                phase: InstallPhase::Downloading,
                bytes_done: Some(21_915_238),
                bytes_total: Some(57_671_680),
            }),
        ] {
            super::page::update(&mut self.registry, &mut self.library, msg);
        }
    }

    /// "Install manually" open, with what Check found: Qwen ASR's repository,
    /// or Voxtral in a folder, with a `build.json` or without one.
    fn pretend_preview(&mut self, scenes: &[&str], window: &mut Window, cx: &mut Context<Self>) {
        let folder = scenes.contains(&"library-add-folder");
        let bare = scenes.contains(&"library-add-folder-bare");
        let inputs = if folder || bare {
            let mut backend = entry(
                VOXTRAL,
                "Voxtral",
                "0.3.0",
                "Local Voxtral speech-to-text.",
                &[],
                VOXTRAL_MODELS,
            );
            // As the daemon answers for a folder: no release asset to pick.
            backend.compatibility.selected_asset = Some(SelectedAsset {
                accel: vec!["local".into()],
                ..SelectedAsset::default()
            });
            [
                add::Input::Source(AddSource::Folder),
                add::Input::Folder(voxtral_folder()),
                previewed(backend, if bare { &[] } else { &["cuda"] }),
            ]
        } else if let Some(compatibility) = blocked(scenes)
            && scenes.contains(&"library-add")
        {
            let mut backend = entry(
                VOXTRAL,
                "Voxtral",
                "0.2.1",
                "Local Voxtral speech-to-text.",
                &[],
                VOXTRAL_MODELS,
            );
            backend.compatibility = compatibility;
            [
                add::Input::Source(AddSource::Repository),
                add::Input::Url("https://github.com/super-libre/super-stt-voxtral".into()),
                previewed(backend, &[]),
            ]
        } else if scenes.contains(&"library-add") {
            let backend = entry(
                QWEN_ASR,
                "Qwen ASR",
                "0.1.3",
                "Local Qwen3-ASR speech-to-text.",
                &[],
                &[
                    ("qwen3-asr-0.6b", "transcription"),
                    ("qwen3-asr-1.7b", "transcription"),
                ],
            );
            [
                add::Input::Source(AddSource::Repository),
                add::Input::Url("https://github.com/super-libre/super-stt-qwen-asr".into()),
                previewed(
                    backend,
                    if scenes.contains(&"library-every-build") {
                        &["cuda", "rocm", "vulkan", "cpu"]
                    } else {
                        &["cuda", "vulkan", "cpu"]
                    },
                ),
            ]
        } else {
            return;
        };
        for input in inputs {
            add::update(&mut self.registry, input);
        }
        self.open_add(window, cx);
    }

    fn pretend_rest(&mut self, scenes: &[&str], window: &mut Window, cx: &mut Context<Self>) {
        let blocked = blocked(scenes).is_some();
        if !(from_a_folder(scenes) || blocked) || scenes.contains(&"library-installing") {
            self.pretend_download();
        }
        let layout = width::inspector(width::content(window));
        let pick = if scenes.contains(&"library-installing") || from_a_folder(scenes) || blocked {
            Some(VOXTRAL)
        } else if ["library-s1", "library-build", "library-every-build"]
            .iter()
            .any(|scene| scenes.contains(scene))
        {
            Some(S1_MINI)
        } else if scenes.contains(&"library-key") {
            Some(OPENAI)
        } else if scenes.contains(&"library-mistral") {
            Some(MISTRAL)
        } else if scenes.contains(&"library-three-kinds") {
            Some(SAMPLE)
        } else if scenes.contains(&"library-update")
            || scenes.contains(&"library-uninstall")
            || scenes.contains(&"library-menu")
            || (layout == Inspector::Beside
                && !scenes.contains(&"library-empty")
                && !scenes.contains(&"library-none"))
        {
            Some(WHISPER)
        } else {
            None
        };
        if let Some(source) = pick {
            self.pick(source, window, cx);
        }
        if scenes.contains(&"library-empty") {
            self.search.update(cx, |state, cx| {
                state.set_value("parakeet", window, cx);
            });
            self.send(Msg::Library(Input::Search("parakeet".into())), window, cx);
        }
        if scenes.contains(&"library-uninstall") {
            super::page::update(
                &mut self.registry,
                &mut self.library,
                Input::AskUninstall(WHISPER.into()),
            );
            self.library.pending_in_use = true;
        }
        if scenes.contains(&"library-build") {
            super::page::update(
                &mut self.registry,
                &mut self.library,
                Input::AskBuild {
                    source: S1_MINI.into(),
                    framework: "vulkan".into(),
                },
            );
        }
        if scenes.contains(&"library-published") {
            super::page::update(
                &mut self.registry,
                &mut self.library,
                Input::AskPublished(VOXTRAL.into()),
            );
        }
        self.pretend_preview(scenes, window, cx);
        // Show in Library on Kokoro's card, with a search that hides it: the
        // search goes, and Kokoro is picked.
        if scenes.contains(&"library-show") {
            self.search.update(cx, |state, cx| {
                state.set_value("parakeet", window, cx);
            });
            self.send(Msg::Library(Input::Search("parakeet".into())), window, cx);
            self.show(KOKORO, window, cx);
        }
        self.sync(window, cx);
        cx.notify();
    }
}
