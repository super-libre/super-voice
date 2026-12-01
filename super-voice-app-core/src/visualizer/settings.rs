// SPDX-License-Identifier: GPL-3.0-only
//! The menu bar item's settings: what it draws, and how big.
//!
//! They live in `menu-bar.ron` in the app's config directory. A file is
//! read leniently, as the applet reads its own: a missing field, or a name
//! this version doesn't know, takes that field's default and keeps the rest.

use super::frame::Size;
use super::palette::Palette;
use super::styles::Style;
use super::working::Animation;
use log::warn;
use serde::de::{self, DeserializeOwned, Deserializer, IntoDeserializer, Visitor};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// The settings file's name, in the config directory.
const FILE: &str = "menu-bar.ron";

/// What the menu bar item shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MenuBarSettings {
    /// How the live audio is drawn.
    #[serde(deserialize_with = "variant_or_default")]
    pub style: Style,
    /// What is shown while a model works.
    #[serde(deserialize_with = "variant_or_default")]
    pub animation: Animation,
    /// The pair of colours the item draws in.
    #[serde(deserialize_with = "variant_or_default")]
    pub palette: Palette,
    /// How wide the item grows while it is active.
    #[serde(deserialize_with = "variant_or_default")]
    pub size: Size,
    /// Whether the item shows the visualization at all.
    pub show_visualization: bool,
}

impl Default for MenuBarSettings {
    fn default() -> Self {
        Self {
            style: Style::default(),
            animation: Animation::default(),
            palette: Palette::default(),
            size: Size::default(),
            show_visualization: true,
        }
    }
}

/// An enum setting, as its variant's name, or the default for a name it
/// doesn't have. Ported from the applet.
///
/// RON writes a variant as a bare identifier, which a self-describing reader
/// takes for a unit struct and drops the name of, so this asks for an
/// identifier instead.
fn variant_or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let name = deserializer.deserialize_identifier(VariantName)?;
    let value: Result<T, de::value::Error> = T::deserialize(name.as_str().into_deserializer());
    Ok(value.unwrap_or_else(|e| {
        warn!("Unknown setting {name:?} ({e}); using its default");
        T::default()
    }))
}

/// A variant's name.
struct VariantName;

impl Visitor<'_> for VariantName {
    type Value = String;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the name of a choice")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        Ok(v.to_owned())
    }
}

/// Where the settings file is.
#[must_use]
pub fn path() -> PathBuf {
    super_voice_shared::paths::config_dir().join(FILE)
}

/// The settings in `path`. A missing or unreadable file, or one that does
/// not parse, gives the defaults.
#[must_use]
pub fn load_from(path: &Path) -> MenuBarSettings {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                warn!("Cannot read {}: {e}", path.display());
            }
            return MenuBarSettings::default();
        }
    };
    ron::from_str(&text).unwrap_or_else(|e| {
        warn!("Cannot parse {}: {e}; using the defaults", path.display());
        MenuBarSettings::default()
    })
}

/// Write `settings` to `path`, through a temp file in the same directory, so
/// a file is never left half written. The directory is made if it is missing.
///
/// # Errors
///
/// When the directory or the file cannot be written.
pub fn save_to(path: &Path, settings: &MenuBarSettings) -> io::Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty());
    if let Some(dir) = dir {
        std::fs::create_dir_all(dir)?;
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let text = ron::ser::to_string_pretty(settings, ron::ser::PrettyConfig::default())
        .map_err(io::Error::other)?;
    let staged = path.with_file_name(format!(".{name}.saving"));
    std::fs::write(&staged, text)?;
    std::fs::rename(&staged, path)
}

/// The settings in the app's own file.
#[must_use]
pub fn load() -> MenuBarSettings {
    load_from(&path())
}

/// Keep `settings` in the app's own file.
///
/// # Errors
///
/// When the file cannot be written.
pub fn save(settings: &MenuBarSettings) -> io::Result<()> {
    save_to(&path(), settings)
}

#[cfg(test)]
mod tests;
