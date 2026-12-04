// SPDX-License-Identifier: GPL-3.0-only
//! Super Voice's item in the macOS menu bar: the glyph at rest, and while a
//! feature works, a live drawing of it, the microphone while speech to text
//! records, what plays while text to speech speaks, and a working animation
//! while either waits on its model.
//!
//! The item is this helper's alone: an `NSApplication` with the accessory
//! policy, so it has no Dock icon. An app with one can't show a status item's
//! menu over another app's full-screen Space.
//!
//! It keeps the status item's own button, with its native highlight and
//! accessibility, and draws in a view on top of it ([`view::MeterView`]).
//! What it draws is core's (`super_voice_app_core::visualizer`); this module
//! feeds it the daemon's events ([`events`]), and the view sizes the item.
//!
//! A click opens its menu ([`menu`]): each feature's status, the item's
//! options, Open and Quit. Its items act on the main thread, through
//! [`act`].

mod events;
mod menu;
mod view;

use std::cell::OnceCell;

use objc2::rc::Retained;
use objc2::{AllocAnyThread as _, MainThreadMarker};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSApplicationActivationPolicy, NSImage, NSRunningApplication,
    NSStatusBar, NSStatusItem, NSWorkspace,
};
use objc2_foundation::{NSData, NSProcessInfo, NSString, NSURL};
use super_voice_app_core::events::Event;
use super_voice_app_core::i18n;
use super_voice_app_core::visualizer::frame::REST_WIDTH;
use super_voice_app_core::visualizer::settings::{self, MenuBarSettings};

use self::menu::{Action, Menu};
use self::view::MeterView;
use crate::bundle::enclosing_app;
use crate::i18n::t;

/// The glyph, as a template PDF: black on clear, which the menu bar tints.
const TEMPLATE: &[u8] =
    include_bytes!("../../../../brand/icon/macos/menubar/MenuBarIconTemplate.pdf");

/// The name macOS keeps the item's place in the menu bar under, in the
/// helper app's own defaults (`org.superlibre.super-voice-menu-bar`).
const AUTOSAVE_NAME: &str = "org.superlibre.SuperVoice.menu-bar";

/// The id the helper keeps its token under, and the name the daemon shows.
const CLIENT_ID: &str = "super-voice-menu-bar";
const CLIENT_NAME: &str = "Super Voice menu bar";

/// The app's bundle id, which "Quit Super Voice" asks to quit too.
const APP_BUNDLE_ID: &str = "org.superlibre.super-voice-app";

/// The menu bar item, while the helper runs.
struct MenuBar {
    // reason: only held. The menu bar keeps its items weakly, so the item
    // lives as long as this does; the view sets its length.
    #[allow(dead_code)]
    item: Retained<NSStatusItem>,
    view: Retained<MeterView>,
    menu: Menu,
}

thread_local! {
    /// The item, on the main thread, once it is made.
    static MENU_BAR: OnceCell<MenuBar> = const { OnceCell::new() };
}

impl MenuBar {
    /// Draw with `settings` from now on.
    fn apply_settings(&self, settings: MenuBarSettings) {
        self.view.apply_settings(settings);
        self.menu.refresh();
    }

    /// Fold one of the daemon's events in. The view sets the item's length,
    /// only when it goes between rest and activity, never per frame: each
    /// change is a layout pass of the menu bar. While the menu is open, a
    /// phase event brings its status lines up to date; levels change none.
    fn heard(&self, event: &Event) {
        self.view.heard(event, low_power());
        let level = matches!(
            event,
            Event::MicrophoneLevel { .. } | Event::PlaybackLevel { .. }
        );
        if !level && self.menu.is_open() {
            self.menu.refresh();
        }
    }
}

/// Run the helper until it quits.
///
/// # Panics
///
/// Off the main thread: `main` calls it there.
pub fn run() {
    super_voice_shared::logging::init();
    super_voice_app_core::daemon::client::set_identity(CLIENT_ID, CLIENT_NAME);
    i18n::select(&i18n_embed::DesktopLanguageRequester::requested_languages());

    let mtm = MainThreadMarker::new().expect("main runs on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    // Before the item is made: an accessory has no Dock icon, and its menus
    // show over other apps' full-screen Spaces.
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let Some(menu_bar) = make(mtm) else {
        return;
    };
    MENU_BAR.with(|cell| _ = cell.set(menu_bar));
    events::start(|event| {
        MENU_BAR.with(|cell| {
            if let Some(menu_bar) = cell.get() {
                menu_bar.heard(&event);
            }
        });
    });
    app.run();
}

/// Put the item in the menu bar, drawing with the saved settings.
fn make(mtm: MainThreadMarker) -> Option<MenuBar> {
    let Some(template) = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(TEMPLATE))
    else {
        log::warn!("could not read the menu bar glyph; there is no menu bar item");
        return None;
    };
    template.setTemplate(true);

    let bar = NSStatusBar::systemStatusBar();
    let item = bar.statusItemWithLength(f64::from(REST_WIDTH));
    item.setAutosaveName(Some(&NSString::from_str(AUTOSAVE_NAME)));
    // Hidden from Settings › Menu bar, which stops the helper, not by
    // Command-dragging it out (no `RemovalAllowed`): macOS 15 would keep a
    // dragged-out item hidden at every login while that switch still says
    // it shows. Shown even if an earlier build let it be dragged out. From
    // macOS 26 a drag turns Super Voice off in System Settings › Menu Bar
    // instead, which no app can undo; only the user can turn it back on.
    item.setVisible(true);
    let Some(button) = item.button(mtm) else {
        log::warn!("the menu bar item has no button; there is no menu bar item");
        bar.removeStatusItem(&item);
        return None;
    };
    button.setImage(Some(&template));
    button.setAccessibilityLabel(Some(&NSString::from_str(&t("menu-bar-label"))));

    let view = MeterView::new(mtm, &item, &button, template);
    let menu = Menu::new(mtm, view.clone(), act);
    item.setMenu(Some(menu.menu()));
    let menu_bar = MenuBar { item, view, menu };
    // The view starts on the defaults; the saved settings apply as any
    // change does.
    menu_bar.apply_settings(settings::load());
    Some(menu_bar)
}

/// Do what an item of the menu asked for. On the main thread: the menu's
/// target calls it.
fn act(action: Action) {
    match action {
        Action::Pick(pick) => MENU_BAR.with(|cell| {
            let Some(menu_bar) = cell.get() else {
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
        }),
        Action::Open => open_app(),
        Action::Quit => quit(),
    }
}

/// Open Super Voice: launch the app this helper is bundled in, or bring it
/// forward when it runs.
fn open_app() {
    let Some(bundle) = std::env::current_exe()
        .ok()
        .and_then(|exe| enclosing_app(&exe))
    else {
        log::warn!("the menu bar item is not inside Super Voice.app; there is no app to open");
        return;
    };
    let url = NSURL::fileURLWithPath(&NSString::from_str(&bundle.to_string_lossy()));
    if !NSWorkspace::sharedWorkspace().openURL(&url) {
        log::warn!("could not open {}", bundle.display());
    }
}

/// Quit Super Voice: ask the app to quit, as its own Quit does, so a take
/// being recorded is saved, then quit the item. The daemon keeps running.
/// The item comes back when the app opens, or at the next login.
fn quit() {
    let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(
        APP_BUNDLE_ID,
    ));
    for i in 0..apps.count() {
        if !apps.objectAtIndex(i).terminate() {
            log::warn!("Super Voice did not take the request to quit");
        }
    }
    // `terminate:` exits with status 0, so launchd doesn't start the item
    // again (`KeepAlive` › `SuccessfulExit` false).
    let mtm = MainThreadMarker::new().expect("the menu acts on the main thread");
    NSApplication::sharedApplication(mtm).terminate(None);
}

/// Whether Low Power Mode is on: the item then draws at a lower rate.
fn low_power() -> bool {
    NSProcessInfo::processInfo().isLowPowerModeEnabled()
}
