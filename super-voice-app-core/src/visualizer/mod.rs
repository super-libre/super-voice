// SPDX-License-Identifier: GPL-3.0-only
//! What the menu bar visualizer shows, with no UI library in it.
//!
//! The phase machine here decides which feature's activity is shown and
//! whether it is live audio or a wait. Drawing lives in the front end.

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
