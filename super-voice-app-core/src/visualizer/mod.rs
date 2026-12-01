// SPDX-License-Identifier: GPL-3.0-only
//! What the menu bar item shows, with no UI library in it.
//!
//! - [`phase`]: each feature's phase, and which one the item shows: live
//!   audio, a wait, or rest.
//! - [`frame`]: one frame of the item, from what it shows: its width, the
//!   glyph's pose, and the [`shapes`] drawn in the visualization's
//!   [`styles`] or the [`working`] animation, across the glyph's morph.
//! - [`palette`]: each feature's colors, for the menu bar's appearance.
//! - [`settings`] and [`menu`]: what the user picks, and the menu offering it.
//!
//! The front end only paints the frames and resolves the system's colors.

pub(crate) mod convert;
pub mod frame;
pub mod menu;
pub mod palette;
pub mod phase;
pub mod settings;
pub mod shapes;
pub mod styles;
pub mod working;

use serde::{Deserialize, Serialize};

/// One of the two features the daemon serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Feature {
    /// Speech to text.
    Stt,
    /// Text to speech.
    Tts,
}
