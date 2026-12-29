// SPDX-License-Identifier: GPL-3.0-only
//! A page's header: where it is (its feature, then its name), its title, a
//! line about it, and its actions on the right.
//!
//! A page can open a page of its own in its place, such as one assistant's
//! on the Assistants page ([`PageHeader::sub_page`]): the breadcrumb then
//! starts with an arrow that goes back to the page, and has a third part, the
//! page's name in it goes back too, and the title is the sub page's, with
//! what leads it and a badge after it, the line about it under it.
//!
//! The description sits beside the title in a wide window when it fits there
//! on one line, and under the title otherwise, as in a compact window. In a
//! narrow window the title bar names the page, so the header keeps only its
//! actions.
//!
//! ```ignore
//! PageHeader::new(Page::SttModels).description(t("models-description")).action(button)
//! ```

use gpui_kit::component::breadcrumb::{Breadcrumb, BreadcrumbItem};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, ClickEvent, FontWeight, IntoElement, ParentElement as _, Pixels, RenderOnce,
    SharedString, Styled as _, Window, canvas, div, px, rems,
};

use super::width::{self, WindowSize};
use crate::pages::Page;
use crate::shell::{Back, SHELL_CONTEXT};
use crate::{t, t_with};

/// What a header action is taken to need before it is first drawn.
const ACTION_GUESS: f32 = 200.;

/// The gaps between the title, the description and the actions, with some
/// room to spare.
const GAPS: Pixels = px(40.);

/// The breadcrumb's words, with room for its chevron.
fn crumbs(page: Page) -> SharedString {
    format!("{} > {}", t(page.section().key()), t(page.key())).into()
}

/// How wide `text` is on one line, at `size` rems and `weight`, in the
/// window's font.
pub fn text_width(text: &str, size: f32, weight: FontWeight, window: &Window) -> Pixels {
    let style = window.text_style();
    let mut run = style.to_run(text.len());
    run.font.weight = weight;
    let font_size = rems(size).to_pixels(window.rem_size());
    window
        .text_system()
        .shape_line(
            SharedString::from(text.to_string()),
            font_size,
            &[run],
            None,
        )
        .width
}

/// The tag that marks a preview page ([`Page::is_preview`]), beside its name
/// in the header and the sidebar.
#[must_use]
pub fn preview_tag() -> Tag {
    Tag::secondary().small().child(t("preview-page"))
}

/// The breadcrumb and the page's name, with its preview tag.
fn title(page: Page) -> impl IntoElement {
    v_flex()
        .flex_shrink_0()
        .gap_0p5()
        .child(
            Breadcrumb::new()
                .child(t(page.section().key()))
                .child(t(page.key())),
        )
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t(page.key())),
                )
                .when(page.is_preview(), |row| row.child(preview_tag())),
        )
}

type OnBack = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A page opened in its page's place: its name, and what goes back.
struct SubPage {
    name: SharedString,
    on_back: OnBack,
    lead: Option<AnyElement>,
    badge: Option<AnyElement>,
}

/// The arrow at the start of a sub page's breadcrumb, back to `page`. It is
/// as tall as the breadcrumb's line, whatever room its own box takes, and its
/// point starts where the title and the line under it do.
fn back_arrow(page: Page, on_back: OnBack) -> impl IntoElement {
    let label = t_with("back-to", &[("page", &t(page.key()))]);
    Button::new("back-to-page")
        .ghost()
        .small()
        .icon(IconName::ArrowLeft)
        .accessibility_label(label.clone())
        .tooltip_with_action(label, &Back, Some(SHELL_CONTEXT))
        .my_neg_0p5()
        .ml_neg_2()
        .on_click(move |event, window, cx| on_back(event, window, cx))
}

/// The breadcrumb and title of a sub page: "← General › Assistants › Claude
/// Code", the arrow and the page's name going back, over what leads the name,
/// the name and its badge.
fn sub_title(page: Page, sub: SubPage) -> impl IntoElement {
    let on_back = sub.on_back;
    let arrow = back_arrow(page, on_back.clone());
    v_flex()
        .flex_1()
        .min_w_0()
        .gap_0p5()
        .child(
            h_flex().gap_1().items_center().child(arrow).child(
                Breadcrumb::new()
                    .child(t(page.section().key()))
                    .child(
                        BreadcrumbItem::new(t(page.key()))
                            .on_click(move |event, window, cx| on_back(event, window, cx)),
                    )
                    .child(sub.name.clone()),
            ),
        )
        .child(
            h_flex()
                .gap_2p5()
                .items_center()
                .min_w_0()
                .children(sub.lead)
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(sub.name),
                )
                .children(sub.badge),
        )
}

/// A page's header.
#[derive(IntoElement)]
pub struct PageHeader {
    page: Page,
    description: Option<SharedString>,
    actions: Vec<AnyElement>,
    sub_page: Option<SubPage>,
}

impl PageHeader {
    #[must_use]
    pub fn new(page: Page) -> Self {
        Self {
            page,
            description: None,
            actions: Vec::new(),
            sub_page: None,
        }
    }

    /// A page opened in the page's place, named `name`; `on_back` goes back
    /// to the page, from the arrow at the breadcrumb's start or the page's
    /// name in it.
    #[must_use]
    pub fn sub_page(
        mut self,
        name: impl Into<SharedString>,
        on_back: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.sub_page = Some(SubPage {
            name: name.into(),
            on_back: Rc::new(on_back),
            lead: None,
            badge: None,
        });
        self
    }

    /// What leads a sub page's name, such as its tile.
    #[must_use]
    pub fn lead(mut self, lead: impl IntoElement) -> Self {
        if let Some(sub) = self.sub_page.as_mut() {
            sub.lead = Some(lead.into_any_element());
        }
        self
    }

    /// What follows a sub page's name, such as its status.
    #[must_use]
    pub fn badge(mut self, badge: impl IntoElement) -> Self {
        if let Some(sub) = self.sub_page.as_mut() {
            sub.badge = Some(badge.into_any_element());
        }
        self
    }

    /// One line about the page.
    #[must_use]
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// A control at the end of the header, after any before it.
    #[must_use]
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }
}

impl PageHeader {
    /// A sub page's header: its breadcrumb and title, its actions on the
    /// right, and the line about it under them.
    fn render_sub_page(mut self, window: &mut Window, cx: &mut App) -> AnyElement {
        let Some(sub) = self.sub_page.take() else {
            return div().into_any_element();
        };
        v_flex()
            .px(width::page_padding(window))
            .pt_4()
            .pb_3()
            .gap_1()
            .child(
                h_flex()
                    .gap_3()
                    .items_end()
                    .child(sub_title(self.page, sub))
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap_2()
                            .items_center()
                            .children(self.actions),
                    ),
            )
            .when_some(self.description, |header, text| {
                header.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(text),
                )
            })
            .into_any_element()
    }
}

impl RenderOnce for PageHeader {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.sub_page.is_some() {
            return self.render_sub_page(window, cx);
        }
        let size = WindowSize::of(window);
        let padding = width::page_padding(window);
        // How wide the actions were drawn last: what the description
        // beside the title leaves them. Before the first frame, a button's
        // width each.
        let drawn = window
            .use_keyed_state(("page-header-actions", self.page as usize), cx, |_, _| {
                Rc::new(Cell::new(None::<Pixels>))
            })
            .read(cx)
            .clone();
        let actions_width = if self.actions.is_empty() {
            px(0.)
        } else {
            #[allow(clippy::cast_precision_loss)]
            let guess = px(ACTION_GUESS * self.actions.len() as f32);
            drawn.get().unwrap_or(guess)
        };
        let actions = (!self.actions.is_empty()).then(|| {
            let drawn = drawn.clone();
            h_flex()
                .relative()
                .flex_shrink_0()
                .gap_2()
                .items_center()
                .children(self.actions)
                .child(
                    canvas(
                        move |bounds, _, _| drawn.set(Some(bounds.size.width)),
                        |_, (), _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
        });
        if size == WindowSize::Narrow {
            return div()
                .when_some(actions, |header, actions| {
                    header
                        .flex()
                        .justify_end()
                        .px(padding)
                        .pt_3()
                        .child(actions)
                })
                .into_any_element();
        }
        let description = |text: SharedString| {
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        };
        let title = title(self.page);
        // Beside the title only when it fits there on one line: wrapped
        // beside it, it would start on the breadcrumb's line.
        let beside = size == WindowSize::Wide
            && self.description.as_ref().is_some_and(|text| {
                let title =
                    text_width(&t(self.page.key()), 1.25, FontWeight::SEMIBOLD, window).max(
                        text_width(&crumbs(self.page), 0.875, FontWeight::NORMAL, window),
                    );
                let room = width::content(window) - padding * 2. - title - actions_width - GAPS;
                text_width(text, 0.875, FontWeight::NORMAL, window) <= room
            });
        let (inline, under) = if beside {
            (self.description, None)
        } else {
            (None, self.description)
        };
        v_flex()
            .px(padding)
            .pt_4()
            .pb_3()
            .gap_1()
            .child(
                h_flex()
                    .gap_3()
                    .items_end()
                    .child(title)
                    .map(|row| match inline {
                        Some(text) => row.child(description(text).flex_1().min_w_0().pb_0p5()),
                        None => row.child(div().flex_1()),
                    })
                    .children(actions),
            )
            .when_some(under, |header, text| header.child(description(text)))
            .into_any_element()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Context, Render, TestAppContext, VisualTestContext};

    use super::*;

    /// Assistants' header, with Claude Code's page open in its place or not,
    /// counting how many times it is asked to go back.
    struct Header {
        open: bool,
        backs: Rc<Cell<usize>>,
    }

    impl Render for Header {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let header = PageHeader::new(Page::Assistants).description("What it does");
            if !self.open {
                return header;
            }
            let backs = self.backs.clone();
            header.sub_page("Claude Code", move |_, _, _| backs.set(backs.get() + 1))
        }
    }

    fn draw(open: bool, cx: &mut TestAppContext) -> (VisualTestContext, Rc<Cell<usize>>) {
        cx.update(gpui_kit::init);
        let backs = Rc::new(Cell::new(0));
        let header = Header {
            open,
            backs: backs.clone(),
        };
        let opened = cx.update(|cx| {
            gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, move |_, cx| {
                cx.new(|_| header)
            })
        });
        let (window, _) = cx
            .foreground_executor
            .block_test(opened)
            .expect("the window opens");
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.update(|window, cx| window.render_frame(cx));
        (cx, backs)
    }

    /// A sub page's breadcrumb starts with an arrow, named for the page it
    /// goes back to, that goes back once a press.
    #[gpui_kit::test]
    fn the_arrow_goes_back_from_a_sub_page(cx: &mut TestAppContext) {
        let (mut cx, backs) = draw(true, cx);
        let label = cx.update(|window, _| {
            let arrow = window.find("back-to-page");
            arrow.label().map(str::to_owned)
        });
        assert_eq!(label.as_deref(), Some("Back to Assistants"));
        cx.update(|window, cx| window.click("back-to-page", cx));
        assert_eq!(backs.get(), 1);
    }

    /// The page itself has nothing to go back to.
    #[gpui_kit::test]
    fn a_page_itself_has_no_arrow(cx: &mut TestAppContext) {
        let (mut cx, _) = draw(false, cx);
        let arrow = cx.update(|window, _| window.try_find("back-to-page").is_some());
        assert!(!arrow);
    }
}
