// SPDX-License-Identifier: GPL-3.0-only
//! What `/v1/shortcuts` speaks: Super Voice's keyboard shortcuts, and where
//! each one stands on this desktop.
//!
//! The daemon owns the shortcuts, so every client sees the same answer and
//! none has to write desktop settings itself. How it puts a shortcut on the
//! desktop is the [`ShortcutMethod`]; a client shows it, it does not choose it.

use serde::{Deserialize, Serialize};
use super_engine_protocol::wire_enum_strings;

/// One of Super Voice's shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShortcutId {
    /// Record, transcribe, and type what was said: `voice record --write`.
    Dictate,
    /// Read the selected or copied text aloud: `voice speak --read`.
    ReadAloud,
}

wire_enum_strings!(ShortcutId {
    Dictate => "dictate",
    ReadAloud => "read_aloud",
});

impl ShortcutId {
    /// Every shortcut, in the order a list shows them.
    pub const ALL: [Self; 2] = [Self::Dictate, Self::ReadAloud];
}

/// How the daemon puts shortcuts on this desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutMethod {
    /// COSMIC: an entry in its custom-shortcuts file, which runs the command.
    Cosmic,
    /// The desktop's `GlobalShortcuts` portal. The desktop asks the user which
    /// keys to use, and tells the daemon when they are pressed.
    Portal,
    /// Windows: the daemon registers the keys itself, while it runs, and runs
    /// the command when they are pressed. Windows has no setting that runs a
    /// command on a key, so nothing else could.
    Windows,
    /// Neither. The user binds the command in the desktop's own settings.
    Manual,
}

wire_enum_strings!(ShortcutMethod {
    Cosmic => "cosmic",
    Portal => "portal",
    Windows => "windows",
    Manual => "manual",
});

/// Where one shortcut stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutState {
    /// Set up, on [`Shortcut::keys`].
    Installed,
    /// Not set up, and its keys are free: `POST /shortcuts/{id}` adds it.
    Missing,
    /// Not set up, and another shortcut holds its keys. The user binds the
    /// command to other keys. On Windows, another app registered them: adding
    /// it works once that app lets go of them.
    Taken,
    /// This desktop has no method the daemon can use. The user binds the
    /// command in the desktop's settings.
    Manual,
}

wire_enum_strings!(ShortcutState {
    Installed => "installed",
    Missing => "missing",
    Taken => "taken",
    Manual => "manual",
});

/// One shortcut on `GET /shortcuts`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Shortcut {
    pub id: ShortcutId,
    pub state: ShortcutState,
    /// The keys, as people write them. `installed`: the keys it is on, which
    /// may be others than its own if the user rebound it, and empty when the
    /// desktop does not say. Otherwise the keys it would take, or that
    /// another shortcut holds.
    #[cfg_attr(feature = "openapi", schema(example = "Super+Shift+Space"))]
    pub keys: String,
    /// What the shortcut runs, for binding it by hand.
    #[cfg_attr(feature = "openapi", schema(example = "voice speak --read"))]
    pub command: String,
    /// The global shortcut the desktop registers it as, which keys are bound
    /// to in the desktop's config: `<app id>:<id>`, such as
    /// `super-voice-app:dictate`. Only on Hyprland, and only once the daemon
    /// knows the app id the portal registers it under. Absent otherwise, and
    /// from a daemon older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "super-voice-app:dictate"))]
    pub global_shortcut: Option<String>,
    /// The line that binds its own keys to [`Shortcut::global_shortcut`] in
    /// the desktop's config, for the user to paste where
    /// [`ShortcutList::user_binds_keys`]. Present with `global_shortcut`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(
            example = "hl.bind(\"SUPER + space\", hl.dsp.global(\"super-voice-app:dictate\"), { description = \"super-voice-app:dictate\" })"
        )
    )]
    pub config_line: Option<String>,
}

/// What `/shortcuts` answers with: the method, and every shortcut.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ShortcutList {
    /// Always `success`.
    #[cfg_attr(feature = "openapi", schema(example = "success"))]
    pub status: String,
    pub method: ShortcutMethod,
    /// Whether `DELETE /shortcuts/{id}` takes a shortcut off the desktop, so
    /// a client offers to remove one: on COSMIC, on Windows, and through the
    /// portal on KDE Plasma, GNOME and Hyprland. Through the portal elsewhere it only
    /// stops Super Voice binding it, and the desktop keeps it until the user
    /// removes it in its own settings.
    pub removable: bool,
    /// Whether the user binds the keys in the desktop's config. Hyprland's
    /// portal registers each shortcut as a global shortcut,
    /// [`Shortcut::global_shortcut`], and binds no keys: the daemon binds
    /// them in Hyprland's config, and where it cannot, as when the config is
    /// a link into a dotfiles repository or cannot be written, this is true.
    /// An `installed` shortcut with no bind has empty `keys`, and does
    /// nothing until keys are bound to it, as [`Shortcut::config_line`]
    /// does. Absent, from a daemon older than this field, is false.
    #[serde(default)]
    pub user_binds_keys: bool,
    /// The desktop the daemon runs in, as `XDG_CURRENT_DESKTOP` names it:
    /// `GNOME`, `KDE`, or a `:`-separated list such as `ubuntu:GNOME`. Empty
    /// when it is not set. A client says by it where the user finds a
    /// shortcut in the desktop's settings.
    #[cfg_attr(feature = "openapi", schema(example = "GNOME"))]
    pub desktop: String,
    /// Every shortcut, in [`ShortcutId::ALL`]'s order.
    pub shortcuts: Vec<Shortcut>,
}

/// How long a pause of the shortcut listener lasts unless it is renewed:
/// what `POST /shortcuts/pause` gives. A client that stops renewing it, by
/// crashing or quitting, leaves the shortcuts off for no longer than this.
pub const PAUSE_SECONDS: u64 = 30;

/// How often a client renews its pause, well inside [`PAUSE_SECONDS`], so one
/// late renewal does not let the shortcuts back on while keys are recorded.
pub const PAUSE_RENEW_SECONDS: u64 = 10;

/// What `/shortcuts/pause` answers with: whether the macOS shortcut listener
/// is paused, so a client recording new keys gets every key press.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ShortcutPause {
    /// Always `success`.
    #[cfg_attr(feature = "openapi", schema(example = "success"))]
    pub status: String,
    /// Whether the listener holds no keys now.
    pub paused: bool,
    /// How long the pause lasts unless it is renewed, in whole seconds. `0`
    /// when not paused.
    #[cfg_attr(feature = "openapi", schema(example = 30))]
    pub seconds_left: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An answer from a daemon older than `user_binds_keys` and
    /// `global_shortcut` still reads, without them.
    #[test]
    fn an_older_daemons_list_still_reads() {
        let old = r#"{
            "status": "success", "method": "portal", "removable": false,
            "desktop": "Hyprland",
            "shortcuts": [
                {"id": "dictate", "state": "installed", "keys": "", "command": "voice record --write"}
            ]
        }"#;
        let list: ShortcutList = serde_json::from_str(old).expect("reads");
        assert!(!list.user_binds_keys);
        assert_eq!(list.shortcuts[0].global_shortcut, None);
        assert_eq!(list.shortcuts[0].config_line, None);
    }

    /// The new fields are added, not changed: a list without a global
    /// shortcut writes none, and one with it writes the name.
    #[test]
    fn a_list_writes_the_new_fields_only_when_they_say_something() {
        let shortcut = |global_shortcut: Option<String>| Shortcut {
            id: ShortcutId::Dictate,
            state: ShortcutState::Installed,
            keys: String::new(),
            command: "voice record --write".into(),
            config_line: global_shortcut.as_ref().map(|g| format!("bind {g}")),
            global_shortcut,
        };
        let list = |user_binds_keys, global_shortcut| ShortcutList {
            status: "success".into(),
            method: ShortcutMethod::Portal,
            removable: true,
            user_binds_keys,
            desktop: "Hyprland".into(),
            shortcuts: vec![shortcut(global_shortcut)],
        };
        let kde = serde_json::to_value(list(false, None)).expect("writes");
        assert_eq!(kde["user_binds_keys"], false);
        assert!(
            kde["shortcuts"][0].get("global_shortcut").is_none(),
            "{kde}"
        );
        assert!(kde["shortcuts"][0].get("config_line").is_none(), "{kde}");
        let hyprland = serde_json::to_value(list(true, Some("super-voice-app:dictate".into())))
            .expect("writes");
        assert_eq!(hyprland["user_binds_keys"], true);
        assert_eq!(
            hyprland["shortcuts"][0]["global_shortcut"],
            "super-voice-app:dictate"
        );
    }
}
