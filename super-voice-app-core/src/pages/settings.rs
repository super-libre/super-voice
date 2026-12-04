// SPDX-License-Identifier: GPL-3.0-only
//! The Settings page: what both features share. The primary language, how
//! failures are reported, how long an unused model stays in memory, and on
//! macOS whether the menu bar item shows.
//!
//! The failure notices and Sleep When Idle change once the daemon has stored
//! them, so a failed save leaves the page on the value in force. The primary
//! language shows the pick at once, as the app always has.

use super_voice_shared::models::notification_method::NotificationMethod;

use crate::daemon::client::v1::settings::language;
use crate::daemon::client::{
    get_idle_unload, get_notification_method, set_idle_unload, set_notification_method,
};
use crate::state::connection::AgentStatus;
use crate::state::language::LanguageState;
pub use crate::state::settings::MenuBarItem;
use crate::state::settings::SettingsState;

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
    /// The daemon said how long an unused model stays in memory.
    IdleUnloadLoaded(u64),
    /// Sleep When Idle was switched.
    SleepToggled(bool),
    /// The user picked how long.
    IdleUnloadPicked(u64),
    /// The daemon stored it, or why not.
    IdleUnloadSaved(Result<u64, String>),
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
}

/// What the app should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Read how failures are reported: [`run_load_notification_method`].
    ReadNotificationMethod,
    /// Read how long an unused model stays in memory:
    /// [`run_load_idle_unload`].
    ReadIdleUnload,
    /// Read the primary language: [`run_load_primary_language`].
    ReadPrimaryLanguage,
    /// Read the tags it can be: [`run_load_languages`].
    ReadLanguages,
    /// Store it: [`run_save_notification_method`].
    SaveNotificationMethod(NotificationMethod),
    /// Store it: [`run_save_idle_unload`].
    SaveIdleUnload(u64),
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
}

/// Something to tell the user. The app says it in its own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    CouldNotSaveNotificationMethod(String),
    CouldNotSaveIdleUnload(String),
    CouldNotSaveLanguage(String),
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
                Effect::ReadIdleUnload,
                Effect::ReadPrimaryLanguage,
                Effect::ReadLanguages,
                Effect::ReadMenuBarItem,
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
                "idle_unload" => vec![Effect::ReadIdleUnload],
                "language" => vec![Effect::ReadPrimaryLanguage],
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
    }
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
        .filter(|name| matches!(*name, "notification_method" | "idle_unload" | "language"))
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

/// Read how long an unused model stays in memory. A daemon that can't say
/// reads as keeping it.
pub async fn run_load_idle_unload() -> Input {
    Input::IdleUnloadLoaded(get_idle_unload().await.unwrap_or_else(|e| {
        log::warn!("Failed to load the idle unload setting: {e}");
        0
    }))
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
                Effect::ReadIdleUnload,
                Effect::ReadPrimaryLanguage,
                Effect::ReadLanguages,
                Effect::ReadMenuBarItem,
            ]
        );
        assert_eq!(
            run(&mut state, Input::SettingChanged("idle_unload".into())).effects,
            [Effect::ReadIdleUnload]
        );
        assert_eq!(
            run(&mut state, Input::SettingChanged("language".into())).effects,
            [Effect::ReadPrimaryLanguage]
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
}
