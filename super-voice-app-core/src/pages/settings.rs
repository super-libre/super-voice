// SPDX-License-Identifier: GPL-3.0-only
//! The Settings page: what both features share. The primary language, how
//! failures are reported, whether the user is told when the models are ready,
//! how long an unused model stays in memory, the voice commands' phrases,
//! whether a dictation types a space to find the assistant session the user is
//! in, and on macOS whether the menu bar item shows.
//!
//! Each voice command's phrases are edited one field each, Enter for the
//! next, as a context's words are. A list is saved when Enter is pressed,
//! a phrase removed, or a field left, and only when it changed.
//!
//! The failure notices, telling when the models are ready, Sleep When Idle
//! and typing a space to find the session change once the daemon has stored
//! them, so a failed save leaves the page on the value in force. The primary
//! language shows the pick at once, as the app always has.

use super_voice_shared::models::notification_method::NotificationMethod;
use super_voice_shared::models::voice_commands::{VoiceCommand, VoiceCommandsSettings};

use crate::daemon::client::v1::settings::language;
use crate::daemon::client::{
    get_idle_unload, get_notification_method, get_ready_notifications,
    get_type_space_to_find_session, get_voice_commands, set_idle_unload, set_notification_method,
    set_ready_notifications, set_type_space_to_find_session, set_voice_command,
};
use crate::state::connection::AgentStatus;
use crate::state::language::LanguageState;
pub use crate::state::settings::MenuBarItem;
use crate::state::settings::SettingsState;
use crate::state::word_rows::{self, RowId};

/// The idle times offered, in seconds. The first is what turning Sleep When
/// Idle on picks.
pub const IDLE_UNLOAD_CHOICES: [u64; 5] = [300, 60, 900, 1800, 3600];

/// The failure notices offered, in the order the page lists them.
pub const NOTIFICATION_METHODS: [NotificationMethod; 4] = [
    NotificationMethod::Auto,
    NotificationMethod::Desktop,
    NotificationMethod::Typed,
    NotificationMethod::Off,
];

/// What happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// Read every setting again: the daemon answers, first or again.
    Refresh,
    /// The page shows: read what doesn't come from the daemon, the menu bar
    /// switch, so it shows while the daemon is down too.
    Shown,
    /// Another client changed a setting, by the name the daemon gives it:
    /// read it again if the page shows it.
    SettingChanged(String),
    /// The daemon said how failures are reported.
    NotificationMethodLoaded(NotificationMethod),
    /// The user picked how failures are reported.
    NotificationMethodPicked(NotificationMethod),
    /// The daemon stored it, or why not.
    NotificationMethodSaved(Result<NotificationMethod, String>),
    /// The daemon said whether it tells the user when the models are ready, or
    /// `None` when it couldn't: one from before the setting.
    ReadyNotificationsLoaded(Option<bool>),
    /// The user switched it.
    ReadyNotificationsToggled(bool),
    /// The daemon stored it, or why not.
    ReadyNotificationsSaved(Result<bool, String>),
    /// The daemon said how long an unused model stays in memory.
    IdleUnloadLoaded(u64),
    /// Sleep When Idle was switched.
    SleepToggled(bool),
    /// The user picked how long.
    IdleUnloadPicked(u64),
    /// The daemon stored it, or why not.
    IdleUnloadSaved(Result<u64, String>),
    /// The daemon said whether a dictation types a space to find the session.
    TypeSpaceToFindSessionLoaded(bool),
    /// The user switched it.
    TypeSpaceToFindSessionToggled(bool),
    /// The daemon stored it, or why not.
    TypeSpaceToFindSessionSaved(Result<bool, String>),
    /// The daemon said what the primary language is (`None`: unset).
    PrimaryLanguageLoaded(Option<String>),
    /// It couldn't be read: why.
    PrimaryLanguageUnread(String),
    /// The tags the primary language can be.
    LanguagesLoaded(Vec<String>),
    /// The user picked a primary language (`None`: unset it).
    PrimaryLanguagePicked(Option<String>),
    /// The daemon stored it, or why not.
    PrimaryLanguageSaved(Result<(), String>),
    /// Where the menu bar item stands ([`menu_bar_item`]).
    MenuBarItemRead(Option<MenuBarItem>),
    /// "Show in the menu bar" was switched.
    MenuBarItemToggled(bool),
    /// The user asked for Login Items, to switch the item's agent back on.
    OpenLoginItems,
    /// The daemon said every voice command's phrases.
    VoiceCommandsLoaded(VoiceCommandsSettings),
    /// They couldn't be read: why.
    VoiceCommandsUnread(String),
    /// The user typed in one of `command`'s phrase fields.
    PhraseChanged {
        command: VoiceCommand,
        index: usize,
        value: String,
    },
    /// Enter in one of `command`'s phrase fields: save, and open the next.
    PhraseSubmitted { command: VoiceCommand, index: usize },
    /// The user removed one of `command`'s phrases.
    PhraseRemoved { command: VoiceCommand, index: usize },
    /// The user left `command`'s phrase fields: save what changed.
    PhrasesLeft(VoiceCommand),
    /// The user asked for `command`'s default phrases back.
    PhrasesReset(VoiceCommand),
    /// The daemon stored `command`'s phrases, and answered with every
    /// command's, or why not.
    PhrasesSaved {
        command: VoiceCommand,
        result: Result<VoiceCommandsSettings, String>,
    },
}

/// What the app should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Read how failures are reported: [`run_load_notification_method`].
    ReadNotificationMethod,
    /// Read whether the user is told when the models are ready:
    /// [`run_load_ready_notifications`].
    ReadReadyNotifications,
    /// Read how long an unused model stays in memory:
    /// [`run_load_idle_unload`].
    ReadIdleUnload,
    /// Read whether a dictation types a space to find the session:
    /// [`run_load_type_space_to_find_session`].
    ReadTypeSpaceToFindSession,
    /// Read the primary language: [`run_load_primary_language`].
    ReadPrimaryLanguage,
    /// Read the tags it can be: [`run_load_languages`].
    ReadLanguages,
    /// Store it: [`run_save_notification_method`].
    SaveNotificationMethod(NotificationMethod),
    /// Store it: [`run_save_ready_notifications`].
    SaveReadyNotifications(bool),
    /// Store it: [`run_save_idle_unload`].
    SaveIdleUnload(u64),
    /// Store it: [`run_save_type_space_to_find_session`].
    SaveTypeSpaceToFindSession(bool),
    /// Store it: [`run_save_primary_language`].
    SavePrimaryLanguage(Option<String>),
    /// The primary language changed: read again what follows it, such as a
    /// model whose language is the primary one.
    LanguageChanged,
    /// Read where the menu bar item stands: [`run_read_menu_bar_item`].
    ReadMenuBarItem,
    /// Keep the choice and show or hide the item: [`run_set_menu_bar_item`].
    SetMenuBarItem(bool),
    /// Open System Settings at Login Items:
    /// `crate::pages::connection::open_login_items`.
    OpenLoginItems,
    /// Read every voice command's phrases: [`run_load_voice_commands`].
    ReadVoiceCommands,
    /// Store a command's phrases, or `None` for the defaults:
    /// [`run_save_voice_command`].
    SaveVoiceCommand(VoiceCommand, Option<Vec<String>>),
    /// Put the cursor in a command's phrase row.
    FocusPhrase(VoiceCommand, RowId),
}

/// Something to tell the user. The app says it in its own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    CouldNotSaveNotificationMethod(String),
    CouldNotSaveReadyNotifications(String),
    CouldNotSaveIdleUnload(String),
    CouldNotSaveTypeSpaceToFindSession(String),
    CouldNotSaveLanguage(String),
    CouldNotSaveVoiceCommand(String),
    CouldNotLoadVoiceCommands(String),
}

/// What an input came to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub effects: Vec<Effect>,
    /// Take the page's notice down.
    pub clear_notice: bool,
    pub notice: Option<Notice>,
}

impl Outcome {
    fn effect(effect: Effect) -> Self {
        Self {
            effects: vec![effect],
            ..Self::default()
        }
    }

    fn cleared() -> Self {
        Self {
            clear_notice: true,
            ..Self::default()
        }
    }

    fn notice(notice: Notice) -> Self {
        Self {
            notice: Some(notice),
            ..Self::default()
        }
    }
}

/// Take in `input`, and say what to do.
pub fn update(state: &mut SettingsState, language: &mut LanguageState, input: Input) -> Outcome {
    match input {
        Input::Refresh => Outcome {
            effects: vec![
                Effect::ReadNotificationMethod,
                Effect::ReadReadyNotifications,
                Effect::ReadIdleUnload,
                Effect::ReadPrimaryLanguage,
                Effect::ReadLanguages,
                Effect::ReadMenuBarItem,
                Effect::ReadVoiceCommands,
                Effect::ReadTypeSpaceToFindSession,
            ],
            ..Outcome::default()
        },
        Input::Shown => Outcome {
            effects: vec![Effect::ReadMenuBarItem],
            ..Outcome::default()
        },
        Input::SettingChanged(name) => Outcome {
            effects: match name.as_str() {
                "notification_method" => vec![Effect::ReadNotificationMethod],
                "ready_notifications" => vec![Effect::ReadReadyNotifications],
                "idle_unload" => vec![Effect::ReadIdleUnload],
                // The voice commands' defaults follow the language.
                "language" => vec![Effect::ReadPrimaryLanguage, Effect::ReadVoiceCommands],
                "voice_commands" => vec![Effect::ReadVoiceCommands],
                "type_space_to_find_session" => vec![Effect::ReadTypeSpaceToFindSession],
                _ => Vec::new(),
            },
            ..Outcome::default()
        },
        Input::NotificationMethodLoaded(method) | Input::NotificationMethodSaved(Ok(method)) => {
            state.notification_method = method;
            Outcome::cleared()
        }
        Input::NotificationMethodPicked(method) => {
            Outcome::effect(Effect::SaveNotificationMethod(method))
        }
        Input::NotificationMethodSaved(Err(e)) => {
            Outcome::notice(Notice::CouldNotSaveNotificationMethod(e))
        }
        Input::ReadyNotificationsLoaded(_)
        | Input::ReadyNotificationsToggled(_)
        | Input::ReadyNotificationsSaved(_) => update_ready_notifications(state, input),
        Input::IdleUnloadLoaded(after_secs) | Input::IdleUnloadSaved(Ok(after_secs)) => {
            state.idle_unload_secs = after_secs;
            Outcome::cleared()
        }
        Input::SleepToggled(on) => Outcome::effect(Effect::SaveIdleUnload(if on {
            IDLE_UNLOAD_CHOICES[0]
        } else {
            0
        })),
        Input::IdleUnloadPicked(after_secs) => Outcome::effect(Effect::SaveIdleUnload(after_secs)),
        Input::IdleUnloadSaved(Err(e)) => Outcome::notice(Notice::CouldNotSaveIdleUnload(e)),
        Input::TypeSpaceToFindSessionLoaded(on) | Input::TypeSpaceToFindSessionSaved(Ok(on)) => {
            state.type_space_to_find_session = on;
            Outcome::cleared()
        }
        Input::TypeSpaceToFindSessionToggled(on) => {
            Outcome::effect(Effect::SaveTypeSpaceToFindSession(on))
        }
        Input::TypeSpaceToFindSessionSaved(Err(e)) => {
            Outcome::notice(Notice::CouldNotSaveTypeSpaceToFindSession(e))
        }
        Input::PrimaryLanguageLoaded(tag) => {
            language.primary_language = tag;
            Outcome::default()
        }
        Input::LanguagesLoaded(tags) => {
            language.global_offers = tags;
            Outcome::default()
        }
        Input::PrimaryLanguagePicked(tag) => {
            language.primary_language.clone_from(&tag);
            Outcome::effect(Effect::SavePrimaryLanguage(tag))
        }
        Input::PrimaryLanguageSaved(Ok(())) => Outcome {
            effects: vec![Effect::LanguageChanged],
            clear_notice: true,
            notice: None,
        },
        // A failed read is told as the language failing, as the app
        // always has: either way the picker can't be trusted.
        Input::PrimaryLanguageSaved(Err(e)) | Input::PrimaryLanguageUnread(e) => {
            Outcome::notice(Notice::CouldNotSaveLanguage(e))
        }
        Input::MenuBarItemRead(item) => {
            state.menu_bar_item = item;
            Outcome::default()
        }
        Input::MenuBarItemToggled(show) => {
            state.menu_bar_item = Some(if show {
                MenuBarItem::Shown
            } else {
                MenuBarItem::Hidden
            });
            Outcome::effect(Effect::SetMenuBarItem(show))
        }
        Input::OpenLoginItems => Outcome::effect(Effect::OpenLoginItems),
        voice_commands => update_voice_commands(state, voice_commands),
    }
}

/// [`update`] for whether the user is told when the models are ready.
fn update_ready_notifications(state: &mut SettingsState, input: Input) -> Outcome {
    match input {
        Input::ReadyNotificationsLoaded(on) => {
            state.ready_notifications = on;
            Outcome::cleared()
        }
        Input::ReadyNotificationsToggled(on) => Outcome::effect(Effect::SaveReadyNotifications(on)),
        Input::ReadyNotificationsSaved(Ok(on)) => {
            state.ready_notifications = Some(on);
            Outcome::cleared()
        }
        Input::ReadyNotificationsSaved(Err(e)) => {
            Outcome::notice(Notice::CouldNotSaveReadyNotifications(e))
        }
        _ => Outcome::default(),
    }
}

/// [`update`] for the voice commands' inputs.
fn update_voice_commands(state: &mut SettingsState, input: Input) -> Outcome {
    match input {
        Input::VoiceCommandsLoaded(settings) => {
            show_voice_commands(state, settings);
            Outcome::default()
        }
        Input::VoiceCommandsUnread(e) => Outcome::notice(Notice::CouldNotLoadVoiceCommands(e)),
        Input::PhraseChanged {
            command,
            index,
            value,
        } => {
            word_rows::set_row(state.phrase_rows_mut(command), index, &value);
            Outcome::default()
        }
        // Enter keeps the list and opens the next row with the cursor in it,
        // so a list is typed rather than clicked together.
        Input::PhraseSubmitted { command, index } => {
            let row = word_rows::insert_row_after(state.phrase_rows_mut(command), index);
            let mut effects: Vec<Effect> = save_if_changed(state, command).into_iter().collect();
            effects.push(Effect::FocusPhrase(command, row));
            Outcome {
                effects,
                ..Outcome::default()
            }
        }
        Input::PhraseRemoved { command, index } => {
            let focus = word_rows::remove_row(state.phrase_rows_mut(command), index);
            let mut effects: Vec<Effect> = save_if_changed(state, command).into_iter().collect();
            effects.extend(focus.map(|row| Effect::FocusPhrase(command, row)));
            Outcome {
                effects,
                ..Outcome::default()
            }
        }
        Input::PhrasesLeft(command) => Outcome {
            effects: save_if_changed(state, command).into_iter().collect(),
            ..Outcome::default()
        },
        Input::PhrasesReset(command) => Outcome::effect(Effect::SaveVoiceCommand(command, None)),
        Input::PhrasesSaved {
            result: Ok(settings),
            ..
        } => {
            show_voice_commands(state, settings);
            Outcome::cleared()
        }
        // The rows stay as typed, for the user to fix.
        Input::PhrasesSaved { result: Err(e), .. } => {
            Outcome::notice(Notice::CouldNotSaveVoiceCommand(e))
        }
        _ => Outcome::default(),
    }
}

/// Show the daemon's phrases. A command's rows are rebuilt only when they
/// hold other phrases, so a save coming back leaves the row being typed in,
/// and the empty one after it, where they are.
fn show_voice_commands(state: &mut SettingsState, settings: VoiceCommandsSettings) {
    for command in VoiceCommand::ALL {
        let phrases = &settings.get(command).phrases;
        if word_rows::items(state.phrase_rows(command)) != *phrases
            || state.phrase_rows(command).is_empty()
        {
            *state.phrase_rows_mut(command) = word_rows::rows(phrases);
        }
    }
    state.voice_commands = Some(settings);
}

/// Save `command`'s phrases when they differ from the daemon's: pressing
/// Enter, or leaving the field, on a list as it was keeps it the defaults.
fn save_if_changed(state: &SettingsState, command: VoiceCommand) -> Option<Effect> {
    let stored = &state.voice_commands.as_ref()?.get(command).phrases;
    let typed = word_rows::items(state.phrase_rows(command));
    (typed != *stored).then_some(Effect::SaveVoiceCommand(command, Some(typed)))
}

/// Whether `command` uses the defaults for the language, as the daemon last
/// said. True until it has said.
#[must_use]
pub fn uses_default_phrases(state: &SettingsState, command: VoiceCommand) -> bool {
    state
        .voice_commands
        .as_ref()
        .is_none_or(|settings| settings.get(command).default)
}

/// Where the menu bar item stands, when the app's setting says to `show` it
/// or not and its agent is in `status`. `None` outside the app bundle, where
/// there is no item to show or hide.
#[must_use]
pub fn menu_bar_item(show: bool, status: AgentStatus) -> Option<MenuBarItem> {
    match (show, status) {
        (_, AgentStatus::NotInBundle) => None,
        (false, _) => Some(MenuBarItem::Hidden),
        (true, AgentStatus::RequiresApproval) => Some(MenuBarItem::OffInLoginItems),
        (true, AgentStatus::Enabled | AgentStatus::NotRegistered) => Some(MenuBarItem::Shown),
    }
}

/// Read where the menu bar item stands: the app's setting, and its agent.
/// `None` off macOS. Blocking work (`ServiceManagement` answers over XPC)
/// runs off the runtime's threads.
pub async fn run_read_menu_bar_item() -> Input {
    Input::MenuBarItemRead(read_menu_bar_item().await)
}

/// Keep `show` as the app's setting, show or hide the item, and read where it
/// stands now.
pub async fn run_set_menu_bar_item(show: bool) -> Input {
    #[cfg(target_os = "macos")]
    if let Err(e) =
        tokio::task::spawn_blocking(move || crate::pages::connection::set_menu_bar_item(show)).await
    {
        log::warn!("could not show or hide the menu bar item: {e}");
    }
    #[cfg(not(target_os = "macos"))]
    let _ = show;
    run_read_menu_bar_item().await
}

#[cfg(target_os = "macos")]
async fn read_menu_bar_item() -> Option<MenuBarItem> {
    tokio::task::spawn_blocking(|| {
        let status = super_voice_shared::launch_agents::Agent::MenuBar.status();
        menu_bar_item(
            crate::app_settings::load().show_menu_bar_item,
            status.into(),
        )
    })
    .await
    .ok()
    .flatten()
}

#[cfg(not(target_os = "macos"))]
#[allow(clippy::unused_async)] // reason: the macOS one waits on a thread.
async fn read_menu_bar_item() -> Option<MenuBarItem> {
    None
}

/// What a daemon event means for the page: a setting it shows changed.
#[must_use]
pub fn heard(event: &crate::events::Event) -> Option<Input> {
    crate::events::setting_changed(event)
        .filter(|name| {
            matches!(
                *name,
                "notification_method"
                    | "ready_notifications"
                    | "idle_unload"
                    | "language"
                    | "voice_commands"
                    | "type_space_to_find_session"
            )
        })
        .map(|name| Input::SettingChanged(name.to_string()))
}

/// The idle times to offer while Sleep When Idle is on, shortest first. A time
/// set outside the app is listed too, so the choice in force is always one of
/// them.
#[must_use]
pub fn idle_unload_choices(current: u64) -> Vec<u64> {
    let mut choices = IDLE_UNLOAD_CHOICES.to_vec();
    if current > 0 && !choices.contains(&current) {
        choices.push(current);
    }
    choices.sort_unstable();
    choices
}

/// An idle time as people read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleTime {
    Minutes(u64),
    Seconds(u64),
}

/// `after_secs` in whole minutes when it is some, else in seconds.
#[must_use]
pub const fn idle_time(after_secs: u64) -> IdleTime {
    if after_secs.is_multiple_of(60) {
        IdleTime::Minutes(after_secs / 60)
    } else {
        IdleTime::Seconds(after_secs)
    }
}

/// Read how failures are reported. A daemon that can't say, or names a way
/// this app doesn't know, reads as the default.
pub async fn run_load_notification_method() -> Input {
    let method = match get_notification_method().await {
        Ok(name) => name.parse().unwrap_or_default(),
        Err(e) => {
            log::warn!("Failed to load the notification method: {e}");
            NotificationMethod::default()
        }
    };
    Input::NotificationMethodLoaded(method)
}

/// Read whether the user is told when the models are ready. A daemon that
/// can't say has no such setting, and the page shows no switch for it. Nor
/// does it on Windows, where the daemon has no desktop notifications yet.
pub async fn run_load_ready_notifications() -> Input {
    if cfg!(windows) {
        return Input::ReadyNotificationsLoaded(None);
    }
    let on = get_ready_notifications()
        .await
        .inspect_err(|e| log::warn!("Failed to load whether models are announced: {e}"))
        .ok();
    Input::ReadyNotificationsLoaded(on)
}

pub async fn run_save_ready_notifications(on: bool) -> Input {
    Input::ReadyNotificationsSaved(
        set_ready_notifications(on)
            .await
            .map(|()| on)
            .map_err(|e| e.to_string()),
    )
}

/// Read how long an unused model stays in memory. A daemon that can't say
/// reads as keeping it.
pub async fn run_load_idle_unload() -> Input {
    Input::IdleUnloadLoaded(get_idle_unload().await.unwrap_or_else(|e| {
        log::warn!("Failed to load the idle unload setting: {e}");
        0
    }))
}

/// Read whether a dictation types a space to find the session. A daemon that
/// can't say reads as on, its default.
pub async fn run_load_type_space_to_find_session() -> Input {
    Input::TypeSpaceToFindSessionLoaded(get_type_space_to_find_session().await.unwrap_or_else(
        |e| {
            log::warn!("Failed to load whether a dictation types a space to find the session: {e}");
            true
        },
    ))
}

pub async fn run_save_type_space_to_find_session(on: bool) -> Input {
    Input::TypeSpaceToFindSessionSaved(
        set_type_space_to_find_session(on)
            .await
            .map(|()| on)
            .map_err(|e| e.to_string()),
    )
}

/// Read the primary language.
pub async fn run_load_primary_language() -> Input {
    match language::get_primary_language().await {
        Ok(tag) => Input::PrimaryLanguageLoaded(tag),
        Err(e) => Input::PrimaryLanguageUnread(e.to_string()),
    }
}

/// Read the tags the primary language can be. A failed read offers nothing,
/// rather than a list of the app's own the daemon may refuse.
pub async fn run_load_languages() -> Input {
    Input::LanguagesLoaded(
        language::list_primary_languages()
            .await
            .unwrap_or_else(|e| {
                log::warn!("Could not read the global languages: {e}");
                Vec::new()
            }),
    )
}

pub async fn run_save_notification_method(method: NotificationMethod) -> Input {
    Input::NotificationMethodSaved(
        set_notification_method(method.to_string())
            .await
            .map(|()| method)
            .map_err(|e| e.to_string()),
    )
}

pub async fn run_save_idle_unload(after_secs: u64) -> Input {
    Input::IdleUnloadSaved(
        set_idle_unload(after_secs)
            .await
            .map(|()| after_secs)
            .map_err(|e| e.to_string()),
    )
}

/// Read every voice command's phrases.
pub async fn run_load_voice_commands() -> Input {
    match get_voice_commands().await {
        Ok(settings) => Input::VoiceCommandsLoaded(settings),
        Err(e) => Input::VoiceCommandsUnread(e.to_string()),
    }
}

/// Store `command`'s phrases, or with `None` go back to the defaults.
pub async fn run_save_voice_command(command: VoiceCommand, phrases: Option<Vec<String>>) -> Input {
    Input::PhrasesSaved {
        command,
        result: set_voice_command(command, phrases)
            .await
            .map_err(|e| e.to_string()),
    }
}

pub async fn run_save_primary_language(tag: Option<String>) -> Input {
    let result = match tag {
        Some(tag) => language::set_primary_language(tag).await,
        None => language::clear_primary_language().await,
    };
    Input::PrimaryLanguageSaved(result.map_err(|e| e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::connection::AgentStatus;

    fn run(state: &mut SettingsState, input: Input) -> Outcome {
        update(state, &mut LanguageState::default(), input)
    }

    #[test]
    fn the_menu_bar_item_shows_as_the_setting_and_its_agent_say() {
        assert_eq!(
            menu_bar_item(true, AgentStatus::Enabled),
            Some(MenuBarItem::Shown)
        );
        // Not registered yet: the app registers it as it opens.
        assert_eq!(
            menu_bar_item(true, AgentStatus::NotRegistered),
            Some(MenuBarItem::Shown)
        );
        assert_eq!(
            menu_bar_item(true, AgentStatus::RequiresApproval),
            Some(MenuBarItem::OffInLoginItems)
        );
        assert_eq!(
            menu_bar_item(false, AgentStatus::Enabled),
            Some(MenuBarItem::Hidden)
        );
        assert_eq!(
            menu_bar_item(false, AgentStatus::RequiresApproval),
            Some(MenuBarItem::Hidden)
        );
        // Outside the bundle there is no item to show or hide.
        assert_eq!(menu_bar_item(true, AgentStatus::NotInBundle), None);
    }

    /// The switch moves at once; what the agent then says follows.
    #[test]
    fn switching_the_menu_bar_item_shows_the_choice_and_keeps_it() {
        let mut state = SettingsState {
            menu_bar_item: Some(MenuBarItem::Shown),
            ..SettingsState::default()
        };
        let off = run(&mut state, Input::MenuBarItemToggled(false));
        assert_eq!(off.effects, [Effect::SetMenuBarItem(false)]);
        assert_eq!(state.menu_bar_item, Some(MenuBarItem::Hidden));

        let on = run(&mut state, Input::MenuBarItemToggled(true));
        assert_eq!(on.effects, [Effect::SetMenuBarItem(true)]);
        assert_eq!(state.menu_bar_item, Some(MenuBarItem::Shown));

        run(
            &mut state,
            Input::MenuBarItemRead(Some(MenuBarItem::OffInLoginItems)),
        );
        assert_eq!(state.menu_bar_item, Some(MenuBarItem::OffInLoginItems));
    }

    #[test]
    fn login_items_open_from_the_menu_bar_row() {
        let mut state = SettingsState::default();
        assert_eq!(
            run(&mut state, Input::OpenLoginItems).effects,
            [Effect::OpenLoginItems]
        );
    }

    /// A failed save leaves the page on the value in force.
    #[test]
    fn the_notification_method_changes_once_stored() {
        let mut state = SettingsState::default();
        let outcome = run(
            &mut state,
            Input::NotificationMethodPicked(NotificationMethod::Off),
        );
        assert_eq!(
            outcome.effects,
            [Effect::SaveNotificationMethod(NotificationMethod::Off)]
        );
        assert_eq!(state.notification_method, NotificationMethod::Auto);

        let failed = run(
            &mut state,
            Input::NotificationMethodSaved(Err("down".into())),
        );
        assert_eq!(
            failed.notice,
            Some(Notice::CouldNotSaveNotificationMethod("down".into()))
        );
        assert_eq!(state.notification_method, NotificationMethod::Auto);

        let saved = run(
            &mut state,
            Input::NotificationMethodSaved(Ok(NotificationMethod::Off)),
        );
        assert!(saved.clear_notice);
        assert_eq!(state.notification_method, NotificationMethod::Off);
    }

    /// The menu bar switch comes from the app's own file and from macOS,
    /// not the daemon: it is read each time the page shows, connected or not.
    #[test]
    fn the_menu_bar_switch_is_read_when_the_page_shows() {
        let mut state = SettingsState::default();
        assert_eq!(
            run(&mut state, Input::Shown).effects,
            [Effect::ReadMenuBarItem]
        );
    }

    #[test]
    fn everything_is_read_at_first_and_each_setting_when_it_changes() {
        let mut state = SettingsState::default();
        assert_eq!(
            run(&mut state, Input::Refresh).effects,
            [
                Effect::ReadNotificationMethod,
                Effect::ReadReadyNotifications,
                Effect::ReadIdleUnload,
                Effect::ReadPrimaryLanguage,
                Effect::ReadLanguages,
                Effect::ReadMenuBarItem,
                Effect::ReadVoiceCommands,
                Effect::ReadTypeSpaceToFindSession,
            ]
        );
        assert_eq!(
            run(
                &mut state,
                Input::SettingChanged("ready_notifications".into())
            )
            .effects,
            [Effect::ReadReadyNotifications]
        );
        assert_eq!(
            run(&mut state, Input::SettingChanged("idle_unload".into())).effects,
            [Effect::ReadIdleUnload]
        );
        assert_eq!(
            run(
                &mut state,
                Input::SettingChanged("type_space_to_find_session".into())
            )
            .effects,
            [Effect::ReadTypeSpaceToFindSession]
        );
        assert_eq!(
            run(&mut state, Input::SettingChanged("language".into())).effects,
            [Effect::ReadPrimaryLanguage, Effect::ReadVoiceCommands]
        );
        assert_eq!(
            run(&mut state, Input::SettingChanged("voice_commands".into())).effects,
            [Effect::ReadVoiceCommands]
        );
        assert!(
            run(&mut state, Input::SettingChanged("volume".into()))
                .effects
                .is_empty()
        );
    }

    #[test]
    fn sleep_when_idle_turns_on_at_the_first_choice_and_off_at_zero() {
        let mut state = SettingsState::default();
        assert_eq!(
            run(&mut state, Input::SleepToggled(true)).effects,
            [Effect::SaveIdleUnload(300)]
        );
        assert_eq!(
            run(&mut state, Input::SleepToggled(false)).effects,
            [Effect::SaveIdleUnload(0)]
        );
    }

    /// Another client's change to a setting the page shows is read again.
    #[test]
    fn the_ready_notifications_setting_is_heard() {
        use super_voice_shared::models::protocol::NotificationEvent;
        let changed = |setting: &str| {
            crate::events::Event::Status(NotificationEvent {
                event_type_field: "daemon_status_changed".into(),
                event_type: "daemon_status_changed".into(),
                client_id: "daemon".into(),
                timestamp: String::new(),
                data: serde_json::json!({"status": "settings_changed", "setting": setting}),
            })
        };
        assert_eq!(
            heard(&changed("ready_notifications")),
            Some(Input::SettingChanged("ready_notifications".into()))
        );
        assert_eq!(heard(&changed("volume")), None);
    }

    /// There is no switch until the daemon says where it stands, so an older
    /// daemon, which can't, gets none. The switch moves once the daemon has
    /// stored it, and a failed save leaves it where it was.
    #[test]
    fn telling_when_models_are_ready_changes_once_stored() {
        let mut state = SettingsState::default();
        assert_eq!(state.ready_notifications, None);
        run(&mut state, Input::ReadyNotificationsLoaded(Some(true)));
        assert_eq!(state.ready_notifications, Some(true));

        let outcome = run(&mut state, Input::ReadyNotificationsToggled(false));
        assert_eq!(outcome.effects, [Effect::SaveReadyNotifications(false)]);
        assert_eq!(state.ready_notifications, Some(true));

        let failed = run(
            &mut state,
            Input::ReadyNotificationsSaved(Err("down".into())),
        );
        assert_eq!(
            failed.notice,
            Some(Notice::CouldNotSaveReadyNotifications("down".into()))
        );
        assert_eq!(state.ready_notifications, Some(true));

        let saved = run(&mut state, Input::ReadyNotificationsSaved(Ok(false)));
        assert!(saved.clear_notice);
        assert_eq!(state.ready_notifications, Some(false));

        run(&mut state, Input::ReadyNotificationsLoaded(None));
        assert_eq!(state.ready_notifications, None);
    }

    /// On until the daemon says otherwise; the switch moves once the
    /// daemon has stored it, and a failed save leaves it where it was.
    #[test]
    fn typing_a_space_to_find_the_session_changes_once_stored() {
        let mut state = SettingsState::default();
        assert!(state.type_space_to_find_session);
        run(&mut state, Input::TypeSpaceToFindSessionLoaded(false));
        assert!(!state.type_space_to_find_session);
        let outcome = run(&mut state, Input::TypeSpaceToFindSessionToggled(true));
        assert_eq!(outcome.effects, [Effect::SaveTypeSpaceToFindSession(true)]);
        assert!(!state.type_space_to_find_session);

        let failed = run(
            &mut state,
            Input::TypeSpaceToFindSessionSaved(Err("down".into())),
        );
        assert_eq!(
            failed.notice,
            Some(Notice::CouldNotSaveTypeSpaceToFindSession("down".into()))
        );
        assert!(!state.type_space_to_find_session);

        let saved = run(&mut state, Input::TypeSpaceToFindSessionSaved(Ok(true)));
        assert!(saved.clear_notice);
        assert!(state.type_space_to_find_session);

        run(&mut state, Input::TypeSpaceToFindSessionLoaded(false));
        assert!(!state.type_space_to_find_session);
    }

    #[test]
    fn a_time_set_elsewhere_is_offered_in_order() {
        assert_eq!(idle_unload_choices(300), [60, 300, 900, 1800, 3600]);
        assert_eq!(idle_unload_choices(120), [60, 120, 300, 900, 1800, 3600]);
    }

    #[test]
    fn idle_times_read_in_minutes_when_whole() {
        assert_eq!(idle_time(900), IdleTime::Minutes(15));
        assert_eq!(idle_time(90), IdleTime::Seconds(90));
    }

    /// The pick shows at once; what follows the language is read again once
    /// it is stored.
    #[test]
    fn a_primary_language_shows_at_once_and_is_followed_once_stored() {
        let mut state = SettingsState::default();
        let mut language = LanguageState::default();
        let picked = update(
            &mut state,
            &mut language,
            Input::PrimaryLanguagePicked(Some("fr".into())),
        );
        assert_eq!(language.primary_language.as_deref(), Some("fr"));
        assert_eq!(
            picked.effects,
            [Effect::SavePrimaryLanguage(Some("fr".into()))]
        );
        let saved = update(
            &mut state,
            &mut language,
            Input::PrimaryLanguageSaved(Ok(())),
        );
        assert_eq!(saved.effects, [Effect::LanguageChanged]);
    }

    fn english() -> VoiceCommandsSettings {
        use super_voice_shared::models::voice_commands::VoiceCommandPhrases;
        VoiceCommandsSettings {
            language: "en".into(),
            repeat: VoiceCommandPhrases {
                phrases: vec!["repeat".into(), "say that again".into()],
                default: true,
            },
            keep_listening: VoiceCommandPhrases {
                phrases: vec!["hang on".into()],
                default: true,
            },
        }
    }

    fn phrases(state: &SettingsState, command: VoiceCommand) -> Vec<&str> {
        state
            .phrase_rows(command)
            .iter()
            .map(|(_, phrase)| phrase.as_str())
            .collect()
    }

    /// Each command's phrases show one field each, with an empty one last
    /// for the next.
    #[test]
    fn the_phrases_show_one_field_each() {
        let mut state = SettingsState::default();
        run(&mut state, Input::VoiceCommandsLoaded(english()));
        assert_eq!(
            phrases(&state, VoiceCommand::Repeat),
            ["repeat", "say that again", ""]
        );
        assert_eq!(
            phrases(&state, VoiceCommand::KeepListening),
            ["hang on", ""]
        );
        assert!(uses_default_phrases(&state, VoiceCommand::Repeat));
    }

    /// Enter on a changed list saves it and opens the next field; on a list
    /// as it was, it only opens the next field, so the defaults stay the
    /// defaults.
    #[test]
    fn enter_saves_a_changed_list_and_opens_the_next_field() {
        let mut state = SettingsState::default();
        run(&mut state, Input::VoiceCommandsLoaded(english()));
        let command = VoiceCommand::KeepListening;

        let unchanged = run(&mut state, Input::PhraseSubmitted { command, index: 0 });
        assert!(matches!(
            unchanged.effects.as_slice(),
            [Effect::FocusPhrase(VoiceCommand::KeepListening, _)]
        ));

        run(
            &mut state,
            Input::PhraseChanged {
                command,
                index: 1,
                value: "one moment".into(),
            },
        );
        let saved = run(&mut state, Input::PhraseSubmitted { command, index: 1 });
        assert_eq!(
            saved.effects[0],
            Effect::SaveVoiceCommand(command, Some(vec!["hang on".into(), "one moment".into()]))
        );
        let Effect::FocusPhrase(_, row) = saved.effects[1] else {
            panic!("the next field is not focused: {:?}", saved.effects);
        };
        assert_eq!(state.phrase_rows(command)[2].0, row);
    }

    /// Removing a phrase saves the list without it; leaving the fields saves
    /// what was typed; a list stored comes back without moving the rows.
    #[test]
    fn removing_or_leaving_saves_and_the_answer_keeps_the_rows() {
        let mut state = SettingsState::default();
        run(&mut state, Input::VoiceCommandsLoaded(english()));
        let command = VoiceCommand::Repeat;
        let removed = run(&mut state, Input::PhraseRemoved { command, index: 0 });
        assert_eq!(
            removed.effects[0],
            Effect::SaveVoiceCommand(command, Some(vec!["say that again".into()]))
        );

        run(
            &mut state,
            Input::PhraseChanged {
                command,
                index: 1,
                value: "once more".into(),
            },
        );
        let left = run(&mut state, Input::PhrasesLeft(command));
        assert_eq!(
            left.effects,
            [Effect::SaveVoiceCommand(
                command,
                Some(vec!["say that again".into(), "once more".into()])
            )]
        );
        let rows_before = state.phrase_rows(command).clone();
        let mut stored = english();
        stored.repeat.phrases = vec!["say that again".into(), "once more".into()];
        stored.repeat.default = false;
        let saved = run(
            &mut state,
            Input::PhrasesSaved {
                command,
                result: Ok(stored),
            },
        );
        assert!(saved.clear_notice);
        assert_eq!(*state.phrase_rows(command), rows_before);
        assert!(!uses_default_phrases(&state, command));
    }

    /// A refused list stays as typed, and says why; Restore defaults asks
    /// for them.
    #[test]
    fn a_refused_list_stays_and_defaults_come_back_on_request() {
        let mut state = SettingsState::default();
        run(&mut state, Input::VoiceCommandsLoaded(english()));
        let command = VoiceCommand::Repeat;
        run(
            &mut state,
            Input::PhraseChanged {
                command,
                index: 2,
                value: "hang on".into(),
            },
        );
        let refused = run(
            &mut state,
            Input::PhrasesSaved {
                command,
                result: Err("`hang on` is already a phrase of `keep_listening`.".into()),
            },
        );
        assert_eq!(
            refused.notice,
            Some(Notice::CouldNotSaveVoiceCommand(
                "`hang on` is already a phrase of `keep_listening`.".into()
            ))
        );
        assert_eq!(
            phrases(&state, command),
            ["repeat", "say that again", "hang on"]
        );
        assert_eq!(
            run(&mut state, Input::PhrasesReset(command)).effects,
            [Effect::SaveVoiceCommand(command, None)]
        );
    }
}
