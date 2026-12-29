// SPDX-License-Identifier: GPL-3.0-only
//! The building blocks every page draws with, on top of the kit's
//! components: one small module each, with a one-line example at its top.
//!
//! - [`width`]: the window's and the content's width, and the rules that
//!   follow from them (two panes, the inspector, a card's fields, a row).
//! - [`list_detail::ListDetail`]: a list and its detail, side by side or one
//!   at a time with a back button.
//! - [`key_list`]: a list the keyboard reaches: Tab, Up and Down, Enter.
//! - [`status::StatusPill`] and [`status::StatusDot`]: status, as a dot on a
//!   neutral pill.
//! - [`settings_row::SettingsRow`]: title, description and control.
//! - [`card::Card`]: a bordered surface with a header.
//! - [`empty_state::EmptyState`]: nothing here yet, and what to do.
//! - [`fact_list::FactList`]: labels beside their values, in a bordered box.
//! - [`main_button::MainButton`]: the main button of a page, a card or a dialog.
//! - [`notice::Notice`]: an icon, a title and a sentence, in a page.
//! - [`page_header::PageHeader`]: where the page is, its title and actions.
//! - [`toast`]: the core's notices, as toasts.
//! - [`code_line`]: a command to copy, in the monospace font.
//! - [`waveform::Waveform`]: the daemon's microphone, live.
//! - [`typing`]: how to let the daemon type into other apps on macOS.
//! - [`word_list`]: a list edited one field per item, Enter for the next.

// The blocks are for the pages, and a page built later is the first to use
// some of them.
#![allow(dead_code)]

pub mod card;
pub mod empty_state;
pub mod fact_list;
pub mod key_list;
pub mod list_detail;
pub mod main_button;
pub mod microphone;
pub mod notice;
pub mod page_header;
pub mod settings_row;
pub mod status;
pub mod toast;
pub mod typing;
pub mod waveform;
pub mod width;
pub mod word_list;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{App, IntoElement, ParentElement as _, SharedString, Styled as _, div};

/// A line of code to read or copy, such as a command: monospace, on a muted
/// surface.
///
/// `ui::code_line("systemctl --user start super-voice".into(), cx)`
pub fn code_line(code: SharedString, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    div()
        .flex_1()
        .min_w_0()
        .px_3()
        .py_1p5()
        .rounded(theme.radius)
        .bg(theme.muted)
        .font_family(theme.mono_font_family.clone())
        .text_sm()
        .overflow_hidden()
        .child(code)
}
