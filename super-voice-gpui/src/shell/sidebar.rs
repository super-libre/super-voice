// SPDX-License-Identifier: GPL-3.0-only
//! The pages: each feature's in a panel with its name and its readiness, then
//! what both use, and at the foot what the app has for itself.
//!
//! In a wide window, a sidebar, with "Go to or run…" at its top. In a compact
//! window, the same list as a 48 px rail of icons: the names hide, so each
//! feature's readiness is a bare dot on its Models icon (the status bar says
//! it in words) and each tooltip names the feature ("Text to speech ›
//! Models"). In a narrow window, the list in a drawer.
//!
//! The foot stays in place while the rest scrolls. The kit's `Sidebar` gives
//! its rows no panel to sit in and its list no more than one margin, so the
//! frame is drawn here; the rows are the kit's own (`SidebarMenuItem`).
//!
//! The list takes the keyboard as the pages' lists do (`ui::key_list`): Tab
//! reaches it once, Up and Down move the keyboard's row, Enter shows its page.

use std::rc::Rc;

use gpui_kit::Role;
use gpui_kit::base::ScrollBounce;
use gpui_kit::base::actions::{Confirm, SelectDown, SelectUp};
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::Button;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::sidebar::{SidebarItem as _, SidebarMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, ThemeStyled as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Div, ElementId, FocusHandle, FontWeight, InteractiveElement as _,
    IntoElement, Keystroke, ParentElement as _, RenderOnce, ScrollHandle,
    StatefulInteractiveElement as _, Styled, TestSupportExt as _, WeakEntity, Window, div, img, px,
    rems,
};
use super_voice_app_core::pages::readiness::{Feature, Readiness};
use super_voice_app_core::state::ListCursor;

use super::{Shell, version};
use crate::assets::app_icon;
use crate::pages::{Page, Section, SidebarMark};
use crate::t;
use crate::theme::feature_panel;
use crate::ui::status::{Dot, StatusDot, StatusPill, dot_color};
use crate::ui::width::WindowSize;

/// What the pages' list shows, read from the shell.
#[derive(Clone)]
pub struct Nav {
    /// The page shown; `None` while the Connection page is.
    shown: Option<Page>,
    /// The daemon is down: the pages that need it are dimmed.
    down: bool,
    readiness: [(Feature, Readiness); 2],
    marks: Vec<(Page, SidebarMark)>,
    /// Finish setup is listed: something macOS has to allow is missing.
    setup_row: bool,
    keys: NavKeys,
}

/// The keyboard's place in the list of pages, and where it is scrolled to.
#[derive(Clone)]
pub struct NavKeys {
    focus: FocusHandle,
    scroll: ScrollHandle,
    cursor: ListCursor,
}

impl NavKeys {
    pub fn new(cx: &App) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            scroll: ScrollHandle::new(),
            cursor: ListCursor::default(),
        }
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    /// Give the list the keyboard's focus.
    #[cfg(feature = "screenshot")]
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    /// Scroll the list to its last page above the foot.
    #[cfg(feature = "screenshot")]
    pub fn scroll_to_end(&self) {
        self.scroll.scroll_to_bottom();
    }
}

impl Shell {
    /// Move the keyboard's row in the list of pages, and scroll it into view.
    fn step_page(&mut self, down: bool, cx: &mut Context<Self>) {
        let nav = Nav::read(self, cx);
        let rows: Vec<&str> = nav.reachable().map(Page::slug).collect();
        self.nav_keys
            .cursor
            .step(&rows, nav.shown.map(Page::slug), down);
        let at = Nav::read(self, cx).keyboard_row();
        if let Some(group) = at.and_then(|page| nav.scrolled_group(page)) {
            self.nav_keys.scroll.scroll_to_item(group);
        }
        cx.notify();
    }

    /// Show the page the keyboard is on: Enter was pressed on it.
    fn open_keyboard_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = Nav::read(self, cx).keyboard_row() {
            self.go(page, window, cx);
        }
    }
}

impl Nav {
    pub fn read(shell: &Shell, cx: &App) -> Self {
        let readiness = shell.shared.readiness.read(cx);
        Self {
            setup_row: shell.setup_row_shown(cx),
            shown: shell.page_shown(cx),
            down: shell.shared.connection.read(cx).is_down(),
            readiness: Feature::ALL.map(|feature| (feature, readiness.of(feature))),
            marks: shell
                .pages
                .iter()
                .filter_map(|(page, handle)| Some((*page, handle.sidebar_mark(cx)?)))
                .collect(),
            keys: shell.nav_keys.clone(),
        }
    }

    /// The groups listed, in order: Finish setup's only while it is.
    fn sections(&self) -> impl Iterator<Item = Section> + use<> {
        let setup = self.setup_row;
        Section::ALL
            .into_iter()
            .filter(move |section| *section != Section::Setup || setup)
    }

    fn dimmed(&self, page: Page) -> bool {
        self.down && page.needs_daemon()
    }

    /// The pages the keyboard reaches, in order: all but the dimmed ones.
    fn reachable(&self) -> impl Iterator<Item = Page> {
        self.sections()
            .flat_map(Section::pages)
            .filter(|page| !self.dimmed(*page))
    }

    /// The page the keyboard is on.
    fn keyboard_row(&self) -> Option<Page> {
        let rows: Vec<&str> = self.reachable().map(Page::slug).collect();
        let at = self
            .keys
            .cursor
            .current(&rows, self.shown.map(Page::slug))?;
        self.reachable().find(|page| page.slug() == at)
    }

    /// Which child of the scrolling list `page`'s group is, `None` for a page
    /// at the foot.
    fn scrolled_group(&self, page: Page) -> Option<usize> {
        self.sections()
            .filter(|section| *section != Section::Footer)
            .position(|section| section == page.section())
    }

    fn readiness(&self, feature: Feature) -> Readiness {
        self.readiness
            .iter()
            .find(|(f, _)| *f == feature)
            .map_or(Readiness::Unknown, |(_, r)| *r)
    }

    fn mark(&self, page: Page) -> Option<SidebarMark> {
        self.marks
            .iter()
            .find(|(p, _)| *p == page)
            .map(|(_, mark)| *mark)
    }

    /// The pages of `section`, each showing its page through `pick`.
    fn items(&self, section: Section, pick: &Pick) -> Vec<NavItem> {
        section
            .pages()
            .map(|page| NavItem {
                page,
                active: self.shown == Some(page),
                disabled: self.dimmed(page),
                dot: page.feature().map(|feature| self.readiness(feature).dot()),
                mark: self.mark(page),
                pick: pick.clone(),
            })
            .collect()
    }
}

/// What picking a page does.
type Pick = Rc<dyn Fn(Page, &mut Window, &mut App)>;

/// The sidebar of a wide window, or its rail in a compact one.
pub fn sidebar(shell: &Shell, size: WindowSize, cx: &mut Context<Shell>) -> impl IntoElement {
    let rail = size == WindowSize::Compact;
    let weak = cx.weak_entity();
    let theme = cx.theme();
    v_flex()
        .id("sidebar")
        .flex_shrink_0()
        .h_full()
        .w(size.navigation())
        .bg(theme.tokens.sidebar)
        .border_r_1()
        .border_color(theme.sidebar_border)
        .when(!rail, |sidebar| {
            sidebar.child(div().px_3().pt_3().child(palette_field(
                "sidebar-palette",
                weak.clone(),
                cx,
            )))
        })
        .child(PageList {
            nav: Nav::read(shell, cx),
            shell: weak,
            rail,
        })
}

/// The drawer's list of pages (narrow windows): the sidebar's, without "Go to
/// or run…", which the title bar has. It fills the sheet, so its foot is at
/// the window's.
pub fn drawer(nav: &Nav, shell: WeakEntity<Shell>) -> impl IntoElement {
    v_flex().absolute().inset_0().child(PageList {
        nav: nav.clone(),
        shell,
        rail: false,
    })
}

/// The list of pages: the groups, which scroll when the window is short, and
/// the foot under them, which stays.
#[derive(IntoElement)]
struct PageList {
    nav: Nav,
    shell: WeakEntity<Shell>,
    /// Icons alone, 48 px wide.
    rail: bool,
}

impl RenderOnce for PageList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { nav, shell, rail } = self;
        let pick: Pick = {
            let shell = shell.clone();
            Rc::new(move |page, window, cx| {
                _ = shell.update(cx, |shell, cx| shell.go(page, window, cx));
            })
        };
        // The keyboard's row has the ring while the list has the focus and
        // the last input was a key, as in the pages' lists.
        let ringed = (nav.keys.is_focused(window) && window.last_input_was_keyboard())
            .then(|| nav.keyboard_row())
            .flatten();

        let mut above = None;
        let mut groups = Vec::new();
        for section in nav.sections().filter(|s| *s != Section::Footer) {
            let rows = rows(nav.items(section, &pick), rail, ringed, window, cx);
            let group = match section.feature() {
                Some(feature) => {
                    panel(feature, nav.readiness(feature), rows, rail, cx).into_any_element()
                }
                // In line with the panels' rows.
                None => rows.when(!rail, Styled::px_1).into_any_element(),
            };
            // 8 px between the panels. A row in no panel has room of its own
            // around its name or icon, so it sits closer: 4 px, and 2 on the
            // rail, where that puts its icon 8 px from the panel.
            let in_panel = section.feature().is_some();
            let group = div().flex_shrink_0().child(group);
            groups.push(match above {
                None => group,
                Some(true) if in_panel => group.pt_2(),
                Some(_) if rail => group.pt_0p5(),
                Some(_) => group.pt_1(),
            });
            above = Some(in_panel);
        }
        let foot = rows(nav.items(Section::Footer, &pick), rail, ringed, window, cx);

        let theme = cx.theme();
        let scroll = nav.keys.scroll.clone();
        let [down, up] = [true, false].map(|down| {
            let shell = shell.clone();
            move |cx: &mut App| {
                _ = shell.update(cx, |shell, cx| shell.step_page(down, cx));
            }
        });
        v_flex()
            .id("pages")
            .test_support()
            .key_context("List")
            .track_focus(&nav.keys.focus)
            .role(Role::Tree)
            .on_action(move |_: &SelectDown, _, cx| down(cx))
            .on_action(move |_: &SelectUp, _, cx| up(cx))
            .on_action(move |_: &Confirm, window, cx| {
                _ = shell.update(cx, |shell, cx| shell.open_keyboard_page(window, cx));
            })
            .flex_1()
            .min_h_0()
            .w_full()
            .text_color(theme.sidebar_foreground)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(ScrollBounce::new(
                        "pages-bounce",
                        &scroll,
                        v_flex()
                            .id("pages-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&scroll)
                            .map(|list| if rail { list.p_2() } else { list.p_3() })
                            .children(groups),
                    ))
                    .vertical_scrollbar(&scroll),
            )
            .child(
                div()
                    .id("pages-foot")
                    .test_support()
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(theme.sidebar_border)
                    .py_2()
                    .map(|foot| if rail { foot.px_2() } else { foot.px_4() })
                    .child(foot),
            )
    }
}

/// A group's rows, one under the other; the `ringed` page's has the theme's
/// focus ring.
fn rows(
    items: Vec<NavItem>,
    rail: bool,
    ringed: Option<Page>,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let radius = cx.theme().radius;
    let rows: Vec<Div> = items
        .into_iter()
        .map(|item| {
            let page = item.page;
            let id = ElementId::Name(format!("page-{}", page.slug()).into());
            let row = if rail {
                item.rail_item(id, cx)
            } else {
                item.menu_item().render(id, window, cx).into_any_element()
            };
            div()
                .relative()
                .rounded(radius)
                .child(row)
                .when(ringed == Some(page), |row| row.focus_ring_style(window, cx))
        })
        .collect();
    v_flex()
        .map(|list| {
            if rail {
                list.gap(px(1.))
            } else {
                list.gap_0p5()
            }
        })
        .children(rows)
}

/// A feature's panel: its name and its readiness over its pages. On the rail,
/// its pages alone. The corners are round the rows' own.
fn panel(feature: Feature, readiness: Readiness, rows: Div, rail: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let panel = v_flex().bg(feature_panel(cx));
    if rail {
        return panel
            .mx(px(-2.))
            .p(px(2.))
            .rounded(theme.radius + px(2.))
            .child(rows);
    }
    let heading = h_flex()
        .id(ElementId::Name(format!("heading-{}", feature.key()).into()))
        .test_support()
        // A pill with no room beside the name goes under it.
        .flex_wrap()
        .justify_between()
        .gap_x_2()
        .gap_y_0p5()
        .px_2()
        .py_1()
        .child(
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .text_sm()
                .line_height(rems(1.25))
                .font_weight(FontWeight::MEDIUM)
                .child(t(feature.key())),
        )
        .child(StatusPill::new(readiness.dot(), t(readiness.key())));
    panel
        .gap_0p5()
        .p_1()
        .rounded(theme.radius + px(4.))
        .child(heading)
        .child(rows)
}

/// The app's icon, name and version.
pub fn brand(cx: &App) -> impl IntoElement + use<> {
    h_flex()
        .gap_2()
        .items_center()
        .min_w_0()
        .child(img(app_icon(px(32.))).size_8().flex_shrink_0())
        .child(
            v_flex()
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t("app-title")),
                )
                .child(
                    // Normal weight, also in the drawer's title, which is
                    // semibold.
                    div()
                        .text_xs()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(cx.theme().muted_foreground)
                        .child(version()),
                ),
        )
}

/// "Go to or run…" with its keys: opens the palette.
pub fn palette_field(id: &'static str, shell: WeakEntity<Shell>, cx: &App) -> Button {
    let muted = cx.theme().muted_foreground;
    Button::new(id)
        .w_full()
        .child(
            h_flex()
                .w_full()
                .gap_2()
                .items_center()
                .text_color(muted)
                .child(Icon::new(IconName::Search).size_3p5())
                .child(div().flex_1().child(t("go-to-or-run")))
                .child(Kbd::new(
                    Keystroke::parse(super::PALETTE_KEYS).expect("the palette's keys"),
                )),
        )
        .on_click(move |_, window, cx| {
            _ = shell.update(cx, |shell, cx| shell.open_palette(window, cx));
        })
}

/// A page in the sidebar.
#[derive(Clone)]
struct NavItem {
    page: Page,
    active: bool,
    disabled: bool,
    /// The feature's dot, on a Models icon in the rail.
    dot: Option<Dot>,
    mark: Option<SidebarMark>,
    pick: Pick,
}

impl NavItem {
    /// The kit's item, as the expanded sidebar has it.
    fn menu_item(self) -> SidebarMenuItem {
        let pick = self.pick.clone();
        let page = self.page;
        SidebarMenuItem::new(t(page.key()))
            .icon(page.icon())
            .accessibility_label(page.full_name())
            .active(self.active)
            .disable(self.disabled)
            .on_click(move |_, window, cx| pick(page, window, cx))
            .when(self.mark.is_some() || page.is_preview(), |item| {
                let mark = self.mark;
                item.suffix(move |_, cx| suffix(page.is_preview(), mark, cx))
            })
    }

    /// The rail's icon: the kit's collapsed item, drawn here so the feature's
    /// dot can sit on its icon. Same size, colours and tooltip.
    fn rail_item(self, id: ElementId, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let pick = self.pick.clone();
        let page = self.page;
        let name = page.full_name();
        let icon: Icon = page.icon();
        let badge = match (self.dot, self.mark) {
            (Some(dot), _) => Some(dot_color(dot, cx)),
            (None, Some(SidebarMark::Update)) => Some(theme.info),
            (None, Some(SidebarMark::NeedsSetup)) => Some(dot_color(Dot::Yellow, cx)),
            _ => None,
        };
        let icon = match badge {
            Some(color) => Badge::new()
                .dot()
                .color(color)
                .child(icon)
                .into_any_element(),
            None => icon.into_any_element(),
        };
        let accent = theme.tokens.sidebar_accent;
        let accent_text = theme.sidebar_accent_foreground;
        let muted = theme.muted_foreground;
        div()
            .id(id)
            .test_support()
            .w_full()
            .child(
                h_flex()
                    .id("item")
                    .w_full()
                    .h(px(28.))
                    .justify_center()
                    .rounded(theme.radius)
                    .text_sm()
                    .child(icon)
                    .when(self.active, |row| row.bg(accent).text_color(accent_text))
                    .when(!self.active && !self.disabled, |row| {
                        row.hover(|row| row.bg(accent.opacity(0.8)).text_color(accent_text))
                    })
                    .when(self.disabled, |row| row.text_color(muted))
                    .when(!self.disabled, |row| {
                        row.on_click(move |_, window, cx| pick(page, window, cx))
                    })
                    .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx)),
            )
            .into_any_element()
    }
}

/// What follows a page's name in the expanded sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Suffix {
    Nothing,
    /// Its Preview tag.
    Tag,
    /// Its mark.
    Mark(SidebarMark),
    /// Its Preview tag, then its mark, as Assistants with a plugin update
    /// has. The mark stays last, so its dot lines up with the other pages'.
    TagAndMark(SidebarMark),
}

impl Suffix {
    /// A page's, `preview` or not, with `mark`.
    const fn of(preview: bool, mark: Option<SidebarMark>) -> Self {
        match (preview, mark) {
            (true, Some(mark)) => Self::TagAndMark(mark),
            (true, None) => Self::Tag,
            (false, Some(mark)) => Self::Mark(mark),
            (false, None) => Self::Nothing,
        }
    }
}

/// What follows a page's name in the expanded sidebar: its Preview tag, its
/// mark, or both ([`Suffix`]).
fn suffix(preview: bool, mark: Option<SidebarMark>, cx: &App) -> AnyElement {
    let tag = || crate::ui::page_header::preview_tag().into_any_element();
    match Suffix::of(preview, mark) {
        Suffix::TagAndMark(mark) => h_flex()
            .gap_2()
            .items_center()
            .child(tag())
            .child(mark_element(mark, cx))
            .into_any_element(),
        Suffix::Tag => tag(),
        Suffix::Mark(mark) => mark_element(mark, cx),
        Suffix::Nothing => div().into_any_element(),
    }
}

/// A page's mark in the expanded sidebar: its count, muted, or a dot.
fn mark_element(mark: SidebarMark, cx: &App) -> AnyElement {
    match mark {
        SidebarMark::Count(0) => div().into_any_element(),
        SidebarMark::Count(count) => div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(count.to_string())
            .into_any_element(),
        SidebarMark::Update => div()
            .flex_shrink_0()
            .size(px(7.))
            .rounded_full()
            .bg(cx.theme().info)
            .into_any_element(),
        SidebarMark::NeedsSetup => StatusDot::new(Dot::Yellow).into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Assistants is a preview page: with a plugin update it shows both its
    /// tag and the update dot, the dot last; without one, the tag alone.
    #[test]
    fn a_preview_page_with_an_update_shows_its_tag_and_the_dot() {
        assert!(Page::Assistants.is_preview());
        assert!(
            Page::Assistants.reads_while_hidden(),
            "its mark comes from what it reads"
        );
        assert_eq!(
            Suffix::of(Page::Assistants.is_preview(), Some(SidebarMark::Update)),
            Suffix::TagAndMark(SidebarMark::Update)
        );
        assert_eq!(Suffix::of(true, None), Suffix::Tag);
        assert_eq!(
            Suffix::of(false, Some(SidebarMark::Update)),
            Suffix::Mark(SidebarMark::Update)
        );
        assert_eq!(Suffix::of(false, None), Suffix::Nothing);
    }

    #[cfg(target_os = "linux")]
    fn nav(cx: &App) -> Nav {
        Nav {
            shown: Some(Page::SttModels),
            down: false,
            readiness: Feature::ALL.map(|feature| (feature, Readiness::Ready)),
            marks: Vec::new(),
            setup_row: false,
            keys: NavKeys::new(cx),
        }
    }

    /// Up and Down go through the pages in the order listed, the foot's last,
    /// and pass over the dimmed ones.
    #[cfg(target_os = "linux")]
    #[gpui_kit::test]
    fn the_keyboard_passes_over_the_dimmed_pages(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            let mut nav = nav(cx);
            assert!(nav.reachable().eq(Page::ALL.into_iter().skip(1)));
            nav.down = true;
            assert!(nav.reachable().eq([
                Page::Shortcuts,
                Page::Settings,
                Page::Updates,
                Page::About
            ]));
            assert_eq!(nav.keyboard_row(), Some(Page::Shortcuts));
        });
    }

    /// The list laid out, in a window that is never shown.
    #[cfg(target_os = "linux")]
    mod layout {
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{
            AppContext as _, Bounds, Pixels, Render, ScrollDelta, TestAppContext,
            VisualTestContext, point,
        };

        use super::*;

        /// The drawer's list, or the rail's, `size` wide and high.
        struct Pages {
            nav: Nav,
            size: (f32, f32),
        }

        /// The rail's width; every other list here is the drawer's.
        const RAIL: f32 = 48.;

        impl Render for Pages {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let shell = WeakEntity::new_invalid();
                let list = if self.size.0 > RAIL {
                    drawer(&self.nav, shell).into_any_element()
                } else {
                    let nav = self.nav.clone();
                    let rail = true;
                    let list = PageList { nav, shell, rail };
                    v_flex().size_full().child(list).into_any_element()
                };
                div()
                    .relative()
                    .w(px(self.size.0))
                    .h(px(self.size.1))
                    .child(list)
            }
        }

        fn open(
            size: (f32, f32),
            change: impl FnOnce(&mut Nav),
            cx: &mut TestAppContext,
        ) -> VisualTestContext {
            cx.update(gpui_kit::init);
            let (window, _) = cx
                .update(|cx| {
                    let mut nav = nav(cx);
                    change(&mut nav);
                    gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |_, cx| {
                        cx.new(|_| Pages { nav, size })
                    })
                })
                .expect("the window opens");
            let mut cx = VisualTestContext::from_window(window, cx);
            cx.update(|window, cx| window.render_frame(cx));
            cx
        }

        fn bounds(id: &'static str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
            cx.update(|window, _| window.find(id).bounds())
        }

        /// Each feature's name is over its pages in its panel, 8 px from the
        /// other's, and 4 px from the rows in no panel.
        #[gpui_kit::test]
        fn the_panels_stand_apart(cx: &mut TestAppContext) {
            for setup_row in [false, true] {
                let mut cx = open((280., 700.), |nav| nav.setup_row = setup_row, cx);
                let mut at = |id| bounds(id, &mut cx);
                // A panel has 4 px around its name and its pages.
                let edge = px(4.);
                let stt = at("heading-speech-to-text");
                let top = if setup_row {
                    let setup = at("page-finish-setup");
                    assert_eq!(setup.top(), px(12.));
                    setup.bottom() + px(4.)
                } else {
                    px(12.)
                };
                assert_eq!(stt.top() - edge, top);
                assert_eq!(at("page-stt-models").top(), stt.bottom() + px(2.));
                let tts = at("heading-text-to-speech");
                let stt_ends = at("page-stt-behavior").bottom() + edge;
                assert_eq!(tts.top() - edge, stt_ends + px(8.));
                let tts_ends = at("page-tts-behavior").bottom() + edge;
                let library = at("page-library");
                assert_eq!(library.top(), tts_ends + px(4.));
                // Every row starts and ends on the same line.
                for id in ["page-stt-models", "page-tts-models", "page-settings"] {
                    assert_eq!(at(id).left(), library.left(), "{id}");
                    assert_eq!(at(id).right(), library.right(), "{id}");
                }
            }
        }

        /// On the rail, 8 px between the panels too, and 2 px from a panel to
        /// a row in none.
        #[gpui_kit::test]
        fn the_rails_panels_stand_apart(cx: &mut TestAppContext) {
            let mut cx = open((RAIL, 700.), |nav| nav.setup_row = true, cx);
            let mut at = |id| bounds(id, &mut cx);
            // A panel has 2 px around its pages.
            let edge = px(2.);
            let setup = at("page-finish-setup");
            assert_eq!(at("page-stt-models").top() - edge, setup.bottom() + px(2.));
            let stt_ends = at("page-stt-behavior").bottom() + edge;
            assert_eq!(at("page-tts-models").top() - edge, stt_ends + px(8.));
            let tts_ends = at("page-tts-behavior").bottom() + edge;
            assert_eq!(at("page-library").top(), tts_ends + px(2.));
        }

        /// In a short window the list scrolls to its last page, and the foot
        /// stays at the window's, all of it in view.
        #[gpui_kit::test]
        fn the_foot_stays_while_the_list_scrolls(cx: &mut TestAppContext) {
            let mut cx = open((280., 400.), |_| {}, cx);
            let foot = bounds("pages-foot", &mut cx);
            assert_eq!(foot.bottom(), px(400.));
            assert!(bounds("page-assistants", &mut cx).bottom() > foot.top());
            cx.update(|window, cx| {
                let far = ScrollDelta::Pixels(point(px(0.), px(-2000.)));
                window.scroll("page-notes", far, cx);
                window.render_frame(cx);
            });
            assert_eq!(bounds("pages-foot", &mut cx), foot);
            assert_eq!(
                bounds("page-assistants", &mut cx).bottom(),
                foot.top() - px(12.)
            );
            let about = bounds("page-about", &mut cx);
            assert_eq!(about.bottom(), px(400.) - px(8.));
        }

        /// A pill beside the feature's name, or under it when both don't fit.
        #[gpui_kit::test]
        fn a_pill_with_no_room_goes_under_the_name(cx: &mut TestAppContext) {
            for (width, height) in [(280., 28.), (170., 50.)] {
                let mut cx = open((width, 700.), |_| {}, cx);
                let heading = bounds("heading-speech-to-text", &mut cx);
                assert_eq!(heading.size.height, px(height), "{width} px wide");
                let models = bounds("page-stt-models", &mut cx);
                assert_eq!(models.top(), heading.bottom() + px(2.));
            }
        }
    }
}
