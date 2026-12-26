// SPDX-License-Identifier: GPL-3.0-only
//! The daemon the sign-in task runs on Windows writes its log to a file, so
//! there is something to read when a user reports a problem.
//!
//! Task Scheduler starts the supervisor with no output, and the supervisor
//! used to hand the daemon the null device. The daemon takes any output it is
//! handed for one somebody reads, so it opened no log, and all it said was
//! lost.

#![cfg(windows)]

mod common;

use std::fs::File;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super_engine_test_daemon::Builder;
use windows_sys::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
};

/// What the daemon logs once the socket is its own.
const STARTED: &str = "Starting the Super Voice daemon";

/// A supervisor and its daemon, in a home of their own. Dropping it ends
/// both: the daemon is in a job that goes with the supervisor.
struct Supervisor {
    child: Child,
    home: Builder,
}

impl Supervisor {
    /// Start one in `home`, writing to `output`, or with no output at all, as
    /// Task Scheduler starts it.
    fn start(home: Builder, output: Option<File>) -> Self {
        let mut command = program(&home);
        command.arg(super_voice_daemon::supervise::FLAG);
        let child = if let Some(output) = output {
            command
                .stdin(Stdio::null())
                .stdout(output.try_clone().expect("share the output"))
                .stderr(output)
                .spawn()
        } else {
            with_no_output(|| command.spawn())
        };
        Self {
            child: child.expect("start the supervisor"),
            home,
        }
    }

    /// The path of `name` in the logs folder.
    fn log(&self, name: &str) -> PathBuf {
        logs(&self.home).join(name)
    }

    /// End the first daemon it started, whose process id is in its own log.
    fn end_first_daemon(&self) {
        let log = wait_for(&self.log("super-voice-supervisor.log"), "pid ");
        let (_, after) = log.split_once("pid ").expect("a pid");
        let pid = after.lines().next().expect("a line");
        let ended = Command::new("taskkill")
            .args(["/F", "/PID", pid])
            .output()
            .expect("run taskkill");
        assert!(ended.status.success(), "{ended:?}");
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        common::shutdown(&mut self.child);
        // The daemon ends a moment after, and its log is in there.
        for _ in 0..50 {
            if std::fs::remove_dir_all(self.home.home().root()).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// The daemon's program, to run in `home`.
fn program(home: &Builder) -> Command {
    let dirs = home.home();
    let mut command = Command::new(common::DAEMON_BIN);
    command
        .env("SUPER_VOICE_HTTP_SOCKET", home.socket())
        .env("SUPER_VOICE_MUTE_CUES", "1")
        .env("XDG_CONFIG_HOME", &dirs.config)
        .env("XDG_DATA_HOME", &dirs.data)
        .env("XDG_CACHE_HOME", &dirs.cache)
        .env("XDG_STATE_HOME", &dirs.state)
        .env("GITHUB_API_BASE", "http://127.0.0.1:9");
    command
}

/// The logs folder of a daemon in `home`.
fn logs(home: &Builder) -> PathBuf {
    home.home().state.join("super-voice").join("logs")
}

/// Run `spawn` while this process has no standard handles, so a program it
/// starts gets none either. One test at a time: a second would find the
/// handles gone, and put that back.
fn with_no_output<T>(spawn: impl FnOnce() -> T) -> T {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _held = ONE_AT_A_TIME.lock();
    let ids = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE];
    // SAFETY: reads and sets this process's standard handles, and puts back
    // the ones it had; none is closed.
    let had = ids.map(|id| unsafe {
        let had = GetStdHandle(id);
        SetStdHandle(id, std::ptr::null_mut());
        had
    });
    let done = spawn();
    for (id, handle) in ids.into_iter().zip(had) {
        // SAFETY: as above.
        unsafe { SetStdHandle(id, handle) };
    }
    done
}

/// Wait until the file at `path` holds `text`, and return what it holds.
fn wait_for(path: &std::path::Path, text: &str) -> String {
    let deadline = Instant::now() + Duration::from_mins(1);
    loop {
        let holds = std::fs::read(path);
        if let Ok(bytes) = &holds {
            let said = String::from_utf8_lossy(bytes);
            if said.contains(text) {
                return said.into_owned();
            }
        }
        assert!(
            Instant::now() < deadline,
            "{} never held {text:?}: {:?}",
            path.display(),
            holds.map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Its log is there from the first start, and the run before stays beside it
/// once the supervisor starts the daemon again.
#[test]
fn a_daemon_started_at_sign_in_logs_to_a_file_and_keeps_the_last_run() {
    let supervisor = Supervisor::start(common::daemon("sign-in-log"), None);
    let first = wait_for(&supervisor.log("super-voice-daemon.log"), STARTED);

    supervisor.end_first_daemon();

    let previous = wait_for(&supervisor.log("super-voice-daemon.previous.log"), STARTED);
    assert!(
        previous.starts_with(&first),
        "the previous log is not the first run's: {previous}"
    );
    wait_for(&supervisor.log("super-voice-daemon.log"), STARTED);
}

/// A daemon refused because another one serves its socket leaves that one's
/// log in place, and says so in it. An update's first start can be one: the
/// daemon before it may still be ending, and the log is what that one said.
#[test]
fn a_refused_daemon_leaves_the_running_ones_log_in_place() {
    let supervisor = Supervisor::start(common::daemon("refused-log"), None);
    let log = supervisor.log("super-voice-daemon.log");
    let running = wait_for(&log, STARTED);

    let mut refused = program(&supervisor.home);
    let refused = with_no_output(|| refused.spawn())
        .and_then(|mut child| child.wait())
        .expect("run a second daemon");
    assert_eq!(
        refused.code(),
        Some(super_voice_daemon::EXIT_ALREADY_SERVED)
    );

    let said = wait_for(&log, "Not starting");
    assert!(
        said.starts_with(&running),
        "the running daemon's log was put aside: {said}"
    );
}

/// What a crash said stays in the supervisor's log. The daemon's own log of
/// it is gone two starts later, a few seconds into a crash loop.
#[test]
fn the_supervisor_keeps_what_a_crash_said() {
    let supervisor = Supervisor::start(common::daemon("crash-log"), None);
    wait_for(&supervisor.log("super-voice-daemon.log"), STARTED);

    // As the daemon's panic hook leaves it, on its way out.
    let state = supervisor.home.home().state.join("super-voice");
    std::fs::write(state.join("crashed"), "text to speech: boom at a.rs:1\n")
        .expect("leave a note");
    supervisor.end_first_daemon();

    let log = wait_for(&supervisor.log("super-voice-supervisor.log"), "starting it");
    assert!(log.contains("text to speech: boom at a.rs:1"), "{log}");
}

/// Started by hand or by a test with its output going somewhere, it writes
/// there, and to no log.
#[test]
fn a_daemon_started_with_its_output_redirected_keeps_it() {
    let home = common::daemon("redirected-log");
    let path = home.home().root().join("output.txt");
    let output = File::create(&path).expect("create the output file");

    let supervisor = Supervisor::start(home, Some(output));

    wait_for(&path, STARTED);
    let log = supervisor.log("super-voice-daemon.log");
    assert!(!log.exists(), "{} was written too", log.display());
}

/// A log that cannot be opened does not keep the daemon from serving.
#[tokio::test]
async fn a_daemon_that_cannot_open_its_log_serves_all_the_same() {
    let home = common::daemon("no-log");
    let logs = logs(&home);
    std::fs::create_dir_all(logs.parent().expect("a parent")).expect("create the state folder");
    std::fs::write(&logs, "a file where the logs folder goes").expect("write the file");

    let supervisor = Supervisor::start(home, None);

    let deadline = Instant::now() + Duration::from_mins(1);
    while super_engine_client::local::connect(supervisor.home.socket())
        .await
        .is_err()
    {
        assert!(Instant::now() < deadline, "the daemon never answered");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(logs.is_file(), "the logs folder was made after all");
}
