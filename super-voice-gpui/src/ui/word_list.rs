// SPDX-License-Identifier: GPL-3.0-only
//! A list edited one field per item: a context's words to listen for, a voice
//! command's phrases. Each item has a field and a button that removes it; the
//! last field is empty, where the next item goes, and Enter opens a new one.
//! The rows, and what a key does to them, are the core's
//! (`state::word_rows`); this keeps one field per row.
//!
//! ```ignore
//! word_list::sync(&mut self.fields, &rows, t("contexts-add-a-word"), window, cx, on_event);
//! let removes = word_list::removes(self.fields.len(), cx, |this, index, window, cx| ...);
//! v_flex().children(word_list::rows(&self.fields, "remove-word", &t("remove-word"), removes))
//! ```

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input as TextInput, InputEvent, InputState};
use gpui_kit::component::{IconName, Sizable as _, h_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, IntoElement, ParentElement as _,
    SharedString, Styled as _, Subscription, Window, div, px,
};
use super_voice_app_core::state::word_rows::RowId;

/// One item's field.
pub struct WordField {
    row: RowId,
    input: Entity<InputState>,
    _subscription: Subscription,
}

impl WordField {
    /// The row it edits.
    #[must_use]
    pub fn row(&self) -> RowId {
        self.row
    }

    /// The field itself, for a page's tests to read and type in.
    #[cfg(all(test, target_os = "linux"))]
    pub fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    /// Put the cursor in it.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }
}

/// Keep `fields` in step with `rows`: a field per row, in its order, each
/// showing its row's text. A row the core added, split or removed gets or
/// loses its field; one the user is typing in keeps it. `on_event` hears
/// each field's events, with the row it edits.
pub fn sync<V: 'static>(
    fields: &mut Vec<WordField>,
    rows: &[(RowId, String)],
    placeholder: &SharedString,
    window: &mut Window,
    cx: &mut Context<V>,
    on_event: impl Fn(&mut V, RowId, &Entity<InputState>, &InputEvent, &mut Window, &mut Context<V>)
    + Clone
    + 'static,
) {
    let mut kept = std::mem::take(fields);
    for (row, value) in rows {
        let field = match kept.iter().position(|field| field.row == *row) {
            Some(at) => {
                let field = kept.swap_remove(at);
                if field.input.read(cx).value().as_ref() != value {
                    let value = value.clone();
                    field
                        .input
                        .update(cx, |input, cx| input.set_value(value, window, cx));
                }
                field
            }
            None => field(*row, value, placeholder, window, cx, on_event.clone()),
        };
        fields.push(field);
    }
}

/// A field for `row`, holding `value`.
fn field<V: 'static>(
    row: RowId,
    value: &str,
    placeholder: &SharedString,
    window: &mut Window,
    cx: &mut Context<V>,
    on_event: impl Fn(&mut V, RowId, &Entity<InputState>, &InputEvent, &mut Window, &mut Context<V>)
    + 'static,
) -> WordField {
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder.clone())
            .default_value(value.to_string())
    });
    let subscription = cx.subscribe_in(&input, window, move |this, input, event, window, cx| {
        on_event(this, row, input, event, window, cx);
    });
    WordField {
        row,
        input,
        _subscription: subscription,
    }
}

/// What each of `count` fields' remove buttons does: `remove` with the
/// field's index, on the page.
pub fn removes<V: 'static>(
    count: usize,
    cx: &mut Context<V>,
    remove: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + Clone + 'static,
) -> Vec<impl Fn(&ClickEvent, &mut Window, &mut App) + 'static> {
    let page = cx.entity().downgrade();
    (0..count)
        .map(|index| {
            let (page, remove) = (page.clone(), remove.clone());
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                let _ = page.update(cx, |this, cx| remove(this, index, window, cx));
            }
        })
        .collect()
}

/// One line per field: the field, and a button that removes its item; the
/// last, empty one has none. `id` names the buttons, unique on the page;
/// `removes` are what each button does, one per field in order.
pub fn rows<L>(
    fields: &[WordField],
    id: &str,
    remove: &SharedString,
    removes: impl IntoIterator<Item = L>,
) -> Vec<AnyElement>
where
    L: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
{
    let last = fields.len().saturating_sub(1);
    fields
        .iter()
        .zip(removes)
        .enumerate()
        .map(|(index, (field, on_remove))| {
            let button = (index != last).then(|| {
                Button::new(SharedString::from(format!("{id}-{}", field.row.get())))
                    .ghost()
                    .small()
                    .icon(IconName::Close)
                    .accessibility_label(remove.clone())
                    .tooltip(remove.clone())
                    .on_click(on_remove)
            });
            h_flex()
                .gap_1()
                .child(div().flex_1().child(TextInput::new(&field.input)))
                .child(div().w(px(28.)).children(button))
                .into_any_element()
        })
        .collect()
}
