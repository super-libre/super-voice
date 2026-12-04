// SPDX-License-Identifier: GPL-3.0-only
//! Quitting when something other than the app's own menu asks: the menu bar
//! item's "Quit Super Voice", the Dock's Quit, and logging out. Each sends
//! the app the quit Apple event.
//!
//! `AppKit` answers that event by terminating at once, and GPUI only hears
//! of it as the app goes. That skips the window's close, which holds the app
//! until a take being recorded is saved. So the app answers the event
//! itself, the way its own Quit does ([`crate::menus::close`]): the window
//! closes as its close button does, which quits the app.

use gpui_kit::App;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_foundation::{NSAppleEventManager, NSObject, NSObjectProtocol};
use tokio::sync::mpsc::UnboundedSender;

/// The quit event's class and id: `kCoreEventClass` and `kAEQuitApplication`.
const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
const QUIT_APPLICATION: u32 = u32::from_be_bytes(*b"quit");

/// [`QuitHandler`]'s instance variables.
pub struct Ivars {
    /// Where a quit request goes: the task on GPUI's side.
    asked: UnboundedSender<()>,
}

define_class!(
    // SAFETY: `NSObject` may be subclassed, and this adds a method only, no
    // `dealloc`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct QuitHandler;

    // SAFETY: `NSObject` conforms to `NSObjectProtocol`.
    unsafe impl NSObjectProtocol for QuitHandler {}

    impl QuitHandler {
        /// The quit event came: pass it on. Nothing is said back, so the
        /// sender doesn't wait on the take being saved.
        #[unsafe(method(handleQuit:withReplyEvent:))]
        fn handle_quit(&self, _event: &AnyObject, _reply: &AnyObject) {
            log::info!("asked to quit; closing the window first");
            // The task ends only with the app.
            _ = self.ivars().asked.send(());
        }
    }
);

/// Answer the quit Apple event with the app's own Quit. Call it once the app
/// has finished launching: `AppKit` puts its own answer in place as it
/// launches, and this one replaces it.
pub fn install(cx: &mut App) {
    let Some(mtm) = MainThreadMarker::new() else {
        log::warn!("the quit handler is set up off the main thread; quitting skips saving a take");
        return;
    };
    let (asked, mut quits) = tokio::sync::mpsc::unbounded_channel();
    let this = QuitHandler::alloc(mtm).set_ivars(Ivars { asked });
    // SAFETY: `NSObject`'s designated initializer.
    let handler: Retained<QuitHandler> = unsafe { msg_send![super(this), init] };
    let manager = NSAppleEventManager::sharedAppleEventManager();
    // SAFETY: the handler answers the selector with a method that takes the
    // event and the reply, as the manager calls it. The class and id are
    // the four-character codes `AppKit` registers its own quit answer under.
    unsafe {
        let () = msg_send![
            &manager,
            setEventHandler: &*handler,
            andSelector: sel!(handleQuit:withReplyEvent:),
            forEventClass: CORE_EVENT_CLASS,
            andEventID: QUIT_APPLICATION
        ];
    }
    // The manager keeps the handler unretained; it answers for as long as
    // the app runs.
    std::mem::forget(handler);

    cx.spawn(async move |cx| {
        while quits.recv().await.is_some() {
            cx.update(crate::menus::close);
        }
    })
    .detach();
}
