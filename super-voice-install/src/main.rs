// SPDX-License-Identifier: GPL-3.0-only
//! `super-voice-install`: installs and updates Super Voice. The installer is
//! `super_engine_installer`'s; what is here is what makes it Super Voice's:
//! its app, its COSMIC applet and GNOME Shell extension, what Super STT and
//! Super TTS installs left to retire, and its COSMIC shortcuts. It also keeps
//! a beta install on betas: see [`channel`].

mod channel;
mod shortcut;

use super_engine_installer::{
    CosmicApplet, GnomeExtension, Installer, MacApp, Retired, WindowsApp,
};
use super_engine_protocol::SHARED_APPLET;
use super_voice_registry_types::product::{SUPER_VOICE, Voice};

static INSTALLER: Installer = Installer {
    product: &SUPER_VOICE,
    user_agent: Voice::USER_AGENT,
    wrapper_usage: "Used by keyboard shortcuts (e.g. Super+Space → \"voice record --write\").",
    after_install: Some(shortcut::after_install),
    extra_binaries: &[],
    apps: &["super-voice-app"],
    // The applet the daemon trusts by name, from its own releases.
    cosmic_applet: Some(CosmicApplet {
        repo: "github.com/super-libre/super-cosmic-applet",
        name: SHARED_APPLET,
    }),
    gnome_extension: Some(GnomeExtension {
        repo: "github.com/super-libre/super-gnome-shell-extension",
        uuid: "super-voice@super-libre.github.io",
        name: "super-gnome-shell-extension",
    }),
    retired: RETIRED,
    macos: Some(MAC_APP),
    windows: Some(WINDOWS_APP),
};

/// Super Voice on Windows, installed for the user in
/// `%LOCALAPPDATA%\Programs\super-voice`. The release carries the CLI as
/// `voice.exe`, the command's own name, and its `service register` registers
/// the daemon's sign-in task (`super_voice_shared::sign_in_task`).
const WINDOWS_APP: WindowsApp = WindowsApp {
    app: "super-voice-app",
    cli: "voice",
    publisher: "Super Libre",
};

/// Super Voice on a Mac: the app, signed with its Developer ID, with the
/// daemon, the CLI and the menu bar item inside it. The labels are
/// `super_voice_shared::launch_agents`'s (`Agent::label` and `OLD_LABELS`),
/// spelled out because that module builds on a Mac only.
const MAC_APP: MacApp = MacApp {
    bundle: "Super Voice.app",
    team_id: "7FH5QV2T35",
    cli: "super-voice-cli",
    agents: &[
        "org.superlibre.super-voice",
        "org.superlibre.super-voice.hotkey",
    ],
    // The app registers it while "Show in the menu bar" is on.
    optional_agents: &[("org.superlibre.super-voice.menu-bar", "menu-bar")],
    retired_labels: &[
        "ai.menjivar.super-voice",
        "ai.menjivar.super-voice.hotkey",
        "ai.menjivar.super-stt",
        "ai.menjivar.super-stt.hotkey",
    ],
    retired_apps: &[("Super STT.app", "super-stt-cli")],
    // Super Voice's own, from before they moved into the app, and Super
    // STT's.
    retired_binaries: &[
        "super-voice-daemon",
        "super-voice-cli",
        "stt",
        "super-stt-daemon",
        "super-stt-cli",
    ],
};

/// What Super STT and Super TTS installed that Super Voice replaces: their
/// daemons, CLIs, consent helpers, wrappers, installers and units, Super
/// STT's oldest layout (one `super-stt` binary), their applets, and the two
/// earlier apps, which Super Voice's replaced.
const RETIRED: Retired = Retired {
    binaries: &[
        "super-stt",
        "super-stt-daemon",
        "super-stt-cli",
        "super-stt-consent",
        "super-stt-install",
        "super-stt-app",
        "stt",
        "super-tts-app",
        "super-tts-daemon",
        "super-tts-cli",
        "super-tts-consent",
        "super-tts-install",
        "tts",
    ],
    units: &["super-stt.service", "super-tts.service"],
    apps: &["super-stt-app", "super-tts-app"],
    applets: &["super-stt-cosmic-applet", "super-tts-cosmic-applet"],
};

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = installed_cli();
    // Before the install replaces it: which version is installed now.
    let before = channel::Before::read(&args, &cli);
    let code = super_engine_installer::main(&INSTALLER);
    if code == std::process::ExitCode::SUCCESS
        && let Some(before) = before
    {
        before.keep(&cli);
    }
    code
}

/// The CLI an install puts beside the daemon: in `/usr/local/bin`, in the
/// app on a Mac, or in the user's programs folder on Windows.
fn installed_cli() -> std::path::PathBuf {
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA")
            .map_or_else(std::path::PathBuf::new, std::path::PathBuf::from)
            .join("Programs")
            .join(INSTALLER.product.slug)
            .join(format!("{}.exe", WINDOWS_APP.cli))
    } else if cfg!(target_os = "macos") {
        std::path::Path::new("/Applications")
            .join(MAC_APP.bundle)
            .join("Contents/MacOS")
            .join(MAC_APP.cli)
    } else {
        std::path::Path::new("/usr/local/bin").join(format!("{}-cli", INSTALLER.product.slug))
    }
}

#[cfg(test)]
mod tests {
    use super::{INSTALLER, RETIRED};

    /// The apps it installs are the workspace's apps, every one of them: each
    /// binary whose name ends in `-app`, whichever crate builds it (the app's
    /// crate is super-voice-gpui, its binary super-voice-app).
    #[test]
    fn installs_the_workspaces_apps() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut ours: Vec<String> = std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .filter_map(|entry| std::fs::read_to_string(entry.path().join("Cargo.toml")).ok())
            .flat_map(|manifest| binaries(&manifest))
            .filter(|name| name.ends_with("-app"))
            .collect();
        ours.sort();
        let mut apps = INSTALLER.apps.to_vec();
        apps.sort_unstable();
        assert_eq!(apps, ours);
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

    /// Nothing it installs is on the retired list: an install would remove
    /// its own files right after placing them.
    #[test]
    fn retires_nothing_it_installs() {
        let product = INSTALLER.product;
        let mut installs = vec![
            product.daemon_binary(),
            format!("{}-cli", product.slug),
            product.consent_helper(),
            product.installer_binary(),
            product.short_name.to_string(),
            // The shared applet: super-engine's SHARED_APPLET.
            "super-cosmic-applet".to_string(),
        ];
        installs.extend(INSTALLER.apps.iter().map(ToString::to_string));
        for retired in RETIRED
            .binaries
            .iter()
            .chain(RETIRED.apps)
            .chain(RETIRED.applets)
        {
            assert!(
                !installs.iter().any(|name| name == retired),
                "{retired} is installed and retired at once"
            );
        }
        assert!(
            !RETIRED
                .units
                .contains(&format!("{}.service", product.slug).as_str())
        );
    }
}
