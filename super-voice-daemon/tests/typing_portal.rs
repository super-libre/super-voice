// SPDX-License-Identifier: GPL-3.0-only
//! Typing through the `RemoteDesktop` portal, end to end: a real daemon with
//! the `xdg_desktop_portal` write method, and a fake portal on a session bus
//! of their own, which plays both the portal and the desktop behind it.
//!
//! The fake handles each `NotifyKeyboardKeysym` the way xdg-desktop-portal
//! does: on a worker thread of its own, so a call can start late, and passed
//! on to the desktop before it is answered. Its desktop drops a release for a
//! key that is not down, as GNOME and KDE do. A release sent before its press
//! was answered can overtake the press there, and leave the key down: in a
//! nested GNOME it left Shift or a letter down after 13 typings of 30.
//!
//! The bus is a `dbus-daemon` with a config of the test's own and no service
//! directories, so no call reaches a real portal, and the daemon's
//! `WAYLAND_DISPLAY` names no compositor.

#![cfg(target_os = "linux")]

mod common;

use common::{Method, StatusCode, TestDaemon};
use serde_json::Value as Json;
use std::collections::HashMap;
use std::io::BufRead;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use super_voice_shared::daemon::http_client;
use zbus::message::Header;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
/// What `POST /settings/write_method/test` types.
const TEST_TEXT: &str = "Super Voice input test 123";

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

// ---------- the fake portal and desktop --------------------------------------

/// What the desktop got, and what it holds.
#[derive(Default)]
struct Desktop {
    /// Each key event the portal passed on, in the order the desktop got
    /// them: (keysym, pressed).
    got: Vec<(i32, bool)>,
    /// Keys down now.
    down: Vec<i32>,
    /// What the focused app received: one character per press.
    typed: String,
    /// Releases the desktop dropped: their key was not down.
    dropped: Vec<i32>,
    /// Refuse the first release of this keysym, as a portal whose session
    /// went away would.
    refuse_release_of: Option<i32>,
}

type Shared = Arc<Mutex<Desktop>>;

impl Desktop {
    /// A key event reaching the desktop.
    fn take(&mut self, keysym: i32, pressed: bool) {
        self.got.push((keysym, pressed));
        if pressed {
            self.down.push(keysym);
            if let Some(ch) = u32::try_from(keysym).ok().and_then(char::from_u32) {
                self.typed.push(ch);
            }
        } else if let Some(at) = self.down.iter().position(|k| *k == keysym) {
            self.down.remove(at);
        } else {
            self.dropped.push(keysym);
        }
    }
}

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

/// Wait `delay` on a thread of its own: the fake's handlers run on zbus's
/// executor, which has no timer of tokio's.
async fn wait(delay: Duration) {
    let (done, waited) = futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        let _ = done.send(());
    });
    let _ = waited.await;
}

struct RemoteDesktop(Shared);

/// Each call is handled on a task of its own (zbus's default), as
/// xdg-desktop-portal handles each on a worker thread of its own.
#[zbus::interface(name = "org.freedesktop.portal.RemoteDesktop")]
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
        conn.object_server().at(session.as_str(), Session).await?;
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
        respond(conn, &header, &request, HashMap::new()).await;
        Ok(OwnedObjectPath::try_from(request).expect("path"))
    }

    async fn start(
        &self,
        _session: OwnedObjectPath,
        _parent_window: String,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
        let request = request_path(&header, &options);
        let mut results = HashMap::new();
        results.insert("devices".to_string(), Value::from(1u32));
        respond(conn, &header, &request, results).await;
        Ok(OwnedObjectPath::try_from(request).expect("path"))
    }

    /// Passed on to the desktop from a worker that starts late, a press
    /// later than a release, then answered.
    async fn notify_keyboard_keysym(
        &self,
        _session: OwnedObjectPath,
        _options: HashMap<String, OwnedValue>,
        keysym: i32,
        state: u32,
    ) -> zbus::fdo::Result<()> {
        let pressed = state == 1;
        wait(Duration::from_millis(if pressed { 15 } else { 1 })).await;
        let mut desktop = self.0.lock().unwrap();
        if !pressed && desktop.refuse_release_of == Some(keysym) {
            desktop.refuse_release_of = None;
            return Err(zbus::fdo::Error::Failed("Invalid session".into()));
        }
        desktop.take(keysym, pressed);
        Ok(())
    }

    #[zbus(property)]
    fn available_device_types(&self) -> u32 {
        1
    }
}

struct Session;

#[zbus::interface(name = "org.freedesktop.portal.Session")]
impl Session {
    fn close(&self) {}
}

async fn fake_desktop(bus: &Bus, desktop: Desktop) -> (zbus::Connection, Shared) {
    let shared = Arc::new(Mutex::new(desktop));
    let conn = zbus::connection::Builder::address(bus.address.as_str())
        .expect("address")
        .name("org.freedesktop.portal.Desktop")
        .expect("name")
        .serve_at(PORTAL_PATH, RemoteDesktop(Arc::clone(&shared)))
        .expect("remote desktop")
        .build()
        .await
        .expect("serve the fake portal");
    (conn, shared)
}

// ---------- the daemon -------------------------------------------------------

/// A daemon on `bus` that types through the portal, with a token for it.
async fn start(label: &str, bus: &Bus) -> (TestDaemon, String) {
    let daemon = common::daemon(label)
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        // No compositor: nothing the daemon does reaches a real desktop.
        .env("WAYLAND_DISPLAY", "/nonexistent/super-voice-test-wayland")
        .without("WAYLAND_SOCKET")
        .without("DISPLAY")
        .without("XDG_CURRENT_DESKTOP")
        .start()
        .await;
    let token = http_client::auth_request(
        daemon.socket().to_path_buf(),
        "typing portal test",
        &["settings"],
    )
    .await
    .expect("auth_request")
    .session_token;
    let (status, body) = common::request(
        daemon.socket(),
        Method::POST,
        "/settings/write_method",
        Some(&token),
        Some(&serde_json::json!({ "method": "xdg_desktop_portal" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    (daemon, token)
}

/// Type the write method's test text.
async fn type_test_text(daemon: &TestDaemon, token: &str) -> (StatusCode, Json) {
    common::request(
        daemon.socket(),
        Method::POST,
        "/settings/write_method/test",
        Some(token),
        None,
    )
    .await
}

// ---------- the tests --------------------------------------------------------

/// Each key's release reaches the desktop after its press, however late the
/// portal's worker for the press starts: the text comes out whole, and no
/// key is left down.
#[tokio::test(flavor = "multi_thread")]
async fn typing_leaves_no_key_down() {
    let dir = tempfile::tempdir().expect("a folder");
    let bus = Bus::start(&dir.path().join("bus"));
    let (_portal, desktop) = fake_desktop(&bus, Desktop::default()).await;
    let (daemon, token) = start("typing-portal-order", &bus).await;

    for _ in 0..2 {
        let (status, body) = type_test_text(&daemon, &token).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    let desktop = desktop.lock().unwrap();
    assert_eq!(desktop.typed, TEST_TEXT.repeat(2));
    assert!(
        desktop.down.is_empty(),
        "keys left down: {:?}",
        desktop.down
    );
    assert!(
        desktop.dropped.is_empty(),
        "releases that overtook their press: {:?}",
        desktop.dropped
    );
    for pair in desktop.got.chunks(2) {
        assert!(
            matches!(pair, [(a, true), (b, false)] if a == b),
            "not a press and its release: {pair:?}"
        );
    }
}

/// A release the portal refuses is sent again, so the typing fails with
/// no key left down, and the next typing types.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_release_leaves_no_key_down() {
    let dir = tempfile::tempdir().expect("a folder");
    let bus = Bus::start(&dir.path().join("bus"));
    let refused = i32::try_from(u32::from('V')).expect("a keysym");
    let (_portal, desktop) = fake_desktop(
        &bus,
        Desktop {
            refuse_release_of: Some(refused),
            ..Desktop::default()
        },
    )
    .await;
    let (daemon, token) = start("typing-portal-refused", &bus).await;

    let (status, body) = type_test_text(&daemon, &token).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["error_code"], "typing_failed", "{body}");
    {
        let desktop = desktop.lock().unwrap();
        assert_eq!(desktop.typed, "Super V");
        assert!(
            desktop.down.is_empty(),
            "keys left down: {:?}",
            desktop.down
        );
    }

    let (status, body) = type_test_text(&daemon, &token).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let desktop = desktop.lock().unwrap();
    assert_eq!(desktop.typed, format!("Super V{TEST_TEXT}"));
    assert!(desktop.down.is_empty());
}
