// SPDX-License-Identifier: GPL-3.0-only
//! The menu bar item's settings: what it draws, and how big.
//!
//! They live in `menu-bar.ron` in Super Voice's config directory, a file only
//! the menu bar item reads and writes. A file is read leniently, as the
//! applet reads its own: a missing field, or a name this version doesn't
//! know, takes that field's default and keeps the rest.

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
    /// The pair of colors the item draws in.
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
    crate::ron_file::load_or_default(path)
}

/// Write `settings` to `path`, whole.
///
/// # Errors
///
/// When the directory or the file cannot be written.
pub fn save_to(path: &Path, settings: &MenuBarSettings) -> io::Result<()> {
    crate::ron_file::save(path, settings)
}

/// The settings in the item's own file.
#[must_use]
pub fn load() -> MenuBarSettings {
    load_from(&path())
}

/// Keep `settings` in the item's own file.
///
/// # Errors
///
/// When the file cannot be written.
pub fn save(settings: &MenuBarSettings) -> io::Result<()> {
    save_to(&path(), settings)
}

#[cfg(test)]
mod tests;
