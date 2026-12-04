// SPDX-License-Identifier: GPL-3.0-only
//! The app's own settings: what only the app reads, kept in `app.ron` in
//! Super Voice's config directory.
//!
//! The daemon keeps the settings more than one program reads, such as the
//! shortcut's keys, and each other program keeps its own file, as the applet
//! and the menu bar item do. The app never reads theirs, and they never read
//! this one. Read as [`crate::ron_file`] reads: a missing field or file is the
//! default.

use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

/// The settings file's name, in the config directory.
const FILE: &str = "app.ron";

/// The app's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// Whether the menu bar item runs, on macOS. Off, the app unregisters its
    /// launch agent, so it starts neither now nor at login.
    pub show_menu_bar_item: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            show_menu_bar_item: true,
        }
    }
}

/// Where the settings file is.
#[must_use]
pub fn path() -> PathBuf {
    super_voice_shared::paths::config_dir().join(FILE)
}

/// The settings in `path`.
#[must_use]
pub fn load_from(path: &Path) -> AppSettings {
    crate::ron_file::load_or_default(path)
}

/// Write `settings` to `path`.
///
/// # Errors
///
/// When the directory or the file cannot be written.
pub fn save_to(path: &Path, settings: &AppSettings) -> io::Result<()> {
    crate::ron_file::save(path, settings)
}

/// The app's settings.
#[must_use]
pub fn load() -> AppSettings {
    load_from(&path())
}

/// Keep `settings` in the app's file.
///
/// # Errors
///
/// When the file cannot be written.
pub fn save(settings: &AppSettings) -> io::Result<()> {
    save_to(&path(), settings)
}

#[cfg(test)]
mod tests;
