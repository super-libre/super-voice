// SPDX-License-Identifier: GPL-3.0-only
//! Logging for every Super Voice binary: super-engine's initializer, after
//! the output is put somewhere it can be read, where it would go nowhere.
//!
//! Call [`init`] or [`init_with`] ONCE, as early in `main` as possible. See
//! `super_engine_protocol::logging` for the rest.

/// Initialize logging with an `Info` default level. `RUST_LOG` still overrides.
pub fn init() {
    init_with(log::LevelFilter::Info);
}

/// Initialize logging with an explicit default level. `RUST_LOG` still
/// overrides (e.g. the daemon passes `Debug` under `--verbose`).
///
/// On macOS, output first goes to the file `SUPER_VOICE_LOG_FILE` names, which
/// the app bundle's `LaunchAgent` plists set. See
/// `super_engine_protocol::logging::redirect_stdio`.
///
/// On Windows, a program with no console and no output handed to it (the
/// app, the daemon) goes to a file of its own: see [`windows::log_to_file`].
pub fn init_with(default_level: log::LevelFilter) {
    #[cfg(target_os = "macos")]
    super_engine_protocol::logging::redirect_stdio(&crate::product::SUPER_VOICE);
    #[cfg(windows)]
    windows::log_to_file();

    super_engine_protocol::logging::init_with(default_level);
}

/// Where Super Voice's programs log on Windows:
/// `%LOCALAPPDATA%\super-voice\logs`, in the state directory, so a test's
/// daemon logs in the test's own.
#[cfg(windows)]
#[must_use]
pub fn logs_dir() -> std::path::PathBuf {
    crate::paths::state_dir().join("logs")
}

#[cfg(windows)]
mod windows {
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::os::windows::io::IntoRawHandle as _;
    use std::path::{Path, PathBuf};

    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
    };

    use super::logs_dir;

    /// Send stdout and stderr to `%LOCALAPPDATA%\super-voice\logs\<program>.log`
    /// when this process has no stderr to write to: a program built for the
    /// Windows subsystem, started from the Start menu, Explorer or the app,
    /// gets none, and what it logs would be lost. One started with its output
    /// redirected (by a test, or `> file`) keeps it.
    ///
    /// The last run's log is kept beside it as `<program>.previous.log`. A
    /// failure is left as it was: a log that goes nowhere beats a program
    /// that will not start.
    pub fn log_to_file() {
        // SAFETY: reads this process's standard handle; no preconditions.
        let stderr = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
        if !stderr.is_null() && stderr != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return;
        }
        let Some(path) = log_path() else {
            return;
        };
        let Some(file) = open(&path) else {
            return;
        };
        // The handle stays open for the life of the process: it is stdout
        // and stderr from here on.
        let handle = file.into_raw_handle();
        for which in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            // SAFETY: `handle` is an open file handle this process owns, and
            // never closes.
            unsafe { SetStdHandle(which, handle) };
        }
    }

    /// `%LOCALAPPDATA%\super-voice\logs\<program>.log`.
    fn log_path() -> Option<PathBuf> {
        let program = std::env::current_exe().ok()?;
        let name = program.file_stem()?.to_str()?.to_string();
        Some(logs_dir().join(format!("{name}.log")))
    }

    /// Open `path` afresh, keeping what was there as the previous log.
    ///
    /// Windows renames no file that is open without `FILE_SHARE_DELETE`. So a
    /// log that is still being written stays in place, and this one's lines
    /// are added to it: a daemon refused because another one serves the
    /// socket does not put that one's log aside.
    fn open(path: &Path) -> Option<std::fs::File> {
        std::fs::create_dir_all(path.parent()?).ok()?;
        let _ = std::fs::rename(path, path.with_extension("previous.log"));
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(path)
            .ok()
    }
}
