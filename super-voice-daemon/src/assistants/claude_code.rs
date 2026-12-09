// SPDX-License-Identifier: GPL-3.0-only
//! Claude Code's plugin, as the daemon ships it: a marketplace of one, in a
//! folder the daemon writes ([`marketplace_dir`]), whose plugin carries the
//! daemon's own version. Claude Code loads a plugin from a marketplace added
//! from a folder in place, from that folder, so writing the folder again is
//! what updates it; sessions open then take it at `/reload-plugins`.
//!
//! What Claude Code says of its marketplaces and plugins
//! (`claude plugin marketplace list --json`, `claude plugin list --json`) is
//! read here too: which marketplace `super-voice` is, and where the plugin
//! installed comes from.

use serde_json::Value;
use std::path::{Path, PathBuf};

/// The marketplace Super Voice's plugin came from before the daemon shipped
/// it itself: this repository on GitHub, whose root holds a marketplace.
pub const GITHUB_MARKETPLACE: &str = "super-libre/super-voice";

/// The marketplace's name, and the plugin's: `super-voice@super-voice`.
pub const MARKETPLACE_NAME: &str = "super-voice";

/// Where the plugin is, inside the marketplace.
const PLUGIN_PLACE: &str = "plugins/super-voice";

/// The plugin's files, by their place in the plugin's folder. The tests and
/// the editor's `tsconfig.json` stay in the repository.
const PLUGIN_FILES: [(&str, &str); 9] = [
    (
        ".claude-plugin/plugin.json",
        include_str!("../../../assistants/claude-code/.claude-plugin/plugin.json"),
    ),
    (
        ".mcp.json",
        include_str!("../../../assistants/claude-code/.mcp.json"),
    ),
    (
        "hooks/hooks.json",
        include_str!("../../../assistants/claude-code/hooks/hooks.json"),
    ),
    (
        "hooks/register.tsx",
        include_str!("../../../assistants/claude-code/hooks/register.tsx"),
    ),
    (
        "hooks/terms.ts",
        include_str!("../../../assistants/claude-code/hooks/terms.ts"),
    ),
    (
        "hooks/title.ts",
        include_str!("../../../assistants/claude-code/hooks/title.ts"),
    ),
    (
        "hooks/voice.ts",
        include_str!("../../../assistants/claude-code/hooks/voice.ts"),
    ),
    (
        "types/index.d.ts",
        include_str!("../../../assistants/claude-code/types/index.d.ts"),
    ),
    (
        "README.md",
        include_str!("../../../assistants/claude-code/README.md"),
    ),
];

/// The repository's own marketplace, which people add by hand, and whose
/// entry the daemon's copy takes, with the plugin's place in it.
const REPO_MARKETPLACE: &str = include_str!("../../../.claude-plugin/marketplace.json");

/// Where the daemon writes the marketplace: `assistants/claude-code` in its
/// data folder.
#[must_use]
pub fn marketplace_dir() -> PathBuf {
    super_voice_shared::paths::data_dir()
        .join("assistants")
        .join("claude-code")
}

/// Where the plugin is in the marketplace at `marketplace`.
#[must_use]
pub fn plugin_dir(marketplace: &Path) -> PathBuf {
    marketplace.join(PLUGIN_PLACE)
}

/// The marketplace's files, by their place in it: its catalog, and the
/// plugin's files under [`PLUGIN_PLACE`].
#[must_use]
pub fn marketplace_files() -> Vec<(String, String)> {
    let mut files = vec![(
        ".claude-plugin/marketplace.json".to_string(),
        catalog(REPO_MARKETPLACE),
    )];
    files.extend(
        PLUGIN_FILES
            .iter()
            .map(|(place, text)| (format!("{PLUGIN_PLACE}/{place}"), (*text).to_string())),
    );
    files
}

/// The repository's marketplace, `text`, with its plugin where the daemon's
/// copy has it.
fn catalog(text: &str) -> String {
    let Ok(mut catalog) = serde_json::from_str::<Value>(text) else {
        return text.to_string();
    };
    if let Some(entry) = catalog["plugins"].get_mut(0) {
        entry["source"] = format!("./{PLUGIN_PLACE}").into();
    }
    serde_json::to_string_pretty(&catalog).map_or_else(|_| text.to_string(), |t| t + "\n")
}

/// Where a marketplace Claude Code lists comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A GitHub repository, `owner/name`.
    GitHub(String),
    /// A folder on this computer.
    Directory(PathBuf),
    /// Anything else, as Claude Code names its kind.
    Other(String),
}

/// The marketplace named [`MARKETPLACE_NAME`], in `text`, what `claude
/// plugin marketplace list --json` printed. `None` when there is none, or the
/// text says nothing readable.
#[must_use]
pub fn super_voice_marketplace(text: &str) -> Option<Source> {
    let list: Value = serde_json::from_str(text.trim()).ok()?;
    let entry = list
        .as_array()?
        .iter()
        .find(|entry| entry["name"] == MARKETPLACE_NAME)?;
    let kind = entry["source"].as_str().unwrap_or_default();
    Some(match kind {
        "github" => Source::GitHub(entry["repo"].as_str().unwrap_or_default().to_string()),
        "directory" => Source::Directory(PathBuf::from(
            entry["path"]
                .as_str()
                .or_else(|| entry["installLocation"].as_str())
                .unwrap_or_default(),
        )),
        other => Source::Other(other.to_string()),
    })
}

/// Super Voice's plugin, as `claude plugin list --json` says it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Listed {
    /// The version Claude Code recorded when it installed it: the
    /// manifest's, or for one without, a commit of its source.
    pub version: Option<String>,
    /// For a plugin loaded in place from a marketplace's folder, the folder.
    pub read_from_folder: Option<PathBuf>,
    /// The version of the plugin in that folder, as Claude Code read it.
    pub folder_version: Option<String>,
}

/// Super Voice's plugin, `plugin`, in `text`, what `claude plugin list
/// --json` printed. `None` when it is not installed, or the text says nothing
/// readable.
#[must_use]
pub fn listed_plugin(text: &str, plugin: &str) -> Option<Listed> {
    let list: Value = serde_json::from_str(text.trim()).ok()?;
    let entry = list
        .as_array()?
        .iter()
        .find(|entry| entry["id"] == plugin)?;
    let text = |field: &str| {
        entry[field]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    Some(Listed {
        version: text("version"),
        read_from_folder: text("readFromFolder").map(PathBuf::from),
        folder_version: text("folderVersion"),
    })
}

/// Whether the plugin other than `plugin` installed from the marketplace
/// [`MARKETPLACE_NAME`] are none, in `text`, what `claude plugin list --json`
/// printed: then nothing else uses the marketplace. Unreadable text counts
/// as something else using it, so the marketplace stays.
#[must_use]
pub fn only_plugin_from_marketplace(text: &str, plugin: &str) -> bool {
    let Ok(list) = serde_json::from_str::<Value>(text.trim()) else {
        return false;
    };
    let Some(list) = list.as_array() else {
        return false;
    };
    let suffix = format!("@{MARKETPLACE_NAME}");
    !list.iter().any(|entry| {
        entry["id"]
            .as_str()
            .is_some_and(|id| id != plugin && id.ends_with(&suffix))
    })
}

/// Whether `inner` is `outer` or inside it, comparing the folders as the
/// file system resolves them when it can.
#[must_use]
pub fn is_inside(inner: &Path, outer: &Path) -> bool {
    let resolve = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    resolve(inner).starts_with(resolve(outer))
}

/// The version of the plugin in the marketplace at `marketplace`, as its
/// manifest says: what Claude Code loads from it at a session's next start.
#[must_use]
pub fn written_version(marketplace: &Path) -> Option<String> {
    let manifest = plugin_dir(marketplace).join(".claude-plugin/plugin.json");
    let text = std::fs::read_to_string(manifest).ok()?;
    let manifest: Value = serde_json::from_str(&text).ok()?;
    manifest["version"].as_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every file of the plugin in the repository is shipped, but its tests
    /// and the editor's settings: a file added to the plugin and not here
    /// would be missing from every install.
    #[test]
    fn every_file_of_the_plugin_is_shipped() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../assistants/claude-code");
        let mut found = Vec::new();
        let mut dirs = vec![root.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).expect("read the plugin's folder") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    // Claude Code writes the editor's types there.
                    if path.ends_with(".claude-plugin/types") {
                        continue;
                    }
                    dirs.push(path);
                    continue;
                }
                let place = path
                    .strip_prefix(&root)
                    .expect("inside")
                    .to_string_lossy()
                    .replace('\\', "/");
                let is_test = place.contains(".test.");
                if !is_test && place != "tsconfig.json" {
                    found.push(place);
                }
            }
        }
        found.sort();
        let mut shipped: Vec<String> = PLUGIN_FILES
            .iter()
            .map(|(place, _)| (*place).to_string())
            .collect();
        shipped.sort();
        assert_eq!(found, shipped);
    }

    /// The daemon's marketplace is the repository's, with the plugin where
    /// the daemon writes it, and no version of its own: the plugin's
    /// manifest has it.
    #[test]
    fn the_marketplace_lists_the_plugin_beside_it() {
        let files = marketplace_files();
        let (place, text) = &files[0];
        assert_eq!(place, ".claude-plugin/marketplace.json");
        let catalog: Value = serde_json::from_str(text).expect("JSON");
        assert_eq!(catalog["name"], MARKETPLACE_NAME);
        assert_eq!(catalog["plugins"][0]["name"], "super-voice");
        assert_eq!(catalog["plugins"][0]["source"], "./plugins/super-voice");
        assert!(catalog["plugins"][0].get("version").is_none());
        assert!(
            files
                .iter()
                .any(|(place, _)| place == "plugins/super-voice/.claude-plugin/plugin.json")
        );
        assert!(
            files
                .iter()
                .any(|(place, _)| place == "plugins/super-voice/hooks/register.tsx")
        );
    }

    #[test]
    fn the_super_voice_marketplace_is_found_by_its_name() {
        let list = r#"[
            {"name": "claude-plugins-official", "source": "github", "repo": "anthropics/claude-plugins-official"},
            {"name": "super-voice", "source": "github", "repo": "super-libre/super-voice"}
        ]"#;
        assert_eq!(
            super_voice_marketplace(list),
            Some(Source::GitHub(GITHUB_MARKETPLACE.to_string()))
        );
        let folder = r#"[{"name": "super-voice", "source": "directory", "path": "/home/me/super-voice", "installLocation": "/home/me/super-voice"}]"#;
        assert_eq!(
            super_voice_marketplace(folder),
            Some(Source::Directory(PathBuf::from("/home/me/super-voice")))
        );
        assert_eq!(super_voice_marketplace("[]"), None);
        assert_eq!(super_voice_marketplace("not json"), None);
    }

    /// A plugin copied from GitHub has a commit for its version; one loaded
    /// in place says its folder, and the version in it.
    #[test]
    fn the_plugin_says_where_it_is_read_from() {
        let github =
            r#"[{"id": "super-voice@super-voice", "version": "4a27a77f56bc", "scope": "user"}]"#;
        assert_eq!(
            listed_plugin(github, "super-voice@super-voice"),
            Some(Listed {
                version: Some("4a27a77f56bc".into()),
                ..Listed::default()
            })
        );
        let folder = r#"[
            {"id": "other@elsewhere", "version": "1.0.0"},
            {"id": "super-voice@super-voice", "version": "0.3.0", "readFromFolder": "/data/assistants/claude-code/plugins/super-voice", "folderVersion": "0.3.1"}
        ]"#;
        assert_eq!(
            listed_plugin(folder, "super-voice@super-voice"),
            Some(Listed {
                version: Some("0.3.0".into()),
                read_from_folder: Some(PathBuf::from(
                    "/data/assistants/claude-code/plugins/super-voice"
                )),
                folder_version: Some("0.3.1".into()),
            })
        );
        assert_eq!(listed_plugin("[]", "super-voice@super-voice"), None);
    }

    /// The marketplace is Super Voice's alone unless another plugin came from
    /// it; text that cannot be read keeps it.
    #[test]
    fn a_marketplace_another_plugin_uses_stays() {
        let plugin = "super-voice@super-voice";
        assert!(only_plugin_from_marketplace(
            r#"[{"id": "super-voice@super-voice"}, {"id": "x@other"}]"#,
            plugin
        ));
        assert!(!only_plugin_from_marketplace(
            r#"[{"id": "super-voice@super-voice"}, {"id": "extra@super-voice"}]"#,
            plugin
        ));
        assert!(!only_plugin_from_marketplace("not json", plugin));
    }

    #[test]
    fn the_written_version_is_the_plugin_manifest_s() {
        let dir = tempfile::tempdir().expect("dir");
        assert_eq!(written_version(dir.path()), None);
        let manifest = plugin_dir(dir.path()).join(".claude-plugin/plugin.json");
        std::fs::create_dir_all(manifest.parent().expect("parent")).expect("mkdir");
        std::fs::write(&manifest, r#"{"name": "super-voice", "version": "0.3.1"}"#).expect("write");
        assert_eq!(written_version(dir.path()).as_deref(), Some("0.3.1"));
        assert!(is_inside(&plugin_dir(dir.path()), dir.path()));
        assert!(!is_inside(dir.path(), &plugin_dir(dir.path())));
    }
}
