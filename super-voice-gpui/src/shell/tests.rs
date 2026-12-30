// SPDX-License-Identifier: GPL-3.0-only
//! Back and Forward, on the window itself: a real [`Shell`] in a window, with
//! no daemon behind it.
//!
//! Nothing here asks a daemon for anything, or the tests would bring up the
//! consent dialog on the desktop they run on. The connection is fixed, and no
//! test shows a page that reads when it is shown:
//!
//! - Never Shortcuts or Settings: they read the desktop's shortcuts and the
//!   menu bar item each time they are shown.
//! - Assistants and Contexts only on a daemon that is down ([`down`]): they
//!   read each time they are shown while it answers.

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Bounds, Entity, Modifiers, MouseButton, MouseDownEvent, NavigationDirection,
    Pixels, PlatformInput, Point, TestAppContext, VisualTestContext, WindowBounds, WindowOptions,
    point, px, size,
};
use super_voice_app_core::pages::setup::{Input as SetupInput, Pane, SetupState};
use super_voice_app_core::state::connection::DaemonStatus;
use super_voice_shared::models::assistants::AssistantId;
use super_voice_shared::models::notification_method::NotificationMethod;

use super::sidebar::Row;
use super::{Services, Shell};
use crate::connection::Connection;
use crate::daemon_events::DaemonEvents;
use crate::pages::Page;
use crate::readiness::Readiness;
use crate::setup::Setup;

/// A wide window: the sidebar beside the page, and a list beside its detail.
const WIDE: (f32, f32) = (1200., 760.);
/// A narrow one: no sidebar, and a detail takes its list's place.
const NARROW: (f32, f32) = (480., 700.);

/// A window `width` by `height` on About, the daemon as `status` says.
fn open(
    status: DaemonStatus,
    (width, height): (f32, f32),
    cx: &mut TestAppContext,
) -> (Entity<Shell>, VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        super::bind_keys(cx);
    });
    let opened = cx.update(|cx| {
        let services = Services {
            connection: cx.new(|_| Connection::fixed(status)),
            readiness: cx.new(|_| Readiness::new()),
            events: cx.new(|_| DaemonEvents::new()),
            setup: cx.new(|_| Setup::fixed(SetupState::new(Pane::DeviceControl))),
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: Point::default(),
                size: size(px(width), px(height)),
            })),
            ..WindowOptions::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| Shell::new(Page::About, services, false, window, cx))
        })
    });
    let (window, shell) = cx
        .foreground_executor
        .block_test(opened)
        .expect("the window opens");
    let mut cx = VisualTestContext::from_window(window, cx);
    draw(&mut cx);
    (shell, cx)
}

/// A wide window whose daemon answers.
fn connected(cx: &mut TestAppContext) -> (Entity<Shell>, VisualTestContext) {
    open(DaemonStatus::Connected, WIDE, cx)
}

/// A wide window whose daemon is down: the Connection page shows in place
/// of the pages that need it.
fn down(cx: &mut TestAppContext) -> (Entity<Shell>, VisualTestContext) {
    open(DaemonStatus::Error("down".into()), WIDE, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
    });
}

/// Show `page` as its row in the sidebar does, and draw it.
fn go(shell: &Entity<Shell>, page: Page, cx: &mut VisualTestContext) {
    shell.update_in(cx, |shell, window, cx| shell.go(page, window, cx));
    draw(cx);
}

/// Show an assistant's own page as its row in the sidebar does, and draw it.
fn go_to_assistant(shell: &Entity<Shell>, id: &str, cx: &mut VisualTestContext) {
    shell.update_in(cx, |shell, window, cx| {
        shell.go_to_sub_page(Page::Assistants, id, window, cx);
    });
    draw(cx);
}

/// Have the daemon list `connected` as the assistants connected.
fn list_assistants(shell: &Entity<Shell>, connected: &[AssistantId], cx: &mut VisualTestContext) {
    shell.update_in(cx, |shell, _, cx| {
        let assistants = shell.handle(Page::Assistants).clone();
        assistants.list_assistants(connected, cx);
    });
    draw(cx);
}

/// The place the window shows.
fn place(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Row {
    shell.read_with(cx, |shell, cx| shell.place(cx))
}

/// Inside the page, in a window of either size: clear of the sidebar and the
/// title bar.
fn on_the_page(cx: &mut VisualTestContext) -> Point<Pixels> {
    cx.update(|window, _| {
        let window = window.viewport_size();
        point(window.width * 0.7, window.height * 0.5)
    })
}

/// On the title bar, clear of the app's name at its start and the window's
/// buttons at its end.
fn on_the_title_bar(cx: &mut VisualTestContext) -> Point<Pixels> {
    cx.update(|window, _| point(window.viewport_size().width * 0.5, px(12.)))
}

/// Press the mouse's back button over the page, and draw.
fn mouse_back(cx: &mut VisualTestContext) {
    let at = on_the_page(cx);
    press(NavigationDirection::Back, at, cx);
}

/// Press the mouse's forward button over the page, and draw.
fn mouse_forward(cx: &mut VisualTestContext) {
    let at = on_the_page(cx);
    press(NavigationDirection::Forward, at, cx);
}

/// Press and release one of the mouse's two side buttons at `at`, and draw.
fn press(direction: NavigationDirection, at: Point<Pixels>, cx: &mut VisualTestContext) {
    let button = MouseButton::Navigate(direction);
    cx.simulate_mouse_down(at, button, Modifiers::default());
    cx.simulate_mouse_up(at, button, Modifiers::default());
    draw(cx);
}

/// Press `keys`, and draw.
fn keys(keys: &str, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(keys);
    draw(cx);
}

const ABOUT: Row = Row::page(Page::About);
const UPDATES: Row = Row::page(Page::Updates);
const NOTES: Row = Row::page(Page::Notes);
const LIBRARY: Row = Row::page(Page::Library);
const CLIPS: Row = Row::page(Page::Clips);
const ASSISTANTS: Row = Row::page(Page::Assistants);
const CODEX: Row = Row::sub(Page::Assistants, "codex");

#[gpui_kit::test]
fn the_mouse_goes_back_and_forward_through_the_pages(cx: &mut TestAppContext) {
    let (shell, mut cx) = connected(cx);
    go(&shell, Page::Notes, &mut cx);
    go(&shell, Page::Library, &mut cx);

    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), NOTES);
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT);
    // Nothing before the first place.
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT);

    mouse_forward(&mut cx);
    assert_eq!(place(&shell, &mut cx), NOTES);
    mouse_forward(&mut cx);
    assert_eq!(place(&shell, &mut cx), LIBRARY);
    // Nothing after the last.
    mouse_forward(&mut cx);
    assert_eq!(place(&shell, &mut cx), LIBRARY);
}

#[gpui_kit::test]
fn a_new_place_drops_the_way_forward(cx: &mut TestAppContext) {
    let (shell, mut cx) = connected(cx);
    go(&shell, Page::Notes, &mut cx);
    go(&shell, Page::Library, &mut cx);
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), NOTES);

    go(&shell, Page::Clips, &mut cx);
    mouse_forward(&mut cx);
    assert_eq!(place(&shell, &mut cx), CLIPS, "Library is no longer ahead");
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), NOTES);
}

#[gpui_kit::test]
fn the_keys_follow_the_same_history(cx: &mut TestAppContext) {
    let (shell, mut cx) = connected(cx);
    go(&shell, Page::Notes, &mut cx);
    go(&shell, Page::Library, &mut cx);

    keys("alt-left", &mut cx);
    assert_eq!(place(&shell, &mut cx), NOTES);
    // The mouse went back, the keys go forward from there, and the other
    // way round.
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT);
    keys("alt-right", &mut cx);
    assert_eq!(place(&shell, &mut cx), NOTES);
    keys("alt-right", &mut cx);
    assert_eq!(place(&shell, &mut cx), LIBRARY);
    keys("alt-left", &mut cx);
    mouse_forward(&mut cx);
    assert_eq!(place(&shell, &mut cx), LIBRARY);
}

#[gpui_kit::test]
fn in_a_text_field_the_keys_do_nothing_and_the_mouse_still_goes_back(cx: &mut TestAppContext) {
    let (shell, mut cx) = connected(cx);
    go(&shell, Page::Notes, &mut cx);
    go(&shell, Page::Library, &mut cx);
    // On Notes, with a place before it and a place ahead.
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), NOTES);
    let notes = shell.read_with(&cx, |shell, _| shell.handle(Page::Notes).clone());
    let focus_the_search = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| notes.focus_the_notes_search(window, cx));
        draw(cx);
    };
    focus_the_search(&mut cx);
    cx.simulate_input("heater");
    draw(&mut cx);
    assert_eq!(cx.update(|_, cx| notes.notes_searched_for(cx)), "heater");

    keys("alt-left", &mut cx);
    assert_eq!(place(&shell, &mut cx), NOTES, "Back's keys");
    keys("alt-right", &mut cx);
    assert_eq!(place(&shell, &mut cx), NOTES, "Forward's keys");

    mouse_forward(&mut cx);
    assert_eq!(place(&shell, &mut cx), LIBRARY, "the mouse, from the field");
    mouse_back(&mut cx);
    focus_the_search(&mut cx);
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT, "the mouse, from the field");
    // What was typed is still there.
    assert_eq!(cx.update(|_, cx| notes.notes_searched_for(cx)), "heater");
}

#[gpui_kit::test]
fn the_mouse_works_right_after_a_key_press_without_moving(cx: &mut TestAppContext) {
    let (shell, mut cx) = connected(cx);
    go(&shell, Page::Notes, &mut cx);
    go(&shell, Page::Library, &mut cx);

    // After a key press, GPUI takes nothing to be under the pointer until
    // the mouse is used again. The press is the first it hears of the mouse.
    keys("alt-left", &mut cx);
    assert_eq!(place(&shell, &mut cx), NOTES);
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT);
    keys("alt-right", &mut cx);
    mouse_forward(&mut cx);
    assert_eq!(place(&shell, &mut cx), LIBRARY);
}

#[gpui_kit::test]
fn a_press_does_nothing_while_the_palette_is_open(cx: &mut TestAppContext) {
    let (shell, mut cx) = connected(cx);
    go(&shell, Page::Notes, &mut cx);
    shell.update_in(&mut cx, |shell, window, cx| shell.open_palette(window, cx));
    draw(&mut cx);
    let palette_is_open = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| gpui_kit::component::WindowExt::has_active_dialog(window, cx))
    };
    assert!(palette_is_open(&mut cx));

    // Over the palette, and beside it, over a row of the sidebar.
    let beside = cx.update(|window, _| window.find("page-clips").bounds().center());
    mouse_back(&mut cx);
    press(NavigationDirection::Back, beside, &mut cx);
    assert_eq!(place(&shell, &mut cx), NOTES);
    keys("alt-left", &mut cx);
    assert_eq!(place(&shell, &mut cx), NOTES);
    assert!(palette_is_open(&mut cx), "and the palette stays");

    cx.update(|window, cx| gpui_kit::component::WindowExt::close_dialog(window, cx));
    draw(&mut cx);
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT);
}

#[gpui_kit::test]
fn back_from_an_assistants_page_goes_to_the_place_before_it(cx: &mut TestAppContext) {
    let (shell, mut cx) = down(cx);
    list_assistants(
        &shell,
        &[AssistantId::ClaudeCode, AssistantId::Codex],
        &mut cx,
    );
    go(&shell, Page::Updates, &mut cx);
    go_to_assistant(&shell, "codex", &mut cx);
    assert_eq!(place(&shell, &mut cx), CODEX);

    // Not to the list of assistants, which the window did not show.
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), UPDATES);
    mouse_forward(&mut cx);
    assert_eq!(place(&shell, &mut cx), CODEX);
}

/// The page opens an assistant's own page itself, from its list: the window
/// is never told, and it is a place all the same.
#[gpui_kit::test]
fn an_assistants_page_opened_from_the_list_is_a_place(cx: &mut TestAppContext) {
    let (shell, mut cx) = down(cx);
    list_assistants(&shell, &[AssistantId::Codex], &mut cx);
    go(&shell, Page::Assistants, &mut cx);
    shell.update_in(&mut cx, |shell, window, cx| {
        let assistants = shell.handle(Page::Assistants).clone();
        assistants.open_sub_page(Some("codex"), window, cx);
    });
    draw(&mut cx);
    assert_eq!(place(&shell, &mut cx), CODEX);

    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), ASSISTANTS);
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT);
    mouse_forward(&mut cx);
    mouse_forward(&mut cx);
    assert_eq!(place(&shell, &mut cx), CODEX);
}

#[gpui_kit::test]
fn an_assistant_no_longer_listed_is_skipped(cx: &mut TestAppContext) {
    let (shell, mut cx) = down(cx);
    list_assistants(
        &shell,
        &[AssistantId::ClaudeCode, AssistantId::Codex],
        &mut cx,
    );
    go_to_assistant(&shell, "codex", &mut cx);
    go(&shell, Page::Updates, &mut cx);

    // Disconnected meanwhile.
    list_assistants(&shell, &[AssistantId::ClaudeCode], &mut cx);
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT);
    mouse_forward(&mut cx);
    assert_eq!(place(&shell, &mut cx), UPDATES);

    // Connected again, its page is a place again.
    list_assistants(
        &shell,
        &[AssistantId::ClaudeCode, AssistantId::Codex],
        &mut cx,
    );
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), CODEX);
}

#[gpui_kit::test]
fn finish_setup_is_skipped_once_it_is_out_of_the_sidebar(cx: &mut TestAppContext) {
    let (shell, mut cx) = connected(cx);
    let setup = shell.read_with(&cx, |shell, _| shell.shared.setup.clone());
    // The user asked for notifications, and macOS shows none: Finish setup
    // is in the sidebar.
    let notifications = |shown: bool, cx: &mut VisualTestContext| {
        setup.update(cx, |setup, cx| {
            setup.send(SetupInput::MethodRead(NotificationMethod::Auto), cx);
            setup.send(SetupInput::NotificationsRead(Some(shown)), cx);
        });
        draw(cx);
    };
    notifications(false, &mut cx);
    assert!(shell.read_with(&cx, |shell, cx| shell.setup_row_shown(cx)));
    go(&shell, Page::FinishSetup, &mut cx);
    go(&shell, Page::Updates, &mut cx);

    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), Row::page(Page::FinishSetup));
    mouse_forward(&mut cx);
    assert_eq!(place(&shell, &mut cx), UPDATES);

    // Allowed meanwhile: the row is gone, and so is the place.
    notifications(true, &mut cx);
    assert!(!shell.read_with(&cx, |shell, cx| shell.setup_row_shown(cx)));
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT);
    mouse_forward(&mut cx);
    assert_eq!(place(&shell, &mut cx), UPDATES);
}

#[gpui_kit::test]
fn back_closes_a_note_shown_alone_first_then_goes_to_the_place_before(cx: &mut TestAppContext) {
    let (shell, mut cx) = open(DaemonStatus::Connected, NARROW, cx);
    go(&shell, Page::Notes, &mut cx);
    let notes = shell.read_with(&cx, |shell, _| shell.handle(Page::Notes).clone());
    cx.update(|window, cx| notes.open_a_note(window, cx));
    draw(&mut cx);
    assert!(cx.update(|_, cx| notes.has_a_note_open(cx)));

    mouse_back(&mut cx);
    assert!(!cx.update(|_, cx| notes.has_a_note_open(cx)), "the note");
    assert_eq!(place(&shell, &mut cx), NOTES, "its list");
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT);

    // The keys do the same.
    mouse_forward(&mut cx);
    cx.update(|window, cx| notes.open_a_note(window, cx));
    draw(&mut cx);
    shell.update_in(&mut cx, |shell, window, cx| shell.focus.focus(window, cx));
    keys("alt-left", &mut cx);
    assert!(!cx.update(|_, cx| notes.has_a_note_open(cx)), "the note");
    assert_eq!(place(&shell, &mut cx), NOTES, "its list");
    keys("alt-left", &mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT);
}

/// In a wide window the note is beside its list, not in its place: there is
/// nothing to close, and Back goes to the place before at once.
#[gpui_kit::test]
fn back_leaves_a_note_beside_its_list_open(cx: &mut TestAppContext) {
    let (shell, mut cx) = connected(cx);
    go(&shell, Page::Notes, &mut cx);
    let notes = shell.read_with(&cx, |shell, _| shell.handle(Page::Notes).clone());
    cx.update(|window, cx| notes.open_a_note(window, cx));
    draw(&mut cx);

    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT);
    assert!(cx.update(|_, cx| notes.has_a_note_open(cx)));
}

/// Both presses reach the window before it draws again: the second goes on
/// from where the first went.
#[gpui_kit::test]
fn two_presses_before_a_frame_go_back_two_places(cx: &mut TestAppContext) {
    let (shell, mut cx) = connected(cx);
    go(&shell, Page::Notes, &mut cx);
    go(&shell, Page::Library, &mut cx);
    let at = on_the_page(&mut cx);
    let twice = |direction, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            for _ in 0..2 {
                let press = MouseDownEvent {
                    button: MouseButton::Navigate(direction),
                    position: at,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                };
                window.dispatch_event(PlatformInput::MouseDown(press), cx);
            }
        });
        draw(cx);
    };

    twice(NavigationDirection::Back, &mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT);
    twice(NavigationDirection::Forward, &mut cx);
    assert_eq!(place(&shell, &mut cx), LIBRARY);
}

/// The press reaches the window before it has drawn the page it just went
/// to. That page is the one Back leaves all the same, and Forward returns to.
#[gpui_kit::test]
fn back_right_after_going_to_a_page_returns_to_the_page_before(cx: &mut TestAppContext) {
    let (shell, mut cx) = connected(cx);
    go(&shell, Page::Notes, &mut cx);
    let at = on_the_page(&mut cx);
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.go(Page::Library, window, cx));
        let press = MouseDownEvent {
            button: MouseButton::Navigate(NavigationDirection::Back),
            position: at,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        };
        window.dispatch_event(PlatformInput::MouseDown(press), cx);
    });
    draw(&mut cx);

    assert_eq!(place(&shell, &mut cx), NOTES);
    mouse_forward(&mut cx);
    assert_eq!(place(&shell, &mut cx), LIBRARY);
    mouse_back(&mut cx);
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT);
}

#[gpui_kit::test]
fn a_press_over_the_title_bar_or_the_sidebar_moves_like_anywhere_else(cx: &mut TestAppContext) {
    let (shell, mut cx) = connected(cx);
    go(&shell, Page::Notes, &mut cx);
    go(&shell, Page::Library, &mut cx);
    let bar = on_the_title_bar(&mut cx);
    let row = cx.update(|window, _| window.find("page-clips").bounds().center());

    press(NavigationDirection::Back, bar, &mut cx);
    assert_eq!(place(&shell, &mut cx), NOTES, "over the title bar");
    press(NavigationDirection::Back, row, &mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT, "over a row of the sidebar");
    press(NavigationDirection::Forward, row, &mut cx);
    assert_eq!(place(&shell, &mut cx), NOTES);
    press(NavigationDirection::Forward, bar, &mut cx);
    assert_eq!(place(&shell, &mut cx), LIBRARY);
}

/// The Connection page shows in place of the pages that need the daemon.
/// They are places all the same, and so are the pages that open without it.
#[gpui_kit::test]
fn the_window_moves_through_its_places_while_the_daemon_is_down(cx: &mut TestAppContext) {
    let (shell, mut cx) = down(cx);
    go(&shell, Page::Notes, &mut cx);
    go(&shell, Page::Updates, &mut cx);
    go(&shell, Page::Library, &mut cx);
    assert!(shell.read_with(&cx, |shell, cx| shell.shows_connection(cx)));

    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), UPDATES);
    keys("alt-left", &mut cx);
    assert_eq!(place(&shell, &mut cx), NOTES);
    assert!(shell.read_with(&cx, |shell, cx| shell.shows_connection(cx)));
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT);
    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT);
    keys("alt-right", &mut cx);
    mouse_forward(&mut cx);
    mouse_forward(&mut cx);
    assert_eq!(place(&shell, &mut cx), LIBRARY);
}

/// A window too narrow for the sidebar keeps the same history.
#[gpui_kit::test]
fn a_narrow_window_goes_back_and_forward_too(cx: &mut TestAppContext) {
    let (shell, mut cx) = open(DaemonStatus::Connected, NARROW, cx);
    go(&shell, Page::Notes, &mut cx);
    go(&shell, Page::Library, &mut cx);
    let bar = on_the_title_bar(&mut cx);

    mouse_back(&mut cx);
    assert_eq!(place(&shell, &mut cx), NOTES);
    press(NavigationDirection::Back, bar, &mut cx);
    assert_eq!(place(&shell, &mut cx), ABOUT);
    mouse_forward(&mut cx);
    assert_eq!(place(&shell, &mut cx), NOTES);
}
