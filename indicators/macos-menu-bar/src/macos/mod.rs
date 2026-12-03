// SPDX-License-Identifier: GPL-3.0-only
//! The helper on macOS: an `NSApplication` with the accessory policy, so it
//! has no Dock icon, and one status item.

use objc2::rc::Retained;
use objc2::{AllocAnyThread as _, MainThreadMarker, MainThreadOnly as _, sel};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSApplicationActivationPolicy, NSImage, NSMenu, NSMenuItem,
    NSStatusBar, NSStatusItem, NSStatusItemBehavior,
};
use objc2_foundation::{NSData, NSString};
use super_voice_app_core::i18n;
use super_voice_app_core::visualizer::frame::REST_WIDTH;
use super_voice_app_core::visualizer::menu::{OPEN, QUIT};

/// The glyph, as a template PDF: black on clear, which the menu bar tints.
const TEMPLATE: &[u8] =
    include_bytes!("../../../../brand/icon/macos/menubar/MenuBarIconTemplate.pdf");

/// The name macOS keeps the item's place in the menu bar under, and whether
/// the user removed it. The same as when the app drew the item, so it keeps
/// its place.
const AUTOSAVE_NAME: &str = "org.superlibre.SuperVoice.menu-bar";

/// The id the helper keeps its token under, and the name the daemon shows.
const CLIENT_ID: &str = "super-voice-menu-bar";
const CLIENT_NAME: &str = "Super Voice menu bar";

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

    let Some(_item) = make_item(mtm) else {
        return;
    };
    app.run();
}

/// The status item, with the glyph and a menu of Open and Quit.
fn make_item(mtm: MainThreadMarker) -> Option<Retained<NSStatusItem>> {
    let Some(template) = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(TEMPLATE))
    else {
        log::warn!("could not read the menu bar glyph");
        return None;
    };
    template.setTemplate(true);

    let bar = NSStatusBar::systemStatusBar();
    let item = bar.statusItemWithLength(f64::from(REST_WIDTH));
    item.setAutosaveName(Some(&NSString::from_str(AUTOSAVE_NAME)));
    item.setBehavior(NSStatusItemBehavior::RemovalAllowed);
    let Some(button) = item.button(mtm) else {
        log::warn!("the menu bar item has no button");
        bar.removeStatusItem(&item);
        return None;
    };
    button.setImage(Some(&template));
    button.setAccessibilityLabel(Some(&NSString::from_str(&i18n::text(
        "menu-bar-label",
        &[],
    ))));

    let menu = NSMenu::new(mtm);
    let open = menu_item(mtm, OPEN, None);
    open.setEnabled(false);
    menu.addItem(&open);
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&menu_item(mtm, QUIT, Some(sel!(terminate:))));
    item.setMenu(Some(&menu));
    Some(item)
}

/// A menu item titled with the message `key`, sending `action` up the
/// responder chain.
fn menu_item(
    mtm: MainThreadMarker,
    key: &str,
    action: Option<objc2::runtime::Sel>,
) -> Retained<NSMenuItem> {
    let title = NSString::from_str(&i18n::text(key, &[]));
    // SAFETY: `action` names a method of the responder chain, or none.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &title,
            action,
            &NSString::new(),
        )
    }
}
