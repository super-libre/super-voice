// SPDX-License-Identifier: GPL-3.0-only
//! `POST /tts/speak/read` through the desktop portal, end to end: a real
//! daemon on a session with no data-control protocol, as on GNOME, and a fake
//! portal on a session bus of their own. The fake answers `RemoteDesktop`
//! and `Clipboard` the way GNOME's portal does, or KDE's, and plays the
//! focused app: Ctrl+Insert, with Insert pressed by its keycode, copies its
//! selection.
//!
//! The daemon's `WAYLAND_DISPLAY` names no compositor, so it reads nobody's
//! real clipboard, and the bus is a `dbus-daemon` with a config of the
//! test's own and no service directories, so no call reaches a real portal.
//!
//! No text to speech model is loaded, so text that was read ends at
//! `model_not_loaded`, and text too long to speak at `text_too_long`: the
//! two answers tell what was read without a model.

#![cfg(target_os = "linux")]

mod common;

use common::{Method, StatusCode, TestDaemon};
use serde_json::Value as Json;
use std::collections::HashMap;
use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use super_voice_shared::daemon::http_client;
use zbus::message::Header;
use zbus::zvariant::{ObjectPath, OwnedFd, OwnedObjectPath, OwnedValue, Value};

const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const CLIPBOARD_IFACE: &str = "org.freedesktop.portal.Clipboard";
const TEXT: &str = "text/plain;charset=utf-8";
const CONTROL_L: i32 = 0xFFE3;
/// `KEY_INSERT`, by evdev keycode.
const INSERT: i32 = 110;

/// A key the daemon pressed, and how it named it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    Keysym(i32),
    Keycode(i32),
}

/// More than one utterance may be: a read that gets it answers
/// `text_too_long`, which nothing else does.
fn too_long() -> String {
    "a".repeat(50_001)
}

// ---------- a session bus of the test's own ---------------------------------

/// A `dbus-daemon` that only this test is on. Stopped when dropped.
struct Bus {
    child: std::process::Child,
    address: String,
}

impl Bus {
    fn start(dir: &Path) -> Self {
        std::fs::create_dir_all(dir).expect("bus dir");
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
        }
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---------- the fake desktop ------------------------------------------------

/// Who owns the clipboard.
#[derive(Clone)]
enum Owner {
    /// An app, with its content by type.
    App(Vec<(String, Vec<u8>)>),
    /// The daemon's session, after it put the clipboard back.
    Session,
}

/// What the fake desktop was asked, and what it holds.
#[derive(Default)]
struct Desktop {
    /// The daemon's unique name, where the clipboard's signals go.
    daemon: Option<String>,
    registered: Vec<String>,
    /// Each portal method called, in order.
    calls: Vec<String>,
    sessions: Vec<String>,
    closed: Vec<String>,
    /// Whether the user leaves the dialog's clipboard switch on.
    allow_clipboard: bool,
    /// Whether the desktop says who owns the clipboard as a session starts.
    /// GNOME's first word can be lost, so a test may leave it out.
    owner_at_start: bool,
    /// Whether that word comes after the answer to `Start`, as it did on a
    /// real GNOME.
    owner_after_start: bool,
    /// Whether the portal acts as KDE's (Plasma 6.8): it never answers a
    /// `SelectionRead` of a type nobody offers, an empty clipboard included.
    /// It never says who owns the clipboard as a session starts either; a
    /// KDE test leaves `owner_at_start` off.
    kde: bool,
    clipboard: Option<Owner>,
    /// What the focused app copies on Ctrl+Insert, if anything is selected.
    selection: Option<String>,
    control_down: bool,
    keys: Vec<(Key, u32)>,
    /// The types of each `SetSelection`.
    offered: Vec<Vec<String>>,
    /// The read end of each `SelectionWrite`'s pipe, by serial, and what
    /// came through it once the daemon said it was done.
    handovers: HashMap<u32, std::io::PipeReader>,
    pasted: HashMap<u32, (bool, Vec<u8>)>,
}

type Shared = Arc<Mutex<Desktop>>;

fn option<T: TryFrom<OwnedValue>>(options: &HashMap<String, OwnedValue>, key: &str) -> Option<T> {
    options
        .get(key)
        .and_then(|v| T::try_from(v.try_clone().ok()?).ok())
}

fn sender_part(header: &Header<'_>) -> String {
    header
        .sender()
        .expect("a sender")
        .trim_start_matches(':')
        .replace('.', "_")
}

fn request_path(header: &Header<'_>, options: &HashMap<String, OwnedValue>) -> String {
    format!(
        "{PORTAL_PATH}/request/{}/{}",
        sender_part(header),
        option::<String>(options, "handle_token").expect("a handle_token")
    )
}

/// Answer the request at `path`, before the call returns: the client listens
/// before it calls.
async fn respond(
    conn: &zbus::Connection,
    header: &Header<'_>,
    path: &str,
    results: HashMap<String, Value<'static>>,
) {
    conn.emit_signal(
        header.sender().map(|sender| sender.as_str()),
        path,
        "org.freedesktop.portal.Request",
        "Response",
        &(0u32, results),
    )
    .await
    .expect("emit Response");
}

/// Tell the daemon the clipboard has a new owner.
async fn owner_changed(
    conn: &zbus::Connection,
    daemon: &str,
    session: &str,
    types: Vec<String>,
    ours: bool,
) {
    let mut options = HashMap::<&str, Value<'_>>::new();
    options.insert("mime_types", Value::from(types));
    options.insert("session_is_owner", Value::from(ours));
    conn.emit_signal(
        Some(daemon),
        PORTAL_PATH,
        CLIPBOARD_IFACE,
        "SelectionOwnerChanged",
        &(ObjectPath::try_from(session).expect("a path"), options),
    )
    .await
    .expect("emit SelectionOwnerChanged");
}

fn types_of(content: &[(String, Vec<u8>)]) -> Vec<String> {
    content.iter().map(|(kind, _)| kind.clone()).collect()
}

/// Content an app copies text as.
fn copied(text: &str) -> Vec<(String, Vec<u8>)> {
    vec![
        (TEXT.to_string(), text.as_bytes().to_vec()),
        ("text/plain".to_string(), text.as_bytes().to_vec()),
    ]
}

struct Registry(Shared);

#[zbus::interface(name = "org.freedesktop.host.portal.Registry")]
impl Registry {
    fn register(
        &self,
        app_id: String,
        _options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
    ) {
        let mut desktop = self.0.lock().unwrap();
        desktop.registered.push(app_id);
        desktop.daemon = header.sender().map(ToString::to_string);
    }
}

struct RemoteDesktop(Shared);

/// `spawn = false`: calls are handled in the order they come, as the portal
/// does, or a key release could overtake its press.
#[zbus::interface(name = "org.freedesktop.portal.RemoteDesktop", spawn = false)]
impl RemoteDesktop {
    async fn create_session(
        &self,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
        let request = request_path(&header, &options);
        let session = format!(
            "{PORTAL_PATH}/session/{}/{}",
            sender_part(&header),
            option::<String>(&options, "session_handle_token").expect("a session token")
        );
        conn.object_server()
            .at(
                session.as_str(),
                Session {
                    desktop: Arc::clone(&self.0),
                    path: session.clone(),
                },
            )
            .await?;
        {
            let mut desktop = self.0.lock().unwrap();
            desktop.calls.push("CreateSession".into());
            desktop.sessions.push(session.clone());
        }
        let mut results = HashMap::new();
        results.insert("session_handle".to_string(), Value::from(session));
        respond(conn, &header, &request, results).await;
        Ok(OwnedObjectPath::try_from(request).expect("path"))
    }

    async fn select_devices(
        &self,
        _session: OwnedObjectPath,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
        let request = request_path(&header, &options);
        self.0.lock().unwrap().calls.push("SelectDevices".into());
        respond(conn, &header, &request, HashMap::new()).await;
        Ok(OwnedObjectPath::try_from(request).expect("path"))
    }

    async fn start(
        &self,
        session: OwnedObjectPath,
        _parent_window: String,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
        let request = request_path(&header, &options);
        let (asked, allowed, say_owner, after, owner, daemon) = {
            let mut desktop = self.0.lock().unwrap();
            desktop.calls.push("Start".into());
            let asked = desktop.calls.iter().any(|c| c == "RequestClipboard");
            (
                asked,
                asked && desktop.allow_clipboard,
                desktop.owner_at_start,
                desktop.owner_after_start,
                desktop.clipboard.clone(),
                desktop.daemon.clone().expect("the daemon registered"),
            )
        };
        // GNOME says who owns the clipboard as it enables it, which reaches
        // the client before or after the answer to `Start`.
        let first_word = match owner {
            Some(Owner::App(content)) if allowed && say_owner => Some(types_of(&content)),
            _ => None,
        };
        if let Some(types) = first_word.clone().filter(|_| !after) {
            owner_changed(conn, &daemon, session.as_str(), types, false).await;
        }
        let mut results = HashMap::new();
        results.insert("devices".to_string(), Value::from(1u32));
        if asked {
            results.insert("clipboard_enabled".to_string(), Value::from(allowed));
        }
        respond(conn, &header, &request, results).await;
        if let Some(types) = first_word.filter(|_| after) {
            owner_changed(conn, &daemon, session.as_str(), types, false).await;
        }
        Ok(OwnedObjectPath::try_from(request).expect("path"))
    }

    /// Control, by keysym, as the daemon presses it.
    fn notify_keyboard_keysym(
        &self,
        _session: OwnedObjectPath,
        _options: HashMap<String, OwnedValue>,
        keysym: i32,
        state: u32,
    ) {
        let mut desktop = self.0.lock().unwrap();
        desktop.keys.push((Key::Keysym(keysym), state));
        if keysym == CONTROL_L {
            desktop.control_down = state == 1;
        }
    }

    /// Insert, by evdev keycode: with Control down the focused app copies
    /// its selection.
    async fn notify_keyboard_keycode(
        &self,
        session: OwnedObjectPath,
        _options: HashMap<String, OwnedValue>,
        keycode: i32,
        state: u32,
        #[zbus(connection)] conn: &zbus::Connection,
    ) {
        let copy = {
            let mut desktop = self.0.lock().unwrap();
            desktop.keys.push((Key::Keycode(keycode), state));
            if keycode == INSERT && state == 1 && desktop.control_down {
                desktop.selection.clone().map(|text| {
                    let content = copied(&text);
                    desktop.clipboard = Some(Owner::App(content.clone()));
                    (content, desktop.daemon.clone().expect("the daemon"))
                })
            } else {
                None
            }
        };
        if let Some((content, daemon)) = copy {
            owner_changed(conn, &daemon, session.as_str(), types_of(&content), false).await;
        }
    }

    #[zbus(property)]
    fn available_device_types(&self) -> u32 {
        1
    }
}

struct Clipboard(Shared);

/// Each call on a task of its own: a read KDE's portal leaves unanswered
/// must not hold up the calls after it.
#[zbus::interface(name = "org.freedesktop.portal.Clipboard")]
impl Clipboard {
    fn request_clipboard(&self, _session: OwnedObjectPath, _options: HashMap<String, OwnedValue>) {
        self.0.lock().unwrap().calls.push("RequestClipboard".into());
    }

    async fn selection_read(
        &self,
        _session: OwnedObjectPath,
        mime_type: String,
    ) -> zbus::fdo::Result<OwnedFd> {
        let content = {
            let mut desktop = self.0.lock().unwrap();
            desktop.calls.push(format!("SelectionRead {mime_type}"));
            let offered = match &desktop.clipboard {
                Some(Owner::App(content)) => content
                    .iter()
                    .find(|(kind, _)| *kind == mime_type)
                    .map(|(_, bytes)| bytes.clone()),
                _ => None,
            };
            match (&desktop.clipboard, offered) {
                (_, Some(bytes)) => Some(bytes),
                (Some(Owner::Session), None) => {
                    return Err(zbus::fdo::Error::Failed(
                        "Tried to read own selection".into(),
                    ));
                }
                // KDE's portal leaves the call without an answer.
                (_, None) if desktop.kde => None,
                (Some(Owner::App(_)), None) => Some(Vec::new()),
                (None, None) => {
                    return Err(zbus::fdo::Error::Failed(
                        "No selection owner available".into(),
                    ));
                }
            }
        };
        let Some(content) = content else {
            return std::future::pending().await;
        };
        let (reader, mut writer) = std::io::pipe().expect("a pipe");
        // On a thread of its own, as an app writes: the content may be more
        // than the pipe holds until the daemon reads.
        std::thread::spawn(move || {
            let _ = writer.write_all(&content);
        });
        Ok(OwnedFd::from(std::os::fd::OwnedFd::from(reader)))
    }

    async fn set_selection(
        &self,
        session: OwnedObjectPath,
        options: HashMap<String, OwnedValue>,
        #[zbus(connection)] conn: &zbus::Connection,
    ) {
        let types: Vec<String> = option(&options, "mime_types").expect("mime_types");
        let daemon = {
            let mut desktop = self.0.lock().unwrap();
            desktop.calls.push("SetSelection".into());
            desktop.offered.push(types.clone());
            desktop.clipboard = Some(Owner::Session);
            desktop.daemon.clone().expect("the daemon")
        };
        owner_changed(conn, &daemon, session.as_str(), types, true).await;
    }

    fn selection_write(&self, _session: OwnedObjectPath, serial: u32) -> OwnedFd {
        let (reader, writer) = std::io::pipe().expect("a pipe");
        self.0.lock().unwrap().handovers.insert(serial, reader);
        OwnedFd::from(std::os::fd::OwnedFd::from(writer))
    }

    fn selection_write_done(&self, _session: OwnedObjectPath, serial: u32, success: bool) {
        let mut desktop = self.0.lock().unwrap();
        let mut bytes = Vec::new();
        if let Some(mut reader) = desktop.handovers.remove(&serial) {
            reader.read_to_end(&mut bytes).expect("read the handover");
        }
        desktop.pasted.insert(serial, (success, bytes));
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

struct Session {
    desktop: Shared,
    path: String,
}

#[zbus::interface(name = "org.freedesktop.portal.Session")]
impl Session {
    fn close(&self) {
        self.desktop.lock().unwrap().closed.push(self.path.clone());
    }
}

async fn fake_desktop(bus: &Bus, desktop: Desktop) -> (zbus::Connection, Shared) {
    let shared = Arc::new(Mutex::new(desktop));
    let conn = zbus::connection::Builder::address(bus.address.as_str())
        .expect("address")
        .name("org.freedesktop.portal.Desktop")
        .expect("name")
        .serve_at(PORTAL_PATH, Registry(Arc::clone(&shared)))
        .expect("registry")
        .serve_at(PORTAL_PATH, RemoteDesktop(Arc::clone(&shared)))
        .expect("remote desktop")
        .serve_at(PORTAL_PATH, Clipboard(Arc::clone(&shared)))
        .expect("clipboard")
        .build()
        .await
        .expect("serve the fake portal");
    (conn, shared)
}

/// A desktop whose clipboard holds `clipboard`, owned by an app.
fn desktop_with(clipboard: &str) -> Desktop {
    Desktop {
        allow_clipboard: true,
        owner_at_start: true,
        clipboard: Some(Owner::App(copied(clipboard))),
        ..Desktop::default()
    }
}

/// A desktop whose portal acts as KDE's (see [`Desktop::kde`]), its
/// clipboard owned by `clipboard`, or by nothing.
fn kde_with(clipboard: Option<Owner>) -> Desktop {
    Desktop {
        allow_clipboard: true,
        kde: true,
        clipboard,
        ..Desktop::default()
    }
}

// ---------- the daemon -------------------------------------------------------

/// A daemon on `bus`, reading through `method`, with a token for it.
async fn start(label: &str, bus: &Bus, method: &str) -> (TestDaemon, String) {
    let daemon = common::daemon(label)
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        // No compositor: the daemon must not read the clipboard of whoever
        // runs the test, and finds no data-control protocol, as on GNOME.
        .env("WAYLAND_DISPLAY", "/nonexistent/super-voice-test-wayland")
        .without("WAYLAND_SOCKET")
        .without("XDG_CURRENT_DESKTOP")
        .start()
        .await;
    let token = http_client::auth_request(
        daemon.socket().to_path_buf(),
        "read aloud portal test",
        &["speak", "settings"],
    )
    .await
    .expect("auth_request")
    .session_token;
    let (status, body) = common::request(
        daemon.socket(),
        Method::POST,
        "/settings/read_method",
        Some(&token),
        Some(&serde_json::json!({ "method": method })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    (daemon, token)
}

async fn read_aloud(daemon: &TestDaemon, token: &str) -> (StatusCode, Json) {
    common::request(
        daemon.socket(),
        Method::POST,
        "/tts/speak/read",
        Some(token),
        None,
    )
    .await
}

/// Paste: the desktop asks the daemon, which owns the clipboard, for its
/// content as `mime_type`. Answers whether it said it handed it over, and
/// what came.
async fn paste(
    conn: &zbus::Connection,
    desktop: &Shared,
    mime_type: &str,
    serial: u32,
) -> (bool, Vec<u8>) {
    let (daemon, session) = {
        let desktop = desktop.lock().unwrap();
        (
            desktop.daemon.clone().expect("the daemon"),
            desktop.sessions.last().cloned().expect("a session"),
        )
    };
    conn.emit_signal(
        Some(daemon.as_str()),
        PORTAL_PATH,
        CLIPBOARD_IFACE,
        "SelectionTransfer",
        &(
            ObjectPath::try_from(session.as_str()).expect("a path"),
            mime_type,
            serial,
        ),
    )
    .await
    .expect("emit SelectionTransfer");
    for _ in 0..500 {
        if let Some(pasted) = desktop.lock().unwrap().pasted.remove(&serial) {
            return pasted;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the daemon never answered the paste");
}

fn position(calls: &[String], call: &str) -> usize {
    calls
        .iter()
        .position(|c| c == call)
        .unwrap_or_else(|| panic!("no {call} in {calls:?}"))
}

// ---------- the tests --------------------------------------------------------

/// The selection is copied with Ctrl+Insert through the one session, which asked
/// for the clipboard before it started, and the clipboard is put back: the
/// session then hands what it held before to whoever pastes.
#[tokio::test]
async fn the_selection_is_copied_and_the_clipboard_put_back() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (conn, desktop) = fake_desktop(
        &bus,
        Desktop {
            selection: Some(too_long()),
            ..desktop_with("Copied before.")
        },
    )
    .await;
    let (daemon, token) = start("read-portal-selection", &bus, "selection").await;

    let (status, body) = read_aloud(&daemon, &token).await;
    assert_eq!(body["error_code"], "text_too_long", "{body}");
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (calls, keys, offered, registered) = {
        let desktop = desktop.lock().unwrap();
        (
            desktop.calls.clone(),
            desktop.keys.clone(),
            desktop.offered.clone(),
            desktop.registered.clone(),
        )
    };
    assert_eq!(registered, ["super-voice-app"]);
    assert!(
        position(&calls, "RequestClipboard") < position(&calls, "Start"),
        "{calls:?}"
    );
    assert_eq!(
        keys,
        [
            (Key::Keysym(CONTROL_L), 1),
            (Key::Keycode(INSERT), 1),
            (Key::Keycode(INSERT), 0),
            (Key::Keysym(CONTROL_L), 0),
        ],
        "Ctrl+Insert, Control by keysym and Insert by keycode, and nothing else"
    );
    // What it held is read before the copy, the copy after it.
    assert!(
        position(&calls, &format!("SelectionRead {TEXT}"))
            < calls
                .iter()
                .rposition(|c| *c == format!("SelectionRead {TEXT}"))
                .unwrap(),
        "{calls:?}"
    );
    assert_eq!(offered, [vec![TEXT.to_string(), "text/plain".to_string()]]);

    let (handed, bytes) = paste(&conn, &desktop, TEXT, 7).await;
    assert!(handed);
    assert_eq!(bytes, b"Copied before.");
    let (handed, bytes) = paste(&conn, &desktop, "image/png", 8).await;
    assert!(!handed, "a type it did not hold");
    assert!(bytes.is_empty());
}

/// GNOME's first word of who owns the clipboard can be lost. Its text is
/// still kept and put back, under every text type.
#[tokio::test]
async fn a_clipboard_not_yet_described_keeps_its_text() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (conn, desktop) = fake_desktop(
        &bus,
        Desktop {
            selection: Some("Selected words.".into()),
            owner_at_start: false,
            ..desktop_with("Copied before.")
        },
    )
    .await;
    let (daemon, token) = start("read-portal-unknown", &bus, "selection").await;

    let (_, body) = read_aloud(&daemon, &token).await;
    assert_eq!(body["error_code"], "model_not_loaded", "{body}");

    let offered = desktop.lock().unwrap().offered.clone();
    assert_eq!(offered.len(), 1, "{offered:?}");
    assert!(offered[0].contains(&TEXT.to_string()), "{offered:?}");
    assert!(
        offered[0].contains(&"UTF8_STRING".to_string()),
        "{offered:?}"
    );
    let (handed, bytes) = paste(&conn, &desktop, "UTF8_STRING", 3).await;
    assert!(handed);
    assert_eq!(bytes, b"Copied before.");
}

/// The clipboard is read as it is: no key is pressed, and nothing is put
/// back.
#[tokio::test]
async fn the_clipboard_is_read_as_it_is() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_conn, desktop) = fake_desktop(&bus, desktop_with(&too_long())).await;
    let (daemon, token) = start("read-portal-clipboard", &bus, "clipboard").await;

    let (_, body) = read_aloud(&daemon, &token).await;
    assert_eq!(body["error_code"], "text_too_long", "{body}");

    let desktop = desktop.lock().unwrap();
    assert!(desktop.keys.is_empty(), "{:?}", desktop.keys);
    assert!(desktop.offered.is_empty(), "{:?}", desktop.offered);
}

/// Nothing selected: Ctrl+Insert copies nothing, the clipboard is left as it
/// was, and the user is told there is nothing to read.
#[tokio::test]
async fn nothing_selected_leaves_the_clipboard_alone() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_conn, desktop) = fake_desktop(&bus, desktop_with("Copied before.")).await;
    let (daemon, token) = start("read-portal-nothing", &bus, "selection").await;

    let (status, body) = read_aloud(&daemon, &token).await;
    assert_eq!(body["error_code"], "nothing_to_read", "{body}");
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    let desktop = desktop.lock().unwrap();
    assert_eq!(desktop.keys.len(), 4, "{:?}", desktop.keys);
    assert!(desktop.offered.is_empty(), "{:?}", desktop.offered);
}

/// The clipboard switched off in the dialog: the read says so, and the next
/// read closes that session and asks again in a new one.
#[tokio::test]
async fn a_clipboard_switched_off_is_asked_for_again() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_conn, desktop) = fake_desktop(
        &bus,
        Desktop {
            allow_clipboard: false,
            ..desktop_with("Copied before.")
        },
    )
    .await;
    let (daemon, token) = start("read-portal-refused", &bus, "clipboard").await;

    for _ in 0..2 {
        let (status, body) = read_aloud(&daemon, &token).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
        // The reason is in the desktop notice: the socket keeps only what
        // comes before the first colon.
        let message = body["message"].as_str().unwrap_or_default();
        assert!(message.starts_with("could_not_read"), "{body}");
    }

    let desktop = desktop.lock().unwrap();
    assert_eq!(desktop.sessions.len(), 2, "{:?}", desktop.sessions);
    assert_eq!(
        desktop.closed,
        desktop.sessions[..1],
        "{:?}",
        desktop.closed
    );
}

/// GNOME's first word of who owns the clipboard can come after `Start` has
/// answered. With nothing selected it is not taken for the copy: there is
/// nothing to read, and the clipboard is left alone.
#[tokio::test]
async fn a_late_word_of_the_owner_is_not_the_copy() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_conn, desktop) = fake_desktop(
        &bus,
        Desktop {
            owner_after_start: true,
            ..desktop_with("Copied before.")
        },
    )
    .await;
    let (daemon, token) = start("read-portal-late", &bus, "selection").await;

    let (_, body) = read_aloud(&daemon, &token).await;
    assert_eq!(body["error_code"], "nothing_to_read", "{body}");
    assert!(desktop.lock().unwrap().offered.is_empty());
}

/// KDE with nothing on the clipboard: the portal never said who owns it, and
/// never answers a read of it. The selection is still read, with no wait on
/// that read, and nothing is put back: the clipboard keeps the copy.
#[tokio::test]
async fn an_empty_clipboard_on_kde_is_not_waited_on() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_conn, desktop) = fake_desktop(
        &bus,
        Desktop {
            selection: Some("Selected words.".into()),
            ..kde_with(None)
        },
    )
    .await;
    let (daemon, token) = start("read-portal-kde-empty", &bus, "selection").await;

    let started = std::time::Instant::now();
    let (_, body) = read_aloud(&daemon, &token).await;
    let took = started.elapsed();
    assert_eq!(body["error_code"], "model_not_loaded", "{body}");
    // The portal's own call timeout is 5 s: well under it.
    assert!(took < Duration::from_secs(3), "took {took:?}");

    let desktop = desktop.lock().unwrap();
    let probe = format!("SelectionRead {TEXT}");
    assert!(
        position(&desktop.calls, &probe) < desktop.calls.iter().rposition(|c| *c == probe).unwrap(),
        "what it held is asked for before the copy, the copy after: {:?}",
        desktop.calls
    );
    assert!(desktop.offered.is_empty(), "{:?}", desktop.offered);
    assert_eq!(desktop.keys.len(), 4, "{:?}", desktop.keys);
}

/// KDE with text on the clipboard, which the portal never described: the
/// text is still kept and put back after the copy.
#[tokio::test]
async fn a_clipboard_on_kde_is_put_back() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (conn, desktop) = fake_desktop(
        &bus,
        Desktop {
            selection: Some("Selected words.".into()),
            ..kde_with(Some(Owner::App(copied("Copied before."))))
        },
    )
    .await;
    let (daemon, token) = start("read-portal-kde-kept", &bus, "selection").await;

    let (_, body) = read_aloud(&daemon, &token).await;
    assert_eq!(body["error_code"], "model_not_loaded", "{body}");

    let offered = desktop.lock().unwrap().offered.clone();
    assert_eq!(offered.len(), 1, "{offered:?}");
    assert!(offered[0].contains(&TEXT.to_string()), "{offered:?}");
    let (handed, bytes) = paste(&conn, &desktop, TEXT, 5).await;
    assert!(handed);
    assert_eq!(bytes, b"Copied before.");
}

/// KDE with nothing on the clipboard, read as it is: nothing to read, said
/// at once rather than after the portal's call timeout.
#[tokio::test]
async fn an_empty_clipboard_on_kde_is_nothing_to_read() {
    let home = tempfile::tempdir().expect("tempdir");
    let bus = Bus::start(home.path());
    let (_conn, desktop) = fake_desktop(&bus, kde_with(None)).await;
    let (daemon, token) = start("read-portal-kde-clipboard", &bus, "clipboard").await;

    let started = std::time::Instant::now();
    let (status, body) = read_aloud(&daemon, &token).await;
    let took = started.elapsed();
    assert_eq!(body["error_code"], "nothing_to_read", "{body}");
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(took < Duration::from_secs(3), "took {took:?}");

    let desktop = desktop.lock().unwrap();
    assert!(desktop.keys.is_empty(), "{:?}", desktop.keys);
    assert!(desktop.offered.is_empty(), "{:?}", desktop.offered);
}
