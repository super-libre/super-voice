// SPDX-License-Identifier: GPL-3.0-only
//! The title bar on Linux, in place of the kit's `TitleBar`.
//!
//! The kit draws one look of window buttons for Windows and Linux: squares as
//! tall as the bar, with a red close button that fills the window's rounded
//! corner. It can leave them out (`window_controls(false)`) but not style
//! them, so this bar does what the kit's does on Linux, with round buttons,
//! all filled the same when hovered, as COSMIC and GNOME draw theirs. GNOME
//! has the app draw its own buttons whatever the app asks for, so they are
//! drawn here on every desktop.
//!
//! It has the part of the kit's API that [`super::title_bar`] uses, so that
//! file reads the same on every platform.

use std::rc::Rc;

use gpui_kit::base::Button;
use gpui_kit::component::{
    ActiveTheme as _, GlobalState, Icon, IconName, InteractiveElementExt as _, Sizable as _,
    TITLE_BAR_HEIGHT, h_flex, window_corner_radii,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Decorations, Edges, InteractiveElement as _, IntoElement,
    MAX_BUTTONS_PER_SIDE, MouseButton, MouseMoveEvent, ParentElement, Pixels, Refineable as _,
    RenderOnce, SharedString, StatefulInteractiveElement as _, StyleRefinement, Styled,
    Subscription, Tiling, Window, WindowButton, WindowButtonLayout, WindowControls, div,
    linear_color_stop, linear_gradient, px,
};

use crate::t;

/// The bar's line at its bottom.
const LINE: Pixels = px(1.);
/// The space before the title, when no button is there.
const TITLE_PADDING: Pixels = px(12.);
/// A button's circle, which shows its state.
const CIRCLE: Pixels = px(24.);
const ICON: Pixels = px(16.);
/// Between two circles. Each button takes clicks over half of it.
const GAP: Pixels = px(4.);
/// From the window's edge to the nearest circle.
const EDGE: Pixels = px(5.);
/// From the last circle to the title, on the left.
const BEFORE_TITLE: Pixels = px(10.);
/// From the bar's own controls to the first circle, on the right, less the
/// 4 px those controls leave after them.
const AFTER_CONTROLS: Pixels = px(6.);
/// What the kit's resize edge takes inside the window's border, on each side
/// that can be resized. The buttons leave it alone: one that took the press
/// would keep it from resizing the window.
const RESIZE_EDGE: Pixels = px(3.);

type OnClose = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The bar. Its children go between the buttons on its left and right.
#[derive(IntoElement)]
pub struct TitleBar {
    style: StyleRefinement,
    children: Vec<AnyElement>,
    on_close: Option<OnClose>,
}

impl TitleBar {
    pub fn new() -> Self {
        Self {
            style: StyleRefinement::default(),
            children: Vec::new(),
            on_close: None,
        }
    }

    /// What the close button does, in place of closing the window.
    pub fn on_close_window(
        mut self,
        f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }
}

impl Styled for TitleBar {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for TitleBar {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

/// What the bar keeps between frames.
struct BarState {
    /// The bar is pressed, and the pointer's next motion moves the window.
    should_move: bool,
    /// Draws the bar again when the desktop's button layout changes.
    _button_layout: Subscription,
}

impl BarState {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            should_move: false,
            _button_layout: cx.observe_button_layout_changed(window, |_, _, cx| cx.notify()),
        }
    }
}

impl RenderOnce for TitleBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_state(cx, BarState::new);
        let layout = cx
            .button_layout()
            .unwrap_or_else(WindowButtonLayout::linux_default);
        // With server decorations the desktop draws a title bar of its own,
        // buttons and window menu included.
        let tiling = match window.window_decorations() {
            Decorations::Client { tiling } => Some(tiling),
            Decorations::Server => None,
        };
        let controls = |side, buttons| {
            let tiling = tiling?;
            let buttons = shown_buttons(buttons, window.window_controls());
            (!buttons.is_empty()).then(|| Controls {
                side,
                buttons,
                tiling,
                on_close: self.on_close.clone(),
            })
        };
        let left = controls(Side::Left, layout.left);
        let right = controls(Side::Right, layout.right);
        let radii = window_corner_radii(window, cx);
        let theme = cx.theme();
        // The kit's own colours for the bar.
        let top = theme.title_bar.blend(theme.background.opacity(0.45));
        let fill = linear_gradient(
            180.,
            linear_color_stop(top, 0.),
            linear_color_stop(theme.title_bar, 1.),
        );

        let mut bar = h_flex()
            .id("title-bar")
            .flex_shrink_0()
            .h(TITLE_BAR_HEIGHT)
            .rounded_tl(radii.top_left)
            .rounded_tr(radii.top_right)
            .border_b(LINE)
            .border_color(theme.title_bar_border)
            .bg(fill);
        bar.style().refine(&self.style);

        let title_first = left.is_none();
        bar.on_double_click(|_, window, _| window.zoom_window())
            // A press moves the window on the pointer's first motion, not at
            // once, so a click and a double click still arrive.
            .on_mouse_down(
                MouseButton::Left,
                window.listener_for(&state, |state, _, window, cx| {
                    // A control in the bar that took the press prevents the
                    // default: its click must not move the window.
                    state.should_move = !window.default_prevented();
                    GlobalState::suppress_text_selection(cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                window.listener_for(&state, |state, _, _, _| state.should_move = false),
            )
            .on_mouse_down_out(
                window.listener_for(&state, |state, _, _, _| state.should_move = false),
            )
            .on_mouse_move(window.listener_for(
                &state,
                |state, event: &MouseMoveEvent, window, cx| {
                    let pressed = event.pressed_button == Some(MouseButton::Left);
                    if std::mem::take(&mut state.should_move) && pressed {
                        gpui_kit::base::TextSelection::end(window, cx);
                        cx.stop_active_drag(window);
                        window.start_window_move();
                    }
                },
            ))
            .children(left)
            .child(
                h_flex()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .justify_between()
                    .when(title_first, |content| content.pl(TITLE_PADDING))
                    .when(tiling.is_some(), |content| {
                        content.on_mouse_down(MouseButton::Right, |event, window, _| {
                            window.show_window_menu(event.position);
                        })
                    })
                    .children(self.children),
            )
            .children(right)
    }
}

/// One side's buttons, in the desktop's order, without the ones the
/// compositor can't honour: a tiling one may not minimize or maximize.
fn shown_buttons(
    side: [Option<WindowButton>; MAX_BUTTONS_PER_SIDE],
    supported: WindowControls,
) -> Vec<WindowButton> {
    side.into_iter()
        .flatten()
        .filter(|button| match button {
            WindowButton::Minimize => supported.minimize,
            WindowButton::Maximize => supported.maximize,
            WindowButton::Close => true,
        })
        .collect()
}

/// The end of the bar some buttons are at.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

/// The buttons at one end of the bar.
#[derive(IntoElement)]
struct Controls {
    side: Side,
    buttons: Vec<WindowButton>,
    /// The window's edges that the app doesn't resize from: all of them when
    /// maximized, and always on COSMIC, which resizes from outside the window.
    tiling: Tiling,
    on_close: Option<OnClose>,
}

impl RenderOnce for Controls {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (outermost, edge_is_tiled) = match self.side {
            Side::Left => (0, self.tiling.left),
            Side::Right => (self.buttons.len() - 1, self.tiling.right),
        };
        let resize_edge = |tiled| if tiled { px(0.) } else { RESIZE_EDGE };
        let (top, outer) = (resize_edge(self.tiling.top), resize_edge(edge_is_tiled));
        let side = self.side;
        h_flex()
            .flex_shrink_0()
            .h_full()
            .pt(top)
            .map(|row| match side {
                Side::Left => row.pl(outer).pr(BEFORE_TITLE - GAP / 2.),
                Side::Right => row.pr(outer).pl(AFTER_CONTROLS - GAP / 2.),
            })
            .children(self.buttons.into_iter().enumerate().map(|(ix, button)| {
                let outside = if ix == outermost {
                    EDGE - outer
                } else {
                    GAP / 2.
                };
                let (left, right) = match side {
                    Side::Left => (outside, GAP / 2.),
                    Side::Right => (GAP / 2., outside),
                };
                ControlButton {
                    button,
                    space: Edges {
                        top: (TITLE_BAR_HEIGHT - LINE - CIRCLE) / 2. - top,
                        right,
                        bottom: px(0.),
                        left,
                    },
                    on_close: self.on_close.clone(),
                }
            }))
    }
}

/// One button: a circle, in an area that takes clicks from the bar's top to
/// its bottom and up to the next button's, so that a maximized window closes
/// from the screen's corner.
#[derive(IntoElement)]
struct ControlButton {
    button: WindowButton,
    /// What the area has around the circle.
    space: Edges<Pixels>,
    on_close: Option<OnClose>,
}

impl RenderOnce for ControlButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            button,
            space,
            on_close,
        } = self;
        let (id, icon, name) = match button {
            WindowButton::Minimize => ("minimize", IconName::WindowMinimize, "window-minimize"),
            WindowButton::Maximize if window.is_maximized() => {
                ("restore", IconName::WindowRestore, "window-restore")
            }
            WindowButton::Maximize => ("maximize", IconName::WindowMaximize, "window-maximize"),
            WindowButton::Close => ("close", IconName::WindowClose, "window-close"),
        };
        let group = SharedString::from(format!("window-button-{id}"));
        let foreground = cx.theme().foreground;
        // A window in the background dims its buttons. GPUI draws the window
        // again when it gains or loses the focus.
        let resting = if window.is_window_active() {
            foreground
        } else {
            foreground.opacity(0.5)
        };
        // GPUI keeps the pointer's last place in the window, so a button at the
        // edge would stay filled once the pointer left past it.
        let pointer_is_here = window.is_window_hovered();
        // Every button fills the same, close included. The theme's
        // `secondary_active` is no good for the press: in dark it is fainter
        // than the hover.
        let circle = div()
            .id("circle")
            .flex()
            .items_center()
            .justify_center()
            .size(CIRCLE)
            .rounded_full()
            .text_color(resting)
            // Set even while the pointer is away: GPUI only follows the hover
            // of an element that has a hover style.
            .group_hover(group.clone(), |style| {
                if pointer_is_here {
                    style.bg(foreground.opacity(0.1)).text_color(foreground)
                } else {
                    style
                }
            })
            .group_active(group.clone(), |style| {
                style.bg(foreground.opacity(0.2)).text_color(foreground)
            })
            .child(Icon::new(icon).with_size(ICON));
        Button::new(id)
            .group(group)
            .accessibility_label(t(name))
            // Not in the Tab order, and a press leaves the focus where it is:
            // the desktop's own keys do what these buttons do.
            .focusable(false)
            .h_full()
            .items_start()
            .pt(space.top)
            .pl(space.left)
            .pr(space.right)
            // The bar doesn't see the press, so it neither moves the window
            // nor takes a double click on a button as its own.
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(move |event, window, cx| {
                cx.stop_propagation();
                match button {
                    WindowButton::Minimize => window.minimize_window(),
                    WindowButton::Maximize => window.zoom_window(),
                    WindowButton::Close => match &on_close {
                        Some(on_close) => on_close(event, window, cx),
                        None => window.remove_window(),
                    },
                }
            })
            .child(circle)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Bounds, Context, Decorations, IntoElement, Modifiers, MouseButton,
        MouseDownEvent, MouseUpEvent, ParentElement as _, Pixels, Point, Render, TestAppContext,
        Tiling, VisualTestContext, Window, WindowButton, WindowControls, div, point, px,
    };

    use super::{CIRCLE, EDGE, GAP, TitleBar, shown_buttons};

    const FLOATING: Decorations = Decorations::Client {
        tiling: Tiling {
            top: false,
            left: false,
            right: false,
            bottom: false,
        },
    };
    const MAXIMIZED: Decorations = Decorations::Client {
        tiling: Tiling {
            top: true,
            left: true,
            right: true,
            bottom: true,
        },
    };

    struct Page {
        closes: Rc<Cell<usize>>,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let closes = self.closes.clone();
            TitleBar::new()
                .on_close_window(move |_, _, _| closes.set(closes.get() + 1))
                .child(div().child("Super Voice"))
        }
    }

    /// A window with the bar, and how often its close button ran.
    fn open(
        decorations: Decorations,
        cx: &mut TestAppContext,
    ) -> (VisualTestContext, Rc<Cell<usize>>) {
        cx.update(gpui_kit::init);
        let closes = Rc::new(Cell::new(0));
        let page = Page {
            closes: closes.clone(),
        };
        let opened = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| page)
            })
        });
        let (window, _) = cx
            .foreground_executor
            .block_test(opened)
            .expect("the window opens");
        cx.simulate_window_decorations_change(window, decorations);
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.update(|window, cx| window.render_frame(cx));
        (cx, closes)
    }

    fn bounds(cx: &mut VisualTestContext, id: &'static str) -> Bounds<Pixels> {
        cx.update(|window, _| window.find(id).bounds())
    }

    /// Press, move a little, release, as a hand often does.
    fn click_with_drift(cx: &mut VisualTestContext, at: Point<Pixels>) {
        let drift = point(at.x - px(1.), at.y);
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(drift, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(drift, MouseButton::Left, Modifiers::default());
    }

    /// On the bar, clear of the title and the buttons.
    fn empty_bar(cx: &mut VisualTestContext) -> Point<Pixels> {
        let minimize = bounds(cx, "minimize");
        point(minimize.left() - px(60.), minimize.center().y)
    }

    #[test]
    fn the_buttons_follow_the_desktop_and_the_compositor() {
        let side = [
            Some(WindowButton::Close),
            Some(WindowButton::Minimize),
            Some(WindowButton::Maximize),
        ];
        let all = WindowControls::default();
        assert_eq!(
            shown_buttons(side, all),
            [
                WindowButton::Close,
                WindowButton::Minimize,
                WindowButton::Maximize
            ]
        );
        let tiling = WindowControls {
            minimize: false,
            maximize: false,
            ..all
        };
        assert_eq!(shown_buttons(side, tiling), [WindowButton::Close]);
        assert_eq!(shown_buttons([None; 3], all), []);
    }

    #[gpui_kit::test]
    fn the_desktop_draws_the_buttons_with_its_own_decorations(cx: &mut TestAppContext) {
        let (mut cx, _) = open(Decorations::Server, cx);
        for id in ["minimize", "maximize", "close"] {
            let found = cx.update(|window, _| window.try_find(id));
            assert!(found.is_none(), "{id} is drawn twice");
        }
    }

    #[gpui_kit::test]
    fn the_click_areas_touch_and_have_names(cx: &mut TestAppContext) {
        let (mut cx, _) = open(MAXIMIZED, cx);
        let [minimize, maximize, close] =
            ["minimize", "maximize", "close"].map(|id| bounds(&mut cx, id));
        assert_eq!(minimize.right(), maximize.left());
        assert_eq!(maximize.right(), close.left());
        assert_eq!(maximize.size.width, CIRCLE + GAP);
        assert_eq!(close.size.width, GAP / 2. + CIRCLE + EDGE);
        let width = cx.update(|window, _| window.viewport_size().width);
        assert_eq!(close.right(), width);
        assert_eq!(close.top(), px(0.));
        for id in ["minimize", "maximize", "close"] {
            let label = cx.update(|window, _| window.find(id).label().map(str::to_owned));
            assert!(label.is_some_and(|label| !label.is_empty()), "{id}");
        }
    }

    /// The test window's `start_window_move` and `zoom` panic, so these also
    /// check that the bar gets neither the press nor the double click.
    #[gpui_kit::test]
    fn a_press_on_a_button_stays_with_it(cx: &mut TestAppContext) {
        let (mut cx, closes) = open(FLOATING, cx);
        let close = bounds(&mut cx, "close").center();
        click_with_drift(&mut cx, close);
        assert_eq!(closes.get(), 1);
        cx.update(|window, cx| window.double_click("close", cx));
        assert_eq!(closes.get(), 3);
    }

    #[gpui_kit::test]
    fn a_maximized_window_closes_from_the_screens_corner(cx: &mut TestAppContext) {
        let (mut cx, closes) = open(MAXIMIZED, cx);
        let width = cx.update(|window, _| window.viewport_size().width);
        cx.simulate_click(point(width - px(0.5), px(0.5)), Modifiers::default());
        assert_eq!(closes.get(), 1);
    }

    #[gpui_kit::test]
    fn a_floating_window_resizes_from_its_corner(cx: &mut TestAppContext) {
        let (mut cx, closes) = open(FLOATING, cx);
        let close = bounds(&mut cx, "close");
        // Inside the window's border, beside and above the button.
        let beside = point(close.right() + px(1.), close.center().y);
        let above = point(close.center().x, close.top() - px(1.));
        for at in [beside, above] {
            cx.simulate_click(at, Modifiers::default());
        }
        assert_eq!(closes.get(), 0);
    }

    #[gpui_kit::test]
    #[should_panic(expected = "not implemented")]
    fn a_drag_on_the_bar_moves_the_window(cx: &mut TestAppContext) {
        let (mut cx, _) = open(FLOATING, cx);
        let at = empty_bar(&mut cx);
        click_with_drift(&mut cx, at);
    }

    #[gpui_kit::test]
    #[should_panic(expected = "not implemented")]
    fn a_double_click_on_the_bar_zooms_the_window(cx: &mut TestAppContext) {
        let (mut cx, _) = open(FLOATING, cx);
        let at = empty_bar(&mut cx);
        cx.simulate_event(MouseDownEvent {
            position: at,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
            click_count: 2,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: at,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
            click_count: 2,
        });
    }

    #[gpui_kit::test]
    #[should_panic(expected = "not implemented")]
    fn a_right_click_on_the_bar_opens_the_window_menu(cx: &mut TestAppContext) {
        let (mut cx, _) = open(FLOATING, cx);
        let at = empty_bar(&mut cx);
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    }
}
