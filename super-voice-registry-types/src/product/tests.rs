// SPDX-License-Identifier: GPL-3.0-only
//! The Super Voice manifest rules, read through the shared parser.

use super::Generation;
use super::{Contract, ModelRole, Product, SUPER_VOICE, Voice, VoiceKind, VoiceManifestError};
use crate::index::IndexModel;
use crate::manifest::{Manifest, ManifestError};

const VALID: &str = r#"
    [backend]
    source = "github.com/x/y"
    name = "Y"
    version = "1.0.0"
    kind = "wasm"
    entrypoint = "y.wasm"
    id = "com.example.y"
    product = "super-voice"
    contract = "v4"
    description = "Test backend."
    "#;

/// The Super Voice rule `text` breaks. Panics when it parses, or when
/// something other than a Super Voice rule refuses it.
fn refusal(text: &str) -> VoiceManifestError {
    match Manifest::parse(text) {
        Err(ManifestError::Product(e)) => *e
            .downcast::<VoiceManifestError>()
            .expect("the refusal is a Super Voice rule"),
        other => panic!("expected a Super Voice rule to refuse this, got {other:?}"),
    }
}

/// `VALID` plus one synthesis model, so the voice rules have something to
/// attach to. `body` is appended inside the model table.
fn with_model(body: &str) -> String {
    model("synthesis", body)
}

/// `VALID` plus one model of `role`. `body` is appended inside the model
/// table.
fn model(role: &str, body: &str) -> String {
    format!(
        "{VALID}
        [[models]]
        name = \"m\"
        role = \"{role}\"
        primary_language = \"en\"
        supported_languages = [\"en\", \"es\"]
        supported_devices = [\"cpu\"]
        {body}
        "
    )
}

/// [`model`] under v5, the first generation with the word confidence keys.
fn model_v5(role: &str, body: &str) -> String {
    model(role, body).replace("contract = \"v4\"", "contract = \"v5\"")
}

/// The shared parser already refuses a manifest without the key; this is
/// the half it lets through, a key holding nothing to show.
#[test]
fn an_empty_description_is_refused() {
    for blank in ["\"\"", "\"   \""] {
        let text = VALID.replace("\"Test backend.\"", blank);
        assert!(
            matches!(refusal(&text), VoiceManifestError::EmptyDescription),
            "description = {blank} must be refused"
        );
    }
}

#[test]
fn a_model_declaring_no_voice_fields_accepts_presets_only() {
    let m = Manifest::parse(&with_model("")).expect("voice fields are all optional");
    let model = &m.models[0];
    assert_eq!(model.product.voice_kinds, vec![VoiceKind::Preset]);
    assert!(model.product.voices.is_empty());
    assert!(model.product.default_voice.is_none());
    assert!(model.product.max_input_chars.is_none());
    assert!(model.product.output_sample_rate.is_none());
}

#[test]
fn parses_preset_voices_with_a_default() {
    let m = Manifest::parse(&with_model(
        r#"
        default_voice = "bella"
        output_sample_rate = 24000
        max_input_chars = 500
        voices = [
            { id = "bella", label = "Bella", language = "en", tags = ["warm"] },
            { id = "nova" },
        ]
        "#,
    ))
    .expect("a well-formed voice table parses");
    let model = &m.models[0];
    assert_eq!(model.product.voices.len(), 2);
    assert_eq!(model.product.voices[0].display_name(), "Bella");
    // `label` absent falls back to the bare id.
    assert_eq!(model.product.voices[1].display_name(), "nova");
    assert_eq!(model.product.default_voice.as_deref(), Some("bella"));
    assert_eq!(model.product.max_input_chars, Some(500));
    assert_eq!(model.product.output_sample_rate, Some(24000));
}

#[test]
fn rejects_duplicate_voice_ids() {
    let err = refusal(&with_model(
        r#"
        default_voice = "bella"
        voices = [{ id = "bella" }, { id = "bella" }]
        "#,
    ));
    assert!(matches!(err, VoiceManifestError::DuplicateVoiceId { .. }));
}

#[test]
fn rejects_voices_without_a_default() {
    let err = refusal(&with_model(r#"voices = [{ id = "bella" }]"#));
    assert!(matches!(
        err,
        VoiceManifestError::MissingDefaultVoice { .. }
    ));
}

#[test]
fn rejects_a_default_voice_that_names_nothing() {
    let err = refusal(&with_model(
        r#"
        default_voice = "ghost"
        voices = [{ id = "bella" }]
        "#,
    ));
    assert!(matches!(
        err,
        VoiceManifestError::UnknownDefaultVoice { .. }
    ));
}

#[test]
fn rejects_a_voice_language_the_model_does_not_support() {
    let err = refusal(&with_model(
        r#"
        default_voice = "bella"
        voices = [{ id = "bella", language = "ja" }]
        "#,
    ));
    assert!(matches!(
        err,
        VoiceManifestError::VoiceLanguageUnsupported { .. }
    ));
}

#[test]
fn rejects_an_empty_voice_kinds_list() {
    let err = refusal(&with_model("voice_kinds = []"));
    assert!(matches!(err, VoiceManifestError::VoiceKindsEmpty { .. }));
}

#[test]
fn cloning_requires_a_reference_length_bound() {
    let err = refusal(&with_model(r#"voice_kinds = ["cloned"]"#));
    assert!(matches!(
        err,
        VoiceManifestError::CloneMissingRefSeconds { .. }
    ));

    let m = Manifest::parse(&with_model(
        r#"
        voice_kinds = ["preset", "cloned"]
        clone_ref_seconds = 12.0
        "#,
    ))
    .expect("cloned + a bound parses");
    assert_eq!(m.models[0].product.clone_ref_seconds, Some(12.0));
}

#[test]
fn rejects_a_reference_bound_without_cloning() {
    let err = refusal(&with_model("clone_ref_seconds = 12.0"));
    assert!(matches!(
        err,
        VoiceManifestError::CloneRefSecondsRequiresCloned { .. }
    ));
}

#[test]
fn rejects_a_non_positive_reference_bound() {
    for bad in ["0.0", "-3.0", "nan"] {
        let err = refusal(&with_model(&format!(
            "voice_kinds = [\"cloned\"]\nclone_ref_seconds = {bad}"
        )));
        assert!(
            matches!(err, VoiceManifestError::CloneRefSecondsInvalid { .. }),
            "clone_ref_seconds = {bad} must be rejected, got {err:?}"
        );
    }
}

/// The transcript requirement rides on cloning: on its own it would
/// promise a rule the daemon has no cloned voice to apply it to.
#[test]
fn a_transcript_requirement_needs_cloning() {
    let err = refusal(&with_model("clone_needs_transcript = true"));
    assert!(matches!(
        err,
        VoiceManifestError::CloneTranscriptRequiresCloned { .. }
    ));

    let m = Manifest::parse(&with_model(
        r#"
        voice_kinds = ["cloned"]
        clone_ref_seconds = 20.0
        clone_needs_transcript = true
        "#,
    ))
    .expect("cloning may require a transcript");
    assert!(m.models[0].product.clone_needs_transcript);
    assert!(
        !Manifest::parse(&with_model(""))
            .expect("defaults parse")
            .models[0]
            .product
            .clone_needs_transcript,
        "a model that says nothing needs no transcript"
    );
}

#[test]
fn rejects_a_zero_max_input_chars() {
    let err = refusal(&with_model("max_input_chars = 0"));
    assert!(matches!(err, VoiceManifestError::MaxInputCharsZero { .. }));
}

#[test]
fn rejects_an_implausible_output_sample_rate() {
    for bad in [7999, 192_001] {
        let err = refusal(&with_model(&format!("output_sample_rate = {bad}")));
        assert!(matches!(
            err,
            VoiceManifestError::OutputSampleRateOutOfRange { .. }
        ));
    }
    assert!(Manifest::parse(&with_model("output_sample_rate = 48000")).is_ok());
}

/// The clients that skip the consent dialog are exactly the workspace's apps,
/// CLIs and indicators: each binary whose name ends in `-app` or `-cli`,
/// whichever crate builds it (the app's crate is super-voice-gpui, its binary
/// super-voice-app), and each binary of a crate in `indicators/`, plus the
/// CLI under the command's own name (`voice`), which is what Windows
/// installs it as. One left out would show its user a dialog meant for
/// strangers; one named that is not ours would be trusted for its name
/// alone.
#[test]
fn the_first_party_clients_are_the_workspaces_apps_and_clis() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let binaries_in = |dir: &std::path::Path| -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter_map(|entry| std::fs::read_to_string(entry.path().join("Cargo.toml")).ok())
            .flat_map(|manifest| binaries(&manifest))
            .collect()
    };
    let mut ours: Vec<String> = binaries_in(&root)
        .into_iter()
        .filter(|name| name.ends_with("-app") || name.ends_with("-cli"))
        .chain(binaries_in(&root.join("indicators")))
        .chain([SUPER_VOICE.short_name.to_string()])
        .collect();
    ours.sort();
    let mut named: Vec<&str> = SUPER_VOICE.clients.to_vec();
    named.sort_unstable();
    assert_eq!(named, ours);
}

/// The binaries a crate's manifest names: its `[[bin]]` tables, or the
/// package itself when it has none.
fn binaries(manifest: &str) -> Vec<String> {
    let manifest: toml::Table = manifest.parse().unwrap();
    let name = |table: &toml::Value| table.get("name")?.as_str().map(str::to_string);
    match manifest.get("bin").and_then(toml::Value::as_array) {
        Some(bins) => bins.iter().filter_map(name).collect(),
        None => manifest.get("package").and_then(name).into_iter().collect(),
    }
}

/// Super Voice's manifests name it by the slug its daemon goes by, so a
/// manifest for the daemon is a manifest for the product.
#[test]
fn a_manifest_names_super_voice() {
    assert_eq!(Voice::SLUG, "super-voice");
    assert_eq!(SUPER_VOICE.slug, Voice::SLUG);
}

/// A manifest written for Super STT is Super Voice's own, at every generation
/// including v4, where the product is required. These are the backends
/// published before the rename.
#[test]
fn a_super_stt_manifest_is_read_as_super_voices() {
    for contract in ["v2", "v3", "v4"] {
        let text = at(
            contract,
            "id = \"com.example.y\"\nproduct = \"super-stt\"",
            "",
        );
        let m = Manifest::parse(&text).unwrap_or_else(|e| panic!("{contract}: {e}"));
        assert_eq!(m.backend.product.as_deref(), Some("super-stt"));
    }
}

/// The versions each generation is reported as needing are the releases
/// that shipped them. A daemon that predates a generation shows this to the
/// user as what to update to.
#[test]
fn each_generation_names_the_release_that_shipped_it() {
    assert_eq!(Contract::V1.min_client(), "0.2.0");
    assert_eq!(Contract::V2.min_client(), "0.2.4-beta.1");
    assert_eq!(Contract::V3.min_client(), "0.3.0");
    assert_eq!(Contract::V4.min_client(), "0.3.0");
    assert_eq!(Contract::V5.min_client(), "0.4.0-beta.1");
    assert_eq!(Contract::LATEST, Contract::V5);
}

/// `VALID` with `contract` set to `contract` and `backend` lines in place of
/// its `id` and `product`, plus one model with `model` inside it.
fn at(contract: &str, backend: &str, model: &str) -> String {
    let head = VALID
        .replace("contract = \"v4\"", &format!("contract = \"{contract}\""))
        .replace("    id = \"com.example.y\"\n", "")
        .replace("    product = \"super-voice\"\n", "");
    format!(
        "{head}
        {backend}
        [[models]]
        name = \"m\"
        primary_language = \"en\"
        supported_languages = [\"en\"]
        supported_devices = [\"cpu\"]
        {model}
        "
    )
}

/// v4 is v3 plus a required `[backend].product`. Both v2 and later require
/// `[backend].id`.
#[test]
fn v4_requires_the_product_and_v2_the_id() {
    let id = "id = \"com.example.y\"";
    match Manifest::parse(&at("v4", id, "")) {
        Err(ManifestError::FieldRequiredByContract {
            field, previous, ..
        }) => {
            assert_eq!(field, "[backend].product");
            assert_eq!(previous.as_deref(), Some("v3"));
        }
        other => panic!("v4 without a product must be refused, got {other:?}"),
    }
    for contract in ["v2", "v3", "v4"] {
        match Manifest::parse(&at(contract, "product = \"super-voice\"", "")) {
            Err(ManifestError::FieldRequiredByContract { field, .. }) => {
                assert_eq!(field, "[backend].id");
            }
            other => panic!("{contract} without an id must be refused, got {other:?}"),
        }
    }
    let m = Manifest::parse(&at("v4", &format!("{id}\nproduct = \"super-voice\""), ""))
        .expect("v4 with a product parses");
    assert_eq!(m.backend.contract, Contract::V4);
    assert_eq!(m.backend.product.as_deref(), Some("super-voice"));
}

/// Below v4 the product is optional, because every backend published before
/// the field existed is a speech-to-text backend of this line. One may still
/// name it. These are the manifests Super STT's published backends carry.
#[test]
fn older_generations_may_name_the_product_or_leave_it_out() {
    let id = "id = \"com.example.y\"";
    for contract in ["v1", "v2", "v3"] {
        let without = Manifest::parse(&at(contract, id, ""))
            .unwrap_or_else(|e| panic!("{contract} without a product: {e}"));
        assert_eq!(without.backend.product, None);
        Manifest::parse(&at(
            contract,
            &format!("{id}\nproduct = \"super-voice\""),
            "",
        ))
        .unwrap_or_else(|e| panic!("{contract} with a product: {e}"));
    }
}

/// `prepare_files` is a v4 field: a v3 manifest that declares it is refused,
/// naming the field, and a v4 one parses with it.
#[test]
fn prepare_files_requires_v4() {
    let id = "id = \"com.example.y\"";
    let model = r#"prepare_files = ["m/config.json"]
        files = [{ url = "https://h/config.json", destination = "m/config.json" }]"#;
    match Manifest::parse(&at("v3", id, model)) {
        Err(ManifestError::FieldRequiresContract {
            field,
            since,
            declared,
        }) => {
            assert_eq!(field, "[[models]].prepare_files");
            assert_eq!(since, "v4");
            assert_eq!(declared, "v3");
        }
        other => panic!("prepare_files under v3 must be refused, got {other:?}"),
    }
    let m = Manifest::parse(&with_model(model)).expect("prepare_files under v4 parses");
    assert_eq!(m.models[0].prepare_files, ["m/config.json"]);
}

/// `role` and `force_preview_support` are v2 fields: a v1 manifest that
/// spells either one is refused, naming the field.
#[test]
fn v2_model_fields_are_refused_under_v1() {
    for key in ["role = \"post_processor\"", "force_preview_support = true"] {
        match Manifest::parse(&at("v1", "", key)) {
            Err(ManifestError::FieldRequiresContract {
                since, declared, ..
            }) => {
                assert_eq!(since, "v2");
                assert_eq!(declared, "v1");
            }
            other => panic!("`{key}` under v1 must be refused, got {other:?}"),
        }
    }
}

/// v3 adds no field, and keeps everything v2 does.
#[test]
fn v3_is_v2_with_nothing_removed() {
    let fields = "role = \"post_processor\"\nforce_preview_support = true";
    for contract in ["v2", "v3"] {
        let m = Manifest::parse(&at(contract, "id = \"com.example.y\"", fields))
            .unwrap_or_else(|e| panic!("{contract}: {e}"));
        assert!(m.models[0].product.role.is_post_processor());
        assert!(m.models[0].product.force_preview_support);
    }
}

/// A model that leaves `role` out transcribes, in a manifest and in an index
/// published before the field existed.
#[test]
fn a_missing_role_reads_as_transcription() {
    let m = Manifest::parse(&at("v1", "", "")).expect("parses");
    assert_eq!(m.models[0].product.role, ModelRole::Transcription);

    let model: IndexModel =
        serde_json::from_str(r#"{"name":"m","supported_devices":["cpu"]}"#).expect("parses");
    assert_eq!(model.product.role, "transcription");
}

/// Text to speech starts at v4: a synthesis model, or a synthesis key, under
/// an older contract is refused. A daemon of that generation would list the
/// backend and then fail to install it.
#[test]
fn synthesis_requires_v4() {
    let id = "id = \"com.example.y\"";
    for contract in ["v2", "v3"] {
        let err = refusal(&at(contract, id, "role = \"synthesis\""));
        assert!(
            matches!(&err, VoiceManifestError::SynthesisRequiresV4 { declared, .. }
                if declared.to_string() == contract),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            format!(
                "model `m` has role = synthesis, which requires `contract = \"v4\"`; this \
                 manifest declares `contract = \"{contract}\"`"
            )
        );
        match Manifest::parse(&at(
            contract,
            id,
            "role = \"synthesis\"\nvoice_kinds = [\"preset\"]",
        )) {
            Err(ManifestError::FieldRequiresContract { field, since, .. }) => {
                assert_eq!(field, "[[models]].voice_kinds");
                assert_eq!(since, "v4");
            }
            other => panic!("voice_kinds under {contract} must be refused, got {other:?}"),
        }
    }
}

/// A manifest naming any product but Super Voice, or Super STT, which it
/// continues, is refused. Super TTS's included: its `v1` is not this line's.
#[test]
fn a_manifest_for_another_product_is_refused() {
    for product in ["super-tts", "super-voices"] {
        let other = VALID.replace("\"super-voice\"", &format!("\"{product}\""));
        match Manifest::parse(&other) {
            Err(ManifestError::OtherProduct { declared, expected }) => {
                assert_eq!(declared, product);
                assert_eq!(expected, "super-voice");
            }
            other => panic!("{product} must be refused, got {other:?}"),
        }
    }
}

/// A role this build does not know is refused, naming it.
#[test]
fn an_unknown_role_is_refused() {
    let err = Manifest::parse(&model("dictation", "")).expect_err("an unknown role is refused");
    assert!(err.to_string().contains("dictation"), "{err}");
}

/// Each role parses, and the index carries it as the manifest spells it.
#[test]
fn every_role_parses_and_reaches_the_index() {
    for (spelled, role) in [
        ("transcription", ModelRole::Transcription),
        ("post_processor", ModelRole::PostProcessor),
        ("synthesis", ModelRole::Synthesis),
    ] {
        let m = Manifest::parse(&model(spelled, "")).expect("parses");
        assert_eq!(m.models[0].product.role, role);
        assert_eq!(
            Voice::index_model(&m.capabilities.product, &m.models[0]).role,
            spelled
        );
    }
    let indexed: IndexModel =
        serde_json::from_str(r#"{"name":"m","supported_devices":["cpu"],"role":"synthesis"}"#)
            .expect("parses");
    assert_eq!(indexed.product.role, "synthesis");
    assert!(
        !indexed.product.accepts_context,
        "an index from before the field reads as taking no context"
    );
}

/// A model declaring `accepts_context` is marked in the index, and so is each
/// speech-to-text model of a backend still declaring the deprecated
/// `[capabilities] context`. Text to speech is never handed a context.
#[test]
fn the_index_says_which_models_take_a_context() {
    for (role, on_model, on_backend, takes) in [
        ("transcription", true, false, true),
        ("post_processor", true, false, true),
        ("transcription", false, false, false),
        ("transcription", false, true, true),
        ("post_processor", false, true, true),
        ("synthesis", false, true, false),
    ] {
        let mut text = model(
            role,
            if on_model {
                "accepts_context = true"
            } else {
                ""
            },
        );
        if on_backend {
            text = text.replacen(
                "[[models]]",
                "[capabilities]\ncontext = true\n[[models]]",
                1,
            );
        }
        let m = Manifest::parse(&text).expect("parses");
        assert_eq!(
            Voice::index_model(&m.capabilities.product, &m.models[0]).accepts_context,
            takes,
            "{role}, on the model = {on_model}, on the backend = {on_backend}"
        );
    }
}

/// `accepts_context` is declared under any generation, as the backend flag it
/// replaces was: a v1 backend moving off `[capabilities] context` must not need
/// a newer contract, and with it a newer daemon, to keep its context.
#[test]
fn accepts_context_is_not_tied_to_a_generation() {
    let m = Manifest::parse(&at("v1", "", "accepts_context = true"))
        .expect("accepts_context under v1 parses");
    assert!(m.models[0].product.accepts_context);
}

/// An entry's `supports` lists the dictation context when any of its models
/// takes one, and voice cloning when any clones, in that order, beside what
/// the engine lists from the models' devices.
#[test]
fn the_index_entry_lists_what_its_models_do() {
    use crate::index::supports::{DICTATION_CONTEXT, VOICE_CLONING};
    let indexed = |accepts_context: bool, clones_voices: bool| IndexModel {
        name: "m".to_string(),
        provider: String::new(),
        supported_devices: vec!["cpu".to_string()],
        product: super::VoiceIndexModel {
            role: "transcription".to_string(),
            accepts_context,
            clones_voices,
            reports_word_confidence: false,
        },
    };
    assert!(Voice::index_supports(&[]).is_empty());
    assert!(Voice::index_supports(&[indexed(false, false)]).is_empty());
    assert_eq!(
        Voice::index_supports(&[indexed(false, false), indexed(true, false)]),
        [DICTATION_CONTEXT]
    );
    assert_eq!(
        Voice::index_supports(&[indexed(false, true), indexed(true, false)]),
        [DICTATION_CONTEXT, VOICE_CLONING]
    );
}

/// A synthesis model taking `voice:<uuid>` ids is marked in the index as
/// cloning voices, and one taking only presets is not, nor one from an index
/// published before the field. Its entry lists voice cloning beside the
/// engine's own entries.
#[test]
fn the_index_says_which_models_clone_voices() {
    let preset = Manifest::parse(&with_model("")).expect("parses");
    let cloning = Manifest::parse(&with_model(
        "voice_kinds = [\"preset\", \"cloned\"]\nclone_ref_seconds = 12.0",
    ))
    .expect("parses");
    let indexed = |m: &Manifest| Voice::index_model(&m.capabilities.product, &m.models[0]);
    assert!(!indexed(&preset).clones_voices);
    assert!(indexed(&cloning).clones_voices);

    let model: IndexModel =
        serde_json::from_str(r#"{"name":"m","supported_devices":["cpu"],"role":"synthesis"}"#)
            .expect("parses");
    assert!(!model.product.clones_voices);

    let entry = crate::index::IndexBackend::from_manifest(
        "y".to_string(),
        cloning,
        "1.0.0".to_string(),
        "v1.0.0".to_string(),
        crate::index::IndexAssets::default(),
        None,
    );
    assert_eq!(
        entry.supports,
        ["cpu", crate::index::supports::VOICE_CLONING]
    );
}

/// One backend can serve both features.
#[test]
fn one_backend_holds_models_of_both_features() {
    let text = format!(
        "{}
        [[models]]
        name = \"s\"
        role = \"synthesis\"
        primary_language = \"en\"
        supported_languages = [\"en\"]
        supported_devices = [\"cpu\"]
        ",
        model("transcription", "")
    );
    let m = Manifest::parse(&text).expect("both features in one backend");
    let roles: Vec<_> = m.models.iter().map(|m| m.product.role).collect();
    assert_eq!(roles, [ModelRole::Transcription, ModelRole::Synthesis]);
}

/// A synthesis key on a speech-to-text model, or a speech-to-text key on a
/// synthesis model, is refused: it would mean nothing there.
#[test]
fn a_key_of_another_feature_is_refused() {
    for (role, body, key) in [
        (
            "transcription",
            "voices = [{ id = \"a\" }]\ndefault_voice = \"a\"",
            "default_voice",
        ),
        ("post_processor", "max_input_chars = 10", "max_input_chars"),
        ("transcription", "voice_kinds = [\"cloned\"]", "voice_kinds"),
        (
            "synthesis",
            "force_preview_support = true",
            "force_preview_support",
        ),
        ("synthesis", "accepts_context = true", "accepts_context"),
    ] {
        match refusal(&model(role, body)) {
            VoiceManifestError::FieldNotForRole { key: refused, .. } => {
                assert_eq!(refused, key, "{role}: {body}");
            }
            other => panic!("{role} with {body} must be refused, got {other:?}"),
        }
    }
    let m = Manifest::parse(&model("transcription", "force_preview_support = true"))
        .expect("a speech-to-text key on a speech-to-text model");
    assert!(m.models[0].product.force_preview_support);
}

/// A file that names a host is refused on a speech-to-text model until the
/// daemon picks between variants there; one that does not is the plain shape
/// and still parses.
#[test]
fn a_file_variant_is_refused_for_speech_to_text() {
    let file = |selector: &str| {
        format!("files = [{{ url = \"https://h/w.bin\", destination = \"w.bin\"{selector} }}]")
    };
    assert!(Manifest::parse(&model("transcription", &file(""))).is_ok());
    assert!(matches!(
        refusal(&model("transcription", &file(", accel = \"cuda\""))),
        VoiceManifestError::FileVariantNotSupported { .. }
    ));
}

/// A post-processor is handed a finished transcript, so it cannot also be a
/// realtime model; a manifest declaring both is refused where it is parsed,
/// which is also where the indexer reads it.
#[test]
fn a_realtime_post_processor_is_refused() {
    let tail = "realtime = true";
    let with_websocket = |text: String| format!("{text}\n[capabilities]\nwebsocket = true\n");
    assert!(matches!(
        refusal(&with_websocket(model("post_processor", tail))),
        VoiceManifestError::RealtimePostProcessor { .. }
    ));
    assert!(
        Manifest::parse(&with_websocket(model("transcription", tail))).is_ok(),
        "a realtime transcription model is fine"
    );
}

/// `[capabilities] context` is read beside the shared `websocket`.
#[test]
fn context_is_read_from_capabilities() {
    let m = Manifest::parse(&format!("{VALID}\n[capabilities]\ncontext = true\n")).expect("parses");
    assert!(m.capabilities.product.context);
    assert!(!m.capabilities.websocket);
}

#[test]
fn rejects_the_reserved_streaming_input_capability() {
    let t = format!("{VALID}\n[capabilities]\nstreaming_input = true\n");
    let err = refusal(&t);
    assert!(matches!(err, VoiceManifestError::StreamingInputReserved));
    // The neighbouring capability is unaffected.
    let ok = format!("{VALID}\n[capabilities]\nwebsocket = true\n");
    assert!(Manifest::parse(&ok).is_ok());
}

/// The menu bar item runs from the bundle's `Contents/Helpers`, where the
/// daemon gives Super Voice's own clients a token without asking.
#[test]
fn the_menu_bar_helper_is_a_first_party_client() {
    assert!(SUPER_VOICE.clients.contains(&"super-voice-menu-bar"));
}

/// `[capabilities] websocket` and no model.
const WEBSOCKET: &str = "\n[capabilities]\nwebsocket = true\n";

/// A transcription model with `realtime = true` and no `[capabilities]`. The
/// indexer never runs `validate_runtime`, so the parse itself must refuse it.
const REALTIME_MODEL_WITHOUT_WEBSOCKET: &str = r#"
    [[models]]
    name = "m"
    primary_language = "en"
    supported_languages = ["en"]
    supported_devices = ["cpu"]
    realtime = true
    "#;

const WEBSOCKET_AND_REALTIME_MODEL: &str = r#"
    [capabilities]
    websocket = true

    [[models]]
    name = "m"
    primary_language = "en"
    supported_languages = ["en"]
    supported_devices = ["cpu"]
    realtime = true
    "#;

/// `VALID` as a subprocess backend of `contract`, with `tail` appended.
fn subprocess(contract: &str, tail: &str) -> String {
    let head = VALID
        .replace("kind = \"wasm\"", "kind = \"subprocess\"")
        .replace("entrypoint = \"y.wasm\"", "entrypoint = \"y\"")
        .replace("contract = \"v4\"", &format!("contract = \"{contract}\""));
    format!("{head}{tail}")
}

/// Older daemons cannot open the session, so they would list the backend and
/// then fail its realtime model.
#[test]
fn subprocess_realtime_requires_v5() {
    for contract in ["v3", "v4"] {
        for tail in [WEBSOCKET, REALTIME_MODEL_WITHOUT_WEBSOCKET] {
            let err = refusal(&subprocess(contract, tail));
            assert!(
                matches!(&err, VoiceManifestError::SubprocessRealtimeRequiresV5 { declared }
                    if declared.to_string() == contract),
                "{err:?}"
            );
            assert_eq!(
                err.to_string(),
                format!(
                    "realtime on a subprocess backend requires `contract = \"v5\"`; this \
                     manifest declares `contract = \"{contract}\"`"
                )
            );
        }
    }
    assert!(Manifest::parse(&subprocess("v5", WEBSOCKET_AND_REALTIME_MODEL)).is_ok());
}

/// A WASM backend has always served realtime, under any generation.
#[test]
fn wasm_realtime_needs_no_new_generation() {
    assert!(Manifest::parse(&format!("{VALID}{WEBSOCKET_AND_REALTIME_MODEL}")).is_ok());
}

#[test]
fn only_v5_lets_a_subprocess_backend_serve_websocket() {
    assert!(!Voice::subprocess_websocket(Contract::V4));
    assert!(Voice::subprocess_websocket(Contract::V5));
}

/// A transcription model says it reports word confidence with one bool, and
/// one that says nothing reports none.
#[test]
fn a_transcription_model_declares_its_word_confidence() {
    for (body, reports) in [
        ("reports_word_confidence = true", true),
        ("reports_word_confidence = false", false),
        ("", false),
    ] {
        let m = Manifest::parse(&model_v5("transcription", body))
            .unwrap_or_else(|e| panic!("{body}: {e}"));
        assert_eq!(
            m.models[0].product.reports_word_confidence, reports,
            "{body}"
        );
    }
}

/// A wrong value is a manifest error, as for every other key. The message says
/// which key it is about, which the parser's own does not.
#[test]
fn a_wrong_word_confidence_value_is_refused_by_name() {
    for (role, key, value) in [
        ("transcription", "reports_word_confidence", "\"raw\""),
        ("transcription", "reports_word_confidence", "1"),
        ("post_processor", "reads_word_confidence", "\"yes\""),
    ] {
        let error = Manifest::parse(&model_v5(role, &format!("{key} = {value}")))
            .expect_err(value)
            .to_string();
        assert!(error.contains(&format!("`{key}`: ")), "{error}");
    }
}

/// A `[models.word_confidence]` table is an unknown key like any other: the
/// manifest parses under every generation, and its model reports no word
/// confidence.
#[test]
fn an_unknown_word_confidence_table_is_ignored() {
    for contract in ["v3", "v4", "v5"] {
        let text = at(
            contract,
            "id = \"com.example.y\"\nproduct = \"super-voice\"",
            "[models.word_confidence]\nreports = \"alternatives\"",
        );
        let m = Manifest::parse(&text).unwrap_or_else(|e| panic!("{contract}: {e}"));
        assert_eq!(m.models.len(), 1, "{contract}");
        assert!(!m.models[0].product.reports_word_confidence, "{contract}");
    }
}

/// Each key belongs to one stage: words come from a transcription model and
/// go to a post-processor. Text to speech takes neither.
#[test]
fn word_confidence_keys_are_refused_on_other_roles() {
    const REPORTS: &str = "reports_word_confidence = true";
    const READS: &str = "reads_word_confidence = true";
    for (role, body, key) in [
        ("post_processor", REPORTS, "reports_word_confidence"),
        ("synthesis", REPORTS, "reports_word_confidence"),
        ("transcription", READS, "reads_word_confidence"),
        ("synthesis", READS, "reads_word_confidence"),
    ] {
        match refusal(&model_v5(role, body)) {
            VoiceManifestError::FieldNotForRole { key: refused, .. } => {
                assert_eq!(refused, key, "{role}: {body}");
            }
            other => panic!("{role} with {key} must be refused, got {other:?}"),
        }
    }
    let m =
        Manifest::parse(&model_v5("post_processor", READS)).expect("a post-processor reads words");
    assert!(m.models[0].product.reads_word_confidence);
    let m = Manifest::parse(&model_v5("post_processor", "")).expect("parses");
    assert!(!m.models[0].product.reads_word_confidence);
}

/// The word confidence keys are v5 fields, on a WASM backend and a subprocess
/// one alike. An older contract that spells either is refused, naming the key,
/// the contract it needs and the one declared. Its default counts as spelling
/// it, as for every field the table gates.
#[test]
fn word_confidence_requires_v5() {
    for (role, key) in [
        ("transcription", "reports_word_confidence"),
        ("post_processor", "reads_word_confidence"),
    ] {
        for (value, kind) in [
            ("true", "wasm"),
            ("true", "subprocess"),
            ("false", "wasm"),
            ("false", "subprocess"),
        ] {
            let under = |contract: &str| {
                model(role, &format!("{key} = {value}"))
                    .replace("contract = \"v4\"", &format!("contract = \"{contract}\""))
                    .replace("kind = \"wasm\"", &format!("kind = \"{kind}\""))
            };
            for contract in ["v2", "v3", "v4"] {
                let error = Manifest::parse(&under(contract))
                    .expect_err("an older contract does not have the key")
                    .to_string();
                assert_eq!(
                    error,
                    format!(
                        "`[[models]].{key}` requires `contract = \"v5\"`, but this manifest \
                         declares `contract = \"{contract}\"` — raise the contract to use the \
                         field, or remove the field to stay on `{contract}`"
                    )
                );
            }
            Manifest::parse(&under("v5")).unwrap_or_else(|e| panic!("{kind}, {value}: {e}"));
        }
    }
}

/// The rule keeps a manifest out. A backend already installed here is read
/// without it, so it stays in the catalog and keeps what it declares.
#[test]
fn an_installed_backend_below_v5_keeps_its_word_confidence() {
    let text = model("transcription", "reports_word_confidence = true");
    let m = Manifest::parse_installed(&text).expect("an installed backend stays");
    assert_eq!(m.backend.contract, Contract::V4);
    assert!(m.models[0].product.reports_word_confidence);
}

/// The index says which models report word confidence, and the entry lists
/// word confidence when any model does. A model of an index from before the
/// field reads as reporting none.
#[test]
fn the_index_says_which_models_report_word_confidence() {
    let m = Manifest::parse(&model_v5("transcription", "reports_word_confidence = true"))
        .expect("parses");
    let indexed = Voice::index_model(&m.capabilities.product, &m.models[0]);
    assert_eq!(
        serde_json::to_value(&indexed).unwrap()["reports_word_confidence"],
        true
    );
    let before = serde_json::from_str::<IndexModel>(r#"{"name":"m","supported_devices":["cpu"]}"#)
        .expect("parses");
    assert!(!before.product.reports_word_confidence);

    let entry = crate::index::IndexBackend::from_manifest(
        "y".to_string(),
        m,
        "1.0.0".to_string(),
        "v1.0.0".to_string(),
        crate::index::IndexAssets::default(),
        None,
    );
    assert_eq!(
        entry.supports,
        ["cpu", crate::index::supports::WORD_CONFIDENCE]
    );
}
