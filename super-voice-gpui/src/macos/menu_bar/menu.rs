// SPDX-License-Identifier: GPL-3.0-only
//! The menu the menu bar item opens: each feature's status line, the
//! applet's options (style, loading animation, colours, size, and whether to
//! show the visualization at all), then Open and Quit.
//!
//! What it offers is core's (`super_voice_app_core::visualizer::menu`); this
//! module draws it with `NSMenu`. It is built once, and brought up to date
//! each time it opens (`menuNeedsUpdate:`), after each pick, and on each
//! phase event while it is open, so the daemon's events cost it nothing
//! while it is closed.
//!
//! The items' target is [`MenuTarget`]. It runs on `AppKit`'s side, with no
//! GPUI context, so it only sends what was picked ([`Action`]) down a
//! channel, to the task [`super::install`] runs on GPUI's. A choice item
//! carries which choice it is in its `tag`: the choice's index in core's
//! `Pick::all`, which `Pick::from_index` turns back into the choice. A tag
//! is a plain number, so nothing is retained or cast on the way back, and
//! core's tests hold the two to each other.

use std::cell::{Cell, OnceCell};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject, Sel};
use objc2::{
    AllocAnyThread as _, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    sel,
};
use objc2_app_kit::{
    NSBezierPath, NSColor, NSControlStateValueOff, NSControlStateValueOn, NSGradient, NSImage,
    NSMenu, NSMenuDelegate, NSMenuItem,
};
use objc2_core_foundation::CGFloat;
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
use super_voice_app_core::visualizer::Feature;
use super_voice_app_core::visualizer::menu::{OPEN, Pick, QUIT, SUBMENUS, state_key, status_key};
use super_voice_app_core::visualizer::palette::{self, Appearance, Palette, Rgba};
use tokio::sync::mpsc::UnboundedSender;

use super::view::MeterView;
use crate::{t, t_with};

/// A colour swatch's size, in points: two stripes, 5 pt each.
const SWATCH: NSSize = NSSize::new(16.0, 10.0);

/// How round a swatch's corners are, in points.
const SWATCH_RADIUS: CGFloat = 2.0;

/// What an item asks the app to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Make this choice, and keep it.
    Pick(Pick),
    /// Bring the app's window forward.
    Open,
    /// Quit the app.
    Quit,
}

/// The items brought up to date as the menu opens.
struct Items {
    /// Each feature's status line, by [`Feature`].
    status: [Retained<NSMenuItem>; 2],
    /// Every choice, with its item.
    picks: Vec<(Pick, Retained<NSMenuItem>)>,
}

/// [`MenuTarget`]'s instance variables.
pub struct Ivars {
    /// Where picks, Open and Quit go: the task on GPUI's side.
    actions: UnboundedSender<Action>,
    /// The drawing, which holds the activity, the settings and the colours
    /// the menu shows.
    view: Retained<MeterView>,
    /// The items, once the menu is built.
    items: OnceCell<Items>,
    /// The appearance and accent the swatches were last drawn for.
    swatched: Cell<Option<(Appearance, Rgba)>>,
    /// Whether the menu is open, between `menuWillOpen:` and
    /// `menuDidClose:`.
    open: Cell<bool>,
}

define_class!(
    // SAFETY: `NSObject` may be subclassed, and this adds methods only, no
    // `dealloc`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    pub struct MenuTarget;

    // SAFETY: `NSObject` conforms to `NSObjectProtocol`.
    unsafe impl NSObjectProtocol for MenuTarget {}

    // SAFETY: each method here matches the protocol's signature.
    unsafe impl NSMenuDelegate for MenuTarget {
        /// The menu is about to open: show where each feature is now.
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, _menu: &NSMenu) {
            self.refresh();
        }

        /// The menu opened: phase events now refresh its status lines.
        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _menu: &NSMenu) {
            self.ivars().open.set(true);
        }

        /// The menu closed: phase events no longer touch it.
        #[unsafe(method(menuDidClose:))]
        fn menu_did_close(&self, _menu: &NSMenu) {
            self.ivars().open.set(false);
        }
    }

    impl MenuTarget {
        /// A choice item.
        #[unsafe(method(pick:))]
        fn pick(&self, sender: Option<&NSMenuItem>) {
            let pick = sender
                .and_then(|item| usize::try_from(item.tag()).ok())
                .and_then(Pick::from_index);
            if let Some(pick) = pick {
                self.send(Action::Pick(pick));
            }
        }

        /// Open Super Voice.
        #[unsafe(method(open:))]
        fn open(&self, _sender: Option<&AnyObject>) {
            self.send(Action::Open);
        }

        /// Quit Super Voice.
        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            self.send(Action::Quit);
        }
    }
);

impl MenuTarget {
    fn new(
        mtm: MainThreadMarker,
        view: Retained<MeterView>,
        actions: UnboundedSender<Action>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            actions,
            view,
            items: OnceCell::new(),
            swatched: Cell::new(None),
            open: Cell::new(false),
        });
        // SAFETY: `NSObject`'s designated initializer.
        unsafe { msg_send![super(this), init] }
    }

    fn send(&self, action: Action) {
        // The task ends only with the app.
        if self.ivars().actions.send(action).is_err() {
            log::warn!("the menu bar item's menu has no one to tell {action:?}");
        }
    }

    /// Show each feature's state, check the choices the settings hold, and
    /// redraw the swatches if the menu bar's look or the accent changed.
    fn refresh(&self) {
        let Some(items) = self.ivars().items.get() else {
            return;
        };
        let view = &self.ivars().view;
        for feature in [Feature::Stt, Feature::Tts] {
            let state = t(state_key(view.feature_state(feature)));
            let title = t_with(status_key(feature), &[("state", state.as_ref())]);
            items.status[feature as usize].setTitle(&NSString::from_str(&title));
        }

        let settings = view.settings();
        let colors = view.appearance_and_accent();
        let swatch = self.ivars().swatched.get() != Some(colors);
        self.ivars().swatched.set(Some(colors));
        for (pick, item) in &items.picks {
            item.setState(if pick.is_chosen(&settings) {
                NSControlStateValueOn
            } else {
                NSControlStateValueOff
            });
            if let (true, Pick::Palette(palette)) = (swatch, pick) {
                let (appearance, accent) = colors;
                item.setImage(Some(&swatch_image(*palette, appearance, accent)));
            }
        }
    }
}

/// The menu, and the target its items act on. The status item holds the
/// menu; this keeps the target alive, which the menu and its items hold only
/// weakly.
pub struct Menu {
    menu: Retained<NSMenu>,
    target: Retained<MenuTarget>,
}

impl Menu {
    /// The menu for the item drawn by `view`, its items sending what they
    /// ask for down `actions`.
    pub fn new(
        mtm: MainThreadMarker,
        view: Retained<MeterView>,
        actions: UnboundedSender<Action>,
    ) -> Self {
        let target = MenuTarget::new(mtm, view, actions);
        let menu = new_menu(mtm, "");
        menu.setDelegate(Some(ProtocolObject::from_ref(&*target)));

        let status = [Feature::Stt, Feature::Tts].map(|_| {
            let item = new_item(mtm, &target, "", None, "");
            item.setEnabled(false);
            menu.addItem(&item);
            item
        });
        menu.addItem(&NSMenuItem::separatorItem(mtm));

        let mut picks = Vec::new();
        for submenu in SUBMENUS {
            let title = t(submenu.title());
            let parent = new_item(mtm, &target, &title, None, "");
            let choices = new_menu(mtm, &title);
            for pick in submenu.picks() {
                let item = pick_item(mtm, &target, pick);
                choices.addItem(&item);
                picks.push((pick, item));
            }
            parent.setSubmenu(Some(&choices));
            menu.addItem(&parent);
        }
        let show = pick_item(mtm, &target, Pick::ShowVisualization);
        menu.addItem(&show);
        picks.push((Pick::ShowVisualization, show));
        debug_assert_eq!(
            picks.iter().map(|(pick, _)| *pick).collect::<Vec<_>>(),
            Pick::all(),
            "each choice has one item"
        );

        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&new_item(mtm, &target, &t(OPEN), Some(sel!(open:)), ""));
        menu.addItem(&new_item(mtm, &target, &t(QUIT), Some(sel!(quit:)), "q"));

        _ = target.ivars().items.set(Items { status, picks });
        target.refresh();
        Self { menu, target }
    }

    /// The menu, for the status item.
    pub fn menu(&self) -> &NSMenu {
        &self.menu
    }

    /// Bring the checkmarks and the status lines up to date.
    pub fn refresh(&self) {
        self.target.refresh();
    }

    /// Whether the menu is open.
    pub fn is_open(&self) -> bool {
        self.target.ivars().open.get()
    }
}

/// A menu titled `title`, whose items are enabled as they are set, not by
/// whether their target answers.
fn new_menu(mtm: MainThreadMarker, title: &str) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
    menu.setAutoenablesItems(false);
    menu
}

/// An item titled `title`, sending `action` to `target`, with `key` (and
/// Command) as its shortcut when it isn't empty.
fn new_item(
    mtm: MainThreadMarker,
    target: &MenuTarget,
    title: &str,
    action: Option<Sel>,
    key: &str,
) -> Retained<NSMenuItem> {
    // SAFETY: the selectors passed are methods `MenuTarget` defines.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            action,
            &NSString::from_str(key),
        )
    };
    if action.is_some() {
        let target: &AnyObject = target;
        // SAFETY: the target answers the item's action; the menu holds it
        // weakly, and `Menu` keeps it alive.
        unsafe { item.setTarget(Some(target)) };
    }
    item
}

/// The item for `pick`, which carries the pick's index as its tag.
fn pick_item(mtm: MainThreadMarker, target: &MenuTarget, pick: Pick) -> Retained<NSMenuItem> {
    let item = new_item(mtm, target, &t(pick.key()), Some(sel!(pick:)), "");
    item.setTag(isize::try_from(pick.index()).expect("a few dozen choices fit a tag"));
    item
}

/// `palette`'s swatch: speech to text's ends on top, text to speech's below,
/// each from its deep end on the left to its light end on the right, in the
/// shades for the menu bar's `appearance`.
fn swatch_image(palette: Palette, appearance: Appearance, accent: Rgba) -> Retained<NSImage> {
    let stt = palette::swatch(palette, Feature::Stt, appearance, accent);
    let tts = palette::swatch(palette, Feature::Tts, appearance, accent);
    let draw = RcBlock::new(move |rect: NSRect| {
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, SWATCH_RADIUS, SWATCH_RADIUS)
            .addClip();
        // The image isn't flipped: y points up, so the top stripe is the
        // upper half.
        let half = NSSize::new(rect.size.width, rect.size.height / 2.0);
        let top = NSPoint::new(rect.origin.x, rect.origin.y + half.height);
        stripe(stt, NSRect::new(top, half));
        stripe(tts, NSRect::new(rect.origin, half));
        Bool::YES
    });
    NSImage::imageWithSize_flipped_drawingHandler(SWATCH, false, &draw)
}

/// Fill `rect` from `ends[0]` on the left to `ends[1]` on the right.
fn stripe(ends: [Rgba; 2], rect: NSRect) {
    let [from, to] = ends.map(|c| {
        NSColor::colorWithSRGBRed_green_blue_alpha(
            CGFloat::from(c.r),
            CGFloat::from(c.g),
            CGFloat::from(c.b),
            CGFloat::from(c.a),
        )
    });
    if let Some(gradient) =
        NSGradient::initWithStartingColor_endingColor(NSGradient::alloc(), &from, &to)
    {
        gradient.drawInRect_angle(rect, 0.0);
    }
}
