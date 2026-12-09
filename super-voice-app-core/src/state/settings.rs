// SPDX-License-Identifier: GPL-3.0-only
//! The Settings page: the settings both features share, other than the
//! primary language, which the language state holds.

use super_voice_shared::models::notification_method::NotificationMethod;
use super_voice_shared::models::voice_commands::{VoiceCommand, VoiceCommandsSettings};

use crate::state::word_rows::Rows;

/// What the Settings page shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsState {
    /// How recording and speech failures reach the user.
    pub notification_method: NotificationMethod,
    /// Seconds an unused model stays in memory; `0` keeps it there.
    pub idle_unload_secs: u64,
    /// Where the macOS menu bar item stands. `None` where there is none to
    /// show or hide: off macOS, and outside the app bundle.
    pub menu_bar_item: Option<MenuBarItem>,
    /// Every voice command's phrases, as the daemon last said. `None` until
    /// it has.
    pub voice_commands: Option<VoiceCommandsSettings>,
    /// The repeat command's phrases as the user edits them, one row each.
    pub repeat_rows: Rows,
    /// The keep listening command's phrases as the user edits them.
    pub keep_listening_rows: Rows,
}

impl SettingsState {
    /// `command`'s phrases as the user edits them.
    #[must_use]
    pub fn phrase_rows(&self, command: VoiceCommand) -> &Rows {
        match command {
            VoiceCommand::Repeat => &self.repeat_rows,
            VoiceCommand::KeepListening => &self.keep_listening_rows,
        }
    }

    /// `command`'s phrases, to edit.
    pub fn phrase_rows_mut(&mut self, command: VoiceCommand) -> &mut Rows {
        match command {
            VoiceCommand::Repeat => &mut self.repeat_rows,
            VoiceCommand::KeepListening => &mut self.keep_listening_rows,
        }
    }
}

/// Where the macOS menu bar item stands, as the Settings page shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuBarItem {
    /// "Show in the menu bar" is on.
    Shown,
    /// It is off: the item runs neither now nor at login.
    Hidden,
    /// It is on, but the item's agent is switched off in Login Items, which
    /// only the user can undo there.
    OffInLoginItems,
}
