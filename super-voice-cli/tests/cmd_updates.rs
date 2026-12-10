// SPDX-License-Identifier: GPL-3.0-only
//! End-to-end tests for `voice updates betas`: whether updates include betas,
//! read and saved through the daemon's `/settings/update_beta_optin`. The
//! installer runs it to keep a beta install on betas, so what it prints is
//! read by a program as well as a person.
//!
//! The CLI keeps its token in the test daemon's home, and the daemon runs
//! with `SUPER_VOICE_AUTO_APPROVE=1`, so no consent dialog is shown.
//!
//! ```bash
//! cargo test -p super-voice-cli --test cmd_updates -- --nocapture
//! ```

use std::path::PathBuf;
use std::process::Command;
use super_engine_test_daemon::TestDaemon;
use super_voice_shared::product::SUPER_VOICE;

const CLI_BIN: &str = env!("CARGO_BIN_EXE_super-voice-cli");

/// The daemon binary, built beside the CLI's in the same target directory.
fn locate_daemon_bin() -> PathBuf {
    let candidate = PathBuf::from(CLI_BIN)
        .parent()
        .expect("cli bin parent dir")
        .join(format!(
            "super-voice-daemon{}",
            std::env::consts::EXE_SUFFIX
        ));
    assert!(
        candidate.exists(),
        "expected the daemon binary at {}",
        candidate.display()
    );
    candidate
}

fn spawn_daemon() -> TestDaemon {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime to wait on the daemon")
        .block_on(TestDaemon::build(&SUPER_VOICE, locate_daemon_bin(), "cli-updates").start())
}

/// Run the CLI against `daemon`: `(exit code, stdout, stderr)`.
fn run_cli(daemon: &TestDaemon, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(CLI_BIN)
        .env("XDG_STATE_HOME", &daemon.home().state)
        .env("SUPER_VOICE_AUTO_APPROVE", "1")
        .env("SUPER_VOICE_MUTE_CUES", "1")
        .arg("--socket")
        .arg(daemon.socket())
        .args(args)
        .output()
        .expect("run the cli");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// With nothing saved, the setting is `auto`. Saving one prints it, a read
/// after says the same, and the daemon keeps it in its config file.
#[test]
fn betas_prints_and_saves_the_setting() {
    let daemon = spawn_daemon();

    let (code, stdout, stderr) = run_cli(&daemon, &["updates", "betas"]);
    assert_eq!(code, 0, "stdout=`{stdout}` stderr=`{stderr}`");
    assert_eq!(stdout.trim(), "auto", "stderr=`{stderr}`");

    for value in ["enabled", "disabled", "auto", "enabled"] {
        let (code, stdout, stderr) = run_cli(&daemon, &["updates", "betas", value]);
        assert_eq!(code, 0, "{value}: stdout=`{stdout}` stderr=`{stderr}`");
        assert_eq!(stdout.trim(), value, "stderr=`{stderr}`");

        let (code, stdout, stderr) = run_cli(&daemon, &["updates", "betas"]);
        assert_eq!(code, 0, "stdout=`{stdout}` stderr=`{stderr}`");
        assert_eq!(stdout.trim(), value, "stderr=`{stderr}`");
    }

    let config = daemon.home().config.join("super-voice").join("daemon.ron");
    let saved = std::fs::read_to_string(&config).expect("the daemon's config file");
    assert!(
        saved.contains("beta_optin") && saved.to_lowercase().contains("enabled"),
        "{}: {saved}",
        config.display()
    );
}

/// A value the setting does not have is refused before the daemon is asked.
#[test]
fn betas_refuses_an_unknown_value() {
    let daemon = spawn_daemon();
    let (code, stdout, stderr) = run_cli(&daemon, &["updates", "betas", "on"]);
    assert_eq!(
        code, 2,
        "a usage error; stdout=`{stdout}` stderr=`{stderr}`"
    );

    let (_, stdout, _) = run_cli(&daemon, &["updates", "betas"]);
    assert_eq!(stdout.trim(), "auto", "nothing was saved");
}
