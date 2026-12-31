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
//! While one of a page's own pages is open in its place ([`SubPage`]: an
//! assistant's), all of them are listed under it, set in to its name along a
//! line, as the kit's submenu is, and the one open is the row selected.
//! Picking one opens it; picking the page shows the page itself. Otherwise
//! they are hidden, with nothing to fold or unfold by hand, and the page's
//! row has the mark one of them would. The rail always leaves them out, as
//! the kit's does.
//!
//! The foot stays in place while the rest scrolls, which it does by itself
//! only to show the one of a page's own just opened ([`NavKeys::follow`]). The kit's `Sidebar` gives
//! its rows no panel to sit in and its list no more than one margin, so the
//! frame is drawn here; the rows are the kit's own (`SidebarMenuItem`).
//!
//! The list takes the keyboard as the pages' lists do (`ui::key_list`): Tab
//! reaches it once, Up and Down move the keyboard's row, Enter shows its page.

use std::cell::Cell;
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
    AnyElement, App, Bounds, Context, Div, ElementId, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, Keystroke, ParentElement as _, Pixels, RenderOnce,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled, TestSupportExt as _,
    WeakEntity, Window, canvas, div, img, point, px, rems,
};
use super_voice_app_core::pages::readiness::{Feature, Readiness};
use super_voice_app_core::state::ListCursor;

use super::{Shell, version};
use crate::assets::app_icon;
use crate::pages::{Page, Section, SidebarMark, SubPage};
use crate::t;
use crate::theme::feature_panel;
use crate::ui::status::{Dot, StatusDot, StatusPill, dot_color};
use crate::ui::width::WindowSize;

/// A row of the list: a page, or one of a page's own pages. Each is a place
/// the window shows, which Back and Forward move through
/// ([`super::history`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub(super) page: Page,
    /// The page's own page the row is, by its id; `None` for the page itself.
    pub(super) sub: Option<&'static str>,
}

impl Row {
    /// The page itself.
    pub(super) const fn page(page: Page) -> Self {
        Self { page, sub: None }
    }

    /// The page of `page`'s own named `sub`.
    pub(super) const fn sub(page: Page, sub: &'static str) -> Self {
        Self {
            page,
            sub: Some(sub),
        }
    }

    /// A name for the row, the same in every language: `assistants`,
    /// `assistants-claude-code`.
    pub(super) fn slug(self) -> String {
        match self.sub {
            None => self.page.slug().to_string(),
            Some(sub) => format!("{}-{sub}", self.page.slug()),
        }
    }
}

/// What the pages' list shows, read from the shell.
#[derive(Clone)]
pub struct Nav {
    /// Icons alone, 48 px wide.
    rail: bool,
    /// The page shown; `None` while the Connection page is.
    shown: Option<Page>,
    /// The daemon is down: the pages that need it are dimmed.
    down: bool,
    readiness: [(Feature, Readiness); 2],
    marks: Vec<(Page, SidebarMark)>,
    /// Each page's own pages, which [`Nav::sub_pages`] lists under it; none
    /// on the rail.
    sub_pages: Vec<(Page, Vec<SubPage>)>,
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
    /// The page's own page that is open, as [`Self::follow`] was last told.
    open: Option<Row>,
    /// It was opened since the list was last drawn, which scrolls to it once.
    reveal: Rc<Cell<bool>>,
}

impl NavKeys {
    pub fn new(cx: &App) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            scroll: ScrollHandle::new(),
            cursor: ListCursor::default(),
            open: None,
            reveal: Rc::default(),
        }
    }

    /// `open` is the page's own page that is open now, `None` for none. When
    /// it is another than before, the list scrolls to its row once, as it is
    /// next drawn (in a narrow window, as the drawer opens). It stays where
    /// it is otherwise, so that the user can scroll it by hand.
    fn follow(&mut self, open: Option<Row>) {
        if self.open != open {
            self.open = open;
            self.reveal.set(open.is_some());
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
    /// Have the list scroll to the page's own page that is open, once, when it
    /// has just been opened, whatever opened it.
    pub fn follow_sub_page(&mut self, cx: &App) {
        let open = self.page_shown(cx).and_then(|page| {
            let own = self.handle(page).sub_pages(cx);
            let open = own.iter().find(|own| own.open)?;
            Some(Row::sub(page, open.id))
        });
        self.nav_keys.follow(open);
    }

    /// Move the keyboard's row in the list of pages, or in its `rail`, and
    /// scroll it into view.
    fn step_page(&mut self, rail: bool, down: bool, cx: &mut Context<Self>) {
        let nav = Nav::read(self, rail, cx);
        let rows: Vec<String> = nav.reachable().map(Row::slug).collect();
        let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
        let selected = nav.selected().map(Row::slug);
        self.nav_keys.cursor.step(&rows, selected.as_deref(), down);
        if let Some(row) = Nav::read(self, rail, cx).keyboard_row() {
            nav.scroll_to_group(row.page);
        }
        cx.notify();
    }

    /// Show the row the keyboard is on: Enter was pressed on it.
    fn open_keyboard_row(&mut self, rail: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = Nav::read(self, rail, cx).keyboard_row() {
            self.go_to_row(row, window, cx);
        }
    }

    /// Show what `row` is: a page, or one of a page's own.
    pub(super) fn go_to_row(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        match row.sub {
            None => self.go(row.page, window, cx),
            Some(id) => self.go_to_sub_page(row.page, id, window, cx),
        }
    }
}

impl Nav {
    /// The list as it is now: names, or the `rail`'s icons.
    pub fn read(shell: &Shell, rail: bool, cx: &App) -> Self {
        let readiness = shell.shared.readiness.read(cx);
        Self {
            rail,
            setup_row: shell.setup_row_shown(cx),
            shown: shell.page_shown(cx),
            down: shell.shared.connection.read(cx).is_down(),
            readiness: Feature::ALL.map(|feature| (feature, readiness.of(feature))),
            marks: shell
                .pages
                .iter()
                .filter_map(|(page, handle)| Some((*page, handle.sidebar_mark(cx)?)))
                .collect(),
            sub_pages: shell
                .pages
                .iter()
                .filter(|_| !rail)
                .map(|(page, handle)| (*page, handle.sub_pages(cx)))
                .filter(|(_, own)| !own.is_empty())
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

    /// `page`'s own pages listed under it: all of them while the window shows
    /// one, and none otherwise, also when `page` was left with one open.
    fn sub_pages(&self, page: Page) -> &[SubPage] {
        self.sub_pages
            .iter()
            .filter(|_| self.shown == Some(page))
            .find(|(p, own)| *p == page && own.iter().any(|own| own.open))
            .map_or(&[], |(_, own)| own)
    }

    /// The row selected: the page shown, or the one of its own it has open.
    fn selected(&self) -> Option<Row> {
        let page = self.shown?;
        let open = self.sub_pages(page).iter().find(|own| own.open);
        Some(open.map_or(Row::page(page), |own| Row::sub(page, own.id)))
    }

    /// The rows the keyboard reaches, in order: each page and its own under
    /// it, all but the dimmed ones.
    fn reachable(&self) -> impl Iterator<Item = Row> {
        self.sections()
            .flat_map(Section::pages)
            .filter(|page| !self.dimmed(*page))
            .flat_map(|page| {
                let own = self.sub_pages(page).iter();
                std::iter::once(Row::page(page)).chain(own.map(move |own| Row::sub(page, own.id)))
            })
    }

    /// The row the keyboard is on.
    fn keyboard_row(&self) -> Option<Row> {
        let rows: Vec<String> = self.reachable().map(Row::slug).collect();
        let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
        let selected = self.selected().map(Row::slug);
        let at = self.keys.cursor.current(&rows, selected.as_deref())?;
        self.reachable().find(|row| row.slug() == at)
    }

    /// Scroll `page`'s group into view: the last one to the list's end, which
    /// leaves its last row's focus ring clear of the foot. A page at the foot
    /// is always in view.
    fn scroll_to_group(&self, page: Page) {
        let scroll = &self.keys.scroll;
        match page.section() {
            Section::Footer => {}
            Section::General => scroll.scroll_to_bottom(),
            section => {
                if let Some(group) = self.sections().position(|s| s == section) {
                    scroll.scroll_to_item(group);
                }
            }
        }
    }

    fn readiness(&self, feature: Feature) -> Readiness {
        self.readiness
            .iter()
            .find(|(f, _)| *f == feature)
            .map_or(Readiness::Unknown, |(_, r)| *r)
    }

    /// `page`'s mark, unless one of its own listed under it has the same,
    /// which says it once and where it is.
    fn mark(&self, page: Page) -> Option<SidebarMark> {
        self.marks
            .iter()
            .find(|(p, _)| *p == page)
            .map(|(_, mark)| *mark)
            .filter(|mark| {
                self.sub_pages(page)
                    .iter()
                    .all(|own| own.mark != Some(*mark))
            })
    }

    /// The pages of `section`, each with its own under it, and each row
    /// showing what it is through `pick`.
    fn items(&self, section: Section, pick: &Pick) -> Vec<NavItem> {
        let selected = self.selected();
        let item = |row: Row, name: SharedString, mark: Option<SidebarMark>| NavItem {
            row,
            name,
            active: selected == Some(row),
            disabled: self.dimmed(row.page),
            dot: None,
            mark,
            pick: pick.clone(),
            own: Vec::new(),
        };
        section
            .pages()
            .map(|page| NavItem {
                dot: page.feature().map(|feature| self.readiness(feature).dot()),
                own: self
                    .sub_pages(page)
                    .iter()
                    .map(|own| item(Row::sub(page, own.id), own.name.clone(), own.mark))
                    .collect(),
                ..item(Row::page(page), t(page.key()), self.mark(page))
            })
            .collect()
    }
}

/// What picking a row does.
type Pick = Rc<dyn Fn(Row, &mut Window, &mut App)>;

/// The sidebar of a wide window, or its rail in a compact one.
pub fn sidebar(shell: &Shell, size: WindowSize, cx: &mut Context<Shell>) -> impl IntoElement {
    let nav = Nav::read(shell, size == WindowSize::Compact, cx);
    column(nav, cx.weak_entity(), size, cx)
}

/// The sidebar, or the rail, with `nav`'s list.
fn column(
    nav: Nav,
    shell: WeakEntity<Shell>,
    size: WindowSize,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    v_flex()
        .id("sidebar")
        .flex_shrink_0()
        .h_full()
        .w(size.navigation())
        .bg(theme.tokens.sidebar)
        .border_r_1()
        .border_color(theme.sidebar_border)
        .when(!nav.rail, |sidebar| {
            sidebar.child(div().px_3().pt_3().child(palette_field(
                "sidebar-palette",
                shell.clone(),
                cx,
            )))
        })
        .child(PageList { nav, shell })
}

/// The drawer's list of pages (narrow windows): the sidebar's, without "Go to
/// or run…", which the title bar has. It fills the sheet, so its foot is at
/// the window's.
pub fn drawer(nav: &Nav, shell: WeakEntity<Shell>) -> impl IntoElement {
    v_flex().absolute().inset_0().child(PageList {
        nav: nav.clone(),
        shell,
    })
}

/// The list of pages: the groups, which scroll when the window is short, and
/// the foot under them, which stays.
#[derive(IntoElement)]
struct PageList {
    nav: Nav,
    shell: WeakEntity<Shell>,
}

impl RenderOnce for PageList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { nav, shell } = self;
        let rail = nav.rail;
        let pick: Pick = {
            let shell = shell.clone();
            Rc::new(move |row, window, cx| {
                _ = shell.update(cx, |shell, cx| shell.go_to_row(row, window, cx));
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
            let rows = rows(
                nav.items(section, &pick),
                &nav.keys,
                rail,
                ringed,
                window,
                cx,
            );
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
        let foot = nav.items(Section::Footer, &pick);
        let foot = rows(foot, &nav.keys, rail, ringed, window, cx);

        let theme = cx.theme();
        let scroll = nav.keys.scroll.clone();
        let [down, up] = [true, false].map(|down| {
            let shell = shell.clone();
            move |cx: &mut App| {
                _ = shell.update(cx, |shell, cx| shell.step_page(rail, down, cx));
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
                _ = shell.update(cx, |shell, cx| shell.open_keyboard_row(rail, window, cx));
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
                            .test_support()
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&scroll)
                            // Closer to the foot's line, so that all four
                            // assistants, while listed, fit in a 760 px window.
                            .map(|list| if rail { list.p_2() } else { list.p_3().pb_1() })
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

/// A group's rows, one under the other, each page's own set in under it; the
/// `ringed` one has the theme's focus ring.
fn rows(
    items: Vec<NavItem>,
    keys: &NavKeys,
    rail: bool,
    ringed: Option<Row>,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let radius = cx.theme().radius;
    let rows: Vec<Div> = items
        .into_iter()
        .map(|mut item| {
            let row = item.row;
            let own = std::mem::take(&mut item.own);
            let open = item.active && row.sub.is_some();
            let id = ElementId::Name(format!("page-{}", row.slug()).into());
            let item = if rail {
                item.rail_item(id, cx)
            } else {
                item.menu_item().render(id, window, cx).into_any_element()
            };
            let item = div()
                .relative()
                .rounded(radius)
                .child(item)
                .when(open, |row| row.child(scroll_to(keys)))
                .when(ringed == Some(row), |row| row.focus_ring_style(window, cx));
            if own.is_empty() {
                return item;
            }
            let own = rows(own, keys, rail, ringed, window, cx);
            v_flex().gap_0p5().child(item).child(under(own, cx))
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

/// Over the row of the page's own page that is open: scrolls the list to the
/// row, once, when it has just been opened ([`NavKeys::follow`]).
fn scroll_to(keys: &NavKeys) -> impl IntoElement + use<> {
    let (scroll, reveal) = (keys.scroll.clone(), keys.reveal.clone());
    let measure = move |row: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        if !reveal.take() {
            return;
        }
        let by = into_view(row, scroll.bounds());
        if by == px(0.) {
            return;
        }
        let offset = scroll.offset();
        scroll.set_offset(point(offset.x, offset.y + by));
        // This frame's rows are placed already: draw the next.
        window.defer(cx, |window, _| window.refresh());
    };
    canvas(measure, |_, (), _, _| {}).absolute().inset_0()
}

/// How far to move the list's rows for `row` to be in `view`, 4 px from its
/// edge: not at all when the whole row already is.
fn into_view(row: Bounds<Pixels>, view: Bounds<Pixels>) -> Pixels {
    let room = px(4.);
    if row.top() < view.top() {
        view.top() + room - row.top()
    } else if row.bottom() > view.bottom() {
        view.bottom() - room - row.bottom()
    } else {
        px(0.)
    }
}

/// A page's own pages, under its row: along a line down from its icon's
/// middle, as in the kit's submenu, with their names in line with its name.
fn under(own: Div, cx: &App) -> Div {
    own.ml(rems(0.875))
        .pl(rems(0.4375))
        .border_l_1()
        .border_color(cx.theme().sidebar_border)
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

/// A page in the sidebar, or one of a page's own.
#[derive(Clone)]
struct NavItem {
    row: Row,
    name: SharedString,
    active: bool,
    disabled: bool,
    /// The feature's dot, on a Models icon in the rail.
    dot: Option<Dot>,
    mark: Option<SidebarMark>,
    pick: Pick,
    /// The page's own, listed under it.
    own: Vec<NavItem>,
}

impl NavItem {
    /// The kit's item, as the expanded sidebar has it: a page's with its
    /// icon, one of a page's own with none, as in the kit's submenu.
    fn menu_item(self) -> SidebarMenuItem {
        let Self {
            row,
            name,
            mark,
            pick,
            ..
        } = self;
        let page = row.page;
        let own = row.sub.is_some();
        let label = if own {
            format!("{} › {name}", page.full_name()).into()
        } else {
            page.full_name()
        };
        let preview = page.is_preview() && !own;
        SidebarMenuItem::new(name)
            .when(!own, |item| item.icon(page.icon()))
            .accessibility_label(label)
            .active(self.active)
            .disable(self.disabled)
            .on_click(move |_, window, cx| pick(row, window, cx))
            .when(mark.is_some() || preview, |item| {
                item.suffix(move |_, cx| suffix(preview, mark, cx))
            })
    }

    /// The rail's icon: the kit's collapsed item, drawn here so the feature's
    /// dot can sit on its icon. Same size, colours and tooltip.
    fn rail_item(self, id: ElementId, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let pick = self.pick.clone();
        let target = self.row;
        let page = target.page;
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
                        row.on_click(move |_, window, cx| pick(target, window, cx))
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
            rail: false,
            shown: Some(Page::SttModels),
            down: false,
            readiness: Feature::ALL.map(|feature| (feature, Readiness::Ready)),
            marks: Vec::new(),
            sub_pages: Vec::new(),
            setup_row: false,
            keys: NavKeys::new(cx),
        }
    }

    #[cfg(target_os = "linux")]
    const CLAUDE_CODE: Row = Row::sub(Page::Assistants, "claude-code");
    #[cfg(target_os = "linux")]
    const CODEX: Row = Row::sub(Page::Assistants, "codex");

    /// Assistants with two of its own, `open` the one open and Codex with an
    /// update.
    #[cfg(target_os = "linux")]
    fn with_assistants(open: Option<&str>, nav: &mut Nav) {
        let own = |id: &'static str, name: &'static str, mark| SubPage {
            id,
            name: name.into(),
            open: open == Some(id),
            mark,
        };
        nav.marks = vec![(Page::Assistants, SidebarMark::Update)];
        nav.sub_pages = vec![(
            Page::Assistants,
            vec![
                own("claude-code", "Claude Code", None),
                own("codex", "Codex", Some(SidebarMark::Update)),
            ],
        )];
    }

    /// A row out of view comes in from the side it is on, 4 px from the edge;
    /// one in view, up to the edge itself, stays.
    #[test]
    fn a_row_comes_into_view_from_either_side() {
        let at = |top: f32, height: f32| Bounds {
            origin: point(px(0.), px(top)),
            size: gpui_kit::size(px(200.), px(height)),
        };
        let view = at(100., 300.);
        assert_eq!(into_view(at(100., 28.), view), px(0.));
        assert_eq!(into_view(at(372., 28.), view), px(0.));
        assert_eq!(into_view(at(373., 28.), view), px(-5.));
        assert_eq!(into_view(at(90., 28.), view), px(14.));
    }

    /// The assistants are listed under Assistants only while the window shows
    /// the page of one: all of them, whichever it is. Not on the general page,
    /// nor on another page, also with an assistant left open.
    #[cfg(target_os = "linux")]
    #[gpui_kit::test]
    fn a_pages_own_show_while_one_is_open(cx: &mut gpui_kit::TestAppContext) {
        let listed = |nav: &Nav| -> Vec<Row> {
            nav.reachable()
                .filter(|row| row.page == Page::Assistants)
                .collect()
        };
        cx.update(|cx| {
            let mut nav = nav(cx);
            let alone = [Row::page(Page::Assistants)];
            let all = [Row::page(Page::Assistants), CLAUDE_CODE, CODEX];
            nav.shown = Some(Page::Assistants);
            with_assistants(None, &mut nav);
            assert_eq!(listed(&nav), alone, "on the general page");
            for open in ["claude-code", "codex"] {
                with_assistants(Some(open), &mut nav);
                assert_eq!(listed(&nav), all, "{open} is open");
            }
            nav.shown = Some(Page::SttModels);
            assert_eq!(listed(&nav), alone, "Codex was left open");
        });
    }

    /// The page shown is the row selected, or the one of its own it has open.
    /// One left open on a page not shown is not.
    #[cfg(target_os = "linux")]
    #[gpui_kit::test]
    fn the_page_open_under_another_is_the_one_selected(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            let mut nav = nav(cx);
            with_assistants(Some("codex"), &mut nav);
            assert_eq!(nav.selected(), Some(Row::page(Page::SttModels)));
            nav.shown = Some(Page::Assistants);
            assert_eq!(nav.selected(), Some(CODEX));
            with_assistants(None, &mut nav);
            assert_eq!(nav.selected(), Some(Row::page(Page::Assistants)));
            nav.shown = None;
            assert_eq!(nav.selected(), None, "the Connection page is shown");
        });
    }

    /// The update dot is on the assistant that has the update while it is
    /// listed, and on Assistants while it isn't: never on both.
    #[cfg(target_os = "linux")]
    #[gpui_kit::test]
    fn an_update_is_marked_once(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            let mut nav = nav(cx);
            let update = Some(SidebarMark::Update);
            with_assistants(Some("claude-code"), &mut nav);
            assert_eq!(nav.mark(Page::Assistants), update, "on another page");
            nav.shown = Some(Page::Assistants);
            assert_eq!(nav.mark(Page::Assistants), None, "Codex has it");
            nav.marks.push((Page::Library, SidebarMark::Update));
            assert_eq!(nav.mark(Page::Library), update);
            // The rail lists none of them.
            nav.sub_pages.clear();
            assert_eq!(nav.mark(Page::Assistants), update, "on the rail");
            with_assistants(None, &mut nav);
            nav.marks = vec![(Page::Assistants, SidebarMark::Update)];
            assert_eq!(nav.mark(Page::Assistants), update, "on the general page");
        });
    }

    /// Up and Down go through the pages in the order listed, the foot's last,
    /// and pass over the dimmed ones.
    #[cfg(target_os = "linux")]
    #[gpui_kit::test]
    fn the_keyboard_passes_over_the_dimmed_pages(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            let mut nav = nav(cx);
            let pages = Page::ALL.into_iter().skip(1).map(Row::page);
            assert!(nav.reachable().eq(pages));
            nav.down = true;
            let undimmed = [Page::Shortcuts, Page::Settings, Page::Updates, Page::About];
            assert!(nav.reachable().eq(undimmed.map(Row::page)));
            assert_eq!(nav.keyboard_row(), Some(Row::page(Page::Shortcuts)));
        });
    }

    /// The assistants come between Assistants and the foot, one row each, and
    /// the keyboard starts from the one open.
    #[cfg(target_os = "linux")]
    #[gpui_kit::test]
    fn the_keyboard_goes_through_a_pages_own(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            let mut nav = nav(cx);
            with_assistants(Some("claude-code"), &mut nav);
            nav.shown = Some(Page::Assistants);
            assert_eq!(nav.keyboard_row(), Some(CLAUDE_CODE));
            let rows: Vec<Row> = nav.reachable().collect();
            let from = rows.iter().position(|row| row.page == Page::Assistants);
            assert_eq!(
                rows[from.expect("listed")..][..4],
                [
                    Row::page(Page::Assistants),
                    CLAUDE_CODE,
                    CODEX,
                    Row::page(Page::Settings)
                ]
            );
        });
    }

    /// The keyboard was on an assistant's row as the rows were hidden: it is
    /// on Assistants for the general page, and on the page picked for another.
    #[cfg(target_os = "linux")]
    #[gpui_kit::test]
    fn the_keyboard_leaves_a_row_that_is_hidden(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            let mut nav = nav(cx);
            nav.shown = Some(Page::Assistants);
            with_assistants(Some("claude-code"), &mut nav);
            let rows: Vec<String> = nav.reachable().map(Row::slug).collect();
            let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
            let selected = nav.selected().map(Row::slug);
            nav.keys.cursor.step(&rows, selected.as_deref(), true);
            assert_eq!(nav.keyboard_row(), Some(CODEX));
            with_assistants(None, &mut nav);
            assert_eq!(nav.keyboard_row(), Some(Row::page(Page::Assistants)));
            nav.shown = Some(Page::SttModels);
            assert_eq!(nav.keyboard_row(), Some(Row::page(Page::SttModels)));
        });
    }

    /// The list laid out, in a window that is never shown.
    #[cfg(target_os = "linux")]
    mod layout {
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{
            AppContext as _, Entity, Render, ScrollDelta, TestAppContext, VisualTestContext,
        };

        use super::*;

        /// The sidebar, the rail or the drawer's list, by its width, `size`
        /// wide and high.
        struct Pages {
            nav: Nav,
            size: (f32, f32),
        }

        /// The sidebar's width and the rail's; any other is the drawer's.
        const SIDEBAR: f32 = 255.;
        const RAIL: f32 = 48.;
        const DRAWER: f32 = 280.;

        impl Render for Pages {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let shell = WeakEntity::new_invalid();
                // As the window does.
                let open = self.nav.selected().filter(|row| row.sub.is_some());
                self.nav.keys.follow(open);
                let mut nav = self.nav.clone();
                let window = match self.size.0 {
                    SIDEBAR => Some(WindowSize::Wide),
                    RAIL => Some(WindowSize::Compact),
                    _ => None,
                };
                let list = match window {
                    Some(size) => {
                        nav.rail = size == WindowSize::Compact;
                        column(nav, shell, size, cx).into_any_element()
                    }
                    None => drawer(&nav, shell).into_any_element(),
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
            open_pages(size, change, cx).0
        }

        fn open_pages(
            size: (f32, f32),
            change: impl FnOnce(&mut Nav),
            cx: &mut TestAppContext,
        ) -> (VisualTestContext, Entity<Pages>) {
            cx.update(gpui_kit::init);
            let opened = cx.update(|cx| {
                let mut nav = nav(cx);
                change(&mut nav);
                gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, move |_, cx| {
                    cx.new(|_| Pages { nav, size })
                })
            });
            let (window, pages) = cx
                .foreground_executor
                .block_test(opened)
                .expect("the window opens");
            let mut cx = VisualTestContext::from_window(window, cx);
            draw(&mut cx);
            (cx, pages)
        }

        /// Draw the list, and again for what drawing it changed.
        fn draw(cx: &mut VisualTestContext) {
            for _ in 0..2 {
                cx.update(|window, cx| window.render_frame(cx));
            }
        }

        fn bounds(id: &'static str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
            cx.update(|window, _| window.find(id).bounds())
        }

        /// Scroll the list `by`, as the user does.
        fn scroll(by: f32, cx: &mut VisualTestContext) {
            cx.update(|window, cx| {
                let by = ScrollDelta::Pixels(point(px(0.), px(by)));
                window.scroll("pages-scroll", by, cx);
            });
            draw(cx);
        }

        const FOUR: [(&str, &str); 4] = [
            ("claude-code", "page-assistants-claude-code"),
            ("codex", "page-assistants-codex"),
            ("opencode", "page-assistants-opencode"),
            ("antigravity", "page-assistants-antigravity"),
        ];

        /// Assistants shown with all four connected, `open` the one open.
        fn with_four(open: Option<&str>, nav: &mut Nav) {
            nav.shown = Some(Page::Assistants);
            let own = FOUR.map(|(id, _)| SubPage {
                id,
                name: id.into(),
                open: open == Some(id),
                mark: None,
            });
            nav.sub_pages = vec![(Page::Assistants, own.into())];
        }

        /// Open an assistant's page, or go back to the general one.
        fn show(open: Option<&str>, pages: &Entity<Pages>, cx: &mut VisualTestContext) {
            pages.update(cx, |pages, cx| {
                with_four(open, &mut pages.nav);
                cx.notify();
            });
            draw(cx);
        }

        /// An assistant opened with its row below what a short window shows of
        /// the list: the list scrolls until the row is in view, 4 px from the
        /// foot. The next one, already in view, moves nothing.
        #[gpui_kit::test]
        fn the_list_scrolls_to_the_assistant_opened(cx: &mut TestAppContext) {
            for width in [SIDEBAR, DRAWER] {
                for (id, row) in FOUR {
                    let general = |nav: &mut Nav| with_four(None, nav);
                    let (mut cx, pages) = open_pages((width, 440.), general, cx);
                    let foot = bounds("pages-foot", &mut cx);
                    show(Some(id), &pages, &mut cx);
                    let end = foot.top() - px(4.);
                    assert_eq!(bounds(row, &mut cx).bottom(), end, "{id} at {width}");
                    assert_eq!(bounds("pages-foot", &mut cx), foot);
                    let assistants = bounds("page-assistants", &mut cx);
                    show(Some("claude-code"), &pages, &mut cx);
                    assert_eq!(bounds("page-assistants", &mut cx), assistants);
                }
            }
        }

        /// The keyboard's row comes into view with its whole group, the last
        /// one 4 px from the foot, clear of it for the row's focus ring.
        #[gpui_kit::test]
        fn the_list_scrolls_to_the_keyboards_group(cx: &mut TestAppContext) {
            let last = |nav: &mut Nav| with_four(Some("claude-code"), nav);
            let (mut cx, pages) = open_pages((SIDEBAR, 440.), last, cx);
            let foot = bounds("pages-foot", &mut cx).top();
            let mut step_to = |page: Page| {
                pages.update(&mut cx, |pages, cx| {
                    pages.nav.scroll_to_group(page);
                    cx.notify();
                });
                draw(&mut cx);
                let list = bounds("pages-scroll", &mut cx);
                let heading = bounds("heading-speech-to-text", &mut cx);
                let last = bounds("page-assistants-antigravity", &mut cx);
                (list.top(), heading.top(), last.bottom())
            };
            let (_, _, end) = step_to(Page::Assistants);
            assert_eq!(end, foot - px(4.));
            let (list, heading, _) = step_to(Page::Notes);
            assert!(heading >= list);
            let (_, still, _) = step_to(Page::About);
            assert_eq!(still, heading, "the foot is in view already");
        }

        /// The drawer opened with an assistant's page already open is
        /// scrolled to its row.
        #[gpui_kit::test]
        fn the_drawer_opens_at_the_assistant_open(cx: &mut TestAppContext) {
            let last = |nav: &mut Nav| with_four(Some("antigravity"), nav);
            let mut cx = open((DRAWER, 440.), last, cx);
            let end = bounds("pages-foot", &mut cx).top() - px(4.);
            let row = bounds("page-assistants-antigravity", &mut cx);
            assert_eq!(row.bottom(), end);
        }

        /// Only opening an assistant scrolls the list: scrolled by hand after
        /// that, it stays there whatever is drawn, until another is opened.
        #[gpui_kit::test]
        fn the_list_stays_where_the_user_scrolls_it(cx: &mut TestAppContext) {
            let general = |nav: &mut Nav| with_four(None, nav);
            let (mut cx, pages) = open_pages((SIDEBAR, 440.), general, cx);
            let top = bounds("page-stt-models", &mut cx);
            show(Some("antigravity"), &pages, &mut cx);
            assert_ne!(bounds("page-stt-models", &mut cx), top);
            scroll(2000., &mut cx);
            assert_eq!(bounds("page-stt-models", &mut cx), top);
            show(Some("antigravity"), &pages, &mut cx);
            assert_eq!(bounds("page-stt-models", &mut cx), top, "still open");
            show(Some("codex"), &pages, &mut cx);
            let end = bounds("pages-foot", &mut cx).top() - px(4.);
            assert_eq!(bounds("page-assistants-codex", &mut cx).bottom(), end);
            // Closed and opened again, it is opened anew.
            scroll(2000., &mut cx);
            show(None, &pages, &mut cx);
            assert_eq!(bounds("page-stt-models", &mut cx), top, "closed");
            show(Some("codex"), &pages, &mut cx);
            assert_eq!(bounds("page-assistants-codex", &mut cx).bottom(), end);
        }

        /// Where every row is in view, opening one moves nothing.
        #[gpui_kit::test]
        fn a_tall_window_does_not_scroll_to_the_assistant(cx: &mut TestAppContext) {
            let general = |nav: &mut Nav| with_four(None, nav);
            let (mut cx, pages) = open_pages((SIDEBAR, 760.), general, cx);
            let top = bounds("page-stt-models", &mut cx);
            for (id, _) in FOUR {
                show(Some(id), &pages, &mut cx);
                assert_eq!(bounds("page-stt-models", &mut cx), top, "{id}");
            }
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

        /// While one is open, the assistants are under Assistants, 2 px apart
        /// as the pages are, with their names in line with its own: 22 px in,
        /// and 8 px from their row's start. They end where the other rows do.
        #[gpui_kit::test]
        fn a_pages_own_are_set_in_under_it(cx: &mut TestAppContext) {
            let change = |nav: &mut Nav| {
                nav.shown = Some(Page::Assistants);
                with_assistants(Some("codex"), nav);
            };
            let mut cx = open((280., 700.), change, cx);
            let mut at = |id| bounds(id, &mut cx);
            let assistants = at("page-assistants");
            let claude = at("page-assistants-claude-code");
            let codex = at("page-assistants-codex");
            assert_eq!(claude.top(), assistants.bottom() + px(2.));
            assert_eq!(codex.top(), claude.bottom() + px(2.));
            for own in [claude, codex] {
                assert_eq!(own.left(), assistants.left() + px(22.));
                assert_eq!(own.right(), assistants.right());
                assert_eq!(own.size.height, assistants.size.height);
            }
        }

        /// In a short window the list scrolls to its last page, and the foot
        /// stays at the window's, all of it in view: in the sidebar, the rail
        /// and the drawer.
        #[gpui_kit::test]
        fn the_foot_stays_while_the_list_scrolls(cx: &mut TestAppContext) {
            for (width, last, end) in [
                (SIDEBAR, "page-assistants", 4.),
                (SIDEBAR, "page-assistants-antigravity", 4.),
                (RAIL, "page-assistants", 8.),
                (DRAWER, "page-assistants", 4.),
                (DRAWER, "page-assistants-antigravity", 4.),
            ] {
                let change = |nav: &mut Nav| {
                    if last != "page-assistants" {
                        with_four(Some("claude-code"), nav);
                    }
                };
                let mut cx = open((width, 400.), change, cx);
                scroll(2000., &mut cx);
                let foot = bounds("pages-foot", &mut cx);
                assert_eq!(foot.bottom(), px(400.));
                assert!(bounds(last, &mut cx).bottom() > foot.top(), "{last}");
                scroll(-2000., &mut cx);
                assert_eq!(bounds("pages-foot", &mut cx), foot);
                assert_eq!(bounds(last, &mut cx).bottom(), foot.top() - px(end));
                for id in ["page-settings", "page-updates", "page-about"] {
                    let row = bounds(id, &mut cx);
                    assert!(row.top() > foot.top() && row.bottom() <= px(392.), "{id}");
                }
            }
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
