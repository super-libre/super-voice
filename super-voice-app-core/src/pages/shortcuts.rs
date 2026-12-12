// SPDX-License-Identifier: GPL-3.0-only
//! The Shortcuts page: asking the daemon where each shortcut stands, and
//! adding or removing one. The daemon answers every change with the whole
//! list, so the page shows what the desktop now has.
//!
//! On macOS the desktop binds nothing. The shortcuts there are the app
//! bundle's listener (`voice hotkey`), which listens for the keys the daemon
//! keeps for each shortcut, its `hotkey` (Dictate) and `read_aloud_hotkey`
//! (Read aloud) settings: the page reads, changes and resets them, and says
//! whether the listener's agent is set to run. While it records new keys it
//! pauses the listener through the daemon (`/shortcuts/pause`), renewing the
//! pause until the recording ends, so the keys the listener holds reach the
//! app instead of dictating or reading aloud.

use super_voice_shared::daemon::http_client::{HttpError, error_code};
use super_voice_shared::models::hotkey;
use super_voice_shared::models::protocol::ErrorCode;
use super_voice_shared::models::shortcuts::{
    Shortcut, ShortcutId, ShortcutList, ShortcutMethod, ShortcutState,
};

use crate::daemon::client::v1::settings::hotkey as hotkey_client;
use crate::daemon::client::v1::shortcuts as client;
use crate::state::connection::AgentStatus;
use crate::state::shortcuts::ShortcutsState;

/// What happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// Read the list again: the page was opened.
    Refresh,
    Loaded(Result<ShortcutList, String>),
    Add(ShortcutId),
    Remove(ShortcutId),
    /// The daemon's answer to Add or Remove.
    Changed(Result<ShortcutList, ChangeError>),
    /// Read the listener's keys and its agent again: the page was opened, on
    /// macOS.
    RefreshListener,
    /// The daemon's answer about a shortcut's keys: to a read, a change or a
    /// reset.
    HotkeyRead(ShortcutId, Result<String, String>),
    /// Listen for this binding for the shortcut instead.
    SetHotkey(ShortcutId, String),
    /// Go back to the shortcut's default binding.
    ResetHotkey(ShortcutId),
    /// The daemon's answer to [`Input::SetHotkey`] or [`Input::ResetHotkey`].
    HotkeySaved(ShortcutId, Result<String, String>),
    /// Another client changed the shortcut's keys.
    HotkeyChanged(ShortcutId),
    /// The listener's agent was read.
    ListenerRead(AgentStatus),
    /// Register was pressed.
    RegisterListener,
    /// The answer to registering.
    ListenerRegistered(Result<(), String>),
    /// Open Login Items was pressed.
    OpenLoginItems,
    /// Change was pressed: record the next key press as the shortcut's keys.
    StartRecording(ShortcutId),
    /// The recording ended: keys were pressed, it was cancelled, or the
    /// recorder lost focus.
    StopRecording,
    /// The daemon's answer to pausing the listener for recording `turn`, once
    /// the pause is due for renewal.
    PauseHeld(u64, Result<(), String>),
    /// The daemon's answer to ending the pause.
    Resumed(Result<(), String>),
}

/// What the app should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    List,
    Add(ShortcutId),
    Remove(ShortcutId),
    /// Read a shortcut's keys ([`run_read_hotkey`]).
    ReadHotkey(ShortcutId),
    /// Store this binding as the shortcut's keys ([`run_save_hotkey`]).
    SaveHotkey(ShortcutId, String),
    /// Go back to the shortcut's default keys ([`run_reset_hotkey`]).
    ResetHotkey(ShortcutId),
    /// Read where the listener's agent stands ([`read_listener`], blocking).
    ReadListener,
    /// Register the listener's agent ([`register_listener`], blocking).
    RegisterListener,
    /// Open System Settings at Login Items ([`open_login_items`]).
    OpenLoginItems,
    /// Pause the listener, or renew the pause, for recording `turn`
    /// ([`run_pause_shortcuts`]).
    PauseShortcuts(u64),
    /// End the listener's pause ([`run_resume_shortcuts`]).
    ResumeShortcuts,
}

/// Something to tell the user. The app says it in its own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    CouldNotLoad(String),
    CouldNotChange(String),
    /// These keys cannot be the shortcut, for this reason: the shared check
    /// said so, or the daemon did.
    HotkeyRefused(String),
    /// These keys are the other shortcut's already.
    HotkeyHeldBy(ShortcutId),
    /// The listener's agent could not be registered.
    CouldNotRegister(String),
}

/// What an input came to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub effects: Vec<Effect>,
    /// Take the page's notice down.
    pub clear_notice: bool,
    pub notice: Option<Notice>,
}

/// Take in `input`, and say what to do.
pub fn update(state: &mut ShortcutsState, input: Input) -> Outcome {
    match input {
        Input::Refresh => Outcome {
            effects: vec![Effect::List],
            ..Outcome::default()
        },
        // One change at a time: the desktop may be asking the user about the
        // first, and its button waits for the answer.
        Input::Add(_) | Input::Remove(_) if state.changing.is_some() => Outcome::default(),
        Input::Add(id) => {
            state.changing = Some(id);
            Outcome {
                effects: vec![Effect::Add(id)],
                clear_notice: true,
                notice: None,
            }
        }
        Input::Remove(id) => {
            state.changing = Some(id);
            Outcome {
                effects: vec![Effect::Remove(id)],
                clear_notice: true,
                notice: None,
            }
        }
        Input::Loaded(Ok(list)) => {
            take_list(state, list);
            Outcome::default()
        }
        Input::Changed(Ok(list)) => {
            state.changing = None;
            take_list(state, list);
            Outcome::default()
        }
        Input::Loaded(Err(e)) => Outcome {
            notice: Some(Notice::CouldNotLoad(e)),
            ..Outcome::default()
        },
        // Read the list again: what failed may have changed something. The
        // user turning the shortcut down in the desktop's own dialog is their
        // answer, not a failure: the page offers to add it again.
        Input::Changed(Err(e)) => {
            state.changing = None;
            changed_failed(e)
        }
        input => update_listener(state, input),
    }
}

/// Keep the daemon's answer, and which shortcuts it took off since the
/// last: a shortcut that was set up and is missing now was removed, and one
/// set up again is not.
fn take_list(state: &mut ShortcutsState, list: ShortcutList) {
    let was_set_up = |id: ShortcutId| {
        state.list.as_ref().is_some_and(|before| {
            before
                .shortcuts
                .iter()
                .any(|s| s.id == id && s.state == ShortcutState::Installed)
        })
    };
    let removed: Vec<ShortcutId> = list
        .shortcuts
        .iter()
        .filter(|s| s.state == ShortcutState::Missing && was_set_up(s.id))
        .map(|s| s.id)
        .collect();
    state.removed.retain(|id| {
        list.shortcuts
            .iter()
            .any(|s| s.id == *id && s.state == ShortcutState::Missing)
    });
    for id in removed {
        if !state.removed.contains(&id) {
            state.removed.push(id);
        }
    }
    state.list = Some(list);
}

/// A change to the daemon's shortcuts failed.
fn changed_failed(e: ChangeError) -> Outcome {
    match e {
        ChangeError::TurnedDown => {
            log::info!("The shortcut was turned down in the desktop's dialog");
            Outcome {
                effects: vec![Effect::List],
                ..Outcome::default()
            }
        }
        ChangeError::Failed(e) => {
            log::warn!("Could not change a shortcut: {e}");
            Outcome {
                effects: vec![Effect::List],
                clear_notice: false,
                notice: Some(Notice::CouldNotChange(e)),
            }
        }
    }
}

/// The macOS listener's half of [`update`].
fn update_listener(state: &mut ShortcutsState, input: Input) -> Outcome {
    let effects = |effects| Outcome {
        effects,
        ..Outcome::default()
    };
    match input {
        Input::RefreshListener => effects(
            ShortcutId::ALL
                .into_iter()
                .map(Effect::ReadHotkey)
                .chain([Effect::ReadListener])
                .collect(),
        ),
        Input::HotkeyChanged(id) => effects(vec![Effect::ReadHotkey(id)]),
        Input::HotkeyRead(id, Ok(binding)) | Input::HotkeySaved(id, Ok(binding)) => {
            *state.hotkey_mut(id) = Some(binding);
            Outcome::default()
        }
        Input::HotkeyRead(_, Err(e)) => Outcome {
            notice: Some(Notice::CouldNotLoad(e)),
            ..Outcome::default()
        },
        // Checked here first, with the check the daemon makes, so a binding
        // it would refuse is refused at once and in the user's words.
        Input::SetHotkey(id, binding) => {
            let others: Vec<(ShortcutId, &str)> = ShortcutId::ALL
                .into_iter()
                .filter_map(|other| Some((other, state.hotkey_of(other)?.as_str())))
                .collect();
            match hotkey::validate_for(id, &binding, &others) {
                Ok(parsed) => Outcome {
                    effects: vec![Effect::SaveHotkey(id, parsed.to_string())],
                    clear_notice: true,
                    notice: None,
                },
                Err(hotkey::BindingError::HeldBy(other)) => Outcome {
                    notice: Some(Notice::HotkeyHeldBy(other)),
                    ..Outcome::default()
                },
                Err(e) => Outcome {
                    notice: Some(Notice::HotkeyRefused(e.to_string())),
                    ..Outcome::default()
                },
            }
        }
        // The other shortcut may have the default keys: the daemon says so.
        Input::ResetHotkey(id) => Outcome {
            effects: vec![Effect::ResetHotkey(id)],
            clear_notice: true,
            notice: None,
        },
        // Read the keys again: the page shows what the daemon has.
        Input::HotkeySaved(id, Err(e)) => {
            log::warn!("Could not change the {id} shortcut's keys: {e}");
            Outcome {
                effects: vec![Effect::ReadHotkey(id)],
                clear_notice: false,
                notice: Some(Notice::HotkeyRefused(e)),
            }
        }
        Input::ListenerRead(status) => {
            state.listener = Some(status);
            Outcome::default()
        }
        Input::RegisterListener => Outcome {
            effects: vec![Effect::RegisterListener],
            clear_notice: true,
            notice: None,
        },
        Input::ListenerRegistered(result) => Outcome {
            effects: vec![Effect::ReadListener],
            clear_notice: false,
            notice: result.err().map(Notice::CouldNotRegister),
        },
        Input::OpenLoginItems => effects(vec![Effect::OpenLoginItems]),
        input @ (Input::StartRecording(_)
        | Input::StopRecording
        | Input::PauseHeld(..)
        | Input::Resumed(_)) => update_recording(state, input),
        // The daemon's shortcuts, which `update` takes.
        Input::Refresh
        | Input::Loaded(_)
        | Input::Add(_)
        | Input::Remove(_)
        | Input::Changed(_) => Outcome::default(),
    }
}

/// Recording a shortcut's new keys, and the listener's pause around it.
fn update_recording(state: &mut ShortcutsState, input: Input) -> Outcome {
    let effects = |effects| Outcome {
        effects,
        ..Outcome::default()
    };
    match input {
        // From one row to another, the pause goes on.
        Input::StartRecording(id) if state.recording.is_some() => {
            state.recording = Some(id);
            Outcome::default()
        }
        Input::StartRecording(id) => {
            state.recording = Some(id);
            state.recording_turn += 1;
            effects(vec![Effect::PauseShortcuts(state.recording_turn)])
        }
        Input::StopRecording => match state.recording.take() {
            Some(_) => effects(vec![Effect::ResumeShortcuts]),
            None => Outcome::default(),
        },
        // Renewed while this recording lasts. One that ended, or a later one
        // with a pause of its own, renews nothing here.
        Input::PauseHeld(turn, Ok(())) => {
            if state.recording.is_some() && turn == state.recording_turn {
                effects(vec![Effect::PauseShortcuts(turn)])
            } else {
                Outcome::default()
            }
        }
        // Not renewed: a daemon without the pause would refuse it again. The
        // recording goes on, and keys the listener holds may not reach it.
        Input::PauseHeld(_, Err(e)) => {
            log::warn!("Could not pause the shortcut listener while recording keys: {e}");
            Outcome::default()
        }
        Input::Resumed(Err(e)) => {
            log::warn!("Could not end the shortcut listener's pause: {e}");
            Outcome::default()
        }
        _ => Outcome::default(),
    }
}

/// What the listener's row offers for its agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenerFix {
    /// Set to run: nothing to offer.
    None,
    /// Not registered: Register.
    Register,
    /// Switched off in Login Items: Open Login Items.
    TurnOn,
    /// The app is not running from its bundle, which carries the agent:
    /// nothing it can do.
    NotInBundle,
}

/// What the listener's row offers, once its agent was read.
#[must_use]
pub fn listener_fix(state: &ShortcutsState) -> Option<ListenerFix> {
    state.listener.map(|status| match status {
        AgentStatus::Enabled => ListenerFix::None,
        AgentStatus::NotRegistered => ListenerFix::Register,
        AgentStatus::RequiresApproval => ListenerFix::TurnOn,
        AgentStatus::NotInBundle => ListenerFix::NotInBundle,
    })
}

/// The listener's keys, as the page shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyKeys {
    /// The binding, as the daemon has it.
    pub binding: String,
    /// As a Mac shows it: `⌃⌥Space`.
    pub symbols: String,
    /// Whether it is the default, which Reset goes back to.
    pub is_default: bool,
}

/// The listener's keys for `shortcut`, once read. A binding this build
/// cannot read (a newer daemon's) shows as the daemon wrote it.
#[must_use]
pub fn hotkey_keys(state: &ShortcutsState, shortcut: ShortcutId) -> Option<HotkeyKeys> {
    let binding = state.hotkey_of(shortcut)?.clone();
    Some(match hotkey::Binding::parse(&binding) {
        Ok(parsed) => HotkeyKeys {
            symbols: parsed.symbols(),
            is_default: parsed.is_default_for(shortcut),
            binding,
        },
        Err(_) => HotkeyKeys {
            symbols: binding.clone(),
            is_default: false,
            binding,
        },
    })
}

/// What a key press records as the listener's keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyPress {
    /// These keys: hand `binding` to [`Input::SetHotkey`].
    Keys { binding: String, symbols: String },
    /// A key that types something, pressed with no modifier: keep listening.
    NeedsModifier,
    /// A key the listener cannot use: keep listening.
    Unusable,
}

/// What a key press records, as a toolkit names it: the modifiers held and
/// the key's name, such as `r`, `1`, `space`, `f5`, `up` or `pageup` (GPUI's
/// names, which the binding grammar reads in any case).
#[must_use]
pub fn key_press_named(modifiers: hotkey::Modifiers, key: &str) -> KeyPress {
    // A `+` would read as a separator, and an empty key as no key.
    if key.is_empty() || key.contains('+') {
        return KeyPress::Unusable;
    }
    let mut written = String::new();
    for (modifier, name) in [
        (hotkey::Modifiers::CONTROL, "ctrl"),
        (hotkey::Modifiers::OPTION, "alt"),
        (hotkey::Modifiers::SHIFT, "shift"),
        (hotkey::Modifiers::COMMAND, "cmd"),
    ] {
        if modifiers.contains(modifier) {
            written.push_str(name);
            written.push('+');
        }
    }
    written.push_str(key);
    let Ok(binding) = hotkey::Binding::parse(&written) else {
        return KeyPress::Unusable;
    };
    match binding.check_usable() {
        Ok(()) => KeyPress::Keys {
            binding: binding.to_string(),
            symbols: binding.symbols(),
        },
        Err(hotkey::BindingError::NoModifier) => KeyPress::NeedsModifier,
        Err(_) => KeyPress::Unusable,
    }
}

/// What a daemon event means for the page: another client changed one of
/// the listener's shortcuts' keys.
#[must_use]
pub fn heard(event: &crate::events::Event) -> Option<Input> {
    crate::events::setting_changed(event)
        .and_then(hotkey::shortcut_with_setting)
        .map(Input::HotkeyChanged)
}

/// A shortcut's default keys, as a Mac shows them: what Reset goes back to.
#[must_use]
pub fn default_symbols(shortcut: ShortcutId) -> String {
    hotkey::Binding::default_for(shortcut).symbols()
}

/// What a key press on a Mac records: `key_code` is an `NSEvent`'s
/// `keyCode`, `modifier_flags` its `modifierFlags` (the raw value).
#[must_use]
pub fn key_press(key_code: u16, modifier_flags: u64) -> KeyPress {
    let modifiers = hotkey::Modifiers::from_mac_flags(modifier_flags);
    let Some(binding) = hotkey::Binding::from_mac_key(key_code, modifiers) else {
        return KeyPress::Unusable;
    };
    match binding.check_usable() {
        Ok(()) => KeyPress::Keys {
            binding: binding.to_string(),
            symbols: binding.symbols(),
        },
        Err(hotkey::BindingError::NoModifier) => KeyPress::NeedsModifier,
        Err(_) => KeyPress::Unusable,
    }
}

pub async fn run_read_hotkey(shortcut: ShortcutId) -> Input {
    Input::HotkeyRead(
        shortcut,
        hotkey_client::get_hotkey(shortcut)
            .await
            .map_err(|e| e.to_string()),
    )
}

pub async fn run_save_hotkey(shortcut: ShortcutId, binding: String) -> Input {
    Input::HotkeySaved(
        shortcut,
        hotkey_client::set_hotkey(shortcut, binding)
            .await
            .map_err(|e| e.to_string()),
    )
}

pub async fn run_reset_hotkey(shortcut: ShortcutId) -> Input {
    Input::HotkeySaved(
        shortcut,
        hotkey_client::clear_hotkey(shortcut)
            .await
            .map_err(|e| e.to_string()),
    )
}

/// Held around each pause and its end on their way to the daemon, so they
/// reach it in the order the page asked: an end that overtook its pause would
/// leave the shortcuts off until the pause ran out.
static PAUSE_ORDER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Pause the listener for recording `turn`, then wait until the pause is due
/// for renewal. A refusal answers at once.
pub async fn run_pause_shortcuts(turn: u64) -> Input {
    use super_voice_shared::models::shortcuts::PAUSE_RENEW_SECONDS;
    let paused = {
        let _in_order = PAUSE_ORDER.lock().await;
        client::pause_shortcuts().await
    };
    if let Err(e) = paused {
        return Input::PauseHeld(turn, Err(e.to_string()));
    }
    tokio::time::sleep(std::time::Duration::from_secs(PAUSE_RENEW_SECONDS)).await;
    Input::PauseHeld(turn, Ok(()))
}

/// End the listener's pause: it takes its keys again.
pub async fn run_resume_shortcuts() -> Input {
    let _in_order = PAUSE_ORDER.lock().await;
    Input::Resumed(
        client::resume_shortcuts()
            .await
            .map(|_| ())
            .map_err(|e| e.to_string()),
    )
}

/// Where the listener's agent stands. Blocking: `ServiceManagement` answers
/// over XPC. Outside macOS there is no agent.
#[must_use]
pub fn read_listener() -> Input {
    #[cfg(target_os = "macos")]
    {
        Input::ListenerRead(
            super_voice_shared::launch_agents::Agent::Hotkey
                .status()
                .into(),
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        Input::ListenerRead(AgentStatus::NotInBundle)
    }
}

/// Register the listener's agent, which starts it and runs it at every login.
/// Blocking, as [`read_listener`].
#[must_use]
pub fn register_listener() -> Input {
    #[cfg(target_os = "macos")]
    {
        let agent = super_voice_shared::launch_agents::Agent::Hotkey;
        Input::ListenerRegistered(agent.register().map_err(|e| format!("{e:#}")))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Input::ListenerRegistered(Err("there is no shortcut listener here".to_string()))
    }
}

/// Open System Settings at General › Login Items, the one place an agent the
/// user switched off goes back on. Does nothing outside macOS.
pub fn open_login_items() {
    #[cfg(target_os = "macos")]
    super_voice_shared::launch_agents::open_login_items_settings();
}

/// Why adding or removing a shortcut came to no change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeError {
    /// The user turned the shortcut down in the desktop's own dialog: the
    /// daemon's `shortcut_refused` code.
    TurnedDown,
    /// Anything else, as the daemon or this client said it.
    Failed(String),
}

impl ChangeError {
    /// The error a failed change is: read by the daemon's code, never by its
    /// words.
    fn of(error: &HttpError) -> Self {
        match error_code(error) {
            Some(ErrorCode::ShortcutRefused) => Self::TurnedDown,
            _ => Self::Failed(error.to_string()),
        }
    }
}

/// Where a shortcut the daemon set up is changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangedIn {
    /// COSMIC's keyboard settings.
    Cosmic,
    /// GNOME keeps an app's shortcuts on the app's page in its Settings.
    Gnome,
    /// Hyprland's config, where the daemon bound it.
    Hyprland,
    /// Nowhere: on Windows Super Voice registers the keys itself.
    Windows,
    /// The desktop's own settings.
    Desktop,
}

/// What a shortcut's row shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// Set up on `keys`, and the daemon can take it off: Remove.
    Removable { keys: String, changed_in: ChangedIn },
    /// Set up through the desktop, which keeps it: changed there, Added
    /// shown greyed out.
    Added { keys: String },
    /// Not set up, its keys free: Add.
    Missing { keys: String },
    /// Not set up, another shortcut holds `keys`: bind `command` by hand.
    Taken { keys: String, command: String },
    /// Not set up, on Windows, where another app holds `keys`: Add again
    /// once it lets go of them. Windows has no place to bind a command by
    /// hand.
    TakenByApp { keys: String },
    /// Not set up on Hyprland, another bind holds `keys`: the user adds
    /// `config_line`, its own keys in it, to Hyprland's config with other
    /// keys.
    TakenInConfig { keys: String, config_line: String },
    /// This desktop has no method the daemon can use: bind `command` in its
    /// settings.
    Elsewhere { command: String },
    /// Added, on Hyprland, with no keys bound to it: the user binds them in
    /// its config, to `global_shortcut`, as `config_line` does. Both are
    /// unknown while the daemon cannot tell the name. `can_edit` when the
    /// daemon can write the config, but no bind runs it, as when the user
    /// took the line out: otherwise the daemon cannot change the config.
    /// Remove when the daemon can take it off.
    BindInConfig {
        global_shortcut: Option<String>,
        config_line: Option<String>,
        can_edit: bool,
        removable: bool,
    },
    /// Not added, on Hyprland where the daemon cannot change the config:
    /// Add, then bind keys to it there. `removed` when the page saw it
    /// removed: the user's `config_line` does nothing now, and can go.
    NotAddedInConfig {
        global_shortcut: Option<String>,
        config_line: Option<String>,
        removed: bool,
    },
}

/// What `shortcut`'s row shows, on the desktop `list` describes. `removed`
/// are the shortcuts the page saw removed ([`ShortcutsState::removed`]).
#[must_use]
pub fn row(shortcut: &Shortcut, list: &ShortcutList, removed: &[ShortcutId]) -> Row {
    let keys = shortcut.keys.clone();
    let command = shortcut.command.clone();
    let global_shortcut = shortcut.global_shortcut.clone();
    let config_line = shortcut.config_line.clone();
    let hyprland = list.method == ShortcutMethod::Portal && is_hyprland(&list.desktop);
    match shortcut.state {
        // Hyprland's portal binds no keys: one with none needs a bind in its
        // config.
        ShortcutState::Installed if hyprland && keys.is_empty() => Row::BindInConfig {
            global_shortcut,
            config_line,
            can_edit: !list.user_binds_keys,
            removable: list.removable,
        },
        ShortcutState::Missing if list.user_binds_keys => Row::NotAddedInConfig {
            global_shortcut,
            config_line,
            removed: removed.contains(&shortcut.id),
        },
        ShortcutState::Installed if list.removable => Row::Removable {
            keys,
            changed_in: if list.method == ShortcutMethod::Cosmic {
                ChangedIn::Cosmic
            } else if list.method == ShortcutMethod::Windows {
                ChangedIn::Windows
            } else if is_gnome(&list.desktop) {
                ChangedIn::Gnome
            } else if hyprland {
                ChangedIn::Hyprland
            } else {
                ChangedIn::Desktop
            },
        },
        ShortcutState::Installed => Row::Added { keys },
        ShortcutState::Missing => Row::Missing { keys },
        ShortcutState::Taken if list.method == ShortcutMethod::Windows => Row::TakenByApp { keys },
        ShortcutState::Taken => match config_line.filter(|_| hyprland) {
            Some(config_line) => Row::TakenInConfig { keys, config_line },
            None => Row::Taken { keys, command },
        },
        ShortcutState::Manual => Row::Elsewhere { command },
    }
}

/// Whether `desktop`, an `XDG_CURRENT_DESKTOP`, names GNOME.
#[must_use]
pub fn is_gnome(desktop: &str) -> bool {
    desktop.split(':').any(|d| d.eq_ignore_ascii_case("GNOME"))
}

/// Whether `desktop`, an `XDG_CURRENT_DESKTOP`, names Hyprland.
#[must_use]
pub fn is_hyprland(desktop: &str) -> bool {
    desktop
        .split(':')
        .any(|d| d.eq_ignore_ascii_case("Hyprland"))
}

pub async fn run_list() -> Input {
    Input::Loaded(client::list_shortcuts().await.map_err(|e| e.to_string()))
}

pub async fn run_add(id: ShortcutId) -> Input {
    Input::Changed(
        client::add_shortcut(id)
            .await
            .map_err(|e| ChangeError::of(&e)),
    )
}

pub async fn run_remove(id: ShortcutId) -> Input {
    Input::Changed(
        client::remove_shortcut(id)
            .await
            .map_err(|e| ChangeError::of(&e)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Recording pauses the listener once, renews the pause while it lasts,
    /// and ends it once, however it ends.
    #[test]
    fn recording_pauses_the_listener_until_it_ends() {
        use ShortcutId::{Dictate, ReadAloud};
        let mut state = ShortcutsState::default();
        let started = update(&mut state, Input::StartRecording(Dictate));
        assert_eq!(started.effects, [Effect::PauseShortcuts(1)]);
        assert_eq!(state.recording, Some(Dictate));

        // Change on the other row: the same recording, the same pause.
        let moved = update(&mut state, Input::StartRecording(ReadAloud));
        assert!(moved.effects.is_empty());
        assert_eq!(state.recording, Some(ReadAloud));

        let renewed = update(&mut state, Input::PauseHeld(1, Ok(())));
        assert_eq!(renewed.effects, [Effect::PauseShortcuts(1)]);

        let stopped = update(&mut state, Input::StopRecording);
        assert_eq!(stopped.effects, [Effect::ResumeShortcuts]);
        assert_eq!(state.recording, None);
        // Ended once: a blur after the keys were taken ends nothing.
        assert!(update(&mut state, Input::StopRecording).effects.is_empty());
        // The pause of a recording that ended is not renewed.
        assert!(
            update(&mut state, Input::PauseHeld(1, Ok(())))
                .effects
                .is_empty()
        );
    }

    /// A new recording's pause is its own: the renewal of the one before
    /// does not renew it a second time.
    #[test]
    fn an_earlier_recordings_renewal_renews_nothing() {
        use ShortcutId::Dictate;
        let mut state = ShortcutsState::default();
        update(&mut state, Input::StartRecording(Dictate));
        update(&mut state, Input::StopRecording);
        let again = update(&mut state, Input::StartRecording(Dictate));
        assert_eq!(again.effects, [Effect::PauseShortcuts(2)]);
        assert!(
            update(&mut state, Input::PauseHeld(1, Ok(())))
                .effects
                .is_empty()
        );
        assert_eq!(
            update(&mut state, Input::PauseHeld(2, Ok(()))).effects,
            [Effect::PauseShortcuts(2)]
        );
    }

    /// A daemon that refuses the pause is not asked again; the recording
    /// goes on, and ending it still asks to end the pause.
    #[test]
    fn a_refused_pause_is_not_renewed() {
        use ShortcutId::Dictate;
        let mut state = ShortcutsState::default();
        update(&mut state, Input::StartRecording(Dictate));
        let refused = update(
            &mut state,
            Input::PauseHeld(1, Err("not_found (HTTP 404)".into())),
        );
        assert!(refused.effects.is_empty());
        assert_eq!(refused.notice, None);
        assert_eq!(state.recording, Some(Dictate));
        assert_eq!(
            update(&mut state, Input::StopRecording).effects,
            [Effect::ResumeShortcuts]
        );
        assert_eq!(
            update(&mut state, Input::Resumed(Err("down".into()))),
            Outcome::default()
        );
    }

    /// Keys pressed for a shortcut the other one has reach the check now that
    /// the listener lets go of them, which names the other shortcut.
    #[test]
    fn keys_the_other_shortcut_has_are_refused_after_the_recording() {
        use ShortcutId::{Dictate, ReadAloud};
        let mut state = ShortcutsState::default();
        update(
            &mut state,
            Input::HotkeyRead(ReadAloud, Ok("ctrl+alt+shift+Space".into())),
        );
        update(&mut state, Input::StartRecording(Dictate));
        let KeyPress::Keys { binding, .. } = key_press_named(
            hotkey::Modifiers::CONTROL | hotkey::Modifiers::OPTION | hotkey::Modifiers::SHIFT,
            "space",
        ) else {
            panic!("⌃⌥⇧Space is a binding");
        };
        assert_eq!(
            update(&mut state, Input::StopRecording).effects,
            [Effect::ResumeShortcuts]
        );
        let taken = update(&mut state, Input::SetHotkey(Dictate, binding));
        assert_eq!(taken.notice, Some(Notice::HotkeyHeldBy(ReadAloud)));
        assert!(taken.effects.is_empty());
    }

    /// Only the user saying no in the desktop's dialog goes without an error:
    /// every other failure is shown.
    #[test]
    fn only_a_refusal_is_the_user_turning_it_down() {
        let answer = |code: &str, message: &str| HttpError::Daemon {
            status: 409,
            code: Some(code.to_string()),
            message: Some(message.to_string()),
        };
        assert_eq!(
            ChangeError::of(&answer("shortcut_refused", "You said no.")),
            ChangeError::TurnedDown
        );
        // A message that names the code is not the code.
        assert_eq!(
            ChangeError::of(&answer("shortcut_keys_taken", "shortcut_refused")),
            ChangeError::Failed("shortcut_keys_taken: shortcut_refused (HTTP 409)".into())
        );
        let mut state = ShortcutsState::default();
        let refused = update(&mut state, Input::Changed(Err(ChangeError::TurnedDown)));
        assert_eq!(refused.notice, None);
        assert_eq!(refused.effects, [Effect::List]);
        let failed = update(
            &mut state,
            Input::Changed(Err(ChangeError::Failed("no bus".into()))),
        );
        assert_eq!(failed.notice, Some(Notice::CouldNotChange("no bus".into())));
    }

    /// Keys are checked before they are sent: ones the daemon would refuse
    /// are refused at once, and the rest go written the one way.
    #[test]
    fn keys_are_checked_before_they_are_saved() {
        use ShortcutId::Dictate;
        let mut state = ShortcutsState::default();
        let refused = update(&mut state, Input::SetHotkey(Dictate, "r".into()));
        assert!(refused.effects.is_empty());
        assert!(matches!(refused.notice, Some(Notice::HotkeyRefused(_))));

        let saved = update(&mut state, Input::SetHotkey(Dictate, "Cmd+Shift+r".into()));
        assert_eq!(
            saved.effects,
            [Effect::SaveHotkey(Dictate, "shift+cmd+KeyR".into())]
        );
        assert!(saved.clear_notice);

        update(
            &mut state,
            Input::HotkeySaved(Dictate, Ok("shift+cmd+KeyR".into())),
        );
        assert_eq!(
            hotkey_keys(&state, Dictate),
            Some(HotkeyKeys {
                binding: "shift+cmd+KeyR".into(),
                symbols: "⇧⌘R".into(),
                is_default: false,
            })
        );
        assert_eq!(hotkey_keys(&state, ShortcutId::ReadAloud), None);
    }

    /// Each shortcut keeps its own keys, Reset goes back to each one's own
    /// default, and keys the other shortcut has are refused at once, naming
    /// it.
    #[test]
    fn each_shortcut_has_keys_of_its_own() {
        use ShortcutId::{Dictate, ReadAloud};
        let mut state = ShortcutsState::default();
        update(
            &mut state,
            Input::HotkeyRead(Dictate, Ok("ctrl+alt+space".into())),
        );
        update(
            &mut state,
            Input::HotkeyRead(ReadAloud, Ok("ctrl+alt+shift+Space".into())),
        );
        let read = hotkey_keys(&state, ReadAloud).expect("read");
        assert_eq!(read.symbols, "⌃⌥⇧Space");
        assert!(read.is_default);
        assert!(hotkey_keys(&state, Dictate).expect("read").is_default);
        assert_eq!(default_symbols(ReadAloud), "⌃⌥⇧Space");
        assert_eq!(default_symbols(Dictate), "⌃⌥Space");

        let taken = update(
            &mut state,
            Input::SetHotkey(ReadAloud, "alt+ctrl+space".into()),
        );
        assert!(taken.effects.is_empty());
        assert_eq!(taken.notice, Some(Notice::HotkeyHeldBy(Dictate)));

        let saved = update(
            &mut state,
            Input::SetHotkey(ReadAloud, "cmd+shift+e".into()),
        );
        assert_eq!(
            saved.effects,
            [Effect::SaveHotkey(ReadAloud, "shift+cmd+KeyE".into())]
        );
        update(
            &mut state,
            Input::HotkeySaved(ReadAloud, Ok("shift+cmd+KeyE".into())),
        );
        assert_eq!(state.read_aloud_hotkey.as_deref(), Some("shift+cmd+KeyE"));
        assert_eq!(state.hotkey.as_deref(), Some("ctrl+alt+space"));
        assert!(!hotkey_keys(&state, ReadAloud).expect("read").is_default);
        assert_eq!(
            update(&mut state, Input::ResetHotkey(ReadAloud)).effects,
            [Effect::ResetHotkey(ReadAloud)]
        );
    }

    /// A change another client makes to either shortcut's keys is read again,
    /// and only that shortcut's.
    #[test]
    fn a_change_elsewhere_reads_that_shortcuts_keys() {
        use super_voice_shared::models::protocol::NotificationEvent;
        let changed = |setting: &str| {
            crate::events::Event::Status(NotificationEvent {
                event_type_field: "daemon_status_changed".into(),
                event_type: "daemon_status_changed".into(),
                client_id: "daemon".into(),
                timestamp: "2026-11-28T10:00:00Z".into(),
                data: serde_json::json!({"status": "settings_changed", "setting": setting}),
            })
        };
        assert_eq!(
            heard(&changed("hotkey")),
            Some(Input::HotkeyChanged(ShortcutId::Dictate))
        );
        assert_eq!(
            heard(&changed("read_aloud_hotkey")),
            Some(Input::HotkeyChanged(ShortcutId::ReadAloud))
        );
        assert_eq!(heard(&changed("volume")), None);
    }

    /// The daemon refusing keys says why, and the page reads what it has.
    #[test]
    fn a_refused_change_is_said_and_the_keys_read_again() {
        let mut state = ShortcutsState::default();
        let outcome = update(
            &mut state,
            Input::HotkeySaved(
                ShortcutId::ReadAloud,
                Err("invalid_value (HTTP 400)".into()),
            ),
        );
        assert_eq!(
            outcome.notice,
            Some(Notice::HotkeyRefused("invalid_value (HTTP 400)".into()))
        );
        assert_eq!(outcome.effects, [Effect::ReadHotkey(ShortcutId::ReadAloud)]);
    }

    #[test]
    fn reset_and_another_clients_change_read_the_daemons_keys() {
        use ShortcutId::{Dictate, ReadAloud};
        let mut state = ShortcutsState::default();
        assert_eq!(
            update(&mut state, Input::ResetHotkey(Dictate)).effects,
            [Effect::ResetHotkey(Dictate)]
        );
        assert_eq!(
            update(&mut state, Input::HotkeyChanged(Dictate)).effects,
            [Effect::ReadHotkey(Dictate)]
        );
        assert_eq!(
            update(&mut state, Input::RefreshListener).effects,
            [
                Effect::ReadHotkey(Dictate),
                Effect::ReadHotkey(ReadAloud),
                Effect::ReadListener
            ]
        );
        update(
            &mut state,
            Input::HotkeyRead(Dictate, Ok("ctrl+alt+space".into())),
        );
        let keys = hotkey_keys(&state, Dictate).expect("read");
        assert_eq!(keys.symbols, "⌃⌥Space");
        assert!(keys.is_default);
    }

    #[test]
    fn the_listener_row_offers_what_its_agent_needs() {
        let mut state = ShortcutsState::default();
        assert_eq!(listener_fix(&state), None);
        for (status, fix) in [
            (AgentStatus::Enabled, ListenerFix::None),
            (AgentStatus::NotRegistered, ListenerFix::Register),
            (AgentStatus::RequiresApproval, ListenerFix::TurnOn),
            (AgentStatus::NotInBundle, ListenerFix::NotInBundle),
        ] {
            update(&mut state, Input::ListenerRead(status));
            assert_eq!(listener_fix(&state), Some(fix));
        }
        assert_eq!(
            update(&mut state, Input::RegisterListener).effects,
            [Effect::RegisterListener]
        );
        let failed = update(&mut state, Input::ListenerRegistered(Err("no".into())));
        assert_eq!(failed.notice, Some(Notice::CouldNotRegister("no".into())));
        assert_eq!(failed.effects, [Effect::ReadListener]);
        assert_eq!(
            update(&mut state, Input::OpenLoginItems).effects,
            [Effect::OpenLoginItems]
        );
    }

    #[test]
    fn a_key_press_records_keys_or_keeps_listening() {
        let command_shift = (1 << 20) | (1 << 17);
        assert_eq!(
            key_press(0x0f, command_shift),
            KeyPress::Keys {
                binding: "shift+cmd+KeyR".into(),
                symbols: "⇧⌘R".into(),
            }
        );
        assert_eq!(key_press(0x0f, 0), KeyPress::NeedsModifier);
        // F5 may go alone.
        assert!(matches!(key_press(0x60, 0), KeyPress::Keys { .. }));
        // A key code the listener has no key for.
        assert_eq!(key_press(0x3f, 1 << 18), KeyPress::Unusable);
    }

    #[test]
    fn a_named_key_press_records_keys_or_keeps_listening() {
        use hotkey::Modifiers;
        assert_eq!(
            key_press_named(Modifiers::COMMAND | Modifiers::SHIFT, "r"),
            KeyPress::Keys {
                binding: "shift+cmd+KeyR".into(),
                symbols: "⇧⌘R".into(),
            }
        );
        assert_eq!(
            key_press_named(Modifiers::CONTROL | Modifiers::OPTION, "space"),
            KeyPress::Keys {
                binding: "ctrl+alt+Space".into(),
                symbols: "⌃⌥Space".into(),
            }
        );
        assert_eq!(
            key_press_named(Modifiers::NONE, "r"),
            KeyPress::NeedsModifier
        );
        assert!(matches!(
            key_press_named(Modifiers::NONE, "f5"),
            KeyPress::Keys { .. }
        ));
        assert_eq!(key_press_named(Modifiers::CONTROL, "+"), KeyPress::Unusable);
        assert_eq!(key_press_named(Modifiers::CONTROL, ""), KeyPress::Unusable);
        assert_eq!(
            key_press_named(Modifiers::CONTROL, "nosuchkey"),
            KeyPress::Unusable
        );
    }

    /// A change waits for the desktop's answer, and a second press meanwhile
    /// is ignored.
    #[test]
    fn one_change_at_a_time() {
        let mut state = ShortcutsState::default();
        let added = update(&mut state, Input::Add(ShortcutId::Dictate));
        assert_eq!(added.effects, [Effect::Add(ShortcutId::Dictate)]);
        assert_eq!(state.changing, Some(ShortcutId::Dictate));
        assert!(
            update(&mut state, Input::Remove(ShortcutId::ReadAloud))
                .effects
                .is_empty()
        );
        update(&mut state, Input::Changed(Err(ChangeError::TurnedDown)));
        assert_eq!(state.changing, None);
        assert_eq!(
            update(&mut state, Input::Remove(ShortcutId::ReadAloud)).effects,
            [Effect::Remove(ShortcutId::ReadAloud)]
        );
    }

    #[test]
    fn gnome_is_found_in_a_desktop_list() {
        assert!(is_gnome("GNOME"));
        assert!(is_gnome("ubuntu:GNOME"));
        assert!(!is_gnome("KDE"));
        assert!(!is_gnome("GNOME-Flashback-less"));
        assert!(!is_gnome(""));
    }

    #[test]
    fn a_set_up_shortcut_is_changed_where_its_desktop_keeps_it() {
        let shortcut = Shortcut {
            id: ShortcutId::Dictate,
            state: ShortcutState::Installed,
            keys: "Meta+Space".into(),
            command: "voice record --write".into(),
            global_shortcut: None,
            config_line: None,
        };
        assert_eq!(
            row(
                &shortcut,
                &list(ShortcutMethod::Portal, true, "ubuntu:GNOME", Vec::new()),
                &[]
            ),
            Row::Removable {
                keys: "Meta+Space".into(),
                changed_in: ChangedIn::Gnome
            }
        );
        // A desktop with the portal that the daemon cannot take one off.
        assert_eq!(
            row(
                &shortcut,
                &list(ShortcutMethod::Portal, false, "niri", Vec::new()),
                &[]
            ),
            Row::Added {
                keys: "Meta+Space".into()
            }
        );
    }

    /// The line that binds `name` on Hyprland, as the daemon writes it.
    fn line(name: &str) -> String {
        format!("hl.bind(\"SUPER + space\", hl.dsp.global(\"{name}\"))")
    }

    /// The list a Hyprland daemon answers where it cannot change the config,
    /// with Dictate added and Read aloud in `state`.
    fn hyprland(read_aloud: ShortcutState) -> ShortcutList {
        let shortcut = |id: ShortcutId, state, keys: &str, command: &str| {
            let name = format!("super-voice-app:{id}");
            Shortcut {
                id,
                state,
                // No bind runs one added, so it has no keys.
                keys: if state == ShortcutState::Installed {
                    String::new()
                } else {
                    keys.into()
                },
                command: command.into(),
                config_line: Some(line(&name)),
                global_shortcut: Some(name),
            }
        };
        let mut hyprland = list(
            ShortcutMethod::Portal,
            true,
            "Hyprland",
            vec![
                shortcut(
                    ShortcutId::Dictate,
                    ShortcutState::Installed,
                    "Super+Space",
                    "voice record --write",
                ),
                shortcut(
                    ShortcutId::ReadAloud,
                    read_aloud,
                    "Super+Shift+Space",
                    "voice speak --read",
                ),
            ],
        );
        hyprland.user_binds_keys = true;
        hyprland
    }

    /// Where the daemon binds the keys in Hyprland's config, a shortcut
    /// added shows its keys and Remove, as on COSMIC, one not added Add, and
    /// one whose keys another bind holds says so.
    #[test]
    fn on_hyprland_a_bound_shortcut_reads_as_on_cosmic() {
        let mut list = hyprland(ShortcutState::Taken);
        list.user_binds_keys = false;
        list.shortcuts[0].keys = "Super+Space".into();
        let [dictate, read_aloud] = list.shortcuts.as_slice() else {
            panic!("two shortcuts");
        };
        assert_eq!(
            row(dictate, &list, &[]),
            Row::Removable {
                keys: "Super+Space".into(),
                changed_in: ChangedIn::Hyprland,
            }
        );
        assert_eq!(
            row(read_aloud, &list, &[]),
            Row::TakenInConfig {
                keys: "Super+Shift+Space".into(),
                config_line: line("super-voice-app:read_aloud"),
            }
        );
        // With no global shortcut named, the command to bind by hand.
        let unnamed = Shortcut {
            global_shortcut: None,
            config_line: None,
            ..read_aloud.clone()
        };
        assert_eq!(
            row(&unnamed, &list, &[]),
            Row::Taken {
                keys: "Super+Shift+Space".into(),
                command: "voice speak --read".into(),
            }
        );
        let mut missing = list.clone();
        missing.shortcuts[1].state = ShortcutState::Missing;
        assert_eq!(
            row(&missing.shortcuts[1], &missing, &[]),
            Row::Missing {
                keys: "Super+Shift+Space".into()
            }
        );
        // Added, but no bind runs it: the user took its line out.
        let mut unbound = list.clone();
        unbound.shortcuts[0].keys = String::new();
        assert_eq!(
            row(&unbound.shortcuts[0], &unbound, &[]),
            Row::BindInConfig {
                global_shortcut: Some("super-voice-app:dictate".into()),
                config_line: Some(line("super-voice-app:dictate")),
                can_edit: true,
                removable: true,
            }
        );
    }

    /// A daemon's list, on `desktop`.
    fn list(
        method: ShortcutMethod,
        removable: bool,
        desktop: &str,
        shortcuts: Vec<Shortcut>,
    ) -> ShortcutList {
        ShortcutList {
            status: "success".into(),
            method,
            removable,
            user_binds_keys: false,
            desktop: desktop.into(),
            shortcuts,
        }
    }

    /// On Hyprland a shortcut added is not "Added" on keys: the user binds
    /// keys to its global shortcut in Hyprland's config, and the row names
    /// it. One not added says it needs that bind once added.
    #[test]
    fn on_hyprland_the_row_says_to_bind_it_in_the_config() {
        let list = hyprland(ShortcutState::Missing);
        let [dictate, read_aloud] = list.shortcuts.as_slice() else {
            panic!("two shortcuts");
        };
        assert_eq!(
            row(dictate, &list, &[]),
            Row::BindInConfig {
                global_shortcut: Some("super-voice-app:dictate".into()),
                config_line: Some(line("super-voice-app:dictate")),
                can_edit: false,
                removable: true,
            }
        );
        assert_eq!(
            row(read_aloud, &list, &[]),
            Row::NotAddedInConfig {
                global_shortcut: Some("super-voice-app:read_aloud".into()),
                config_line: Some(line("super-voice-app:read_aloud")),
                removed: false,
            }
        );
        // A daemon that cannot tell the app id names no global shortcut.
        let unnamed = Shortcut {
            global_shortcut: None,
            config_line: None,
            ..dictate.clone()
        };
        assert_eq!(
            row(&unnamed, &list, &[]),
            Row::BindInConfig {
                global_shortcut: None,
                config_line: None,
                can_edit: false,
                removable: true,
            }
        );
    }

    /// A shortcut the page sees removed on Hyprland says its bind in the
    /// config can go, until it is added again.
    #[test]
    fn on_hyprland_a_removed_shortcut_says_its_bind_can_go() {
        use ShortcutId::ReadAloud;
        let mut state = ShortcutsState::default();
        update(
            &mut state,
            Input::Loaded(Ok(hyprland(ShortcutState::Installed))),
        );
        assert!(state.removed.is_empty());
        update(&mut state, Input::Remove(ReadAloud));
        update(
            &mut state,
            Input::Changed(Ok(hyprland(ShortcutState::Missing))),
        );
        assert_eq!(state.removed, [ReadAloud]);
        let list = state.list.clone().expect("a list");
        assert_eq!(
            row(&list.shortcuts[1], &list, &state.removed),
            Row::NotAddedInConfig {
                global_shortcut: Some("super-voice-app:read_aloud".into()),
                config_line: Some(line("super-voice-app:read_aloud")),
                removed: true,
            }
        );
        // Shown again, it still says so.
        update(
            &mut state,
            Input::Loaded(Ok(hyprland(ShortcutState::Missing))),
        );
        assert_eq!(state.removed, [ReadAloud]);
        // Added again, it no longer does.
        update(&mut state, Input::Add(ReadAloud));
        update(
            &mut state,
            Input::Changed(Ok(hyprland(ShortcutState::Installed))),
        );
        assert!(state.removed.is_empty());
    }

    /// On Windows a shortcut added shows its keys and Remove, changed
    /// nowhere else, and one whose keys another app holds says so, with Add
    /// to try again: there is no command to bind by hand.
    #[test]
    fn on_windows_a_shortcut_is_added_or_its_keys_held_by_another_app() {
        let shortcut = |id, state, keys: &str| Shortcut {
            id,
            state,
            keys: keys.into(),
            command: "voice record --write".into(),
            global_shortcut: None,
            config_line: None,
        };
        let list = list(
            ShortcutMethod::Windows,
            true,
            "",
            vec![
                shortcut(
                    ShortcutId::Dictate,
                    ShortcutState::Installed,
                    "Win+Alt+Space",
                ),
                shortcut(
                    ShortcutId::ReadAloud,
                    ShortcutState::Taken,
                    "Win+Alt+Shift+Space",
                ),
            ],
        );
        let [dictate, read_aloud] = list.shortcuts.as_slice() else {
            panic!("two shortcuts");
        };
        assert_eq!(
            row(dictate, &list, &[]),
            Row::Removable {
                keys: "Win+Alt+Space".into(),
                changed_in: ChangedIn::Windows,
            }
        );
        assert_eq!(
            row(read_aloud, &list, &[]),
            Row::TakenByApp {
                keys: "Win+Alt+Shift+Space".into()
            }
        );
    }
}
