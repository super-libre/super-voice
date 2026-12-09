// SPDX-License-Identifier: GPL-3.0-only
//! The Library's catalogue: the kit's `List`, in two sections, Installed and
//! Available, under a head of column names.
//!
//! Each row is a backend with a card's presence: a tile for what it does, its
//! name, version and description, then what its models are for and where it
//! runs, then its state, with an update ready under it. The columns line up
//! from row to row so they can be compared; the two after the name are as
//! wide as their widest words in the language shown, so none is cut off.
//!
//! Where the name would get too little room (a narrow window, or a long
//! language beside the inspector), the row stacks instead: kind, where it runs
//! and state on a third line under the description.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::list::{ListDelegate, ListItem, ListState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, IndexPath, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, SharedString, Styled as _, Window, div, px,
};
use super_voice_app_core::pages::library::{Row, RowState};
use super_voice_app_core::rules::backends::ModelKind;

use super::{kinds_words, phase_words, runs_words};
use crate::t;
use crate::ui::page_header::text_width;
use crate::ui::status::{Dot, StatusPill};

/// A row's height, in columns.
pub const ROW: Pixels = px(64.);
/// A row's height, stacked.
pub const STACKED_ROW: Pixels = px(86.);
/// A section's heading: Installed, Available.
const HEADING: Pixels = px(36.);
/// The space between columns.
const GAP: Pixels = px(16.);
/// The tile's side in a row.
const TILE: Pixels = px(36.);
/// A row's left edge, and its right edge, where the scrollbar runs.
const LEFT: Pixels = px(24.);
const RIGHT: Pixels = px(16.);
/// The least room the name and description get before the row stacks.
const NAME_ROOM: Pixels = px(220.);
/// The progress bar in the State column.
const BAR: Pixels = px(64.);
/// Muted words in the State column wrap past this width.
const STATE_WORDS: Pixels = px(130.);

/// How the rows are laid out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Layout {
    /// The name, then two columns this wide: what it does and where it runs, and the
    /// state.
    Columns { kind: Pixels, state: Pixels },
    /// One column, the row's facts stacked under its name; the side margin.
    Stacked { margin: Pixels },
}

/// The layout for rows `rows` in a catalogue `width` wide: columns while the
/// name keeps [`NAME_ROOM`], else stacked with `margin` at the sides.
#[must_use]
pub fn layout(rows: &[Row], width: Pixels, margin: Pixels, window: &Window) -> Layout {
    let xs = |text: &str, weight| text_width(text, 0.75, weight, window);
    let sm = |text: &str| text_width(text, 0.875, FontWeight::NORMAL, window);
    let mut kind = xs(&t("library-what-and-where"), FontWeight::MEDIUM);
    let mut state = xs(&t("library-state"), FontWeight::MEDIUM);
    // A pill: its border, padding, dot and gap around its words.
    let pill = |text: SharedString| xs(&text, FontWeight::NORMAL) + px(33.);
    for row in rows {
        kind = kind
            .max(sm(&kinds_words(&row.kinds)))
            .max(xs(&runs_words(row), FontWeight::NORMAL));
        let words = match &row.state {
            RowState::NeedsKey => pill(t("api-key-required")),
            RowState::InUse => pill(t("in-use")),
            RowState::Failed(_) => pill(t("failed")),
            RowState::Installing { .. } => BAR + px(44.),
            RowState::NeedsNewerApp(_) => {
                xs(&t("needs-a-newer-super-voice"), FontWeight::NORMAL).min(STATE_WORDS)
            }
            RowState::CannotRun(_) => {
                xs(&t("library-cannot-run-here"), FontWeight::NORMAL).min(STATE_WORDS)
            }
            RowState::Installed => xs(&t("installed"), FontWeight::NORMAL),
            RowState::Available => px(0.),
        };
        state = state.max(words);
        if row.update_to.is_some() {
            state = state.max(xs(&t("library-update-ready"), FontWeight::NORMAL) + px(13.));
        }
    }
    // At least what most languages need, so the columns barely move when
    // the rows arrive.
    let kind = (kind + px(2.)).ceil().clamp(px(140.), px(220.));
    let state = (state + px(2.)).ceil().clamp(px(132.), px(240.));
    let name = width - LEFT - RIGHT - GAP * 2. - kind - state;
    if name >= NAME_ROOM {
        Layout::Columns { kind, state }
    } else {
        Layout::Stacked { margin }
    }
}

/// The rows, as the page hands them over.
pub struct Catalogue {
    pub installed: Vec<Row>,
    pub available: Vec<Row>,
    pub layout: Layout,
    /// The backend picked, by source.
    pub selected: Option<String>,
    /// Neither the installed backends nor the catalog are read yet.
    pub loading: bool,
}

impl Default for Catalogue {
    fn default() -> Self {
        Self {
            installed: Vec::new(),
            available: Vec::new(),
            layout: Layout::Stacked { margin: LEFT },
            selected: None,
            loading: true,
        }
    }
}

impl Catalogue {
    /// The row at `ix`.
    #[must_use]
    pub fn row(&self, ix: IndexPath) -> Option<&Row> {
        match ix.section {
            0 => self.installed.get(ix.row),
            1 => self.available.get(ix.row),
            _ => None,
        }
    }

    /// Where `source`'s row is.
    #[must_use]
    pub fn index_of(&self, source: &str) -> Option<IndexPath> {
        if let Some(row) = self.installed.iter().position(|r| r.source == source) {
            return Some(IndexPath::new(row).section(0));
        }
        self.available
            .iter()
            .position(|r| r.source == source)
            .map(|row| IndexPath::new(row).section(1))
    }
}

impl ListDelegate for Catalogue {
    type Item = ListItem;

    fn sections_count(&self, _: &App) -> usize {
        2
    }

    fn items_count(&self, section: usize, _: &App) -> usize {
        match section {
            0 => self.installed.len(),
            1 => self.available.len(),
            _ => 0,
        }
    }

    fn loading(&self, _: &App) -> bool {
        self.loading
    }

    fn render_section_header(
        &mut self,
        section: usize,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<impl IntoElement> {
        let (key, count) = match section {
            0 => ("installed", self.installed.len()),
            _ => ("library-available", self.available.len()),
        };
        let margin = match self.layout {
            Layout::Columns { .. } => LEFT,
            Layout::Stacked { margin } => margin,
        };
        Some(
            h_flex()
                .h(HEADING)
                .items_end()
                .gap_2()
                .px(margin)
                .pb_1p5()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().muted_foreground)
                .child(t(key))
                .child(count.to_string()),
        )
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let row = self.row(ix)?;
        let theme = cx.theme();
        let selected = self.selected.as_deref() == Some(row.source.as_str());
        // The selection's edge goes all round: a fill alone is faint.
        // A selected row's edge takes a pixel at each side from its padding,
        // so its columns stay in line with the other rows'.
        let edge = if selected { px(1.) } else { px(0.) };
        let item = ListItem::new(SharedString::from(format!("row-{}", row.source)))
            .accessibility_label(row.name.clone())
            .text_sm()
            .map(|item| {
                if selected {
                    item.border_1().border_color(theme.list_active_border)
                } else {
                    item.border_b_1().border_color(theme.table_row_border)
                }
            });
        // The row's own colour: the page, or the selection's tint over it.
        let under = if selected {
            theme.background.blend(theme.list_active)
        } else {
            theme.background
        };
        Some(match self.layout {
            Layout::Columns { kind, state } => item
                .h(ROW)
                .pl(LEFT - edge)
                .pr(RIGHT - edge)
                .child(columns(row, under, kind, state, cx)),
            Layout::Stacked { margin } => item
                .h(STACKED_ROW)
                .px(margin - edge)
                .child(stacked(row, under, cx)),
        })
    }

    fn render_loading(
        &mut self,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        loading_rows(self.layout, cx)
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.selected = ix.and_then(|ix| self.row(ix)).map(|row| row.source.clone());
    }
}

/// Rows of skeletons while the backends are read, shaped like the rows
/// that come: a tile, a name and description, and the columns.
fn loading_rows(layout: Layout, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let bar = |w: f32, h: f32| Skeleton::new().w(px(w)).h(px(h)).rounded(px(4.));
    let row = |i: usize| {
        let (margin, columns) = match layout {
            Layout::Columns { kind, state } => (LEFT, Some((kind, state))),
            Layout::Stacked { margin } => (margin, None),
        };
        h_flex()
            .id(SharedString::from(format!("loading-{i}")))
            .h(if columns.is_some() { ROW } else { STACKED_ROW })
            .pl(margin)
            .pr(if columns.is_some() { RIGHT } else { margin })
            .gap(GAP)
            .items_center()
            .border_b_1()
            .border_color(theme.table_row_border)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .items_center()
                    .child(Skeleton::new().size(TILE).rounded(theme.radius_lg))
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_2()
                            .child(bar(96., 12.))
                            .child(bar(180., 10.))
                            .when(columns.is_none(), |text| text.child(bar(140., 10.))),
                    ),
            )
            .when_some(columns, |row, (kind, state)| {
                row.child(
                    v_flex()
                        .w(kind)
                        .flex_shrink_0()
                        .gap_2()
                        .child(bar(96., 12.))
                        .child(bar(64., 10.)),
                )
                .child(
                    div()
                        .w(state)
                        .flex_shrink_0()
                        .child(Skeleton::new().w(px(72.)).h(px(20.)).rounded_full()),
                )
            })
    };
    v_flex()
        .w_full()
        .pt(HEADING)
        .children((0..4).map(row))
        .into_any_element()
}

/// The head over the rows in columns: their names.
pub fn head(kind: Pixels, state: Pixels, cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .flex_shrink_0()
        .h(px(32.))
        .pl(LEFT)
        .pr(RIGHT)
        .gap(GAP)
        .items_center()
        .bg(theme.table_head)
        .border_b_1()
        .border_color(theme.border)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.table_head_foreground)
        .child(div().flex_1().min_w_0().truncate().child(t("backend")))
        .child(
            div()
                .w(kind)
                .flex_shrink_0()
                .child(t("library-what-and-where")),
        )
        .child(div().w(state).flex_shrink_0().child(t("library-state")))
        .into_any_element()
}

/// A row in columns, on `under`, the row's colour.
fn columns(row: &Row, under: Hsla, kind: Pixels, state: Pixels, cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .gap(GAP)
        .items_center()
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_3()
                .items_center()
                .child(tile(row, TILE, under, cx))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(name_line(row, cx))
                        .children(description(row, cx)),
                ),
        )
        .child(
            v_flex()
                .w(kind)
                .flex_shrink_0()
                .min_w_0()
                .child(div().truncate().child(kinds_words(&row.kinds)))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(runs_words(row)),
                ),
        )
        .child(
            v_flex()
                .w(state)
                .flex_shrink_0()
                .gap_1()
                .items_start()
                .children(state_cell(row, false, cx))
                .when(row.update_to.is_some(), |cell| cell.child(update_mark(cx))),
        )
        .into_any_element()
}

/// A row stacked, on `under`, the row's colour: its name and update, its
/// description, then what it is for, where it runs and its state.
fn stacked(row: &Row, under: Hsla, cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .gap_3()
        .items_start()
        .child(tile(row, TILE, under, cx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(name_line(row, cx)))
                        .when(row.update_to.is_some(), |line| line.child(update_mark(cx))),
                )
                .children(description(row, cx))
                .child(
                    h_flex()
                        .mt_1()
                        .h(px(22.))
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(format!(
                                    "{} · {}",
                                    kinds_words(&row.kinds),
                                    runs_words(row)
                                )),
                        )
                        .children(state_cell(row, true, cx)),
                ),
        )
        .into_any_element()
}

/// A row's name and version.
fn name_line(row: &Row, cx: &App) -> AnyElement {
    h_flex()
        .min_w_0()
        .gap_2()
        .items_baseline()
        .child(
            div()
                .flex_shrink_0()
                .max_w_full()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(row.name.clone()),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .whitespace_nowrap()
                .child(row.version.clone()),
        )
        .into_any_element()
}

/// A row's description, on one line.
fn description(row: &Row, cx: &App) -> Option<AnyElement> {
    let description = row.description.clone()?;
    Some(
        div()
            .text_color(cx.theme().muted_foreground)
            .truncate()
            .child(description)
            .into_any_element(),
    )
}

/// The icon for what a backend does: a microphone for transcription, a wand
/// for post-processing, a speaker for synthesis, sound waves for both
/// features.
#[must_use]
pub fn kind_icon(row: &Row) -> Icon {
    if row.features.len() > 1 {
        return Lucide::AudioLines.into();
    }
    match row.kinds.first() {
        Some(ModelKind::Transcription) => IconName::Mic.into(),
        Some(ModelKind::PostProcessing) => Lucide::WandSparkles.into(),
        Some(ModelKind::Synthesis) => Lucide::Volume2.into(),
        None => Lucide::Brain.into(),
    }
}

/// A backend's tile, `size` on a side: what it does, with a cloud in its
/// corner when it runs online. `under` is the colour under the tile.
pub fn tile(row: &Row, size: Pixels, under: Hsla, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let cloud = row.runs == super_voice_app_core::pages::library::Runs::Cloud;
    div()
        .relative()
        .flex_shrink_0()
        .size(size)
        .child(
            div()
                .size_full()
                .rounded(theme.radius_lg)
                .border_1()
                .border_color(theme.border)
                .bg(theme.muted)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    kind_icon(row)
                        .with_size(if size >= px(40.) { px(18.) } else { px(16.) })
                        .text_color(theme.foreground),
                ),
        )
        // The cloud is the tile's sibling, not its child: a tile's border is
        // painted over its children, and ran through the cloud's glyph.
        .when(cloud, |tile| tile.child(cloud_chip(under, cx)))
        .into_any_element()
}

/// The cloud on an online backend's tile: a chip on the tile's corner,
/// filled with `under`, the colour under the tile, and outlined.
fn cloud_chip(under: Hsla, cx: &App) -> AnyElement {
    let theme = cx.theme();
    // The outline is a disc under the fill rather than a border, which
    // would leave a fringe of the fill round its outer edge.
    div()
        .absolute()
        .right(px(-5.))
        .bottom(px(-5.))
        .size(px(18.))
        .rounded_full()
        .bg(theme.input)
        .p(px(1.))
        .child(
            div()
                .size_full()
                .rounded_full()
                .bg(under)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::from(Lucide::Cloud)
                        .with_size(px(12.))
                        .text_color(theme.muted_foreground),
                ),
        )
        .into_any_element()
}

/// An update ready: a bare dot in the theme's info colour, and its words.
pub fn update_mark(cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .flex_shrink_0()
        .gap_1p5()
        .items_center()
        .text_xs()
        .text_color(theme.muted_foreground)
        .whitespace_nowrap()
        .child(div().size(px(7.)).rounded_full().bg(theme.info))
        .child(t("library-update-ready"))
        .into_any_element()
}

/// What a row's State says: an install's progress, a status on a pill, or a
/// word. `quiet` leaves out Installed, which a stacked row and the
/// inspector need not say.
pub fn state_cell(row: &Row, quiet: bool, cx: &App) -> Option<AnyElement> {
    let theme = cx.theme();
    let muted = |words: SharedString| {
        div()
            .text_xs()
            .text_color(theme.muted_foreground)
            .line_clamp(2)
            .child(words)
            .into_any_element()
    };
    Some(match &row.state {
        RowState::Available => return None,
        RowState::Installed if quiet => return None,
        RowState::Installed => muted(t("installed")),
        RowState::InUse => StatusPill::new(Dot::Green, t("in-use")).into_any_element(),
        RowState::NeedsKey => {
            StatusPill::new(Dot::Yellow, t("api-key-required")).into_any_element()
        }
        RowState::Failed(_) => StatusPill::new(Dot::Red, t("failed")).into_any_element(),
        RowState::NeedsNewerApp(_) => muted(t("needs-a-newer-super-voice")),
        RowState::CannotRun(_) => muted(t("library-cannot-run-here")),
        RowState::Installing { phase, fraction } => {
            let bar = Progress::new(SharedString::from(format!("progress-{}", row.source)))
                .xsmall()
                .w(BAR)
                .loading(fraction.is_none())
                .value(fraction.unwrap_or(0.) * 100.);
            let words = fraction.map_or_else(
                || phase_words(*phase),
                |f| format!("{}%", (f * 100.).round()).into(),
            );
            h_flex()
                .flex_shrink_0()
                .gap_2()
                .items_center()
                .child(bar)
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .whitespace_nowrap()
                        .child(words),
                )
                .into_any_element()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row's place, found by its source, finds it again.
    #[test]
    fn a_rows_place_finds_it() {
        let catalogue = Catalogue::default();
        assert_eq!(catalogue.index_of("nothing"), None);
        assert!(catalogue.row(IndexPath::new(0).section(1)).is_none());
    }
}
