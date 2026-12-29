// SPDX-License-Identifier: GPL-3.0-only
//! `super-voice-app --shot <out.png> [page] [light|dark] [width] [scenes]`,
//! with the `screenshot` feature: draw the app's window off screen, through
//! GPUI's headless renderer (wgpu on Linux, Metal on macOS), and save it as
//! a PNG. No display, no window on the desktop.
//!
//! The daemon is never asked: a new binary asking the daemon for a token
//! would bring up the consent dialog on the desktop the shot is taken on.
//! The window's connection is fixed, but a page's input can still reach for
//! the daemon (a key press that starts a recording), so `just app-shot` runs
//! the shot against a socket where no daemon listens, with folders of its own.
//! Everything the window shows is made up instead ("pretend"): the shell's
//! here (the daemon connected, each feature's readiness, the GPU), each
//! page's in its `PageView::pretend`. `scenes`, comma-separated, pick
//! states: the shell's (`palette`, `drawer`, `refused`, `stopped`) and any a
//! page draws (`dictating`). A page's `<page>-keys` scene gives its list the
//! keyboard's focus, and the shot presses Down once; `pages-keys` does the
//! same for the list of pages. `step-menu` opens the
//! first step's "…" menu on a Models page. `just app-shot` runs this.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::ThemeMode;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Bounds, HeadlessAppContext, Modifiers, MouseMoveEvent, PlatformInput,
    ScrollDelta, WindowBounds, WindowOptions, point, px, size,
};
use super_voice_app_core::daemon::client::{LoadFailure, ModelState, Permissions, StageState};
use super_voice_app_core::pages::readiness::{Input, ReadinessState, update};
use super_voice_app_core::pages::setup::{Input as SetupInput, Pane, SetupState};
use super_voice_app_core::state::Stage;
use super_voice_app_core::state::connection::DaemonStatus;
use super_voice_shared::models::notification_method::NotificationMethod;
use super_voice_shared::models::protocol::{DownloadProgress, GpuInfo};

use crate::connection::Connection;
use crate::daemon_events::DaemonEvents;
use crate::pages::Page;
use crate::readiness::Readiness;
use crate::setup::Setup;
use crate::shell::{Services, Shell};

/// The flag that selects this mode.
pub const FLAG: &str = "--shot";

/// The frames drawn after the scenes are set, [`FRAME`] apart: long enough
/// for the kit's animations (150 ms) to end.
const ANIMATION_FRAMES: u32 = 6;
const FRAME: std::time::Duration = std::time::Duration::from_millis(60);

/// The shell's own scenes. The `typing-*` and `notifications-*` ones set what
/// macOS allows: `typing-off` (the daemon may not type: the Typed card and
/// Finish setup say how to allow it), `typing-checking` (after Open Device
/// Control, the path copied), `typing-ready` (just allowed: the Ready card),
/// `typing-allowed` (allowed, with Finish setup still shown);
/// `notifications-off` and `notifications-on` (Settings' row, Finish
/// setup's item); `accessibility` (the pane's name before macOS 27);
/// `typing-failed` and `typing-failed-secure` (the toast for a dictation that
/// went to the clipboard); `scroll-typed` (Models scrolled to the Typed step);
/// `tall` (a window [`TALL`] high, for a page longer than the usual window);
/// `short` (the smallest window's height), with `pages-end` for the list of
/// pages scrolled to its end, or `pages-top` for the user scrolling it back
/// to its start, and `pages-bar` for its scrollbar, with the pointer beside
/// its rows; `no-backend` (neither feature has one);
/// `pages-keys` (the list of pages with the keyboard's focus);
/// `hover:<element>` (the pointer over the element of that name, for its
/// tooltip, after the tooltip's delay); `click:<element>` (a press on it
/// first, such as `click:page-assistants`, a row of the list of pages) and
/// `press:<key>` (`press:enter`), more than one in turn.
const SHELL_SCENES: &[&str] = &[
    "palette",
    "drawer",
    "refused",
    "stopped",
    "typing-off",
    "typing-checking",
    "typing-ready",
    "typing-allowed",
    "notifications-off",
    "notifications-on",
    "accessibility",
    "typing-failed",
    "typing-failed-secure",
    "scroll-typed",
    "tall",
    "short",
    "pages-keys",
    "pages-end",
    "pages-top",
    "pages-bar",
    "no-backend",
];

/// How long the pointer rests on an element before the shot.
const HOVER_WAIT: std::time::Duration = std::time::Duration::from_millis(1200);

/// The window's height in the `tall` scene.
const TALL: f32 = 1400.;

/// What the command line asks for.
struct Shot {
    out: PathBuf,
    page: Page,
    mode: ThemeMode,
    width: f32,
    scenes: Vec<String>,
}

/// Take the shot the command line asks for. The exit code: 0 with the PNG
/// written, 1 when it could not be drawn, 2 for a malformed command line.
pub fn run() -> i32 {
    super_voice_shared::logging::init_with(log::LevelFilter::Warn);
    let args: Vec<String> = std::env::args().skip(2).collect();
    let Some(shot) = parse(&args) else {
        let pages: Vec<&str> = Page::ALL.iter().map(|page| page.slug()).collect();
        eprintln!(
            "usage: super-voice-app {FLAG} <out.png> [page] [light|dark] [width] [scenes]\n\
             pages: {}\nshell scenes: {}",
            pages.join(" "),
            SHELL_SCENES.join(" ")
        );
        return 2;
    };
    match shoot(&shot) {
        Ok(()) => {
            println!("{}", shot.out.display());
            0
        }
        Err(e) => {
            eprintln!("no screenshot: {e:#}");
            1
        }
    }
}

fn parse(args: &[String]) -> Option<Shot> {
    let out = PathBuf::from(args.first()?);
    let page = match args.get(1) {
        None => Page::SttModels,
        Some(slug) => Page::from_slug(slug)?,
    };
    let mode = match args.get(2).map(String::as_str) {
        None | Some("light") => ThemeMode::Light,
        Some("dark") => ThemeMode::Dark,
        Some(_) => return None,
    };
    let width = match args.get(3).filter(|w| !w.is_empty()) {
        None => crate::WINDOW_SIZE.0,
        Some(w) => w
            .parse::<f32>()
            .ok()
            .filter(|w| *w >= crate::ui::width::MIN_WINDOW.0)?,
    };
    let scenes = args
        .get(4)
        .into_iter()
        .flat_map(|s| s.split(','))
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "none")
        .map(ToString::to_string)
        .collect();
    Some(Shot {
        out,
        page,
        mode,
        width,
        scenes,
    })
}

fn shoot(shot: &Shot) -> anyhow::Result<()> {
    let mut cx = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(crate::assets::Assets),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(|cx| {
        crate::setup(cx);
        crate::theme::set_mode(shot.mode, cx);
    });
    let scenes: Vec<&str> = shot.scenes.iter().map(String::as_str).collect();
    let status = if scenes.contains(&"refused") {
        DaemonStatus::Blocked(super_voice_app_core::refusal::words(
            super_voice_shared::daemon::http_client::RefusalReason::UserDeniedCached,
        ))
    } else if scenes.contains(&"stopped") {
        DaemonStatus::Error("Daemon HTTP listener not running. Start the daemon first.".into())
    } else {
        DaemonStatus::Connected
    };
    let down = status != DaemonStatus::Connected;
    let height = if scenes.contains(&"tall") {
        TALL
    } else if scenes.contains(&"short") {
        crate::ui::width::MIN_WINDOW.1
    } else {
        crate::WINDOW_SIZE.1
    };
    let opened = cx.update(|cx| {
        let services = Services {
            connection: cx.new(|_| Connection::fixed(status)),
            readiness: cx.new(|_| {
                Readiness::fixed(if down {
                    ReadinessState::default()
                } else {
                    pretend_readiness(&scenes)
                })
            }),
            events: cx.new(|_| DaemonEvents::new()),
            setup: cx.new(|cx| {
                let pane = if scenes.contains(&"accessibility") {
                    Pane::Accessibility
                } else {
                    Pane::DeviceControl
                };
                let mut state = SetupState::new(pane);
                state.notification_method = Some(NotificationMethod::Auto);
                let mut setup = Setup::fixed(state);
                for input in pretend_setup(&scenes) {
                    setup.send(input, cx);
                }
                setup
            }),
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: gpui_kit::Point::default(),
                size: size(px(shot.width), px(height)),
            })),
            show: false,
            focus: false,
            ..crate::window_options(cx)
        };
        let page = shot.page;
        gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| Shell::new(page, services, false, window, cx))
        })
    });
    let (handle, shell) = cx.foreground_executor().block_test(opened)?;
    // A first frame, so what the scenes open knows the window's size.
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))?;
    cx.update_window(handle, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.pretend(&scenes, window, cx));
    })?;
    // A page's list has the keyboard's focus (its `<page>-keys` scene):
    // press Down once, which moves the keyboard's row and makes the last
    // input a key, as its focus ring wants.
    if scenes.iter().any(|scene| scene.ends_with("-keys")) {
        cx.update_window(handle, |_, window, cx| window.press("down", cx))?;
    }
    open_menu(&mut cx, handle, shot.page, &scenes)?;
    act(&mut cx, handle, &scenes)?;
    // The pointer over an element, for its tooltip.
    if let Some(name) = scenes.iter().find_map(|scene| scene.strip_prefix("hover:")) {
        hover(&mut cx, handle, name)?;
    }
    // More frames, with the background work and some time between: a frame
    // asks for the images, which load off the UI thread, and the next draws
    // them; what a scene opens (the drawer, the palette) slides or fades in
    // for 150 ms, timed by the headless app's own clock, which only moves when
    // told to.
    for _ in 0..ANIMATION_FRAMES {
        cx.run_until_parked();
        cx.advance_clock(FRAME);
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))?;
    }
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))?;
    let image = cx.capture_screenshot(handle)?;
    image.save(&shot.out)?;
    Ok(())
}

/// Open the menu the scenes name.
fn open_menu(
    cx: &mut HeadlessAppContext,
    handle: gpui_kit::AnyWindowHandle,
    page: Page,
    scenes: &[&str],
) -> anyhow::Result<()> {
    // A Models page's first step's "…" menu, open: it only opens a menu.
    if scenes.contains(&"step-menu") {
        let button = match page {
            Page::TtsModels => "more-synthesis",
            _ => "more-transcription",
        };
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(button, cx);
        })?;
    }
    // The menu that picks what transcription's model runs on, open.
    if scenes.contains(&"device-menu") {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.within("device-transcription").click("input", cx);
        })?;
    }
    // The Library inspector's "…" menu, open.
    if scenes.contains(&"library-menu") {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("library-more-actions", cx);
        })?;
    }
    Ok(())
}

/// Rest the pointer on the element named `name`, once the window is drawn,
/// long enough for its tooltip's delay to pass.
fn hover(
    cx: &mut HeadlessAppContext,
    handle: gpui_kit::AnyWindowHandle,
    name: &str,
) -> anyhow::Result<()> {
    let name = gpui_kit::SharedString::from(name.to_string());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        if window.try_find(name.clone()).is_some() {
            window.hover(name.clone(), cx);
        } else {
            log::warn!("no element named {name} to hover");
        }
    })?;
    for _ in 0..ANIMATION_FRAMES {
        cx.run_until_parked();
        cx.advance_clock(HOVER_WAIT / ANIMATION_FRAMES);
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))?;
    }
    Ok(())
}

/// Do what the scenes have the user do: press elements and keys, then scroll
/// the list of pages.
fn act(
    cx: &mut HeadlessAppContext,
    handle: gpui_kit::AnyWindowHandle,
    scenes: &[&str],
) -> anyhow::Result<()> {
    // A press on each element and key named, in turn, to see what it brings.
    for scene in scenes {
        if let Some(name) = scene.strip_prefix("click:") {
            let name = gpui_kit::SharedString::from(name.to_string());
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.click(name, cx);
            })?;
        } else if let Some(key) = scene.strip_prefix("press:") {
            cx.update_window(handle, |_, window, cx| window.press(key, cx))?;
        }
    }
    // The user scrolls the list of pages back up, from where what the scenes
    // opened left it.
    if scenes.contains(&"pages-top") {
        for _ in 0..2 {
            cx.update_window(handle, |_, window, cx| window.render_frame(cx))?;
        }
        cx.update_window(handle, |_, window, cx| {
            let up = ScrollDelta::Pixels(point(px(0.), px(TALL)));
            window.scroll("pages-scroll", up, cx);
        })?;
    }
    if scenes.contains(&"pages-bar") {
        show_scrollbar(cx, handle)?;
    }
    Ok(())
}

/// Rest the pointer at the edge of the list of pages, on none of its rows,
/// until its scrollbar has faded in: by the wall clock, not the app's own.
fn show_scrollbar(
    cx: &mut HeadlessAppContext,
    handle: gpui_kit::AnyWindowHandle,
) -> anyhow::Result<()> {
    for _ in 0..ANIMATION_FRAMES {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let list = window.find("pages-scroll").bounds();
            let pointer = MouseMoveEvent {
                position: point(list.left() + px(4.), list.center().y),
                pressed_button: None,
                modifiers: Modifiers::default(),
            };
            window.dispatch_event(PlatformInput::MouseMove(pointer), cx);
        })?;
        std::thread::sleep(FRAME);
    }
    Ok(())
}

/// What the setup scenes did: the inputs that bring the setup there.
fn pretend_setup(scenes: &[&str]) -> Vec<SetupInput> {
    let mut inputs = Vec::new();
    if scenes.contains(&"notifications-off") {
        inputs.push(SetupInput::NotificationsRead(Some(false)));
    }
    if scenes.contains(&"notifications-on") {
        inputs.push(SetupInput::NotificationsRead(Some(true)));
    }
    if scenes
        .iter()
        .any(|scene| matches!(*scene, "typing-off" | "typing-checking" | "typing-ready"))
    {
        inputs.push(SetupInput::Typing {
            can_type: Some(false),
        });
    }
    if scenes.contains(&"typing-checking") {
        inputs.push(SetupInput::OpenPane);
    }
    if scenes.contains(&"typing-ready") {
        inputs.push(SetupInput::Typing {
            can_type: Some(true),
        });
    }
    if scenes.iter().any(|scene| {
        matches!(
            *scene,
            "microphone-off" | "microphone-checking" | "microphone-ready"
        )
    }) {
        inputs.push(SetupInput::Recording {
            can_record: Some(false),
        });
    }
    if scenes.contains(&"microphone-checking") {
        inputs.push(SetupInput::AllowMicrophone);
    }
    if scenes.contains(&"microphone-ready") {
        inputs.push(SetupInput::Recording {
            can_record: Some(true),
        });
    }
    inputs
}

/// Whether the daemon may record, as the scenes have it: not in
/// `microphone-off` and `microphone-checking`, yes in `microphone-ready`
/// and `microphone-allowed`, and not known otherwise, as on Linux.
fn pretend_can_record(scenes: &[&str]) -> Option<bool> {
    if scenes
        .iter()
        .any(|scene| matches!(*scene, "microphone-off" | "microphone-checking"))
    {
        Some(false)
    } else if scenes
        .iter()
        .any(|scene| matches!(*scene, "microphone-ready" | "microphone-allowed"))
    {
        Some(true)
    } else {
        None
    }
}

/// Whether the daemon may type, as the scenes have it: not in `typing-off`
/// and `typing-checking`, yes in `typing-ready` and `typing-allowed`, and
/// not known otherwise, as on Linux.
fn pretend_can_type(scenes: &[&str]) -> Option<bool> {
    if scenes
        .iter()
        .any(|scene| matches!(*scene, "typing-off" | "typing-checking"))
    {
        Some(false)
    } else if scenes
        .iter()
        .any(|scene| matches!(*scene, "typing-ready" | "typing-allowed"))
    {
        Some(true)
    } else {
        None
    }
}

/// The shell's made-up state: speech to text ready on Whisper's
/// `large-v3-turbo`, text to speech downloading `kokoro-82m` (ready with it
/// in the scene `tts-ready`), an RTX 3090
/// with 6.1 of its 24 GiB in use (no GPU in the Library's scene
/// `library-no-gpu`); whether the daemon may type as the scenes say.
fn pretend_readiness(scenes: &[&str]) -> ReadinessState {
    let tts_ready = scenes.contains(&"tts-ready");
    // Its model asleep, the last load of it failed.
    let failed = scenes.contains(&"failed-transcription");
    let mut state = ReadinessState::default();
    update(&mut state, Input::Reached);
    if scenes.contains(&"no-backend") {
        for stage in [Stage::Transcription, Stage::Synthesis] {
            update(&mut state, Input::Viewed(stage, Ok(StageState::default())));
        }
        return state;
    }
    update(
        &mut state,
        Input::PermissionsRead(Ok(Permissions {
            can_type: pretend_can_type(scenes),
            can_record: pretend_can_record(scenes),
        })),
    );
    update(
        &mut state,
        Input::Viewed(
            Stage::Transcription,
            Ok(StageState {
                source: Some("github.com/super-libre/super-stt-whisper".into()),
                name: Some("Whisper".into()),
                enabled: true,
                model: Some("large-v3-turbo".into()),
                loaded: !failed,
                state: if failed {
                    ModelState::Idle
                } else {
                    ModelState::Loaded
                },
                load_failure: failed.then(|| LoadFailure {
                    model: "large-v3-turbo".into(),
                    error: String::new(),
                }),
                device: None,
            }),
        ),
    );
    update(
        &mut state,
        Input::Viewed(
            Stage::Synthesis,
            Ok(StageState {
                source: Some("github.com/super-libre/super-tts-kokoro".into()),
                name: Some("Kokoro".into()),
                enabled: tts_ready,
                model: Some("kokoro-82m".into()),
                loaded: tts_ready,
                state: if tts_ready {
                    ModelState::Loaded
                } else {
                    ModelState::NotLoaded
                },
                load_failure: None,
                device: None,
            }),
        ),
    );
    if !tts_ready {
        state.operations.start(
            Stage::Synthesis,
            super_voice_app_core::state::model_operations::ModelOperationState::Provisioning {
                target_model: "kokoro-82m".into(),
                progress: Box::new(pretend_progress()),
            },
        );
    }
    if !scenes.contains(&"library-no-gpu") {
        update(
            &mut state,
            Input::GpusRead(vec![GpuInfo {
                name: "NVIDIA GeForce RTX 3090".into(),
                vendor: "nvidia".into(),
                total_bytes: 25_769_803_776,
                free_bytes: Some(19_220_840_653),
                used_bytes: Some(6_548_963_123),
                arch_target: Some("sm_86".into()),
            }]),
        );
    }
    state
}

/// A download 42 % through, as the daemon reports one.
fn pretend_progress() -> DownloadProgress {
    serde_json::from_value(serde_json::json!({
        "model_name": "kokoro-82m", "source": "github.com/super-libre/super-tts-kokoro",
        "stage": 1, "current_file": "kokoro-v1_0.safetensors", "file_index": 1,
        "total_files": 3, "bytes_downloaded": 723_517_440_u64,
        "total_bytes": 1_702_887_424_u64, "percentage": 42.0,
        "status": "downloading", "started_at": "",
    }))
    .expect("a download's progress")
}
