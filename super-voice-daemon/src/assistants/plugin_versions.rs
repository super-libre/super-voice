// SPDX-License-Identifier: GPL-3.0-only
//! Which version of Super Voice's plugin each assistant has, and whether it
//! is out of date.
//!
//! A plugin's version is the version of the daemon that wrote it
//! ([`super::PLUGIN_VERSION`]), so a plugin is out of date whenever the
//! assistant has another. Claude Code, Codex and the Antigravity CLI say which
//! one they have only through their own programs (`plugin list --json`),
//! which may take seconds, so what they said is kept ([`PluginVersions`]),
//! and read again in the background when the files they keep their plugins
//! in change ([`stamp`]), and at once after a connect or an update. A list
//! never waits for one. `OpenCode`'s plugin says its version in a file beside
//! it.

use super::{
    ANTIGRAVITY_PLUGIN, CLAUDE_PLUGIN, CODEX_PLUGIN, LIST_COMMAND_TIMEOUT, PLUGIN_VERSION,
    claude_code, claude_dir, configs,
};
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;
use super_voice_shared::models::assistants::{AssistantId, AssistantPlugin};

/// The plugin an assistant has, as it says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Installed {
    /// Its version. `None` when none is installed, or the assistant says
    /// none, or could not be asked.
    pub version: Option<String>,
    /// Whether the assistant reads it from a folder of the user's own, like
    /// a checkout, rather than the daemon's copy.
    pub from_folder: bool,
}

/// What the files an assistant keeps its plugins in say of when they last
/// changed, one each, `None` for one that is not there.
pub type Stamp = Vec<Option<SystemTime>>;

/// The files whose change may change which plugin `id` has.
fn watched(id: AssistantId) -> Vec<PathBuf> {
    let home = dirs::home_dir();
    match id {
        AssistantId::ClaudeCode => {
            let mut files: Vec<PathBuf> = claude_dir().map_or_default(|dir| {
                vec![
                    dir.join("settings.json"),
                    dir.join("plugins/installed_plugins.json"),
                    dir.join("plugins/known_marketplaces.json"),
                ]
            });
            files.push(
                claude_code::plugin_dir(&claude_code::marketplace_dir())
                    .join(".claude-plugin/plugin.json"),
            );
            files
        }
        AssistantId::Codex => {
            let mut files: Vec<PathBuf> = configs::codex_home().map_or_default(|dir| {
                vec![
                    dir.join("config.toml"),
                    dir.join("plugins/cache/super-voice/super-voice"),
                ]
            });
            files.push(
                super::codex_marketplace_dir()
                    .join("plugins/super-voice/.codex-plugin/plugin.json"),
            );
            files
        }
        AssistantId::OpenCode => super::opencode_plugin_dir()
            .map_or_default(|dir| vec![dir.join(super::OPENCODE_VERSION_FILE)]),
        AssistantId::Antigravity => {
            let mut files: Vec<PathBuf> = home.map_or_default(|home| {
                vec![home.join(".gemini/config/plugins/super-voice/plugin.json")]
            });
            files.push(super::antigravity_plugin_dir().join("plugin.json"));
            files
        }
    }
}

/// When each of the files `id` keeps its plugins in last changed. File I/O,
/// but only a look at each file's times.
#[must_use]
pub fn stamp(id: AssistantId) -> Stamp {
    watched(id)
        .iter()
        .map(|path| {
            std::fs::metadata(path)
                .and_then(|meta| meta.modified())
                .ok()
        })
        .collect()
}

/// Ask assistant `id`, with `program`, its own when the daemon found it,
/// which plugin it has. One that cannot be asked, or says nothing readable,
/// has none.
pub async fn read(id: AssistantId, program: Option<&Path>) -> Installed {
    match (id, program) {
        (AssistantId::OpenCode, _) => Installed {
            version: tokio::task::spawn_blocking(super::opencode_plugin_version)
                .await
                .ok()
                .flatten(),
            from_folder: false,
        },
        (_, None) => Installed::default(),
        (AssistantId::ClaudeCode, Some(claude)) => {
            let text = listed(claude, &["plugin", "list", "--json"]).await;
            let marketplace = claude_code::marketplace_dir();
            let dir = marketplace.clone();
            let written = tokio::task::spawn_blocking(move || claude_code::written_version(&dir))
                .await
                .ok()
                .flatten();
            claude_installed(&text, &marketplace, written)
        }
        (AssistantId::Codex, Some(codex)) => Installed {
            version: codex_version(&listed(codex, &["plugin", "list", "--json"]).await),
            from_folder: false,
        },
        (AssistantId::Antigravity, Some(agy)) => Installed {
            version: antigravity_version(&listed(agy, &["plugin", "list", "--json"]).await),
            from_folder: false,
        },
    }
}

/// What `program` prints for `args`, or nothing when it fails.
async fn listed(program: &Path, args: &[&str]) -> String {
    super::run_reading(program, args, LIST_COMMAND_TIMEOUT)
        .await
        .unwrap_or_default()
}

/// Claude Code's plugin, from `text`, what `claude plugin list --json`
/// printed. One loaded in place from the daemon's marketplace, `marketplace`,
/// is the version written there, `written`, which its sessions load next;
/// one loaded in place from any other folder is the user's own.
fn claude_installed(text: &str, marketplace: &Path, written: Option<String>) -> Installed {
    let Some(listed) = claude_code::listed_plugin(text, CLAUDE_PLUGIN) else {
        return Installed::default();
    };
    match &listed.read_from_folder {
        Some(folder) if claude_code::is_inside(folder, marketplace) => Installed {
            version: written.or(listed.folder_version).or(listed.version),
            from_folder: false,
        },
        Some(_) => Installed {
            version: listed.folder_version.or(listed.version),
            from_folder: true,
        },
        None => Installed {
            version: listed.version,
            from_folder: false,
        },
    }
}

/// Codex's plugin's version, from `text`, what `codex plugin list --json`
/// printed.
fn codex_version(text: &str) -> Option<String> {
    let list: Value = serde_json::from_str(text.trim()).ok()?;
    list["installed"]
        .as_array()?
        .iter()
        .find(|plugin| plugin["pluginId"] == CODEX_PLUGIN)?["version"]
        .as_str()
        .map(str::to_string)
}

/// The Antigravity CLI's plugin's version, from `text`, what `agy plugin
/// list --json` printed.
fn antigravity_version(text: &str) -> Option<String> {
    let list: Value = serde_json::from_str(text.trim()).ok()?;
    list.as_array()?
        .iter()
        .find(|plugin| plugin["name"] == ANTIGRAVITY_PLUGIN)?["version"]
        .as_str()
        .map(str::to_string)
}

/// The plugin as the list says it, from what `installed` says. It is out
/// of date when it is another version than this daemon's, unless it is read
/// from the user's own folder, or `elsewhere`: the daemon's environment names
/// another place for it, for Claude Code. Nothing installed is not out of
/// date: there is nothing to update.
#[must_use]
pub fn plugin_of(installed: &Installed, elsewhere: bool) -> AssistantPlugin {
    AssistantPlugin {
        installed_version: installed.version.clone(),
        shipped_version: PLUGIN_VERSION.to_string(),
        update_available: !installed.from_folder
            && !elsewhere
            && installed
                .version
                .as_deref()
                .is_some_and(|version| version != PLUGIN_VERSION),
        from_folder: installed.from_folder,
    }
}

/// What was read of one assistant's plugin.
struct Entry {
    /// The last answer, once there is one.
    read: Option<Installed>,
    /// The files' times as that read began.
    stamp: Stamp,
    /// Whether a read is under way.
    reading: bool,
}

/// What each assistant last said of its plugin.
#[derive(Default)]
pub struct PluginVersions {
    entries: Mutex<HashMap<AssistantId, Entry>>,
}

impl PluginVersions {
    /// What `id` last said of its plugin, its files now at `stamp`. When
    /// nothing was read yet, or its files changed since, a read with
    /// `program` starts in the background, and a later list has its answer.
    pub fn known(
        self: &Arc<Self>,
        id: AssistantId,
        program: Option<PathBuf>,
        stamp: Stamp,
    ) -> Option<Installed> {
        let mut entries = self.entries.lock();
        let entry = entries.entry(id).or_insert_with(|| Entry {
            read: None,
            stamp: Vec::new(),
            reading: false,
        });
        let stale = entry.read.is_none() || entry.stamp != stamp;
        if stale && !entry.reading {
            entry.reading = true;
            let this = Arc::clone(self);
            tokio::spawn(async move {
                let installed = read(id, program.as_deref()).await;
                this.keep(id, installed, stamp);
            });
        }
        entry.read.clone()
    }

    /// Read `id`'s plugin now, with `program`, and keep the answer: after a
    /// connect or an update, which the list that answers it shows.
    pub async fn refresh(&self, id: AssistantId, program: Option<PathBuf>) -> Installed {
        let stamp = tokio::task::spawn_blocking(move || stamp(id))
            .await
            .unwrap_or_default();
        let installed = read(id, program.as_deref()).await;
        self.keep(id, installed.clone(), stamp);
        installed
    }

    /// Forget what `id` said: it was disconnected.
    pub fn forget(&self, id: AssistantId) {
        self.entries.lock().remove(&id);
    }

    fn keep(&self, id: AssistantId, installed: Installed, stamp: Stamp) {
        log::debug!(
            "{}'s plugin: {}{}",
            id.display_name(),
            installed.version.as_deref().unwrap_or("none"),
            if installed.from_folder {
                ", from a folder"
            } else {
                ""
            }
        );
        self.entries.lock().insert(
            id,
            Entry {
                read: Some(installed),
                stamp,
                reading: false,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(version: Option<&str>, from_folder: bool) -> Installed {
        Installed {
            version: version.map(str::to_string),
            from_folder,
        }
    }

    /// Out of date is another version than this daemon's: older, newer, or
    /// a commit from GitHub. Not one from the user's own folder, one the
    /// environment points elsewhere, or none at all.
    #[test]
    fn out_of_date_is_another_version_than_the_daemon_s() {
        let plugin = plugin_of(&installed(Some(PLUGIN_VERSION), false), false);
        assert!(!plugin.update_available);
        assert_eq!(plugin.shipped_version, PLUGIN_VERSION);
        for other in ["0.0.1", "99.0.0", "4a27a77f56bc"] {
            let plugin = plugin_of(&installed(Some(other), false), false);
            assert!(plugin.update_available, "{other}");
            assert_eq!(plugin.installed_version.as_deref(), Some(other));
        }
        let folder = plugin_of(&installed(Some("4a27a77f56bc"), true), false);
        assert!(!folder.update_available);
        assert!(folder.from_folder);
        assert!(!plugin_of(&installed(Some("0.0.1"), false), true).update_available);
        assert!(!plugin_of(&installed(None, false), false).update_available);
    }

    /// Claude Code's plugin read in place from the daemon's marketplace is
    /// the version written there; from another folder, the user's own; a
    /// copy from GitHub, the commit it was installed at.
    #[test]
    fn claude_code_s_plugin_is_read_where_it_comes_from() {
        let marketplace = Path::new("/data/super-voice/assistants/claude-code");
        let ours = r#"[{"id": "super-voice@super-voice", "version": "0.3.0",
            "readFromFolder": "/data/super-voice/assistants/claude-code/plugins/super-voice",
            "folderVersion": "0.3.0"}]"#;
        assert_eq!(
            claude_installed(ours, marketplace, Some("0.3.1".into())),
            installed(Some("0.3.1"), false)
        );
        assert_eq!(
            claude_installed(ours, marketplace, None),
            installed(Some("0.3.0"), false)
        );
        let checkout = r#"[{"id": "super-voice@super-voice", "version": "4a27a77f56bc",
            "readFromFolder": "/home/me/super-voice/assistants/claude-code"}]"#;
        assert_eq!(
            claude_installed(checkout, marketplace, Some("0.3.1".into())),
            installed(Some("4a27a77f56bc"), true)
        );
        let github = r#"[{"id": "super-voice@super-voice", "version": "4a27a77f56bc"}]"#;
        assert_eq!(
            claude_installed(github, marketplace, Some("0.3.1".into())),
            installed(Some("4a27a77f56bc"), false)
        );
        assert_eq!(
            claude_installed("", marketplace, None),
            Installed::default()
        );
    }

    #[test]
    fn codex_and_agy_say_their_plugin_s_version() {
        let codex = r#"{"installed": [
            {"pluginId": "other@x", "version": "1.0.0"},
            {"pluginId": "super-voice@super-voice", "version": "0.3.0-beta.7", "installed": true}
        ], "available": []}"#;
        assert_eq!(codex_version(codex).as_deref(), Some("0.3.0-beta.7"));
        assert_eq!(codex_version(r#"{"installed": []}"#), None);
        assert_eq!(codex_version(""), None);
        let agy = r#"[{"name": "super-voice", "enabled": true, "version": "0.3.0-beta.7"}]"#;
        assert_eq!(antigravity_version(agy).as_deref(), Some("0.3.0-beta.7"));
        assert_eq!(antigravity_version("[]"), None);
    }

    /// What was read is kept, and read again in the background once the
    /// files change; the list never waits for it.
    #[tokio::test]
    async fn a_read_is_kept_until_the_files_change() {
        let versions = Arc::new(PluginVersions::default());
        let id = AssistantId::Codex;
        versions.keep(id, installed(Some("0.3.0"), false), vec![None]);
        assert_eq!(
            versions.known(id, None, vec![None]),
            Some(installed(Some("0.3.0"), false))
        );
        // Changed: the old answer for now, and a read under way, which
        // finds no program and so no plugin.
        let changed = vec![Some(SystemTime::UNIX_EPOCH)];
        assert_eq!(
            versions.known(id, None, changed.clone()),
            Some(installed(Some("0.3.0"), false))
        );
        for _ in 0..100 {
            if versions.known(id, None, changed.clone()) == Some(Installed::default()) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(
            versions.known(id, None, changed),
            Some(Installed::default())
        );
        versions.forget(id);
        assert_eq!(versions.known(id, None, vec![None]), None);
    }
}
