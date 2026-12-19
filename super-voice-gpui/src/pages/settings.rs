// SPDX-License-Identifier: GPL-3.0-only
//! The Settings page: what both features share. The primary language, the
//! voice commands' phrases, whether a dictation types a space to find the
//! assistant session the user is in, how recording and speech failures are
//! reported, whether the user is told when the models are ready, and whether
//! an unused model leaves memory, and after how long.
//!
//! The logic is the core's (`pages::settings`): the failure notices, telling
//! when the models are ready, Sleep When Idle and finding the session move
//! once the daemon has stored them, the primary language at once. Each
//! control is a kit `Select` or `Switch` in a settings row, so a narrow window
//! puts it under its words. Each voice command's phrases are a list under its
//! row, one field each, as a context's words are ([`word_list`]).

use gpui_kit::component::IndexPath;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::{
    SearchableVec, Select, SelectDelegate, SelectEvent, SelectItem, SelectState,
};
use gpui_kit::component::separator::Separator;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use super_voice_app_core::events::Event;
use super_voice_app_core::languages;
use super_voice_app_core::pages::settings::{
    self as page, Effect, IdleTime, Input, MenuBarItem, NOTIFICATION_METHODS, Notice,
};
use super_voice_app_core::pages::setup::Input as SetupInput;
use super_voice_app_core::state::language::LanguageState;
use super_voice_app_core::state::settings::SettingsState;
use super_voice_app_core::state::word_rows::RowId;
use super_voice_shared::models::notification_method::NotificationMethod;
use super_voice_shared::models::voice_commands::VoiceCommand;

use crate::effects::{self, CorePage, Runner, runner};
use crate::pages::{Page, PageView};
use crate::shared::Shared;
use crate::ui::card::Card;
use crate::ui::page_header::PageHeader;
use crate::ui::settings_row::SettingsRow;
use crate::ui::status::{Dot, StatusPill};
use crate::ui::toast::{self, Toast};
use crate::ui::width;
use crate::ui::word_list::{self, WordField};
use crate::{t, t_with};

/// How far down the page the Voice commands card starts, past the Language
/// card: where a screenshot of it scrolls to.
#[cfg(feature = "screenshot")]
const VOICE_COMMANDS_TOP: f32 = 150.;

/// A select's width beside its words.
const SELECT_WIDTH: Pixels = px(220.);
/// A short select's width, which stays beside its words in a narrow window.
const SHORT_SELECT_WIDTH: Pixels = px(150.);

/// One choice of a select: its value and its words.
#[derive(Clone)]
struct Choice<V> {
    value: V,
    title: SharedString,
}

impl<V: Clone + PartialEq> SelectItem for Choice<V> {
    type Value = V;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &V {
        &self.value
    }
}

/// A select over the core's values, and the choices it was last given.
struct Picker<V: Clone + PartialEq + 'static> {
    state: Entity<SelectState<SearchableVec<Choice<V>>>>,
    shown: Vec<(V, SharedString)>,
}

impl<V: Clone + PartialEq + 'static> Picker<V> {
    fn new(searchable: bool, window: &mut Window, cx: &mut Context<SettingsPage>) -> Self {
        Self {
            state: cx.new(|cx| {
                SelectState::new(SearchableVec::new(Vec::new()), None, window, cx)
                    .searchable(searchable)
            }),
            shown: Vec::new(),
        }
    }

    /// Offer `choices` with `selected` picked, touching the select only
    /// where it differs.
    fn show(
        &mut self,
        choices: Vec<(V, SharedString)>,
        selected: &V,
        window: &mut Window,
        cx: &mut Context<SettingsPage>,
    ) {
        if choices != self.shown {
            let items: Vec<Choice<V>> = choices
                .iter()
                .map(|(value, title)| Choice {
                    value: value.clone(),
                    title: title.clone(),
                })
                .collect();
            self.state.update(cx, |state, cx| {
                state.set_items(SearchableVec::new(items), window, cx);
            });
            self.shown = choices;
        }
        if self.state.read(cx).selected_value() != Some(selected) {
            let index = self
                .shown
                .iter()
                .position(|(value, _)| value == selected)
                .map(|row| IndexPath::default().row(row));
            self.state.update(cx, |state, cx| {
                state.set_selected_index(index, window, cx);
            });
        }
    }
}

pub struct SettingsPage {
    shared: Shared,
    state: SettingsState,
    language: LanguageState,
    primary_language: Picker<Option<String>>,
    notification_method: Picker<NotificationMethod>,
    idle_unload: Picker<u64>,
    /// One field per repeat phrase, in the core's order.
    repeat_fields: Vec<WordField>,
    /// One field per keep listening phrase.
    keep_listening_fields: Vec<WordField>,
    /// The page's scroll, which a screenshot moves to the voice commands.
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl PageView for SettingsPage {
    fn new(_: Page, shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // macOS notifications' row follows the setup.
        cx.observe(&shared.setup, |_, _, cx| cx.notify()).detach();
        let primary_language: Picker<Option<String>> = Picker::new(true, window, cx);
        let notification_method: Picker<NotificationMethod> = Picker::new(false, window, cx);
        let idle_unload: Picker<u64> = Picker::new(false, window, cx);
        let subscriptions = vec![
            cx.subscribe_in(
                &primary_language.state,
                window,
                |this, _, event: &SelectEvent<_>, window, cx| {
                    let SelectEvent::Confirm(Some(tag)) = event else {
                        return;
                    };
                    if *tag != this.language.primary_language {
                        this.send(Input::PrimaryLanguagePicked(tag.clone()), window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &notification_method.state,
                window,
                |this, _, event: &SelectEvent<_>, window, cx| {
                    if let SelectEvent::Confirm(Some(method)) = event
                        && *method != this.state.notification_method
                    {
                        this.send(Input::NotificationMethodPicked(*method), window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &idle_unload.state,
                window,
                |this, _, event: &SelectEvent<_>, window, cx| {
                    if let SelectEvent::Confirm(Some(after_secs)) = event
                        && *after_secs != this.state.idle_unload_secs
                    {
                        this.send(Input::IdleUnloadPicked(*after_secs), window, cx);
                    }
                },
            ),
        ];
        let mut page = Self {
            shared: shared.clone(),
            state: SettingsState::default(),
            language: LanguageState::default(),
            primary_language,
            notification_method,
            idle_unload,
            repeat_fields: Vec::new(),
            keep_listening_fields: Vec::new(),
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        page.sync(window, cx);
        page
    }

    fn reached(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send(Input::Refresh, window, cx);
    }

    fn shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send(Input::Shown, window, cx);
    }

    fn heard(&mut self, event: &Event, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = page::heard(event) {
            self.send(input, window, cx);
        }
    }

    #[cfg(feature = "screenshot")]
    fn pretend(&mut self, scenes: &[&str], window: &mut Window, cx: &mut Context<Self>) {
        self.language.global_offers = ["de", "en", "es", "fr", "it", "ja", "pt", "zh"]
            .map(String::from)
            .to_vec();
        self.language.primary_language = None;
        self.state.notification_method = NotificationMethod::Auto;
        // `older-daemon` is one from before this setting.
        self.state.ready_notifications =
            (!scenes.contains(&"older-daemon")).then(|| !scenes.contains(&"ready-off"));
        self.state.idle_unload_secs = if scenes.contains(&"awake") { 0 } else { 600 };
        pretend_voice_commands(&mut self.state, scenes);
        self.state.type_space_to_find_session = !scenes.contains(&"find-session-off");
        // The voice commands at the top of the window, the Language card
        // above it scrolled away.
        if scenes.contains(&"voice-commands") {
            self.scroll
                .set_offset(gpui_kit::point(px(0.), px(-VOICE_COMMANDS_TOP)));
        }
        // The macOS menu bar item's row, which a Linux shot otherwise leaves
        // out.
        self.state.menu_bar_item = if scenes.contains(&"menu-bar-login-items") {
            Some(MenuBarItem::OffInLoginItems)
        } else if scenes.contains(&"menu-bar-hidden") {
            Some(MenuBarItem::Hidden)
        } else if scenes.contains(&"menu-bar") {
            Some(MenuBarItem::Shown)
        } else {
            None
        };
        self.sync(window, cx);
    }
}

impl CorePage for SettingsPage {
    type Input = Input;
    type Effect = Effect;

    fn send(&mut self, input: Input, window: &mut Window, cx: &mut Context<Self>) {
        let outcome = page::update(&mut self.state, &mut self.language, input);
        effects::run_effects(self, outcome.effects, window, cx);
        toast::notice::<Self>(
            window,
            cx,
            outcome.clear_notice,
            outcome.notice.map(|notice| {
                let (key, error) = match notice {
                    Notice::CouldNotSaveNotificationMethod(e) => {
                        ("notification-method-could-not-save", e)
                    }
                    Notice::CouldNotSaveReadyNotifications(e) => {
                        ("ready-notifications-could-not-save", e)
                    }
                    Notice::CouldNotSaveIdleUnload(e) => ("idle-unload-could-not-save", e),
                    Notice::CouldNotSaveTypeSpaceToFindSession(e) => {
                        ("type-space-to-find-session-could-not-save", e)
                    }
                    Notice::CouldNotSaveLanguage(e) => ("language-could-not-save", e),
                    Notice::CouldNotSaveVoiceCommand(e) => ("voice-command-could-not-save", e),
                    Notice::CouldNotLoadVoiceCommands(e) => ("voice-commands-could-not-load", e),
                };
                Toast::error(t_with(key, &[("error", &error)]))
            }),
        );
        self.sync(window, cx);
        cx.notify();
    }

    fn effect(
        &mut self,
        effect: Effect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Runner<Input>> {
        Some(match effect {
            Effect::ReadNotificationMethod => runner(page::run_load_notification_method()),
            Effect::ReadReadyNotifications => runner(page::run_load_ready_notifications()),
            Effect::ReadIdleUnload => runner(page::run_load_idle_unload()),
            Effect::ReadTypeSpaceToFindSession => {
                runner(page::run_load_type_space_to_find_session())
            }
            Effect::ReadPrimaryLanguage => runner(page::run_load_primary_language()),
            Effect::ReadLanguages => runner(page::run_load_languages()),
            Effect::SaveNotificationMethod(method) => {
                runner(page::run_save_notification_method(method))
            }
            Effect::SaveReadyNotifications(on) => runner(page::run_save_ready_notifications(on)),
            Effect::SaveIdleUnload(after_secs) => runner(page::run_save_idle_unload(after_secs)),
            Effect::SaveTypeSpaceToFindSession(on) => {
                runner(page::run_save_type_space_to_find_session(on))
            }
            Effect::SavePrimaryLanguage(tag) => runner(page::run_save_primary_language(tag)),
            // What follows the language (a model's) hears the daemon say it
            // changed, and reads it again itself.
            Effect::LanguageChanged => return None,
            Effect::ReadMenuBarItem => runner(page::run_read_menu_bar_item()),
            Effect::SetMenuBarItem(show) => runner(page::run_set_menu_bar_item(show)),
            Effect::OpenLoginItems => {
                #[cfg(target_os = "macos")]
                super_voice_app_core::pages::connection::open_login_items();
                return None;
            }
            Effect::ReadVoiceCommands => runner(page::run_load_voice_commands()),
            Effect::SaveVoiceCommand(command, phrases) => {
                runner(page::run_save_voice_command(command, phrases))
            }
            Effect::FocusPhrase(command, row) => {
                if let Some(field) = self.fields(command).iter().find(|f| f.row() == row) {
                    field.focus(window, cx);
                }
                return None;
            }
        })
    }
}

impl SettingsPage {
    /// Put the core's values in the selects.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let primary = self.language.primary_language.clone();
        self.primary_language
            .show(language_choices(&self.language), &primary, window, cx);
        let method = self.state.notification_method;
        self.notification_method.show(
            NOTIFICATION_METHODS
                .iter()
                .map(|method| (*method, notification_method_name(*method)))
                .collect(),
            &method,
            window,
            cx,
        );
        let after_secs = self.state.idle_unload_secs;
        self.idle_unload.show(
            page::idle_unload_choices(after_secs)
                .into_iter()
                .map(|secs| (secs, idle_time_name(secs)))
                .collect(),
            &after_secs,
            window,
            cx,
        );
        for command in VoiceCommand::ALL {
            let rows = self.state.phrase_rows(command).clone();
            let mut fields = std::mem::take(self.fields_mut(command));
            word_list::sync(
                &mut fields,
                &rows,
                &t("voice-command-add-a-phrase"),
                window,
                cx,
                move |this: &mut Self, row, input, event, window, cx| {
                    this.phrase_event(command, row, input, event, window, cx);
                },
            );
            *self.fields_mut(command) = fields;
        }
    }

    /// `command`'s phrase fields.
    fn fields(&self, command: VoiceCommand) -> &Vec<WordField> {
        match command {
            VoiceCommand::Repeat => &self.repeat_fields,
            VoiceCommand::KeepListening => &self.keep_listening_fields,
        }
    }

    fn fields_mut(&mut self, command: VoiceCommand) -> &mut Vec<WordField> {
        match command {
            VoiceCommand::Repeat => &mut self.repeat_fields,
            VoiceCommand::KeepListening => &mut self.keep_listening_fields,
        }
    }

    /// What a key in one of `command`'s phrase fields does: typing edits the
    /// row, Enter keeps the list and opens the next, and leaving keeps it.
    fn phrase_event(
        &mut self,
        command: VoiceCommand,
        row: RowId,
        input: &gpui_kit::Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.fields(command).iter().position(|f| f.row() == row) else {
            return;
        };
        let input = match event {
            InputEvent::Change => Input::PhraseChanged {
                command,
                index,
                value: input.read(cx).value().to_string(),
            },
            InputEvent::PressEnter { .. } => Input::PhraseSubmitted { command, index },
            InputEvent::Blur => Input::PhrasesLeft(command),
            InputEvent::Focus => return,
        };
        self.send(input, window, cx);
    }

    /// The voice commands: a row each, with its phrases under it, and a
    /// way back to the defaults once they are the user's own.
    fn voice_commands(&self, cx: &mut Context<Self>) -> Card {
        let muted = cx.theme().muted_foreground;
        let repeat = self.voice_command(VoiceCommand::Repeat, cx);
        let keep_listening = self.voice_command(VoiceCommand::KeepListening, cx);
        Card::new().title(t("voice-commands")).child(
            v_flex()
                .child(
                    div()
                        .pt_1()
                        .text_sm()
                        .text_color(muted)
                        .child(t("voice-commands-description")),
                )
                .child(repeat)
                .child(Separator::horizontal())
                .child(keep_listening),
        )
    }

    fn voice_command(&self, command: VoiceCommand, cx: &mut Context<Self>) -> SettingsRow {
        let muted = cx.theme().muted_foreground;
        let (title, description, id) = match command {
            VoiceCommand::Repeat => (
                t("repeat-the-last-reply"),
                t("repeat-the-last-reply-description"),
                "repeat-phrase",
            ),
            VoiceCommand::KeepListening => (
                t("keep-listening"),
                t("keep-listening-description"),
                "keep-listening-phrase",
            ),
        };
        let uses_defaults = page::uses_default_phrases(&self.state, command);
        let removes = word_list::removes(
            self.fields(command).len(),
            cx,
            move |this: &mut Self, index, window, cx| {
                this.send(Input::PhraseRemoved { command, index }, window, cx);
            },
        );
        let fields = word_list::rows(self.fields(command), id, &t("remove-phrase"), removes);
        let note = match &self.state.voice_commands {
            Some(settings) if uses_defaults => Some(t_with(
                "voice-commands-defaults-for",
                &[(
                    "language",
                    &languages::friendly_name_in_sentence(&settings.language),
                )],
            )),
            Some(settings) if settings.get(command).phrases.is_empty() => {
                Some(t("voice-command-off"))
            }
            _ => None,
        };
        let list = v_flex()
            .gap_2()
            .children(fields)
            .children(note.map(|note| div().text_xs().text_color(muted).child(note)));
        let row = SettingsRow::new(title)
            .description(description)
            .detail(list);
        if uses_defaults {
            return row;
        }
        row.control(
            Button::new(SharedString::from(format!("restore-{id}")))
                .small()
                .label(t("restore-defaults"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.send(Input::PhrasesReset(command), window, cx);
                })),
        )
    }

    /// Whether a dictation types a space to find the assistant session the
    /// user is in.
    fn assistants(&self, cx: &mut Context<Self>) -> Card {
        Card::new().title(t("assistants")).child(
            SettingsRow::new(t("type-space-to-find-session"))
                .description(t("type-space-to-find-session-description"))
                .inline()
                .control(
                    Switch::new("type-space-to-find-session")
                        .checked(self.state.type_space_to_find_session)
                        .accessibility_label(t("type-space-to-find-session"))
                        .on_change(cx.listener(|this, on: &bool, window, cx| {
                            this.send(Input::TypeSpaceToFindSessionToggled(*on), window, cx);
                        })),
                ),
        )
    }

    fn language(&self, stacked: bool) -> Card {
        Card::new().title(t("language")).child(
            SettingsRow::new(t("primary-language"))
                .description(t("default-language-for-models-that-support-it"))
                .control(sized(
                    Select::new(&self.primary_language.state)
                        .search_placeholder(t("search-languages-progress"))
                        .accessibility_label(t("primary-language")),
                    stacked,
                )),
        )
    }

    fn notifications(&self, stacked: bool, cx: &mut Context<Self>) -> Card {
        Card::new().title(t("notifications")).child(
            v_flex()
                .child(
                    SettingsRow::new(t("failure-notices"))
                        .description(failure_notices_description())
                        .control(sized(
                            Select::new(&self.notification_method.state)
                                .accessibility_label(t("failure-notices")),
                            stacked,
                        )),
                )
                .when_some(self.ready_notifications(cx), |rows, row| {
                    rows.child(Separator::horizontal()).child(row)
                })
                .when_some(self.macos_notifications(cx), |rows, row| {
                    rows.child(Separator::horizontal()).child(row)
                }),
        )
    }

    /// Whether a desktop notification says when the models are ready. Only
    /// once the daemon has said where the setting stands: one from before it
    /// has nothing to switch, and neither does Windows.
    fn ready_notifications(&self, cx: &mut Context<Self>) -> Option<SettingsRow> {
        let on = self.state.ready_notifications?;
        Some(
            SettingsRow::new(t("ready-notifications"))
                .description(t("ready-notifications-description"))
                .inline()
                .control(
                    Switch::new("ready-notifications")
                        .checked(on)
                        .accessibility_label(t("ready-notifications"))
                        .on_change(cx.listener(|this, on: &bool, window, cx| {
                            this.send(Input::ReadyNotificationsToggled(*on), window, cx);
                        })),
                ),
        )
    }

    /// Whether macOS shows Super Voice's notifications, which are the
    /// daemon's banners, and a way to switch them on. Off is the user's
    /// choice, not a fault: a grey dot. Only where the app can tell (macOS,
    /// from its bundle).
    fn macos_notifications(&self, cx: &mut Context<Self>) -> Option<SettingsRow> {
        let on = self.shared.setup.read(cx).state.notifications?;
        let (dot, state, words) = if on {
            (Dot::Green, t("status-on"), t("macos-notifications-on"))
        } else {
            (Dot::Grey, t("status-off"), t("macos-notifications-off"))
        };
        let heading = h_flex()
            .gap_2()
            .items_center()
            .child(t("macos-notifications"))
            .child(StatusPill::new(dot, state));
        let row = SettingsRow::new(t("macos-notifications"))
            .heading(heading)
            .description(words);
        if on {
            return Some(row);
        }
        let setup = self.shared.setup.clone();
        Some(
            row.control(
                Button::new("open-notifications")
                    .icon(IconName::ExternalLink)
                    .label(t("open-notifications"))
                    .on_click(move |_, _, cx| {
                        setup.update(cx, |setup, cx| {
                            setup.send(SetupInput::OpenNotifications, cx);
                        });
                    }),
            ),
        )
    }

    /// Whether the macOS menu bar item shows. Only where there is one: on
    /// macOS, from the app bundle. When Super Voice is switched off in Login
    /// Items, only the user can switch it back on there, so the row says so
    /// and opens it, as the macOS notifications row does.
    fn menu_bar(&self, cx: &mut Context<Self>) -> Option<Card> {
        let item = self.state.menu_bar_item?;
        let row = if item == MenuBarItem::OffInLoginItems {
            let heading = h_flex()
                .gap_2()
                .items_center()
                .child(t("show-in-menu-bar"))
                .child(StatusPill::new(Dot::Grey, t("status-off")));
            SettingsRow::new(t("show-in-menu-bar"))
                .heading(heading)
                .description(t("menu-bar-off-in-login-items"))
                .control(
                    Button::new("open-login-items")
                        .icon(IconName::ExternalLink)
                        .label(t("open-login-items"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.send(Input::OpenLoginItems, window, cx);
                        })),
                )
        } else {
            SettingsRow::new(t("show-in-menu-bar"))
                .description(t("show-in-menu-bar-description"))
                .inline()
                .control(
                    Switch::new("show-in-menu-bar")
                        .checked(item == MenuBarItem::Shown)
                        .accessibility_label(t("show-in-menu-bar"))
                        .on_change(cx.listener(|this, on: &bool, window, cx| {
                            this.send(Input::MenuBarItemToggled(*on), window, cx);
                        })),
                )
        };
        Some(Card::new().title(t("menu-bar-settings")).child(row))
    }

    fn memory(&self, cx: &mut Context<Self>) -> Card {
        let sleep = self.state.idle_unload_secs > 0;
        Card::new().title(t("memory")).child(
            v_flex()
                .child(
                    SettingsRow::new(t("sleep-when-idle"))
                        .description(t("sleep-when-idle-description"))
                        .inline()
                        .control(
                            Switch::new("sleep-when-idle")
                                .checked(sleep)
                                .accessibility_label(t("sleep-when-idle"))
                                .on_change(cx.listener(|this, on: &bool, window, cx| {
                                    this.send(Input::SleepToggled(*on), window, cx);
                                })),
                        ),
                )
                .when(sleep, |rows| {
                    rows.child(Separator::horizontal()).child(
                        SettingsRow::new(t("sleep-after")).inline().control(
                            Select::new(&self.idle_unload.state)
                                .w(SHORT_SELECT_WIDTH)
                                .accessibility_label(t("sleep-after")),
                        ),
                    )
                }),
        )
    }
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let padding = width::page_padding(window);
        // A row narrower than 480 px puts its control under its words, at
        // the row's width.
        let stacked = width::row_stacks(width::content(window) - padding * 2.);
        v_flex()
            .size_full()
            .child(PageHeader::new(Page::Settings))
            .child(
                div()
                    .id("settings")
                    .track_scroll(&self.scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(820.))
                            .px(padding)
                            .pt_2()
                            .pb_6()
                            .gap_4()
                            .child(self.language(stacked))
                            .child(self.voice_commands(cx))
                            .child(self.assistants(cx))
                            .child(self.notifications(stacked, cx))
                            .children(self.menu_bar(cx))
                            .child(self.memory(cx)),
                    ),
            )
    }
}

/// Made-up voice commands for `just app-shot`: the defaults for the app's
/// language (English's when it has none), and with the `edited-phrases`
/// scene keep listening's own list.
#[cfg(feature = "screenshot")]
fn pretend_voice_commands(state: &mut SettingsState, scenes: &[&str]) {
    use i18n_embed::LanguageLoader as _;
    use super_voice_shared::models::voice_commands::{
        VoiceCommandPhrases, VoiceCommandsSettings, default_phrases, defaults_language,
    };
    let shown = super_voice_app_core::i18n::LANGUAGE_LOADER
        .current_language()
        .to_string();
    let language = defaults_language(None, Some(&shown));
    let defaults = |command| VoiceCommandPhrases {
        phrases: default_phrases(command, language)
            .iter()
            .map(ToString::to_string)
            .collect(),
        default: true,
    };
    let keep_listening = if scenes.contains(&"edited-phrases") {
        VoiceCommandPhrases {
            phrases: vec!["hang on".into(), "one moment".into(), "let me think".into()],
            default: false,
        }
    } else {
        defaults(VoiceCommand::KeepListening)
    };
    let settings = VoiceCommandsSettings {
        language: language.into(),
        repeat: defaults(VoiceCommand::Repeat),
        keep_listening,
    };
    let _ = page::update(
        state,
        &mut LanguageState::default(),
        Input::VoiceCommandsLoaded(settings),
    );
}

/// A select at the row's width when the row puts it under its words,
/// otherwise beside them at its own.
fn sized<D: SelectDelegate + 'static>(select: Select<D>, stacked: bool) -> Select<D>
where
    <D::Item as SelectItem>::Value: PartialEq + Clone,
{
    if stacked {
        select.w_full()
    } else {
        select.w(SELECT_WIDTH)
    }
}

/// The primary language's choices: Automatic, then every language the
/// daemon offers by its name, and the one in force if it offers it no more.
fn language_choices(language: &LanguageState) -> Vec<(Option<String>, SharedString)> {
    let mut rows: Vec<(String, String)> = languages::picker_rows(&language.global_offers, "");
    if let Some(tag) = &language.primary_language
        && !rows.iter().any(|(offered, _)| offered == tag)
    {
        rows.push((tag.clone(), languages::friendly_name(tag)));
    }
    std::iter::once((None, t("automatic")))
        .chain(rows.into_iter().map(|(tag, name)| (Some(tag), name.into())))
        .collect()
}

/// A way failures are reported, in words.
fn notification_method_name(method: NotificationMethod) -> SharedString {
    t(match method {
        NotificationMethod::Auto => "auto-recommended",
        NotificationMethod::Desktop => "desktop-notification",
        NotificationMethod::Typed => "type-into-window",
        NotificationMethod::Off => "off",
    })
}

/// An idle time, in words.
fn idle_time_name(after_secs: u64) -> SharedString {
    let (key, arg, n) = match page::idle_time(after_secs) {
        IdleTime::Minutes(n) => ("idle-minutes", "minutes", n),
        IdleTime::Seconds(n) => ("idle-seconds", "seconds", n),
    };
    t_with(key, &[(arg, &n.to_string())])
}

/// What Failure notices does. A notification server is a Linux desktop's
/// part; the Mac's banners need no word about it.
fn failure_notices_description() -> gpui_kit::SharedString {
    if cfg!(target_os = "macos") {
        t("how-recording-and-speech-failures-are-reported-mac")
    } else {
        t("how-recording-and-speech-failures-are-reported")
    }
}

#[cfg(test)]
mod tests {
    use super_voice_app_core::state::language::LanguageState;

    #[test]
    fn idle_times_read_in_words() {
        assert_eq!(super::idle_time_name(300).as_ref(), "5 minutes");
        assert_eq!(super::idle_time_name(90).as_ref(), "90 seconds");
    }

    /// Automatic comes first, and a language the daemon no longer offers
    /// stays a choice while it is the one in force.
    #[test]
    fn the_language_in_force_is_always_a_choice() {
        let language = LanguageState {
            global_offers: vec!["fr".into(), "de".into()],
            primary_language: Some("pt".into()),
            ..LanguageState::default()
        };
        let choices = super::language_choices(&language);
        assert_eq!(choices[0].0, None);
        assert!(choices.iter().any(|(tag, _)| tag.as_deref() == Some("pt")));
        assert_eq!(choices.len(), 4);
    }

    /// Every word the page shows is in the English catalog: a missing key
    /// would show as the key itself.
    #[test]
    fn every_word_is_in_the_catalog() {
        for key in [
            "auto-recommended",
            "automatic",
            "default-language-for-models-that-support-it",
            "desktop-notification",
            "failure-notices",
            "how-recording-and-speech-failures-are-reported",
            "how-recording-and-speech-failures-are-reported-mac",
            "idle-minutes",
            "idle-seconds",
            "idle-unload-could-not-save",
            "language",
            "language-could-not-save",
            "memory",
            "notification-method-could-not-save",
            "notifications",
            "ready-notifications",
            "ready-notifications-could-not-save",
            "ready-notifications-description",
            "off",
            "primary-language",
            "search-languages-progress",
            "sleep-after",
            "sleep-when-idle",
            "sleep-when-idle-description",
            "type-into-window",
            "macos-notifications",
            "macos-notifications-off",
            "macos-notifications-on",
            "open-notifications",
            "status-on",
            "status-off",
            "voice-commands",
            "voice-commands-description",
            "repeat-the-last-reply",
            "repeat-the-last-reply-description",
            "keep-listening",
            "keep-listening-description",
            "voice-command-add-a-phrase",
            "remove-phrase",
            "restore-defaults",
            "voice-commands-defaults-for",
            "voice-command-off",
            "voice-command-could-not-save",
            "voice-commands-could-not-load",
            "assistants",
            "type-space-to-find-session",
            "type-space-to-find-session-description",
            "type-space-to-find-session-could-not-save",
        ] {
            assert!(
                super_voice_app_core::i18n::LANGUAGE_LOADER.has(key),
                "no message {key}"
            );
        }
    }
}
