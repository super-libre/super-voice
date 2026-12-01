// SPDX-License-Identifier: GPL-3.0-only
//! Super Voice's item in the macOS menu bar: the glyph at rest, and while a
//! feature works, a live drawing of it, the microphone while speech to text
//! records, what plays while text to speech speaks, and a working animation
//! while either waits on its model.
//!
//! The item belongs to the app, made on the main thread inside GPUI's
//! `Application::run`. macOS 26 hides menu bar items that come from a
//! background agent such as the daemon, or from a helper.
//!
//! It keeps the status item's own button, with its native highlight and
//! accessibility, and draws in a view on top of it ([`view::MeterView`]).
//! What it draws is core's (`super_voice_app_core::visualizer`); this module
//! feeds it the daemon's events, and the view sizes the item.
//!
//! A click opens its menu ([`menu`]): each feature's status, the item's
//! options, Open and Quit. The menu's items act on `AppKit`'s side, so what
//! they ask for comes back here down a channel, to a task on GPUI's.

mod menu;
mod view;

use gpui_kit::{App, Entity, Global, PowerMode};
use objc2::rc::Retained;
use objc2::{AllocAnyThread as _, MainThreadMarker};
use objc2_app_kit::{NSAccessibility, NSImage, NSStatusBar, NSStatusItem, NSStatusItemBehavior};
use objc2_foundation::{NSData, NSString};
use super_voice_app_core::events::Event;
use super_voice_app_core::visualizer::frame::REST_WIDTH;
use super_voice_app_core::visualizer::settings::{self, MenuBarSettings};

use self::menu::{Action, Menu};
use self::view::MeterView;
use crate::daemon_events::{DaemonEvent, DaemonEvents};
use crate::{menus, shell, t};

/// The glyph, as a template PDF: black on clear, which the menu bar tints.
const TEMPLATE: &[u8] =
    include_bytes!("../../../../brand/icon/macos/menubar/MenuBarIconTemplate.pdf");

/// The name macOS keeps the item's place in the menu bar under, and whether
/// the user removed it.
const AUTOSAVE_NAME: &str = "org.superlibre.SuperVoice.menu-bar";

/// The menu bar item, while the app runs.
pub struct MenuBar {
    // reason: only held. The menu bar keeps its items weakly, so the item
    // lives as long as this does; the view sets its length.
    #[allow(dead_code)]
    item: Retained<NSStatusItem>,
    view: Retained<MeterView>,
    menu: Menu,
}

impl Global for MenuBar {}

impl MenuBar {
    /// The item, when the app has one. A shared borrow: everything the item
    /// changes is behind the view's and the menu's own cells, so a level
    /// event, many a second, doesn't notify the global's observers as
    /// `global_mut` would.
    pub fn global(cx: &App) -> Option<&Self> {
        cx.try_global::<Self>()
    }

    /// Draw with `settings` from now on.
    pub fn apply_settings(&self, settings: MenuBarSettings) {
        self.view.apply_settings(settings);
        self.menu.refresh();
    }

    /// Fold one of the daemon's events in. The view sets the item's length,
    /// only when it goes between rest and activity, never per frame: each
    /// change is a layout pass of the menu bar. While the menu is open, a
    /// phase event brings its status lines up to date; levels change none.
    fn heard(&self, event: &Event, low_power: bool) {
        self.view.heard(event, low_power);
        let level = matches!(
            event,
            Event::MicrophoneLevel { .. } | Event::PlaybackLevel { .. }
        );
        if !level && self.menu.is_open() {
            self.menu.refresh();
        }
    }
}

/// Put the item in the menu bar, and feed it the daemon's events from
/// `events`, which this starts reading if the window hasn't yet.
///
/// # Panics
///
/// Off the main thread. GPUI runs its app callbacks there.
pub fn install(cx: &mut App, events: &Entity<DaemonEvents>) {
    let mtm = MainThreadMarker::new().expect("the menu bar item is made on the main thread");
    let Some(template) = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(TEMPLATE))
    else {
        log::warn!("could not read the menu bar glyph; the app has no menu bar item");
        return;
    };
    template.setTemplate(true);

    let bar = NSStatusBar::systemStatusBar();
    let item = bar.statusItemWithLength(f64::from(REST_WIDTH));
    item.setAutosaveName(Some(&NSString::from_str(AUTOSAVE_NAME)));
    item.setBehavior(NSStatusItemBehavior::RemovalAllowed);
    let Some(button) = item.button(mtm) else {
        log::warn!("the menu bar item has no button; the app has no menu bar item");
        bar.removeStatusItem(&item);
        return;
    };
    button.setImage(Some(&template));
    button.setAccessibilityLabel(Some(&NSString::from_str(&t("menu-bar-label"))));

    let view = MeterView::new(mtm, &item, &button, template);
    let (actions, mut asked) = tokio::sync::mpsc::unbounded_channel();
    let menu = Menu::new(mtm, view.clone(), actions);
    item.setMenu(Some(menu.menu()));
    let menu_bar = MenuBar { item, view, menu };
    // The view starts on the defaults; the saved settings apply as any
    // change does.
    menu_bar.apply_settings(settings::load());
    cx.set_global(menu_bar);

    events.update(cx, DaemonEvents::start);
    cx.subscribe(events, |_, event: &DaemonEvent, cx| {
        let low_power = cx.power_mode() == PowerMode::LowPower;
        if let Some(menu_bar) = MenuBar::global(cx) {
            menu_bar.heard(&event.0, low_power);
        }
    })
    .detach();

    cx.spawn(async move |cx| {
        while let Some(action) = asked.recv().await {
            cx.update(|cx| act(action, cx));
        }
    })
    .detach();
}

/// Do what an item of the menu asked for.
fn act(action: Action, cx: &mut App) {
    match action {
        Action::Pick(pick) => {
            let Some(menu_bar) = MenuBar::global(cx) else {
                return;
            };
            let mut settings = menu_bar.view.settings();
            pick.apply(&mut settings);
            if let Err(e) = settings::save(&settings) {
                log::warn!(
                    "could not keep the menu bar item's settings in {}: {e}",
                    settings::path().display()
                );
            }
            menu_bar.apply_settings(settings);
        }
        Action::Open => {
            cx.activate(true);
            // With no window open, there is none to bring forward.
            shell::with_current(cx, |_, window, _| window.activate_window());
        }
        // As the app's own Quit: the window closes as its close button
        // does, so a take being recorded is saved first, and closing it
        // quits the app.
        Action::Quit => menus::close(cx),
    }
}
