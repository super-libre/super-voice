// SPDX-License-Identifier: GPL-3.0-only
//! The main button of a page, a card or a dialog: the kit's `Button` in the
//! accent colour, pale while it is disabled. The kit draws a disabled one at
//! half strength, which in the accent colour looks like a button that works,
//! and its theme has no colour for it.
//!
//! Every main button is one of these: `clippy.toml` refuses the kit's own
//! `primary()` anywhere else in the app.
//!
//! ```ignore
//! MainButton::new("save").label(t("save")).disabled(!can_save).on_click(save)
//! ```

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable, Icon, Sizable, Size};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ClickEvent, ElementId, Hsla, IntoElement, RenderOnce, SharedString, StyleRefinement,
    Styled, Window,
};

/// How strong the accent colour is behind a disabled button's words.
const DISABLED_FILL: f32 = 0.15;
/// How strong the muted text colour is in a disabled button's words.
const DISABLED_WORDS: f32 = 0.5;

/// A main button.
#[derive(IntoElement)]
pub struct MainButton {
    button: Button,
    disabled: bool,
}

impl MainButton {
    #[must_use]
    // reason: the one place the kit's primary button is made.
    #[allow(clippy::disallowed_methods)]
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            button: Button::new(id).primary(),
            disabled: false,
        }
    }

    #[must_use]
    pub fn icon(mut self, icon: impl Into<Icon>) -> Self {
        self.button = self.button.icon(icon.into());
        self
    }

    #[must_use]
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.button = self.button.label(label);
        self
    }

    /// Its name for a screen reader, for a button that is only an icon.
    #[must_use]
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.button = self.button.accessibility_label(label);
        self
    }

    #[must_use]
    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.button = self.button.tooltip(tooltip);
        self
    }

    /// Busy: a spinner, and no presses. It keeps its colour, unless it is
    /// disabled too.
    #[must_use]
    pub fn loading(mut self, loading: bool) -> Self {
        self.button = self.button.loading(loading);
        self
    }

    #[must_use]
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.button = self.button.on_click(handler);
        self
    }
}

impl Disableable for MainButton {
    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Sizable for MainButton {
    fn with_size(mut self, size: impl Into<Size>) -> Self {
        self.button = self.button.with_size(size);
        self
    }
}

impl Styled for MainButton {
    fn style(&mut self) -> &mut StyleRefinement {
        self.button.style()
    }
}

impl RenderOnce for MainButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (fill, words) = disabled_colours(cx);
        self.button
            .disabled(self.disabled)
            .when(self.disabled, |button| button.bg(fill).text_color(words))
    }
}

/// What a disabled main button is filled with, and the colour of its words.
fn disabled_colours(cx: &App) -> (Hsla, Hsla) {
    let theme = cx.theme();
    (
        theme.button_primary.opacity(DISABLED_FILL),
        theme.muted_foreground.opacity(DISABLED_WORDS),
    )
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use gpui_kit::component::{ActiveTheme as _, Disableable as _, Theme, ThemeMode};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        App, AppContext as _, Context, Hsla, IntoElement, ParentElement as _, Render, Rgba,
        Styled as _, TestAppContext, VisualTestContext, Window, div, rgb,
    };

    use super::{MainButton, disabled_colours};

    /// A page with one main button, disabled or busy as asked.
    struct Page {
        disabled: bool,
        busy: bool,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            // Off the corner, where the mouse rests.
            div().flex().p_8().child(
                MainButton::new("save")
                    .label("Save")
                    .loading(self.busy)
                    .disabled(self.disabled),
            )
        }
    }

    /// Whether anything is painted in `colour`, with the button `disabled` and
    /// `busy`.
    fn paints(colour: Hsla, disabled: bool, busy: bool, cx: &mut TestAppContext) -> bool {
        let opened = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, move |_, cx| {
                cx.new(|_| Page { disabled, busy })
            })
        });
        let (window, _) = cx
            .foreground_executor
            .block_test(opened)
            .expect("the window opens");
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.update(|window, cx| {
            window.render_frame(cx);
            window
                .painted_quads()
                .iter()
                .any(|quad| quad.background == colour.into())
        })
    }

    /// Whether two colours are the same on a screen, which rounds each channel
    /// to one of 256 steps.
    fn same(one: Hsla, other: Rgba) -> bool {
        let one = Rgba::from(one);
        [(one.r, other.r), (one.g, other.g), (one.b, other.b)]
            .iter()
            .all(|(one, other)| (one - other).abs() <= 1. / 255.)
    }

    fn start(mode: ThemeMode, cx: &mut App) {
        gpui_kit::init(cx);
        crate::theme::install(cx);
        Theme::change(mode, None, cx);
    }

    /// Pale while it is disabled, busy or not, and in the accent colour while
    /// it works. Busy alone is not disabled, so it isn't pale.
    #[gpui_kit::test]
    fn only_a_disabled_one_is_pale(cx: &mut TestAppContext) {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let (pale, accent) = cx.update(|cx| {
                start(mode, cx);
                (disabled_colours(cx).0, cx.theme().button_primary)
            });
            for (disabled, busy) in [(true, false), (true, true)] {
                assert!(paints(pale, disabled, busy, cx), "{mode:?} busy: {busy}");
            }
            assert!(!paints(pale, false, false, cx), "{mode:?}");
            assert!(!paints(pale, false, true, cx), "{mode:?} busy");
            assert!(paints(accent, false, false, cx), "{mode:?}");
        }
    }

    /// The fill and the words of a disabled one, as measured on the screen
    /// before the kit drew its own at half strength.
    #[gpui_kit::test]
    fn a_disabled_one_has_these_colours(cx: &mut TestAppContext) {
        for (mode, fill, words) in [
            (ThemeMode::Light, 0x00e5_e3fb, 0x009b_9aa6),
            (ThemeMode::Dark, 0x0017_182c, 0x0068_6973),
        ] {
            cx.update(|cx| {
                start(mode, cx);
                let (pale, muted) = disabled_colours(cx);
                let page = cx.theme().background;
                let pale = page.blend(pale);
                assert!(same(pale, rgb(fill)), "{mode:?}: {pale:?}");
                let muted = pale.blend(muted);
                assert!(same(muted, rgb(words)), "{mode:?}: {muted:?}");
            });
        }
    }
}
