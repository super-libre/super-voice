// SPDX-License-Identifier: GPL-3.0-only
//! A notice in a page: an icon, a title when it has one, and a sentence. The
//! kit's neutral `Alert`, with a title that wraps. The kit cuts a title to
//! one line, which an inspector's width is too little for.
//!
//! ```ignore
//! Notice::new("key", icon, t("library-key-notice")).title(t("api-key-required"))
//! ```

use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ElementId, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

/// A notice.
#[derive(IntoElement)]
pub struct Notice {
    id: ElementId,
    icon: Icon,
    title: Option<SharedString>,
    message: SharedString,
}

impl Notice {
    /// `message` beside `icon`, which wears its status's colour.
    #[must_use]
    pub fn new(
        id: impl Into<ElementId>,
        icon: impl Into<Icon>,
        message: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon: icon.into(),
            title: None,
            message: message.into(),
        }
    }

    /// What it is about, over the message, on as many lines as it takes.
    #[must_use]
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }
}

impl RenderOnce for Notice {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .id(self.id)
            .role(Role::Alert)
            .w_full()
            .items_start()
            .gap_3()
            .px_4()
            .py_2p5()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .text_color(theme.foreground)
            .text_sm()
            // Beside the first line, as the kit sets it.
            .child(div().flex_shrink_0().mt(px(5.)).child(self.icon))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .when_some(self.title, |words, title| {
                        words.child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                    })
                    .child(self.message),
            )
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use gpui_kit::component::IconName;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
        Render, Styled as _, TestAppContext, VisualTestContext, Window, div, px,
    };

    use super::Notice;

    /// A page `width` wide with a notice titled `title`.
    struct Page {
        title: &'static str,
        width: Pixels,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().flex().child(
                div()
                    .debug_selector(|| "notice".into())
                    .w(self.width)
                    .child(
                        Notice::new("notice", IconName::TriangleAlert, "Why.").title(self.title),
                    ),
            )
        }
    }

    /// How tall the notice is.
    fn height(title: &'static str, width: Pixels, cx: &mut TestAppContext) -> Pixels {
        cx.update(gpui_kit::init);
        let opened = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, move |_, cx| {
                cx.new(|_| Page { title, width })
            })
        });
        let (window, _) = cx
            .foreground_executor
            .block_test(opened)
            .expect("the window opens");
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.update(|window, cx| window.render_frame(cx));
        cx.debug_bounds("notice").expect("drawn").size.height
    }

    /// A title too long for its notice goes on to a second line rather than
    /// being cut off, and one that fits takes one.
    #[gpui_kit::test]
    fn a_long_title_wraps(cx: &mut TestAppContext) {
        let long = "Ne fonctionne pas sur cet ordinateur, quelle que soit la carte graphique";
        let one_line = height("Titre", px(300.), cx);
        assert!(
            height(long, px(300.), cx) > one_line,
            "the title is cut off"
        );
        assert_eq!(height(long, px(1000.), cx), one_line);
    }
}
