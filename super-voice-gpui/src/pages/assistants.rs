// SPDX-License-Identifier: GPL-3.0-only
//! The Assistants page: the AI assistants on this computer, connected to
//! Super Voice or not, and keys for any other assistant that supports MCP.
//!
//! The page is a short list, one row per assistant. A connected one's row
//! says its sessions and, once the daemon has timed some, how soon its
//! replies start and how long it takes to answer; it opens the assistant's
//! own page, in the list's place (Assistants › Claude Code), with three
//! tabs: Sessions, Timings and Behavior. Disconnect… is in that page's
//! header and asks first. Connect… stays on the other rows, and asks first,
//! in a dialog that says what the assistant will be able to do. Another
//! assistant gets a key made by hand, shown once in a dialog with the
//! address to put beside it; Remove… asks before the key stops working.
//!
//! While an assistant's page is open, the sidebar lists the connected ones
//! under Assistants, each opening its page. Assistants itself always shows
//! the list, and hides them again.
//!
//! A connected assistant whose plugin is out of date says so on its row, on
//! its page, with Update before Disconnect…, and in the sidebar: beside its
//! name while it is listed there, else beside Assistants. Once updated, its page says what the sessions open
//! then have to do to run it, and marks each one still on the old copy.
//!
//! Timings (in `timings.rs`) shows one wait exchange by exchange in the
//! kit's bar chart, every wait's typical and slow times grouped by whose
//! time it is, and the last exchanges filtered by session.
//!
//! The logic is the core's (`pages::assistants`), which holds the page's
//! state and the Connect and key dialogs'; this view opens and closes the
//! kit's dialogs to match it. Sessions start, speak, listen and end on their
//! own, so the list is read again when the daemon's `assistants` topic says
//! they moved on, and every two seconds while the page is on screen.
//!
//! Each session's row has one plain chip at a time: Talking to, while the
//! user's voice records for it, which also takes the list's selected fill;
//! Speaking, while it speaks; else Muted, when it does not speak aloud. An
//! assistant's row in the list says which of its sessions the user talks to.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::input::{Input as TextInput, InputEvent, InputState};
use gpui_kit::component::select::{SelectEvent, SelectItem, SelectState};
use gpui_kit::component::separator::Separator;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _,
    WeakEntity, Window, div, px,
};
use super_voice_app_core::pages::assistants::timings::{self, SessionLabel, SessionsSummary};
use super_voice_app_core::pages::assistants::{
    self as page, Ago, Effect, Flag, FollowUp, Input, MadeOn, Notice, PluginLine, SessionChip,
    TimingFact, shown_folder,
};
use super_voice_app_core::state::assistants::{
    AssistantTab, AssistantsState, ConnectDialog, KeyDialog, PluginUpdate, SessionFilter,
};
use super_voice_shared::models::assistants::{
    Assistant, AssistantId, AssistantList, AssistantSession, AssistantState, CustomKey, NewKey,
};

use crate::effects::{self, CorePage, Runner, runner};
use crate::pages::{Page, PageView, PaletteCommand, SidebarMark, SubPage};
use crate::shared::Shared;
use crate::ui::card::Card;
use crate::ui::code_line;
use crate::ui::empty_state::EmptyState;
use crate::ui::key_list::{self, KeyList, KeyListState};
use crate::ui::main_button::MainButton;
use crate::ui::page_header::PageHeader;
use crate::ui::settings_row::SettingsRow;
use crate::ui::status::{Chip, Dot, StatusPill, UpdatePill};
use crate::ui::toast::{self, Toast};
use crate::ui::width::{self, WindowSize};
use crate::{t, t_with};
use super_voice_app_core::events::Event;

#[cfg(feature = "screenshot")]
mod pretend;
mod timings_tab;

/// How often the list is read again while the page is on screen.
const POLL: Duration = Duration::from_secs(2);
/// A page not drawn for this long is off screen: the reading stops.
const UNSEEN: Duration = Duration::from_secs(3);
/// How far a key's sessions sit in, under its name.
const INSET: f32 = 44.;
/// The dialogs' width, when the window leaves room for it.
const DIALOG_WIDTH: f32 = 460.;
/// The widest an assistant's tabs' content grows.
const TAB_WIDTH: f32 = 900.;
/// The command Claude Code runs to load its plugins again.
const RELOAD_PLUGINS: &str = "/reload-plugins";

/// Which of the core's dialogs is open over the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Open {
    Connect,
    Key,
}

/// One of the session filter's choices.
#[derive(Clone)]
struct Choice {
    title: SharedString,
    value: SessionFilter,
}

impl SelectItem for Choice {
    type Value = SessionFilter;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &SessionFilter {
        &self.value
    }
}

pub struct AssistantsPage {
    state: AssistantsState,
    shared: Shared,
    /// The key's name, in the key dialog.
    key_name: Entity<InputState>,
    /// The dialog this view has open, to match the core's.
    dialog: Option<Open>,
    /// A dialog is asked to open and the window has not opened it yet.
    opening: Rc<Cell<bool>>,
    /// The buttons that open a dialog, by their element's name, so the
    /// focus goes back to the one that opened it when it closes.
    openers: RefCell<HashMap<String, FocusHandle>>,
    /// The button the core's dialog was opened from.
    opened_by: Option<FocusHandle>,
    /// What failed, while a dialog is open: said in the dialog, beside what
    /// failed, rather than in a toast behind it.
    dialog_error: Option<SharedString>,
    /// The connected assistants' rows, as the keyboard reaches them.
    rows: KeyListState,
    /// The Timings tab's session filter, and the choices it was last given.
    sessions: Entity<SelectState<Vec<Choice>>>,
    session_choices: Vec<(SessionFilter, SharedString)>,
    /// Whether the chart draws in as it is first shown. Not in a shot,
    /// which is one frame.
    chart_appears: bool,
    /// When the page was last drawn, for the reading every two seconds.
    drawn: Cell<Instant>,
    poll: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl PageView for AssistantsPage {
    fn new(_: Page, shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let key_name = cx.new(|cx| InputState::new(window, cx));
        let sessions = cx.new(|cx| SelectState::new(Vec::new(), None, window, cx));
        let subscriptions = vec![
            cx.subscribe_in(
                &key_name,
                window,
                |this, state, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        let name = state.read(cx).value().to_string();
                        this.send(Input::KeyNameChanged(name), window, cx);
                    }
                    InputEvent::PressEnter { .. } => this.send(Input::CreateKey, window, cx),
                    InputEvent::Focus | InputEvent::Blur => {}
                },
            ),
            cx.subscribe_in(
                &sessions,
                window,
                |this, _, event: &SelectEvent<Vec<Choice>>, window, cx| {
                    let SelectEvent::Confirm(Some(filter)) = event else {
                        return;
                    };
                    let filter: SessionFilter = filter.clone();
                    this.send(Input::FilterSessions(filter), window, cx);
                },
            ),
        ];
        Self {
            state: AssistantsState::default(),
            shared: shared.clone(),
            key_name,
            dialog: None,
            opening: Rc::default(),
            openers: RefCell::default(),
            opened_by: None,
            dialog_error: None,
            rows: KeyListState::new(cx),
            sessions,
            session_choices: Vec::new(),
            chart_appears: true,
            drawn: Cell::new(Instant::now()),
            poll: None,
            _subscriptions: subscriptions,
        }
    }

    // The daemon reads each assistant's config on every request, and an
    // assistant may have been installed, or its config edited by hand.
    fn reached(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send(Input::Reached, window, cx);
    }

    // The sessions moved on: read the list again while the page is on screen.
    fn heard(&mut self, event: &Event, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = page::heard(event)
            && self.drawn.get().elapsed() <= UNSEEN
            && !self.shared.connection.read(cx).is_down()
        {
            self.send(input, window, cx);
        }
    }

    fn shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drawn.set(Instant::now());
        if !self.shared.connection.read(cx).is_down() {
            self.send(Input::Refresh, window, cx);
        }
        self.keep_reading(window, cx);
    }

    /// From an assistant's page, back to the list.
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.state.open.is_none() {
            return false;
        }
        self.send(Input::Close, window, cx);
        true
    }

    /// The connected assistants.
    fn sub_pages(&self, _: &App) -> Vec<SubPage> {
        page::listed(&self.state)
            .into_iter()
            .map(|assistant| SubPage {
                id: assistant_key(assistant.id),
                name: assistant.id.display_name().into(),
                open: assistant.open,
                mark: assistant.update.then_some(SidebarMark::Update),
            })
            .collect()
    }

    fn open_sub_page(&mut self, id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        match id {
            None => self.send(Input::Close, window, cx),
            Some(id) => self.open_row(id, window, cx),
        }
    }

    fn commands(&self, _: &App) -> Vec<PaletteCommand> {
        let Some(list) = self.state.list.as_ref() else {
            return Vec::new();
        };
        let mut commands = vec![
            PaletteCommand::new("create-key", t("create-key"), Lucide::KeyRound)
                .detail(t("another-assistant"))
                .keywords([t("any-mcp-assistant")]),
        ];
        commands.extend(page::connected(list).map(|assistant| {
            let name = assistant.id.display_name();
            PaletteCommand::new(
                element_name("open", assistant_key(assistant.id)),
                t_with("open-assistant", &[("name", name)]),
                IconName::Bot,
            )
            .detail(t("assistants"))
            .keywords([t("timings"), t("sessions")])
        }));
        commands.extend(
            page::connected(list)
                .filter(|assistant| page::plugin_out_of_date(assistant))
                .map(|assistant| {
                    let name = assistant.id.display_name();
                    PaletteCommand::new(
                        element_name("update-plugin", assistant_key(assistant.id)),
                        t_with("update-assistant-plugin", &[("name", name)]),
                        Lucide::CircleArrowUp,
                    )
                    .detail(t("assistants"))
                    .keywords([t("update"), t("update-available")])
                }),
        );
        commands
    }

    fn run(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if id == "create-key" {
            self.send(Input::AskKey, window, cx);
            return;
        }
        if let Some(assistant) = AssistantId::ALL
            .into_iter()
            .find(|a| element_name("open", assistant_key(*a)) == id)
        {
            self.send(Input::Open(assistant), window, cx);
        }
        // Its page, where the update shows how it goes.
        if let Some(assistant) = AssistantId::ALL
            .into_iter()
            .find(|a| element_name("update-plugin", assistant_key(*a)) == id)
        {
            self.send(Input::Open(assistant), window, cx);
            self.send(Input::UpdatePlugin(assistant), window, cx);
        }
    }

    /// The update dot, while any connected assistant's plugin is out of date.
    fn sidebar_mark(&self, _: &App) -> Option<SidebarMark> {
        self.state
            .list
            .as_ref()
            .filter(|list| page::any_plugin_out_of_date(list))
            .map(|_| SidebarMark::Update)
    }

    #[cfg(feature = "screenshot")]
    fn pretend(&mut self, scenes: &[&str], window: &mut Window, cx: &mut Context<Self>) {
        pretend::fill(self, scenes, window, cx);
    }
}

impl CorePage for AssistantsPage {
    type Input = Input;
    type Effect = Effect;

    fn send(&mut self, input: Input, window: &mut Window, cx: &mut Context<Self>) {
        // The button that opens the dialog, pressed or run from the palette:
        // the focus goes back to it when the dialog closes.
        match &input {
            Input::AskConnect(id) => {
                self.opened_by =
                    Some(self.opener(&element_name("connect", assistant_key(*id)), cx));
            }
            Input::AskKey => self.opened_by = Some(self.opener("create-key", cx)),
            _ => {}
        }
        let outcome = page::update(&mut self.state, input);
        if outcome.clear_notice {
            self.dialog_error = None;
        }
        // The dialogs first: one that opens takes the focus, and the key's
        // name field takes it from the dialog.
        self.match_dialogs(window, cx);
        self.match_session_filter(window, cx);
        effects::run_effects(self, outcome.effects, window, cx);
        match outcome.notice {
            // What the dialog is doing went wrong: said in it, beside what
            // failed. Anything else (the list read every two seconds) is a
            // toast, and leaves the dialog as it is.
            Some(notice) if self.state.dialog_open() && notice.belongs_in_dialog() => {
                self.dialog_error = Some(notice_words(notice));
                toast::clear::<Self>(window, cx);
            }
            notice => {
                let notice = notice.map(|notice| Toast::error(notice_words(notice)));
                toast::notice::<Self>(window, cx, outcome.clear_notice, notice);
            }
        }
        cx.notify();
    }

    fn effect(
        &mut self,
        effect: Effect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Runner<Input>> {
        Some(match effect {
            Effect::List => runner(page::run_list()),
            Effect::ListSoon => runner(page::run_reread()),
            Effect::UpdatePlugin(id) => runner(page::run_update_plugin(id)),
            Effect::Timings(id) => runner(page::run_timings(id)),
            Effect::Connect(id) => runner(page::run_connect(id)),
            Effect::Disconnect(id) => runner(page::run_disconnect(id)),
            Effect::SetFlag(id, flag, on) => runner(page::run_set_flag(id, flag, on)),
            Effect::CreateKey(name) => runner(page::run_create_key(name)),
            Effect::RemoveKey(id) => runner(page::run_remove_key(id)),
            Effect::FocusKeyName => {
                let field = self.key_name.clone();
                window.defer(cx, move |window, cx| {
                    field.update(cx, |field, cx| {
                        field.set_value("", window, cx);
                        field.focus(window, cx);
                    });
                });
                return None;
            }
        })
    }
}

impl KeyList for AssistantsPage {
    fn key_list(&self) -> &KeyListState {
        &self.rows
    }

    fn key_list_mut(&mut self) -> &mut KeyListState {
        &mut self.rows
    }

    /// The connected assistants, which open a page.
    fn rows(&self, _: &App) -> Vec<String> {
        self.state.list.as_ref().map_or_else(Vec::new, |list| {
            page::connected(list)
                .map(|assistant| assistant_key(assistant.id).to_string())
                .collect()
        })
    }

    fn picked(&self) -> Option<String> {
        None
    }

    fn open_row(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(assistant) = AssistantId::ALL
            .into_iter()
            .find(|a| assistant_key(*a) == id)
        {
            self.send(Input::Open(assistant), window, cx);
        }
    }
}

impl AssistantsPage {
    /// Read the list again every two seconds while the page is on screen
    /// and the daemon answers.
    fn keep_reading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.poll.is_some() {
            return;
        }
        self.poll = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let reading = this.update_in(cx, |page, window, cx| {
                    if page.drawn.get().elapsed() > UNSEEN {
                        page.poll = None;
                        return false;
                    }
                    if !page.shared.connection.read(cx).is_down() {
                        page.send(Input::Refresh, window, cx);
                    }
                    true
                });
                if !matches!(reading, Ok(true)) {
                    return;
                }
            }
        }));
    }

    /// Open or close the kit's dialogs to match the core's: once the window
    /// is free to, since this may run from inside a dialog's own handler.
    fn match_dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = if self.state.connect.is_some() {
            Some(Open::Connect)
        } else if self.state.key.is_some() {
            Some(Open::Key)
        } else {
            None
        };
        // The dialog is drawn by the window's root from the core's state:
        // draw it again for what changed (a key made, an error), and open it
        // again if the window lost it without the core closing it.
        if wanted == self.dialog {
            if wanted.is_none() || self.opening.get() || window.has_active_dialog(cx) {
                window.refresh();
                return;
            }
            self.dialog = None;
        }
        let close = self.dialog.is_some();
        self.dialog = wanted;
        self.opening.set(wanted.is_some());
        let this = cx.weak_entity();
        let opening = self.opening.clone();
        let opener = self.opened_by.clone().filter(|_| wanted.is_some());
        window.defer(cx, move |window, cx| {
            if close {
                window.close_dialog(cx);
            }
            // The window gives the focus back to what had it as the dialog
            // opened: the button, not the palette that ran its command.
            if let Some(opener) = opener {
                opener.focus(window, cx);
            }
            match wanted {
                Some(Open::Connect) => {
                    window.open_dialog(cx, connect_dialog(this));
                }
                Some(Open::Key) => {
                    window.open_dialog(cx, key_dialog(this));
                }
                None => {}
            }
            opening.set(false);
            window.refresh();
        });
    }

    /// Give the session filter the choices the open assistant's timings
    /// have, named as its sessions are now, and the core's pick.
    fn match_session_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.state.open else {
            return;
        };
        let sessions = self
            .assistant(id)
            .map_or_else(Vec::new, |assistant| assistant.sessions.clone());
        let choices: Vec<(SessionFilter, SharedString)> = timings::session_choices(&self.state, id)
            .into_iter()
            .map(|filter| {
                let title = match &filter {
                    SessionFilter::All => t("timings-all-sessions"),
                    SessionFilter::Ended => t("timings-ended-sessions"),
                    SessionFilter::Session(session) => {
                        session_words(&timings::session_label(Some(session), &sessions))
                    }
                };
                (filter, title)
            })
            .collect();
        let picked = self.state.session_filter.clone();
        let changed = choices != self.session_choices;
        if changed {
            self.session_choices.clone_from(&choices);
        }
        self.sessions.update(cx, |select, cx| {
            if changed {
                let items = choices
                    .into_iter()
                    .map(|(value, title)| Choice { title, value })
                    .collect();
                select.set_items(items, window, cx);
            }
            if select.selected_value() != Some(&picked) {
                select.set_selected_value(&picked, window, cx);
            }
        });
    }

    /// A press that sends `input`.
    fn press(
        input: Input,
        cx: &mut Context<Self>,
    ) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _, window, cx| this.send(input.clone(), window, cx))
    }

    /// Ask before `input`, which takes something away: the kit's alert
    /// dialog, naming the thing and the verb.
    fn confirm(
        title: SharedString,
        body: SharedString,
        verb: SharedString,
        input: Input,
        opener: FocusHandle,
        cx: &mut Context<Self>,
    ) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
        let this = cx.weak_entity();
        move |_, window, cx| {
            // Escape or Cancel gives the focus back to the button pressed.
            opener.focus(window, cx);
            let this = this.clone();
            let (title, body, verb, input) =
                (title.clone(), body.clone(), verb.clone(), input.clone());
            window.open_alert_dialog(cx, move |alert, _, _| {
                let this = this.clone();
                let input = input.clone();
                alert
                    .title(title.clone())
                    .description(body.clone())
                    .confirm()
                    .ok_text(verb.clone())
                    .ok_variant(ButtonVariant::Danger)
                    .cancel_text(t("cancel"))
                    .on_ok(move |_, window, cx| {
                        _ = this.update(cx, |page, cx| page.send(input.clone(), window, cx));
                        true
                    })
            });
        }
    }

    /// The focus handle of the button named `name` that opens a dialog.
    fn opener(&self, name: &str, cx: &App) -> FocusHandle {
        self.openers
            .borrow_mut()
            .entry(name.to_string())
            .or_insert_with(|| cx.focus_handle())
            .clone()
    }

    /// The assistant `id`, as the daemon last said.
    fn assistant(&self, id: AssistantId) -> Option<&Assistant> {
        self.state
            .list
            .as_ref()?
            .assistants
            .iter()
            .find(|a| a.id == id)
    }

    /// The assistant whose page is open, while it is connected.
    fn open_assistant(&self) -> Option<&Assistant> {
        self.assistant(self.state.open?)
            .filter(|assistant| assistant.state == AssistantState::Connected)
    }

    /// What an assistant does, and, once connected from this app, that it
    /// has to be restarted: it reads its config when it starts.
    fn about(&self, assistant: &Assistant) -> String {
        let id = assistant.id;
        let mut about = match assistant.state {
            AssistantState::NotFound => t("assistant-not-found").to_string(),
            _ => does(id).to_string(),
        };
        if assistant.state == AssistantState::Connected && self.state.connected_here.contains(&id) {
            about.push(' ');
            about.push_str(&t_with(
                "assistant-restart-to-use",
                &[("name", id.display_name())],
            ));
        }
        about
    }

    /// What an assistant's page says under its name: what it does, that it
    /// has to be restarted once connected from this app, and which plugin it
    /// has.
    fn about_page(&self, assistant: &Assistant) -> String {
        let mut about = self.about(assistant);
        let updating = self.state.updating.contains(&assistant.id);
        if let Some(line) = page::plugin_line(assistant, updating) {
            about.push(' ');
            about.push_str(&plugin_words(&line));
        }
        about
    }

    /// The assistants on this computer.
    fn on_this_computer(&self, window: &Window, cx: &mut Context<Self>) -> Option<Card> {
        let list = self.state.list.as_ref()?;
        let ringed = key_list::ringed(self, window, cx);
        let rows: Vec<AnyElement> = AssistantId::ALL
            .into_iter()
            .filter_map(|id| list.assistants.iter().find(|a| a.id == id))
            .enumerate()
            .flat_map(|(ix, assistant)| {
                let separator = (ix > 0).then(|| Separator::horizontal().into_any_element());
                let row = if assistant.state == AssistantState::Connected {
                    let ringed = ringed.as_deref() == Some(assistant_key(assistant.id));
                    self.connected_row(assistant, ringed, window, cx)
                } else {
                    self.other_row(assistant, cx)
                };
                separator.into_iter().chain([row])
            })
            .collect();
        Some(
            Card::new()
                .title(t("on-this-computer"))
                .child(key_list::wire(div().id("assistant-rows"), self, cx).children(rows)),
        )
    }

    /// A connected assistant: its name and status, its sessions and two of
    /// its numbers in a line under it, and a chevron. The row opens its page.
    fn connected_row(
        &self,
        assistant: &Assistant,
        ringed: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = assistant.id;
        let (foreground, muted, radius, hover) = {
            let theme = cx.theme();
            (
                theme.foreground,
                theme.muted_foreground,
                theme.radius,
                theme.list_hover,
            )
        };
        let mut facts = vec![
            div()
                .child(sessions_words(timings::sessions_summary(
                    &assistant.sessions,
                )))
                .into_any_element(),
        ];
        if let Some(summary) = self.state.timings.get(&id).map(|t| &t.summary) {
            facts.extend(page::timing_facts(summary).into_iter().map(|fact| {
                let (label, seconds) = match fact {
                    TimingFact::RepliesStart(seconds) => (t("assistant-replies-start-in"), seconds),
                    TimingFact::Answers(seconds) => (t("assistant-answers-in"), seconds),
                };
                h_flex()
                    .gap_1()
                    .child(label)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(foreground)
                            .child(t_with("seconds-figure", &[("seconds", &seconds)])),
                    )
                    .into_any_element()
            }));
        }
        let restart = self
            .state
            .connected_here
            .contains(&id)
            .then(|| t_with("assistant-restart-to-use", &[("name", id.display_name())]));
        let muted_all = self
            .state
            .list
            .as_ref()
            .is_some_and(|list| page::assistant_muted(list, assistant));
        let talking = Self::talking_line(assistant, cx);
        let row = h_flex()
            .id(element_id("open", assistant_key(id)))
            .test_support()
            .mx_neg_2()
            .px_2()
            .py_3()
            .gap_3()
            .items_center()
            .rounded(radius)
            .cursor_pointer()
            .hover(|row| row.bg(hover))
            .on_click(Self::press(Input::Open(id), cx))
            .child(tile(cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(id.display_name()),
                            )
                            .child(StatusPill::new(Dot::Green, t("assistant-connected")))
                            .when(muted_all, |line| line.child(muted_chip()))
                            .when(page::plugin_out_of_date(assistant), |line| {
                                line.child(UpdatePill::new(t("update-available")))
                            }),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_x_4()
                            .gap_y_0p5()
                            .text_sm()
                            .text_color(muted)
                            .children(facts),
                    )
                    .children(talking)
                    .when_some(restart, |text, restart| {
                        text.child(div().text_sm().text_color(muted).child(restart))
                    }),
            )
            .child(Icon::new(IconName::ChevronRight).small().text_color(muted));
        key_list::row(row, ringed, window, cx).into_any_element()
    }

    /// The line under a connected assistant's name that names the session
    /// the user is talking to: "Talking to Super Voice macOS". `None` when
    /// it is none of its sessions.
    fn talking_line(assistant: &Assistant, cx: &App) -> Option<impl IntoElement + use<>> {
        let session = page::assistant_talking_to(assistant)?;
        let name =
            page::session_name(session).map_or_else(|| t("session-unnamed"), SharedString::from);
        Some(
            h_flex()
                .gap_1p5()
                .items_center()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(Icon::new(IconName::Mic).size_3p5())
                .child(t_with(
                    "assistant-talking-to-session",
                    &[("session", &name)],
                )),
        )
    }

    /// An assistant not connected: what it does or that it isn't here, and
    /// Connect…, which asks first.
    fn other_row(&self, assistant: &Assistant, cx: &mut Context<Self>) -> AnyElement {
        let id = assistant.id;
        let name = id.display_name();
        let control = Button::new(element_id("connect", assistant_key(id)))
            .track_focus(&self.opener(&element_name("connect", assistant_key(id)), cx))
            .label(t("connect-ellipsis"))
            .disabled(assistant.state == AssistantState::NotFound)
            .on_click(Self::press(Input::AskConnect(id), cx));
        h_flex()
            .w_full()
            .gap_3()
            .items_start()
            .child(div().mt_3().child(tile(cx)))
            .child(
                div().flex_1().min_w_0().child(
                    SettingsRow::new(name)
                        .description(self.about(assistant))
                        .control(control),
                ),
            )
            .into_any_element()
    }

    /// The Disconnect… button of an assistant's page, which asks first.
    fn disconnect_button(&self, id: AssistantId, cx: &mut Context<Self>) -> Button {
        let name = id.display_name();
        let disconnecting = self.state.disconnecting.contains(&id);
        let opener = self.opener(&element_name("disconnect", assistant_key(id)), cx);
        Button::new(element_id("disconnect", assistant_key(id)))
            .track_focus(&opener)
            .label(t("disconnect-ellipsis"))
            .loading(disconnecting)
            .disabled(disconnecting)
            .on_click(Self::confirm(
                t_with("disconnect-assistant-question", &[("name", name)]),
                t_with("disconnect-assistant-description", &[("name", name)]),
                t("disconnect"),
                Input::Disconnect(id),
                opener,
                cx,
            ))
    }

    /// The Update button of an assistant's page, while its plugin is out of
    /// date or updating: no question first, as nothing is taken away.
    fn update_button(&self, assistant: &Assistant, cx: &mut Context<Self>) -> Option<MainButton> {
        let id = assistant.id;
        let updating = self.state.updating.contains(&id);
        if !updating && !page::plugin_out_of_date(assistant) {
            return None;
        }
        let button = MainButton::new(element_id("update-plugin", assistant_key(id)))
            .label(if updating {
                t("updating-plugin")
            } else {
                t("update")
            })
            .loading(updating)
            .disabled(updating)
            .on_click(Self::press(Input::UpdatePlugin(id), cx));
        Some(if updating {
            button
        } else {
            button.icon(Lucide::CircleArrowUp)
        })
    }

    /// How the last update of `assistant`'s plugin went, over its tab: done,
    /// with what its open sessions need to run it, or failed, with Try again
    /// and its details.
    fn plugin_update_notice(
        &self,
        assistant: &Assistant,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id = assistant.id;
        let name = id.display_name();
        let update = self.state.plugin_updates.get(&id)?;
        Some(match update {
            PluginUpdate::Updated { version, from } => {
                let message = match page::follow_up(id) {
                    FollowUp::ReloadPlugins => {
                        match from.as_deref().filter(|v| page::is_release(v)) {
                            Some(old) => t_with(
                                "assistant-reload-sessions",
                                &[("old", old), ("version", version)],
                            ),
                            None => {
                                t_with("assistant-reload-sessions-unknown", &[("version", version)])
                            }
                        }
                    }
                    FollowUp::Restart => {
                        t_with("assistant-restart-after-update", &[("name", name)])
                    }
                    FollowUp::Nothing => t_with("assistant-loads-plugin-itself", &[("name", name)]),
                };
                let alert = Alert::info("plugin-updated", message)
                    .icon(IconName::CircleCheck)
                    .title(t_with("assistant-plugin-updated", &[("version", version)]));
                v_flex()
                    .gap_2()
                    .child(alert)
                    .when(page::follow_up(id) == FollowUp::ReloadPlugins, |notice| {
                        notice.child(
                            h_flex().child(
                                Button::new("copy-reload-plugins")
                                    .small()
                                    .icon(IconName::Copy)
                                    .label(t("copy-reload-plugins"))
                                    .on_click(|_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            RELOAD_PLUGINS.to_string(),
                                        ));
                                    }),
                            ),
                        )
                    })
                    .into_any_element()
            }
            PluginUpdate::Failed { error, details } => {
                let muted = cx.theme().muted_foreground;
                let alert = Alert::error(
                    "plugin-update-failed",
                    t_with("assistant-update-failed-description", &[("name", name)]),
                )
                .title(t("assistant-update-failed"));
                v_flex()
                    .gap_2()
                    .child(alert)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("retry-plugin-update")
                                    .small()
                                    .icon(IconName::RotateCw)
                                    .label(t("try-again"))
                                    .on_click(Self::press(Input::UpdatePlugin(id), cx)),
                            )
                            .child(
                                Button::new("plugin-update-details")
                                    .small()
                                    .ghost()
                                    .label(if *details {
                                        t("hide-details")
                                    } else {
                                        t("show-details")
                                    })
                                    .on_click(Self::press(Input::TogglePluginDetails(id), cx)),
                            ),
                    )
                    .when(*details, |notice| {
                        notice.child(
                            div()
                                .text_xs()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_color(muted)
                                .child(error.clone()),
                        )
                    })
                    .into_any_element()
            }
        })
    }

    /// A connected assistant's switches, with what each does, a line apart.
    fn switches(assistant: &Assistant, cx: &mut Context<Self>) -> impl IntoElement {
        let id = assistant.id;
        let name = id.display_name();
        v_flex().children(
            page::flags(id)
                .into_iter()
                .enumerate()
                .flat_map(|(ix, flag)| {
                    let (title, description) = match flag {
                        // Codex and the Antigravity CLI have no 0 key and no
                        // row above the prompt: their answer is heard after
                        // the reply, so the line about them is left out.
                        Flag::ShowTalk => (
                            t("show-talk-above-prompt"),
                            matches!(id, AssistantId::ClaudeCode | AssistantId::OpenCode)
                                .then(|| t("show-talk-above-prompt-description")),
                        ),
                        Flag::AutosendDictatedPrompts => (
                            t("autosend-dictated-prompts"),
                            Some(t("autosend-dictated-prompts-description")),
                        ),
                        Flag::AnnounceWhenNeeded => (
                            t("announce-when-needed"),
                            Some(t_with(
                                "announce-when-needed-description",
                                &[("name", name)],
                            )),
                        ),
                        Flag::ConversationContext => (
                            t("use-conversation-as-context"),
                            Some(t("use-conversation-as-context-description")),
                        ),
                    };
                    let row = SettingsRow::new(title.clone());
                    let row = match description {
                        Some(description) => row.description(description),
                        None => row,
                    };
                    let row = row
                        .inline()
                        .control(
                            Switch::new(element_id(assistant_key(id), flag_key(flag)))
                                .checked(page::flag_on(assistant, flag))
                                .accessibility_label(title)
                                .on_change(cx.listener(move |this, on: &bool, window, cx| {
                                    this.send(Input::SetFlag(id, flag, *on), window, cx);
                                })),
                        )
                        .into_any_element();
                    let separator = (ix > 0).then(|| Separator::horizontal().into_any_element());
                    separator.into_iter().chain([row])
                }),
        )
    }

    /// The open sessions, in a bordered list: `assistant`'s, which marks a
    /// session still on an older copy of its plugin, or a key's.
    fn sessions(
        list: &AssistantList,
        sessions: &[AssistantSession],
        assistant: Option<&Assistant>,
        wide: bool,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let home = dirs::home_dir();
        v_flex()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .children(sessions.iter().enumerate().map(|(ix, session)| {
                let old = assistant.and_then(|assistant| page::on_old_copy(session, assistant));
                let chip = page::session_chip(list, assistant, session);
                session_row(session, chip, old, home.as_deref(), wide, cx)
                    .when(ix > 0, |row| row.border_t_1().border_color(theme.border))
            }))
    }

    /// Any other assistant: Create key…, and the keys made so far with their
    /// sessions.
    fn another_assistant(&self, inset: bool, cx: &mut Context<Self>) -> Option<Card> {
        let list = self.state.list.as_ref()?;
        let mut rows = vec![
            SettingsRow::new(t("any-mcp-assistant"))
                .description(t("any-mcp-assistant-description"))
                .control(
                    Button::new("create-key")
                        .track_focus(&self.opener("create-key", cx))
                        .icon(Lucide::KeyRound)
                        .label(t("create-key-ellipsis"))
                        .on_click(Self::press(Input::AskKey, cx)),
                )
                .into_any_element(),
        ];
        for key in &list.custom_keys {
            rows.push(Separator::horizontal().into_any_element());
            let opener = self.opener(&format!("remove-key-{}", key.id), cx);
            rows.push(Self::key_row(list, key, inset, &opener, cx));
        }
        Some(
            Card::new()
                .title(t("another-assistant"))
                .child(v_flex().children(rows)),
        )
    }

    /// A key made by hand: its name, when it was made, Remove…, and its
    /// sessions.
    fn key_row(
        list: &AssistantList,
        key: &CustomKey,
        inset: bool,
        opener: &FocusHandle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let made = match page::made_on_now(&key.created_at) {
            MadeOn::Today(time) => t_with("today-at", &[("time", &time)]),
            MadeOn::Yesterday(time) => t_with("yesterday-at", &[("time", &time)]),
            MadeOn::Earlier(when) | MadeOn::Unread(when) => when.into(),
        };
        let row = SettingsRow::new(key.name.clone())
            .description(made)
            .control(
                Button::new(SharedString::from(format!("remove-key-{}", key.id)))
                    .track_focus(opener)
                    .label(t("remove-ellipsis"))
                    .on_click(Self::confirm(
                        t_with("remove-key-question", &[("name", &key.name)]),
                        t("remove-key-description"),
                        t("remove"),
                        Input::RemoveKey(key.id.clone()),
                        opener.clone(),
                        cx,
                    )),
            );
        v_flex()
            .child(row)
            .when(!key.sessions.is_empty(), |row| {
                row.child(
                    v_flex()
                        .when(inset, |sessions| sessions.pl(px(INSET)))
                        .pb_3()
                        .gap_1p5()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(t_with(
                                    "sessions-open",
                                    &[("count", &key.sessions.len().to_string())],
                                )),
                        )
                        .child(Self::sessions(list, &key.sessions, None, inset, cx)),
                )
            })
            .into_any_element()
    }

    /// The list: the assistants on this computer, then another assistant.
    fn list_page(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let padding = width::page_padding(window);
        let inset = WindowSize::of(window) != WindowSize::Narrow;
        v_flex()
            .size_full()
            .child(PageHeader::new(Page::Assistants).description(t("assistants-intro")))
            .child(
                div()
                    .id("assistants")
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
                            .children(self.on_this_computer(window, cx))
                            .children(self.another_assistant(inset, cx))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t("assistants-intro-caption")),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// An assistant's page's header: its tile, name and status, what it
    /// does, and Disconnect…. Wide, the page header with its breadcrumb;
    /// narrow, in the page under the back button, Disconnect… a whole row.
    fn assistant_header(
        &self,
        assistant: &Assistant,
        narrow: bool,
        padding: gpui_kit::Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = assistant.id;
        let name = id.display_name();
        let muted = cx.theme().muted_foreground;
        let out_of_date = page::plugin_out_of_date(assistant) && !self.state.updating.contains(&id);
        let muted_all = self
            .state
            .list
            .as_ref()
            .is_some_and(|list| page::assistant_muted(list, assistant));
        let pill = || {
            h_flex()
                .gap_2()
                .items_center()
                .child(StatusPill::new(Dot::Green, t("assistant-connected")))
                .when(muted_all, |pills| pills.child(muted_chip()))
                .when(out_of_date, |pills| {
                    pills.child(UpdatePill::new(t("update-available")))
                })
        };
        let update = self.update_button(assistant, cx);
        if narrow {
            v_flex()
                .px(padding)
                .pt_3()
                .pb_1()
                .gap_2p5()
                .child(
                    h_flex()
                        .gap_2p5()
                        .items_center()
                        .child(tile(cx))
                        .child(
                            div()
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(name),
                        )
                        .child(pill()),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(self.about_page(assistant)),
                )
                .children(update.map(gpui_kit::Styled::w_full))
                .child(
                    self.disconnect_button(id, cx)
                        .disabled(self.state.updating.contains(&id))
                        .w_full(),
                )
                .into_any_element()
        } else {
            let header = PageHeader::new(Page::Assistants)
                .sub_page(name, Self::press(Input::Close, cx))
                .lead(tile(cx))
                .badge(pill())
                .description(self.about_page(assistant));
            let header = match update {
                Some(update) => header.action(update),
                None => header,
            };
            header
                .action(
                    self.disconnect_button(id, cx)
                        .disabled(self.state.updating.contains(&id)),
                )
                .into_any_element()
        }
    }

    /// A connected assistant's own page, in the list's place: its header,
    /// its tabs, and the tab shown. Narrow, a back button over it, and the
    /// header in the page, since the title bar names the page.
    fn assistant_page(
        &self,
        assistant: &Assistant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = assistant.id;
        let narrow = WindowSize::of(window) == WindowSize::Narrow;
        let padding = width::page_padding(window);
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let header = self.assistant_header(assistant, narrow, padding, cx);
        let count = assistant.sessions.len();
        let tabs = TabBar::new("assistant-tabs")
            .underline()
            .selected_index(
                AssistantTab::ALL
                    .iter()
                    .position(|tab| *tab == self.state.tab)
                    .unwrap_or(0),
            )
            .on_click(cx.listener(|this, ix: &usize, window, cx| {
                if let Some(tab) = AssistantTab::ALL.get(*ix) {
                    this.send(Input::ShowTab(*tab), window, cx);
                }
            }))
            .child(
                Tab::new()
                    .label(t("sessions"))
                    .suffix(div().text_xs().text_color(muted).child(count.to_string())),
            )
            .child(Tab::new().label(t("timings")))
            .child(Tab::new().label(t("behavior")));
        let notice = self.plugin_update_notice(assistant, cx);
        let content: AnyElement = match self.state.tab {
            AssistantTab::Sessions => self.state.list.as_ref().map_or_else(
                || div().into_any_element(),
                |list| Self::sessions_tab(list, assistant, narrow, cx).into_any_element(),
            ),
            AssistantTab::Timings => self.timings_tab(assistant, narrow, window, cx),
            AssistantTab::Behavior => Card::new()
                .child(Self::switches(assistant, cx))
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .when(narrow, |page| {
                page.child(
                    h_flex()
                        .pl_2()
                        .pr_3()
                        .py_2()
                        .border_b_1()
                        .border_color(border)
                        .child(
                            Button::new("back")
                                .ghost()
                                .icon(IconName::ArrowLeft)
                                .label(t("assistants"))
                                .accessibility_label(t_with(
                                    "back-to",
                                    &[("page", &t("assistants"))],
                                ))
                                .on_click(Self::press(Input::Close, cx)),
                        ),
                )
            })
            .child(header)
            .child(
                div()
                    .px(padding)
                    .border_b_1()
                    .border_color(border)
                    .child(tabs),
            )
            .child(
                div()
                    .id(element_id("assistant", assistant_key(id)))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(TAB_WIDTH) + padding * 2.)
                            .px(padding)
                            .pt_4()
                            .pb_6()
                            .gap_6()
                            .children(notice)
                            .child(content),
                    ),
            )
            .into_any_element()
    }

    /// The Sessions tab: the sessions open now, or that there are none.
    fn sessions_tab(
        list: &AssistantList,
        assistant: &Assistant,
        narrow: bool,
        cx: &App,
    ) -> impl IntoElement {
        let name = assistant.id.display_name();
        // A session on an older copy of the plugin: how it leaves it.
        let old = assistant
            .sessions
            .iter()
            .find_map(|session| page::on_old_copy(session, assistant));
        let caption = match old {
            Some(version) => {
                let key = match page::follow_up(assistant.id) {
                    FollowUp::ReloadPlugins => "sessions-old-copy-reload",
                    FollowUp::Restart => "sessions-old-copy-restart",
                    FollowUp::Nothing => "sessions-old-copy-by-itself",
                };
                t_with(key, &[("version", version)])
            }
            None => t_with("sessions-caption", &[("name", name)]),
        };
        v_flex()
            .gap_2()
            .map(|tab| {
                if assistant.sessions.is_empty() {
                    tab.child(EmptyState::new(
                        IconName::Bot,
                        t_with("sessions-open", &[("count", "0")]),
                    ))
                } else {
                    tab.child(Self::sessions(
                        list,
                        &assistant.sessions,
                        Some(assistant),
                        !narrow,
                        cx,
                    ))
                }
            })
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(caption),
            )
    }
}

impl Render for AssistantsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn.set(Instant::now());
        match self.open_assistant().cloned() {
            Some(assistant) => self.assistant_page(&assistant, window, cx),
            None => self.list_page(window, cx),
        }
    }
}

/// What a row in the list says of an assistant's sessions: "2 sessions open,
/// 1 speaking"; with one open, "1 session open, speaking". The session the
/// user talks to has a line of its own.
fn sessions_words(summary: SessionsSummary) -> SharedString {
    let mut words = vec![t_with(
        "sessions-open",
        &[("count", &summary.open.to_string())],
    )];
    if summary.speaking > 0 {
        words.push(if summary.open == 1 {
            t("assistant-session-speaking-now")
        } else {
            t_with(
                "assistant-sessions-speaking",
                &[("count", &summary.speaking.to_string())],
            )
        });
    }
    words.join(", ").into()
}

/// How an exchange's session is named.
fn session_words(label: &SessionLabel) -> SharedString {
    match label {
        SessionLabel::Named(name) => name.clone().into(),
        SessionLabel::Unnamed => t("session-unnamed"),
        SessionLabel::Ended => t("timings-ended-session"),
    }
}

/// The Connect dialog, drawn from the core's state each time it is drawn:
/// what the assistant will be able to do, how it is connected, and Connect,
/// which waits for the daemon (Claude Code's plugin can take a minute).
fn connect_dialog(
    this: WeakEntity<AssistantsPage>,
) -> impl Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static {
    move |dialog, window, cx| {
        let Some(page) = this.upgrade() else {
            return dialog;
        };
        let page = page.read(cx);
        let Some(ConnectDialog { id, connecting }) = page.state.connect else {
            return dialog;
        };
        let error = page.dialog_error.clone();
        let name = id.display_name();
        let how = if page::connects_with_a_plugin(id) {
            t_with("connect-plugin-caption", &[("name", name)])
        } else {
            t("connect-codex-caption")
        };
        let send = |input: Input| {
            let this = this.clone();
            move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                _ = this.update(cx, |page, cx| page.send(input.clone(), window, cx));
            }
        };
        let cancel = this.clone();
        dialog
            .w(dialog_width(window))
            .close_button(false)
            .title(t_with("connect-assistant-question", &[("name", name)]))
            .child(
                v_flex()
                    .gap_3()
                    .text_sm()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(t_with("assistant-will-be-able-to", &[("name", name)]))
                            .child(t("assistant-can-speak"))
                            .child(t("assistant-can-listen")),
                    )
                    .child(div().text_color(cx.theme().muted_foreground).child(how))
                    .when_some(error, |body, error| {
                        body.child(Alert::error("connect-error", error))
                    }),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel-connect")
                            .label(t("cancel"))
                            .disabled(connecting)
                            .on_click(send(Input::CancelConnect)),
                    )
                    .child(
                        MainButton::new("connect")
                            .label(if connecting {
                                t("connecting-assistant")
                            } else {
                                t("connect")
                            })
                            .loading(connecting)
                            .on_click(send(Input::Connect)),
                    ),
            )
            // Esc: the core closes it, unless it is connecting.
            .on_cancel(move |_, window, cx| {
                _ = cancel.update(cx, |page, cx| page.send(Input::CancelConnect, window, cx));
                false
            })
    }
}

/// The key dialog, drawn from the core's state: the key's name and Create,
/// then the address and the key, each to copy, shown this once.
fn key_dialog(
    this: WeakEntity<AssistantsPage>,
) -> impl Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static {
    move |dialog, window, cx| {
        let Some(page) = this.upgrade() else {
            return dialog;
        };
        let page = page.read(cx);
        let Some(key) = page.state.key.clone() else {
            return dialog;
        };
        let error = page.dialog_error.clone();
        let field = page.key_name.clone();
        let send = |input: Input| {
            let this = this.clone();
            move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                _ = this.update(cx, |page, cx| page.send(input.clone(), window, cx));
            }
        };
        let close = this.clone();
        let dialog = dialog
            .w(dialog_width(window))
            .close_button(false)
            .title(t("key-for-another-assistant"))
            .on_cancel(move |_, window, cx| {
                _ = close.update(cx, |page, cx| page.send(Input::CloseKey, window, cx));
                false
            });
        let muted = cx.theme().muted_foreground;
        match key {
            KeyDialog::Naming { creating, .. } => {
                let can_create = key.name_to_create().is_some();
                dialog
                    .child(
                        v_flex()
                            .gap_1p5()
                            .text_sm()
                            .child(div().font_weight(FontWeight::MEDIUM).child(t("name")))
                            .child(TextInput::new(&field).disabled(creating))
                            .child(div().text_color(muted).child(t("key-name-caption")))
                            .when_some(error, |body, error| {
                                body.child(Alert::error("key-error", error))
                            }),
                    )
                    .footer(
                        DialogFooter::new()
                            .child(
                                Button::new("cancel-key")
                                    .label(t("cancel"))
                                    .disabled(creating)
                                    .on_click(send(Input::CloseKey)),
                            )
                            .child(
                                MainButton::new("create-key")
                                    .label(if creating {
                                        t("creating-key")
                                    } else {
                                        t("create")
                                    })
                                    .loading(creating)
                                    .disabled(!can_create && !creating)
                                    .on_click(send(Input::CreateKey)),
                            ),
                    )
            }
            // Shown this once: a press beside the dialog must not lose it.
            // Done, or Escape, closes it.
            KeyDialog::Made(made) => dialog
                .overlay_closable(false)
                .child(made_key(&made, cx))
                .footer(
                    DialogFooter::new().child(
                        MainButton::new("done-key")
                            .label(t("done"))
                            .on_click(send(Input::CloseKey)),
                    ),
                ),
        }
    }
}

/// The key just made: its name, then the address and the key, each with
/// Copy, and that it is shown only now.
fn made_key(key: &NewKey, cx: &App) -> impl IntoElement + use<> {
    let value = |id: &'static str, label: SharedString, value: &str| {
        v_flex()
            .gap_1()
            .child(div().font_weight(FontWeight::MEDIUM).child(label))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(code_line(value.to_string().into(), cx))
                    .child(
                        Clipboard::new(id)
                            .value(value.to_string())
                            .tooltip(t("copy")),
                    ),
            )
    };
    v_flex()
        .gap_3()
        .text_sm()
        .child(
            h_flex()
                .gap_2()
                .child(div().font_weight(FontWeight::MEDIUM).child(t("name")))
                .child(key.name.clone()),
        )
        .child(value("copy-address", t("address"), &key.address))
        .child(value("copy-key", t("key"), &key.key))
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(t("key-shown-only-now")),
        )
}

/// One open session: its name, else its folder's last part, the folder it
/// works in, the older plugin it still runs, `old`, and its `chip`: Talking
/// to, which takes the list's selected fill, Speaking or Muted. `wide`, the
/// chip sits on the right, then when it was last used; else under its name.
fn session_row(
    session: &AssistantSession,
    chip: Option<SessionChip>,
    old: Option<&str>,
    home: Option<&std::path::Path>,
    wide: bool,
    cx: &App,
) -> gpui_kit::Div {
    let theme = cx.theme();
    let name: SharedString =
        page::session_name(session).map_or_else(|| t("session-unnamed"), Into::into);
    let mut about = Vec::new();
    if let Some(folder) = &session.folder {
        about.push(shown_folder(folder, home));
    }
    if session.agents > 0 {
        about.push(t_with("session-agents", &[("count", &session.agents.to_string())]).to_string());
    }
    let talking = chip == Some(SessionChip::TalkingTo);
    let chip = chip.map(|chip| {
        h_flex()
            .when(!wide, gpui_kit::Styled::pt_1p5)
            .child(session_chip(chip))
    });
    let (beside, under) = if wide { (chip, None) } else { (None, chip) };
    let ago = page::used_ago_now(session.last_used_at.as_deref()).map(|ago| match ago {
        Ago::Now => t("used-now"),
        Ago::Minutes(minutes) => t_with("used-minutes-ago", &[("minutes", &minutes.to_string())]),
        Ago::Hours(hours) => t_with("used-hours-ago", &[("hours", &hours.to_string())]),
    });
    h_flex()
        .w_full()
        .gap_3()
        .items_center()
        .px_3()
        .py_2()
        .when(talking, |row| row.bg(theme.list_active))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().child(name))
                .when(!about.is_empty() || old.is_some(), |text| {
                    text.child(
                        h_flex()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(div().truncate().child(about.join(" · ")))
                            .when_some(old, |line, version| {
                                let dot = if about.is_empty() { "" } else { " · " };
                                line.child(dot).child(
                                    div().flex_shrink_0().text_color(theme.foreground).child(
                                        t_with("session-runs-plugin", &[("version", version)]),
                                    ),
                                )
                            }),
                    )
                })
                .children(under),
        )
        .children(beside)
        .when_some(ago.filter(|_| wide), |row, ago| {
            row.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(ago),
            )
        })
}

/// The chip "Muted", for a session or an assistant that does not speak
/// aloud.
fn muted_chip() -> Chip {
    Chip::new(Lucide::VolumeX, t("session-muted"))
}

/// A session's chip, in words.
fn session_chip(chip: SessionChip) -> Chip {
    match chip {
        SessionChip::TalkingTo => Chip::new(IconName::Mic, t("session-talking-to")),
        SessionChip::Speaking => Chip::new(Lucide::Volume2, t("session-speaking")),
        SessionChip::Muted => muted_chip(),
    }
}

/// The tile an assistant's name sits beside.
fn tile(cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    div()
        .flex_shrink_0()
        .size(px(32.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme.radius)
        .bg(theme.muted)
        .text_color(theme.muted_foreground)
        .child(gpui_kit::component::Icon::new(IconName::Bot).small())
}

/// What the line under an assistant's name says of its plugin.
fn plugin_words(line: &PluginLine) -> SharedString {
    match line {
        PluginLine::Version(version) => t_with("assistant-plugin-version", &[("version", version)]),
        PluginLine::Ready {
            installed: Some(installed),
            shipped,
        } => t_with(
            "assistant-plugin-ready",
            &[("installed", installed), ("shipped", shipped)],
        ),
        PluginLine::Ready {
            installed: None,
            shipped,
        } => t_with("assistant-plugin-ready-unknown", &[("shipped", shipped)]),
        PluginLine::Updating {
            installed: Some(installed),
            shipped,
        } => t_with(
            "assistant-plugin-updating",
            &[("installed", installed), ("shipped", shipped)],
        ),
        PluginLine::Updating {
            installed: None,
            shipped,
        } => t_with("assistant-plugin-updating-unknown", &[("shipped", shipped)]),
        PluginLine::FromFolder => t("assistant-plugin-from-folder"),
    }
}

/// What the assistant can do through Super Voice.
fn does(id: AssistantId) -> SharedString {
    if page::reads_every_reply(id) {
        t("assistant-reads-replies")
    } else {
        t("assistant-reads-dictated-replies")
    }
}

/// A notice, in the app's words.
fn notice_words(notice: Notice) -> SharedString {
    match notice {
        Notice::CouldNotLoad(e) => t_with("assistants-load-failed", &[("error", &e)]),
        Notice::CouldNotConnect(id, e) => t_with(
            "assistant-connect-failed",
            &[("name", id.display_name()), ("error", &e)],
        ),
        Notice::CouldNotDisconnect(id, e) => t_with(
            "assistant-disconnect-failed",
            &[("name", id.display_name()), ("error", &e)],
        ),
        Notice::CouldNotChange(id, e) => t_with(
            "assistant-change-failed",
            &[("name", id.display_name()), ("error", &e)],
        ),
        Notice::CouldNotCreateKey(e) => t_with("key-create-failed", &[("error", &e)]),
        Notice::CouldNotRemoveKey(e) => t_with("key-remove-failed", &[("error", &e)]),
    }
}

/// The dialogs' width: 460 px, or the window less 32.
fn dialog_width(window: &Window) -> gpui_kit::Pixels {
    px(DIALOG_WIDTH).min(width::window_width(window) - px(32.))
}

/// A name for an assistant's elements that stays the same in every language.
const fn assistant_key(id: AssistantId) -> &'static str {
    match id {
        AssistantId::ClaudeCode => "claude-code",
        AssistantId::Codex => "codex",
        AssistantId::OpenCode => "opencode",
        AssistantId::Antigravity => "antigravity",
    }
}

/// A name for a switch's element.
const fn flag_key(flag: Flag) -> &'static str {
    match flag {
        Flag::ShowTalk => "show-talk",
        Flag::AutosendDictatedPrompts => "autosend",
        Flag::AnnounceWhenNeeded => "announce",
        Flag::ConversationContext => "context",
    }
}

#[cfg(test)]
mod tests {
    /// The daemon's list with `connected` connected, and no other assistant.
    #[cfg(target_os = "linux")]
    fn list_of(connected: &[super::AssistantId]) -> super::AssistantList {
        use super::*;

        let assistant = |id: &AssistantId| Assistant {
            id: *id,
            state: AssistantState::Connected,
            announce_when_needed: true,
            conversation_context: true,
            show_talk: true,
            autosend_dictated_prompts: false,
            speaks_aloud: true,
            sessions: Vec::new(),
            plugin: None,
        };
        AssistantList {
            assistants: connected.iter().map(assistant).collect(),
            custom_keys: Vec::new(),
            address: String::new(),
            focus: None,
            muted: false,
        }
    }

    /// Made-up state for the window's tests, which never reach the daemon.
    #[cfg(target_os = "linux")]
    impl crate::pages::PageHandle {
        /// The Assistants page, once the daemon lists `connected` as the
        /// assistants connected: each has a page of its own. One that is
        /// open and no longer listed closes. No timings are read for them.
        pub fn list_assistants(&self, connected: &[super::AssistantId], cx: &mut gpui_kit::App) {
            use super::*;

            self.page::<AssistantsPage>().update(cx, |page, cx| {
                page::update(&mut page.state, Input::Loaded(Ok(list_of(connected))));
                cx.notify();
            });
        }
    }

    /// The sidebar's rows for the assistants open their pages, and
    /// Assistants' own shows the list again, whichever was open. On a daemon
    /// that is down, so that nothing here asks one for anything.
    #[cfg(target_os = "linux")]
    #[gpui_kit::test]
    fn the_sidebar_opens_an_assistant_and_goes_back_to_the_list(cx: &mut gpui_kit::TestAppContext) {
        use super_voice_app_core::pages::setup::{Pane, SetupState};
        use super_voice_app_core::state::connection::DaemonStatus;

        use super::*;
        use crate::connection::Connection;
        use crate::readiness::Readiness;
        use crate::setup::Setup;
        use crate::shared::Navigator;

        cx.update(gpui_kit::init);
        let opened = cx.update(|cx| {
            let down = DaemonStatus::Error("down".into());
            let shared = Shared {
                connection: cx.new(|_| Connection::fixed(down)),
                readiness: cx.new(|_| Readiness::new()),
                setup: cx.new(|_| Setup::fixed(SetupState::new(Pane::DeviceControl))),
                nav: Navigator(WeakEntity::new_invalid()),
            };
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| AssistantsPage::new(Page::Assistants, &shared, window, cx))
            })
        });
        let (window, page) = cx
            .foreground_executor
            .block_test(opened)
            .expect("the window opens");
        let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
        cx.update(|window, cx| {
            page.update(cx, |page, cx| {
                page.state.list = Some(list_of(&[AssistantId::ClaudeCode, AssistantId::Codex]));
                let open = |page: &AssistantsPage, cx: &App| -> Vec<(&'static str, bool)> {
                    page.sub_pages(cx)
                        .iter()
                        .map(|own| (own.id, own.open))
                        .collect()
                };
                page.open_sub_page(Some("codex"), window, cx);
                assert_eq!(open(page, cx), [("claude-code", false), ("codex", true)]);
                page.open_sub_page(Some("claude-code"), window, cx);
                assert_eq!(open(page, cx), [("claude-code", true), ("codex", false)]);
                page.open_sub_page(None, window, cx);
                assert_eq!(open(page, cx), [("claude-code", false), ("codex", false)]);
            });
        });
    }

    /// Every word the page shows is in the English catalog: a missing key
    /// would show as the key itself.
    #[test]
    fn every_word_is_in_the_catalog() {
        for key in [
            "address",
            "announce-when-needed",
            "announce-when-needed-description",
            "another-assistant",
            "any-mcp-assistant",
            "any-mcp-assistant-description",
            "app-title",
            "assistant-answers-in",
            "assistant-can-listen",
            "assistant-can-speak",
            "assistant-change-failed",
            "assistant-connect-failed",
            "assistant-connected",
            "assistant-disconnect-failed",
            "assistant-loads-plugin-itself",
            "assistant-not-found",
            "assistant-plugin-from-folder",
            "assistant-plugin-ready",
            "assistant-plugin-ready-unknown",
            "assistant-plugin-updated",
            "assistant-plugin-updating",
            "assistant-plugin-updating-unknown",
            "assistant-plugin-version",
            "assistant-reads-dictated-replies",
            "assistant-reads-replies",
            "assistant-replies-start-in",
            "assistant-reload-sessions",
            "assistant-reload-sessions-unknown",
            "assistant-restart-after-update",
            "assistant-restart-to-use",
            "assistant-session-speaking-now",
            "assistant-sessions-speaking",
            "assistant-talking-to-session",
            "assistant-update-failed",
            "assistant-update-failed-description",
            "assistant-will-be-able-to",
            "assistants",
            "assistants-intro",
            "assistants-intro-caption",
            "assistants-load-failed",
            "autosend-dictated-prompts",
            "autosend-dictated-prompts-description",
            "back-to",
            "behavior",
            "cancel",
            "connect",
            "connect-assistant-question",
            "connect-codex-caption",
            "connect-ellipsis",
            "connect-plugin-caption",
            "connecting-assistant",
            "copy",
            "copy-reload-plugins",
            "create",
            "create-key",
            "create-key-ellipsis",
            "creating-key",
            "disconnect",
            "disconnect-assistant-description",
            "disconnect-assistant-question",
            "disconnect-ellipsis",
            "done",
            "exchange-asked-you",
            "exchange-heard-nothing",
            "exchange-listened",
            "exchange-reply-alone",
            "exchange-status",
            "exchange-spoken-prompt",
            "exchange-typed-prompt",
            "hide-details",
            "key",
            "key-create-failed",
            "key-for-another-assistant",
            "key-name-caption",
            "key-remove-failed",
            "key-shown-only-now",
            "name",
            "on-this-computer",
            "open-assistant",
            "remove",
            "remove-ellipsis",
            "remove-key-description",
            "remove-key-question",
            "seconds-figure",
            "session-agents",
            "session-muted",
            "session-runs-plugin",
            "session-speaking",
            "session-talking-to",
            "session-unnamed",
            "sessions",
            "sessions-caption",
            "sessions-old-copy-by-itself",
            "sessions-old-copy-reload",
            "sessions-old-copy-restart",
            "sessions-open",
            "show-details",
            "show-talk-above-prompt",
            "show-talk-above-prompt-description",
            "speech-to-text-models",
            "text-to-speech-models",
            "timings",
            "timings-all-sessions",
            "timings-chart-caption",
            "timings-chart-newest",
            "timings-chart-older",
            "timings-empty-body",
            "timings-empty-title",
            "timings-idle",
            "timings-idle-at-start",
            "timings-idle-count",
            "timings-idle-tooltip",
            "timings-ended-session",
            "timings-ended-sessions",
            "timings-footnote",
            "timings-models-footnote",
            "timings-not-loaded-tooltip",
            "timings-recent",
            "timings-recent-footnote",
            "timings-session",
            "timings-slow",
            "timings-slow-figure",
            "timings-speech-starts",
            "timings-starts",
            "timings-times",
            "timings-typical",
            "timings-wait",
            "timings-when-idle",
            "timings-waits",
            "timings-what",
            "timings-when",
            "today-at",
            "try-again",
            "update",
            "update-assistant-plugin",
            "update-available",
            "updating-plugin",
            "use-conversation-as-context",
            "use-conversation-as-context-description",
            "used-hours-ago",
            "used-minutes-ago",
            "used-now",
            "wait-answer",
            "wait-answer-description",
            "wait-status",
            "wait-status-starts",
            "wait-status-starts-description",
            "wait-question-starts",
            "wait-question-starts-description",
            "wait-reply-starts",
            "wait-reply-starts-description",
            "wait-transcript",
            "wait-transcript-description",
            "yesterday-at",
        ] {
            assert!(
                super_voice_app_core::i18n::LANGUAGE_LOADER.has(key),
                "no message {key}"
            );
        }
    }
}

/// An element's id from two names: `remove-dictate`.
fn element_id(prefix: &str, name: &str) -> gpui_kit::ElementId {
    gpui_kit::ElementId::Name(element_name(prefix, name).into())
}

/// An element's name from two names: `remove-dictate`.
fn element_name(prefix: &str, name: &str) -> String {
    format!("{prefix}-{name}")
}
