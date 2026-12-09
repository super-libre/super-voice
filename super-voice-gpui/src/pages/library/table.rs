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
    ActiveTheme as _, Icon, IconName, IndexPath, Sizable as _, Theme, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, PathBuilder, Pixels, SharedString, Styled as _, Transformation, Window,
    canvas, div, point, px, radians,
};
use super_voice_app_core::pages::library::{Row, RowState};
use super_voice_app_core::rules::backends::ModelKind;

use super::{kinds_words, phase_words, runs_words};
use crate::ui::page_header::text_width;
use crate::ui::status::{Dot, StatusPill};
use crate::{t, t_with};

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

/// The room the tiles take in rows `rows`: as wide as the most tiles a row
/// has.
fn lead<'a>(rows: impl IntoIterator<Item = &'a Row>) -> Pixels {
    let most = rows
        .into_iter()
        .map(|row| row.kinds.len().clamp(1, MAX_CARDS))
        .max()
        .unwrap_or(1);
    tiles_width(most, TILE)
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
        // Every row's tiles take the room of the most any row has, so the
        // names line up.
        let lead = lead(self.installed.iter().chain(&self.available));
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
                .child(columns(row, lead, under, kind, state, cx)),
            Layout::Stacked { margin } => item
                .h(STACKED_ROW)
                .px(margin - edge)
                .child(stacked(row, lead, under, cx)),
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

/// A row in columns, on `under`, the row's colour, its tiles in a lead
/// `lead` wide.
fn columns(
    row: &Row,
    lead: Pixels,
    under: Hsla,
    kind: Pixels,
    state: Pixels,
    cx: &App,
) -> AnyElement {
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
                .child(
                    div()
                        .flex_shrink_0()
                        .w(lead)
                        .child(tiles(row, TILE, under, cx)),
                )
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

/// A row stacked, on `under`, the row's colour, its tiles in a lead `lead`
/// wide: its name and update, its description, then what it is for, where
/// it runs and its state.
fn stacked(row: &Row, lead: Pixels, under: Hsla, cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .gap_3()
        .items_start()
        .child(
            div()
                .flex_shrink_0()
                .w(lead)
                .child(tiles(row, TILE, under, cx)),
        )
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

/// The icon for a kind of model: a microphone for transcription, a wand for
/// post-processing, a speaker for synthesis.
#[must_use]
pub fn kind_icon(kind: ModelKind) -> Icon {
    match kind {
        ModelKind::Transcription => IconName::Mic.into(),
        ModelKind::PostProcessing => Lucide::WandSparkles.into(),
        ModelKind::Synthesis => Lucide::Volume2.into(),
    }
}

/// How much further each card behind the front one turns, in degrees.
const FAN_TILT: f32 = 12.;
/// How much further left each card behind the front one sits, as a part of
/// a card's side: enough to show its icon past the front card's edge.
const FAN_SPREAD: f32 = 0.62;
/// The most cards a fan shows. Past it, the backmost card counts the
/// kinds left over instead of showing an icon.
const MAX_CARDS: usize = 3;

/// A card in a backend's fan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Card {
    /// A kind of model, with its icon.
    Kind(ModelKind),
    /// The kinds past the most cards a fan shows, counted: "+n".
    More(usize),
}

/// The cards for `kinds`, front to back, at most `max` (two or more): the
/// kinds in the order the row's words name them, the first upright in
/// front and each next one behind it, so they read right to left. Past
/// `max`, the backmost card counts the kinds left over.
fn fan_cards(kinds: &[ModelKind], max: usize) -> Vec<Card> {
    if kinds.len() <= max {
        return kinds.iter().copied().map(Card::Kind).collect();
    }
    let shown = max - 1;
    kinds[..shown]
        .iter()
        .copied()
        .map(Card::Kind)
        .chain([Card::More(kinds.len() - shown)])
        .collect()
}

/// The ring in the colour under the cards round every card in front of
/// another, which keeps its edge apart from the card behind it.
const RING: Pixels = px(2.);

/// The icon's side in a tile `size` on a side.
fn icon_size(size: Pixels) -> Pixels {
    if size >= px(40.) { px(18.) } else { px(16.) }
}

/// How a backend's cards fan out, each `side` on a side, pivoting on the
/// middle of its bottom edge.
struct Fan {
    side: f32,
    /// The front card's pivot, from the fan's left edge.
    front: f32,
    /// From the fan's left edge to the front card's right edge.
    width: f32,
}

impl Fan {
    fn new(count: usize, side: Pixels) -> Self {
        let side = f32::from(side);
        let mut fan = Self {
            side,
            front: 0.,
            width: 0.,
        };
        // How far left of the front card's pivot the fan reaches: the
        // corners of every card, turned.
        let reach = (0..count)
            .flat_map(|back| {
                let (x, _) = fan.pivot(back);
                [(-side / 2., -side), (-side / 2., 0.)].map(|corner| x + Fan::turn(back, corner).0)
            })
            .fold(-side / 2., f32::min);
        fan.front = -reach;
        fan.width = fan.front + side / 2.;
        fan
    }

    /// The card `back` places behind the front one: its turn, in radians,
    /// anticlockwise.
    fn angle(back: usize) -> f32 {
        -(f32::from(u8::try_from(back).unwrap_or(u8::MAX)) * FAN_TILT).to_radians()
    }

    /// The pivot of the card `back` places behind the front one, from the
    /// front card's pivot.
    fn pivot(&self, back: usize) -> (f32, f32) {
        (
            -f32::from(u8::try_from(back).unwrap_or(u8::MAX)) * FAN_SPREAD * self.side,
            0.,
        )
    }

    /// Where a card behind the front one shows its icon or count, across
    /// from its middle: halfway to the middle of the strip the card in
    /// front of it leaves showing, so a wide icon clears that card.
    fn face_x(&self) -> f32 {
        -(self.side * (1. - FAN_SPREAD) + f32::from(RING)) / 4.
    }

    /// A point, from a card's pivot, turned with the card `back` places
    /// behind the front one.
    fn turn(back: usize, (x, y): (f32, f32)) -> (f32, f32) {
        let (sin, cos) = Self::angle(back).sin_cos();
        (x * cos - y * sin, x * sin + y * cos)
    }
}

/// How wide `count` cards `size` on a side are, fanned.
#[must_use]
pub fn tiles_width(count: usize, size: Pixels) -> Pixels {
    px(Fan::new(count, size).width).ceil()
}

/// A backend's tiles, `size` on a side: one card for each kind of model it
/// has, fanned like a hand of cards, the first kind upright in front and
/// each next one behind it, and a cloud in the front card's corner when it
/// runs online. Past [`MAX_CARDS`], the backmost card counts the kinds left
/// over. `under` is the colour under them, which keeps the front card's
/// edge apart from the cards behind it.
pub fn tiles(row: &Row, size: Pixels, under: Hsla, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let cloud = row.runs == super_voice_app_core::pages::library::Runs::Cloud;
    let cards = fan_cards(&row.kinds, MAX_CARDS);
    let count = cards.len().max(1);
    let fan = Fan::new(count, size);
    let mut group = div()
        .relative()
        .flex_shrink_0()
        .w(tiles_width(count, size))
        .h(size);
    // The backmost first, so each card is painted over the one behind it.
    for back in (1..count).rev() {
        let ringed = back + 1 < count;
        group = group.child(card_behind(&fan, back, ringed, under, theme));
        group = group.child(match cards[back] {
            Card::Kind(kind) => icon_behind(&fan, back, kind_icon(kind), size, theme),
            Card::More(more) => more_behind(&fan, back, more, size, theme),
        });
    }
    let face = match cards.first() {
        Some(Card::Kind(kind)) => kind_icon(*kind)
            .with_size(icon_size(size))
            .text_color(theme.foreground)
            .into_any_element(),
        Some(Card::More(more)) => more_words(*more, theme),
        // A backend with no models yet.
        None => Icon::from(Lucide::Brain)
            .with_size(icon_size(size))
            .text_color(theme.foreground)
            .into_any_element(),
    };
    let front = one_tile(face, size, cloud, under, cx);
    let left = px(fan.front) - size / 2.;
    group
        .child(if count > 1 {
            div()
                .absolute()
                .left(left - RING)
                .top(-RING)
                .p(RING)
                .rounded(theme.radius_lg + RING)
                .bg(under)
                .child(front)
                .into_any_element()
        } else {
            div()
                .absolute()
                .left(left)
                .top_0()
                .child(front)
                .into_any_element()
        })
        .into_any_element()
}

/// "+n": the kinds past the most cards a fan shows.
fn more_words(more: usize, theme: &Theme) -> AnyElement {
    div()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground)
        .child(t_with(
            "library-more-kinds",
            &[("count", &more.to_string())],
        ))
        .into_any_element()
}

/// The card `back` places behind the front one, turned: its fill and its
/// edge, as the front card has them, and when `ringed`, a ring in `under`
/// round it, which keeps its edge apart from the card behind it. GPUI
/// turns paths and SVGs but not elements, so the card is painted.
fn card_behind(fan: &Fan, back: usize, ringed: bool, under: Hsla, theme: &Theme) -> AnyElement {
    let (fill, edge, radius) = (theme.muted, theme.border, f32::from(theme.radius_lg));
    let ring = f32::from(RING);
    let (side, front) = (fan.side, fan.front);
    let (pivot_x, _) = fan.pivot(back);
    let angle = Fan::angle(back).to_degrees();
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let pivot = bounds.origin + point(px(front + pivot_x), px(side));
            // A rounded square round the pivot, `inset` in from its edge.
            let card = |mut path: PathBuilder, inset: f32| {
                let (left, right) = (-side / 2. + inset, side / 2. - inset);
                let (top, bottom) = (-side + inset, -inset);
                let corner = radius - inset;
                let at = |x: f32, y: f32| point(px(x), px(y));
                let arc = |path: &mut PathBuilder, x: f32, y: f32| {
                    path.arc_to(at(corner, corner), px(0.), false, true, at(x, y));
                };
                path.move_to(at(left + corner, top));
                path.line_to(at(right - corner, top));
                arc(&mut path, right, top + corner);
                path.line_to(at(right, bottom - corner));
                arc(&mut path, right - corner, bottom);
                path.line_to(at(left + corner, bottom));
                arc(&mut path, left, bottom - corner);
                path.line_to(at(left, top + corner));
                arc(&mut path, left + corner, top);
                path.close();
                path.rotate(angle);
                path.translate(pivot);
                path.build()
            };
            if ringed && let Ok(path) = card(PathBuilder::fill(), -ring) {
                window.paint_path(path, under);
            }
            if let Ok(path) = card(PathBuilder::fill(), 0.) {
                window.paint_path(path, fill);
            }
            if let Ok(path) = card(PathBuilder::stroke(px(1.)), 0.5) {
                window.paint_path(path, edge);
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

/// The icon on the card `back` places behind the front one, turned with it.
fn icon_behind(fan: &Fan, back: usize, icon: Icon, size: Pixels, theme: &Theme) -> AnyElement {
    let icon_side = icon_size(size);
    let (pivot_x, _) = fan.pivot(back);
    let centre_x = fan.front + pivot_x;
    let half = fan.side / 2.;
    // The icon turns round its own centre: move it to where its place on
    // the card goes when the card turns round its pivot.
    let (x, y) = Fan::turn(back, (fan.face_x(), -half));
    let shift = point(px(x), px(fan.side + y - half));
    div()
        .absolute()
        .left(px(centre_x) - icon_side / 2.)
        .top(size / 2. - icon_side / 2.)
        .size(icon_side)
        .child(
            icon.with_size(icon_side)
                .text_color(theme.foreground)
                .transform(
                    Transformation::rotate(radians(Fan::angle(back))).with_translation(shift),
                ),
        )
        .into_any_element()
}

/// "+n" on the card `back` places behind the front one, where its icon
/// would be once turned. GPUI turns SVGs and paths but not text, so the
/// words stay upright.
fn more_behind(fan: &Fan, back: usize, more: usize, size: Pixels, theme: &Theme) -> AnyElement {
    let (pivot_x, _) = fan.pivot(back);
    let (x, y) = Fan::turn(back, (fan.face_x(), -fan.side / 2.));
    let centre = point(px(fan.front + pivot_x + x), px(fan.side + y));
    div()
        .absolute()
        .left(centre.x - size / 2.)
        .top(centre.y - size / 2.)
        .size(size)
        .flex()
        .items_center()
        .justify_center()
        .child(more_words(more, theme))
        .into_any_element()
}

/// One upright tile, `size` on a side, showing `face`, and a cloud in its
/// corner when `cloud`, on `under`.
fn one_tile(face: AnyElement, size: Pixels, cloud: bool, under: Hsla, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .relative()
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
                .child(face),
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

    /// The cards, front to back, name the kinds in the order the row's
    /// words do: the first kind upright in front, the next ones behind it.
    #[test]
    fn a_fans_cards_follow_the_kinds_words() {
        use ModelKind::{PostProcessing, Synthesis, Transcription};
        for kinds in [
            vec![Transcription],
            vec![Transcription, Synthesis],
            vec![Transcription, PostProcessing, Synthesis],
        ] {
            let words: Vec<String> = fan_cards(&kinds, MAX_CARDS)
                .into_iter()
                .map(|card| match card {
                    Card::Kind(kind) => super::super::kind_words(kind).to_string(),
                    Card::More(more) => format!("+{more}"),
                })
                .collect();
            assert_eq!(words.join(", "), kinds_words(&kinds));
        }
    }

    /// Up to the most cards, every kind gets a card with its icon; past it,
    /// the backmost card counts those left over.
    #[test]
    fn a_fan_counts_the_kinds_past_its_cards() {
        use Card::{Kind, More};
        use ModelKind::{PostProcessing as P, Synthesis as S, Transcription as T};
        assert_eq!(fan_cards(&[], 3), []);
        assert_eq!(fan_cards(&[T], 3), [Kind(T)]);
        assert_eq!(fan_cards(&[T, P, S], 3), [Kind(T), Kind(P), Kind(S)]);
        // Only three kinds exist; a fan counts whatever it is given.
        assert_eq!(fan_cards(&[T, P, S, T], 3), [Kind(T), Kind(P), More(2)]);
        assert_eq!(fan_cards(&[T, P, S, T, P], 3), [Kind(T), Kind(P), More(3)]);
        assert_eq!(fan_cards(&[T, P, S], 2), [Kind(T), More(2)]);
    }

    /// A row's place, found by its source, finds it again.
    #[test]
    fn a_rows_place_finds_it() {
        let catalogue = Catalogue::default();
        assert_eq!(catalogue.index_of("nothing"), None);
        assert!(catalogue.row(IndexPath::new(0).section(1)).is_none());
    }
}
