// SPDX-License-Identifier: GPL-3.0-only
//! The window: its title bar, the pages (a sidebar of them, a rail of icons
//! or a drawer, by the window's width), the page shown, and a status bar.
//!
//! The shell owns what the pages share: the connection, each feature's
//! readiness, the daemon's events, which it hands to every page; the command
//! palette (Ctrl+K, Cmd+K on macOS); and the history of the places it showed
//! ([`history`]), which Back and Forward move through: the mouse's two side
//! buttons, Alt+Left and Alt+Right, and Cmd+[ and Cmd+] too on macOS.
//! While the daemon is down, the Connection page takes the place of the
//! pages that need it.

mod connection_page;
mod history;
#[cfg(target_os = "linux")]
mod linux_title_bar;
mod palette;
mod sidebar;
mod status_bar;
#[cfg(all(test, target_os = "linux"))]
mod tests;
mod title_bar;

use std::time::Instant;

use gpui_kit::component::{ActiveTheme as _, Placement, Theme, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, Entity, FocusHandle, Global,
    InteractiveElement as _, IntoElement, KeyBinding, MouseButton, NavigationDirection,
    ParentElement as _, Render, Styled as _, Subscription, WeakEntity, Window, actions, div, px,
};
use super_voice_app_core::events::Event;
use super_voice_app_core::pages::connection::Input as ConnectionInput;
use super_voice_app_core::pages::readiness::Input as ReadinessInput;
use super_voice_app_core::pages::setup::{self, Input as SetupInput};

use crate::connection::{Connection, ConnectionEvent};
use crate::daemon_events::{DaemonEvent, DaemonEvents, MemoryEvents};
use crate::pages::{self, Page, PageHandle};
use crate::readiness::Readiness;
use crate::setup::Setup;
use crate::shared::{Navigator, Shared};
use crate::ui::width::{self, WindowSize};

actions!(
    super_voice,
    [
        /// Open the command palette.
        OpenPalette,
        /// Close a detail shown alone, back to its list. With none to
        /// close, go to the place the window showed before this one.
        Back,
        /// Go to the place Back left.
        Forward,
        /// Record a new note, from anywhere in the window.
        NewNote,
    ]
);

/// The palette's keys: Cmd+K on macOS, Ctrl+K elsewhere.
pub const PALETTE_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-k"
} else {
    "ctrl-k"
};

/// A new note's keys: Cmd+R on macOS, Ctrl+R elsewhere.
pub const NEW_NOTE_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-r"
} else {
    "ctrl-r"
};

/// The shell's keys: Ctrl+K (Cmd+K on macOS) for the palette, Ctrl+R
/// (Cmd+R) for a new note, Alt+Left for back and Alt+Right for forward, and
/// Cmd+[ and Cmd+] too on macOS, as its apps go back and forward.
///
/// Back's keys and Forward's are bound in the shell's own context, not
/// everywhere: GPUI ranks a binding with no context as deep as the focus
/// goes, so it would beat a text field's own use of the same keys (a word
/// left or right, outdent or indent).
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(PALETTE_KEYS, OpenPalette, None),
        KeyBinding::new(NEW_NOTE_KEYS, NewNote, None),
        KeyBinding::new("alt-left", Back, Some(SHELL_CONTEXT)),
        KeyBinding::new("alt-right", Forward, Some(SHELL_CONTEXT)),
    ]);
    if cfg!(target_os = "macos") {
        cx.bind_keys([
            KeyBinding::new("cmd-[", Back, Some(SHELL_CONTEXT)),
            KeyBinding::new("cmd-]", Forward, Some(SHELL_CONTEXT)),
        ]);
    }
}

/// The shell's key context.
pub const SHELL_CONTEXT: &str = "Shell";

/// The kit's text fields' key context.
const TEXT_FIELD_CONTEXT: &str = "Input";

/// The message keys the shell shows besides the pages' and headings' names.
#[cfg(test)]
pub const KEYS: &[&str] = &[
    "app-title",
    "daemon-connected",
    "daemon-connecting",
    "daemon-not-answering",
    "daemon-access-refused",
    "go-to-or-run",
    "palette-commands",
    "palette-go-to",
    "palette-nothing-matches",
    "palette-to-move",
    "palette-to-run",
    "palette-load-model",
    "unload-all-models",
    "new-note",
    "back-to",
    "transcription",
    "synthesis",
    "show-pages",
    "hide-pages",
    "window-minimize",
    "window-maximize",
    "window-restore",
    "window-close",
    "status-access-refused",
    "status-daemon-not-running",
    "connection-refused-title",
    "connection-refused-body",
    "connection-restart-the-daemon",
    "connection-ask-again",
    "connection-not-running-title",
    "connection-status-not-running",
    "connection-status-no-answer",
    "connection-not-running-body",
    "connection-start-the-daemon",
    "connection-try-now",
    "connection-switched-off-title",
    "connection-not-registered-title",
    "super-voice-s-background-service-is-switched",
    "super-voice-s-background-service-is-not",
    "open-login-items",
    "register",
    "retry",
    "retry-authorization",
    "status",
    "socket",
    "pipe",
    "copy",
    "copy-command",
    "finish-setup",
    "typing-failed-title",
    "typing-failed-body",
    "typing-failed-not-copied",
    "allow-typing",
];

/// How long the window waits, asked to close, for the pages finishing their
/// work ([`crate::pages::PageView::closing`]) before it closes anyway.
const CLOSE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// An event stream subscribed this long after the pages were told the
/// daemon answers is a new subscription, not the first one.
const RESUBSCRIBED_AFTER: std::time::Duration = std::time::Duration::from_secs(3);

/// How far apart the pages left behind when the daemon answers read, one at
/// a time: all of them within a few seconds, so the palette offers every
/// page's commands, with none of the burst the daemon refuses (600 requests
/// a minute for one client; a Models page alone makes a dozen).
const CATCH_UP_EVERY: std::time::Duration = std::time::Duration::from_millis(400);

/// What the toast for a dictation that went to the clipboard is keyed on:
/// a new one replaces the one before.
struct TypingFailedToast;

/// The window was asked to close, and waits for these pages to finish.
struct Closing {
    waiting: Vec<Page>,
    /// Closes the window after [`CLOSE_WAIT`] whatever the pages say.
    _give_up: gpui_kit::Task<()>,
}

/// The services the window runs on: whether the daemon answers, how ready
/// each feature is, and the daemon's events.
pub struct Services {
    pub connection: Entity<Connection>,
    pub readiness: Entity<Readiness>,
    pub events: Entity<DaemonEvents>,
    pub setup: Entity<Setup>,
}

/// The open window, for what reaches it from outside its elements: the menu
/// bar on macOS ([`crate::menus`]).
struct Current {
    shell: WeakEntity<Shell>,
    window: AnyWindowHandle,
}

impl Global for Current {}

/// Run `f` on the open window's shell: `false` when no window is open.
pub fn with_current(
    cx: &mut App,
    f: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>),
) -> bool {
    let Some((shell, window)) = cx
        .try_global::<Current>()
        .map(|current| (current.shell.clone(), current.window))
    else {
        return false;
    };
    window
        .update(cx, |_, window, cx| {
            shell.update(cx, |shell, cx| f(shell, window, cx))
        })
        .is_ok_and(|updated| updated.is_ok())
}

/// The window's content.
pub struct Shell {
    /// The page picked. While the daemon is down and it needs the daemon,
    /// the Connection page shows in its place.
    page: Page,
    /// Every page, built when the window opens.
    pages: Vec<(Page, PageHandle)>,
    /// The places the window showed, which Back and Forward move through.
    history: history::History<sidebar::Row>,
    shared: Shared,
    events: Entity<DaemonEvents>,
    /// What each loaded backend uses, read while a Models page is shown.
    memory: Entity<MemoryEvents>,
    palette: palette::Palette,
    /// The drawer is open (narrow windows).
    drawer_open: bool,
    /// The keyboard's place in the sidebar, the rail or the drawer.
    nav_keys: sidebar::NavKeys,
    /// The window was asked to close and waits for pages to finish.
    closing: Option<Closing>,
    /// When the pages were last told the daemon answers.
    reached_at: Option<Instant>,
    /// Reads the pages left behind, one at a time.
    catch_up: Option<gpui_kit::Task<()>>,
    /// Asks the daemon every 2 s whether it may record and type, while it
    /// may not do either and the fix is on screen.
    permission_check: Option<gpui_kit::Task<()>>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    /// The window, showing `page`. With `follow_system`, light or dark
    /// follows the system's appearance as it changes.
    pub fn new(
        page: Page,
        services: Services,
        follow_system: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let Services {
            connection,
            readiness,
            events,
            setup,
        } = services;
        cx.set_global(crate::connection::Current(connection.clone()));
        let current = Current {
            shell: cx.weak_entity(),
            window: window.window_handle(),
        };
        cx.set_global(current);
        let shared = Shared {
            connection: connection.clone(),
            readiness: readiness.clone(),
            setup: setup.clone(),
            nav: Navigator(cx.weak_entity()),
        };
        let memory = cx.new(|_| MemoryEvents::default());
        let pages: Vec<(Page, PageHandle)> = Page::ALL
            .into_iter()
            .map(|page| (page, pages::build(page, &shared, window, cx)))
            .collect();

        let mut subscriptions = vec![
            cx.observe(&connection, |_, _, cx| cx.notify()),
            cx.observe_in(&readiness, window, |shell, _, window, cx| {
                shell.permissions_changed(window, cx);
                cx.notify();
            }),
            cx.observe(&setup, |_, _, cx| cx.notify()),
            // Back in front, maybe from System Settings: read again whether
            // macOS shows notifications, and whether the daemon may type.
            cx.observe_window_activation(window, |shell, window, cx| {
                if window.is_window_active() {
                    shell.window_active(cx);
                }
            }),
            cx.subscribe_in(&connection, window, Self::on_connection),
            cx.subscribe_in(&events, window, Self::on_daemon_event),
            cx.subscribe_in(
                &memory,
                window,
                |shell, _, DaemonEvent(event), window, cx| {
                    shell.tell_pages(event, window, cx);
                },
            ),
        ];
        subscriptions.extend(pages.iter().map(|(_, handle)| handle.observe_by(cx)));
        if follow_system {
            crate::theme::follow_system(window, cx);
            subscriptions.push(cx.observe_window_appearance(window, |_, window, cx| {
                crate::theme::follow_system(window, cx);
            }));
        }
        // The desktop's close (Alt+F4, the traffic light) asks the pages
        // first, as the title bar's close button does.
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |shell, cx| shell.close(window, cx))
                .unwrap_or(true)
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            page,
            pages,
            history: history::History::new(),
            shared,
            events,
            memory,
            palette: palette::Palette::new(window, cx),
            drawer_open: false,
            nav_keys: sidebar::NavKeys::new(cx),
            closing: None,
            reached_at: None,
            catch_up: None,
            permission_check: None,
            focus,
            _subscriptions: subscriptions,
        }
    }

    /// Show `page`: the page itself, not one of its own that it left open.
    pub fn go(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.show(page, window, cx);
        self.handle(page).clone().open_sub_page(None, window, cx);
    }

    /// Show `page`'s own page `id`, listed under it in the sidebar.
    pub fn go_to_sub_page(
        &mut self,
        page: Page,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show(page, window, cx);
        self.handle(page)
            .clone()
            .open_sub_page(Some(id), window, cx);
        log::debug!("opened {id} on page {}", page.slug());
    }

    /// Bring `page` to the window as it was left.
    fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        if self.drawer_open {
            self.drawer_open = false;
            window.close_sheet(cx);
        }
        // Only while the daemon answers: a page that doesn't need it opens
        // while it is down, and reads when it is back.
        if !self.shared.connection.read(cx).is_down() {
            if self.handle(page).is_stale() {
                log::debug!("caught up page {}, shown before its turn", page.slug());
            }
            self.handle(page).reach_if_stale(window, cx);
        }
        self.handle(page).shown(window, cx);
        log::debug!("showed page {}", page.slug());
        self.check_permissions_while_shown(cx);
        self.measure_while_shown(cx);
        cx.notify();
    }

    /// The readiness changed: tell the setup whether the daemon may record
    /// and type, open Finish setup if this is the first launch and it may
    /// not do either, and ask again every 2 s while the fix is on screen.
    fn permissions_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let readiness = self.shared.readiness.read(cx);
        let can_type = readiness.can_type();
        let can_record = readiness.can_record();
        let blocked = readiness.setup_needed();
        let opens = self.shared.setup.update(cx, |setup, cx| {
            setup.send(SetupInput::Recording { can_record }, cx);
            setup.send(SetupInput::Typing { can_type }, cx);
            let first = setup.first_launch();
            setup::opens_on_setup(&mut setup.state, first, blocked)
        });
        if opens {
            self.go(Page::FinishSetup, window, cx);
        }
        self.check_permissions_while_shown(cx);
    }

    /// The window came to the front: read again what the user may have
    /// switched on in System Settings meanwhile.
    fn window_active(&mut self, cx: &mut Context<Self>) {
        self.shared
            .setup
            .update(cx, |setup, cx| setup.send(SetupInput::WindowActive, cx));
        if self.shared.readiness.read(cx).setup_needed() {
            self.shared
                .readiness
                .update(cx, crate::readiness::Readiness::check_permissions);
        }
    }

    /// Whether Finish setup is in the sidebar: while the daemon may not
    /// record or type, while macOS shows none of the notifications the user
    /// asked for, and while it is shown.
    pub fn setup_row_shown(&self, cx: &App) -> bool {
        setup::setup_row_shown(
            self.shared.readiness.read(cx).setup_needed(),
            setup::notifications_wanted(&self.shared.setup.read(cx).state),
            self.page_shown(cx) == Some(Page::FinishSetup),
        )
    }

    /// Ask the daemon every 2 s whether it may record and type, while it
    /// may not do either and the Models cards or Finish setup are shown;
    /// stop otherwise.
    fn check_permissions_while_shown(&mut self, cx: &mut Context<Self>) {
        let fix_shown = matches!(
            self.page_shown(cx),
            Some(Page::SttModels | Page::FinishSetup)
        );
        let blocked = self.shared.readiness.read(cx).setup_needed();
        if !setup::checks_permissions(blocked, fix_shown) {
            self.permission_check = None;
            return;
        }
        if self.permission_check.is_some() {
            return;
        }
        let readiness = self.shared.readiness.downgrade();
        self.permission_check = Some(cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor().timer(setup::CHECK_EVERY).await;
                if readiness.update(cx, Readiness::check_permissions).is_err() {
                    return;
                }
            }
        }));
    }

    /// Have the daemon measure what each backend uses while a Models page is
    /// shown, and only then. Not before the daemon answered.
    fn measure_while_shown(&mut self, cx: &mut Context<Self>) {
        let shown = self.page_shown(cx).and_then(Page::feature).is_some()
            && self.events.read(cx).is_running();
        self.memory
            .update(cx, |memory, cx| memory.read_while(shown, cx));
    }

    /// The daemon answers, first or again: the page shown and the pages the
    /// sidebar marks read now, the others one at a time after them, or when
    /// they are shown if that comes first.
    fn reach_pages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reached_at = Some(Instant::now());
        let mut now = Vec::new();
        for (page, handle) in &self.pages {
            if *page == self.page || page.reads_while_hidden() {
                now.push(page.slug());
                handle.reached(window, cx);
            } else {
                handle.mark_stale();
            }
        }
        log::debug!(
            "the daemon answered: read {}; the other {} pages catch up one at a time",
            now.join(", "),
            self.pages.len() - now.len()
        );
        self.catch_up = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(CATCH_UP_EVERY).await;
                let more = this.update_in(cx, |shell, window, cx| {
                    // Down again: what is left reads when it is back.
                    if shell.shared.connection.read(cx).is_down() {
                        return false;
                    }
                    let next = pages::next_to_catch_up(
                        shell
                            .pages
                            .iter()
                            .map(|(page, handle)| (*page, handle.is_stale())),
                    );
                    let Some(page) = next else {
                        log::debug!("every page caught up");
                        return false;
                    };
                    log::debug!("caught up page {}", page.slug());
                    shell.handle(page).clone().reached(window, cx);
                    true
                });
                if !matches!(more, Ok(true)) {
                    return;
                }
            }
        }));
    }

    /// The window is asked to close: `true` when it may close now. A page
    /// with work in flight (a take recording) holds it until it says it has
    /// finished, or [`CLOSE_WAIT`] is up; meanwhile it is shown, and a second
    /// ask changes nothing.
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.closing.is_some() {
            return false;
        }
        let waiting: Vec<Page> = self
            .pages
            .clone()
            .into_iter()
            .filter(|(_, handle)| handle.closing(window, cx))
            .map(|(page, _)| page)
            .collect();
        let Some(&first) = waiting.first() else {
            return true;
        };
        self.go(first, window, cx);
        let give_up = cx.spawn_in(window, async move |_, cx| {
            cx.background_executor().timer(CLOSE_WAIT).await;
            log::warn!("Closing before every page finished its work");
            _ = cx.update(|window, _| window.remove_window());
        });
        self.closing = Some(Closing {
            waiting,
            _give_up: give_up,
        });
        false
    }

    /// Close the window as its close button does: at once, or once the pages
    /// holding it ([`Self::close`]) have finished.
    pub fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close(window, cx) {
            window.remove_window();
        }
    }

    /// `page` finished the work it held the window open for: close it once
    /// no page waits.
    pub fn finished_closing(&mut self, page: Page, window: &mut Window, _: &mut Context<Self>) {
        let Some(closing) = self.closing.as_mut() else {
            return;
        };
        closing.waiting.retain(|waiting| *waiting != page);
        if closing.waiting.is_empty() {
            window.remove_window();
        }
    }

    fn handle(&self, page: Page) -> &PageHandle {
        &self
            .pages
            .iter()
            .find(|(p, _)| *p == page)
            .expect("every page is built")
            .1
    }

    /// Whether the Connection page shows in place of the page picked.
    fn shows_connection(&self, cx: &App) -> bool {
        self.page.needs_daemon() && self.shared.connection.read(cx).is_down()
    }

    /// The page the window shows, `None` while the Connection page does.
    fn page_shown(&self, cx: &App) -> Option<Page> {
        (!self.shows_connection(cx)).then_some(self.page)
    }

    /// The place the window shows: the page picked, or the page of its own
    /// that it has open. The same while the Connection page shows in its
    /// place.
    fn place(&self, cx: &App) -> sidebar::Row {
        let own = self.handle(self.page).sub_pages(cx);
        match own.iter().find(|own| own.open) {
            Some(open) => sidebar::Row::sub(self.page, open.id),
            None => sidebar::Row::page(self.page),
        }
    }

    /// Whether `place` can still be shown: Finish setup only while it is in
    /// the sidebar, a page's own page only while the page lists it (an
    /// assistant, while it is connected), and every other page always.
    fn place_exists(&self, place: sidebar::Row, cx: &App) -> bool {
        match place.sub {
            Some(id) => {
                let own = self.handle(place.page).sub_pages(cx);
                own.iter().any(|own| own.id == id)
            }
            None => place.page != Page::FinishSetup || self.setup_row_shown(cx),
        }
    }

    fn on_connection(
        &mut self,
        _: &Entity<Connection>,
        event: &ConnectionEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ConnectionEvent::Reached => {
                self.events.update(cx, DaemonEvents::start);
                self.shared
                    .setup
                    .update(cx, |setup, cx| setup.send(SetupInput::Reached, cx));
                self.shared.readiness.update(cx, |readiness, cx| {
                    readiness.send(ReadinessInput::Reached, cx);
                });
                self.reach_pages(window, cx);
            }
            ConnectionEvent::Lost => {
                self.shared
                    .readiness
                    .update(cx, |readiness, cx| readiness.send(ReadinessInput::Lost, cx));
                // The Connection page says the daemon can't be reached; a
                // page's toast saying it again goes.
                crate::ui::toast::drop_unreachable(window, cx);
            }
            ConnectionEvent::Resubscribe => self.events.update(cx, DaemonEvents::restart),
        }
        self.measure_while_shown(cx);
    }

    fn on_daemon_event(
        &mut self,
        _: &Entity<DaemonEvents>,
        DaemonEvent(event): &DaemonEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The event stream subscribed again while the daemon still
        // answered (it restarted between two pings): what the pages show
        // may have changed, and their events were missed. Its first
        // subscription, just after the daemon answered, is not news.
        if matches!(event, Event::Connected)
            && !self.shared.connection.read(cx).is_down()
            && self
                .reached_at
                .is_none_or(|at| at.elapsed() > RESUBSCRIBED_AFTER)
        {
            self.reach_pages(window, cx);
        }
        let connection = match event {
            Event::Connected => Some(ConnectionInput::Reached),
            Event::Blocked(reason) => Some(ConnectionInput::Refused(reason.clone())),
            Event::Disconnected => Some(ConnectionInput::StreamDropped),
            _ => None,
        };
        if let Some(input) = connection {
            self.shared
                .connection
                .update(cx, |connection, cx| connection.send(input, cx));
        }
        if let Event::Status(status) = event {
            let status = status.clone();
            self.shared.readiness.update(cx, |readiness, cx| {
                readiness.send(ReadinessInput::Heard(status), cx);
            });
        }
        if let Some(name) = super_voice_app_core::events::setting_changed(event) {
            let input = SetupInput::SettingChanged(name.to_string());
            self.shared
                .setup
                .update(cx, |setup, cx| setup.send(input, cx));
        }
        if let Event::TypingFailed(failed) = event {
            self.typing_failed(failed, window, cx);
        }
        // Live again, maybe from a newer daemon that can measure.
        if matches!(event, Event::Connected) {
            self.measure_while_shown(cx);
        }
        self.tell_pages(event, window, cx);
    }

    /// Hand `event` to every page.
    fn tell_pages(&self, event: &Event, window: &mut Window, cx: &mut Context<Self>) {
        for (_, handle) in &self.pages {
            handle.heard(event, window, cx);
        }
    }

    /// A dictation could not be typed: say so in a toast, unless Failure
    /// notices are switched off, with Allow typing when the permission is
    /// what stopped it.
    fn typing_failed(
        &mut self,
        failed: &super_voice_app_core::events::TypingFailed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let method = self.shared.setup.read(cx).state.notification_method;
        let Some(toast) = setup::toast(failed, method) else {
            return;
        };
        let nav = self.shared.nav.clone();
        crate::ui::toast::show::<TypingFailedToast>(
            window,
            cx,
            crate::ui::toast::typing_failed(&toast, move |window, cx| {
                nav.go_and_run(Page::SttModels, pages::ALLOW_TYPING.into(), window, cx);
            }),
        );
    }

    fn on_open_palette(&mut self, _: &OpenPalette, window: &mut Window, cx: &mut Context<Self>) {
        self.open_palette(window, cx);
    }

    /// Open the command palette.
    pub fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.drawer_open {
            self.drawer_open = false;
            window.close_sheet(cx);
        }
        // Finish setup is offered only while it is in the sidebar.
        let row = self.setup_row_shown(cx);
        let pages: Vec<(Page, PageHandle)> = self
            .pages
            .iter()
            .filter(|(page, _)| row || *page != Page::FinishSetup)
            .cloned()
            .collect();
        let groups = palette::entries(&pages, cx);
        log::debug!("opened the command palette");
        self.palette.open(groups, window, cx);
    }

    /// Run what the palette's pick says: show a page, then run its command.
    fn run_pick(&mut self, pick: palette::Pick, window: &mut Window, cx: &mut Context<Self>) {
        match pick {
            palette::Pick::GoTo(page) => self.go(page, window, cx),
            palette::Pick::Run(page, id) => {
                // Out of the palette's field, which is gone: a dialog the
                // command opens gives the focus back to the window, not to it.
                self.focus.focus(window, cx);
                self.go_and_run(page, &id, window, cx);
            }
        }
    }

    /// Show `page` as it was left, then run its command `id`, as a palette
    /// pick does.
    pub fn go_and_run(
        &mut self,
        page: Page,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show(page, window, cx);
        self.handle(page).clone().run(id, window, cx);
        log::debug!("ran command {id} on page {}", page.slug());
    }

    /// Ctrl+R (Cmd+R): record a new note, on the Notes page.
    fn on_new_note(&mut self, _: &NewNote, window: &mut Window, cx: &mut Context<Self>) {
        self.go_and_run(Page::Notes, pages::NEW_NOTE, window, cx);
    }

    /// Back's keys.
    fn on_back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if !Self::in_text_field(window) {
            self.go_back(window, cx);
        }
    }

    /// Forward's keys.
    fn on_forward(&mut self, _: &Forward, window: &mut Window, cx: &mut Context<Self>) {
        if !Self::in_text_field(window) {
            self.go_forward(window, cx);
        }
    }

    /// Whether the keyboard is in a text field. Back's keys and Forward's
    /// do nothing there: keys pressed while typing must not take the field
    /// away, even where it has no use for them (Alt+Left on Linux). The
    /// mouse's buttons work all the same.
    fn in_text_field(window: &Window) -> bool {
        window
            .context_stack()
            .iter()
            .any(|context| context.contains(TEXT_FIELD_CONTEXT))
    }

    /// Back, from its keys or the mouse's button: the page shown closes a
    /// detail it shows alone, or keeps it (see
    /// [`PageView::back`](crate::pages::PageView::back)). With none, the
    /// window goes to the place it showed before this one.
    ///
    /// A page's own page is a place, not a detail: Back leaves an
    /// assistant's page for the place before it, which is the list of
    /// assistants only if the window showed it.
    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.place(cx).sub.is_none()
            && let Some(page) = self.page_shown(cx)
            && self.handle(page).clone().back(window, cx)
        {
            return;
        }
        self.step(false, window, cx);
    }

    /// Forward, from its keys or the mouse's button: to the place Back left.
    fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step(true, window, cx);
    }

    /// Step through the history, `forward` or back, to the nearest place
    /// that can still be shown, and show it. Nothing happens when there is
    /// none.
    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        // The place shown may not be drawn yet, when the press comes right
        // after the window went there: it is the place the step leaves.
        self.history.visit(self.place(cx));
        // Out of `self` for the step, which asks the shell what exists.
        let mut history = std::mem::take(&mut self.history);
        let exists = |place: &sidebar::Row| self.place_exists(*place, cx);
        let to = if forward {
            history.forward(exists)
        } else {
            history.back(exists)
        };
        self.history = history;
        if let Some(place) = to {
            log::debug!(
                "went {} to {}",
                if forward { "forward" } else { "back" },
                place.slug()
            );
            self.go_to_row(place, window, cx);
        }
    }

    /// Open or close the drawer of pages (narrow windows).
    fn toggle_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.drawer_open {
            self.drawer_open = false;
            window.close_sheet(cx);
            cx.notify();
            return;
        }
        self.drawer_open = true;
        let shell = cx.weak_entity();
        window.open_sheet_at(Placement::Left, cx, move |sheet, _, cx| {
            let Some(this) = shell.upgrade() else {
                return sheet;
            };
            let on_close = shell.clone();
            let nav = sidebar::Nav::read(this.read(cx), false, cx);
            sheet
                .size(width::DRAWER)
                // The sidebar fills it to its edges, in its own colour.
                .px_0()
                .bg(cx.theme().sidebar)
                .title(sidebar::brand(cx))
                .on_close(move |_, _, cx| {
                    _ = on_close.update(cx, |shell, cx| {
                        shell.drawer_open = false;
                        cx.notify();
                    });
                })
                .child(sidebar::drawer(&nav, shell.clone()))
        });
        cx.notify();
    }

    /// Keep the window's overlays in step with its width: the drawer closes
    /// when the window grows out of narrow, and a toast takes a narrow
    /// window's width less 16 px a side.
    fn fit_overlays(&mut self, size: WindowSize, window: &mut Window, cx: &mut Context<Self>) {
        if size != WindowSize::Narrow && self.drawer_open {
            self.drawer_open = false;
            let weak = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                window.close_sheet(cx);
                _ = weak.update(cx, |_, cx| cx.notify());
            });
        }
        let toast = (width::window_width(window) - px(32.)).min(px(382.));
        if cx.theme().notification.width != toast {
            window.defer(cx, move |_, cx| {
                Theme::global_mut(cx).notification.width = toast;
            });
        }
    }
}

impl Shell {
    /// The sidebar had the keyboard's focus and is gone (the window went
    /// narrow, or the drawer closed): the window takes it, or its own keys
    /// would do nothing.
    fn keep_focus(&self, size: WindowSize, window: &mut Window, cx: &mut Context<Self>) {
        let listed = size != WindowSize::Narrow || self.drawer_open;
        if !listed && self.nav_keys.is_focused(window) {
            let focus = self.focus.clone();
            window.defer(cx, move |window, cx| focus.focus(window, cx));
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Through the hot-patch table, so a patch reaches everything drawn
        // from here (`just app-watch`).
        crate::hot::call(|| self.frame(window, cx))
    }
}

impl Shell {
    fn frame(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let size = WindowSize::of(window);
        self.fit_overlays(size, window, cx);
        self.keep_focus(size, window, cx);
        self.follow_sub_page(cx);
        // The history is written here, as the window draws, and before a
        // step ([`Self::step`]): whatever changed the place (a row, the
        // palette, a page opening one of its own), the window draws it
        // next. After a step back or forward the history is at this place
        // already, and nothing is written.
        self.history.visit(self.place(cx));
        let content = if self.shows_connection(cx) {
            connection_page::render(&self.shared.connection, window, cx).into_any_element()
        } else {
            self.handle(self.page).view().into_any_element()
        };
        v_flex()
            .id("shell")
            .key_context(SHELL_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_open_palette))
            .on_action(cx.listener(Self::on_back))
            .on_action(cx.listener(Self::on_forward))
            .on_action(cx.listener(Self::on_new_note))
            // The mouse's two side buttons, anywhere in the window that no
            // dialog, sheet or menu covers, whatever has the keyboard.
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|shell, _, window, cx| shell.go_back(window, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|shell, _, window, cx| shell.go_forward(window, cx)),
            )
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .children(
                title_bar::shown(size, window.is_fullscreen())
                    .then(|| title_bar::render(self, size, window.is_fullscreen(), cx)),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when(size != WindowSize::Narrow, |row| {
                        row.child(sidebar::sidebar(self, size, cx))
                    })
                    .child(
                        div()
                            .id("content")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .bg(cx.theme().background)
                            .child(content),
                    ),
            )
            .child(status_bar::render(self, size, cx))
            .into_any_element()
    }
}

/// The app's version, as the drawer and the status bar show it.
#[must_use]
pub fn version() -> gpui_kit::SharedString {
    concat!("v", env!("CARGO_PKG_VERSION")).into()
}

#[cfg(feature = "screenshot")]
impl Shell {
    /// Made-up state for `just app-shot`: each page's own, then the scenes
    /// the shell draws itself (`palette`, `drawer`, `pages-keys`,
    /// `pages-end`).
    pub fn pretend(&mut self, scenes: &[&str], window: &mut Window, cx: &mut Context<Self>) {
        for (_, handle) in &self.pages {
            handle.pretend(scenes, window, cx);
        }
        if scenes.contains(&"palette") {
            self.open_palette(window, cx);
        }
        if scenes.contains(&"drawer") && WindowSize::of(window) == WindowSize::Narrow {
            self.toggle_drawer(window, cx);
        }
        if scenes.contains(&"pages-keys") {
            self.nav_keys.focus(window, cx);
        }
        if scenes.contains(&"pages-end") {
            self.nav_keys.scroll_to_end();
        }
        // The toast for a dictation that went to the clipboard.
        let failed = |reason| super_voice_app_core::events::TypingFailed {
            reason,
            copied: true,
            text: "Call the landlord about the heater before Friday.".into(),
        };
        if scenes.contains(&"typing-failed") {
            let failed = failed(super_voice_app_core::events::TypingFailure::NotAllowed);
            self.typing_failed(&failed, window, cx);
        }
        if scenes.contains(&"typing-failed-secure") {
            let failed = failed(super_voice_app_core::events::TypingFailure::SecureInput);
            self.typing_failed(&failed, window, cx);
        }
        // Speech to text › Models, scrolled to the Typed step, as the toast's
        // Allow typing leaves it.
        if scenes.contains(&"scroll-typed") {
            self.handle(Page::SttModels)
                .clone()
                .run(pages::ALLOW_TYPING, window, cx);
        }
    }
}
