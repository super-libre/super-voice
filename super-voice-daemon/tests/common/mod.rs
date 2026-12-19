// SPDX-License-Identifier: GPL-3.0-only
//! Shared harness for the tests that spawn a real `super-voice-daemon`: the
//! daemon itself is `super_engine_test_daemon`'s, shared with Super TTS, and
//! the backend fixtures are here.
//!
//! This module is compiled into each test binary that declares `mod common;`,
//! and every one of them uses only the part it needs — so anything the others
//! use reads as dead code here. Hence the crate-level allow rather than a
//! per-item one.
#![allow(dead_code, unused_imports)]

use std::path::{Path, PathBuf};

pub use super_engine_test_daemon::{Method, StatusCode, TestDaemon, shutdown};
use super_voice_shared::product::SUPER_VOICE;

/// The daemon binary under test.
pub const DAEMON_BIN: &str = env!("CARGO_BIN_EXE_super-voice-daemon");

/// A `super-voice-daemon` to start, in a home of its own named after `label`.
/// See `super_engine_test_daemon` for the home and the test switches.
///
/// It gets no session bus, or it could put a notification or a dialog on the
/// desktop of whoever runs the suite: it says so each time a mock model is
/// loaded. A test with a bus of its own names it. macOS has no bus to take
/// away, so there the daemon starts with those notifications off.
pub fn daemon(label: &str) -> super_engine_test_daemon::Builder {
    let daemon = TestDaemon::build(&SUPER_VOICE, DAEMON_BIN, label)
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus");
    if !STARTS_WITH_READY_NOTIFICATIONS {
        let config = daemon.home().config.join("super-voice/daemon.ron");
        std::fs::create_dir_all(config.parent().expect("a parent")).expect("mkdir config");
        std::fs::write(
            config,
            r#"(
    audio: (theme: "classic", volume: 100),
    ready_notifications: false,
    transcription: (preferred_model: ""),
)"#,
        )
        .expect("write config");
    }
    daemon
}

/// Whether [`daemon`]'s config is the default one, with the notifications
/// that models are ready on.
pub const STARTS_WITH_READY_NOTIFICATIONS: bool = !cfg!(target_os = "macos");

/// `method /v1{path}` on the daemon at `socket`. See
/// `super_engine_test_daemon::request`.
pub async fn request(
    socket: &Path,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<&serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    super_engine_test_daemon::request(&SUPER_VOICE, socket, method, path, token, body).await
}

// ---------- fake programs -----------------------------------------------------

/// Put the fake program `name` from `tests/fixtures/programs` at `dest`, as
/// a link to it.
///
/// The fakes are checked in, not written by the tests: running a program
/// the test process wrote fails now and then with "Text file busy". When
/// another test spawns while the file is still open for writing, its child
/// holds a copy of that descriptor until it execs, and no one can run the
/// file until then. A fake keeps what it changes in files of its own.
#[cfg(unix)]
pub fn fake_program(name: &str, dest: &Path) {
    let program = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/programs")
        .join(name);
    assert!(program.is_file(), "no fake program {}", program.display());
    std::os::unix::fs::symlink(&program, dest)
        .unwrap_or_else(|e| panic!("link {} to {}: {e}", dest.display(), program.display()));
}

/// Put the program `built` at `dest`, as a hard link to it: a copy would be
/// open for writing in this process, with the same "Text file busy" risk as
/// a program the test wrote (see [`fake_program`]). Where `dest` is on
/// another file system than the build, it is a copy after all.
pub fn stage_program(built: &Path, dest: &Path) {
    if std::fs::hard_link(built, dest).is_err() {
        std::fs::copy(built, dest)
            .unwrap_or_else(|e| panic!("stage {} at {}: {e}", built.display(), dest.display()));
    }
}

// ---------- backend fixtures -------------------------------------------------

/// Where the daemon discovers installed backends, under an isolated
/// `XDG_DATA_HOME`. Written down once here because a fixture that lands
/// anywhere else is simply not found, and the daemon reports that the same way
/// it reports having no backends at all.
#[must_use]
pub fn backends_dir(data_home: &Path) -> PathBuf {
    data_home.join("super-voice").join("backends")
}

/// The prebuilt mock component (`just build-mock-wasm-backend`), or `None` when
/// it has not been built. A test that needs a backend which actually *answers*
/// — rather than one that merely exists on disk — stages this as its
/// entrypoint; it serves canned `/v1` responses, including a `transcribe` that
/// returns [`MOCK_TRANSCRIPTION`].
#[must_use]
pub fn mock_component() -> Option<PathBuf> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
        "tests/fixtures/mock-wasm-backend/target/wasm32-wasip2/release/mock_wasm_backend.wasm",
    );
    p.exists().then_some(p)
}

/// The transcript [`mock_component`] returns from its `POST /v1/transcribe`. Kept
/// beside the path that stages it so an assertion cannot drift from the
/// component it is asserting against.
pub const MOCK_TRANSCRIPTION: &str = "mock transcription";

/// A backend as the daemon finds it on disk: a `backend.toml` and the
/// entrypoint that manifest names.
///
/// Two kinds of fixture come out of this, and the difference is `component`.
/// With `None` the entrypoint is an empty placeholder — enough for discovery,
/// which reads the manifest and never execs the file, and all a test needs when
/// it is asking *about* a backend (what it advertises, what version is
/// installed, what options it declares). With `Some`, real component bytes are
/// staged, and the backend can be selected, loaded and asked to transcribe.
pub struct BackendFixture<'a> {
    /// Directory under [`backends_dir`]. Only has to be unique.
    pub dir_name: &'a str,
    /// The whole `backend.toml`. Written verbatim, so a test can express
    /// exactly the manifest it means — including one that is deliberately odd.
    pub manifest: &'a str,
    /// The file name the manifest's `entrypoint` names.
    pub entrypoint: &'a str,
    /// Component bytes to stage, or `None` for an empty placeholder.
    pub component: Option<&'a Path>,
}

impl BackendFixture<'_> {
    /// Write this backend into `data_home` so the daemon discovers it at
    /// startup. Call before spawning the daemon: discovery runs once, during
    /// `post_init`.
    pub fn install(&self, data_home: &Path) {
        let dir = backends_dir(data_home).join(self.dir_name);
        std::fs::create_dir_all(&dir).expect("create fixture backend dir");
        std::fs::write(dir.join("backend.toml"), self.manifest).expect("write backend.toml");
        match self.component {
            Some(src) => {
                std::fs::copy(src, dir.join(self.entrypoint)).expect("stage mock component");
            }
            None => std::fs::write(dir.join(self.entrypoint), b"")
                .expect("write placeholder entrypoint"),
        }
    }
}

// ---------- client-side session tokens ---------------------------------------

/// Refuse to run a client in this process unless the run has a state
/// directory of its own.
///
/// A test that drives a client helper — anything reaching
/// `session::obtain`/`save`/`forget` — does that work in the test process
/// itself, and the client keeps its token in a file under
/// `$XDG_STATE_HOME/<product>/clients/`. The daemon subprocess gets a home of
/// its own from the harness; this process can only get one from its
/// environment, and setting a variable from a process that already has
/// threads running is unsound under edition 2024. `just test` gives the whole
/// run a fresh one. Without it, the test would write tokens into the
/// developer's real state directory.
pub fn require_own_state_dir() {
    let own = std::env::var_os("XDG_STATE_HOME")
        .is_some_and(|dir| is_under(std::path::Path::new(&dir), &std::env::temp_dir()));
    assert!(
        own,
        "XDG_STATE_HOME must be a directory under {} for this test, or it writes \
         client tokens into your real state directory. Run it with `just test`.",
        std::env::temp_dir().display()
    );
}

/// Whether `dir` is a folder inside `root`, however each is spelled.
///
/// Both are resolved first. On Windows the temporary folder can come as its
/// short 8.3 form (`C:\Users\RUNNER~1\...`) while a folder made in it reads
/// as the long one, and elsewhere either may go through a symlink. A path
/// that does not exist is not inside anything. super-voice-app-core's fake
/// daemon makes the same check, with tests.
fn is_under(dir: &std::path::Path, root: &std::path::Path) -> bool {
    match (std::fs::canonicalize(dir), std::fs::canonicalize(root)) {
        (Ok(dir), Ok(root)) => dir != root && dir.starts_with(root),
        _ => false,
    }
}

/// Open `/v1/events` subscribed to `daemon_status_changed` and read until the
/// `subscribed` ack, returning the connection (kept alive by the caller) and
/// the body to read more from.
pub async fn subscribe_daemon_status(
    sock: &std::path::Path,
    token: &str,
) -> (
    hyper::client::conn::http1::SendRequest<http_body_util::Empty<hyper::body::Bytes>>,
    hyper::body::Incoming,
) {
    subscribe(sock, token, "daemon_status_changed").await
}

/// Open `/v1/events` subscribed to `topics` and read until the `subscribed`
/// ack, returning the connection (kept alive by the caller) and the body to
/// read more from.
pub async fn subscribe(
    sock: &std::path::Path,
    token: &str,
    topics: &str,
) -> (
    hyper::client::conn::http1::SendRequest<http_body_util::Empty<hyper::body::Bytes>>,
    hyper::body::Incoming,
) {
    use hyper::client::conn::http1::handshake;
    let stream = super_engine_client::local::connect(sock)
        .await
        .expect("connect");
    let io = hyper_util::rt::TokioIo::new(stream);
    let (mut sender, conn) = handshake::<_, http_body_util::Empty<hyper::body::Bytes>>(io)
        .await
        .expect("handshake");
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let req = hyper::Request::builder()
        .method(Method::GET)
        .uri(format!("http://voice.local/v1/events?topics={topics}"))
        .header("host", "voice.local")
        .header("authorization", format!("Bearer {token}"))
        .body(http_body_util::Empty::new())
        .expect("build req");
    let resp = sender.send_request(req).await.expect("send req");
    assert_eq!(resp.status(), StatusCode::OK);
    let mut body = resp.into_body();
    let ack = read_events_until(&mut body, "event: subscribed").await;
    assert!(ack.contains("event: subscribed"), "missing ack: {ack:?}");
    (sender, body)
}

/// Read SSE frames until `needle` appears or five seconds pass.
pub async fn read_events_until(body: &mut hyper::body::Incoming, needle: &str) -> String {
    use http_body_util::BodyExt;
    let mut text = String::new();
    let read = async {
        while let Some(Ok(frame)) = body.frame().await {
            if let Some(d) = frame.data_ref() {
                text.push_str(&String::from_utf8_lossy(d));
                if text.contains(needle) {
                    break;
                }
            }
        }
    };
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), read).await;
    text
}
