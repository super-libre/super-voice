// SPDX-License-Identifier: GPL-3.0-only

//! A short list of facts: a label beside each value, in a bordered box.
//!
//! The kit's `DescriptionList` draws the same thing, and the look here is
//! its small, one-column one. In gpui-kit 1.0 to 1.2 its label cell no
//! longer fills the row when the value wraps onto a second line: the cell
//! asks for its height as a percentage of a row that has none, which GPUI's
//! layout stopped answering in taffy 0.16.1. Use the kit's again once that is
//! fixed.
//!
//! ```ignore
//! FactList::new(px(120.)).fact(t("status"), status)
//! ```

use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString,
    Styled as _, Window, div,
};

/// The list, its facts in the order they were added.
#[derive(IntoElement)]
pub struct FactList {
    label_width: Pixels,
    rows: Vec<(SharedString, AnyElement)>,
}

impl FactList {
    /// An empty list, its labels `label_width` wide.
    #[must_use]
    pub fn new(label_width: Pixels) -> Self {
        Self {
            label_width,
            rows: Vec::new(),
        }
    }

    /// Add a fact.
    #[must_use]
    pub fn fact(mut self, label: impl Into<SharedString>, value: impl IntoElement) -> Self {
        self.rows.push((label.into(), value.into_any_element()));
        self
    }
}

impl RenderOnce for FactList {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let last = self.rows.len().saturating_sub(1);
        v_flex()
            .overflow_hidden()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .children(
                self.rows
                    .into_iter()
                    .enumerate()
                    .map(|(at, (label, value))| {
                        div()
                            .flex()
                            .when(at != last, |row| {
                                row.border_b_1().border_color(theme.border)
                            })
                            .child(
                                div()
                                    .flex_none()
                                    .w(self.label_width)
                                    .px_1()
                                    .py_0p5()
                                    .border_r_1()
                                    .border_color(theme.border)
                                    .bg(theme.tokens.description_list_label)
                                    .text_sm()
                                    .text_color(theme.description_list_label_foreground)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .px_1()
                                    .py_0p5()
                                    .overflow_hidden()
                                    .child(value),
                            )
                    }),
            )
    }
}
