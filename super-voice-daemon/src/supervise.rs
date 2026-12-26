// SPDX-License-Identifier: GPL-3.0-only
//! `super-voice-daemon --supervise`: what the sign-in task runs on Windows.
//!
//! It runs the daemon as its child and starts it again a second after it
//! exits, as the systemd unit's `Restart=always` and `RestartSec=1` do on
//! Linux. As there, it stops trying after five starts within a minute, which
//! is a daemon that cannot start. A daemon that exits because another one
//! serves the pipe ([`EXIT_ALREADY_SERVED`]) is tried again too, unlike
//! systemd's: the one before it may be still going, as when the task was
//! just ended and run again, and five tries in a few seconds settle it.
//!
//! The daemon runs in a job that ends it with the supervisor, so ending the
//! task (`schtasks /End`, an update, signing out) ends both. If the
//! supervisor itself stops, the task's once-a-minute start brings it back.
//!
//! The supervisor keeps a short log of its own,
//! `%LOCALAPPDATA%\super-voice\logs\super-voice-supervisor.log`: the daemon's
//! log is the daemon's, and each start keeps the one before as its previous
//! log. Two starts after a crash the daemon's log of it is gone, so this one,
//! which is never started afresh, keeps what the crash said.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[cfg(doc)]
use crate::EXIT_ALREADY_SERVED;

/// The argument that makes the daemon's program the supervisor.
pub const FLAG: &str = "--supervise";

/// How long after the daemon exits it is started again.
pub const RESTART_AFTER: Duration = Duration::from_secs(1);

/// Starts within [`BURST_WINDOW`] after which the supervisor gives up.
const BURST: usize = 5;

/// See [`BURST`].
const BURST_WINDOW: Duration = Duration::from_secs(60);

/// Whether this program was started as the supervisor.
#[must_use]
pub fn requested() -> bool {
    std::env::args_os().nth(1).is_some_and(|arg| arg == FLAG)
}

/// What the supervisor does once the daemon has exited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Start it again after [`RESTART_AFTER`].
    Restart,
    /// Stop, exiting as the daemon did.
    Stop,
}

/// What to do once the daemon exited, given `starts`, when it was started
/// lately. It is started again unless it has been started [`BURST`] times
/// within [`BURST_WINDOW`].
#[must_use]
pub fn next(starts: &VecDeque<Instant>, now: Instant) -> Next {
    let recent = starts
        .iter()
        .filter(|&&start| now.saturating_duration_since(start) < BURST_WINDOW)
        .count();
    if recent >= BURST {
        Next::Stop
    } else {
        Next::Restart
    }
}

#[cfg(windows)]
pub use windows::run;

#[cfg(windows)]
mod windows {
    use std::collections::VecDeque;
    use std::io::Write as _;
    use std::os::windows::io::AsRawHandle as _;
    use std::time::Instant;

    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    use super::{BURST, Next, RESTART_AFTER, next};

    /// Add `line` to the supervisor's log.
    fn note(line: &str) {
        let dir = super_voice_shared::logging::logs_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("super-voice-supervisor.log"))
        {
            let _ = writeln!(file, "[{}] {line}", chrono::Utc::now().to_rfc3339());
        }
    }

    /// A job whose processes end when its last handle closes, which is when
    /// this supervisor exits or is ended. Processes in it may still start
    /// others outside it. `None` when Windows refuses one: the daemon then
    /// runs, but outlives a supervisor that is ended.
    fn kill_on_close_job() -> Option<HANDLE> {
        // SAFETY: no attributes and no name: an anonymous job.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return None;
        }
        // SAFETY: a zeroed limit information is a valid one with no limits.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        // SAFETY: `limits` is the structure this information class takes, and
        // its size is the one given.
        let set = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                u32::try_from(std::mem::size_of_val(&limits)).unwrap_or(0),
            )
        };
        (set != 0).then_some(job)
    }

    /// Supervise the daemon until [`next`] says stop; the code to exit with.
    #[must_use]
    pub fn run() -> i32 {
        let Ok(exe) = std::env::current_exe() else {
            note("could not find the daemon's program");
            return 1;
        };
        let job = kill_on_close_job();
        if job.is_none() {
            note("no job for the daemon: it will outlive this supervisor");
        }
        let mut starts: VecDeque<Instant> = VecDeque::new();
        loop {
            starts.push_back(Instant::now());
            while starts.len() > BURST {
                starts.pop_front();
            }
            let mut command = std::process::Command::new(&exe);
            if let Some(dir) = exe.parent() {
                command.current_dir(dir);
            }
            // Its output is this supervisor's. Task Scheduler gives none, and
            // the daemon then opens its log. Not the null device: the daemon
            // would take it for an output somebody reads, and open no log.
            let mut child = match command.stdin(std::process::Stdio::null()).spawn() {
                Ok(child) => child,
                Err(e) => {
                    note(&format!("could not start the daemon: {e}"));
                    return 1;
                }
            };
            if let Some(job) = job {
                // SAFETY: both handles are open: the job's for this process's
                // life, the child's while `child` lives.
                unsafe { AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) };
            }
            let pid = child.id();
            note(&format!("started the daemon, pid {pid}"));
            let code = child.wait().ok().and_then(|status| status.code());
            // Read, not taken: the next daemon's start does that, and tells
            // the user (see `crate::crash`).
            if let Ok(crash) = std::fs::read_to_string(crate::crash::note_path()) {
                note(&format!("the daemon crashed: {}", crash.trim()));
            }
            match next(&starts, Instant::now()) {
                Next::Restart => {
                    note(&format!(
                        "the daemon (pid {pid}) exited with {code:?}; starting it again in {} s",
                        RESTART_AFTER.as_secs()
                    ));
                    std::thread::sleep(RESTART_AFTER);
                }
                Next::Stop => {
                    note(&format!(
                        "the daemon (pid {pid}) exited with {code:?}; not starting it again"
                    ));
                    return code.unwrap_or(1);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BURST, BURST_WINDOW, Next, next};
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};

    #[test]
    fn a_daemon_that_exits_is_started_again() {
        let now = Instant::now();
        assert_eq!(next(&VecDeque::from([now]), now), Next::Restart);
    }

    #[test]
    fn five_starts_within_a_minute_is_a_daemon_that_cannot_start() {
        let now = Instant::now();
        let burst: VecDeque<Instant> = (0..BURST)
            .map(|i| now - Duration::from_secs(u64::try_from(i).unwrap() * 5))
            .collect();
        assert_eq!(next(&burst, now), Next::Stop);
        let later = now + BURST_WINDOW;
        assert_eq!(next(&burst, later), Next::Restart);
    }
}
