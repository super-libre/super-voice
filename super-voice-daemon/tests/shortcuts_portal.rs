// SPDX-License-Identifier: GPL-3.0-only
//! `/v1/shortcuts` through the `GlobalShortcuts` portal, end to end: a real
//! daemon on a desktop that is not COSMIC, and a fake portal on a session bus
//! of their own, which records each call and answers it the way the portal
//! does. Beside it is a fake of KDE Plasma's shortcut service, which the
//! daemon asks on KDE to forget a shortcut.
//!
//! The bus is a `dbus-daemon` with a config of the test's own and no service
//! directories, so no call can start a real service on it. Beside it is a
//! fake `gsettings`, first on each daemon's `PATH`, so a daemon on GNOME
//! changes no one's real GNOME settings.

#![cfg(target_os = "linux")]

mod common;

use common::{Method, StatusCode, TestDaemon};
use serde_json::Value as Json;
use std::collections::HashMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use super_voice_daemon::shortcuts::held::{Held, Release};
use super_voice_daemon::shortcuts::portal::Session;
use super_voice_shared::daemon::http_client;
use super_voice_shared::models::shortcuts::ShortcutId;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";

// ---------- a session bus of the test's own ---------------------------------

/// A `dbus-daemon` that only these tests are on, and a fake `gsettings`
/// beside it. Stopped when dropped.
struct Bus {
    child: std::process::Child,
    address: String,
    dir: PathBuf,
}

/// GNOME's input-source bindings as GNOME has them by default.
const SWITCH_DEFAULT: &str = "['<Super>space', 'XF86Keyboard']";
const SWITCH_BACKWARD_DEFAULT: &str = "['<Shift><Super>space', '<Shift>XF86Keyboard']";

impl Bus {
    /// Start one, listening in `dir`.
    fn start(dir: &Path) -> Self {
        std::fs::create_dir_all(dir).expect("bus dir");
        fake_gsettings(dir);
        let config = dir.join("bus.conf");
        std::fs::write(
            &config,
            format!(
                r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir={}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#,
                dir.display()
            ),
        )
        .expect("bus config");
        let mut child = std::process::Command::new("dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .args(["--print-address", "--nofork", "--nopidfile"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("dbus-daemon runs");
        let mut address = String::new();
        std::io::BufReader::new(child.stdout.take().expect("stdout"))
            .read_line(&mut address)
            .expect("dbus-daemon prints its address");
        Self {
            child,
            address: address.trim().to_string(),
            dir: dir.to_path_buf(),
        }
    }

    async fn connect(&self) -> zbus::Connection {
        zbus::connection::Builder::address(self.address.as_str())
            .expect("address")
            .build()
            .await
            .expect("connect to the test bus")
    }

    /// The fake GNOME's binding `key`, as `gsettings get` prints it.
    fn gsettings(&self, key: &str) -> String {
        std::fs::read_to_string(self.dir.join("gsettings").join(key))
            .expect("a gsettings value")
            .trim()
            .to_string()
    }

    /// Set the fake GNOME's binding `key`, as the user would.
    fn set_gsettings(&self, key: &str, value: &str) {
        std::fs::write(self.dir.join("gsettings").join(key), format!("{value}\n"))
            .expect("set a gsettings value");
    }
}

/// A fake `gsettings` in `dir/bin`, which keeps each of GNOME's settings in
/// a file of its own under `dir/gsettings`, by key, starting from GNOME's
/// defaults for its input-source bindings. A key it has no file for reads as
/// an empty record of an app's shortcuts. The program is
/// `tests/fixtures/programs/gsettings`.
fn fake_gsettings(dir: &Path) {
    let values = dir.join("gsettings");
    std::fs::create_dir_all(&values).expect("gsettings dir");
    for (key, value) in [
        ("switch-input-source", SWITCH_DEFAULT),
        ("switch-input-source-backward", SWITCH_BACKWARD_DEFAULT),
    ] {
        std::fs::write(values.join(key), format!("{value}\n")).expect("gsettings value");
    }
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("bin dir");
    common::fake_program("gsettings", &bin.join("gsettings"));
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---------- the fake portal --------------------------------------------------

/// What the fake portal was asked, and how it answers.
#[derive(Default)]
struct Calls {
    /// The app ids registered.
    registered: Vec<String>,
    /// Each session opened, and closed.
    sessions: Vec<String>,
    closed: Vec<String>,
    /// Each bind: its session, and each shortcut's id and preferred keys.
    binds: Vec<(String, Vec<(String, String)>)>,
    /// What each session has bound.
    bound: HashMap<String, Vec<String>>,
    /// Answer a bind as the user saying no in the dialog, with this response
    /// code: the portal's own for a cancel is 1, and GNOME answers its Cancel
    /// with 2.
    refuse: Option<u32>,
    /// Answer a bind as KDE answers its dialog's Cancel: each shortcut the
    /// desktop did not have yet is bound, with no keys.
    cancel_binds_no_keys: bool,
    /// The shortcuts the desktop holds with no keys.
    no_keys: Vec<String>,
    /// Each shortcut KDE's shortcut service was told to forget: the app id
    /// it is under, and its id.
    forgotten: Vec<(String, String)>,
    /// When set, the fake GNOME's `switch-input-source` file, and what it
    /// held at each bind.
    watch_switch: Option<PathBuf>,
    switch_at_bind: Vec<String>,
    /// The shortcuts the desktop keeps across sessions, as KDE Plasma and
    /// GNOME do: each one ever bound, until the user removes it in the
    /// desktop's settings.
    kept: Vec<String>,
    /// Answer as Hyprland's portal does: bind no keys, and keep each
    /// shortcut registered for the app after its session closes. Bound again
    /// in a new session, one is "already registered": the bind answers it,
    /// but the new session's `ListShortcuts` leaves it out. A new session
    /// lists nothing before a bind.
    hyprland: bool,
    /// On Hyprland, the shortcuts registered for the app, in any session.
    registered_on_hyprland: Vec<String>,
    /// Refuse to register the app id, as a portal does that cannot find
    /// the app's desktop file.
    refuse_register: bool,
}

type Shared = Arc<Mutex<Calls>>;

/// The keys the fake desktop puts each shortcut on.
fn keys_for(id: &str) -> &'static str {
    match id {
        "dictate" => "Meta+Space",
        _ => "Meta+Shift+Space",
    }
}

fn option(options: &HashMap<String, OwnedValue>, key: &str) -> String {
    options
        .get(key)
        .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
        .unwrap_or_else(|| panic!("no {key} in the options"))
}

/// The sender's part of a request or session path: `:1.42` is `1_42`.
fn sender_part(header: &Header<'_>) -> String {
    header
        .sender()
        .expect("a sender")
        .trim_start_matches(':')
        .replace('.', "_")
}

/// Answer the request at `path` with `Response`. Before the call returns,
/// which a portal can do too: the client listens before it calls. The
/// object server runs this on zbus's own executor, not on tokio, so there is
/// nothing to hand the answer to for later.
async fn respond(
    conn: &zbus::Connection,
    header: &Header<'_>,
    path: String,
    code: u32,
    results: HashMap<String, Value<'static>>,
) {
    conn.emit_signal(
        header.sender().map(|sender| sender.as_str()),
        path.as_str(),
        "org.freedesktop.portal.Request",
        "Response",
        &(code, results),
    )
    .await
    .expect("emit Response");
}

/// A `shortcuts` result: each id, with the keys the fake desktop gave it,
/// none for the ones in `no_keys`.
fn described(ids: &[String], no_keys: &[String]) -> Value<'static> {
    let list: Vec<(String, HashMap<String, Value<'static>>)> = ids
        .iter()
        .map(|id| {
            let keys = if no_keys.contains(id) {
                ""
            } else {
                keys_for(id)
            };
            let mut properties = HashMap::new();
            properties.insert(
                "trigger_description".to_string(),
                Value::from(keys.to_string()),
            );
            (id.clone(), properties)
        })
        .collect();
    Value::from(list)
}

struct Registry(Shared);

#[zbus::interface(name = "org.freedesktop.host.portal.Registry")]
impl Registry {
    fn register(
        &self,
        app_id: String,
        _options: HashMap<String, OwnedValue>,
    ) -> zbus::fdo::Result<()> {
        let mut calls = self.0.lock().unwrap();
        if calls.refuse_register {
            return Err(zbus::fdo::Error::Failed(format!(
                "Could not register app ID: App info not found for '{app_id}'"
            )));
        }
        calls.registered.push(app_id);
        Ok(())
    }
}

struct GlobalShortcuts(Shared);

#[zbus::interface(name = "org.freedesktop.portal.GlobalShortcuts")]
impl GlobalShortcuts {
    async fn create_session(
        &self,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
        let sender = sender_part(&header);
        let request = format!(
            "{PORTAL_PATH}/request/{sender}/{}",
            option(&options, "handle_token")
        );
        let session = format!(
            "{PORTAL_PATH}/session/{sender}/{}",
            option(&options, "session_handle_token")
        );
        conn.object_server()
            .at(
                session.as_str(),
                FakeSession {
                    calls: Arc::clone(&self.0),
                    path: session.clone(),
                },
            )
            .await?;
        self.0.lock().unwrap().sessions.push(session.clone());
        let mut results = HashMap::new();
        results.insert("session_handle".to_string(), Value::from(session));
        respond(conn, &header, request.clone(), 0, results).await;
        Ok(OwnedObjectPath::try_from(request).expect("path"))
    }

    async fn bind_shortcuts(
        &self,
        session_handle: OwnedObjectPath,
        shortcuts: Vec<(String, HashMap<String, OwnedValue>)>,
        _parent_window: String,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
        let request = format!(
            "{PORTAL_PATH}/request/{}/{}",
            sender_part(&header),
            option(&options, "handle_token")
        );
        let session = session_handle.to_string();
        let asked: Vec<(String, String)> = shortcuts
            .iter()
            .map(|(id, properties)| (id.clone(), option(properties, "preferred_trigger")))
            .collect();
        let ids: Vec<String> = asked.iter().map(|(id, _)| id.clone()).collect();
        let (refuse, no_keys) = {
            let mut calls = self.0.lock().unwrap();
            calls.binds.push((session.clone(), asked));
            if let Some(file) = calls.watch_switch.clone() {
                let held = std::fs::read_to_string(file).unwrap_or_default();
                calls.switch_at_bind.push(held.trim().to_string());
            }
            if calls.hyprland {
                // Hyprland's list leaves out the ones registered before.
                let new: Vec<String> = ids
                    .iter()
                    .filter(|id| !calls.registered_on_hyprland.contains(id))
                    .cloned()
                    .collect();
                calls.registered_on_hyprland.extend(new.iter().cloned());
                calls.bound.insert(session, new);
                calls.no_keys.clone_from(&ids);
            } else if calls.refuse.is_none() {
                calls.bound.insert(session, ids.clone());
                for id in &ids {
                    if !calls.kept.contains(id) {
                        calls.kept.push(id.clone());
                        if calls.cancel_binds_no_keys {
                            calls.no_keys.push(id.clone());
                        }
                    }
                }
            }
            (calls.refuse, calls.no_keys.clone())
        };
        if let Some(code) = refuse {
            respond(conn, &header, request.clone(), code, HashMap::new()).await;
        } else {
            let mut results = HashMap::new();
            results.insert("shortcuts".to_string(), described(&ids, &no_keys));
            respond(conn, &header, request.clone(), 0, results).await;
        }
        Ok(OwnedObjectPath::try_from(request).expect("path"))
    }

    async fn list_shortcuts(
        &self,
        session_handle: OwnedObjectPath,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
        let request = format!(
            "{PORTAL_PATH}/request/{}/{}",
            sender_part(&header),
            option(&options, "handle_token")
        );
        // A session lists what it bound, or, before it binds anything, what
        // the desktop kept from sessions before it.
        let (ids, no_keys) = {
            let calls = self.0.lock().unwrap();
            let before = if calls.hyprland {
                Vec::new()
            } else {
                calls.kept.clone()
            };
            let ids = calls
                .bound
                .get(session_handle.as_str())
                .cloned()
                .unwrap_or(before);
            (ids, calls.no_keys.clone())
        };
        let mut results = HashMap::new();
        results.insert("shortcuts".to_string(), described(&ids, &no_keys));
        respond(conn, &header, request.clone(), 0, results).await;
        Ok(OwnedObjectPath::try_from(request).expect("path"))
    }

    /// Lower-case, as the portal names it, not zbus's `Version`.
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }

    #[zbus(signal)]
    async fn activated(
        emitter: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        shortcut_id: &str,
        timestamp: u64,
        options: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn deactivated(
        emitter: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        shortcut_id: &str,
        timestamp: u64,
        options: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;
}

struct FakeSession {
    calls: Shared,
    path: String,
}

#[zbus::interface(name = "org.freedesktop.portal.Session")]
impl FakeSession {
    fn close(&self) {
        let mut calls = self.calls.lock().unwrap();
        calls.closed.push(self.path.clone());
        calls.bound.remove(&self.path);
    }
}

/// KDE Plasma's shortcut service, which keeps every app's shortcuts.
struct KGlobalAccel(Shared);

#[zbus::interface(name = "org.kde.KGlobalAccel")]
impl KGlobalAccel {
    /// Lower-case, as KDE names it, not zbus's `Unregister`.
    #[zbus(name = "unregister")]
    fn unregister(&self, component: String, shortcut: String) -> bool {
        let mut calls = self.0.lock().unwrap();
        let had = calls.kept.contains(&shortcut);
        calls.kept.retain(|id| *id != shortcut);
        calls.no_keys.retain(|id| *id != shortcut);
        calls.forgotten.push((component, shortcut));
        had
    }
}

/// The fake portal, serving on `bus` as the portal's own name, beside KDE's
/// shortcut service.
async fn fake_portal(bus: &Bus) -> (zbus::Connection, Shared) {
    let calls = Shared::default();
    let conn = zbus::connection::Builder::address(bus.address.as_str())
        .expect("address")
        .name("org.freedesktop.portal.Desktop")
        .expect("name")
        .name("org.kde.kglobalaccel")
        .expect("kglobalaccel name")
        .serve_at(PORTAL_PATH, Registry(Arc::clone(&calls)))
        .expect("registry")
        .serve_at(PORTAL_PATH, GlobalShortcuts(Arc::clone(&calls)))
        .expect("global shortcuts")
        .serve_at("/kglobalaccel", KGlobalAccel(Arc::clone(&calls)))
        .expect("kglobalaccel")
        .build()
        .await
        .expect("serve the fake portal");
    (conn, calls)
}

// ---------- a fake Hyprland --------------------------------------------------

/// The fake Hyprland's instance, as Hyprland names its folder:
/// `<commit>_<seconds>_<random>`.
const HYPR_SIGNATURE: &str = "fake_1_1";

/// What the fake Hyprland holds, and how it answers.
#[derive(Default)]
struct HyprState {
    /// The daemon's `XDG_CONFIG_HOME`, whose `hypr/hyprland.lua` it loads.
    config_dir: Option<PathBuf>,
    /// The user's own binds, as `j/binds` lists them.
    others: Vec<Json>,
    /// The binds the last reload read from Super Voice's file.
    loaded: Vec<Json>,
    reloads: usize,
    /// Answer `/reload` with `ok` but load nothing, as a Hyprland that
    /// does not read the file the daemon wrote.
    ignore_reload: bool,
}

type FakeHyprland = Arc<Mutex<HyprState>>;

/// Super Voice's binds in the config under `config_dir`, as Hyprland lists
/// them: only when `hyprland.lua` loads `super-voice.lua`. A Lua bind's
/// argument is a number, not the global shortcut; its description names it.
fn read_binds(config_dir: &Path) -> Vec<Json> {
    let hypr = config_dir.join("hypr");
    let main = std::fs::read_to_string(hypr.join("hyprland.lua")).unwrap_or_default();
    if !main.contains("pcall(require, \"super-voice\")") {
        return Vec::new();
    }
    let ours = std::fs::read_to_string(hypr.join("super-voice.lua")).unwrap_or_default();
    ours.lines()
        .filter_map(|line| {
            let keys = line.strip_prefix("hl.bind(\"")?.split('"').next()?;
            let description = line.split("description = \"").nth(1)?.split('"').next()?;
            let mut parts: Vec<&str> = keys.split(" + ").collect();
            let key = parts.pop()?;
            let modmask: u32 = parts
                .iter()
                .map(|m| match *m {
                    "SUPER" => 64,
                    "SHIFT" => 1,
                    _ => 0,
                })
                .sum();
            Some(serde_json::json!({
                "modmask": modmask, "key": key, "keycode": 0, "submap": "",
                "mouse": false, "dispatcher": "HL.Dispatcher(global)", "arg": "7",
                "description": description, "has_description": true,
            }))
        })
        .collect()
}

/// A fake Hyprland on its IPC socket under `bus`'s runtime folder, which
/// answers `j/binds` and `/reload` as Hyprland does. It has no lock file, so
/// the daemon finds no process of it, and takes the config Hyprland would
/// find under its own `XDG_CONFIG_HOME`.
fn fake_hyprland(bus: &Bus) -> FakeHyprland {
    let dir = bus.dir.join("runtime/hypr").join(HYPR_SIGNATURE);
    std::fs::create_dir_all(&dir).expect("hypr dir");
    let listener = std::os::unix::net::UnixListener::bind(dir.join(".socket.sock")).expect("bind");
    let state = FakeHyprland::default();
    let shared = Arc::clone(&state);
    std::thread::spawn(move || {
        use std::io::{Read as _, Write as _};
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut buf = [0u8; 256];
            let n = stream.read(&mut buf).unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            let answer = {
                let mut hypr = shared.lock().unwrap();
                match request.as_str() {
                    "j/binds" => {
                        let all: Vec<Json> =
                            hypr.others.iter().chain(&hypr.loaded).cloned().collect();
                        Json::from(all).to_string()
                    }
                    "/reload" => {
                        hypr.reloads += 1;
                        if !hypr.ignore_reload
                            && let Some(dir) = hypr.config_dir.clone()
                        {
                            hypr.loaded = read_binds(&dir);
                        }
                        "ok".to_string()
                    }
                    _ => "unknown request".to_string(),
                }
            };
            let _ = stream.write_all(answer.as_bytes());
        }
    });
    state
}

/// Hyprland's config as a user keeps one.
const HYPR_CONFIG: &str = "-- my config\nhl.bind(\"SUPER + Q\", hl.dsp.exec_cmd(\"kitty\"))\n";

/// A daemon on Hyprland, with the fake Hyprland, whose config holds `main`
/// before it starts: written at `hypr/hyprland.lua` under the daemon's
/// config folder by `lay`, which can make it a link instead.
async fn start_with_hyprland(
    label: &str,
    bus: &Bus,
    hypr: &FakeHyprland,
    lay: impl FnOnce(&Path),
) -> (TestDaemon, String) {
    let builder = builder_on("Hyprland", label, bus, None);
    let config_dir = builder.home().config.clone();
    std::fs::create_dir_all(config_dir.join("hypr")).expect("hypr config dir");
    lay(&config_dir.join("hypr/hyprland.lua"));
    hypr.lock().unwrap().config_dir = Some(config_dir);
    started(builder).await
}

/// Write the user's config at `main`.
fn plain_config(main: &Path) {
    std::fs::write(main, HYPR_CONFIG).expect("write hyprland.lua");
}

// ---------- the daemon -------------------------------------------------------

/// A daemon on KDE, on `bus`, with a token for it with the `settings` scope.
/// `config`, when given, is its config file before it starts.
async fn start(label: &str, bus: &Bus, config: Option<&str>) -> (TestDaemon, String) {
    start_on("KDE", label, bus, config).await
}

/// [`start`], on `desktop`.
async fn start_on(
    desktop: &str,
    label: &str,
    bus: &Bus,
    config: Option<&str>,
) -> (TestDaemon, String) {
    started(builder_on(desktop, label, bus, config)).await
}

/// A daemon on `desktop` to start, on `bus`. Its runtime folder is the
/// bus's, so a daemon on Hyprland finds no Hyprland but the fake one there
/// ([`FakeHyprland`]), never the one of whoever runs the tests.
fn builder_on(
    desktop: &str,
    label: &str,
    bus: &Bus,
    config: Option<&str>,
) -> super_engine_test_daemon::Builder {
    let path = format!(
        "{}:{}",
        bus.dir.join("bin").display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let runtime = bus.dir.join("runtime");
    std::fs::create_dir_all(&runtime).expect("runtime dir");
    let builder = common::daemon(label)
        .env("PATH", path)
        .env("XDG_CURRENT_DESKTOP", desktop)
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .env("XDG_RUNTIME_DIR", &runtime);
    let builder = if runtime.join("hypr").join(HYPR_SIGNATURE).exists() {
        builder.env("HYPRLAND_INSTANCE_SIGNATURE", HYPR_SIGNATURE)
    } else {
        builder.without("HYPRLAND_INSTANCE_SIGNATURE")
    };
    if let Some(content) = config {
        let path = config_file(&builder.home().config);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&path, content).expect("write config");
    }
    builder
}

/// Start `builder`'s daemon, and get a token for it with the `settings`
/// scope.
async fn started(builder: super_engine_test_daemon::Builder) -> (TestDaemon, String) {
    let daemon = builder.start().await;
    let token = http_client::auth_request(
        daemon.socket().to_path_buf(),
        "shortcuts portal test",
        &["settings"],
    )
    .await
    .expect("auth_request")
    .session_token;
    (daemon, token)
}

/// The daemon's config file under a test home's config.
fn config_file(config: &Path) -> PathBuf {
    config.join("super-voice/daemon.ron")
}

async fn call(daemon: &TestDaemon, token: &str, method: Method, path: &str) -> (StatusCode, Json) {
    common::request(daemon.socket(), method, path, Some(token), None).await
}

/// Each shortcut's `state` and `keys`, by id.
fn states(list: &Json) -> Vec<(String, String, String)> {
    list["shortcuts"]
        .as_array()
        .expect("shortcuts")
        .iter()
        .map(|s| {
            (
                s["id"].as_str().expect("id").to_string(),
                s["state"].as_str().expect("state").to_string(),
                s["keys"].as_str().expect("keys").to_string(),
            )
        })
        .collect()
}

fn row(id: &str, state: &str, keys: &str) -> (String, String, String) {
    (id.to_string(), state.to_string(), keys.to_string())
}

/// The shortcuts and preferred keys of the last bind.
fn last_bind(calls: &Shared) -> Vec<(String, String)> {
    calls
        .lock()
        .unwrap()
        .binds
        .last()
        .map(|(_, asked)| asked.clone())
        .unwrap_or_default()
}

fn pair(id: &str, keys: &str) -> (String, String) {
    (id.to_string(), keys.to_string())
}

/// The shortcuts KDE's shortcut service was told to forget.
fn forgotten(calls: &Shared) -> Vec<(String, String)> {
    calls.lock().unwrap().forgotten.clone()
}

// ---------- the tests --------------------------------------------------------

/// Each shortcut added is bound in a new session with the ones before it,
/// under the app's id, and one removed is left out of the next. What is bound
/// is kept in the config. On KDE, KDE's shortcut service forgets one removed.
#[tokio::test]
async fn the_portal_binds_each_shortcut_added_and_drops_one_removed() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_portal, calls) = fake_portal(&bus).await;
    let (daemon, token) = start("shortcuts-portal", &bus, None).await;

    let (status, list) = call(&daemon, &token, Method::GET, "/shortcuts").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["method"], "portal");
    assert_eq!(list["removable"], true, "KDE forgets one when asked");
    assert_eq!(
        states(&list),
        [
            row("dictate", "missing", "Super+Space"),
            row("read_aloud", "missing", "Super+Shift+Space")
        ]
    );
    assert!(
        calls.lock().unwrap().sessions.is_empty(),
        "nothing bound yet"
    );

    let (status, list) = call(&daemon, &token, Method::POST, "/shortcuts/dictate").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        states(&list),
        [
            row("dictate", "installed", "Meta+Space"),
            row("read_aloud", "missing", "Super+Shift+Space")
        ]
    );
    assert_eq!(calls.lock().unwrap().registered, ["super-voice-app"]);
    assert_eq!(last_bind(&calls), [pair("dictate", "LOGO+space")]);

    let (status, list) = call(&daemon, &token, Method::POST, "/shortcuts/read_aloud").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        states(&list),
        [
            row("dictate", "installed", "Meta+Space"),
            row("read_aloud", "installed", "Meta+Shift+Space")
        ]
    );
    assert_eq!(
        last_bind(&calls),
        [
            pair("dictate", "LOGO+space"),
            pair("read_aloud", "LOGO+SHIFT+space")
        ]
    );
    {
        let calls = calls.lock().unwrap();
        assert_eq!(calls.sessions.len(), 2);
        assert_eq!(
            calls.closed,
            calls.sessions[..1],
            "the first session is closed"
        );
    }

    let (status, list) = call(&daemon, &token, Method::DELETE, "/shortcuts/dictate").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        states(&list),
        [
            row("dictate", "missing", "Super+Space"),
            row("read_aloud", "installed", "Meta+Shift+Space")
        ]
    );
    assert_eq!(last_bind(&calls), [pair("read_aloud", "LOGO+SHIFT+space")]);
    assert_eq!(forgotten(&calls), [pair("super-voice-app", "dictate")]);
    assert_eq!(calls.lock().unwrap().kept, ["read_aloud"]);
    let config = std::fs::read_to_string(config_file(&daemon.home().config)).expect("config");
    assert!(config.contains(r#""read_aloud""#), "{config}");
    assert!(!config.contains(r#""dictate""#), "{config}");

    let (status, list) = call(&daemon, &token, Method::DELETE, "/shortcuts/read_aloud").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let calls = calls.lock().unwrap();
    assert!(calls.kept.is_empty(), "KDE has none left: {:?}", calls.kept);
    assert_eq!(
        calls.closed.len(),
        calls.sessions.len(),
        "no session is left open"
    );
    assert_eq!(calls.sessions.len(), 3, "and none is opened for nothing");
}

/// How a desktop answers its dialog's Cancel.
#[derive(Debug, Clone, Copy)]
enum Cancel {
    /// The bind ends with this response code: the portal's own for a cancel
    /// is 1, and GNOME answers 2.
    Code(u32),
    /// KDE binds the shortcut, with no keys.
    BindsNoKeys,
}

/// A shortcut the user turns down in the desktop's dialog is refused, and not
/// kept, however the desktop answers the Cancel. KDE, which binds it with no
/// keys, is told to forget it, so adding it again asks again.
#[tokio::test]
async fn a_shortcut_the_user_turns_down_is_not_kept() {
    for cancel in [Cancel::Code(1), Cancel::Code(2), Cancel::BindsNoKeys] {
        let home = tempfile::tempdir().expect("tempdir");
        let bus = Bus::start(home.path());
        let (_portal, calls) = fake_portal(&bus).await;
        match cancel {
            Cancel::Code(code) => calls.lock().unwrap().refuse = Some(code),
            Cancel::BindsNoKeys => calls.lock().unwrap().cancel_binds_no_keys = true,
        }
        let label = match cancel {
            Cancel::Code(code) => format!("shortcuts-refused-{code}"),
            Cancel::BindsNoKeys => "shortcuts-refused-no-keys".to_string(),
        };
        let (daemon, token) = start(&label, &bus, None).await;

        let (status, body) = call(&daemon, &token, Method::POST, "/shortcuts/dictate").await;
        assert_eq!(status, StatusCode::CONFLICT, "{cancel:?}: {body}");
        assert_eq!(body["error_code"], "shortcut_refused", "{cancel:?}: {body}");

        let (_, list) = call(&daemon, &token, Method::GET, "/shortcuts").await;
        assert_eq!(
            states(&list)[0],
            row("dictate", "missing", "Super+Space"),
            "{cancel:?}"
        );
        let config =
            std::fs::read_to_string(config_file(&daemon.home().config)).unwrap_or_default();
        assert!(!config.contains(r#""dictate""#), "{cancel:?}: {config}");

        if let Cancel::BindsNoKeys = cancel {
            let calls = calls.lock().unwrap();
            assert_eq!(calls.forgotten, [pair("super-voice-app", "dictate")]);
            assert!(calls.kept.is_empty(), "KDE forgot it: {:?}", calls.kept);
            assert_eq!(
                calls.closed.len(),
                calls.sessions.len(),
                "the session that bound it with no keys is closed"
            );
        }
    }
}

/// Each shortcut's `global_shortcut`, by id, `-` where there is none.
fn global_shortcuts(list: &Json) -> Vec<String> {
    list["shortcuts"]
        .as_array()
        .expect("shortcuts")
        .iter()
        .map(|s| s["global_shortcut"].as_str().unwrap_or("-").to_string())
        .collect()
}

/// A daemon on Hyprland, on a fake portal that answers as Hyprland's does.
async fn start_on_hyprland(label: &str, config: Option<&str>) -> HyprlandRig {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (portal, calls) = fake_portal(&bus).await;
    calls.lock().unwrap().hyprland = true;
    let (daemon, token) = start_on("Hyprland", label, &bus, config).await;
    HyprlandRig {
        daemon,
        token,
        calls,
        bus,
        _portal: portal,
        _home: home,
    }
}

/// What [`start_on_hyprland`] starts. The bus is dropped after the daemon.
struct HyprlandRig {
    daemon: TestDaemon,
    token: String,
    calls: Shared,
    bus: Bus,
    _portal: zbus::Connection,
    _home: tempfile::TempDir,
}

/// On Hyprland the portal binds no keys: the list says the user binds them,
/// and names each global shortcut to bind them to. A shortcut is removable:
/// one the daemon binds no more gets no more presses.
#[tokio::test]
async fn on_hyprland_the_user_binds_the_keys() {
    let rig = start_on_hyprland("shortcuts-portal-hyprland", None).await;
    let (daemon, token) = (&rig.daemon, rig.token.as_str());

    let (status, list) = call(daemon, token, Method::GET, "/shortcuts").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["user_binds_keys"], true, "{list}");

    let (status, list) = call(daemon, token, Method::POST, "/shortcuts/dictate").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["removable"], true, "{list}");
    assert_eq!(list["desktop"], "Hyprland", "{list}");
    assert_eq!(states(&list)[0], row("dictate", "installed", ""));
    assert_eq!(
        global_shortcuts(&list),
        ["super-voice-app:dictate", "super-voice-app:read_aloud"]
    );

    let (status, list) = call(daemon, token, Method::DELETE, "/shortcuts/dictate").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(states(&list)[0], row("dictate", "missing", "Super+Space"));
    // Still named after a removal: the bind in the config can go.
    assert_eq!(global_shortcuts(&list)[0], "super-voice-app:dictate");
    let calls = rig.calls.lock().unwrap();
    assert!(calls.forgotten.is_empty(), "{:?}", calls.forgotten);
}

/// Hyprland keeps a shortcut registered for the app after its session
/// closes, and leaves one bound again out of a new session's list. A
/// shortcut stays added when the other is added, when the other is removed,
/// and when it is added again.
#[tokio::test]
async fn on_hyprland_a_shortcut_bound_again_stays_added() {
    let rig = start_on_hyprland("shortcuts-portal-hyprland-rebind", None).await;
    let (daemon, token) = (&rig.daemon, rig.token.as_str());
    let both_added = [
        row("dictate", "installed", ""),
        row("read_aloud", "installed", ""),
    ];

    let (status, list) = call(daemon, token, Method::POST, "/shortcuts/dictate").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let (status, list) = call(daemon, token, Method::POST, "/shortcuts/read_aloud").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(states(&list), both_added);
    let (_, list) = call(daemon, token, Method::GET, "/shortcuts").await;
    assert_eq!(states(&list), both_added);

    // The same one again.
    let (_, list) = call(daemon, token, Method::POST, "/shortcuts/dictate").await;
    assert_eq!(states(&list), both_added);

    // The other removed.
    let (_, list) = call(daemon, token, Method::DELETE, "/shortcuts/read_aloud").await;
    assert_eq!(
        states(&list),
        [
            row("dictate", "installed", ""),
            row("read_aloud", "missing", "Super+Shift+Space"),
        ]
    );
    let (_, list) = call(daemon, token, Method::GET, "/shortcuts").await;
    assert_eq!(states(&list)[0], row("dictate", "installed", ""));

    // Each new session listed only what it registered first: the fake
    // portal answers as Hyprland's does.
    let calls = rig.calls.lock().unwrap();
    let last = calls.sessions.last().expect("a session");
    assert_eq!(
        calls.bound.get(last),
        Some(&Vec::new()),
        "{:?}",
        calls.bound
    );
}

/// A daemon that starts again within the same Hyprland session binds its
/// saved shortcuts in a new session, whose list leaves them out: they are
/// still added.
#[tokio::test]
async fn on_hyprland_saved_shortcuts_stay_added_after_a_restart() {
    let rig = start_on_hyprland("shortcuts-portal-hyprland-first", None).await;
    let (status, body) = call(&rig.daemon, &rig.token, Method::POST, "/shortcuts/dictate").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let config = std::fs::read_to_string(config_file(&rig.daemon.home().config)).expect("config");
    let HyprlandRig {
        daemon: first,
        calls,
        bus,
        _portal,
        _home,
        ..
    } = rig;
    drop(first);
    let binds_before = calls.lock().unwrap().binds.len();

    let (second, token) = start_on(
        "Hyprland",
        "shortcuts-portal-hyprland-second",
        &bus,
        Some(&config),
    )
    .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while calls.lock().unwrap().binds.len() == binds_before {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the daemon never bound its saved shortcuts"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (_, list) = call(&second, &token, Method::GET, "/shortcuts").await;
    assert_eq!(states(&list)[0], row("dictate", "installed", ""));
    assert_eq!(global_shortcuts(&list)[0], "super-voice-app:dictate");
}

/// A portal that cannot register the app's id files the shortcuts under
/// one it finds itself: the list does not name them under the app's.
#[tokio::test]
async fn on_hyprland_a_refused_app_id_is_not_named_as_the_apps() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_portal, calls) = fake_portal(&bus).await;
    {
        let mut calls = calls.lock().unwrap();
        calls.hyprland = true;
        calls.refuse_register = true;
    }
    let (daemon, token) =
        start_on("Hyprland", "shortcuts-portal-hyprland-refused", &bus, None).await;
    let (status, list) = call(&daemon, &token, Method::POST, "/shortcuts/dictate").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(states(&list)[0], row("dictate", "installed", ""));
    let named = &global_shortcuts(&list)[0];
    assert_ne!(named, "super-voice-app:dictate", "{list}");
    assert!(
        named == "-" || named.ends_with(":dictate"),
        "a global shortcut, or none: {list}"
    );
}

/// On Hyprland the daemon binds a shortcut's keys in Hyprland's config, as
/// on COSMIC: in `super-voice.lua`, which `hyprland.lua` loads with one line
/// added once, the config backed up first, and Hyprland reloaded. The list
/// shows the keys. Removing takes the bind out again.
#[tokio::test]
async fn on_hyprland_adding_binds_the_keys_in_its_config() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_portal, calls) = fake_portal(&bus).await;
    calls.lock().unwrap().hyprland = true;
    let hypr = fake_hyprland(&bus);
    let (daemon, token) =
        start_with_hyprland("shortcuts-hyprland-binds", &bus, &hypr, plain_config).await;
    let config_dir = hypr.lock().unwrap().config_dir.clone().expect("config dir");
    let main = config_dir.join("hypr/hyprland.lua");
    let ours = config_dir.join("hypr/super-voice.lua");

    let (_, list) = call(&daemon, &token, Method::GET, "/shortcuts").await;
    assert_eq!(list["user_binds_keys"], false, "{list}");
    assert_eq!(states(&list)[0], row("dictate", "missing", "Super+Space"));

    let (status, list) = call(&daemon, &token, Method::POST, "/shortcuts/dictate").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(states(&list)[0], row("dictate", "installed", "Super+Space"));
    assert_eq!(list["user_binds_keys"], false, "{list}");
    let written = std::fs::read_to_string(&ours).expect("super-voice.lua");
    assert!(
        written.contains(
            r#"hl.bind("SUPER + space", hl.dsp.global("super-voice-app:dictate"), { description = "super-voice-app:dictate" })"#
        ),
        "{written}"
    );
    let loaded = std::fs::read_to_string(&main).expect("hyprland.lua");
    assert!(loaded.starts_with(HYPR_CONFIG), "{loaded}");
    assert!(
        loaded.ends_with("pcall(require, \"super-voice\")\n"),
        "{loaded}"
    );
    assert_eq!(
        std::fs::read_to_string(config_dir.join("hypr/hyprland.lua.before-super-voice"))
            .expect("backup"),
        HYPR_CONFIG
    );
    assert!(hypr.lock().unwrap().reloads >= 1);

    // The other one: the config loads the file once still.
    let (_, list) = call(&daemon, &token, Method::POST, "/shortcuts/read_aloud").await;
    assert_eq!(
        states(&list),
        [
            row("dictate", "installed", "Super+Space"),
            row("read_aloud", "installed", "Super+Shift+Space"),
        ]
    );
    let loaded = std::fs::read_to_string(&main).expect("hyprland.lua");
    assert_eq!(loaded.matches("super-voice").count(), 2, "{loaded}");

    let (status, list) = call(&daemon, &token, Method::DELETE, "/shortcuts/dictate").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(states(&list)[0], row("dictate", "missing", "Super+Space"));
    let written = std::fs::read_to_string(&ours).expect("super-voice.lua");
    assert!(!written.contains(":dictate"), "{written}");
    assert!(written.contains(":read_aloud"), "{written}");
}

/// Keys another bind holds are not taken: nothing is written, nothing is
/// bound through the portal, and the list says they are taken.
#[tokio::test]
async fn on_hyprland_keys_another_bind_holds_are_not_taken() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_portal, calls) = fake_portal(&bus).await;
    calls.lock().unwrap().hyprland = true;
    let hypr = fake_hyprland(&bus);
    hypr.lock().unwrap().others.push(serde_json::json!({
        "modmask": 64, "key": "space", "keycode": 0, "submap": "", "mouse": false,
        "dispatcher": "HL.Dispatcher(exec_cmd)", "arg": "3", "description": "",
    }));
    let (daemon, token) =
        start_with_hyprland("shortcuts-hyprland-taken", &bus, &hypr, plain_config).await;
    let config_dir = hypr.lock().unwrap().config_dir.clone().expect("config dir");

    let (_, list) = call(&daemon, &token, Method::GET, "/shortcuts").await;
    assert_eq!(states(&list)[0], row("dictate", "taken", "Super+Space"));
    let (status, body) = call(&daemon, &token, Method::POST, "/shortcuts/dictate").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error_code"], "shortcut_keys_taken", "{body}");
    assert!(calls.lock().unwrap().binds.is_empty(), "nothing bound");
    assert!(!config_dir.join("hypr/super-voice.lua").exists());
    assert_eq!(
        std::fs::read_to_string(config_dir.join("hypr/hyprland.lua")).expect("config"),
        HYPR_CONFIG
    );
    // Its own keys free, Read aloud is added.
    let (status, list) = call(&daemon, &token, Method::POST, "/shortcuts/read_aloud").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        states(&list)[1],
        row("read_aloud", "installed", "Super+Shift+Space")
    );
}

/// A config that is a link, as into a dotfiles repository, is left alone:
/// the shortcut is bound through the portal, and the list says the user
/// binds the keys, with the line to paste.
#[tokio::test]
async fn on_hyprland_a_linked_config_is_left_alone() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_portal, calls) = fake_portal(&bus).await;
    calls.lock().unwrap().hyprland = true;
    let hypr = fake_hyprland(&bus);
    let dotfiles = home.path().join("dotfiles-hyprland.lua");
    std::fs::write(&dotfiles, HYPR_CONFIG).expect("dotfiles");
    let link_to = dotfiles.clone();
    let (daemon, token) = start_with_hyprland("shortcuts-hyprland-link", &bus, &hypr, |main| {
        std::os::unix::fs::symlink(&link_to, main).expect("symlink");
    })
    .await;
    let config_dir = hypr.lock().unwrap().config_dir.clone().expect("config dir");

    let (status, list) = call(&daemon, &token, Method::POST, "/shortcuts/dictate").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["user_binds_keys"], true, "{list}");
    assert_eq!(states(&list)[0], row("dictate", "installed", ""));
    assert!(
        list["shortcuts"][0]["config_line"]
            .as_str()
            .is_some_and(|line| line.contains("super-voice-app:dictate")),
        "{list}"
    );
    let main = config_dir.join("hypr/hyprland.lua");
    assert!(main.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read_to_string(&dotfiles).unwrap(), HYPR_CONFIG);
    assert!(!config_dir.join("hypr/super-voice.lua").exists());
    assert_eq!(
        calls.lock().unwrap().binds.len(),
        1,
        "bound through the portal"
    );
}

/// A bind Hyprland does not take after the reload is put back: the config
/// as it was, and no file of Super Voice's.
#[tokio::test]
async fn on_hyprland_a_bind_hyprland_does_not_take_is_put_back() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_portal, calls) = fake_portal(&bus).await;
    calls.lock().unwrap().hyprland = true;
    let hypr = fake_hyprland(&bus);
    hypr.lock().unwrap().ignore_reload = true;
    let (daemon, token) =
        start_with_hyprland("shortcuts-hyprland-ignored", &bus, &hypr, plain_config).await;
    let config_dir = hypr.lock().unwrap().config_dir.clone().expect("config dir");

    let (status, list) = call(&daemon, &token, Method::POST, "/shortcuts/dictate").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(states(&list)[0], row("dictate", "installed", ""));
    assert_eq!(
        std::fs::read_to_string(config_dir.join("hypr/hyprland.lua")).expect("config"),
        HYPR_CONFIG
    );
    assert!(!config_dir.join("hypr/super-voice.lua").exists());
}

/// On GNOME, removing a shortcut takes it out of GNOME's record of the app's
/// shortcuts, which GNOME's Settings lists, and leaves the other there.
/// Removing the last resets the record, as Settings' "Remove All Shortcuts"
/// does.
#[tokio::test]
async fn on_gnome_removing_a_shortcut_takes_it_out_of_gnomes_record() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_portal, _calls) = fake_portal(&bus).await;
    let (daemon, token) = start_on("GNOME", "shortcuts-gnome-record", &bus, None).await;
    for id in ["dictate", "read_aloud"] {
        let (status, list) = call(&daemon, &token, Method::POST, &format!("/shortcuts/{id}")).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(list["removable"], true, "{list}");
    }
    // GNOME's record of them, as GNOME keeps it after the binds.
    let dictate = "('dictate', {'shortcuts': <['<Super>space']>, 'description': <'Dictate'>})";
    let read =
        "('read_aloud', {'shortcuts': <['<Shift><Super>space']>, 'description': <'Read aloud'>})";
    bus.set_gsettings("shortcuts", &format!("[{dictate}, {read}]"));

    let (status, list) = call(&daemon, &token, Method::DELETE, "/shortcuts/dictate").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(states(&list)[0], row("dictate", "missing", "Super+Space"));
    assert_eq!(bus.gsettings("shortcuts"), format!("[{read}]"));

    let (status, list) = call(&daemon, &token, Method::DELETE, "/shortcuts/read_aloud").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert!(
        !bus.dir.join("gsettings/shortcuts").exists(),
        "the record is reset"
    );
}

/// A daemon binds the shortcuts in its config as it starts, with no client
/// asking: the portal kept them only while the last one held them.
#[tokio::test]
async fn saved_shortcuts_are_bound_again_at_start() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_portal, calls) = fake_portal(&bus).await;

    // A config with read aloud saved, as a daemon before this one left it.
    let (first, token) = start("shortcuts-portal-saved", &bus, None).await;
    let (status, body) = call(&first, &token, Method::POST, "/shortcuts/read_aloud").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let config = std::fs::read_to_string(config_file(&first.home().config)).expect("config");
    drop(first);
    let binds_before = calls.lock().unwrap().binds.len();

    let (second, token) = start("shortcuts-portal-restart", &bus, Some(&config)).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while calls.lock().unwrap().binds.len() == binds_before {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the daemon never bound its saved shortcuts"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(last_bind(&calls), [pair("read_aloud", "LOGO+SHIFT+space")]);

    let (_, list) = call(&second, &token, Method::GET, "/shortcuts").await;
    assert_eq!(
        states(&list)[1],
        row("read_aloud", "installed", "Meta+Shift+Space")
    );
}

/// Shortcuts added on one desktop are that desktop's. A daemon starting on
/// another binds none of them, so that desktop asks the user nothing, and
/// they are kept for the first one.
#[tokio::test]
async fn shortcuts_added_on_one_desktop_are_not_bound_on_another() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_portal, calls) = fake_portal(&bus).await;

    let (first, token) = start("shortcuts-portal-on-kde", &bus, None).await;
    let (status, body) = call(&first, &token, Method::POST, "/shortcuts/dictate").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let config = std::fs::read_to_string(config_file(&first.home().config)).expect("config");
    drop(first);
    let sessions_before = calls.lock().unwrap().sessions.len();

    let (second, token) = start_on("GNOME", "shortcuts-portal-on-gnome", &bus, Some(&config)).await;
    let (_, list) = call(&second, &token, Method::GET, "/shortcuts").await;
    assert_eq!(states(&list)[0], row("dictate", "missing", "Super+Space"));
    // The bind at a start runs in the background: give it its chance.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        calls.lock().unwrap().sessions.len(),
        sessions_before,
        "nothing is bound on GNOME, so GNOME asks nothing"
    );
    let config = std::fs::read_to_string(config_file(&second.home().config)).expect("config");
    assert!(config.contains(r#""KDE""#), "{config}");
    assert!(config.contains(r#""dictate""#), "{config}");
}

/// A shortcut the user removed in the desktop's settings while the daemon
/// was off is not bound again at the next start: it is forgotten, and the
/// page offers to add it. One the desktop still has is bound again.
#[tokio::test]
async fn a_shortcut_removed_in_the_desktop_is_offered_again() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_portal, calls) = fake_portal(&bus).await;

    let (first, token) = start("shortcuts-portal-removed", &bus, None).await;
    for id in ["dictate", "read_aloud"] {
        let (status, body) = call(&first, &token, Method::POST, &format!("/shortcuts/{id}")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let config = std::fs::read_to_string(config_file(&first.home().config)).expect("config");
    drop(first);
    // The user removes dictation in the desktop's settings.
    calls.lock().unwrap().kept.retain(|id| id != "dictate");
    let binds_before = calls.lock().unwrap().binds.len();

    let (second, token) = start("shortcuts-portal-removed-restart", &bus, Some(&config)).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while calls.lock().unwrap().binds.len() == binds_before {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the daemon never bound the shortcut the desktop kept"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(last_bind(&calls), [pair("read_aloud", "LOGO+SHIFT+space")]);

    let (_, list) = call(&second, &token, Method::GET, "/shortcuts").await;
    assert_eq!(
        states(&list),
        [
            row("dictate", "missing", "Super+Space"),
            row("read_aloud", "installed", "Meta+Shift+Space")
        ]
    );
    // The daemon forgets it in its config once it has bound the rest, a
    // moment after the bind above: wait for the write rather than race it.
    let file = config_file(&second.home().config);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let config = std::fs::read_to_string(&file).expect("config");
        if !config.contains(r#""dictate""#) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the daemon never forgot the shortcut the desktop removed: {config}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// GNOME switches the input source on Super Voice's keys. Adding a shortcut
/// there takes its keys from that first, so the bind gets them, and removing
/// it gives them back. One turned down gives them back too, and keys the
/// user freed are never put back.
#[tokio::test]
async fn on_gnome_a_shortcut_takes_its_keys_from_input_source_switching() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_portal, calls) = fake_portal(&bus).await;
    calls.lock().unwrap().watch_switch = Some(bus.dir.join("gsettings/switch-input-source"));
    let (daemon, token) = start_on("GNOME", "shortcuts-gnome-keys", &bus, None).await;

    let (status, body) = call(&daemon, &token, Method::POST, "/shortcuts/dictate").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(bus.gsettings("switch-input-source"), "['XF86Keyboard']");
    assert_eq!(
        calls
            .lock()
            .unwrap()
            .switch_at_bind
            .last()
            .map(String::as_str),
        Some("['XF86Keyboard']"),
        "the keys are taken before the bind"
    );
    assert_eq!(
        bus.gsettings("switch-input-source-backward"),
        SWITCH_BACKWARD_DEFAULT
    );

    calls.lock().unwrap().refuse = Some(2);
    let (status, body) = call(&daemon, &token, Method::POST, "/shortcuts/read_aloud").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        bus.gsettings("switch-input-source-backward"),
        SWITCH_BACKWARD_DEFAULT,
        "turned down, its keys are given back"
    );
    calls.lock().unwrap().refuse = None;

    let (status, body) = call(&daemon, &token, Method::DELETE, "/shortcuts/dictate").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(bus.gsettings("switch-input-source"), SWITCH_DEFAULT);

    // The user freed Super+Shift+Space: it stays free.
    bus.set_gsettings("switch-input-source-backward", "['<Shift>XF86Keyboard']");
    for method in [Method::POST, Method::DELETE] {
        let (status, body) = call(&daemon, &token, method, "/shortcuts/read_aloud").await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    assert_eq!(
        bus.gsettings("switch-input-source-backward"),
        "['<Shift>XF86Keyboard']"
    );
}

/// Off GNOME, GNOME's settings are left alone.
#[tokio::test]
async fn off_gnome_its_keys_are_left_alone() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_portal, _calls) = fake_portal(&bus).await;
    let (daemon, token) = start("shortcuts-kde-keys", &bus, None).await;

    let (status, body) = call(&daemon, &token, Method::POST, "/shortcuts/dictate").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(bus.gsettings("switch-input-source"), SWITCH_DEFAULT);
}

/// A press and a release reach the session's caller as the shortcut's id,
/// and only those on its own session do.
#[tokio::test]
async fn a_press_and_release_on_the_session_are_handed_on() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (portal, calls) = fake_portal(&bus).await;

    let (event, mut events) = tokio::sync::mpsc::unbounded_channel();
    let up = event.clone();
    let session = Session::open(
        bus.connect().await,
        move |id| {
            let _ = event.send(("pressed", id));
        },
        move |id| {
            let _ = up.send(("released", id));
        },
    )
    .await
    .expect("open");
    let bound = session.bind(&[ShortcutId::ReadAloud]).await.expect("bind");
    assert_eq!(bound.len(), 1);
    let ours = calls.lock().unwrap().sessions[0].clone();
    let ours = || ObjectPath::try_from(ours.as_str()).unwrap();

    let emitter = SignalEmitter::new(&portal, PORTAL_PATH).expect("emitter");
    let other = ObjectPath::try_from("/org/freedesktop/portal/desktop/session/1_1/other").unwrap();
    GlobalShortcuts::activated(&emitter, other.clone(), "dictate", 0, HashMap::new())
        .await
        .expect("emit");
    GlobalShortcuts::deactivated(&emitter, other, "dictate", 0, HashMap::new())
        .await
        .expect("emit");
    GlobalShortcuts::activated(&emitter, ours(), "read_aloud", 0, HashMap::new())
        .await
        .expect("emit");
    GlobalShortcuts::deactivated(&emitter, ours(), "read_aloud", 0, HashMap::new())
        .await
        .expect("emit");

    let mut next = async || {
        tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("an event arrives")
            .expect("the channel is open")
    };
    assert_eq!(
        next().await,
        ("pressed", ShortcutId::ReadAloud),
        "the other session's press is not ours"
    );
    assert_eq!(next().await, ("released", ShortcutId::ReadAloud));
}

/// A shortcut held is one press, though GNOME says `Activated` again for
/// each key repeat until the keys come up. A press after it came up is a
/// press again. A take the press started, waiting for its keys to come up,
/// hears the release, not the repeats as presses again.
#[tokio::test]
async fn a_held_shortcut_is_one_press() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (portal, calls) = fake_portal(&bus).await;

    let held = Arc::new(Held::default());
    // A desktop that has told a release before, so a take waits for one.
    held.released(ShortcutId::ReadAloud);
    let (event, mut events) = tokio::sync::mpsc::unbounded_channel();
    let up = event.clone();
    let (down_held, up_held) = (Arc::clone(&held), Arc::clone(&held));
    let session = Session::open(
        bus.connect().await,
        move |id| {
            down_held.pressed(id);
            let _ = event.send(("pressed", id));
        },
        move |id| {
            up_held.released(id);
            let _ = up.send(("released", id));
        },
    )
    .await
    .expect("open");
    session.bind(&[ShortcutId::Dictate]).await.expect("bind");
    let ours = calls.lock().unwrap().sessions[0].clone();
    let ours = ObjectPath::try_from(ours.as_str()).unwrap();
    let emitter = SignalEmitter::new(&portal, PORTAL_PATH).expect("emitter");
    let activated = async |at: u64| {
        GlobalShortcuts::activated(&emitter, ours.clone(), "dictate", at, HashMap::new())
            .await
            .expect("emit");
    };
    let deactivated = async |at: u64| {
        GlobalShortcuts::deactivated(&emitter, ours.clone(), "dictate", at, HashMap::new())
            .await
            .expect("emit");
    };
    let mut next = async || {
        tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("an event arrives")
            .expect("the channel is open")
    };

    // Held: the press, GNOME's repeat delay, then a repeat every 30 ms.
    activated(0).await;
    assert_eq!(next().await, ("pressed", ShortcutId::Dictate), "the press");
    let press = held
        .take(ShortcutId::Dictate, Instant::now())
        .expect("the take starts from the press");
    let (release, ()) = tokio::join!(
        held.released_by(press, press.down() + Duration::from_secs(10)),
        async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            for at in (500..1000).step_by(30) {
                activated(at).await;
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
            deactivated(1000).await;
        }
    );
    assert!(
        matches!(release, Release::Up(_)),
        "the take hears the release, not a press again: {release:?}"
    );
    // Then a tap.
    activated(1500).await;
    deactivated(1600).await;

    let mut got = vec![("pressed", ShortcutId::Dictate)];
    for _ in 0..3 {
        got.push(next().await);
    }
    // The tap's release came after every repeat, so none is still on its way.
    tokio::time::sleep(Duration::from_millis(100)).await;
    while let Ok(event) = events.try_recv() {
        got.push(event);
    }
    assert_eq!(
        got,
        [
            ("pressed", ShortcutId::Dictate),
            ("released", ShortcutId::Dictate),
            ("pressed", ShortcutId::Dictate),
            ("released", ShortcutId::Dictate),
        ],
        "the hold, then the tap"
    );
}
