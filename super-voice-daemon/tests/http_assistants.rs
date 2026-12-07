// SPDX-License-Identifier: GPL-3.0-only
//! `/v1/assistants` end to end: a real daemon, in a home of its own,
//! connecting assistants by writing their configs under that home, and
//! running a fake `claude` that only notes what it was asked.
//!
//! Every assistant's config is under the test's home: `HOME` is the test's,
//! and the variables that would point an assistant elsewhere are removed. The
//! programs the daemon finds are the fakes on the test's own `PATH`, which
//! comes first. Nothing here reaches the user's own assistants.
//!
//! The routes that make or show a key are for Super Voice's own clients
//! alone. The test binary is not one, so the daemon is told to count it as
//! one, with `SUPER_VOICE_TREAT_AS_OFFICIAL`, except where the refusal is
//! what is tested.

mod common;

use common::{Method, StatusCode, TestDaemon};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use super_voice_shared::daemon::http_client;

/// The variables that would point an assistant's config out of the test's
/// home.
const ELSEWHERE: [&str; 2] = ["CODEX_HOME", "CLAUDE_CONFIG_DIR"];

/// A fake `claude`: notes each command in `$HOME/claude-calls`, keeps the
/// marketplace named `super-voice` in `$HOME/fake-claude/marketplace` and
/// where the plugin was installed from in `$HOME/fake-claude/installed`,
/// lists both as Claude Code does (`--json`), installs and uninstalls the
/// plugin in the settings Claude Code keeps it in, and keeps the options it
/// is given on stdin in `$HOME/claude-options`.
///
/// A plugin installed from a folder the daemon wrote is read in place, at
/// the version its manifest says; one from anywhere else is a copy at a
/// commit, as one from GitHub is. Adding a marketplace under a name already
/// taken points the name at it, and removing it uninstalls its plugin, as
/// Claude Code does.
const FAKE_CLAUDE: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/claude-calls"
state="$HOME/fake-claude"
mkdir -p "$state" "$HOME/.claude"
enable() { printf '{"enabledPlugins": {"super-voice@super-voice": true}}' > "$HOME/.claude/settings.json"; }
disable() { printf '{"enabledPlugins": {}}' > "$HOME/.claude/settings.json"; }
case "$*" in
  "plugin marketplace list --json")
    if [ ! -f "$state/marketplace" ]; then echo '[]'; exit 0; fi
    src=$(cat "$state/marketplace")
    case "$src" in
      /*) printf '[{"name": "super-voice", "source": "directory", "path": "%s"}]\n' "$src" ;;
      *) printf '[{"name": "super-voice", "source": "github", "repo": "%s"}]\n' "$src" ;;
    esac ;;
  "plugin list --json")
    if [ ! -f "$state/installed" ]; then echo '[]'; exit 0; fi
    src=$(cat "$state/installed")
    manifest="$src/plugins/super-voice/.claude-plugin/plugin.json"
    if [ -f "$manifest" ]; then
      version=$(sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' "$manifest" | head -n 1)
      printf '[{"id": "super-voice@super-voice", "version": "%s", "readFromFolder": "%s/plugins/super-voice", "folderVersion": "%s"}]\n' "$version" "$src" "$version"
    else
      printf '[{"id": "super-voice@super-voice", "version": "4a27a77f56bc"}]\n'
    fi ;;
  "plugin marketplace add "*" --scope user")
    all="$*"; src=${all#plugin marketplace add }
    printf '%s' "${src% --scope user}" > "$state/marketplace" ;;
  "plugin marketplace remove super-voice")
    rm -f "$state/marketplace" "$state/installed"; disable ;;
  "plugin install super-voice@super-voice --scope user")
    if [ -f "$state/installed" ]; then echo "Plugin super-voice@super-voice is already installed" >&2; exit 1; fi
    cp "$state/marketplace" "$state/installed"; enable ;;
  "plugin configure super-voice@super-voice --values-stdin")
    cat > "$HOME/claude-options" ;;
  "plugin uninstall super-voice@super-voice --scope user")
    rm -f "$state/installed"; disable ;;
esac
"#;

/// The variable that names where Claude Code's plugin comes from.
const MARKETPLACE_VAR: &str = "SUPER_VOICE_CLAUDE_MARKETPLACE";

/// A daemon whose home is `home`, finding the programs in `home/bin`, and
/// a token for it with the `settings` scope.
async fn start(label: &str, official: bool) -> (TestDaemon, String, PathBuf) {
    start_with(label, official, &[]).await
}

/// [`start`], with `env` set for the daemon as well.
async fn start_with(
    label: &str,
    official: bool,
    env: &[(&str, &str)],
) -> (TestDaemon, String, PathBuf) {
    let mut builder = common::daemon(label);
    let home = builder.home().root().join("home");
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).expect("mkdir bin");
    write_program(&bin.join("claude"), FAKE_CLAUDE);
    write_program(&bin.join("codex"), "#!/bin/sh\nexit 0\n");
    builder = builder
        .env("HOME", &home)
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        // No desktop notification reaches whoever runs the suite.
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus");
    for var in ELSEWHERE {
        builder = builder.without(var);
    }
    // The plugin comes from where the test says, not the shell running it.
    builder = builder.without(MARKETPLACE_VAR);
    for (key, value) in env {
        builder = builder.env(key, value);
    }
    if official {
        builder = builder.env("SUPER_VOICE_TREAT_AS_OFFICIAL", "1");
    }
    let daemon = builder.start().await;
    let token = http_client::auth_request(
        daemon.socket().to_path_buf(),
        "assistants test",
        &["settings"],
    )
    .await
    .expect("auth_request")
    .session_token;
    (daemon, token, home)
}

fn write_program(path: &Path, script: &str) {
    std::fs::write(path, script).expect("write program");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod program");
    }
}

async fn call(
    daemon: &TestDaemon,
    token: &str,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    common::request(daemon.socket(), method, path, Some(token), body).await
}

/// Each assistant's `state`, by id.
fn states(list: &Value) -> Vec<(String, String)> {
    list["assistants"]
        .as_array()
        .expect("assistants")
        .iter()
        .map(|a| {
            (
                a["id"].as_str().expect("id").to_string(),
                a["state"].as_str().expect("state").to_string(),
            )
        })
        .collect()
}

fn state_of(list: &Value, id: &str) -> String {
    states(list)
        .into_iter()
        .find(|(each, _)| each == id)
        .map(|(_, state)| state)
        .unwrap_or_else(|| panic!("{id} is not listed: {list}"))
}

/// `found` when this machine has `program` where the daemon also looks
/// outside the home and `PATH`, `not_found` otherwise. Those directories are
/// the machine's own, not the test's.
fn on_this_machine(program: &str) -> &'static str {
    let found = [
        "/home/linuxbrew/.linuxbrew/bin",
        "/opt/homebrew/bin",
        "/usr/local/bin",
        "/usr/bin",
        "/bin",
    ]
    .iter()
    .any(|dir| Path::new(dir).join(program).is_file());
    if found { "found" } else { "not_found" }
}

/// Connecting Codex writes its entry and makes its key; the key is shown to
/// the CLI's route; disconnecting takes the entry out and revokes the key.
#[tokio::test]
async fn codex_is_connected_and_disconnected() {
    let (daemon, token, home) = start("assistants-codex", true).await;
    let config = home.join(".codex/config.toml");

    let (status, list) = call(&daemon, &token, Method::GET, "/assistants", None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(state_of(&list, "claude-code"), "found");
    assert_eq!(state_of(&list, "codex"), "found");
    assert_eq!(state_of(&list, "opencode"), on_this_machine("opencode"));
    assert_eq!(state_of(&list, "antigravity"), on_this_machine("agy"));
    assert_eq!(list["custom_keys"], json!([]));
    assert!(
        list["address"]
            .as_str()
            .is_some_and(|a| a.starts_with("http://127.0.0.1:") && a.ends_with("/v1/mcp")),
        "{list}"
    );

    let (status, list) = call(
        &daemon,
        &token,
        Method::POST,
        "/assistants/codex/connect",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(state_of(&list, "codex"), "connected");
    let written = std::fs::read_to_string(&config).expect("Codex's config was written");
    assert!(written.contains("[mcp_servers.super-voice]"), "{written}");

    let (status, body) = call(&daemon, &token, Method::GET, "/assistants/codex/key", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let key = body["key"].as_str().expect("key").to_string();
    assert!(key.starts_with("sva_"), "{body}");
    assert!(
        written.contains(&format!("Authorization = \"Bearer {key}\"")),
        "Codex's config holds its key: {written}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&config)
            .expect("config")
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "only its owner reads the key: {mode:o}");
    }

    // Connecting again keeps the key it has.
    let (status, _) = call(
        &daemon,
        &token,
        Method::POST,
        "/assistants/codex/connect",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, again) = call(&daemon, &token, Method::GET, "/assistants/codex/key", None).await;
    assert_eq!(again["key"], key.as_str());

    let (status, body) = call(
        &daemon,
        &token,
        Method::GET,
        "/assistants/opencode/key",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], "not_connected");

    let (status, list) = call(&daemon, &token, Method::DELETE, "/assistants/codex", None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(state_of(&list, "codex"), "found");
    let left = std::fs::read_to_string(&config).expect("config");
    assert!(!left.contains("super-voice"), "{left}");
    let (status, body) = call(&daemon, &token, Method::GET, "/assistants/codex/key", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the key is revoked: {body}");

    let (status, _) = call(&daemon, &token, Method::DELETE, "/assistants/codex", None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "disconnecting again changes nothing"
    );
}

/// A connect whose plugin cannot be installed leaves nothing behind: not the
/// key it made, nor the entry naming it, which would have Codex ask for a key
/// it no longer has each time it starts.
#[tokio::test]
async fn a_failed_connect_takes_its_entry_back_out() {
    let (daemon, token, home) = start("assistants-failed-connect", true).await;
    write_program(
        &home.join("bin/codex"),
        "#!/bin/sh\necho 'no plugins here' >&2\nexit 1\n",
    );

    let (status, body) = call(
        &daemon,
        &token,
        Method::POST,
        "/assistants/codex/connect",
        None,
    )
    .await;
    assert!(status.is_server_error(), "{status}: {body}");
    let left = std::fs::read_to_string(home.join(".codex/config.toml")).unwrap_or_default();
    assert!(!left.contains("super-voice"), "{left}");
    let (status, body) = call(&daemon, &token, Method::GET, "/assistants/codex/key", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the key is revoked: {body}");
}

/// A key that cannot be revoked, as with the secrets file not writable, is
/// an error, not a disconnect that answers as if the key were gone.
#[cfg(unix)]
#[tokio::test]
async fn a_key_that_cannot_be_revoked_is_an_error() {
    use std::os::unix::fs::PermissionsExt as _;
    let (daemon, token, _home) = start("assistants-unrevoked", true).await;
    let (status, list) = call(
        &daemon,
        &token,
        Method::POST,
        "/assistants/codex/connect",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");

    let state = std::fs::read_dir(&daemon.home().state)
        .expect("state")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|dir| dir.join("secrets.ron").exists())
        .expect("the secrets file's folder");
    let writable = std::fs::metadata(&state).expect("state").permissions();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o500)).expect("chmod");
    let (status, body) = call(&daemon, &token, Method::DELETE, "/assistants/codex", None).await;
    std::fs::set_permissions(&state, writable).expect("chmod back");

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|m| m.starts_with("could_not_save_key")),
        "{body}"
    );
}

/// What the fake `claude` was asked to change, in order: every command but
/// the ones that only list, which the daemon also runs in the background to
/// read the plugin's version.
fn claude_changes(home: &Path) -> Vec<String> {
    std::fs::read_to_string(home.join("claude-calls"))
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.ends_with("--json"))
        .map(str::to_string)
        .collect()
}

/// The daemon's own marketplace for Claude Code's plugin.
fn claude_marketplace(daemon: &TestDaemon) -> PathBuf {
    daemon
        .home()
        .data
        .join("super-voice/assistants/claude-code")
}

/// Assistant `id`'s `plugin` in the list.
fn plugin_of(list: &Value, id: &str) -> Value {
    list["assistants"]
        .as_array()
        .expect("assistants")
        .iter()
        .find(|a| a["id"] == id)
        .map(|a| a["plugin"].clone())
        .unwrap_or_else(|| panic!("{id} is not listed: {list}"))
}

/// The list, read until `id`'s plugin is as `wanted` says: the daemon reads
/// the plugin's version in the background, so a change shows a request or
/// two later.
async fn plugin_until(
    daemon: &TestDaemon,
    token: &str,
    id: &str,
    wanted: impl Fn(&Value) -> bool,
) -> Value {
    let mut list = Value::Null;
    for _ in 0..100 {
        let (status, body) = call(daemon, token, Method::GET, "/assistants", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        list = body;
        if wanted(&plugin_of(&list, id)) {
            return list;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("{id}'s plugin never came to be as wanted: {list}");
}

/// Set the fake `claude`'s state: the marketplace `super-voice` comes from
/// `source`, and the plugin was installed from it. Claude Code records its
/// plugins in `installed_plugins.json`, which the daemon watches.
fn claude_installed_from(home: &Path, source: &str) {
    let state = home.join("fake-claude");
    std::fs::create_dir_all(&state).expect("mkdir");
    std::fs::write(state.join("marketplace"), source).expect("marketplace");
    std::fs::write(state.join("installed"), source).expect("installed");
    let plugins = home.join(".claude/plugins");
    std::fs::create_dir_all(&plugins).expect("mkdir");
    std::fs::write(
        plugins.join("installed_plugins.json"),
        format!(r#"{{"version": 2, "from": "{source}"}}"#),
    )
    .expect("installed_plugins.json");
}

/// Connecting Claude Code writes the plugin as a marketplace of the
/// daemon's own, stamped with the daemon's version, installs it from there
/// with the `claude` it found, and gives it its address and key on stdin,
/// never on a command line; disconnecting uninstalls it.
#[tokio::test]
async fn claude_code_gets_the_plugin_installed() {
    let (daemon, token, home) = start("assistants-claude", true).await;
    let marketplace = claude_marketplace(&daemon);

    let (status, list) = call(
        &daemon,
        &token,
        Method::POST,
        "/assistants/claude-code/connect",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(state_of(&list, "claude-code"), "connected");
    assert_eq!(
        claude_changes(&home),
        [
            format!(
                "plugin marketplace add {} --scope user",
                marketplace.display()
            ),
            "plugin install super-voice@super-voice --scope user".to_string(),
            "plugin configure super-voice@super-voice --values-stdin".to_string(),
        ]
    );
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(
            marketplace.join("plugins/super-voice/.claude-plugin/plugin.json"),
        )
        .expect("the plugin was written"),
    )
    .expect("JSON");
    assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
    assert!(
        marketplace
            .join(".claude-plugin/marketplace.json")
            .is_file()
    );
    assert!(
        marketplace
            .join("plugins/super-voice/hooks/register.tsx")
            .is_file()
    );
    assert_eq!(
        plugin_of(&list, "claude-code"),
        json!({
            "installed_version": env!("CARGO_PKG_VERSION"),
            "shipped_version": env!("CARGO_PKG_VERSION"),
        }),
        "read again as it connected: up to date"
    );
    assert_eq!(plugin_of(&list, "codex"), Value::Null, "not connected");

    let (status, body) = call(
        &daemon,
        &token,
        Method::GET,
        "/assistants/claude-code/key",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let options: Value = serde_json::from_str(
        &std::fs::read_to_string(home.join("claude-options")).expect("options were given"),
    )
    .expect("options are JSON");
    assert_eq!(
        options,
        json!({ "address": list["address"], "key": body["key"] })
    );

    let (status, list) = call(
        &daemon,
        &token,
        Method::DELETE,
        "/assistants/claude-code",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(state_of(&list, "claude-code"), "found");
    assert_eq!(
        claude_changes(&home).last().map(String::as_str),
        Some("plugin uninstall super-voice@super-voice --scope user")
    );
    assert_eq!(plugin_of(&list, "claude-code"), Value::Null);
    let (status, _) = call(
        &daemon,
        &token,
        Method::GET,
        "/assistants/claude-code/key",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the key is revoked");
}

/// A plugin installed from GitHub, as releases before the daemon shipped its
/// own did, moves to the daemon's marketplace on Connect: GitHub's, which
/// nothing else uses, is removed, which uninstalls the plugin, and it is
/// installed from the daemon's, with its options set again.
#[tokio::test]
async fn a_plugin_from_github_moves_to_the_daemon_s_own() {
    let (daemon, token, home) = start("assistants-claude-github", true).await;
    claude_installed_from(&home, "super-libre/super-voice");
    let marketplace = claude_marketplace(&daemon);

    let (status, list) = call(
        &daemon,
        &token,
        Method::POST,
        "/assistants/claude-code/connect",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        claude_changes(&home),
        [
            "plugin marketplace remove super-voice".to_string(),
            format!(
                "plugin marketplace add {} --scope user",
                marketplace.display()
            ),
            "plugin install super-voice@super-voice --scope user".to_string(),
            "plugin configure super-voice@super-voice --values-stdin".to_string(),
        ]
    );
    assert_eq!(
        plugin_of(&list, "claude-code")["installed_version"],
        env!("CARGO_PKG_VERSION")
    );
}

/// A plugin out of date, because an older Super Voice wrote it or it is a
/// copy from GitHub, says so, and `POST /assistants/{id}/plugin` installs
/// the daemon's own again, with the key it had.
#[tokio::test]
async fn an_out_of_date_plugin_is_updated() {
    let (daemon, token, home) = start("assistants-claude-update", true).await;
    let shipped = env!("CARGO_PKG_VERSION");
    let (status, list) = call(
        &daemon,
        &token,
        Method::POST,
        "/assistants/claude-code/connect",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let (_, key) = call(
        &daemon,
        &token,
        Method::GET,
        "/assistants/claude-code/key",
        None,
    )
    .await;

    // An older release's plugin, read in place from the daemon's folder.
    let manifest =
        claude_marketplace(&daemon).join("plugins/super-voice/.claude-plugin/plugin.json");
    let text = std::fs::read_to_string(&manifest).expect("manifest");
    std::fs::write(&manifest, text.replace(shipped, "0.0.1")).expect("an older plugin");
    let list = plugin_until(&daemon, &token, "claude-code", |plugin| {
        plugin["installed_version"] == "0.0.1"
    })
    .await;
    assert_eq!(
        plugin_of(&list, "claude-code"),
        json!({
            "installed_version": "0.0.1",
            "shipped_version": shipped,
            "update_available": true,
        })
    );

    std::fs::remove_file(home.join("claude-options")).expect("options");
    let before = claude_changes(&home).len();
    let (status, list) = call(
        &daemon,
        &token,
        Method::POST,
        "/assistants/claude-code/plugin",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        plugin_of(&list, "claude-code"),
        json!({ "installed_version": shipped, "shipped_version": shipped })
    );
    assert_eq!(state_of(&list, "claude-code"), "connected");
    assert_eq!(
        claude_changes(&home)[before..],
        [
            format!(
                "plugin marketplace add {} --scope user",
                claude_marketplace(&daemon).display()
            ),
            "plugin install super-voice@super-voice --scope user".to_string(),
            "plugin configure super-voice@super-voice --values-stdin".to_string(),
        ],
        "read in place already: nothing is uninstalled"
    );
    let options: Value = serde_json::from_str(
        &std::fs::read_to_string(home.join("claude-options")).expect("options set again"),
    )
    .expect("JSON");
    assert_eq!(options["key"], key["key"], "the key it had");

    // A copy from GitHub, as an older Super Voice installed it.
    claude_installed_from(&home, "super-libre/super-voice");
    let list = plugin_until(&daemon, &token, "claude-code", |plugin| {
        plugin["installed_version"] == "4a27a77f56bc"
    })
    .await;
    assert_eq!(plugin_of(&list, "claude-code")["update_available"], true);
    let before = claude_changes(&home).len();
    let (status, list) = call(
        &daemon,
        &token,
        Method::POST,
        "/assistants/claude-code/plugin",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        plugin_of(&list, "claude-code")["installed_version"],
        shipped
    );
    assert_eq!(
        claude_changes(&home)[before],
        "plugin marketplace remove super-voice"
    );
}

/// A plugin the user installed from a folder of their own, like a checkout,
/// is read from there: never out of date.
#[tokio::test]
async fn a_plugin_from_the_user_s_own_folder_is_never_out_of_date() {
    let (daemon, token, home) = start("assistants-claude-folder", true).await;
    let (status, list) = call(
        &daemon,
        &token,
        Method::POST,
        "/assistants/claude-code/connect",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let checkout = home.join("checkout");
    let manifest = checkout.join("plugins/super-voice/.claude-plugin/plugin.json");
    std::fs::create_dir_all(manifest.parent().expect("parent")).expect("mkdir");
    std::fs::write(&manifest, r#"{"name": "super-voice", "version": "0.0.1"}"#).expect("write");
    claude_installed_from(&home, &checkout.to_string_lossy());

    let list = plugin_until(&daemon, &token, "claude-code", |plugin| {
        plugin["from_folder"] == true
    })
    .await;
    assert_eq!(
        plugin_of(&list, "claude-code"),
        json!({
            "installed_version": "0.0.1",
            "shipped_version": env!("CARGO_PKG_VERSION"),
            "from_folder": true,
        })
    );
}

/// An assistant that is not connected has no plugin to update.
#[tokio::test]
async fn only_a_connected_assistant_s_plugin_is_updated() {
    let (daemon, token, home) = start("assistants-update-unconnected", true).await;
    let (status, body) = call(
        &daemon,
        &token,
        Method::POST,
        "/assistants/claude-code/plugin",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], "not_connected");
    assert!(claude_changes(&home).is_empty(), "nothing ran");
    let (status, body) = call(
        &daemon,
        &token,
        Method::POST,
        "/assistants/nobody/plugin",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], "unknown_assistant");
}

/// OpenCode's plugin says its version in a file beside it, which updating
/// writes again.
#[tokio::test]
async fn opencode_s_plugin_says_its_version_in_a_file() {
    let (daemon, token, _home) = start("assistants-opencode-version", true).await;
    let opencode = daemon.home().config.join("opencode");
    std::fs::create_dir_all(&opencode).expect("OpenCode has run");
    let (status, list) = call(
        &daemon,
        &token,
        Method::POST,
        "/assistants/opencode/connect",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let version = opencode.join("plugins/super-voice/version.json");
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(&version).expect("written")).expect("JSON");
    assert_eq!(written, json!({ "version": env!("CARGO_PKG_VERSION") }));
    assert_eq!(
        plugin_of(&list, "opencode")["installed_version"],
        env!("CARGO_PKG_VERSION")
    );

    std::fs::write(&version, r#"{"version": "0.0.1"}"#).expect("an older plugin");
    plugin_until(&daemon, &token, "opencode", |plugin| {
        plugin["update_available"] == true
    })
    .await;
    let (status, list) = call(
        &daemon,
        &token,
        Method::POST,
        "/assistants/opencode/plugin",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        plugin_of(&list, "opencode")["installed_version"],
        env!("CARGO_PKG_VERSION")
    );
    assert!(
        plugin_of(&list, "opencode")
            .get("update_available")
            .is_none()
    );
}

/// With `SUPER_VOICE_CLAUDE_MARKETPLACE` set, Connect adds that marketplace,
/// like a checkout's directory, in place of the daemon's own, and the plugin
/// from it is never out of date.
#[tokio::test]
async fn the_variable_names_where_the_plugin_comes_from() {
    let (daemon, token, home) = start_with(
        "assistants-claude-marketplace",
        true,
        &[(MARKETPLACE_VAR, "/src/super-voice")],
    )
    .await;

    let (status, list) = call(
        &daemon,
        &token,
        Method::POST,
        "/assistants/claude-code/connect",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        claude_changes(&home),
        [
            "plugin marketplace add /src/super-voice --scope user",
            "plugin install super-voice@super-voice --scope user",
            "plugin configure super-voice@super-voice --values-stdin",
        ]
    );
    assert!(
        !claude_marketplace(&daemon).exists(),
        "the daemon's own is not written"
    );
    let plugin = plugin_of(&list, "claude-code");
    assert_eq!(plugin["installed_version"], "4a27a77f56bc");
    assert!(plugin.get("update_available").is_none(), "{plugin}");
}

/// Announcing is on for every assistant until the user turns it off, and
/// kept per assistant.
#[tokio::test]
async fn each_assistant_is_announced_on_its_own() {
    let (daemon, token, _home) = start("assistants-announce", true).await;
    let announced = |list: &Value, id: &str| {
        list["assistants"]
            .as_array()
            .expect("assistants")
            .iter()
            .find(|a| a["id"] == id)
            .map(|a| a["announce_when_needed"].clone())
    };

    let (status, list) = call(&daemon, &token, Method::GET, "/assistants", None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(announced(&list, "claude-code"), Some(json!(true)));

    let (status, list) = call(
        &daemon,
        &token,
        Method::PATCH,
        "/assistants/claude-code",
        Some(&json!({ "announce_when_needed": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(announced(&list, "claude-code"), Some(json!(false)));
    assert_eq!(announced(&list, "codex"), Some(json!(true)));

    let (status, body) = call(
        &daemon,
        &token,
        Method::PATCH,
        "/assistants/codex",
        Some(&json!({ "announce_when_needed": "yes" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, body) = call(
        &daemon,
        &token,
        Method::PATCH,
        "/assistants/robot",
        Some(&json!({ "announce_when_needed": true })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], "unknown_assistant");
}

/// Hearing an assistant with its conversation's context is on until the user
/// turns it off, per assistant, and a change names at least one switch.
#[tokio::test]
async fn each_assistant_uses_its_conversation_on_its_own() {
    let (daemon, token, _home) = start("assistants-context", true).await;
    let switches = |list: &Value, id: &str| {
        list["assistants"]
            .as_array()
            .expect("assistants")
            .iter()
            .find(|a| a["id"] == id)
            .map(|a| {
                (
                    a["announce_when_needed"].clone(),
                    a["conversation_context"].clone(),
                )
            })
    };

    let (status, list) = call(&daemon, &token, Method::GET, "/assistants", None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(switches(&list, "codex"), Some((json!(true), json!(true))));

    let (status, list) = call(
        &daemon,
        &token,
        Method::PATCH,
        "/assistants/codex",
        Some(&json!({ "conversation_context": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    // The other switch, and the other assistants, are left as they were.
    assert_eq!(switches(&list, "codex"), Some((json!(true), json!(false))));
    assert_eq!(
        switches(&list, "opencode"),
        Some((json!(true), json!(true)))
    );

    let (status, list) = call(
        &daemon,
        &token,
        Method::PATCH,
        "/assistants/codex",
        Some(&json!({ "announce_when_needed": false, "conversation_context": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(switches(&list, "codex"), Some((json!(false), json!(true))));

    // Talk is shown until turned off, and turning it off leaves the rest.
    let shows_talk = |list: &Value, id: &str| {
        list["assistants"]
            .as_array()
            .expect("assistants")
            .iter()
            .find(|a| a["id"] == id)
            .map(|a| a["show_talk"].clone())
    };
    assert_eq!(shows_talk(&list, "opencode"), Some(json!(true)));
    let (status, list) = call(
        &daemon,
        &token,
        Method::PATCH,
        "/assistants/opencode",
        Some(&json!({ "show_talk": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(shows_talk(&list, "opencode"), Some(json!(false)));
    assert_eq!(shows_talk(&list, "claude-code"), Some(json!(true)));
    assert_eq!(
        switches(&list, "opencode"),
        Some((json!(true), json!(true)))
    );

    // A dictated prompt is sent by itself until turned off.
    let autosends = |list: &Value, id: &str| {
        list["assistants"]
            .as_array()
            .expect("assistants")
            .iter()
            .find(|a| a["id"] == id)
            .map(|a| a["autosend_dictated_prompts"].clone())
    };
    assert_eq!(autosends(&list, "claude-code"), Some(json!(true)));
    let (status, list) = call(
        &daemon,
        &token,
        Method::PATCH,
        "/assistants/claude-code",
        Some(&json!({ "autosend_dictated_prompts": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(autosends(&list, "claude-code"), Some(json!(false)));
    assert_eq!(shows_talk(&list, "claude-code"), Some(json!(true)));

    for body in [json!({}), json!({ "conversation_context": "no" })] {
        let (status, answer) = call(
            &daemon,
            &token,
            Method::PATCH,
            "/assistants/codex",
            Some(&body),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
    }
}

/// A key made by hand is shown once, listed by its name, and revoked; an
/// assistant's name is not one to give it.
#[tokio::test]
async fn keys_made_by_hand_are_listed_and_revoked() {
    let (daemon, token, _home) = start("assistants-keys", true).await;

    let (status, made) = call(
        &daemon,
        &token,
        Method::POST,
        "/assistants/keys",
        Some(&json!({ "name": "  My editor " })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["name"], "My editor");
    assert!(
        made["key"].as_str().is_some_and(|k| k.starts_with("sva_")),
        "{made}"
    );
    assert!(
        made["address"]
            .as_str()
            .is_some_and(|a| a.ends_with("/v1/mcp")),
        "{made}"
    );
    let id = made["id"].as_str().expect("id").to_string();

    let (_, list) = call(&daemon, &token, Method::GET, "/assistants", None).await;
    let keys = list["custom_keys"].as_array().expect("custom_keys");
    assert_eq!(keys.len(), 1, "{list}");
    assert_eq!(keys[0]["id"], id.as_str());
    assert_eq!(keys[0]["name"], "My editor");
    assert!(
        keys[0].get("key").is_none(),
        "the list shows no key: {list}"
    );

    for (name, refusal) in [("codex", "name_reserved"), ("   ", "name_required")] {
        let (status, body) = call(
            &daemon,
            &token,
            Method::POST,
            "/assistants/keys",
            Some(&json!({ "name": name })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name:?}: {body}");
        assert_eq!(body["message"], refusal);
    }

    let (status, list) = call(
        &daemon,
        &token,
        Method::DELETE,
        &format!("/assistants/keys/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["custom_keys"], json!([]));
    let (status, body) = call(
        &daemon,
        &token,
        Method::DELETE,
        &format!("/assistants/keys/{id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], "unknown_key");
}

/// An assistant the daemon finds no sign of is not connected.
#[tokio::test]
async fn an_assistant_that_is_not_here_is_not_connected() {
    if on_this_machine("agy") == "found" {
        eprintln!("skipped: this machine has agy where the daemon looks for it");
        return;
    }
    let (daemon, token, home) = start("assistants-missing", true).await;
    let (status, body) = call(
        &daemon,
        &token,
        Method::POST,
        "/assistants/antigravity/connect",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error_code"], "assistant_not_found");
    assert!(!home.join(".gemini").exists(), "nothing was written");
    let (_, list) = call(&daemon, &token, Method::GET, "/assistants", None).await;
    assert_eq!(state_of(&list, "antigravity"), "not_found");
}

/// Only Super Voice's own clients may make a key or see one. Listing,
/// disconnecting and changing are for any `settings` token.
#[tokio::test]
async fn only_super_voice_s_own_clients_make_or_see_a_key() {
    let (daemon, token, home) = start("assistants-unofficial", false).await;
    for (method, path, body) in [
        (Method::POST, "/assistants/codex/connect", None),
        (Method::POST, "/assistants/codex/plugin", None),
        (Method::GET, "/assistants/codex/key", None),
        (
            Method::POST,
            "/assistants/keys",
            Some(json!({ "name": "Mine" })),
        ),
    ] {
        let (status, refused) = call(&daemon, &token, method.clone(), path, body.as_ref()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {refused}");
        assert_eq!(
            refused["data"]["reason"], "not_official_client",
            "{refused}"
        );
    }
    assert!(!home.join(".codex").exists(), "nothing was written");

    let (status, list) = call(&daemon, &token, Method::GET, "/assistants", None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let (status, _) = call(&daemon, &token, Method::DELETE, "/assistants/codex", None).await;
    assert_eq!(status, StatusCode::OK);
}
