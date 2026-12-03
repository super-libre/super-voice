// SPDX-License-Identifier: GPL-3.0-only
//! [`MeterView`]: the drawing inside the menu bar item's button.
//!
//! It is a subview of the real `NSStatusBarButton`, filling it, rather than
//! the status item's own `view` or a new button image each frame:
//!
//! - the button keeps the native highlight, its menu, accessibility and
//!   keyboard navigation. The view lets every click through (`hitTest:`
//!   answers nil) and is not an accessibility element;
//! - moving layers costs about 0.1% CPU, where a new image each frame costs
//!   7–8%.
//!
//! At rest the view hides and the button shows its own template image, so
//! the menu bar draws the glyph as it draws every other item's.
//!
//! What a frame holds is core's (`super_voice_app_core::visualizer::frame`);
//! this module only paints it. The layers are:
//!
//! - the glyph: a layer filled with `labelColor`, resolved for the menu
//!   bar's appearance, masked by the template image, so it looks like the
//!   button's own image while it splits;
//! - the shapes: one `CAGradientLayer` in the shown feature's colors,
//!   masked by a container of `CAShapeLayer`s, one per shape (two for a
//!   wave: its area and its line), each filled opaque and faded with its
//!   `opacity`. The layers are kept across frames: only their paths and
//!   opacities change, inside a `CATransaction` with actions off, so nothing
//!   animates on its own.
//!
//! Core's points have y pointing down from the top of a 24 pt item. The view
//! isn't flipped, so its layers have y pointing up from the bottom, and every
//! point is flipped here ([`Place`]). That keeps the gradient's unit points,
//! which are in the same space, right without relying on how
//! `geometryFlipped` reaches a mask's sublayers. The x axis is core's as it
//! is: the item's length is always the frame's width.
//!
//! A `CADisplayLink` taken from the view drives the frames, added to the main
//! run loop in its common modes, so the item keeps moving while its menu is
//! open. The link targets the view, whose ivars hold everything a frame needs
//! (the activity, the morph, the newest bands, the settings, the colors),
//! so a tick needs nothing else. It runs only while there is something to
//! move: it stops itself once the item is back at rest, and while live audio
//! sends no bands. A frame equal to the last one painted commits nothing.
//!
//! The view also sets the status item's length, since only it knows when the
//! glyph is whole again: the item widens before the first frame of an
//! activity, and narrows only once the bars have folded back into the glyph.

use std::cell::{Cell, OnceCell, RefCell};
use std::ptr;
use std::time::Instant;

use block2::StackBlock;
use objc2::rc::{Retained, Weak};
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSAutoresizingMaskOptions, NSColor, NSColorSpace, NSImage, NSResponder, NSStatusBarButton,
    NSStatusItem, NSSystemColorsDidChangeNotification, NSView, NSWorkspace,
    NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
};
use objc2_core_foundation::{CFRetained, CGAffineTransform, CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGColor, CGMutablePath, CGPath};
use objc2_foundation::{
    NSArray, NSNotification, NSNotificationCenter, NSNumber, NSObject, NSPoint, NSRunLoop,
    NSRunLoopCommonModes, NSSize, NSString,
};
use objc2_quartz_core::{
    CADisplayLink, CAFrameRateRange, CAGradientLayer, CALayer, CAShapeLayer, CATransaction,
    kCALineCapRound, kCALineJoinRound,
};
use super_voice_app_core::events::Event;
use super_voice_app_core::visualizer::Feature;
use super_voice_app_core::visualizer::frame::{
    self, Frame, FrameInput, GLYPH_SIZE, Glyph, ITEM_HEIGHT, REST_WIDTH, Scene,
};
use super_voice_app_core::visualizer::menu::state_key;
use super_voice_app_core::visualizer::palette::{self, Appearance, Gradient, Rgba, STOPS};
use super_voice_app_core::visualizer::phase::{Activity, FeatureState, Showing};
use super_voice_app_core::visualizer::settings::MenuBarSettings;
use super_voice_app_core::visualizer::shapes::{Fill, Rect, Shape};

/// The display link's rates while the item moves: at least 15 frames a
/// second, 30 when the system can.
const FRAME_RATE: CAFrameRateRange = CAFrameRateRange {
    minimum: 15.0,
    maximum: 30.0,
    preferred: 30.0,
};

/// The display link's rate in Low Power Mode.
const LOW_POWER_FRAME_RATE: CAFrameRateRange = CAFrameRateRange {
    minimum: 15.0,
    maximum: 15.0,
    preferred: 15.0,
};

/// The system's default accent, blue, for an accent that can't be read in
/// sRGB.
const DEFAULT_ACCENT: Rgba = Rgba::rgb(0.0, 0.478, 1.0);

/// How long past the fold-back's end the run loop rests the item, in
/// seconds, so the glyph is whole by then.
const SETTLE_MARGIN_SECONDS: f64 = 0.05;

/// What the item's colors are made from.
#[derive(Debug, Clone, Copy)]
struct Colors {
    /// The menu bar's.
    appearance: Appearance,
    /// The system's accent color, in sRGB.
    accent: Rgba,
    /// Increase Contrast or Differentiate Without Color is on.
    monochrome: bool,
}

/// What the item shows, and everything a frame is made from.
struct State {
    activity: Activity,
    /// What the item draws, and the glyph's split into it, across the
    /// morph.
    scene: Scene,
    /// The status item's length as last set, in points.
    length: f32,
    /// The key of the state word last given to `VoiceOver`.
    word: &'static str,
    /// Each feature's newest bands and energy, by [`Feature`].
    bands: [Vec<f32>; 2],
    energy: [f32; 2],
    settings: MenuBarSettings,
    colors: Colors,
    /// Each feature's colors, by [`Feature`], for the settings and the
    /// colors above.
    gradients: [Gradient; 2],
    reduce_motion: bool,
    low_power: bool,
    /// When the newest bands came, of either feature.
    bands_at: Option<Instant>,
    /// The clock stopped to wait for bands, which start it again.
    waiting: bool,
}

impl State {
    fn new() -> Self {
        let settings = MenuBarSettings::default();
        let mut state = Self {
            activity: Activity::default(),
            scene: Scene::rest(),
            length: REST_WIDTH,
            word: "",
            bands: [Vec::new(), Vec::new()],
            energy: [0.0; 2],
            settings,
            colors: Colors {
                appearance: Appearance::Dark,
                accent: DEFAULT_ACCENT,
                monochrome: false,
            },
            gradients: [Gradient::solid(DEFAULT_ACCENT); 2],
            reduce_motion: false,
            low_power: false,
            bands_at: None,
            waiting: false,
        };
        state.refresh_gradients();
        state
    }

    /// What the daemon is doing, whatever the settings.
    fn showing(&self, now: Instant) -> Showing {
        self.activity.showing(now)
    }

    /// What the item shows: [`Self::showing`], unless the visualization is
    /// turned off. The scene follows it.
    fn drawn(&self, now: Instant) -> Showing {
        if self.settings.show_visualization {
            self.showing(now)
        } else {
            Showing::Rest
        }
    }

    fn refresh_gradients(&mut self) {
        let Colors {
            appearance,
            accent,
            monochrome,
        } = self.colors;
        for feature in [Feature::Stt, Feature::Tts] {
            self.gradients[feature as usize] = if monochrome {
                palette::monochrome(appearance)
            } else {
                palette::gradient(self.settings.palette, feature, appearance, accent)
            };
        }
    }

    /// The frame to draw at `now`, in the colors to draw it in: the
    /// scene's, which while the glyph joins again is the last activity.
    fn frame(&self, now: Instant) -> (Frame, Gradient) {
        let showing = self.scene.showing(now);
        let (bands, total_energy) = match showing {
            Showing::Live(feature) => (
                self.bands[feature as usize].as_slice(),
                self.energy[feature as usize],
            ),
            _ => (&[][..], 0.0),
        };
        let frame = frame::frame(&FrameInput {
            showing,
            morph: self.scene.morph(now),
            bands,
            total_energy,
            style: self.settings.style,
            animation: self.settings.animation,
            size: self.settings.size,
            reduce_motion: self.reduce_motion,
        });
        let gradient = self.gradients[frame.feature.unwrap_or(Feature::Stt) as usize];
        (frame, gradient)
    }

    /// The status item's length at `now`, when it differs from the one last
    /// set: the scene's width, which stays the active one until the glyph is
    /// whole.
    fn new_length(&mut self, now: Instant) -> Option<f32> {
        let length = self.scene.width(now, self.settings.size);
        ((length - self.length).abs() > f32::EPSILON).then(|| {
            self.length = length;
            length
        })
    }

    fn clear_bands(&mut self) {
        for bands in &mut self.bands {
            bands.clear();
        }
        self.energy = [0.0; 2];
    }
}

/// The view's layers, made once.
struct Layers {
    /// The glyph, filled with the label color.
    glyph: Retained<CALayer>,
    /// The glyph's shape: the template image.
    glyph_mask: Retained<CALayer>,
    /// The feature's colors, as far as the shapes reach.
    gradient: Retained<CAGradientLayer>,
    /// The gradient's mask: it holds the shape layers.
    shapes: Retained<CALayer>,
    /// One layer per shape painted, kept across frames. Those a frame
    /// doesn't use are hidden, not dropped, so a style whose count varies
    /// never makes new ones.
    pool: RefCell<Vec<Retained<CAShapeLayer>>>,
    /// The mask's color: any opaque one.
    ink: CFRetained<CGColor>,
    /// The colors and stops last given to the gradient, so they are set
    /// only when they change.
    painted: Cell<Option<(Gradient, Spread)>>,
    /// The last frame painted, its colors and the view's height, so an
    /// equal frame commits nothing.
    last: RefCell<Option<(Frame, Gradient, CGFloat)>>,
    /// The screen's scale, for each layer's `contentsScale`.
    scale: Cell<CGFloat>,
}

impl Layers {
    fn new() -> Self {
        let glyph = CALayer::new();
        let glyph_mask = CALayer::new();
        let side = CGFloat::from(GLYPH_SIZE);
        glyph_mask.setFrame(CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(side, side)));
        // SAFETY: the mask is a new layer, with no superlayer and no other
        // owner.
        unsafe { glyph.setMask(Some(&glyph_mask)) };
        let gradient = CAGradientLayer::new();
        let shapes = CALayer::new();
        // SAFETY: as above.
        unsafe { gradient.setMask(Some(&shapes)) };
        Self {
            glyph,
            glyph_mask,
            gradient,
            shapes,
            pool: RefCell::new(Vec::new()),
            ink: CGColor::new_srgb(0.0, 0.0, 0.0, 1.0),
            painted: Cell::new(None),
            last: RefCell::new(None),
            scale: Cell::new(2.0),
        }
    }
}

/// How a gradient's stops lie along its axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spread {
    /// Deep end at the start point, light end at the end point.
    Along,
    /// Light at both points, deep halfway between.
    Mirrored,
    /// The first stop all over.
    Solid,
}

/// Where core's points land in the view.
#[derive(Debug, Clone, Copy)]
struct Place {
    /// The view's height.
    height: CGFloat,
    /// How far below the view's top the 24 pt item's top is.
    top: CGFloat,
}

impl Place {
    fn new(height: CGFloat) -> Self {
        Self {
            height,
            top: ((height - CGFloat::from(ITEM_HEIGHT)) / 2.0).floor(),
        }
    }

    /// Core's `y`, measured up from the view's bottom.
    fn y(self, y: f32) -> CGFloat {
        self.height - self.top - CGFloat::from(y)
    }

    fn point(self, (x, y): (f32, f32)) -> CGPoint {
        CGPoint::new(CGFloat::from(x), self.y(y))
    }

    fn rect(self, rect: Rect) -> CGRect {
        CGRect::new(
            CGPoint::new(CGFloat::from(rect.x), self.y(rect.y + rect.h)),
            CGSize::new(CGFloat::from(rect.w), CGFloat::from(rect.h)),
        )
    }
}

/// [`MeterView`]'s instance variables.
pub struct Ivars {
    /// The status item, whose length the view sets.
    item: Weak<NSStatusItem>,
    /// The button the view draws in, to hand its image back at rest.
    button: Weak<NSStatusBarButton>,
    /// The template glyph, the button's image at rest.
    template: Retained<NSImage>,
    layers: Layers,
    /// The clock. It targets the view, and the view keeps it: the two live
    /// as long as the helper.
    link: OnceCell<Retained<CADisplayLink>>,
    state: RefCell<State>,
}

define_class!(
    // SAFETY: `NSView` may be subclassed, and nothing here breaks what its
    // superclasses expect: no `dealloc`, and every override calls `super`
    // or answers as the superclass would for a view that takes no input.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    pub struct MeterView;

    impl MeterView {
        /// Clicks go to the button underneath.
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            ptr::null_mut()
        }

        /// `VoiceOver` reads the button, not the drawing.
        #[unsafe(method(isAccessibilityElement))]
        fn is_accessibility_element(&self) -> bool {
            false
        }

        /// The menu bar turned light or dark: its tone follows the
        /// wallpaper, and can differ per display.
        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn view_did_change_effective_appearance(&self) {
            // SAFETY: the superclass's method, which takes nothing and
            // returns nothing.
            let () = unsafe { msg_send![super(self), viewDidChangeEffectiveAppearance] };
            self.resolve_colors();
        }

        /// The view moved to a screen of another scale.
        #[unsafe(method(viewDidChangeBackingProperties))]
        fn view_did_change_backing_properties(&self) {
            // SAFETY: as above.
            let () = unsafe { msg_send![super(self), viewDidChangeBackingProperties] };
            self.rescale();
        }

        /// The view moved to another window, which may have another scale.
        #[unsafe(method(viewDidMoveToWindow))]
        fn view_did_move_to_window(&self) {
            // SAFETY: as above.
            let () = unsafe { msg_send![super(self), viewDidMoveToWindow] };
            self.rescale();
        }

        /// The display link's callback.
        #[unsafe(method(tick:))]
        fn tick(&self, _link: &CADisplayLink) {
            self.draw(Instant::now());
        }

        /// The fold-back's end, from the run loop: rests the item when the
        /// link didn't, as it can't while its display sleeps.
        #[unsafe(method(settle:))]
        fn settle(&self, _nothing: Option<&AnyObject>) {
            let now = Instant::now();
            let at_rest = self.ivars().state.borrow().scene.at_rest(now);
            if at_rest && !self.isHidden() {
                self.rest();
            }
        }

        /// An accessibility display option, or the system's colors (the
        /// accent among them), changed.
        #[unsafe(method(displayOptionsChanged:))]
        fn display_options_changed(&self, _notification: &NSNotification) {
            self.resolve_colors();
        }
    }
);

impl MeterView {
    /// A view filling `button`, the button of `item`, added to it, hidden
    /// until there is something to show. `template` is the glyph, which the
    /// button shows at rest.
    pub fn new(
        mtm: MainThreadMarker,
        item: &NSStatusItem,
        button: &NSStatusBarButton,
        template: Retained<NSImage>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            item: Weak::new(item),
            button: Weak::new(button),
            template,
            layers: Layers::new(),
            link: OnceCell::new(),
            state: RefCell::new(State::new()),
        });
        // SAFETY: `NSView`'s designated initializer, given the button's
        // bounds.
        let this: Retained<Self> =
            unsafe { msg_send![super(this), initWithFrame: button.bounds()] };
        this.setWantsLayer(true);
        this.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        this.setHidden(true);
        button.addSubview(&this);

        this.attach();

        let target: &AnyObject = &this;
        // SAFETY: the target is this view, which answers `tick:` with a
        // method that takes the link.
        let link = unsafe { this.displayLinkWithTarget_selector(target, sel!(tick:)) };
        link.setPaused(true);
        // SAFETY: the main run loop, from the main thread, in the common
        // modes constant Foundation defines.
        unsafe { link.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes) };
        _ = this.ivars().link.set(link);

        // SAFETY: the observer is this view, which answers
        // `displayOptionsChanged:` with a method that takes the
        // notification. The names are constants AppKit defines. Observers
        // need no removing since macOS 10.11, and this view lives as long as
        // the helper anyway.
        unsafe {
            NSWorkspace::sharedWorkspace()
                .notificationCenter()
                .addObserver_selector_name_object(
                    target,
                    sel!(displayOptionsChanged:),
                    Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification),
                    None,
                );
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                target,
                sel!(displayOptionsChanged:),
                Some(NSSystemColorsDidChangeNotification),
                None,
            );
        }

        this.rescale();
        this.resolve_colors();
        this.rest();
        this
    }

    /// Fold `event` in.
    pub fn heard(&self, event: &Event, low_power: bool) {
        let now = Instant::now();
        let rate_changed = {
            let mut state = self.ivars().state.borrow_mut();
            let changed = state.low_power != low_power;
            state.low_power = low_power;
            changed
        };
        if rate_changed {
            self.match_rate(low_power);
        }
        {
            let mut state = self.ivars().state.borrow_mut();
            let was_active = state.scene.is_active();
            if state.activity.apply(event, now).visualization_stale {
                // Leaving, the glyph joins again over the last bands, held
                // still; they are cleared once it rests.
                let leaving = was_active && state.drawn(now) == Showing::Rest;
                if !leaving {
                    state.clear_bands();
                }
            }
            let (feature, bands, total_energy) = match event {
                Event::MicrophoneLevel {
                    bands,
                    total_energy,
                    ..
                } => (Feature::Stt, bands, *total_energy),
                Event::PlaybackLevel {
                    bands,
                    total_energy,
                    ..
                } => (Feature::Tts, bands, *total_energy),
                _ => return self.retarget_after(state, now),
            };
            // Levels arrive many times a second and change no phase.
            state.bands[feature as usize].clone_from(bands);
            state.energy[feature as usize] = total_energy;
            state.bands_at = Some(now);
        }
        self.resume();
    }

    /// Draw with `settings` from now on.
    pub fn apply_settings(&self, settings: MenuBarSettings) {
        let mut state = self.ivars().state.borrow_mut();
        state.settings = settings;
        state.refresh_gradients();
        self.retarget_after(state, Instant::now());
    }

    /// The settings it draws with.
    #[must_use]
    pub fn settings(&self) -> MenuBarSettings {
        self.ivars().state.borrow().settings
    }

    /// Where `feature` is, for the menu's status lines.
    #[must_use]
    pub fn feature_state(&self, feature: Feature) -> FeatureState {
        self.ivars().state.borrow().activity.state(feature)
    }

    /// The menu bar's appearance and the accent color, as last resolved,
    /// for the menu's swatches.
    #[must_use]
    pub fn appearance_and_accent(&self) -> (Appearance, Rgba) {
        let colors = self.ivars().state.borrow().colors;
        (colors.appearance, colors.accent)
    }

    /// After what the item shows may have changed: turn the scene for it,
    /// size the item, wake it, and tell `VoiceOver`. Takes the state's
    /// borrow and lets it go before touching `AppKit`, which can call back
    /// into the view.
    fn retarget_after(&self, mut state: std::cell::RefMut<'_, State>, now: Instant) {
        let word = state_key(state.showing(now).state());
        let word = (word != state.word).then(|| {
            state.word = word;
            word
        });
        let shown = state.drawn(now);
        let turned = state.scene.follow(shown, now);
        let active = state.scene.is_active();
        // Wider at once for an activity (or a new size); narrower only once
        // the glyph is whole, which `rest` does.
        let length = state.new_length(now);
        drop(state);

        // Before the first frame, so none is posed for a width the button
        // doesn't have yet.
        if let Some(length) = length {
            self.set_length(length);
        }
        if let Some(word) = word {
            self.tell_state(word);
        }
        if turned {
            self.wake(active, now);
        } else {
            // A wait or a new setting may move what live audio held still.
            self.resume();
        }
    }

    /// Give the status item `length` points.
    fn set_length(&self, length: f32) {
        if let Some(item) = self.ivars().item.load() {
            item.setLength(CGFloat::from(length));
        }
    }

    /// Start the clock, to split the glyph into the visualization or join
    /// it again.
    fn wake(&self, active: bool, now: Instant) {
        if active {
            // The first frame goes up before the view shows, so the glyph
            // never shows where the last activity left it.
            self.draw(now);
            if let Some(button) = self.ivars().button.load() {
                button.setImage(None);
            }
            self.setHidden(false);
        } else {
            self.settle_after_fold_back(now);
        }
        self.run();
    }

    /// Rest the item once the glyph is whole, from the run loop rather than
    /// the link: a display link doesn't tick while its display sleeps, and
    /// the item would stay at its active width until the display woke.
    fn settle_after_fold_back(&self, now: Instant) {
        let Some(delay) = self.ivars().state.borrow().scene.rests_in(now) else {
            return;
        };
        // A little past the end, so the glyph is whole when it fires.
        let delay = delay.as_secs_f64() + SETTLE_MARGIN_SECONDS;
        // SAFETY: the run loop's common modes constant Foundation defines.
        let modes = NSArray::from_slice(&[unsafe { NSRunLoopCommonModes }]);
        // SAFETY: `settle:` is this view's method, which takes one object
        // (nil here) and returns nothing. The run loop retains the view
        // until it fires.
        unsafe {
            let () = msg_send![
                self,
                performSelector: sel!(settle:),
                withObject: ptr::null::<AnyObject>(),
                afterDelay: delay,
                inModes: &*modes
            ];
        }
    }

    /// Start the clock, at the rate for the power mode.
    fn run(&self) {
        let low_power = {
            let mut state = self.ivars().state.borrow_mut();
            state.waiting = false;
            state.low_power
        };
        self.match_rate(low_power);
        if let Some(link) = self.ivars().link.get() {
            link.setPaused(false);
        }
    }

    /// Start the clock again if it stopped to wait for bands: something
    /// changed what a frame looks like.
    fn resume(&self) {
        if self.ivars().state.borrow().waiting {
            self.run();
        }
    }

    /// Give the clock the frame rate for the power mode. [`Self::run`] does
    /// it each time it starts; this also does it when the mode changes
    /// while it runs.
    fn match_rate(&self, low_power: bool) {
        if let Some(link) = self.ivars().link.get() {
            link.setPreferredFrameRateRange(if low_power {
                LOW_POWER_FRAME_RATE
            } else {
                FRAME_RATE
            });
        }
    }

    /// Hand the glyph back to the button, narrow the item, and stop the
    /// clock.
    fn rest(&self) {
        let length = {
            let mut state = self.ivars().state.borrow_mut();
            state.clear_bands();
            state.waiting = false;
            state.new_length(Instant::now())
        };
        // The next activity paints its first frame whatever this one left.
        self.ivars().layers.last.replace(None);
        if let Some(length) = length {
            self.set_length(length);
        }
        self.setHidden(true);
        if let Some(button) = self.ivars().button.load() {
            button.setImage(Some(&self.ivars().template));
        }
        if let Some(link) = self.ivars().link.get() {
            link.setPaused(true);
        }
    }

    /// Draw the frame for `now`, or settle at rest once the glyph is whole.
    fn draw(&self, now: Instant) {
        let (frame, gradient, settled, wait) = {
            let mut state = self.ivars().state.borrow_mut();
            // Keeps the scene's activity current: the working animation's
            // clock, and which feature is in front. It never turns here:
            // only an event or a setting turns it, through `retarget_after`.
            let shown = state.drawn(now);
            state.scene.follow(shown, now);
            let (frame, gradient) = state.frame(now);
            let alternating = state.activity.both_active();
            let wait = state
                .scene
                .waits_for_bands(alternating, state.bands_at, now);
            state.waiting = wait;
            (frame, gradient, state.scene.at_rest(now), wait)
        };
        if settled {
            self.rest();
            return;
        }
        // After the settled check, so going to rest still happens when
        // nothing moved.
        self.show(&frame, &gradient);
        if wait && let Some(link) = self.ivars().link.get() {
            // Nothing moves until the next bands, which start it again.
            link.setPaused(true);
        }
    }

    /// Put the glyph and the gradient in the view's layer, once it has one.
    fn attach(&self) {
        let layers = &self.ivars().layers;
        if layers.glyph.superlayer().is_some() {
            return;
        }
        if let Some(root) = self.layer() {
            root.addSublayer(&layers.glyph);
            root.addSublayer(&layers.gradient);
        }
    }

    /// Paint `frame`, its shapes in `gradient`, unless it is the frame last
    /// painted.
    fn show(&self, frame: &Frame, gradient: &Gradient) {
        self.attach();
        let layers = &self.ivars().layers;
        let place = Place::new(self.bounds().size.height);
        let width = CGFloat::from(frame.width);
        if width <= 0.0 || place.height <= 0.0 {
            return;
        }
        let same = layers
            .last
            .borrow()
            .as_ref()
            .is_some_and(|(f, g, h)| (f, g, h) == (frame, gradient, &place.height));
        if same {
            return;
        }
        // One gradient layer paints every shape, so they share one vertical axis.
        debug_assert!(
            frame
                .shapes
                .iter()
                .all(|shape| axis(fill_of(shape)).is_some())
                && frame
                    .shapes
                    .windows(2)
                    .all(|pair| axis(fill_of(&pair[0])) == axis(fill_of(&pair[1]))),
            "every shape's fill is vertical and the same"
        );
        layers
            .last
            .replace(Some((frame.clone(), *gradient, place.height)));
        CATransaction::begin();
        CATransaction::setDisableActions(true);

        pose_glyph(&layers.glyph, frame.glyph, place);
        let whole = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(width, place.height));
        layers.gradient.setFrame(whole);
        layers.shapes.setFrame(whole);
        if let Some(shape) = frame.shapes.first() {
            paint(layers, fill_of(shape), gradient, place, width);
        }
        let mut pool = layers.pool.borrow_mut();
        let mut used = 0;
        for shape in &frame.shapes {
            used = add_shape(layers, &mut pool, used, shape, place);
        }
        for layer in pool.iter().skip(used) {
            layer.setHidden(true);
        }

        CATransaction::commit();
    }

    /// Resolve the colors for the menu bar's appearance and the
    /// accessibility settings: the glyph's, and each feature's gradient.
    fn resolve_colors(&self) {
        let appearance = match self.ivars().button.load() {
            Some(button) => button.effectiveAppearance(),
            None => self.effectiveAppearance(),
        };
        // SAFETY: constant names AppKit defines.
        let (aqua, dark_aqua) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
        let dark = appearance
            .bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[aqua, dark_aqua]))
            .is_some_and(|name| name.isEqualToString(dark_aqua));

        // `labelColor` and the accent are dynamic: they take their value
        // from the drawing appearance current when they are read.
        let label = Cell::new(None);
        let accent = Cell::new(None);
        let read = StackBlock::new(|| {
            label.set(Some(NSColor::labelColor().CGColor()));
            accent.set(srgb(&NSColor::controlAccentColor()));
        });
        appearance.performAsCurrentDrawingAppearance(&read);

        let workspace = NSWorkspace::sharedWorkspace();
        {
            let mut state = self.ivars().state.borrow_mut();
            state.colors = Colors {
                appearance: if dark {
                    Appearance::Dark
                } else {
                    Appearance::Light
                },
                accent: accent.take().unwrap_or(DEFAULT_ACCENT),
                monochrome: workspace.accessibilityDisplayShouldIncreaseContrast()
                    || workspace.accessibilityDisplayShouldDifferentiateWithoutColor(),
            };
            state.reduce_motion = workspace.accessibilityDisplayShouldReduceMotion();
            state.refresh_gradients();
        }
        if let Some(label) = label.take() {
            CATransaction::begin();
            CATransaction::setDisableActions(true);
            self.ivars().layers.glyph.setBackgroundColor(Some(&label));
            CATransaction::commit();
        }
        self.resume();
    }

    /// Match every layer to the screen's scale, and draw the glyph's
    /// template at it.
    fn rescale(&self) {
        let scale = self.convertSizeToBacking(NSSize::new(1.0, 1.0)).width;
        let scale = if scale > 0.0 { scale } else { 2.0 };
        let ivars = self.ivars();
        let layers = &ivars.layers;
        layers.scale.set(scale);
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        layers.glyph.setContentsScale(scale);
        layers.gradient.setContentsScale(scale);
        layers.shapes.setContentsScale(scale);
        for layer in layers.pool.borrow().iter() {
            layer.setContentsScale(scale);
        }
        let template_scale = ivars.template.recommendedLayerContentsScale(scale);
        let contents = ivars.template.layerContentsForContentsScale(template_scale);
        layers.glyph_mask.setContentsScale(template_scale);
        // SAFETY: what `layerContentsForContentsScale:` returns is made to
        // be a layer's contents.
        unsafe { layers.glyph_mask.setContents(Some(&contents)) };
        CATransaction::commit();
        layers.last.replace(None);
        self.resume();
    }

    /// Give the button's `VoiceOver` value the state word under `key`.
    fn tell_state(&self, key: &str) {
        let Some(button) = self.ivars().button.load() else {
            return;
        };
        let word = NSString::from_str(&crate::i18n::t(key));
        let word: &AnyObject = &word;
        // SAFETY: a button's accessibility value may be a string.
        unsafe { button.setAccessibilityValue(Some(word)) };
    }
}

/// `color` in sRGB, or `None` when it has no sRGB form.
fn srgb(color: &NSColor) -> Option<Rgba> {
    let color = color.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
    // reason: color channels, from 0 to 1, lose nothing that shows in f32
    #[allow(clippy::cast_possible_truncation)]
    let channel = |c: CGFloat| c as f32;
    Some(Rgba {
        r: channel(color.redComponent()),
        g: channel(color.greenComponent()),
        b: channel(color.blueComponent()),
        a: channel(color.alphaComponent()),
    })
}

/// Pose the glyph: `glyph.x` from the item's left, centered in the item's
/// height, squeezed sideways about its center.
fn pose_glyph(layer: &CALayer, glyph: Glyph, place: Place) {
    let side = CGFloat::from(GLYPH_SIZE);
    layer.setBounds(CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(side, side)));
    layer.setPosition(CGPoint::new(
        CGFloat::from(glyph.x) + side / 2.0,
        place.height - place.top - CGFloat::from(ITEM_HEIGHT) / 2.0,
    ));
    layer.setAffineTransform(CGAffineTransform {
        a: CGFloat::from(glyph.scale_x),
        b: 0.0,
        c: 0.0,
        d: 1.0,
        tx: 0.0,
        ty: 0.0,
    });
    layer.setOpacity(glyph.opacity);
}

/// How the gradient maps onto `shape`.
fn fill_of(shape: &Shape) -> Fill {
    match shape {
        Shape::RoundedRect { fill, .. }
        | Shape::Circle { fill, .. }
        | Shape::Ring { fill, .. }
        | Shape::Wave { fill, .. }
        | Shape::Polygon { fill, .. } => *fill,
    }
}

/// The vertical axis `fill` lays the gradient along: how it spreads, and the
/// y of its two ends. `None` for one that isn't vertical.
fn axis(fill: Fill) -> Option<(Spread, f32, f32)> {
    match fill {
        Fill::Along { from, to } => {
            ((from.0 - to.0).abs() < 1e-3).then_some((Spread::Along, from.1, to.1))
        }
        Fill::CenterOut { center, radius } => {
            Some((Spread::Mirrored, center.1 - radius, center.1 + radius))
        }
        Fill::Solid => Some((Spread::Solid, 0.0, 0.0)),
    }
}

/// Lay `gradient` out for `fill`: its colors and stops when they change,
/// and its axis, in the unit space of a layer `width` wide.
fn paint(layers: &Layers, fill: Fill, gradient: &Gradient, place: Place, width: CGFloat) {
    let spread = match fill {
        Fill::Along { .. } => Spread::Along,
        Fill::CenterOut { .. } => Spread::Mirrored,
        Fill::Solid => Spread::Solid,
    };
    if layers.painted.get() != Some((*gradient, spread)) {
        set_stops(&layers.gradient, gradient, spread);
        layers.painted.set(Some((*gradient, spread)));
    }
    let unit = |p: (f32, f32)| {
        let p = place.point(p);
        CGPoint::new(p.x / width, p.y / place.height)
    };
    let (start, end) = match fill {
        Fill::Along { from, to } => (unit(from), unit(to)),
        Fill::CenterOut { center, radius } => (
            unit((center.0, center.1 - radius)),
            unit((center.0, center.1 + radius)),
        ),
        Fill::Solid => (CGPoint::new(0.5, 0.0), CGPoint::new(0.5, 1.0)),
    };
    layers.gradient.setStartPoint(start);
    layers.gradient.setEndPoint(end);
}

/// Give `layer` the colors of `gradient`, spread as `spread` says.
fn set_stops(layer: &CAGradientLayer, gradient: &Gradient, spread: Spread) {
    let stops = &gradient.stops;
    let half = |i: usize| f64::from(palette::offset(i)) / 2.0;
    let (colors, locations): (Vec<Rgba>, Vec<f64>) = match spread {
        Spread::Along => (
            stops.to_vec(),
            (0..STOPS).map(|i| f64::from(palette::offset(i))).collect(),
        ),
        // Light, deep in the middle, light: the stops from the last to the
        // first, then back out.
        Spread::Mirrored => (0..STOPS)
            .rev()
            .map(|i| (stops[i], 0.5 - half(i)))
            .chain((1..STOPS).map(|i| (stops[i], 0.5 + half(i))))
            .unzip(),
        Spread::Solid => (vec![stops[0]; 2], vec![0.0, 1.0]),
    };
    let colors: Vec<CFRetained<CGColor>> = colors
        .iter()
        .map(|c| {
            CGColor::new_srgb(
                CGFloat::from(c.r),
                CGFloat::from(c.g),
                CGFloat::from(c.b),
                CGFloat::from(c.a),
            )
        })
        .collect();
    let objects: Vec<&AnyObject> = colors
        .iter()
        .map(|c| <CGColor as AsRef<AnyObject>>::as_ref(c))
        .collect();
    let locations: Vec<Retained<NSNumber>> = locations.into_iter().map(NSNumber::new_f64).collect();
    // SAFETY: a gradient's colors are `CGColor`s, which these are.
    unsafe { layer.setColors(Some(&NSArray::from_slice(&objects))) };
    layer.setLocations(Some(&NSArray::from_retained_slice(&locations)));
}

/// The pool's layer at `index`, made and added to the mask when the pool is
/// that short.
fn slot<'a>(
    layers: &Layers,
    pool: &'a mut Vec<Retained<CAShapeLayer>>,
    index: usize,
) -> &'a CAShapeLayer {
    if index == pool.len() {
        let layer = CAShapeLayer::new();
        layer.setContentsScale(layers.scale.get());
        layers.shapes.addSublayer(&layer);
        pool.push(layer);
    }
    &pool[index]
}

/// What a pool layer paints with its path.
#[derive(Debug, Clone, Copy)]
enum Ink {
    /// The inside.
    Fill,
    /// The line, this wide, round at its ends and joins.
    Stroke(f32),
}

/// Paint `path` with the pool's layer at `index`, at `alpha`. Returns the
/// next free index.
fn put(
    layers: &Layers,
    pool: &mut Vec<Retained<CAShapeLayer>>,
    index: usize,
    path: &CGPath,
    ink: Ink,
    alpha: f32,
) -> usize {
    let layer = slot(layers, pool, index);
    layer.setHidden(false);
    layer.setPath(Some(path));
    match ink {
        Ink::Fill => {
            layer.setFillColor(Some(&layers.ink));
            layer.setStrokeColor(None);
        }
        Ink::Stroke(width) => {
            layer.setFillColor(None);
            layer.setStrokeColor(Some(&layers.ink));
            layer.setLineWidth(CGFloat::from(width));
            // SAFETY: constants Core Animation defines.
            unsafe {
                layer.setLineCap(kCALineCapRound);
                layer.setLineJoin(kCALineJoinRound);
            }
        }
    }
    layer.setOpacity(alpha);
    index + 1
}

/// Paint `shape` with the pool's layers from `index` on. Returns the next
/// free index.
fn add_shape(
    layers: &Layers,
    pool: &mut Vec<Retained<CAShapeLayer>>,
    index: usize,
    shape: &Shape,
    place: Place,
) -> usize {
    match shape {
        Shape::RoundedRect {
            rect,
            radius,
            alpha,
            ..
        } => {
            let path = rounded_rect(place.rect(*rect), *radius);
            put(layers, pool, index, &path, Ink::Fill, *alpha)
        }
        Shape::Circle {
            center,
            radius,
            alpha,
            ..
        } => {
            let path = circle(place.point(*center), *radius);
            put(layers, pool, index, &path, Ink::Fill, *alpha)
        }
        Shape::Ring {
            center,
            radius,
            width,
            alpha,
            ..
        } => {
            let path = circle(place.point(*center), *radius);
            put(layers, pool, index, &path, Ink::Stroke(*width), *alpha)
        }
        Shape::Polygon { points, alpha, .. } => {
            let path = polyline(points.iter().map(|&p| place.point(p)), true);
            put(layers, pool, index, &path, Ink::Fill, *alpha)
        }
        Shape::Wave {
            line,
            baseline,
            stroke,
            fill_alpha,
            alpha,
            ..
        } => {
            let (first, last) = match (line.first(), line.last()) {
                (Some(first), Some(last)) => (first.0, last.0),
                _ => (0.0, 0.0),
            };
            let area = polyline(
                std::iter::once(place.point((first, *baseline)))
                    .chain(line.iter().map(|&p| place.point(p)))
                    .chain(std::iter::once(place.point((last, *baseline)))),
                true,
            );
            let index = put(layers, pool, index, &area, Ink::Fill, fill_alpha * alpha);
            let curve = polyline(line.iter().map(|&p| place.point(p)), false);
            put(layers, pool, index, &curve, Ink::Stroke(*stroke), *alpha)
        }
    }
}

/// A rectangle with its corners rounded by `radius`, at most half its
/// shorter side: Core Graphics refuses more.
fn rounded_rect(rect: CGRect, radius: f32) -> CFRetained<CGMutablePath> {
    let path = CGMutablePath::new();
    let (w, h) = (rect.size.width, rect.size.height);
    if w > 0.0 && h > 0.0 {
        let radius = CGFloat::from(radius).clamp(0.0, w.min(h) / 2.0);
        let radius = if radius.is_nan() { 0.0 } else { radius };
        // SAFETY: no transform; the radius fits the rectangle.
        unsafe {
            CGMutablePath::add_rounded_rect(Some(&path), ptr::null(), rect, radius, radius);
        }
    }
    path
}

/// A circle of `radius` about `center`.
fn circle(center: CGPoint, radius: f32) -> CFRetained<CGMutablePath> {
    let path = CGMutablePath::new();
    let radius = CGFloat::from(radius).max(0.0);
    let rect = CGRect::new(
        CGPoint::new(center.x - radius, center.y - radius),
        CGSize::new(2.0 * radius, 2.0 * radius),
    );
    // SAFETY: no transform.
    unsafe { CGMutablePath::add_ellipse_in_rect(Some(&path), ptr::null(), rect) };
    path
}

/// A line through `points`, closed when `closed`.
fn polyline(mut points: impl Iterator<Item = CGPoint>, closed: bool) -> CFRetained<CGMutablePath> {
    let path = CGMutablePath::new();
    if let Some(first) = points.next() {
        // SAFETY: no transform.
        unsafe {
            CGMutablePath::move_to_point(Some(&path), ptr::null(), first.x, first.y);
            for p in points {
                CGMutablePath::add_line_to_point(Some(&path), ptr::null(), p.x, p.y);
            }
        }
        if closed {
            CGMutablePath::close_subpath(Some(&path));
        }
    }
    path
}
