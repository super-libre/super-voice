// SPDX-License-Identifier: GPL-3.0-only
//! Drives the daemon's real `SubprocessBackend` orchestration (manifest parse,
//! socket, systemd-run spawn, ping/load/status/transcribe, teardown) against the
//! `mock_backend` fixture — no GPU, model, or network. Needs a systemd `--user`
//! session, so it is gated behind `SUPER_VOICE_TEST_SUBPROCESS=1` and skipped on
//! hosted CI runners.
//!
//! Run: `SUPER_VOICE_TEST_SUBPROCESS=1` cargo test -p super-voice-daemon \
//!        --features test-fixtures --test `subprocess_mock` -- --nocapture
#![cfg(feature = "test-fixtures")]

mod common;

use std::path::Path;
use super_engine_daemon::realtime::{CONSUMER_INCOMING_CAPACITY, ConsumerStreamTransport, WsFrame};
use super_voice_daemon::stt_models::subprocess::SubprocessBackend;
use super_voice_daemon::stt_models::transcribe::Transcribe;
use super_voice_shared::word_confidence::Scale;

/// A scale for the mock's numbers: the transport carries whatever it is given.
const SCALE: Scale = Scale::new(4.0, 2.0);

/// Install the process-wide rustls crypto provider.
///
/// `SubprocessBackend::spawn` provisions the model's files first, which builds
/// a `reqwest` client — and that panics with "No provider set" when no default
/// provider is installed. The daemon binary installs one at startup; a test
/// driving `spawn` directly has to do it itself. Idempotent, so every test can
/// call it (the `Err` is the "already installed" case).
fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Removes the per-test backend dir on scope exit — including panic unwinds, so a
/// failed assertion doesn't leak `~/.cache/super-stt-mock-test-<pid>`.
///
/// Also the cache dir the daemon grants that backend, which is named after the
/// backend dir and lives under the real `~/.cache/super-stt/backends`, so each
/// run would otherwise leave one behind per test.
struct CleanupDir(std::path::PathBuf);
impl Drop for CleanupDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        if let Some(name) = self.0.file_name() {
            let cache = super_voice_shared::paths::cache_dir()
                .join("backends")
                .join(name);
            let _ = std::fs::remove_dir_all(cache);
        }
    }
}

const MOCK_TOML: &str = r#"
[backend]
source = "github.com/jorge-menjivar/super-stt-voxtral"
name = "Mock"
version = "0.0.0"
kind = "subprocess"
entrypoint = "mock-backend"
contract = "v5"
product = "super-voice"
id = "app.super-stt.mock"
description = "Test backend."

[capabilities]
websocket = true

[[models]]
name = "mock"
role = "transcription"
multilingual = false
primary_language = "en"
supported_languages = ["en"]
supported_devices = ["cpu"]

[[models]]
name = "mock-cleanup"
role = "post_processor"
multilingual = false
primary_language = "en"
supported_languages = ["en"]
supported_devices = ["cpu"]

# A model whose load reports building its kernels, for the test that the
# backend's own progress reaches the card.
[[models]]
name = "mock-builds-kernels"
role = "transcription"
multilingual = false
primary_language = "en"
supported_languages = ["en"]
supported_devices = ["cpu"]

# A model whose load the mock abandons by exiting, for the test that a failed
# load says why.
[[models]]
name = "mock-dies-on-load"
role = "transcription"
multilingual = false
primary_language = "en"
supported_languages = ["en"]
supported_devices = ["cpu"]

# A third, so two tests in one process do not collide: the transient unit is
# named for the model and the pid, and the daemon never runs two subprocess
# backends of one stage at once, so the name is only ambiguous under a test.
[[models]]
name = "mock-reconfigure"
role = "post_processor"
multilingual = false
primary_language = "en"
supported_languages = ["en"]
supported_devices = ["cpu"]

# Realtime models: one streams a session through, one refuses it, one exits
# partway through the session, as a crash would end it, and one refuses it and
# then stops answering pings for a while, as a backend busy on its GPU would.
[[models]]
name = "mock-realtime"
role = "transcription"
realtime = true
multilingual = false
primary_language = "en"
supported_languages = ["en"]
supported_devices = ["cpu"]

[[models]]
name = "mock-realtime-fails"
role = "transcription"
realtime = true
multilingual = false
primary_language = "en"
supported_languages = ["en"]
supported_devices = ["cpu"]

[[models]]
name = "mock-realtime-crashes"
role = "transcription"
realtime = true
multilingual = false
primary_language = "en"
supported_languages = ["en"]
supported_devices = ["cpu"]

[[models]]
name = "mock-realtime-busy"
role = "transcription"
realtime = true
multilingual = false
primary_language = "en"
supported_languages = ["en"]
supported_devices = ["cpu"]

# Word confidence: one model sends words that line up when asked, one sends
# words one short, and a post-processor reads them.
[[models]]
name = "mock-words"
role = "transcription"
multilingual = false
primary_language = "en"
supported_languages = ["en"]
supported_devices = ["cpu"]
reports_word_confidence = true

[[models]]
name = "mock-words-misaligned"
role = "transcription"
multilingual = false
primary_language = "en"
supported_languages = ["en"]
supported_devices = ["cpu"]
reports_word_confidence = true

[[models]]
name = "mock-reads-words"
role = "post_processor"
reads_word_confidence = true
multilingual = false
primary_language = "en"
supported_languages = ["en"]
supported_devices = ["cpu"]
"#;

/// Build a backend dir holding the mock manifest and binary, outside `/tmp`:
/// `PrivateTmp=yes` in the systemd sandbox makes `/tmp` private, so
/// `ReadOnlyPaths=/tmp/...` bind mounts fail at namespace setup.
///
/// `suffix` keeps concurrent tests in the same binary off each other's
/// directory.
fn seed_backend_dir(suffix: &str) -> (std::path::PathBuf, CleanupDir) {
    seed_backend_dir_with(suffix, MOCK_TOML)
}

/// [`seed_backend_dir`] with `manifest` as the `backend.toml`.
fn seed_backend_dir_with(suffix: &str, manifest: &str) -> (std::path::PathBuf, CleanupDir) {
    let dir = dirs::cache_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"))
        .join(format!(
            "super-stt-mock-test-{}-{suffix}",
            std::process::id()
        ));
    std::fs::create_dir_all(&dir).unwrap();
    let cleanup = CleanupDir(dir.clone());
    std::fs::write(dir.join("backend.toml"), manifest).unwrap();
    common::stage_program(
        Path::new(env!("CARGO_BIN_EXE_mock_backend")),
        &dir.join(format!("mock-backend{}", std::env::consts::EXE_SUFFIX)),
    );
    (dir, cleanup)
}

#[tokio::test]
async fn subprocess_orchestration_against_mock() {
    if std::env::var("SUPER_VOICE_TEST_SUBPROCESS").is_err() {
        return; // needs a systemd --user session
    }
    install_crypto_provider();

    let (dir, _cleanup) = seed_backend_dir("orchestration");

    // Spawn + load via the real daemon orchestration.
    let mut backend = SubprocessBackend::spawn(&dir, "mock", "cpu", None, Vec::new())
        .await
        .expect("spawn + load mock backend");

    // Transcribe drives /v1/transcribe → canned text.
    let samples = vec![0.0f32; 1600];
    let text = backend
        .transcribe_audio(&samples, 16000, None, None)
        .await
        .expect("transcribe");
    assert_eq!(text, "mock transcription");

    backend.shutdown().await.expect("clean shutdown");
}

/// The daemon runs a transcription model and a post-processor at the same time,
/// so two `SubprocessBackend`s must coexist: distinct sockets, distinct systemd
/// units, and a teardown of one that leaves the other serving.
///
/// This is the test that pins the instance naming. Keyed by model name alone —
/// as it was before post-processing existed — the second spawn's
/// `remove_file(&socket)` would unlink the first's live socket and either
/// teardown would stop the other's unit.
#[tokio::test]
async fn two_backends_from_one_directory_run_concurrently() {
    if std::env::var("SUPER_VOICE_TEST_SUBPROCESS").is_err() {
        return; // needs a systemd --user session
    }
    install_crypto_provider();

    let (dir, _cleanup) = seed_backend_dir("concurrent");

    let mut transcriber = SubprocessBackend::spawn(&dir, "mock", "cpu", None, Vec::new())
        .await
        .expect("spawn + load the transcription model");
    let mut processor = SubprocessBackend::spawn(&dir, "mock-cleanup", "cpu", None, Vec::new())
        .await
        .expect("spawn + load the post-processor alongside it");

    // Both are live: each answers on its own socket, over its own route.
    let text = transcriber
        .transcribe_audio(&vec![0.0f32; 1600], 16000, None, None)
        .await
        .expect("the transcription model still serves after the second spawn");
    assert_eq!(text, "mock transcription");

    let processed = processor
        .process_text("um so hello", Some("en"), None)
        .await
        .expect("the post-processor serves /v1/process");
    assert_eq!(processed, "processed: um so hello");

    // Tearing one down must not disturb the other — the failure mode when the
    // two share a socket path or unit name.
    processor
        .shutdown()
        .await
        .expect("clean processor shutdown");
    let text = transcriber
        .transcribe_audio(&vec![0.0f32; 1600], 16000, None, None)
        .await
        .expect("the transcription model survives the post-processor's teardown");
    assert_eq!(text, "mock transcription");

    transcriber.shutdown().await.expect("clean shutdown");
}

/// The reported bug, at the level it bites: reloading the *same* model in
/// place. An instance owns its sandbox's name and its socket, both keyed on
/// (backend, model), so a second instance of one model cannot be built while
/// the first still holds them. That is why "build the replacement, keep the
/// old one if it fails" was never a policy a subprocess backend could honor —
/// and why every load path releases its instance before building the
/// replacement. Stage 2 loaded first, so every in-place reload it was asked
/// for — a device switch, an option change — failed while the card went on
/// showing the model it had just broken.
///
/// The attempt used to cost the running instance too: the spawn unlinked the
/// socket path before `systemd-run` refused the duplicate unit, leaving the
/// first instance running but unreachable. It is refused before it touches
/// anything now, so the running instance keeps serving.
#[tokio::test]
async fn a_model_reloads_only_once_its_instance_is_released() {
    if std::env::var("SUPER_VOICE_TEST_SUBPROCESS").is_err() {
        return; // needs a systemd --user session
    }
    install_crypto_provider();

    let (dir, _cleanup) = seed_backend_dir("reload");

    let mut running = SubprocessBackend::spawn(&dir, "mock-cleanup", "cpu", None, Vec::new())
        .await
        .expect("spawn + load the post-processor");

    // The replacement cannot be built beside it.
    let clash = SubprocessBackend::spawn(&dir, "mock-cleanup", "cpu", None, Vec::new()).await;
    let error = clash
        .err()
        .expect("a second instance of one model must not spawn");
    assert!(
        error.to_string().contains("already loading or loaded"),
        "expected the running instance to be named as the reason: {error}"
    );

    // And the refused attempt left the running instance alone.
    let processed = running
        .process_text("um so hello", Some("en"), None)
        .await
        .expect("a refused spawn must not take the running instance's socket");
    assert_eq!(processed, "processed: um so hello");

    // Released first, the same model comes straight back up — which is what
    // makes unload-then-load the only order that reloads anything.
    running.shutdown().await.expect("clean shutdown");
    let mut reloaded = SubprocessBackend::spawn(&dir, "mock-cleanup", "cpu", None, Vec::new())
        .await
        .expect("the model reloads once its instance is released");
    let processed = reloaded
        .process_text("um so hello", Some("en"), None)
        .await
        .expect("the reloaded instance serves");
    assert_eq!(processed, "processed: um so hello");

    reloaded.shutdown().await.expect("clean shutdown");
}

/// A backend that dies partway through its load fails the load at once, and
/// the failure carries what the backend said on its way out.
///
/// The case this guards is a model thread that panics while loading. When the
/// backend's status never leaves `loading`, or the backend is simply gone, a
/// bare "load timed out" (after ten minutes, in the first case) names neither
/// the backend nor the panic, and the panic is sitting in its log.
#[tokio::test]
async fn a_backend_that_dies_while_loading_says_why() {
    if std::env::var("SUPER_VOICE_TEST_SUBPROCESS").is_err() {
        return; // needs a systemd --user session
    }
    install_crypto_provider();

    let (dir, _cleanup) = seed_backend_dir("dies");

    let started = std::time::Instant::now();
    let error = SubprocessBackend::spawn(&dir, "mock-dies-on-load", "cpu", None, Vec::new())
        .await
        .err()
        .expect("a backend that exits mid-load must fail the load");
    let text = format!("{error:#}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(30),
        "the load must fail when the backend goes, not at the timeout: {text}"
    );
    assert!(
        text.contains("stopped answering while loading"),
        "the error must say what happened: {text}"
    );
    assert!(
        text.contains("mock: the model thread panicked while loading"),
        "the error must carry the backend's own last words: {text}"
    );
}

/// What a backend reports of its own load reaches the load's tracker, which
/// is what puts "Initial setup / Building kernels 50%" on the card instead of
/// a full bar that sits there for minutes.
#[tokio::test]
async fn a_backends_load_progress_reaches_the_tracker() {
    if std::env::var("SUPER_VOICE_TEST_SUBPROCESS").is_err() {
        return; // needs a systemd --user session
    }
    install_crypto_provider();

    let (dir, _cleanup) = seed_backend_dir("kernels");
    let tracker = std::sync::Arc::new(
        super_voice_daemon::download_progress::DownloadProgressTracker::new(
            "mock-builds-kernels".to_string(),
            super_voice_daemon::download_progress::StageSlot {
                source: "github.com/jorge-menjivar/super-stt-voxtral".to_string(),
                stage: 1,
            },
            0,
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        ),
    );

    let mut backend = SubprocessBackend::spawn(
        &dir,
        "mock-builds-kernels",
        "cpu",
        Some(&tracker),
        Vec::new(),
    )
    .await
    .expect("spawn + load a backend that reports its kernel build");

    let load = tracker
        .get_progress()
        .load
        .expect("the backend's report reached the tracker");
    assert_eq!(load.phase.as_deref(), Some("initial_setup"));
    assert_eq!(load.step.as_deref(), Some("building_kernels"));
    assert_eq!(
        load.progress,
        Some(0.5),
        "the last report before ready is what the tracker holds"
    );

    backend.shutdown().await.expect("clean shutdown");
}

/// Changing an option reaches a *running* backend, without reloading it.
///
/// The end-to-end version of the claim the daemon's option write rests on: the
/// headers are read per request, so swapping them is enough. Same spawned unit
/// throughout — nothing torn down, no model provisioned again — and the second
/// `/v1/process` carries the new value where the first carried the old one.
#[tokio::test]
async fn a_changed_option_reaches_a_running_subprocess() {
    if std::env::var("SUPER_VOICE_TEST_SUBPROCESS").is_err() {
        return; // needs a systemd --user session
    }
    install_crypto_provider();

    let (dir, _cleanup) = seed_backend_dir("reconfigure");

    let option = "x-voice-option-styling".to_string();
    let mut processor = SubprocessBackend::spawn(
        &dir,
        "mock-reconfigure",
        "cpu",
        None,
        vec![(option.clone(), "formal".to_string())],
    )
    .await
    .expect("spawn + load the post-processor");

    assert_eq!(
        processor
            .process_text("hello", Some("en"), None)
            .await
            .expect("the post-processor serves /v1/process"),
        "processed: hello [styling=formal]",
        "the spawn value must arrive first"
    );

    processor.reconfigure(super_voice_daemon::stt_models::transcribe::BackendContext {
        headers: vec![(option, "casual".to_string())],
        user_allowed_hosts: Vec::new(),
        context: None,
    });

    assert_eq!(
        processor
            .process_text("hello", Some("en"), None)
            .await
            .expect("the post-processor serves /v1/process"),
        "processed: hello [styling=casual]",
        "the new value must arrive on the next request, with no reload in between"
    );

    processor.shutdown().await.expect("clean shutdown");
}

/// The contract says every `/v1` request carries the user's `[[options]]` as
/// `x-voice-option-*` headers, whichever transport. A subprocess backend that
/// steers on an option — a register, a style prompt — reads them off the
/// request, so the daemon has to put them there; the mock echoes what it got.
#[tokio::test]
async fn option_headers_reach_the_subprocess() {
    if std::env::var("SUPER_VOICE_TEST_SUBPROCESS").is_err() {
        return; // needs a systemd --user session
    }
    install_crypto_provider();

    let (dir, _cleanup) = seed_backend_dir("headers");

    let headers = vec![
        ("x-voice-option-styling".to_string(), "formal".to_string()),
        ("x-voice-option-context".to_string(), "email".to_string()),
    ];
    let mut processor = SubprocessBackend::spawn(&dir, "mock-cleanup", "cpu", None, headers)
        .await
        .expect("spawn + load the post-processor");

    let processed = processor
        .process_text("um so hello", Some("en"), None)
        .await
        .expect("the post-processor serves /v1/process");
    assert_eq!(
        processed, "processed: um so hello [context=email styling=formal]",
        "the option headers must arrive on the request"
    );

    processor.shutdown().await.expect("clean shutdown");
}

/// A manifest whose one model, `model`, declares a configuration file as its
/// `prepare_files` and has its weights downloaded after it, both served from
/// `base`.
fn preparing_manifest(model: &str, base: &str) -> String {
    format!(
        r#"
[backend]
source = "github.com/jorge-menjivar/super-stt-voxtral"
name = "Mock"
version = "0.0.0"
kind = "subprocess"
entrypoint = "mock-backend"
contract = "v4"
product = "super-voice"
id = "app.super-stt.mock"
description = "Test backend."

[[models]]
name = "{model}"
role = "transcription"
multilingual = false
primary_language = "en"
supported_languages = ["en"]
supported_devices = ["cpu"]
prepare_files = ["models/mock/config.json"]
files = [
    {{ url = "{base}/weights.bin", destination = "models/mock/weights.bin" }},
    {{ url = "{base}/config.json", destination = "models/mock/config.json" }},
]
"#
    )
}

/// How long the file server holds back the weights. Long enough that a
/// backend told to exit while preparing is gone before the load reaches it.
const WEIGHTS_DELAY: std::time::Duration = std::time::Duration::from_secs(1);

/// Serve every request a few bytes over plain HTTP on a local port, and
/// return the base URL. A request for the weights is answered after
/// [`WEIGHTS_DELAY`], the way a large file arrives after a small one.
async fn serve_model_files() -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buf = [0u8; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => request.extend_from_slice(&buf[..n]),
                    }
                }
                if String::from_utf8_lossy(&request).contains("weights.bin") {
                    tokio::time::sleep(WEIGHTS_DELAY).await;
                }
                let body = b"mock model bytes";
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(body).await;
            });
        }
    });
    base
}

/// The cache directory the daemon grants the backend in `dir`.
fn backend_cache_dir(dir: &std::path::Path) -> std::path::PathBuf {
    super_voice_shared::paths::cache_dir()
        .join("backends")
        .join(dir.file_name().unwrap())
}

/// The files the mock's prepare saw, one per line, or `None` when no prepare
/// finished. See the mock's `PREPARED_MARKER`.
fn prepared_with(dir: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(backend_cache_dir(dir).join("prepared")).ok()
}

/// A model with `prepare_files` is prepared once those files are on disk and
/// before the rest are, then loaded once everything is.
///
/// The manifest lists the weights first, so this also pins that the prepare's
/// files are pulled forward rather than taken in manifest order.
#[tokio::test]
async fn a_prepare_runs_before_the_weights_download() {
    if std::env::var("SUPER_VOICE_TEST_SUBPROCESS").is_err() {
        return; // needs a systemd --user session
    }
    install_crypto_provider();

    let base = serve_model_files().await;
    let (dir, _cleanup) =
        seed_backend_dir_with("prepares", &preparing_manifest("mock-prepares", &base));

    let mut backend = SubprocessBackend::spawn(&dir, "mock-prepares", "cpu", None, Vec::new())
        .await
        .expect("prepare, download and load");

    let seen = prepared_with(&dir).expect("the backend was sent a prepare");
    assert!(
        seen.lines().any(|f| f == "models/mock/config.json"),
        "the prepare's file was on disk for it: {seen}"
    );
    assert!(
        !seen.lines().any(|f| f.contains("weights")),
        "the weights were not downloaded yet: {seen}"
    );
    assert!(dir.join("models/mock/weights.bin").exists());

    let text = backend
        .transcribe_audio(&[0.0f32; 1600], 16000, None, None)
        .await
        .expect("transcribe");
    assert_eq!(text, "mock transcription");
    backend.shutdown().await.expect("clean shutdown");
}

/// A prepare that fails is the backend's to log, and the load goes ahead as if
/// it had never been sent.
#[tokio::test]
async fn a_failed_prepare_leaves_the_load_unharmed() {
    if std::env::var("SUPER_VOICE_TEST_SUBPROCESS").is_err() {
        return; // needs a systemd --user session
    }
    install_crypto_provider();

    let base = serve_model_files().await;
    let (dir, _cleanup) = seed_backend_dir_with(
        "prepare-fails",
        &preparing_manifest("mock-prepare-fails", &base),
    );

    let mut backend = SubprocessBackend::spawn(&dir, "mock-prepare-fails", "cpu", None, Vec::new())
        .await
        .expect("a failed prepare must not fail the load");

    assert_eq!(prepared_with(&dir), None, "the prepare did fail");
    let text = backend
        .transcribe_audio(&[0.0f32; 1600], 16000, None, None)
        .await
        .expect("transcribe");
    assert_eq!(text, "mock transcription");
    backend.shutdown().await.expect("clean shutdown");
}

/// A backend that exits while preparing, as a driver crash would end it, is
/// started again for the load. Its unit is left `failed` by the exit, so this
/// is also the test of the restart clearing that.
#[tokio::test]
async fn a_backend_that_dies_preparing_is_started_again() {
    if std::env::var("SUPER_VOICE_TEST_SUBPROCESS").is_err() {
        return; // needs a systemd --user session
    }
    install_crypto_provider();

    let base = serve_model_files().await;
    let (dir, _cleanup) = seed_backend_dir_with(
        "dies-preparing",
        &preparing_manifest("mock-dies-on-prepare", &base),
    );

    let mut backend =
        SubprocessBackend::spawn(&dir, "mock-dies-on-prepare", "cpu", None, Vec::new())
            .await
            .expect("the load must start the backend again");

    let text = backend
        .transcribe_audio(&[0.0f32; 1600], 16000, None, None)
        .await
        .expect("transcribe");
    assert_eq!(text, "mock transcription");
    backend.shutdown().await.expect("clean shutdown");
}

/// Run a realtime session against `backend` with the client sending `frames`,
/// and return the session's result with every frame the client received.
async fn run_realtime(
    backend: &SubprocessBackend,
    frames: Vec<WsFrame>,
) -> (anyhow::Result<()>, Vec<serde_json::Value>) {
    let (client_tx, incoming) = tokio::sync::mpsc::channel(CONSUMER_INCOMING_CAPACITY);
    let (outgoing, mut client_rx) = tokio::sync::mpsc::unbounded_channel();
    for frame in frames {
        client_tx.send(frame).await.unwrap();
    }
    let result = backend
        .realtime_session(ConsumerStreamTransport { incoming, outgoing }, None)
        .await;
    drop(client_tx);
    let mut seen = Vec::new();
    while let Ok(frame) = client_rx.try_recv() {
        if let WsFrame::Text(text) = frame {
            seen.push(serde_json::from_str(&text).unwrap());
        }
    }
    (result, seen)
}

fn text(value: serde_json::Value) -> WsFrame {
    WsFrame::Text(value.to_string())
}

#[tokio::test]
async fn a_realtime_session_against_mock() {
    if std::env::var("SUPER_VOICE_TEST_SUBPROCESS").is_err() {
        return; // needs a systemd --user session
    }
    install_crypto_provider();
    let (dir, _cleanup) = seed_backend_dir("realtime");
    let mut backend = SubprocessBackend::spawn(&dir, "mock-realtime", "cpu", None, Vec::new())
        .await
        .expect("spawn + load mock backend");

    // What the recording loop sends: 16 kHz, 100 ms a frame.
    let chunk = vec![0u8; 1600 * 2];
    let (result, seen) = run_realtime(
        &backend,
        vec![
            text(serde_json::json!({"type": "start", "sample_rate": 16000, "language": "en"})),
            WsFrame::Binary(chunk.clone()),
            WsFrame::Binary(chunk.clone()),
            WsFrame::Binary(chunk),
            text(serde_json::json!({"type": "stop"})),
        ],
    )
    .await;
    result.expect("the session");
    assert!(
        seen.iter().any(|f| f["type"] == "preview"),
        "no preview in {seen:?}"
    );
    let done = seen.iter().find(|f| f["type"] == "done").expect("done");
    assert_eq!(
        done["transcription"],
        "mock realtime: 4800 samples at 16000 Hz, model mock-realtime"
    );

    let text = backend
        .transcribe_audio(&vec![0.0f32; 1600], 16000, None, None)
        .await
        .expect("transcribe");
    assert_eq!(text, "mock transcription");
    backend.shutdown().await.expect("clean shutdown");
}

#[tokio::test]
async fn a_failed_realtime_session_leaves_one_shot_working() {
    if std::env::var("SUPER_VOICE_TEST_SUBPROCESS").is_err() {
        return; // needs a systemd --user session
    }
    install_crypto_provider();
    let (dir, _cleanup) = seed_backend_dir("realtime-fails");
    let mut backend =
        SubprocessBackend::spawn(&dir, "mock-realtime-fails", "cpu", None, Vec::new())
            .await
            .expect("spawn + load mock backend");

    let (result, seen) = run_realtime(
        &backend,
        vec![
            text(serde_json::json!({"type": "start", "sample_rate": 16000})),
            text(serde_json::json!({"type": "stop"})),
        ],
    )
    .await;
    let err = result.expect_err("the backend refused");
    assert!(
        format!("{err:#}").contains("mock refused the session"),
        "{err:#}"
    );
    assert!(
        seen.iter()
            .any(|f| f["type"] == "error" && f["message"] == "mock refused the session"),
        "no error frame in {seen:?}"
    );
    assert!(
        !backend.has_exited().await,
        "a backend that refused a session is still running, and is not loaded again"
    );

    let text = backend
        .transcribe_audio(&vec![0.0f32; 1600], 16000, None, None)
        .await
        .expect("transcribe");
    assert_eq!(text, "mock transcription");
    backend.shutdown().await.expect("clean shutdown");
}

/// A backend that exits in the middle of a realtime session is taken for
/// exited, and the load the daemon then runs, the stage's reload, gives the
/// take's one-shot fallback its text.
#[tokio::test]
async fn a_backend_that_dies_in_a_realtime_session_is_started_again() {
    if std::env::var("SUPER_VOICE_TEST_SUBPROCESS").is_err() {
        return; // needs a systemd --user session
    }
    install_crypto_provider();
    let (dir, _cleanup) = seed_backend_dir("realtime-crashes");
    let mut backend =
        SubprocessBackend::spawn(&dir, "mock-realtime-crashes", "cpu", None, Vec::new())
            .await
            .expect("spawn + load mock backend");

    let (result, _) = run_realtime(
        &backend,
        vec![
            text(serde_json::json!({"type": "start", "sample_rate": 16000})),
            WsFrame::Binary(vec![0u8; 1600 * 2]),
            WsFrame::Binary(vec![0u8; 1600 * 2]),
            text(serde_json::json!({"type": "stop"})),
        ],
    )
    .await;
    result.expect_err("the backend exited mid-session");
    assert!(backend.has_exited().await, "the crashed backend is exited");

    // What the reload does: the slot stops the model it holds, then builds
    // the same model again.
    backend.shutdown().await.expect("stop the exited backend");
    drop(backend);
    let mut backend =
        SubprocessBackend::spawn(&dir, "mock-realtime-crashes", "cpu", None, Vec::new())
            .await
            .expect("the model loads again after its backend crashed");
    let text = backend
        .transcribe_audio(&vec![0.0f32; 1600], 16000, None, None)
        .await
        .expect("transcribe");
    assert_eq!(text, "mock transcription");
    backend.shutdown().await.expect("clean shutdown");
}

/// A backend that does not answer its ping in time is busy, not exited: only
/// a refused connection or a missing socket means its process is gone.
#[tokio::test]
async fn a_backend_too_busy_to_answer_is_not_taken_for_exited() {
    if std::env::var("SUPER_VOICE_TEST_SUBPROCESS").is_err() {
        return; // needs a systemd --user session
    }
    install_crypto_provider();
    let (dir, _cleanup) = seed_backend_dir("realtime-busy");
    let mut backend = SubprocessBackend::spawn(&dir, "mock-realtime-busy", "cpu", None, Vec::new())
        .await
        .expect("spawn + load mock backend");

    let (result, _) = run_realtime(
        &backend,
        vec![
            text(serde_json::json!({"type": "start", "sample_rate": 16000})),
            text(serde_json::json!({"type": "stop"})),
        ],
    )
    .await;
    result.expect_err("the backend refused the session");
    assert!(
        !backend.has_exited().await,
        "a backend that is slow to answer is still running"
    );
    backend.shutdown().await.expect("clean shutdown");
}

/// Word confidence over the real subprocess transport: asked, a backend's
/// words come back checked; not asked, nothing
/// changes; words that do not line up are dropped and the transcript kept; a
/// backend from before words ignores the ask.
#[tokio::test]
async fn words_cross_the_subprocess_transport() {
    if std::env::var("SUPER_VOICE_TEST_SUBPROCESS").is_err() {
        return; // needs a systemd --user session
    }
    install_crypto_provider();
    let (dir, _cleanup) = seed_backend_dir("words");
    let audio = vec![0.0f32; 1600];

    let mut words = SubprocessBackend::spawn(&dir, "mock-words", "cpu", None, Vec::new())
        .await
        .expect("spawn + load the words model");
    let heard = words
        .transcribe_words(&audio, 16000, None, None, Some(SCALE))
        .await
        .expect("transcribe");
    assert_eq!(heard.text, "mock transcription");
    let list = heard.words.expect("asked, the words come back");
    assert_eq!(
        (list.heard_by.model.as_str(), list.scale),
        ("mock-words", SCALE)
    );
    let read: Vec<_> = list
        .words
        .iter()
        .map(|w| (w.text.as_str(), w.confidence, w.alternatives.clone()))
        .collect();
    assert_eq!(
        read,
        [
            ("mock", 0.25, vec!["mop".to_string()]),
            ("transcription", 0.75, Vec::new())
        ]
    );
    let quiet = words
        .transcribe_words(&audio, 16000, None, None, None)
        .await
        .expect("transcribe");
    assert!(quiet.words.is_none(), "not asked, none sent");
    assert_eq!(
        words
            .transcribe_audio(&audio, 16000, None, None)
            .await
            .unwrap(),
        "mock transcription"
    );
    words.shutdown().await.expect("clean shutdown");

    let mut short =
        SubprocessBackend::spawn(&dir, "mock-words-misaligned", "cpu", None, Vec::new())
            .await
            .expect("spawn + load the misaligned model");
    let heard = short
        .transcribe_words(&audio, 16000, None, None, Some(SCALE))
        .await
        .expect("misaligned words never fail the transcription");
    assert_eq!(heard.text, "mock transcription");
    assert!(
        heard.words.is_none(),
        "words that do not line up are dropped"
    );
    short.shutdown().await.expect("clean shutdown");

    let mut old = SubprocessBackend::spawn(&dir, "mock", "cpu", None, Vec::new())
        .await
        .expect("spawn + load the old model");
    let heard = old
        .transcribe_words(&audio, 16000, None, None, Some(SCALE))
        .await
        .expect("an old backend ignores the ask");
    assert_eq!(heard.text, "mock transcription");
    assert!(heard.words.is_none());
    old.shutdown().await.expect("clean shutdown");
}

/// A post-processor that reads words gets them on `/v1/process`, with the model
/// that heard them as its `backend.toml` names it; the text alone goes as before
/// when there are none.
#[tokio::test]
async fn words_reach_a_post_processor_over_the_subprocess_transport() {
    if std::env::var("SUPER_VOICE_TEST_SUBPROCESS").is_err() {
        return; // needs a systemd --user session
    }
    install_crypto_provider();
    let (dir, _cleanup) = seed_backend_dir("reads-words");
    let mut hears = SubprocessBackend::spawn(&dir, "mock-words", "cpu", None, Vec::new())
        .await
        .expect("spawn + load the words model");
    let heard = hears
        .transcribe_words(&vec![0.0f32; 1600], 16000, None, None, Some(SCALE))
        .await
        .expect("transcribe");
    hears.shutdown().await.expect("clean shutdown");

    let mut processor = SubprocessBackend::spawn(&dir, "mock-reads-words", "cpu", None, Vec::new())
        .await
        .expect("spawn + load the post-processor");
    let processed = processor
        .process_words(
            &heard.text,
            Some("en"),
            None,
            heard.words.map(|w| w.scaled()).as_ref(),
        )
        .await
        .expect("process");
    let (text, echoed) = processed
        .split_once(" request=")
        .expect("the words reached it");
    assert_eq!(text, "processed: mock transcription");
    let echoed: serde_json::Value = serde_json::from_str(echoed).unwrap();
    assert_eq!(
        echoed,
        serde_json::json!({
            "text": "mock transcription",
            "language": "en",
            "transcription_backend": "app.super-stt.mock",
            "transcription_model": "mock-words",
            "words": [
                { "text": "mock", "scaled_confidence": SCALE.scaled(0.25), "alternatives": ["mop"] },
                { "text": "transcription", "scaled_confidence": SCALE.scaled(0.75) }
            ]
        })
    );
    let plain = processor
        .process_text("um hello", Some("en"), None)
        .await
        .expect("process");
    assert_eq!(plain, "processed: um hello", "no words, nothing extra sent");
    processor.shutdown().await.expect("clean shutdown");
}
