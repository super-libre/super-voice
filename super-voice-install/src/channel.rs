// SPDX-License-Identifier: GPL-3.0-only
//! Keeping an install on the channel it is on: whether its updates include
//! betas, the daemon's `update.beta_optin`.
//!
//! The setting is `auto` until the user picks one in the app, and `auto`
//! includes betas only while a beta is installed. So a beta install that
//! updates to a stable release would stop getting betas, and an install with
//! `--beta` that gets a stable release would never get any. The installer
//! saves the setting for them:
//!
//! 1. An install the user named a channel for saves it: `--beta` saves
//!    `enabled`, `--stable` (install.sh's) saves `disabled`.
//! 2. An install over a beta saves `enabled` when the setting is `auto`. The
//!    app's update runs the new release's installer, so this reaches the
//!    users of every earlier beta.
//! 3. Otherwise the setting is left alone: what the user picked in the app
//!    stays, and a first install of a stable release stays on `auto`.
//!
//! The daemon owns its config and writes all of it whenever a setting
//! changes, so a file edited under it would be overwritten. The setting is
//! saved through the daemon instead, once the install has started it again,
//! with the installed CLI's `updates betas`. The CLI lives beside the daemon,
//! so the daemon grants it a token with no dialog.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super_engine_protocol::models::update_beta_optin::UpdateBetaOptIn;
use super_voice_registry_types::version::parse_version;

/// Where install.sh names the channel the user asked for, `beta` or
/// `stable`, and only when they asked for one: `--beta`, `--stable` or
/// `--channel=`. The installer's own command line has `--beta` only, so this
/// is how install.sh tells a `--stable` from no flag at all.
pub const CHANNEL_VAR: &str = "SUPER_VOICE_INSTALL_CHANNEL";

/// How long the installer waits for the daemon it started to answer.
const DAEMON_WAIT: Duration = Duration::from_secs(30);

/// How long one run of the CLI may take.
const CLI_TIMEOUT: Duration = Duration::from_secs(15);

/// A release channel the user named for this install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Beta,
    Stable,
}

/// The channel the user named, if any: `--beta` among the installer's
/// `args`, or what install.sh put in [`CHANNEL_VAR`] (`from_install_sh`).
#[must_use]
pub fn named_channel(args: &[String], from_install_sh: Option<&str>) -> Option<Channel> {
    if args.iter().any(|arg| arg == "--beta") {
        return Some(Channel::Beta);
    }
    match from_install_sh.map(str::trim) {
        Some("beta") => Some(Channel::Beta),
        Some("stable") => Some(Channel::Stable),
        _ => None,
    }
}

/// Whether this run installs anything: not the escalated step that places
/// files as root, not a dry run, and not Windows' uninstall.
#[must_use]
pub fn installs(args: &[String]) -> bool {
    !args.iter().any(|arg| {
        ["--root-phase", "--dry-run", "--uninstall"]
            .iter()
            .any(|flag| arg == flag || arg.starts_with(&format!("{flag}=")))
    })
}

/// The version in a `--version` line, `voice 0.3.0-beta.9`: its last word,
/// when that is a version.
#[must_use]
pub fn version_from_output(output: &str) -> Option<String> {
    let word = output.split_whitespace().last()?;
    parse_version(word).map(|_| word.to_string())
}

/// Whether `version` is a prerelease, a beta.
#[must_use]
pub fn is_prerelease(version: &str) -> bool {
    parse_version(version).is_some_and(|v| !v.pre.is_empty())
}

/// The setting to save after the install, or `None` to leave `saved` as it
/// is. `channel` is the one the user named; `over_beta`, whether the version
/// installed before was a beta. See the module's rule.
#[must_use]
pub fn setting_to_save(
    channel: Option<Channel>,
    over_beta: bool,
    saved: UpdateBetaOptIn,
) -> Option<UpdateBetaOptIn> {
    let wanted = match channel {
        Some(Channel::Beta) => UpdateBetaOptIn::Enabled,
        Some(Channel::Stable) => UpdateBetaOptIn::Disabled,
        None if over_beta && saved == UpdateBetaOptIn::Auto => UpdateBetaOptIn::Enabled,
        None => return None,
    };
    (wanted != saved).then_some(wanted)
}

/// What the installer learns before it installs anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Before {
    /// The channel the user named.
    pub channel: Option<Channel>,
    /// Whether the version installed now is a beta.
    pub over_beta: bool,
}

impl Before {
    /// Read from this run's `args`, [`CHANNEL_VAR`], and the CLI at `cli`,
    /// which says which version is installed. `None` for a run that installs
    /// nothing, or for one that cannot change the setting: no channel named,
    /// over no beta.
    #[must_use]
    pub fn read(args: &[String], cli: &Path) -> Option<Self> {
        if !installs(args) {
            return None;
        }
        let channel = named_channel(args, std::env::var(CHANNEL_VAR).ok().as_deref());
        let over_beta = installed_version(cli).is_some_and(|v| is_prerelease(&v));
        (channel.is_some() || over_beta).then_some(Self { channel, over_beta })
    }

    /// Save the setting the install calls for, through the daemon, with the
    /// CLI at `cli`. Best-effort: it logs what fails, and the install still
    /// succeeds.
    pub fn keep(&self, cli: &Path) {
        self.keep_waiting(cli, DAEMON_WAIT);
    }

    fn keep_waiting(&self, cli: &Path, wait: Duration) {
        let saved = match read_setting(cli, wait) {
            Ok(saved) => saved,
            Err(Unread::OldCli) => {
                log::info!(
                    "this release's CLI cannot save whether updates include betas; \
                     set it on the app's Updates page"
                );
                return;
            }
            Err(Unread::NoAnswer(why)) => {
                log::warn!(
                    "could not read whether updates include betas: {why}. {}",
                    self.advice()
                );
                return;
            }
        };
        let Some(wanted) = setting_to_save(self.channel, self.over_beta, saved) else {
            return;
        };
        match run_cli(cli, &["updates", "betas", &wanted.to_string()]) {
            Ok(_) => log::info!("{}", saved_message(wanted, self.channel)),
            Err(why) => log::warn!(
                "could not save whether updates include betas: {why}. {}",
                self.advice()
            ),
        }
    }

    /// What the user can do when the setting was not saved for them.
    fn advice(&self) -> String {
        let wanted = match self.channel {
            Some(Channel::Stable) => UpdateBetaOptIn::Disabled,
            _ => UpdateBetaOptIn::Enabled,
        };
        format!("To set it, run: voice updates betas {wanted}")
    }
}

/// What the installer says once it saved `wanted`.
fn saved_message(wanted: UpdateBetaOptIn, channel: Option<Channel>) -> &'static str {
    match (wanted, channel) {
        (UpdateBetaOptIn::Enabled, None) => {
            "This was a beta install, so updates go on including betas"
        }
        (UpdateBetaOptIn::Enabled, Some(_)) => "Updates include betas",
        (UpdateBetaOptIn::Disabled, _) => "Updates include stable releases only",
        (UpdateBetaOptIn::Auto, _) => "Updates include betas while a beta is installed",
    }
}

/// The version of the CLI at `cli`, from its `--version`. `None` when there
/// is none, as before a first install.
fn installed_version(cli: &Path) -> Option<String> {
    if !cli.exists() {
        return None;
    }
    run_cli(cli, &["--version"])
        .ok()
        .and_then(|out| version_from_output(&out))
}

/// Why the setting could not be read.
#[derive(Debug)]
enum Unread {
    /// The CLI has no `updates betas`: the install was of a release from
    /// before it.
    OldCli,
    /// The daemon did not answer in time.
    NoAnswer(String),
}

/// The saved setting, read through the daemon. The install has just started
/// the daemon again, so this waits up to `wait` for it to answer.
fn read_setting(cli: &Path, wait: Duration) -> Result<UpdateBetaOptIn, Unread> {
    let deadline = Instant::now() + wait;
    loop {
        match run_cli(cli, &["updates", "betas"]) {
            Ok(out) => {
                let value = out.lines().map(str::trim).rfind(|l| !l.is_empty());
                return value
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(|| Unread::NoAnswer(format!("the CLI answered `{}`", out.trim())));
            }
            // clap's usage error: the subcommand is not there.
            Err(CliError::Exit(2, _)) => return Err(Unread::OldCli),
            Err(why) if Instant::now() >= deadline => {
                return Err(Unread::NoAnswer(why.to_string()));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(500)),
        }
    }
}

/// How a run of the CLI failed.
#[derive(Debug)]
enum CliError {
    /// It could not be started.
    Spawn(std::io::Error),
    /// It ran past [`CLI_TIMEOUT`] and was stopped.
    Timeout,
    /// It exited with this code (`-1` for a signal) and said this on stderr.
    Exit(i32, String),
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spawn(e) => write!(f, "the CLI did not start: {e}"),
            Self::Timeout => write!(f, "the CLI did not finish in time"),
            Self::Exit(code, stderr) => {
                write!(f, "the CLI exited with {code}")?;
                match stderr.lines().map(str::trim).rfind(|l| !l.is_empty()) {
                    Some(last) => write!(f, ": {last}"),
                    None => Ok(()),
                }
            }
        }
    }
}

/// Run the CLI at `cli` with `args`, and what it printed on stdout.
fn run_cli(cli: &Path, args: &[&str]) -> Result<String, CliError> {
    let mut command = Command::new(cli);
    // No console window on Windows when the app runs the update.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    let mut child = command
        .args(args)
        // On a Mac it would send its output to its log file.
        .env_remove("SUPER_VOICE_LOG_FILE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(CliError::Spawn)?;
    let deadline = Instant::now() + CLI_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CliError::Timeout);
            }
        }
    }
    let out = child.wait_with_output().map_err(CliError::Spawn)?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(CliError::Exit(
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use UpdateBetaOptIn::{Auto, Disabled, Enabled};

    fn args(args: &[&str]) -> Vec<String> {
        args.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn beta_is_named_on_the_command_line_or_by_install_sh() {
        assert_eq!(named_channel(&args(&["--beta"]), None), Some(Channel::Beta));
        assert_eq!(
            named_channel(&args(&["--version=v0.3.0", "--beta"]), Some("beta")),
            Some(Channel::Beta)
        );
        assert_eq!(named_channel(&args(&[]), Some("beta")), Some(Channel::Beta));
        assert_eq!(
            named_channel(&args(&[]), Some("stable")),
            Some(Channel::Stable)
        );
        // A pinned beta is not a channel named.
        assert_eq!(
            named_channel(&args(&["--version=v0.3.0-beta.9"]), None),
            None
        );
        assert_eq!(named_channel(&args(&[]), Some("")), None);
        assert_eq!(named_channel(&args(&[]), Some("nightly")), None);
    }

    #[test]
    fn neither_the_root_step_nor_a_dry_run_installs() {
        assert!(installs(&args(&["--beta", "--non-interactive"])));
        assert!(!installs(&args(&["--root-phase", "/tmp/m.json"])));
        assert!(!installs(&args(&["--root-phase=/tmp/m.json"])));
        assert!(!installs(&args(&["--beta", "--dry-run"])));
        assert!(!installs(&args(&["--uninstall"])));
    }

    #[test]
    fn the_installed_version_is_the_last_word_of_the_cli_s_version() {
        assert_eq!(
            version_from_output("voice 0.3.0-beta.9\n").as_deref(),
            Some("0.3.0-beta.9")
        );
        assert_eq!(version_from_output("voice 0.3.0").as_deref(), Some("0.3.0"));
        assert_eq!(version_from_output("voice\n"), None);
        assert_eq!(version_from_output(""), None);
        assert!(is_prerelease("0.3.0-beta.9"));
        assert!(is_prerelease("v0.3.0-beta.9"));
        assert!(!is_prerelease("0.3.0"));
        assert!(!is_prerelease("not a version"));
    }

    /// The whole rule: the channel named, whether a beta was installed, and
    /// the setting saved, to what is saved after.
    #[test]
    fn the_setting_saved_after_an_install() {
        let beta = Some(Channel::Beta);
        let stable = Some(Channel::Stable);
        #[rustfmt::skip]
        let cases = [
            // `--beta` saves enabled, whatever was there.
            (beta, false, Auto, Some(Enabled)),
            (beta, true, Auto, Some(Enabled)),
            (beta, false, Disabled, Some(Enabled)),
            (beta, true, Disabled, Some(Enabled)),
            (beta, false, Enabled, None),
            // `--stable` saves disabled, whatever was there.
            (stable, false, Auto, Some(Disabled)),
            (stable, true, Auto, Some(Disabled)),
            (stable, true, Enabled, Some(Disabled)),
            (stable, false, Disabled, None),
            // No channel: over a beta, auto becomes enabled.
            (None, true, Auto, Some(Enabled)),
            // Anything the user picked stays.
            (None, true, Enabled, None),
            (None, true, Disabled, None),
            (None, false, Enabled, None),
            (None, false, Disabled, None),
            // A stable install, or a first one, stays on auto.
            (None, false, Auto, None),
        ];
        for (channel, over_beta, saved, expected) in cases {
            assert_eq!(
                setting_to_save(channel, over_beta, saved),
                expected,
                "{channel:?}, over a beta: {over_beta}, saved {saved:?}"
            );
        }
    }

    /// A run that cannot change the setting asks nothing of the CLI.
    #[test]
    fn a_stable_install_with_no_channel_named_does_nothing() {
        let missing = Path::new("/nonexistent/super-voice-cli");
        assert_eq!(Before::read(&args(&["--non-interactive"]), missing), None);
        assert_eq!(Before::read(&args(&["--beta", "--dry-run"]), missing), None);
        assert_eq!(
            Before::read(&args(&["--beta"]), missing),
            Some(Before {
                channel: Some(Channel::Beta),
                over_beta: false
            })
        );
    }

    /// A stand-in for the installed CLI: a link to `tests/fixtures/fake-cli`,
    /// a script that answers `--version` with `version` and keeps `updates
    /// betas` in a file beside the link. It fails `fails` times first, as
    /// the CLI does while the daemon starts, and `old` takes its `updates`
    /// away. Each run is logged to `calls`.
    ///
    /// The script is checked in, not written here: running an executable
    /// this process wrote fails now and then with "Text file busy", when
    /// another test spawns while the file is open for writing, and its
    /// child holds a copy of that descriptor until it execs.
    #[cfg(unix)]
    struct FakeCli {
        dir: std::path::PathBuf,
    }

    #[cfg(unix)]
    impl FakeCli {
        fn new(name: &str, version: &str, saved: &str, fails: u32, old: bool) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "super-voice-install-channel-{name}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("version"), format!("{version}\n")).unwrap();
            std::fs::write(dir.join("setting"), format!("{saved}\n")).unwrap();
            std::fs::write(dir.join("fails"), fails.to_string()).unwrap();
            if old {
                std::fs::write(dir.join("old"), "").unwrap();
            }
            let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-cli");
            std::os::unix::fs::symlink(script, dir.join("super-voice-cli")).unwrap();
            Self { dir }
        }

        fn path(&self) -> std::path::PathBuf {
            self.dir.join("super-voice-cli")
        }

        fn setting(&self) -> String {
            std::fs::read_to_string(self.dir.join("setting"))
                .unwrap()
                .trim()
                .to_string()
        }

        fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.join("calls"))
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect()
        }
    }

    #[cfg(unix)]
    impl Drop for FakeCli {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// An update of a beta on auto, as the app runs it: the new release's
    /// installer, with no channel named. It waits for the daemon, then saves
    /// enabled.
    #[cfg(unix)]
    #[test]
    fn an_update_over_a_beta_on_auto_saves_enabled() {
        let cli = FakeCli::new("over-beta", "0.3.0-beta.9", "auto", 2, false);
        let before = Before::read(
            &args(&["--non-interactive", "--version=v0.3.0"]),
            &cli.path(),
        )
        .expect("over a beta, the setting may change");
        assert!(before.over_beta);
        before.keep_waiting(&cli.path(), Duration::from_secs(10));
        assert_eq!(cli.setting(), "enabled");
        assert_eq!(
            cli.calls().last().map(String::as_str),
            Some("updates betas enabled")
        );
    }

    /// What the user picked stays: the setting is read, and nothing saved.
    #[cfg(unix)]
    #[test]
    fn an_update_over_a_beta_keeps_what_the_user_picked() {
        let cli = FakeCli::new("picked", "0.3.0-beta.9", "disabled", 0, false);
        let before = Before::read(&args(&[]), &cli.path()).expect("over a beta");
        before.keep_waiting(&cli.path(), Duration::from_secs(10));
        assert_eq!(cli.setting(), "disabled");
        assert_eq!(cli.calls(), ["--version", "updates betas"]);
    }

    /// `--beta` over a stable install saves enabled.
    #[cfg(unix)]
    #[test]
    fn beta_over_a_stable_install_saves_enabled() {
        let cli = FakeCli::new("named-beta", "0.3.0", "auto", 0, false);
        let before = Before::read(&args(&["--beta"]), &cli.path()).expect("a channel named");
        assert!(!before.over_beta);
        before.keep_waiting(&cli.path(), Duration::from_secs(10));
        assert_eq!(cli.setting(), "enabled");
    }

    /// A release from before `updates betas`: the installer gives up at
    /// once, rather than wait for a daemon that will never say.
    #[cfg(unix)]
    #[test]
    fn a_cli_without_the_command_is_not_waited_for() {
        let cli = FakeCli::new("old", "0.3.0-beta.9", "auto", 0, true);
        let before = Before::read(&args(&[]), &cli.path()).expect("over a beta");
        let started = Instant::now();
        before.keep_waiting(&cli.path(), Duration::from_secs(30));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(cli.calls(), ["--version", "updates betas"]);
        assert_eq!(cli.setting(), "auto");
    }

    /// A daemon that never answers is waited for as long as given, then
    /// left: the install still succeeds.
    #[cfg(unix)]
    #[test]
    fn a_daemon_that_never_answers_is_given_up_on() {
        let cli = FakeCli::new("no-daemon", "0.3.0-beta.9", "auto", 1000, false);
        let before = Before::read(&args(&[]), &cli.path()).expect("over a beta");
        before.keep_waiting(&cli.path(), Duration::from_secs(1));
        assert_eq!(cli.setting(), "auto");
        assert!(cli.calls().len() >= 2, "{:?}", cli.calls());
    }
}
