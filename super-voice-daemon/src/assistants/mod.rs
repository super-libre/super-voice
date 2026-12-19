// SPDX-License-Identifier: GPL-3.0-only
//! The AI assistants Super Voice connects to, which the daemon owns:
//! `/v1/assistants`.
//!
//! The daemon owns them as it owns the keyboard shortcuts, so every client
//! sees the same answer, and so a client that cannot write another program's
//! files, like a sandboxed app, can still connect one. Connecting an
//! assistant makes it a key of its own, through the auth layer, and writes
//! Super Voice into the assistant's own config:
//!
//! 1. Claude Code: the daemon writes its plugin as a marketplace of its own
//!    ([`claude_code`]), runs `claude plugin install` from it, and gives the
//!    plugin its key as a secret option, which Claude Code keeps with its own
//!    credentials.
//! 2. Codex, `OpenCode` and the Antigravity CLI: an entry in their config files
//!    ([`configs`]), with the key in it.
//!
//! Every plugin the daemon writes carries its own version ([`PLUGIN_VERSION`]),
//! so a plugin is out of date whenever the assistant has another
//! ([`plugin_versions`]), and updating writes and installs it again.
//!
//! Disconnecting takes the entry out and revokes the key, which also cancels
//! the key's calls in flight ([`calls`]). A key made by hand, for any other
//! MCP client, is named by the user and only revoked.
//!
//! The work is `daemon::assistant_handlers`. Contract:
//! `docs/protocol/endpoints/v1/assistants.md`.

pub mod calls;
pub mod claude_code;
pub mod configs;
pub mod context;
pub mod dictation;
pub mod focus;
pub mod outbox;
pub mod plugin_versions;
pub mod sessions;
pub mod thread_names;
pub mod timings;

use log::{info, warn};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;
use super_voice_shared::SUPER_VOICE;
use super_voice_shared::models::assistants::{AssistantId, AssistantState};

/// Where an MCP client reaches Super Voice on the daemon's TCP listener.
pub const MCP_PATH: &str = "/v1/mcp";

/// What a key made for an assistant may do: speak, and hear the user.
pub const KEY_SCOPES: [&str; 2] = ["speak", "transcribe"];

/// The MCP tools an assistant's plugin calls itself, kept from its model.
pub const PLUGIN_TOOLS: [&str; 5] = ["stop", "status", "announce", "session", "turn"];

/// The version of every plugin the daemon writes: its own.
pub const PLUGIN_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The variable, after the product's prefix (`SUPER_VOICE_CLAUDE_MARKETPLACE`),
/// that names another marketplace to install Claude Code's plugin from, in
/// place of the daemon's own ([`claude_code::marketplace_dir`]): anything
/// `claude plugin marketplace add` takes, like a checkout's directory, to try
/// a plugin as it is being changed. That marketplace must be named
/// `super-voice` too, as [`CLAUDE_PLUGIN`] says.
pub const CLAUDE_MARKETPLACE_VAR: &str = "CLAUDE_MARKETPLACE";

/// Super Voice's plugin, as Claude Code names it: the plugin, at the
/// marketplace.
pub const CLAUDE_PLUGIN: &str = "super-voice@super-voice";

/// How long an assistant's plugin command may run. Adding a marketplace may
/// clone it.
const PLUGIN_COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

/// How long a command that only lists an assistant's plugins may run.
pub(crate) const LIST_COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// Super Voice's plugin for Codex, as Codex names it: the plugin, at the
/// marketplace.
pub const CODEX_PLUGIN: &str = "super-voice@super-voice";

/// The marketplace Codex installs Super Voice's plugin from.
const CODEX_MARKETPLACE: &str = "super-voice";

/// Super Voice's plugin for `OpenCode`, by each file's name in its folder:
/// the server part, which holds the connection to Super Voice, and the TUI
/// part, Talk.
const OPENCODE_PLUGIN_FILES: [(&str, &str); 10] = [
    (
        "server.ts",
        include_str!("../../../assistants/opencode/server.ts"),
    ),
    (
        "tui.tsx",
        include_str!("../../../assistants/opencode/tui.tsx"),
    ),
    (
        "rpc.ts",
        include_str!("../../../assistants/opencode/rpc.ts"),
    ),
    (
        "mcp.ts",
        include_str!("../../../assistants/opencode/mcp.ts"),
    ),
    // opencode's terms.ts and voice.ts are symlinks to Claude Code's. A
    // checkout without symlinks, as Git makes on Windows by default, holds
    // their target's path instead: built in from there, the plugin would be
    // that path. So they are built in from Claude Code's own files.
    (
        "terms.ts",
        include_str!("../../../assistants/claude-code/hooks/terms.ts"),
    ),
    (
        "voice.ts",
        include_str!("../../../assistants/claude-code/hooks/voice.ts"),
    ),
    (
        "focus.ts",
        include_str!("../../../assistants/opencode/focus.ts"),
    ),
    (
        "dictation.ts",
        include_str!("../../../assistants/opencode/dictation.ts"),
    ),
    (
        "autosend.ts",
        include_str!("../../../assistants/opencode/autosend.ts"),
    ),
    (
        "events.ts",
        include_str!("../../../assistants/opencode/events.ts"),
    ),
];

/// The file beside `OpenCode`'s plugin that says its version, which the
/// plugin reads, and so does the daemon.
pub(crate) const OPENCODE_VERSION_FILE: &str = "version.json";

/// Super Voice's plugin for the Antigravity CLI, by each file's name in its
/// folder. `{voice}` in its hooks becomes the `voice` command's path, and
/// `{plugin_version}` the plugin's version.
const ANTIGRAVITY_PLUGIN_FILES: [(&str, &str); 3] = [
    (
        "plugin.json",
        include_str!("../../../assistants/antigravity/plugin.json"),
    ),
    (
        "hooks.json",
        include_str!("../../../assistants/antigravity/hooks.json"),
    ),
    (
        "skills/read/SKILL.md",
        include_str!("../../../assistants/antigravity/skills/read/SKILL.md"),
    ),
];

/// Super Voice's plugin, as the Antigravity CLI names it.
pub(crate) const ANTIGRAVITY_PLUGIN: &str = "super-voice";

/// Super Voice's plugin for Codex, as a marketplace of one, by each file's
/// place in it. The daemon writes it to [`codex_marketplace_dir`] and
/// installs the plugin from there. `{plugin_version}` in its hooks becomes
/// the plugin's version.
const CODEX_MARKETPLACE_FILES: [(&str, &str); 4] = [
    (
        ".agents/plugins/marketplace.json",
        include_str!("../../../assistants/codex/.agents/plugins/marketplace.json"),
    ),
    (
        "plugins/super-voice/.codex-plugin/plugin.json",
        include_str!("../../../assistants/codex/plugins/super-voice/.codex-plugin/plugin.json"),
    ),
    (
        "plugins/super-voice/hooks/hooks.json",
        include_str!("../../../assistants/codex/plugins/super-voice/hooks/hooks.json"),
    ),
    (
        "plugins/super-voice/skills/read/SKILL.md",
        include_str!("../../../assistants/codex/plugins/super-voice/skills/read/SKILL.md"),
    ),
];

/// Why an assistant could not be connected or disconnected, or a key made or
/// revoked.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The daemon found no sign of the assistant on this computer.
    NotFound,
    /// The assistant is not connected, so it has no plugin to update.
    NotConnected,
    /// No key made by hand has that id.
    UnknownKey,
    /// A key needs a name.
    NameRequired,
    /// The name is an assistant's, whose key the daemon names itself.
    NameReserved,
    /// The assistant's config could not be changed.
    Config(String),
    /// An assistant's plugin could not be installed or uninstalled.
    Plugin(String),
    /// The secrets file could not be written.
    Key(String),
    /// The assistant has no session listed by that id.
    UnknownSession,
    /// The session does not take messages now.
    CannotTakeMessages,
    /// The session has as many messages waiting as it may.
    OutboxFull,
    /// A message needs text.
    TextRequired,
}

/// The daemon's hold on the assistants: one change at a time, the tool calls
/// in flight on `/v1/mcp`, the sessions they come from, the session the user
/// is in, what the user last dictated, which tells a prompt they said from
/// one they typed, how long each assistant's exchanges took, and which plugin
/// each one has.
#[derive(Default)]
pub struct Assistants {
    /// Held across a whole connect, update or disconnect, so two at once
    /// cannot each mint a key for the same assistant.
    changing: tokio::sync::Mutex<()>,
    /// The tool calls in flight on `/v1/mcp`.
    pub calls: std::sync::Arc<calls::Calls>,
    /// The sessions the calls come from.
    pub sessions: std::sync::Arc<sessions::Sessions>,
    /// The session the user is in, as its plugin last claimed.
    pub focus: focus::Focus,
    /// What the user last dictated into a window.
    pub dictation: dictation::Dictation,
    /// How long each assistant's exchanges took.
    pub timings: std::sync::Arc<timings::Timings>,
    /// Which version of Super Voice's plugin each assistant has.
    pub plugin_versions: std::sync::Arc<plugin_versions::PluginVersions>,
    /// The messages waiting for the sessions.
    pub outbox: outbox::Outbox,
    /// The context each key made by hand last kept.
    pub key_contexts: context::KeyContexts,
    /// The session the user picked as the target of their dictations, if
    /// any. In memory: a restart clears it.
    target: parking_lot::Mutex<Option<Target>>,
    /// The session a shortcut dictation is recording for, while it records.
    dictating: parking_lot::Mutex<Option<sessions::Who>>,
}

/// The session the user picked: a dictation started with Super Voice's
/// shortcut goes to it as a message, and is not typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The session: its caller and its id.
    pub who: sessions::Who,
    /// Its assistant.
    pub assistant: AssistantId,
}

/// A shortcut dictation recording for a session, until it is dropped.
#[must_use = "dropping it says the dictation stopped recording"]
pub struct Dictating<'a>(&'a Assistants);

impl Drop for Dictating<'_> {
    fn drop(&mut self) {
        *self.0.dictating.lock() = None;
        self.0.sessions.changed.notify_one();
    }
}

impl Assistants {
    /// The assistants, with their timings kept in `timings`.
    #[must_use]
    pub fn with_timings(timings: timings::Timings) -> Self {
        Self {
            timings: std::sync::Arc::new(timings),
            ..Self::default()
        }
    }

    /// Held across a whole change.
    pub async fn changing(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.changing.lock().await
    }

    /// The session the user picked as the target, while one is picked.
    #[must_use]
    pub fn target(&self) -> Option<Target> {
        self.target.lock().clone()
    }

    /// Pick `target` as the session dictations go to, or none.
    pub fn set_target(&self, target: Option<Target>) {
        *self.target.lock() = target;
        self.sessions.changed.notify_one();
    }

    /// Clear the target when `gone` says its session is gone. Whether it
    /// did.
    pub fn clear_target_if(&self, gone: impl FnOnce(&Target) -> bool) -> bool {
        let mut target = self.target.lock();
        let cleared = target.as_ref().is_some_and(gone);
        if cleared {
            *target = None;
        }
        drop(target);
        if cleared {
            self.sessions.changed.notify_one();
        }
        cleared
    }

    /// A shortcut dictation records for `who`, until the guard is dropped.
    pub fn dictating_for(&self, who: sessions::Who) -> Dictating<'_> {
        *self.dictating.lock() = Some(who);
        self.sessions.changed.notify_one();
        Dictating(self)
    }

    /// The session a shortcut dictation records for, while it records.
    #[must_use]
    pub fn dictating(&self) -> Option<sessions::Who> {
        self.dictating.lock().clone()
    }
}

/// The program an assistant runs as.
#[must_use]
pub fn program_name(id: AssistantId) -> &'static str {
    match id {
        AssistantId::ClaudeCode => "claude",
        AssistantId::Codex => "codex",
        AssistantId::OpenCode => "opencode",
        AssistantId::Antigravity => "agy",
    }
}

/// Directories under the home directory that assistants are installed in and
/// that a service's `PATH` usually lacks: their own installers', npm's, Bun's,
/// pnpm's and Volta's.
const HOME_BIN_DIRS: [&str; 6] = [
    ".local/bin",
    ".npm-global/bin",
    ".bun/bin",
    ".claude/local",
    ".local/share/pnpm",
    ".volta/bin",
];

/// The same, outside the home directory: Homebrew's, and the usual local
/// prefix.
#[cfg(unix)]
const SYSTEM_BIN_DIRS: [&str; 3] = [
    "/home/linuxbrew/.linuxbrew/bin",
    "/opt/homebrew/bin",
    "/usr/local/bin",
];

/// Where the daemon looks for an assistant's program: `PATH`, then the
/// directories assistants are installed in.
fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map_or_else(Vec::new, |path| std::env::split_paths(&path).collect());
    if let Some(home) = dirs::home_dir() {
        dirs.extend(HOME_BIN_DIRS.iter().map(|dir| home.join(dir)));
        dirs.extend(node_version_dirs(&home));
    }
    #[cfg(unix)]
    dirs.extend(SYSTEM_BIN_DIRS.iter().map(PathBuf::from));
    #[cfg(windows)]
    dirs.extend(windows_bin_dirs());
    dirs
}

/// Windows: where assistants' installers and Node's package managers put
/// their programs, which the daemon's `PATH` may lack: npm's global folder
/// (`%APPDATA%\npm`, its `.cmd` shims), `WinGet`'s links, Scoop's shims, pnpm's
/// and Volta's, and the per-user `Programs` folders `OpenCode` and Antigravity
/// install in. Claude Code's installer uses `%USERPROFILE%\.local\bin`, which
/// [`HOME_BIN_DIRS`] has.
#[cfg(windows)]
fn windows_bin_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(roaming) = dirs::data_dir() {
        dirs.push(roaming.join("npm"));
    }
    if let Some(local) = dirs::data_local_dir() {
        dirs.extend([
            local.join("Microsoft").join("WinGet").join("Links"),
            local.join("pnpm"),
            local.join("Volta").join("bin"),
            local.join("Programs").join("Antigravity").join("bin"),
            local.join("Programs").join("opencode"),
        ]);
    }
    if let Some(home) = dirs::home_dir() {
        dirs.extend([
            home.join("scoop").join("shims"),
            home.join(".opencode").join("bin"),
        ]);
    }
    dirs
}

/// The file names `name` may have in a folder: itself on Unix; on Windows
/// with each extension in `PATHEXT` that starts a program directly, which
/// is how npm's `claude.cmd` shim is found beside the `claude` shell script
/// it also writes (which Windows cannot run).
fn program_files(name: &str) -> Vec<String> {
    #[cfg(unix)]
    return vec![name.to_string()];
    #[cfg(windows)]
    {
        let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        pathext
            .split(';')
            .map(str::to_ascii_lowercase)
            .filter(|ext| matches!(ext.as_str(), ".com" | ".exe" | ".bat" | ".cmd"))
            .map(|ext| format!("{name}{ext}"))
            .collect()
    }
}

/// The directories a Node version manager under `home` puts the programs
/// npm installs in, which a service's `PATH` never has: asdf's and mise's
/// shims, fnm's default version, and each of nvm's versions, the newest
/// first.
fn node_version_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![
        home.join(".asdf/shims"),
        home.join(".local/share/mise/shims"),
        home.join(".local/share/fnm/aliases/default/bin"),
        home.join(".fnm/aliases/default/bin"),
    ];
    let mut nvm: Vec<(Vec<u64>, PathBuf)> = std::fs::read_dir(home.join(".nvm/versions/node"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let version = name
                .trim_start_matches('v')
                .split('.')
                .map(|part| part.parse().unwrap_or(0))
                .collect();
            (version, entry.path().join("bin"))
        })
        .collect();
    nvm.sort_by(|a, b| b.0.cmp(&a.0));
    dirs.extend(nvm.into_iter().map(|(_, dir)| dir));
    dirs
}

/// The assistant's program, if the daemon finds it.
#[must_use]
pub fn find_program(id: AssistantId) -> Option<PathBuf> {
    let names = program_files(program_name(id));
    search_dirs()
        .into_iter()
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|path| is_executable(path))
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Claude Code's own directory: `$CLAUDE_CONFIG_DIR`, or `~/.claude`.
pub(crate) fn claude_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".claude")))
}

/// The directory the assistant keeps its config in, which is there once it
/// has run.
fn config_dir(id: AssistantId) -> Option<PathBuf> {
    match id {
        AssistantId::ClaudeCode => claude_dir(),
        AssistantId::Codex => configs::codex_home(),
        AssistantId::OpenCode => configs::opencode_dir(),
        // Its own: `~/.gemini` is the Gemini CLI's too, and the config's
        // folder the Antigravity App's.
        AssistantId::Antigravity => {
            dirs::home_dir().map(|home| home.join(".gemini/antigravity-cli"))
        }
    }
}

/// Whether the daemon finds the assistant on this computer: its program, or
/// its config. Claude Code only by its program, which connecting it runs:
/// found by its config alone, every connect would fail.
#[must_use]
pub fn is_found(id: AssistantId) -> bool {
    find_program(id).is_some()
        || (id != AssistantId::ClaudeCode && config_dir(id).is_some_and(|dir| dir.is_dir()))
}

/// Whether Claude Code's settings, `text`, have Super Voice's plugin
/// installed. Claude Code lists every plugin installed in a scope under
/// `enabledPlugins` in that scope's settings, with whether it is on.
fn claude_has_plugin(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text).is_ok_and(|settings| {
        settings
            .get("enabledPlugins")
            .and_then(|plugins| plugins.get(CLAUDE_PLUGIN))
            .is_some()
    })
}

/// Whether the assistant's config has Super Voice in it: Claude Code's user
/// settings the plugin, the others their entry.
#[must_use]
pub fn has_entry(id: AssistantId) -> bool {
    let has: fn(&str) -> bool = match id {
        AssistantId::ClaudeCode => claude_has_plugin,
        AssistantId::Codex => configs::codex_has_super_voice,
        AssistantId::OpenCode => configs::opencode_has_super_voice,
        AssistantId::Antigravity => configs::antigravity_has_super_voice,
    };
    config_file(id)
        .ok()
        .and_then(|file| configs::read(&file).ok())
        .is_some_and(|text| has(&text))
}

/// Where assistant `id` stands, given whether the daemon holds a key for it.
/// Connected takes both the key and the entry: either alone does nothing.
#[must_use]
pub fn state(id: AssistantId, has_key: bool) -> AssistantState {
    if has_key && has_entry(id) {
        AssistantState::Connected
    } else if is_found(id) {
        AssistantState::Found
    } else {
        AssistantState::NotFound
    }
}

/// Write Super Voice into the config of `id`, one of the assistants with a
/// config file: the server at `url`, with `key`. The key is in the file
/// itself, so only its owner may read it.
///
/// # Errors
///
/// [`Error::Config`] when the file cannot be read, parsed or written.
pub fn write_entry(id: AssistantId, url: &str, key: &str) -> Result<(), Error> {
    let changed = match id {
        AssistantId::ClaudeCode => return Ok(()),
        AssistantId::Codex => configs::update_holding_key(&config_file(id)?, |text| {
            configs::codex_with_super_voice(text, url, key)
        }),
        AssistantId::OpenCode => configs::update_holding_key(&config_file(id)?, |text| {
            configs::opencode_with_super_voice(text, url, key)
        }),
        AssistantId::Antigravity => configs::update_holding_key(&config_file(id)?, |text| {
            configs::antigravity_with_super_voice(text, url, key)
        }),
    };
    match changed {
        Ok(true) => info!("Wrote Super Voice into {}'s config", id.display_name()),
        Ok(false) => info!("{}'s config already had Super Voice", id.display_name()),
        Err(e) => return Err(Error::Config(e.to_string())),
    }
    Ok(())
}

/// Take Super Voice out of the config of `id`, one of the assistants with a
/// config file. One without it is left as it is.
///
/// # Errors
///
/// [`Error::Config`] when the file cannot be read, parsed or written.
pub fn remove_entry(id: AssistantId) -> Result<(), Error> {
    let without: fn(&str) -> Result<String, configs::Error> = match id {
        AssistantId::ClaudeCode => return Ok(()),
        AssistantId::Codex => configs::codex_without_super_voice,
        AssistantId::OpenCode => configs::opencode_without_super_voice,
        AssistantId::Antigravity => configs::antigravity_without_super_voice,
    };
    match configs::update(&config_file(id)?, without) {
        Ok(true) => info!("Took Super Voice out of {}'s config", id.display_name()),
        Ok(false) => {}
        Err(e) => return Err(Error::Config(e.to_string())),
    }
    Ok(())
}

/// The config file of `id`: for Claude Code, its user settings, which list
/// the plugin.
fn config_file(id: AssistantId) -> Result<PathBuf, Error> {
    let file = match id {
        AssistantId::ClaudeCode => claude_dir().map(|dir| dir.join("settings.json")),
        AssistantId::Codex => configs::codex_file(),
        AssistantId::OpenCode => configs::opencode_file(),
        AssistantId::Antigravity => configs::antigravity_file(),
    };
    file.ok_or_else(|| Error::Config("there is no home directory".to_string()))
}

/// The marketplace [`CLAUDE_MARKETPLACE_VAR`] names, `set`, unless it is
/// missing or blank: then Claude Code's plugin comes from the daemon's own.
fn claude_marketplace_override(set: Option<String>) -> Option<String> {
    set.map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// The marketplace the daemon's environment names for Claude Code's plugin,
/// in place of its own.
#[must_use]
pub fn claude_marketplace_from_env() -> Option<String> {
    claude_marketplace_override(std::env::var(SUPER_VOICE.env(CLAUDE_MARKETPLACE_VAR)).ok())
}

/// Install Super Voice's plugin in assistant `id`, set to reach Super Voice
/// at `address`; Claude Code's with `key`, which the others have in their
/// configs. `program` is the assistant's own, when the daemon found it:
/// Claude Code's, Codex's and agy's plugins are installed with it, so one of
/// those found only by its config gets no plugin, and Claude Code, whose
/// plugin is its entry, is not found.
///
/// # Errors
///
/// [`Error::NotFound`] for Claude Code without its program, and
/// [`Error::Plugin`] when the files cannot be written, or a command fails or
/// runs too long.
pub async fn install_plugin(
    id: AssistantId,
    program: Option<&Path>,
    address: &str,
    key: &str,
) -> Result<(), Error> {
    match (id, program) {
        (AssistantId::ClaudeCode, Some(claude)) => {
            install_claude_plugin(claude, address, key).await
        }
        (AssistantId::ClaudeCode, None) => Err(Error::NotFound),
        (AssistantId::Codex, Some(codex)) => install_codex_plugin(codex).await,
        (AssistantId::OpenCode, _) => install_opencode_plugin().await,
        (AssistantId::Antigravity, Some(agy)) => install_antigravity_plugin(agy).await,
        (AssistantId::Codex | AssistantId::Antigravity, None) => Ok(()),
    }
}

/// Uninstall Super Voice's plugin from assistant `id`, with `program`, its
/// own, when the daemon found it. Without it there is no plugin to
/// uninstall, but for `OpenCode`'s, which is only files.
///
/// # Errors
///
/// [`Error::Plugin`] when a command fails or runs too long, or `OpenCode`'s
/// plugin cannot be deleted.
pub async fn uninstall_plugin(id: AssistantId, program: Option<&Path>) -> Result<(), Error> {
    match (id, program) {
        (AssistantId::ClaudeCode, Some(claude)) => uninstall_claude_plugin(claude).await,
        (AssistantId::Codex, Some(codex)) => uninstall_codex_plugin(codex).await,
        (AssistantId::OpenCode, _) => uninstall_opencode_plugin().await,
        (AssistantId::Antigravity, Some(agy)) => uninstall_antigravity_plugin(agy).await,
        (_, None) => Ok(()),
    }
}

/// Install Super Voice's plugin in Claude Code, with `claude`, the program
/// found, and set its options: `address`, where it reaches Super Voice, and
/// `key`, a secret one Claude Code keeps with its credentials. They go in on
/// stdin, so the key is never on a command line.
///
/// The plugin comes from the daemon's own marketplace, written first with
/// this release's plugin ([`claude_code`]), or from the one
/// [`CLAUDE_MARKETPLACE_VAR`] names. A plugin installed before from another
/// marketplace by the same name is moved to this one:
///
/// 1. The marketplace on GitHub that Super Voice's plugin came from before,
///    when no other plugin came from it, is removed, which uninstalls the
///    plugin.
/// 2. The marketplace is added, which points the name at it when it was
///    another.
/// 3. A plugin still read from elsewhere is uninstalled, then installed from
///    it.
///
/// Either step already done is fine, and the options are set all the same:
/// an uninstall may take them with it.
///
/// # Errors
///
/// [`Error::Plugin`] when the files cannot be written, or a command fails or
/// runs too long.
async fn install_claude_plugin(claude: &Path, address: &str, key: &str) -> Result<(), Error> {
    let source = if let Some(source) = claude_marketplace_from_env() {
        info!(
            "Installing Claude Code's plugin from {source}, as {} says",
            SUPER_VOICE.env(CLAUDE_MARKETPLACE_VAR)
        );
        source
    } else {
        let dir = claude_code::marketplace_dir();
        let files = claude_code::marketplace_files();
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(place, text)| (place.as_str(), text.as_str()))
            .collect();
        write_plugin(&dir, &files, "Claude Code's plugin").await?;
        dir.to_string_lossy().into_owned()
    };
    let folder = Path::new(&source).is_dir().then(|| PathBuf::from(&source));
    let marketplaces = run_reading(
        claude,
        &["plugin", "marketplace", "list", "--json"],
        LIST_COMMAND_TIMEOUT,
    )
    .await
    .unwrap_or_default();
    let existing = claude_code::super_voice_marketplace(&marketplaces);
    let is_ours = match (&existing, &folder) {
        (Some(claude_code::Source::Directory(path)), Some(folder)) => {
            claude_code::is_inside(path, folder) && claude_code::is_inside(folder, path)
        }
        (Some(claude_code::Source::GitHub(repo)), None) => *repo == source,
        _ => false,
    };
    if !is_ours
        && existing
            == Some(claude_code::Source::GitHub(
                claude_code::GITHUB_MARKETPLACE.into(),
            ))
    {
        let plugins = run_reading(claude, &["plugin", "list", "--json"], LIST_COMMAND_TIMEOUT)
            .await
            .unwrap_or_default();
        if claude_code::only_plugin_from_marketplace(&plugins, CLAUDE_PLUGIN) {
            info!("Moving Claude Code's plugin from GitHub to Super Voice's own copy");
            run_plugin_command(
                claude,
                &[
                    "plugin",
                    "marketplace",
                    "remove",
                    claude_code::MARKETPLACE_NAME,
                ],
                &["not found", "no marketplace"],
            )
            .await?;
        }
    }
    run_plugin_command(
        claude,
        &["plugin", "marketplace", "add", &source, "--scope", "user"],
        &["already"],
    )
    .await?;
    // A plugin installed from another marketplace is that one's copy.
    if let Some(folder) = &folder {
        let plugins = run_reading(claude, &["plugin", "list", "--json"], LIST_COMMAND_TIMEOUT)
            .await
            .unwrap_or_default();
        let elsewhere = claude_code::listed_plugin(&plugins, CLAUDE_PLUGIN).is_some_and(|p| {
            !p.read_from_folder
                .is_some_and(|read| claude_code::is_inside(&read, folder))
        });
        if elsewhere {
            run_plugin_command(
                claude,
                &["plugin", "uninstall", CLAUDE_PLUGIN, "--scope", "user"],
                &["not installed", "not found"],
            )
            .await?;
        }
    }
    run_plugin_command(
        claude,
        &["plugin", "install", CLAUDE_PLUGIN, "--scope", "user"],
        &["already"],
    )
    .await?;
    let options = serde_json::json!({ "address": address, "key": key }).to_string();
    run_command(
        claude,
        &["plugin", "configure", CLAUDE_PLUGIN, "--values-stdin"],
        Some(&options),
        &[],
        PLUGIN_COMMAND_TIMEOUT,
    )
    .await
    .map(drop)
}

/// Uninstall Super Voice's plugin from Claude Code, for the user. Not
/// installed is fine. The marketplace stays: the user may use it for more.
///
/// # Errors
///
/// [`Error::Plugin`] when the command fails or runs too long.
async fn uninstall_claude_plugin(claude: &Path) -> Result<(), Error> {
    run_plugin_command(
        claude,
        &["plugin", "uninstall", CLAUDE_PLUGIN, "--scope", "user"],
        &["not installed", "not found"],
    )
    .await
}

/// Where `OpenCode` finds Super Voice's plugin: `plugins/super-voice` in its
/// global config folder, which it loads plugins from by itself.
pub(crate) fn opencode_plugin_dir() -> Option<PathBuf> {
    configs::opencode_dir().map(|dir| dir.join("plugins").join("super-voice"))
}

/// The version file beside `OpenCode`'s plugin, `{"version": …}`.
fn opencode_version_file(version: &str) -> String {
    serde_json::to_string_pretty(&serde_json::json!({ "version": version }))
        .map_or_else(|_| String::new(), |text| text + "\n")
}

/// The version of `OpenCode`'s plugin, as the file beside it says. `None`
/// when there is no plugin, or no file: one written before the daemon wrote
/// it.
#[must_use]
pub fn opencode_plugin_version() -> Option<String> {
    let text = std::fs::read_to_string(opencode_plugin_dir()?.join(OPENCODE_VERSION_FILE)).ok()?;
    let file: serde_json::Value = serde_json::from_str(&text).ok()?;
    file["version"].as_str().map(str::to_string)
}

/// Install Super Voice's plugin in `OpenCode`: write its files to its
/// plugin folder ([`opencode_plugin_dir`]), which `OpenCode` loads, and
/// reloads when they change, with the version file beside them. The plugin
/// reaches Super Voice with the address and key in `OpenCode`'s own entry.
///
/// # Errors
///
/// [`Error::Plugin`] when the files cannot be written.
async fn install_opencode_plugin() -> Result<(), Error> {
    let dir = opencode_plugin_dir()
        .ok_or_else(|| Error::Plugin("no home folder for OpenCode's plugin".to_string()))?;
    let version = opencode_version_file(PLUGIN_VERSION);
    let files: Vec<(&str, &str)> = OPENCODE_PLUGIN_FILES
        .iter()
        .copied()
        .chain([(OPENCODE_VERSION_FILE, version.as_str())])
        .collect();
    write_plugin(&dir, &files, "OpenCode's plugin").await?;
    info!("Wrote Super Voice's plugin into {}", dir.display());
    Ok(())
}

/// Delete Super Voice's plugin from `OpenCode`'s plugin folder. Not there is
/// fine.
///
/// # Errors
///
/// [`Error::Plugin`] when the folder is there and cannot be deleted.
async fn uninstall_opencode_plugin() -> Result<(), Error> {
    let Some(dir) = opencode_plugin_dir() else {
        return Ok(());
    };
    remove_plugin_dir(&dir)
        .await
        .map_err(|e| Error::Plugin(format!("could not delete OpenCode's plugin: {e}")))?;
    info!("Deleted Super Voice's plugin from {}", dir.display());
    Ok(())
}

/// Where Super Voice writes its plugin for the Antigravity CLI, which `agy
/// plugin install` copies from.
pub(crate) fn antigravity_plugin_dir() -> PathBuf {
    super_voice_shared::paths::data_dir()
        .join("assistants")
        .join("antigravity")
        .join(ANTIGRAVITY_PLUGIN)
}

/// Install Super Voice's plugin in the Antigravity CLI, with `agy`, the
/// program found: write it ([`antigravity_plugin_dir`]), its hooks running
/// this daemon's `voice`, and install it, which replaces an older copy.
///
/// # Errors
///
/// [`Error::Plugin`] when the files cannot be written, or the command fails
/// or runs too long.
async fn install_antigravity_plugin(agy: &Path) -> Result<(), Error> {
    let dir = antigravity_plugin_dir();
    let voice = configs::shell_quote(&crate::shortcuts::voice_program());
    let version = configs::shell_quote(PLUGIN_VERSION);
    let fills = [
        ("{voice}", voice.as_str()),
        ("{plugin_version}", version.as_str()),
    ];
    let written: Vec<(&str, String)> = ANTIGRAVITY_PLUGIN_FILES
        .iter()
        .map(|(name, text)| (*name, filled(text, &fills)))
        .collect();
    let written: Vec<(&str, &str)> = written
        .iter()
        .map(|(name, text)| (*name, text.as_str()))
        .collect();
    write_plugin(&dir, &written, "the Antigravity CLI's plugin").await?;
    let source = dir.to_string_lossy();
    run_plugin_command(agy, &["plugin", "install", &source], &[]).await
}

/// Uninstall Super Voice's plugin from the Antigravity CLI, and delete the
/// copy it was installed from. Not installed is fine.
///
/// # Errors
///
/// [`Error::Plugin`] when the command fails or runs too long.
async fn uninstall_antigravity_plugin(agy: &Path) -> Result<(), Error> {
    run_plugin_command(
        agy,
        &["plugin", "uninstall", ANTIGRAVITY_PLUGIN],
        &["not installed", "not found"],
    )
    .await?;
    // The copy it was installed from; what is left of it does no harm.
    let _ = remove_plugin_dir(&antigravity_plugin_dir()).await;
    Ok(())
}

/// Where Super Voice keeps its plugin for Codex, as a marketplace.
pub(crate) fn codex_marketplace_dir() -> PathBuf {
    super_voice_shared::paths::data_dir()
        .join("assistants")
        .join("codex")
}

/// Write `files`, each by its place under `dir`, into `dir`. A plugin
/// manifest's `version` becomes Super Voice's own, so an assistant that keeps
/// a plugin per version takes this release's.
fn write_plugin_files(dir: &Path, files: &[(&str, &str)]) -> std::io::Result<()> {
    for (place, text) in files {
        let path = dir.join(place);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = if place.ends_with("plugin.json") {
            with_version(text, PLUGIN_VERSION)
        } else if place.ends_with("hooks.json") {
            filled(text, &[("{plugin_version}", PLUGIN_VERSION)])
        } else {
            (*text).to_string()
        };
        std::fs::write(&path, text)?;
    }
    Ok(())
}

/// Write `files` into `dir`, as [`write_plugin_files`] does, on a thread
/// that may block. `what` names the plugin in the error.
async fn write_plugin(dir: &Path, files: &[(&str, &str)], what: &str) -> Result<(), Error> {
    let dir = dir.to_path_buf();
    let files: Vec<(String, String)> = files
        .iter()
        .map(|(place, text)| ((*place).to_string(), (*text).to_string()))
        .collect();
    tokio::task::spawn_blocking(move || {
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(place, text)| (place.as_str(), text.as_str()))
            .collect();
        write_plugin_files(&dir, &files)
    })
    .await
    .map_err(|e| Error::Plugin(e.to_string()))?
    .map_err(|e| Error::Plugin(format!("could not write {what}: {e}")))
}

/// Delete `dir`, a plugin's folder, on a thread that may block. Not there is
/// fine.
async fn remove_plugin_dir(dir: &Path) -> std::io::Result<()> {
    let dir = dir.to_path_buf();
    match tokio::task::spawn_blocking(move || std::fs::remove_dir_all(dir)).await {
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(removed) => removed,
        Err(e) => Err(std::io::Error::other(e)),
    }
}

/// A plugin file, `text`, with each placeholder of `fills`, like `{voice}`,
/// made its value in each of its JSON strings: in the parsed JSON, so a path
/// with a quote or a backslash in it stays JSON. A file that is not JSON is
/// left as it is.
fn filled(text: &str, fills: &[(&str, &str)]) -> String {
    fn fill(value: &mut serde_json::Value, fills: &[(&str, &str)]) {
        match value {
            serde_json::Value::String(text) => {
                for (placeholder, with) in fills {
                    *text = text.replace(placeholder, with);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    fill(item, fills);
                }
            }
            serde_json::Value::Object(fields) => {
                for field in fields.values_mut() {
                    fill(field, fills);
                }
            }
            _ => {}
        }
    }
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(mut json) => {
            fill(&mut json, fills);
            serde_json::to_string_pretty(&json).map_or_else(|_| text.to_string(), |t| t + "\n")
        }
        Err(_) => text.to_string(),
    }
}

/// A plugin manifest, `text`, with `version`.
fn with_version(text: &str, version: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(mut manifest) => {
            manifest["version"] = version.into();
            serde_json::to_string_pretty(&manifest).map_or_else(|_| text.to_string(), |t| t + "\n")
        }
        Err(_) => text.to_string(),
    }
}

/// Install Super Voice's plugin in Codex, with `codex`, the program found:
/// write its marketplace ([`codex_marketplace_dir`]), add it, and install the
/// plugin from it. Codex runs the plugin's hooks once the user trusts them,
/// in its `/hooks`.
///
/// # Errors
///
/// [`Error::Plugin`] when the files cannot be written, or a command fails or
/// runs too long.
async fn install_codex_plugin(codex: &Path) -> Result<(), Error> {
    let dir = codex_marketplace_dir();
    write_plugin(&dir, &CODEX_MARKETPLACE_FILES, "Codex's plugin").await?;
    let source = dir.to_string_lossy();
    run_plugin_command(
        codex,
        &["plugin", "marketplace", "add", &source],
        &["already"],
    )
    .await?;
    // A plugin already there may be an older release's: it is put in again.
    run_plugin_command(
        codex,
        &["plugin", "remove", CODEX_PLUGIN],
        &["not installed", "not found", "no plugin"],
    )
    .await?;
    run_plugin_command(codex, &["plugin", "add", CODEX_PLUGIN], &["already"]).await
}

/// Uninstall Super Voice's plugin from Codex, take its marketplace out, and
/// delete the marketplace's files. Not installed is fine.
///
/// # Errors
///
/// [`Error::Plugin`] when a command fails or runs too long.
async fn uninstall_codex_plugin(codex: &Path) -> Result<(), Error> {
    run_plugin_command(
        codex,
        &["plugin", "remove", CODEX_PLUGIN],
        &["not installed", "not found", "no plugin"],
    )
    .await?;
    run_plugin_command(
        codex,
        &["plugin", "marketplace", "remove", CODEX_MARKETPLACE],
        &["not found", "no marketplace", "not configured"],
    )
    .await?;
    // The marketplace's files; what is left of them does no harm.
    let _ = remove_plugin_dir(&codex_marketplace_dir()).await;
    Ok(())
}

/// Run an assistant's `program` with `args`. A command that fails saying one
/// of `fine` (in any case) has nothing left to do, and counts as done.
async fn run_plugin_command(program: &Path, args: &[&str], fine: &[&str]) -> Result<(), Error> {
    run_command(program, args, None, fine, PLUGIN_COMMAND_TIMEOUT)
        .await
        .map(drop)
}

/// Run an assistant's `program` with `args`, which only reads, for what it
/// prints, given `timeout`.
///
/// # Errors
///
/// [`Error::Plugin`] when it fails or runs too long.
pub(crate) async fn run_reading(
    program: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<String, Error> {
    run_command(program, args, None, &[], timeout).await
}

/// [`run_plugin_command`], writing `input` to the command's stdin when there
/// is some, which is never logged, and answering what it printed.
async fn run_command(
    program: &Path,
    args: &[&str],
    input: Option<&str>,
    fine: &[&str],
    timeout: Duration,
) -> Result<String, Error> {
    let name = program
        .file_name()
        .map_or_else(|| program.to_string_lossy(), |name| name.to_string_lossy());
    let shown = format!("{name} {}", args.join(" "));
    info!("Running {shown}");
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .stdin(if input.is_some() {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::null()
        })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    crate::console::no_window(&mut command);
    // A program installed with npm runs `node` through `env`, and a service's
    // `PATH` may not reach it.
    if let Some(path) = child_path(program) {
        command.env("PATH", path);
    }
    let run = async {
        let mut child = command.spawn()?;
        if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
            use tokio::io::AsyncWriteExt as _;
            stdin.write_all(input.as_bytes()).await?;
            // Closed, so the command sees the end of its input.
            drop(stdin);
        }
        child.wait_with_output().await
    };
    let output = match tokio::time::timeout(timeout, run).await {
        Ok(Ok(output)) => output,
        Ok(Err(e)) => return Err(Error::Plugin(format!("could not run {shown}: {e}"))),
        Err(_) => {
            return Err(Error::Plugin(format!(
                "{shown} ran for more than {} seconds",
                timeout.as_secs()
            )));
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if output.status.success() {
        return Ok(stdout);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let said = format!("{} {}", stderr.trim(), stdout.trim()).to_lowercase();
    if fine.iter().any(|phrase| said.contains(phrase)) {
        info!("{shown}: nothing to do ({})", said.trim());
        return Ok(stdout);
    }
    let detail = if stderr.trim().is_empty() {
        stdout.trim()
    } else {
        stderr.trim()
    };
    warn!("{shown} failed ({}): {detail}", output.status);
    Err(Error::Plugin(format!(
        "{shown} failed ({}): {detail}",
        output.status
    )))
}

/// `PATH` for a child of `program`: its own directory, the daemon's `PATH`,
/// and the directories assistants are installed in.
fn child_path(program: &Path) -> Option<OsString> {
    let own = program.parent().map(Path::to_path_buf);
    std::env::join_paths(own.into_iter().chain(search_dirs())).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_code_lists_the_plugin_whether_or_not_it_is_on() {
        assert!(claude_has_plugin(
            r#"{"enabledPlugins": {"super-voice@super-voice": true}}"#
        ));
        assert!(claude_has_plugin(
            r#"{"enabledPlugins": {"super-voice@super-voice": false}}"#
        ));
        assert!(!claude_has_plugin(
            r#"{"enabledPlugins": {"super-voice@elsewhere": true}}"#
        ));
        assert!(!claude_has_plugin(r#"{"theme": "dark"}"#));
        assert!(!claude_has_plugin(""));
        assert!(!claude_has_plugin("{not json"));
    }

    /// The Node version managers' directories are searched, nvm's newest
    /// version first, numbers compared as numbers.
    #[test]
    fn node_version_managers_are_searched() {
        let home = tempfile::tempdir().expect("home");
        for version in ["v9.11.2", "v20.11.1", "v20.9.0"] {
            std::fs::create_dir_all(
                home.path()
                    .join(".nvm/versions/node")
                    .join(version)
                    .join("bin"),
            )
            .expect("nvm version");
        }
        let dirs = node_version_dirs(home.path());
        let nvm: Vec<_> = dirs
            .iter()
            .filter_map(|dir| {
                dir.strip_prefix(home.path().join(".nvm/versions/node"))
                    .ok()
            })
            .map(Path::to_path_buf)
            .collect();
        let newest_first = ["v20.11.1", "v20.9.0", "v9.11.2"].map(|v| Path::new(v).join("bin"));
        assert_eq!(nvm, newest_first);
        assert!(dirs.contains(&home.path().join(".asdf/shims")));
        assert!(dirs.contains(&home.path().join(".local/share/mise/shims")));
    }

    #[test]
    fn each_assistant_has_its_own_program() {
        let names: Vec<&str> = AssistantId::ALL
            .iter()
            .map(|id| program_name(*id))
            .collect();
        assert_eq!(names, ["claude", "codex", "opencode", "agy"]);
    }

    /// A plugin's files are written with Super Voice's own version in its
    /// manifest, so an assistant that keeps one per version takes the new
    /// release's.
    #[test]
    fn plugin_files_carry_this_release() {
        let dir = tempfile::tempdir().unwrap();
        write_plugin_files(dir.path(), &CODEX_MARKETPLACE_FILES).unwrap();
        let manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(
                dir.path()
                    .join("plugins/super-voice/.codex-plugin/plugin.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(manifest["hooks"], "./hooks/hooks.json");
        let hooks: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("plugins/super-voice/hooks/hooks.json"))
                .unwrap(),
        )
        .unwrap();
        for event in [
            "SessionStart",
            "UserPromptSubmit",
            "Stop",
            "PermissionRequest",
        ] {
            let hook = &hooks["hooks"][event][0]["hooks"][0];
            assert_eq!(hook["type"], "mcp_tool", "{event}");
            assert_eq!(hook["server"], "super-voice", "{event}");
            assert_eq!(hook["input"]["hook"], "codex", "{event}");
            assert_eq!(
                hook["input"]["session"]["plugin_version"],
                env!("CARGO_PKG_VERSION"),
                "each hook says which plugin it is: {event}"
            );
        }
        assert_eq!(with_version("not json", "1.0.0"), "not json");
    }

    /// OpenCode's plugin has its server and TUI parts, and every file they
    /// import.
    #[test]
    fn opencode_plugin_has_every_part() {
        let names: Vec<&str> = OPENCODE_PLUGIN_FILES
            .iter()
            .map(|(name, _)| *name)
            .collect();
        for (name, text) in OPENCODE_PLUGIN_FILES {
            assert!(!text.is_empty(), "{name}");
            for import in [
                "./mcp",
                "./rpc",
                "./terms",
                "./voice",
                "./focus",
                "./dictation",
                "./autosend",
                "./events",
            ] {
                if text.contains(&format!("from '{import}'")) {
                    let file = import.trim_start_matches("./");
                    assert!(
                        names.iter().any(|name| name.starts_with(file)),
                        "{name} imports {import}"
                    );
                }
            }
        }
        assert!(OPENCODE_PLUGIN_FILES[0].1.contains("Plugin.define"));
        assert!(OPENCODE_PLUGIN_FILES[1].1.contains("session.composer.top"));
        let version: serde_json::Value =
            serde_json::from_str(&opencode_version_file("0.3.1")).expect("JSON");
        assert_eq!(version, serde_json::json!({ "version": "0.3.1" }));
        assert!(
            OPENCODE_PLUGIN_FILES
                .iter()
                .any(|(_, text)| text.contains(OPENCODE_VERSION_FILE)),
            "the plugin reads its version from the file"
        );
    }

    /// Claude Code's plugin is written as a marketplace, its manifest with
    /// this release's version.
    #[test]
    fn claude_code_s_plugin_carries_this_release() {
        let dir = tempfile::tempdir().unwrap();
        let files = claude_code::marketplace_files();
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(place, text)| (place.as_str(), text.as_str()))
            .collect();
        write_plugin_files(dir.path(), &files).unwrap();
        assert_eq!(
            claude_code::written_version(dir.path()).as_deref(),
            Some(PLUGIN_VERSION)
        );
        let catalog: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join(".claude-plugin/marketplace.json")).unwrap(),
        )
        .unwrap();
        assert!(catalog["plugins"][0].get("version").is_none());
    }

    /// The Antigravity CLI's plugin runs `voice assistant-hook` for each of
    /// its hooks, the command filled in when it is written.
    #[test]
    fn antigravity_hooks_run_voice() {
        let hooks: serde_json::Value = serde_json::from_str(ANTIGRAVITY_PLUGIN_FILES[1].1).unwrap();
        let group = &hooks["super-voice"];
        let commands = [
            &group["SessionStart"][0]["command"],
            &group["PreInvocation"][0]["command"],
            &group["PreToolUse"][0]["hooks"][0]["command"],
            &group["PostInvocation"][0]["command"],
        ];
        for (command, event) in commands.iter().zip([
            "session-start",
            "pre-invocation",
            "pre-tool-use",
            "post-invocation",
        ]) {
            assert_eq!(
                command.as_str(),
                Some(
                    format!(
                        "{{voice}} assistant-hook antigravity {event} \
                         --plugin-version {{plugin_version}}"
                    )
                    .as_str()
                )
            );
        }
        let manifest: serde_json::Value =
            serde_json::from_str(ANTIGRAVITY_PLUGIN_FILES[0].1).unwrap();
        assert_eq!(manifest["name"], ANTIGRAVITY_PLUGIN);

        // A `voice` whose path holds a quote and a backslash: the hooks stay
        // JSON, and each command is the quoted path.
        let voice = configs::shell_quote(r#"/home/o'neil/a "b"\c/voice"#);
        let fills = [("{voice}", voice.as_str()), ("{plugin_version}", "'0.3.1'")];
        let hooks: serde_json::Value =
            serde_json::from_str(&filled(ANTIGRAVITY_PLUGIN_FILES[1].1, &fills))
                .expect("the hooks are still JSON");
        assert_eq!(
            hooks["super-voice"]["PostInvocation"][0]["command"],
            format!("{voice} assistant-hook antigravity post-invocation --plugin-version '0.3.1'")
        );
        let skill = ANTIGRAVITY_PLUGIN_FILES[2].1;
        assert_eq!(filled(skill, &fills), skill, "not JSON, left as it is");
    }

    #[test]
    fn the_plugin_comes_from_the_daemon_unless_the_variable_names_elsewhere() {
        assert_eq!(claude_marketplace_override(None), None);
        assert_eq!(claude_marketplace_override(Some(String::new())), None);
        assert_eq!(claude_marketplace_override(Some("  ".into())), None);
        assert_eq!(
            claude_marketplace_override(Some("/home/me/super-voice".into())).as_deref(),
            Some("/home/me/super-voice")
        );
        assert_eq!(
            SUPER_VOICE.env(CLAUDE_MARKETPLACE_VAR),
            "SUPER_VOICE_CLAUDE_MARKETPLACE"
        );
    }

    #[test]
    fn a_child_reaches_its_own_directory_first() {
        let path = child_path(Path::new("/opt/tools/bin/claude")).expect("joins");
        let first = std::env::split_paths(&path).next();
        assert_eq!(first, Some(PathBuf::from("/opt/tools/bin")));
    }

    /// A key grants only scopes the daemon knows.
    #[test]
    fn keys_grant_only_speaking_and_hearing() {
        for scope in KEY_SCOPES {
            assert!(
                super_voice_shared::daemon::scopes::is_known_scope(scope),
                "{scope}"
            );
        }
    }
}
