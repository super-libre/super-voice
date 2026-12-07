// SPDX-License-Identifier: GPL-3.0-only
//! A word list's editor, drawn under its settings row: one row per rule,
//! the words looked for, an arrow, what replaces them, and a button that
//! removes the rule; the last, empty row is where the next one goes. Enter in
//! the first field goes to the second, Enter in the second opens a new row.
//!
//! The corrections on speech to text's Behavior page and the pronunciations
//! on text to speech's are this one editor over a different list. It is an
//! entity of its own, which reads and stores its list itself: the page
//! holding it only tells it when the page is reached and what the daemon
//! said. What a key press does is the core's (`pages::word_rules`).

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input as TextInput, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Window, div, px,
};
use super_voice_app_core::events::{Event, setting_changed};
use super_voice_app_core::pages::word_rules::{self as page, Effect, Input};
use super_voice_app_core::state::contexts::RowId;
use super_voice_app_core::state::word_rules::{Side, WordList, WordRulesState};

use crate::effects::{self, CorePage, Runner, runner};
use crate::t;
use crate::ui::toast::{self, Toast};

/// The editor over one word list.
pub struct WordRulesEditor {
    state: WordRulesState,
    /// The fields of each row of the core's, in its order.
    fields: Vec<RowFields>,
}

/// One row's two fields.
struct RowFields {
    row: RowId,
    find: Entity<InputState>,
    replace: Entity<InputState>,
    _subscriptions: [Subscription; 2],
}

impl WordRulesEditor {
    /// An editor over `list`, empty until [`reached`](Self::reached).
    pub fn new(list: WordList, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut editor = Self {
            state: WordRulesState::new(list),
            fields: Vec::new(),
        };
        editor.sync_fields(window, cx);
        editor
    }

    /// Read the list: the page holding it was reached.
    pub fn reached(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send(Input::Reload, window, cx);
    }

    /// Read the list again when another app, or this one, changed it.
    pub fn heard(&mut self, event: &Event, window: &mut Window, cx: &mut Context<Self>) {
        if setting_changed(event) == Some(page::setting(self.state.list)) {
            self.send(Input::Reload, window, cx);
        }
    }

    /// Show `rules` as if the daemon had them, for a screenshot.
    #[cfg(feature = "screenshot")]
    pub fn pretend(&mut self, rules: &[(&str, &str)], window: &mut Window, cx: &mut Context<Self>) {
        let rules = rules
            .iter()
            .map(|(find, replace)| ((*find).to_string(), (*replace).to_string()))
            .collect();
        self.send(Input::Loaded(rules), window, cx);
    }

    /// Keep the fields in step with the core's rows: rows read, added or
    /// removed. A field whose row stays keeps its cursor.
    fn sync_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut kept = std::mem::take(&mut self.fields);
        for row in &self.state.rows {
            let fields = match kept.iter().position(|fields| fields.row == row.row) {
                Some(at) => {
                    let fields = kept.swap_remove(at);
                    for (input, value) in
                        [(&fields.find, &row.find), (&fields.replace, &row.replace)]
                    {
                        if input.read(cx).value().as_ref() != value.as_str() {
                            let value = value.clone();
                            input.update(cx, |input, cx| input.set_value(value, window, cx));
                        }
                    }
                    fields
                }
                None => self.row_fields(row.row, &row.find, &row.replace, window, cx),
            };
            self.fields.push(fields);
        }
    }

    /// The fields for row `row`.
    fn row_fields(
        &self,
        row: RowId,
        find: &str,
        replace: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> RowFields {
        let keys = page::keys(self.state.list);
        let find = field(keys.find, find, window, cx);
        let replace = field(keys.replace, replace, window, cx);
        let subscribe = |input: &Entity<InputState>,
                         side: Side,
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            cx.subscribe_in(input, window, move |this, input, event, window, cx| {
                let Some(index) = this.fields.iter().position(|fields| fields.row == row) else {
                    return;
                };
                match event {
                    InputEvent::Change => {
                        let value = input.read(cx).value().to_string();
                        if this.state.rows.get(index).map(|r| r.side(side)) != Some(value.as_str())
                        {
                            this.send(Input::Changed { index, side, value }, window, cx);
                        }
                    }
                    InputEvent::PressEnter { .. } => {
                        this.send(Input::Submitted { index, side }, window, cx);
                    }
                    InputEvent::Blur => this.send(Input::Left, window, cx),
                    InputEvent::Focus => {}
                }
            })
        };
        let subscriptions = [
            subscribe(&find, Side::Find, window, cx),
            subscribe(&replace, Side::Replace, window, cx),
        ];
        RowFields {
            row,
            find,
            replace,
            _subscriptions: subscriptions,
        }
    }

    /// A press that sends `input`.
    fn press(
        input: Input,
        cx: &mut Context<Self>,
    ) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _, window, cx| this.send(input.clone(), window, cx))
    }
}

/// A field holding `value`, showing `placeholder` while empty.
fn field(
    placeholder: &'static str,
    value: &str,
    window: &mut Window,
    cx: &mut Context<WordRulesEditor>,
) -> Entity<InputState> {
    let value = value.to_string();
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(t(placeholder))
            .default_value(value)
    })
}

impl CorePage for WordRulesEditor {
    type Input = Input;
    type Effect = Effect;

    fn send(&mut self, input: Input, window: &mut Window, cx: &mut Context<Self>) {
        let outcome = page::update(&mut self.state, input);
        self.sync_fields(window, cx);
        effects::run_effects(self, outcome.effects, window, cx);
        let list = self.state.list;
        toast::notice::<Self>(
            window,
            cx,
            outcome.clear_notice,
            outcome
                .notice
                .map(|notice| Toast::error(page::notice_text(list, &notice))),
        );
        cx.notify();
    }

    fn effect(
        &mut self,
        effect: Effect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Runner<Input>> {
        match effect {
            Effect::Load(list) => Some(runner(page::run_load(list))),
            Effect::Save(list, rules) => Some(runner(page::run_save(list, rules))),
            Effect::Focus(row, side) => {
                if let Some(fields) = self.fields.iter().find(|fields| fields.row == row) {
                    let input = match side {
                        Side::Find => &fields.find,
                        Side::Replace => &fields.replace,
                    };
                    input.update(cx, |input, cx| input.focus(window, cx));
                }
                None
            }
        }
    }
}

impl Render for WordRulesEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let remove_label = t(page::keys(self.state.list).remove);
        let last = self.fields.len().saturating_sub(1);
        let rows: Vec<_> = self
            .fields
            .iter()
            .enumerate()
            .map(|(index, fields)| {
                let remove = (index != last).then(|| {
                    Button::new(SharedString::from(format!(
                        "remove-rule-{}",
                        fields.row.get()
                    )))
                    .ghost()
                    .small()
                    .icon(IconName::Close)
                    .accessibility_label(remove_label.clone())
                    .tooltip(remove_label.clone())
                    .on_click(Self::press(Input::Removed(index), cx))
                });
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(TextInput::new(&fields.find)))
                    .child(Icon::new(IconName::ArrowRight).size_4().text_color(muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(TextInput::new(&fields.replace)),
                    )
                    .child(div().w(px(28.)).children(remove))
            })
            .collect();
        v_flex().w_full().gap_1().children(rows)
    }
}
