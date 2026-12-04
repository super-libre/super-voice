// SPDX-License-Identifier: GPL-3.0-only
//! A settings file in RON, kept by one program: the app's `app.ron`
//! ([`crate::app_settings`]), and the menu bar item's `menu-bar.ron`
//! ([`crate::visualizer::settings`]).
//!
//! A file is read leniently: a missing file is the defaults, and one that
//! can't be read or doesn't parse is the defaults too, said in the log and
//! left as it is, so the user's file is never lost to a version that can't
//! read it. A file is written whole, never half.

use log::warn;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::io;
use std::path::Path;

/// The value in `path`, or the default when there is none to read.
#[must_use]
pub fn load_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                warn!("Cannot read {}: {e}", path.display());
            }
            return T::default();
        }
    };
    ron::from_str(&text).unwrap_or_else(|e| {
        warn!("Cannot parse {}: {e}; using the defaults", path.display());
        T::default()
    })
}

/// Write `value` to `path`, through a temp file in the same directory, so a
/// file is never left half written. The directory is made if it is missing.
///
/// # Errors
///
/// When the directory or the file cannot be written.
pub fn save<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty());
    if let Some(dir) = dir {
        std::fs::create_dir_all(dir)?;
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let text = ron::ser::to_string_pretty(value, ron::ser::PrettyConfig::default())
        .map_err(io::Error::other)?;
    let staged = path.with_file_name(format!(".{name}.saving"));
    std::fs::write(&staged, text)?;
    std::fs::rename(&staged, path)
}

#[cfg(test)]
mod tests;
