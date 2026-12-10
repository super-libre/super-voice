// SPDX-License-Identifier: GPL-3.0-only
//! End-to-end tests for `voice transcribe <file.wav>`: it reads the file and
//! sends its samples to `POST /v1/stt/transcribe`.
//!
//! Hermetic, as `cmd_speak.rs` is: the daemon comes up with no backends, so
//! the transcription is refused once it reaches the daemon, which is the end
//! of the path these tests follow. The CLI keeps its token in the test
//! daemon's home, and the daemon auto-approves its request for one.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use super_engine_test_daemon::TestDaemon;
use super_voice_shared::product::SUPER_VOICE;

const CLI_BIN: &str = env!("CARGO_BIN_EXE_super-voice-cli");

/// The daemon binary, which `cargo test -p super-voice-cli` builds beside the
/// CLI's.
fn locate_daemon_bin() -> PathBuf {
    let dir = PathBuf::from(CLI_BIN)
        .parent()
        .expect("cli bin parent dir")
        .to_path_buf();
    let candidate = dir.join(format!(
        "super-voice-daemon{}",
        std::env::consts::EXE_SUFFIX
    ));
    assert!(
        candidate.exists(),
        "expected the daemon binary at {} — run `cargo build -p super-voice-daemon` first",
        candidate.display()
    );
    candidate
}

/// Start a hermetic daemon, on a runtime of its own for the wait.
fn spawn_daemon() -> TestDaemon {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime to wait on the daemon")
        .block_on(TestDaemon::build(&SUPER_VOICE, locate_daemon_bin(), "cli-transcribe").start())
}

/// Run the CLI against `daemon`. Returns `(exit code, stdout and stderr)`.
fn run_cli(daemon: &TestDaemon, args: &[&str]) -> (i32, String) {
    let mut child = Command::new(CLI_BIN)
        .env("XDG_STATE_HOME", &daemon.home().state)
        .env("SUPER_VOICE_AUTO_APPROVE", "1")
        .env("SUPER_VOICE_MUTE_CUES", "1")
        .args(["--socket", daemon.socket().to_str().expect("socket utf8")])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn cli");
    let mut out = String::new();
    if let Some(mut h) = child.stdout.take() {
        let _ = h.read_to_string(&mut out);
    }
    out.push('\n');
    if let Some(mut h) = child.stderr.take() {
        let _ = h.read_to_string(&mut out);
    }
    let status = child.wait().expect("wait cli");
    (status.code().unwrap_or(-1), out)
}

/// A 16 kHz mono 16-bit WAV of `seconds` of a quiet tone, at `path`.
fn write_wav(path: &Path, seconds: u32) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec).expect("create the WAV");
    for i in 0..16_000 * seconds {
        // A 440 Hz tone at a tenth of full scale: every sample a number
        // with all four decimals, as speech would be.
        let phase = f64::from(i) * 440.0 / 16_000.0 * std::f64::consts::TAU;
        #[allow(
            clippy::cast_possible_truncation,
            reason = "within i16 by construction"
        )]
        writer
            .write_sample((phase.sin() * 3_276.0) as i16)
            .expect("write a sample");
    }
    writer.finalize().expect("finish the WAV");
}

/// The file's samples reach the daemon, which refuses them for want of a
/// model, and the CLI passes the refusal on.
#[test]
fn transcribe_sends_the_file_to_the_daemon() {
    let daemon = spawn_daemon();
    let dir = tempfile::tempdir().expect("a folder for the file");
    let wav = dir.path().join("take.wav");
    write_wav(&wav, 1);
    let (code, out) = run_cli(&daemon, &["transcribe", wav.to_str().expect("utf8 path")]);
    assert_ne!(code, 0, "no model loaded is a failure; got `{out}`");
    assert!(
        out.contains("model_not_loaded"),
        "the daemon's coded refusal must reach the user; got `{out}`"
    );
}

/// A minute of audio is a body of several megabytes, past axum's default
/// limit of 2 MiB. The daemon takes it, and refuses it only for want of a
/// model.
#[test]
fn transcribe_takes_a_minute_of_audio() {
    let daemon = spawn_daemon();
    let dir = tempfile::tempdir().expect("a folder for the file");
    let wav = dir.path().join("minute.wav");
    write_wav(&wav, 60);
    let (code, out) = run_cli(&daemon, &["transcribe", wav.to_str().expect("utf8 path")]);
    assert_ne!(code, 0, "no model loaded is a failure; got `{out}`");
    assert!(
        out.contains("model_not_loaded"),
        "a minute of audio must reach the handler, not be refused for its size; got `{out}`"
    );
}

/// A file that is not a WAV fails in the CLI, saying which file.
#[test]
fn transcribe_says_when_the_file_is_not_a_wav() {
    let daemon = spawn_daemon();
    let dir = tempfile::tempdir().expect("a folder for the file");
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "not audio").expect("write the file");
    let (code, out) = run_cli(&daemon, &["transcribe", file.to_str().expect("utf8 path")]);
    assert_ne!(
        code, 0,
        "a file that is not a WAV is a failure; got `{out}`"
    );
    assert!(
        out.contains("cannot read") && out.contains("notes.txt"),
        "the CLI must say which file it cannot read; got `{out}`"
    );
}
