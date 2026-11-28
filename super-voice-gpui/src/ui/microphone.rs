// SPDX-License-Identifier: GPL-3.0-only
//! How to let the daemon use the microphone on macOS: why it can't hear,
//! Allow microphone, and the line under it. The Microphone card on Speech to
//! text › Models and the Finish setup page both draw it, from the window's
//! [`Setup`].
//!
//! ```ignore
//! v_flex().child(microphone::why(cx)).child(microphone::allow(&shared.setup, compact)).child(microphone::footer(card, cx))
//! ```

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, App, Entity, IntoElement, ParentElement as _, Styled as _, div};
use super_voice_app_core::pages::setup::{Input, TypedCard};

use crate::setup::Setup;
use crate::t;
use crate::ui::typing;

/// Why the daemon hears nothing.
pub fn why(cx: &App) -> AnyElement {
    div()
        .text_sm()
        .text_color(cx.theme().foreground)
        .child(t("microphone-not-allowed"))
        .into_any_element()
}

/// Allow microphone: macOS's prompt while it hasn't asked, System Settings
/// after. `compact` (a narrow window) uses a small button.
pub fn allow(setup: &Entity<Setup>, compact: bool) -> AnyElement {
    let setup = setup.clone();
    h_flex()
        .child(
            Button::new("allow-microphone")
                .primary()
                .icon(IconName::Mic)
                .label(t("allow-microphone"))
                .when(compact, Sizable::small)
                .on_click(move |_, _, cx| {
                    setup.update(cx, |setup, cx| setup.send(Input::AllowMicrophone, cx));
                }),
        )
        .into_any_element()
}

/// The line under the button, behind a rule: where to go if the user said
/// no before, or, after Allow microphone, that the app is checking.
pub fn footer(card: TypedCard, cx: &App) -> AnyElement {
    typing::rule_line(card == TypedCard::Checking, t("microphone-said-no"), cx)
}

/// What the Microphone card says once it is allowed: a green check, and
/// that Super Voice can hear now.
pub fn allowed(cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .gap_2()
        .items_start()
        .text_sm()
        .child(
            Icon::new(IconName::CircleCheck)
                .size_4()
                .flex_shrink_0()
                .text_color(theme.success),
        )
        .child(t("microphone-allowed"))
        .into_any_element()
}
