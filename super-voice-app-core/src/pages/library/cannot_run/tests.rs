// SPDX-License-Identifier: GPL-3.0-only

use super::*;

const SYSTEMS: [(System, &str); 3] = [
    (System::Linux, "Linux"),
    (System::MacOs, "macOS"),
    (System::Windows, "Windows"),
];

/// Every cause the daemon names has its own, and what this app has no words
/// for reads as no cause at all.
#[test]
fn the_daemons_cause_decides() {
    use IncompatibleCause as Cause;
    let here = System::Windows;
    for (cause, why) in [
        (Some(Cause::NoBuildForSystem), CannotRun::System(here)),
        (Some(Cause::NoBuildForProcessor), CannotRun::Processor),
        (Some(Cause::NoSupportedGpu), CannotRun::Graphics),
        (Some(Cause::Unknown), CannotRun::Unknown),
        (None, CannotRun::Unknown),
    ] {
        assert_eq!(CannotRun::new(cause, here), why, "{cause:?}");
    }
}

/// The sentence names the system the daemon runs on.
#[test]
fn a_missing_system_is_named() {
    for (system, name) in SYSTEMS {
        assert_eq!(
            CannotRun::System(system).words("Voxtral"),
            format!("Voxtral has no version for {name} yet.")
        );
    }
}

/// Each cause has a sentence of its own, naming the backend, without the
/// marks Fluent puts around a value.
#[test]
fn each_cause_has_its_own_sentence() {
    let words = [
        CannotRun::System(System::Linux),
        CannotRun::Processor,
        CannotRun::Graphics,
        CannotRun::Unknown,
    ]
    .map(|why| why.words("Voxtral"));
    for (i, sentence) in words.iter().enumerate() {
        assert!(sentence.contains("Voxtral"), "{sentence:?}");
        assert!(sentence.ends_with('.'), "{sentence:?}");
        assert!(!sentence.contains(['\u{2068}', '\u{2069}']), "{sentence:?}");
        assert!(!words[..i].contains(sentence), "said twice: {sentence}");
    }
}
