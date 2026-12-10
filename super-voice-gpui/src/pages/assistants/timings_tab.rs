// SPDX-License-Identifier: GPL-3.0-only
//! An assistant's Timings tab: is Super Voice slow, or the assistant?
//!
//! 1. Waits: a segmented control picks a wait, with its typical and slow
//!    times beside it, over the kit's `BarChart` of that wait in each of the
//!    last exchanges, the newest on the right, in the theme's `chart.1` (the
//!    accent). The chart has a slot for each exchange the daemon lists, so a
//!    few bars sit at the right as narrow as a full chart's. Pointing at a bar
//!    says when, in which session, and how long.
//!    Under it, the kit's `Table` of every wait grouped by whose time it is,
//!    with its typical time (the median), its slow one (the 90th percentile)
//!    and how many times it was taken; the chart's wait is the selected row,
//!    and a row pressed picks it. Each wait, and Typical and Slow, has an
//!    information button whose tooltip says what it means. Then two buttons
//!    to the Models pages, where Super Voice's waits are set.
//! 2. The last exchanges, in a `Table` filtered by session with a `Select`; a
//!    time past nine in ten of its wait is semibold, never coloured.
//!
//! Narrow, the tables are rows: a wait's typical time on the right and its
//! slow one under it, an exchange's times on a line of their own.
//!
//! What the tab shows is the core's (`pages::assistants::timings`).

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::chart::BarChart;
use gpui_kit::component::plot::{IntoPlot, Plot, PlotAppear, PlotHover, TooltipState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::table::{Table, TableBody, TableCell, TableHead, TableHeader, TableRow};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, ChildElement, Icon, IconName, Sizable, Size, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Bounds, ClickEvent, Context, Corners, ElementId, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, RenderOnce,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use super_voice_app_core::pages::assistants::timings::{
    self, ExchangeKind, ExchangeRow, Figure, Owner, Shown, Start,
};
use super_voice_app_core::pages::assistants::{self as page, Input, MadeOn};
use super_voice_app_core::state::assistants::Wait;
use super_voice_shared::models::assistant_timings::AssistantTimings;
use super_voice_shared::models::assistants::Assistant;

use super::{AssistantsPage, element_id, session_words};
use crate::effects::CorePage as _;
use crate::pages::Page;
use crate::ui::empty_state::EmptyState;
use crate::ui::page_header::text_width;
use crate::{t, t_with};

/// The chart's height, wide and narrow.
const CHART_HEIGHT: f32 = 180.;
const CHART_HEIGHT_NARROW: f32 = 150.;
/// The figures' columns in the waits table.
const FIGURE_WIDTH: f32 = 96.;
const TIMES_WIDTH: f32 = 80.;
/// How strong a bar whose model had to load first is, against the others.
const IDLE_OPACITY: f32 = 0.4;
/// The widest an information tooltip grows before it wraps.
const TOOLTIP_WIDTH: f32 = 320.;

/// One slot of the chart: an exchange's bar, or none yet.
struct ChartSlot {
    /// Its band: where it is among the slots, which names none twice.
    band: SharedString,
    bar: Option<ChartBar>,
}

/// One bar of the chart, with the words its tooltip says.
struct ChartBar {
    /// When, and in which session: "09:12 · Super Voice macOS".
    title: SharedString,
    seconds: f64,
    /// Whether its model had to load first: a dimmer bar.
    idle: bool,
}

/// The kit's bar chart over the chart's slots, which points at no empty
/// slot: the kit hovers every band it lays out, and would show an empty
/// slot's tooltip and hover column, and fade the bars around it.
#[derive(IntoPlot)]
struct SlotChart {
    chart: BarChart<ChartSlot, SharedString, f64>,
    /// How many slots on the left are empty.
    empty: usize,
}

impl Plot for SlotChart {
    fn prepaint(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        Plot::prepaint(&mut self.chart, bounds, window, cx)
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        Plot::paint(&mut self.chart, bounds, window, cx);
    }

    fn id(&self) -> Option<ElementId> {
        Plot::id(&self.chart)
    }

    fn interactive(&self) -> bool {
        Plot::interactive(&self.chart)
    }

    fn appear(&mut self, appear: PlotAppear, window: &mut Window, cx: &mut App) {
        Plot::appear(&mut self.chart, appear, window, cx);
    }

    fn appear_generation(&self) -> Option<u64> {
        Plot::appear_generation(&self.chart)
    }

    fn tooltip_state(
        &self,
        position: Point<Pixels>,
        bounds: Bounds<Pixels>,
        cx: &App,
    ) -> Option<TooltipState> {
        Plot::tooltip_state(&self.chart, position, bounds, cx)
            .filter(|state| state.index >= self.empty)
    }

    fn hover(&mut self, hover: Option<&PlotHover>, window: &mut Window, cx: &mut App) {
        Plot::hover(&mut self.chart, hover, window, cx);
    }

    fn tooltip(
        &self,
        state: &TooltipState,
        cursor: Point<Pixels>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        Plot::tooltip(&self.chart, state, cursor, bounds, window, cx)
    }
}

/// The words of a wait: its name, what it measures, and its tooltip.
fn wait_words(wait: Wait) -> (SharedString, SharedString, SharedString) {
    let key = match wait {
        Wait::ReplyStarts => "wait-reply-starts",
        Wait::QuestionStarts => "wait-question-starts",
        Wait::StatusStarts => "wait-status-starts",
        Wait::Transcript => "wait-transcript",
        Wait::Answer => "wait-answer",
    };
    (
        t(key),
        t(&format!("{key}-description")),
        t(&format!("{key}-info")),
    )
}

/// A wait's name on the segmented control: shorter for status.
fn wait_short(wait: Wait) -> SharedString {
    match wait {
        Wait::StatusStarts => t("wait-status"),
        _ => wait_words(wait).0,
    }
}

/// A name for a wait's elements that stays the same in every language.
const fn wait_key(wait: Wait) -> &'static str {
    match wait {
        Wait::ReplyStarts => "reply-starts",
        Wait::QuestionStarts => "question-starts",
        Wait::StatusStarts => "status-starts",
        Wait::Transcript => "transcript",
        Wait::Answer => "answer",
    }
}

/// "0.8 s".
fn seconds(ms: u64) -> SharedString {
    t_with("seconds-figure", &[("seconds", &page::seconds_figure(ms))])
}

/// A section's heading.
fn heading(text: SharedString) -> impl IntoElement {
    div()
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

/// When an exchange was: the time today, else the day too.
fn when(at: &str) -> SharedString {
    match page::made_on_now(at) {
        MadeOn::Today(time) => time.into(),
        MadeOn::Yesterday(time) => t_with("yesterday-at", &[("time", &time)]),
        MadeOn::Earlier(when) | MadeOn::Unread(when) => when.into(),
    }
}

/// The information button beside a name: a small muted icon whose tooltip
/// says what the name means, wrapped at [`TOOLTIP_WIDTH`]. The keyboard
/// reaches it; its words are its accessible name too, as the kit's tooltip
/// shows only for the pointer.
fn info(id: &str, words: SharedString, cx: &App) -> impl IntoElement + use<> {
    let tip = words.clone();
    div()
        .id(SharedString::from(format!("{id}-tip")))
        .flex_shrink_0()
        .tooltip(move |window, cx| {
            Tooltip::new(tip.clone())
                .max_w(px(TOOLTIP_WIDTH))
                .build(window, cx)
        })
        .child(
            Button::new(SharedString::from(id.to_string()))
                .ghost()
                .xsmall()
                .icon(Icon::new(IconName::Info).text_color(cx.theme().muted_foreground))
                .accessibility_label(words),
        )
}

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A table row that a press picks: the kit's row, which has no press of its
/// own, in a pressable element.
#[derive(IntoElement)]
struct PressableRow {
    id: ElementId,
    row: TableRow,
    on_click: OnClick,
}

impl Sizable for PressableRow {
    fn with_size(mut self, size: impl Into<Size>) -> Self {
        self.row = self.row.with_size(size);
        self
    }
}

impl ChildElement for PressableRow {
    fn with_ix(mut self, ix: usize) -> Self {
        self.row = self.row.with_ix(ix);
        self
    }
}

impl RenderOnce for PressableRow {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let on_click = self.on_click;
        div()
            .id(self.id)
            .w_full()
            .cursor_pointer()
            .on_click(move |event, window, cx| on_click(event, window, cx))
            .child(self.row)
    }
}

impl AssistantsPage {
    /// The Timings tab of `assistant`'s page.
    pub(super) fn timings_tab(
        &self,
        assistant: &Assistant,
        narrow: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = assistant.id.display_name();
        let Some(timings) = self
            .state
            .timings
            .get(&assistant.id)
            .filter(|timings| !timings.summary.is_empty())
        else {
            return div()
                .pt_8()
                .child(
                    EmptyState::new(Lucide::Timer, t("timings-empty-title"))
                        .description(t_with("timings-empty-body", &[("name", name)])),
                )
                .into_any_element();
        };
        v_flex()
            .gap_8()
            .child(self.waits_section(assistant, timings, narrow, cx))
            .child(self.recent_section(assistant, timings, narrow, window, cx))
            .into_any_element()
    }

    /// The waits: the chart, the table of them, and the way to the models.
    fn waits_section(
        &self,
        assistant: &Assistant,
        timings: &AssistantTimings,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let caption = |text: SharedString| div().text_sm().text_color(muted).child(text);
        let models = |page: Page, key: &str, icon: Icon, cx: &mut Context<Self>| {
            let nav = self.shared.nav.clone();
            Button::new(SharedString::from(key.to_string()))
                .small()
                .icon(icon)
                .label(t(key))
                .when(narrow, gpui_kit::Styled::w_full)
                .on_click(cx.listener(move |_, _, window, cx| nav.go(page, window, cx)))
        };
        let footnote = v_flex()
            .flex_1()
            .min_w_0()
            .child(caption(t_with(
                "timings-footnote",
                &[(
                    "count",
                    &timings::exchanges_counted(&timings.summary).to_string(),
                )],
            )))
            .child(caption(t("timings-models-footnote")));
        let buttons = vec![
            models(
                Page::SttModels,
                "speech-to-text-models",
                IconName::Mic.into(),
                cx,
            ),
            models(
                Page::TtsModels,
                "text-to-speech-models",
                Lucide::Volume2.into(),
                cx,
            ),
        ];
        v_flex()
            .gap_3()
            .child(heading(t("timings-waits")))
            .child(self.chart_header(timings, narrow, cx))
            .child(self.chart(timings, narrow, cx))
            .child(if narrow {
                self.wait_rows(assistant, timings, cx).into_any_element()
            } else {
                self.wait_table(assistant, timings, cx).into_any_element()
            })
            .map(|section| {
                if narrow {
                    section
                        .child(footnote)
                        .child(v_flex().gap_1p5().children(buttons))
                } else {
                    section.child(
                        h_flex()
                            .gap_4()
                            .items_start()
                            .child(footnote)
                            .child(h_flex().gap_2().flex_shrink_0().children(buttons)),
                    )
                }
            })
    }

    /// The last exchanges, filtered by session.
    fn recent_section(
        &self,
        assistant: &Assistant,
        timings: &AssistantTimings,
        narrow: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let rows = timings::exchange_rows(timings, &self.state.session_filter, &assistant.sessions);
        let filter = Select::new(&self.sessions)
            .small()
            .accessibility_label(t("timings-session"))
            .map(|select| {
                if narrow {
                    select.w_full()
                } else {
                    select.w(px(200.))
                }
            });
        v_flex()
            .gap_2()
            .map(|section| {
                if narrow {
                    section.child(heading(t("timings-recent"))).child(filter)
                } else {
                    section.child(
                        h_flex()
                            .w_full()
                            .gap_3()
                            .items_center()
                            .justify_between()
                            .child(heading(t("timings-recent")))
                            .child(div().flex_shrink_0().child(filter)),
                    )
                }
            })
            .child(if narrow {
                exchange_rows(&rows, cx).into_any_element()
            } else {
                exchange_table(&rows, window, cx).into_any_element()
            })
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(t("timings-recent-footnote")),
            )
    }

    /// The segmented control picking the chart's wait, with what it means
    /// and its typical and slow times beside it.
    fn chart_header(
        &self,
        timings: &AssistantTimings,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let wait = self.state.wait;
        let choices = timings::chart_waits(narrow, wait);
        let picker = TabBar::new("timings-wait")
            .segmented()
            .small()
            .selected_index(choices.iter().position(|w| *w == wait).unwrap_or(0))
            .on_click(cx.listener({
                let choices = choices.clone();
                move |this, ix: &usize, window, cx| {
                    if let Some(wait) = choices.get(*ix) {
                        this.send(Input::ChooseWait(*wait), window, cx);
                    }
                }
            }))
            .children(choices.iter().map(|w| Tab::new().label(wait_short(*w))));
        let figure = |label: SharedString, ms: u64| {
            h_flex()
                .gap_1p5()
                .child(div().text_color(muted).child(label))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(seconds(ms)))
        };
        let shown = wait.stat(&timings.summary).map(timings::shown);
        let figures = h_flex()
            .gap_4()
            .text_sm()
            .when(!narrow, gpui_kit::Styled::ml_auto)
            .when_some(shown, |row, shown| {
                row.child(figure(t("timings-typical"), shown.typical_ms))
                    .child(figure(t("timings-slow"), shown.slow_ms))
            });
        h_flex()
            .flex_wrap()
            .gap_x_3()
            .gap_y_2()
            .items_center()
            .child(picker)
            .child(info(
                &format!("info-chart-{}", wait_key(wait)),
                wait_words(wait).2,
                cx,
            ))
            .child(figures)
    }

    /// The chart's wait over its last times, the newest on the right, over
    /// what it shows. Each of the wait's last times the daemon gives has a
    /// slot, so a few sit as a short run at the right, after empty slots.
    fn chart(
        &self,
        timings: &AssistantTimings,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let wait = self.state.wait;
        let wait_name = wait_words(wait).0;
        let sessions = self
            .open_assistant()
            .map_or_else(Vec::new, |assistant| assistant.sessions.clone());
        let slots: Vec<ChartSlot> = timings::chart_slots(timings, wait)
            .into_iter()
            .enumerate()
            .map(|(ix, bar)| ChartSlot {
                band: ix.to_string().into(),
                bar: bar.map(|bar| {
                    let session =
                        session_words(&timings::session_label(bar.session.as_deref(), &sessions));
                    #[allow(clippy::cast_precision_loss)]
                    let seconds = bar.ms as f64 / 1000.;
                    let idle = bar.start.had_to_load();
                    let mut title = format!("{} · {session}", when(&bar.at));
                    if idle {
                        title.push_str(" · ");
                        title.push_str(&t("timings-idle-at-start"));
                    }
                    ChartBar {
                        title: title.into(),
                        seconds,
                        idle,
                    }
                }),
            })
            .collect();
        let empty = slots.iter().take_while(|slot| slot.bar.is_none()).count();
        let color = theme.chart_1;
        let chart = BarChart::new(slots)
            .id("timings-chart")
            .appear(self.chart_appears)
            .appear_key(wait_key(wait))
            .band(|slot: &ChartSlot| slot.band.clone())
            .value(|slot: &ChartSlot| slot.bar.as_ref().map_or(0., |bar| bar.seconds))
            .fill(move |slot: &ChartSlot, _, _, _| match &slot.bar {
                Some(bar) if bar.idle => color.opacity(IDLE_OPACITY),
                Some(_) => color,
                None => Hsla::transparent_black(),
            })
            .label_axis(false)
            .value_axis(true)
            // From the slowest down to zero, and halfway: the kit spaces its
            // ticks evenly from the tallest bar, so whole seconds would land
            // between them.
            .value_tick_count(3)
            .value_tick_format(|value| {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let ms = (value * 1000.).round().max(0.) as u64;
                seconds(ms)
            })
            .padding_inner(0.25)
            .corner_radii(Corners::all(px(2.)))
            .name(wait_name.clone())
            .tooltip_title(|slot: &ChartSlot| {
                slot.bar
                    .as_ref()
                    .map_or_else(SharedString::default, |bar| bar.title.clone())
            })
            .tooltip_value(|_, value| {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let ms = (value * 1000.).round().max(0.) as u64;
                seconds(ms)
            });
        let height = if narrow {
            CHART_HEIGHT_NARROW
        } else {
            CHART_HEIGHT
        };
        v_flex()
            .gap_2()
            .child(
                div()
                    .id("timings-chart-area")
                    .w_full()
                    .h(px(height))
                    .child(SlotChart { chart, empty })
                    // For `just app-shot`'s pointer to find it.
                    .test_support(),
            )
            .child(
                h_flex()
                    .justify_between()
                    .pl(px(36.))
                    .text_xs()
                    .text_color(muted)
                    .child(t("timings-chart-older"))
                    .child(t("timings-chart-newest")),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(t("timings-chart-caption")),
            )
    }

    /// The waits grouped by whose time they are, each with what it means.
    fn grouped(assistant: &Assistant) -> [(Owner, SharedString, Icon, Vec<Wait>); 2] {
        let of = |owner| {
            Wait::ALL
                .into_iter()
                .filter(|wait| Owner::of(*wait) == owner)
                .collect()
        };
        [
            (
                Owner::SuperVoice,
                t("app-title"),
                Lucide::AudioLines.into(),
                of(Owner::SuperVoice),
            ),
            (
                Owner::Assistant,
                assistant.id.display_name().into(),
                IconName::Bot.into(),
                of(Owner::Assistant),
            ),
        ]
    }

    /// A group's heading: whose time the waits under it are.
    fn group_heading(name: SharedString, icon: Icon, cx: &App) -> impl IntoElement + use<> {
        h_flex()
            .gap_1p5()
            .items_center()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(icon.size_3p5())
            .child(name)
    }

    /// A wait's name with its information button, over what it measures.
    fn wait_name(wait: Wait, cx: &App) -> impl IntoElement + use<> {
        let (name, description, words) = wait_words(wait);
        v_flex()
            .min_w_0()
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(div().font_weight(FontWeight::MEDIUM).child(name))
                    .child(info(&format!("info-{}", wait_key(wait)), words, cx)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(description),
            )
    }

    /// The waits, as the kit's table: the chart's wait is the selected row,
    /// and a row pressed picks it for the chart.
    fn wait_table(
        &self,
        assistant: &Assistant,
        timings: &AssistantTimings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, selected) = (theme.muted_foreground, theme.list_active);
        let head_with_info = |label: SharedString, id: &str, words: SharedString| {
            TableHead::new().w(px(FIGURE_WIDTH)).text_right().child(
                h_flex()
                    .gap_0p5()
                    .items_center()
                    .child(label)
                    .child(info(id, words, cx)),
            )
        };
        let mut body = TableBody::new();
        for (_, name, icon, waits) in Self::grouped(assistant) {
            body = body.child(
                TableRow::new().child(
                    TableCell::new()
                        .col_span(4)
                        .pt_3()
                        .pb_1()
                        .child(Self::group_heading(name, icon, cx)),
                ),
            );
            for wait in waits {
                let shown = wait.stat(&timings.summary).map(timings::shown);
                let [typical, slow, times] = shown_cells(shown, muted);
                let row = TableRow::new()
                    .when(wait == self.state.wait, |row| row.bg(selected))
                    .hover(|row| row.bg(cx.theme().table_hover))
                    .child(TableCell::new().child(Self::wait_name(wait, cx)))
                    .child(
                        TableCell::new()
                            .w(px(FIGURE_WIDTH))
                            .text_right()
                            .child(typical),
                    )
                    .child(
                        TableCell::new()
                            .w(px(FIGURE_WIDTH))
                            .text_right()
                            .child(slow),
                    )
                    .child(
                        TableCell::new()
                            .w(px(TIMES_WIDTH))
                            .text_right()
                            .text_color(muted)
                            .child(times),
                    );
                body = body.child(PressableRow {
                    id: element_id("wait", wait_key(wait)),
                    row,
                    on_click: Box::new(cx.listener(move |this, _, window, cx| {
                        this.send(Input::ChooseWait(wait), window, cx);
                    })),
                });
            }
        }
        Table::new()
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .accessibility_label(t("timings-waits"))
            .child(
                TableHeader::new().child(
                    TableRow::new()
                        .child(TableHead::new().child(t("timings-wait")))
                        .child(head_with_info(
                            t("timings-typical"),
                            "info-typical",
                            t("timings-typical-info"),
                        ))
                        .child(head_with_info(
                            t("timings-slow"),
                            "info-slow",
                            t("timings-slow-info"),
                        ))
                        .child(
                            TableHead::new()
                                .w(px(TIMES_WIDTH))
                                .text_right()
                                .child(t("timings-times")),
                        ),
                ),
            )
            .child(body)
    }

    /// The waits as rows, in a narrow window: the typical time on the right,
    /// the slow one under it.
    fn wait_rows(
        &self,
        assistant: &Assistant,
        timings: &AssistantTimings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border, selected) = (theme.muted_foreground, theme.border, theme.list_active);
        let mut rows: Vec<AnyElement> = Vec::new();
        for (_, name, icon, waits) in Self::grouped(assistant) {
            rows.push(
                div()
                    .px_3()
                    .pt_3()
                    .pb_1()
                    .when(!rows.is_empty(), |row| {
                        row.border_t_1().border_color(border)
                    })
                    .child(Self::group_heading(name, icon, cx))
                    .into_any_element(),
            );
            for wait in waits {
                let shown = wait.stat(&timings.summary).map(timings::shown);
                rows.push(
                    h_flex()
                        .id(element_id("wait", wait_key(wait)))
                        .px_3()
                        .py_2()
                        .gap_3()
                        .items_center()
                        .border_t_1()
                        .border_color(border)
                        .cursor_pointer()
                        .when(wait == self.state.wait, |row| row.bg(selected))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.send(Input::ChooseWait(wait), window, cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_sm()
                                .child(Self::wait_name(wait, cx)),
                        )
                        .child(
                            v_flex()
                                .flex_shrink_0()
                                .items_end()
                                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(
                                    shown.map_or_else(
                                        || SharedString::from("·"),
                                        |shown| seconds(shown.typical_ms),
                                    ),
                                ))
                                .when_some(shown, |figures, shown| {
                                    figures
                                        .child(div().text_xs().text_color(muted).child(t_with(
                                            "timings-slow-figure",
                                            &[("seconds", &page::seconds_figure(shown.slow_ms))],
                                        )))
                                        .when_some(shown.idle, |figures, idle| {
                                            figures.child(div().text_xs().text_color(muted).child(
                                                t_with(
                                                    "timings-when-idle",
                                                    &[(
                                                        "seconds",
                                                        &page::seconds_figure(idle.median_ms),
                                                    )],
                                                ),
                                            ))
                                        })
                                }),
                        )
                        .into_any_element(),
                );
            }
        }
        v_flex()
            .rounded(theme.radius)
            .border_1()
            .border_color(border)
            .overflow_hidden()
            .children(rows)
    }
}

/// A figure, with a muted line under it when there is one.
fn stacked(main: SharedString, under: Option<SharedString>, muted: Hsla) -> AnyElement {
    v_flex()
        .items_end()
        .child(main)
        .when_some(under, |cell, under| {
            cell.child(div().text_xs().text_color(muted).child(under))
        })
        .into_any_element()
}

/// A wait's typical, slow and times cells: with the model loaded, and
/// under each, the waits that began with it idle; a dot when the wait was
/// never taken.
fn shown_cells(shown: Option<Shown>, muted: Hsla) -> [AnyElement; 3] {
    let Some(shown) = shown else {
        return [
            stacked("·".into(), None, muted),
            stacked("·".into(), None, muted),
            stacked("0".into(), None, muted),
        ];
    };
    let when_idle = |ms: u64| {
        t_with(
            "timings-when-idle",
            &[("seconds", &page::seconds_figure(ms))],
        )
    };
    [
        stacked(
            seconds(shown.typical_ms),
            shown.idle.map(|idle| when_idle(idle.median_ms)),
            muted,
        ),
        stacked(
            seconds(shown.slow_ms),
            shown.idle.map(|idle| when_idle(idle.p90_ms)),
            muted,
        ),
        stacked(
            shown.count.to_string().into(),
            (shown.idle_count > 0).then(|| {
                t_with(
                    "timings-idle-count",
                    &[("count", &shown.idle_count.to_string())],
                )
            }),
            muted,
        ),
    ]
}

/// What an exchange was, in words, and its icon.
fn kind_words(kind: ExchangeKind) -> (SharedString, Icon) {
    let (key, icon): (&str, Icon) = match kind {
        ExchangeKind::SpokenPrompt => ("exchange-spoken-prompt", IconName::Mic.into()),
        ExchangeKind::TypedPrompt => ("exchange-typed-prompt", Lucide::Keyboard.into()),
        ExchangeKind::ReplyAlone => ("exchange-reply-alone", IconName::Bot.into()),
        ExchangeKind::AskedYou => ("exchange-asked-you", Lucide::Ear.into()),
        ExchangeKind::Listened => ("exchange-listened", Lucide::Ear.into()),
        ExchangeKind::HeardNothing => ("exchange-heard-nothing", Lucide::Ear.into()),
        ExchangeKind::Status => ("exchange-status", Lucide::Volume2.into()),
    };
    (t(key), icon)
}

/// A time in the last exchanges: semibold when slow, a dot when there is
/// none.
fn figure_cell(figure: Option<Figure>, id: &str, cx: &App) -> AnyElement {
    match figure {
        Some(figure) => h_flex()
            .gap_1p5()
            .items_center()
            .when(figure.start.had_to_load(), |cell| {
                cell.child(idle_badge(id, figure.start, cx))
            })
            .child(
                div()
                    .when(figure.slow, |text| text.font_weight(FontWeight::SEMIBOLD))
                    .child(seconds(figure.ms)),
            )
            .into_any_element(),
        None => div()
            .text_color(cx.theme().muted_foreground)
            .child("·")
            .into_any_element(),
    }
}

/// "Idle" beside a time whose model had to load first: words on a neutral
/// pill, as the app's status is, with no dot and no tint, and a tooltip
/// saying what it means.
fn idle_badge(id: &str, start: Start, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let words = t(if start == Start::NotLoaded {
        "timings-not-loaded-tooltip"
    } else {
        "timings-idle-tooltip"
    });
    div()
        .id(SharedString::from(id.to_string()))
        .flex_shrink_0()
        .px_1p5()
        .rounded_full()
        .border_1()
        .border_color(theme.border)
        .text_xs()
        .font_weight(FontWeight::NORMAL)
        .text_color(theme.muted_foreground)
        .tooltip(move |window, cx| {
            Tooltip::new(words.clone())
                .max_w(px(TOOLTIP_WIDTH))
                .build(window, cx)
        })
        .child(t("timings-idle"))
        // For `just app-shot`'s pointer to find it.
        .test_support()
}

/// How wide the When column is: its widest label, the heading's included,
/// with the cell's padding, so no time runs into the icon beside it. Every
/// row gets the same width, so the icons line up. The kit keeps a cell at
/// least 100 px wide, which is wider than a time alone.
fn when_width<'a>(labels: impl IntoIterator<Item = &'a str>, window: &Window) -> Pixels {
    let padding = Size::default().table_cell_padding();
    let widest = labels
        .into_iter()
        // The table's words are `text_sm`, 0.875 rem.
        .map(|label| text_width(label, 0.875, FontWeight::NORMAL, window))
        .fold(px(0.), Pixels::max);
    (widest + padding.left + padding.right).ceil()
}

/// The last exchanges, as the kit's table.
fn exchange_table(rows: &[ExchangeRow], window: &Window, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let figure_head =
        |label: SharedString, width: f32| TableHead::new().w(px(width)).text_right().child(label);
    let when_head = t("timings-when");
    let whens: Vec<SharedString> = rows.iter().map(|row| when(&row.at)).collect();
    let when_w = when_width(
        whens
            .iter()
            .chain([&when_head])
            .map(|label| -> &str { label }),
        window,
    );
    Table::new()
        .border_1()
        .border_color(theme.border)
        .rounded(theme.radius)
        .accessibility_label(t("timings-recent"))
        .child(
            TableHeader::new().child(
                TableRow::new()
                    .child(
                        TableHead::new()
                            .w(when_w)
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .child(when_head),
                    )
                    .child(TableHead::new().child(t("timings-what")))
                    .child(TableHead::new().child(t("timings-session")))
                    .child(figure_head(t("timings-speech-starts"), 120.))
                    .child(figure_head(t("wait-transcript"), 104.))
                    .child(figure_head(t("wait-answer"), 96.)),
            ),
        )
        .child(
            TableBody::new().children(rows.iter().zip(whens).enumerate().map(|(ix, (row, at))| {
                let (words, icon) = kind_words(row.kind);
                let session = session_words(&row.session);
                let ended = matches!(
                    row.session,
                    super_voice_app_core::pages::assistants::timings::SessionLabel::Ended
                );
                TableRow::new()
                    .child(
                        TableCell::new()
                            .w(when_w)
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .text_color(muted)
                            .child(at),
                    )
                    .child(
                        TableCell::new().child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(icon.small().text_color(muted))
                                .child(words),
                        ),
                    )
                    .child(
                        TableCell::new()
                            .when(ended, |cell| cell.text_color(muted))
                            .child(div().truncate().child(session)),
                    )
                    .child(TableCell::new().w(px(120.)).text_right().child(figure_cell(
                        row.speech_starts,
                        &format!("idle-{ix}-starts"),
                        cx,
                    )))
                    .child(TableCell::new().w(px(104.)).text_right().child(figure_cell(
                        row.transcript,
                        &format!("idle-{ix}-transcript"),
                        cx,
                    )))
                    .child(TableCell::new().w(px(96.)).text_right().child(figure_cell(
                        row.answer,
                        &format!("idle-{ix}-answer"),
                        cx,
                    )))
            })),
        )
}

/// The last exchanges as rows, in a narrow window: what and when, the
/// session, then its times on a line.
fn exchange_rows(rows: &[ExchangeRow], cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (muted, border) = (theme.muted_foreground, theme.border);
    v_flex()
        .rounded(theme.radius)
        .border_1()
        .border_color(border)
        .children(rows.iter().enumerate().map(|(ix, row)| {
            let (words, icon) = kind_words(row.kind);
            let mut times: Vec<AnyElement> = Vec::new();
            for (label, figure, key) in [
                (t("timings-starts"), row.speech_starts, "starts"),
                (t("wait-transcript"), row.transcript, "transcript"),
                (t("wait-answer"), row.answer, "answer"),
            ] {
                if figure.is_some() {
                    if !times.is_empty() {
                        times.push(div().text_color(muted).child("·").into_any_element());
                    }
                    times.push(
                        h_flex()
                            .gap_1()
                            .child(label)
                            .child(figure_cell(figure, &format!("idle-{ix}-{key}"), cx))
                            .into_any_element(),
                    );
                }
            }
            h_flex()
                .px_3()
                .py_2()
                .gap_3()
                .items_start()
                .when(ix > 0, |item| item.border_t_1().border_color(border))
                .child(div().pt_0p5().child(icon.small().text_color(muted)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .child(
                            h_flex()
                                .gap_2()
                                .child(div().flex_1().min_w_0().truncate().child(words))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .whitespace_nowrap()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(when(&row.at)),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .truncate()
                                .child(session_words(&row.session)),
                        )
                        .child(h_flex().flex_wrap().gap_x_1p5().text_xs().children(times)),
                )
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every wait has its words, its description and its tooltip.
    #[test]
    fn every_wait_has_its_words() {
        for wait in Wait::ALL {
            let key = match wait {
                Wait::ReplyStarts => "wait-reply-starts",
                Wait::QuestionStarts => "wait-question-starts",
                Wait::StatusStarts => "wait-status-starts",
                Wait::Transcript => "wait-transcript",
                Wait::Answer => "wait-answer",
            };
            for key in [
                key.to_string(),
                format!("{key}-description"),
                format!("{key}-info"),
            ] {
                assert!(
                    super_voice_app_core::i18n::LANGUAGE_LOADER.has(&key),
                    "no message {key}"
                );
            }
        }
        assert_eq!(wait_key(Wait::Answer), "answer");
    }
}
