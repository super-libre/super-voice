// SPDX-License-Identifier: GPL-3.0-only
//! The Shortcuts page: what the daemon says about each shortcut, and on
//! macOS, the shortcut listener's keys and where its agent stands.

use super_voice_shared::models::shortcuts::{ShortcutId, ShortcutList};

use crate::state::connection::AgentStatus;

/// What the Shortcuts page shows.
#[derive(Debug, Clone, Default)]
pub struct ShortcutsState {
    /// The daemon's last answer. `None` until the page is first shown.
    pub list: Option<ShortcutList>,
    /// The keys the macOS shortcut listener dictates with, as the daemon
    /// last answered. `None` until read.
    pub hotkey: Option<String>,
    /// The keys it reads aloud with, the same way.
    pub read_aloud_hotkey: Option<String>,
    /// Where the shortcut listener's agent stands with macOS. `None` until
    /// read, and always on other systems.
    pub listener: Option<AgentStatus>,
    /// The shortcut being added or removed, until the daemon answers: the
    /// desktop may be asking the user about it.
    pub changing: Option<ShortcutId>,
    /// The shortcuts the page saw go from set up to missing, until they are
    /// set up again. On Hyprland the user's bind in its config can go too.
    pub removed: Vec<ShortcutId>,
    /// On macOS, the shortcut whose new keys the page is recording, while it
    /// does. The listener is paused meanwhile, so every key press reaches the
    /// app.
    pub recording: Option<ShortcutId>,
    /// Counts the recordings, so the renewal of an earlier one's pause does
    /// not renew this one's twice.
    pub recording_turn: u64,
}

impl ShortcutsState {
    /// The keys the macOS shortcut listener has for `shortcut`, once read.
    #[must_use]
    pub const fn hotkey_of(&self, shortcut: ShortcutId) -> Option<&String> {
        match shortcut {
            ShortcutId::Dictate => self.hotkey.as_ref(),
            ShortcutId::ReadAloud => self.read_aloud_hotkey.as_ref(),
        }
    }

    /// Where [`hotkey_of`](Self::hotkey_of) keeps `shortcut`'s keys.
    pub const fn hotkey_mut(&mut self, shortcut: ShortcutId) -> &mut Option<String> {
        match shortcut {
            ShortcutId::Dictate => &mut self.hotkey,
            ShortcutId::ReadAloud => &mut self.read_aloud_hotkey,
        }
    }
}
