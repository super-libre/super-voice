// SPDX-License-Identifier: GPL-3.0-only
//! `voice hotkey` — global keyboard shortcuts that dictate and read aloud,
//! for macOS.
//!
//! On Linux the desktop environment owns global shortcuts (Wayland gives no
//! client a system-wide key grab), and it is the DE that runs
//! `voice record --write` or `voice speak --read` when a key is pressed. macOS
//! has no equivalent place to bind a key to a command, so this subcommand
//! stands in for the DE: a long-running client that owns two shortcuts and, on
//! each press, does exactly what the command would, through the same function:
//! Dictate starts or stops a recording, Read aloud speaks the selected text or
//! stops the speech. The daemon never learns anything about input.
//!
//! Registration goes through Carbon's `RegisterEventHotKey`, by way of the
//! `global-hotkey` crate. That API needs no Accessibility or Input Monitoring
//! grant, which matters here more than usual: a TCC grant is one more thing
//! that silently stops matching when a binary changes. The crate switches to a
//! `CGEventTap` — which does need Input Monitoring — only for media keys, so a
//! binding naming one of those will want that permission (the daemon refuses
//! one as the `hotkey` setting for that reason).
//!
//! The keys are the daemon's `hotkey` (Dictate) and `read_aloud_hotkey`
//! (Read aloud) settings, each read at start and again whenever
//! `settings_changed` names it, so the app's Shortcuts page can change them:
//! the listener swaps the shortcut it holds at once, on the main thread.
//! `--key` is Dictate's keys only until the daemon first answers; Read aloud
//! has its default until then.
//!
//! While the app records new keys for a shortcut, it pauses the listener
//! through the daemon (`/shortcuts/pause`), which says so in a
//! `shortcuts_paused` event: the listener lets go of both shortcuts' keys, so
//! the key presses reach the app, and takes them again on `shortcuts_resumed`.
//! It reads the pause whenever it reaches the daemon, and takes its keys again
//! whenever it loses it, since then nothing could tell it the pause ended.

use anyhow::{Context, Result, anyhow};
use clap::{Arg, ArgAction, Command};
use futures_util::StreamExt;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use super_voice_shared::daemon::http_client;
use super_voice_shared::daemon::session::{self, AppId};
use super_voice_shared::daemon::widget_subscription::{
    WidgetSubscriptionConfig, WidgetSubscriptionUpdate, run_widget_subscription,
};
use super_voice_shared::models::hotkey as binding;
use super_voice_shared::models::shortcuts::ShortcutId;

use crate::{HOTKEY_SCOPES, HOTKEY_TOPICS};

/// The listener's own identity to the daemon, apart from `stt`'s.
///
/// In the macOS app bundle the two are copies of one binary at different
/// paths: `stt` in `Contents/MacOS`, and the listener in `Contents/Helpers`,
/// since beside the app its event loop would register with macOS
/// as the app itself. The daemon binds each session to the path that
/// obtained it, so sharing `stt`'s keychain entry would have each revoke the
/// other's session every time it was used.
const APP_ID: AppId = session::app_id("super-voice-hotkey");
const APP_NAME: &str = "Super Voice Shortcut";

/// ⌃⌥Space, until the daemon says otherwise. See
/// [`binding::DEFAULT_BINDING`].
pub const DEFAULT_BINDING: &str = binding::DEFAULT_BINDING;

/// How long the listener waits for the daemon's keys at start before it
/// listens for `--key`. At login the daemon may not be up yet; the keys it
/// has are picked up as soon as it is.
const FIRST_READ: Duration = Duration::from_secs(3);

pub fn command() -> Command {
    Command::new("hotkey")
        .about("Listen for the global shortcuts that dictate and read aloud (macOS)")
        .long_about(
            "Listen for the global shortcuts that dictate and read aloud.\n\n\
             Runs until stopped. A press of Dictate does what `voice record --write` \
             does: starts a recording, or stops the one in progress and types the \
             result into the focused window. A press of Read aloud does what \
             `voice speak --read` does: speaks the selected text, or stops the \
             speech playing. The Super Voice app runs this as a LaunchAgent so it \
             is available from login.\n\n\
             The keys are the daemon's `hotkey` and `read_aloud_hotkey` settings, \
             which the app's Shortcuts page changes; the listener follows a change \
             at once. `--key` is Dictate's keys only until the daemon answers.",
        )
        .arg(
            Arg::new("key")
                .long("key")
                .value_name("BINDING")
                .default_value(DEFAULT_BINDING)
                .help(
                    "Shortcut to dictate with until the daemon answers, as modifiers and a \
                     key joined by `+`: ctrl, alt/option, cmd/super, shift, then a key \
                     such as space or KeyR",
                ),
        )
        .arg(
            Arg::new("check")
                .long("check")
                .help("Only validate the binding, then exit")
                .action(ArgAction::SetTrue),
        )
}

/// Parse a binding, with an error that says what the accepted form is.
fn parse_binding(binding: &str) -> Result<HotKey> {
    binding.parse().map_err(|e| {
        anyhow!(
            "`{binding}` is not a shortcut ({e}). \
             Use modifiers and one key joined by `+`, e.g. `{DEFAULT_BINDING}` or `cmd+shift+KeyR`."
        )
    })
}

/// `--check`: validate without registering anything.
pub fn check(binding: &str) -> Result<()> {
    parse_binding(binding).map(|_| ())
}

/// The shortcuts the listener holds, shared by the thread that serves
/// presses and the task that follows the daemon.
struct Listener {
    /// Held for the life of the process: dropping the manager unregisters
    /// the shortcuts. Its calls go through the main thread (see
    /// [`Listener::swap`]).
    manager: GlobalHotKeyManager,
    held: Mutex<Held>,
}

/// The keys the listener holds.
struct Held {
    /// Each shortcut's keys: registered now, unless `paused`. A shortcut is
    /// missing while the keys asked for could not be registered and no earlier
    /// ones were.
    keys: Vec<(ShortcutId, HotKey)>,
    /// While the app records new keys: none of `keys` is registered.
    paused: bool,
}

impl Listener {
    fn current(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The shortcut whose keys a press of `id` names, if it is one of ours.
    /// None while paused: a press already on its way is the app's.
    fn pressed(&self, id: u32) -> Option<(ShortcutId, HotKey)> {
        let held = self.current();
        if held.paused {
            return None;
        }
        held.keys.iter().find(|(_, keys)| keys.id() == id).copied()
    }

    /// Listen for `next` as `shortcut`'s keys, in place of the ones held now.
    /// Must run on the main thread: `global-hotkey`'s macOS backend registers
    /// with Carbon, whose hotkeys belong to the thread running the
    /// application's event loop, which here is the main one.
    ///
    /// The new keys are registered before the old ones are let go of, so
    /// keys another app holds leave the listener on the keys it had, with a
    /// warning in its log, rather than on none. Keys the other shortcut has
    /// are not taken: the daemon refuses them, so they can only come from
    /// `--key` naming them.
    ///
    /// While paused, the new keys are only kept, to be registered when the
    /// pause ends.
    fn swap_on_main(&self, _on_main: MainThreadMarker, shortcut: ShortcutId, next: HotKey) {
        let mut guard = self.current();
        let Held {
            keys: current,
            paused,
        } = &mut *guard;
        let held = current
            .iter()
            .find(|(id, _)| *id == shortcut)
            .map(|(_, keys)| *keys);
        if held == Some(next) {
            return;
        }
        if let Some((other, _)) = current
            .iter()
            .find(|(id, keys)| *id != shortcut && *keys == next)
        {
            log::warn!("{next} are {other}'s keys already; {shortcut} keeps its own");
            return;
        }
        if *paused {
            current.retain(|(id, _)| *id != shortcut);
            current.push((shortcut, next));
            log::info!("Will listen for {next} once the app is done recording keys");
            return;
        }
        if let Err(e) = self.manager.register(next) {
            match held {
                Some(held) => log::warn!(
                    "could not listen for {next} ({e}); another app may be using it. \
                     Still listening for {held} to {}",
                    does(shortcut)
                ),
                None => log::warn!(
                    "could not listen for {next} ({e}); another app may be using it. \
                     Nothing will {} until the keys change",
                    does(shortcut)
                ),
            }
            return;
        }
        current.retain(|(id, _)| *id != shortcut);
        current.push((shortcut, next));
        if let Some(old) = held
            && let Err(e) = self.manager.unregister(old)
        {
            log::warn!("could not stop listening for {old}: {e}");
        }
        log::info!("Listening for {next}; press it to {}", does(shortcut));
    }

    /// [`Self::swap_on_main`], from any thread. Blocks until the main thread
    /// has done it.
    fn swap(self: &Arc<Self>, shortcut: ShortcutId, next: HotKey) {
        let listener = Arc::clone(self);
        dispatch2::run_on_main(move |on_main| listener.swap_on_main(on_main, shortcut, next));
    }

    /// Let go of every shortcut's keys while the app records new ones, or
    /// take them again. On the main thread, as [`Self::swap_on_main`].
    fn pause_on_main(&self, _on_main: MainThreadMarker, paused: bool) {
        let mut held = self.current();
        if held.paused == paused {
            return;
        }
        held.paused = paused;
        for (shortcut, keys) in &held.keys {
            let done = if paused {
                self.manager.unregister(*keys)
            } else {
                self.manager.register(*keys)
            };
            if let Err(e) = done {
                log::warn!("could not change whether {shortcut} listens for {keys}: {e}");
            }
        }
        if paused {
            log::info!("Paused while the app records new keys");
        } else {
            log::info!("Listening for the shortcuts again");
        }
    }

    /// [`Self::pause_on_main`], from any thread. Blocks until the main thread
    /// has done it.
    fn pause(self: &Arc<Self>, paused: bool) {
        let listener = Arc::clone(self);
        dispatch2::run_on_main(move |on_main| listener.pause_on_main(on_main, paused));
    }
}

/// What a press of `shortcut` does, for the log.
const fn does(shortcut: ShortcutId) -> &'static str {
    match shortcut {
        ShortcutId::Dictate => "start or stop a recording",
        ShortcutId::ReadAloud => "read the selected text aloud, or stop",
    }
}

/// The keys the daemon has for `shortcut`.
async fn read_binding(socket_path: &Path, shortcut: ShortcutId) -> Result<String> {
    let socket_path = socket_path.to_path_buf();
    crate::run_with_token_as(
        APP_ID,
        APP_NAME,
        HOTKEY_SCOPES,
        socket_path.clone(),
        move |token| {
            let socket_path = socket_path.clone();
            async move { http_client::hotkey(socket_path, &token, shortcut).await }
        },
    )
    .await
}

/// Read the daemon's keys for `shortcut` and listen for them.
async fn follow_binding(socket_path: &Path, listener: &Arc<Listener>, shortcut: ShortcutId) {
    let next = match read_binding(socket_path, shortcut).await {
        Ok(text) => match parse_binding(&text) {
            Ok(next) => next,
            Err(e) => {
                log::warn!("the daemon's {shortcut} shortcut cannot be used: {e:#}");
                return;
            }
        },
        Err(e) => {
            log::warn!("could not read the {shortcut} shortcut's keys: {e:#}");
            return;
        }
    };
    let listener = Arc::clone(listener);
    // `swap` waits on the main thread; not on a runtime worker.
    if let Err(e) = tokio::task::spawn_blocking(move || listener.swap(shortcut, next)).await {
        log::warn!("could not change the {shortcut} shortcut: {e}");
    }
}

/// Whether the daemon has the listener paused. Not, when it cannot say.
async fn read_paused(socket_path: &Path) -> bool {
    let socket_path = socket_path.to_path_buf();
    crate::run_with_token_as(
        APP_ID,
        APP_NAME,
        HOTKEY_SCOPES,
        socket_path.clone(),
        move |token| {
            let socket_path = socket_path.clone();
            async move { http_client::shortcuts_paused(socket_path, &token).await }
        },
    )
    .await
    .inspect_err(|e| log::debug!("could not read whether the shortcuts are paused: {e:#}"))
    .unwrap_or(false)
}

/// Pause the listener, or take its keys again.
async fn follow_pause(listener: &Arc<Listener>, paused: bool) {
    let listener = Arc::clone(listener);
    // `pause` waits on the main thread; not on a runtime worker.
    if let Err(e) = tokio::task::spawn_blocking(move || listener.pause(paused)).await {
        log::warn!("could not change whether the shortcuts are paused: {e}");
    }
}

/// Follow the daemon's events: read a shortcut's keys again whenever they
/// change, and every shortcut's whenever the daemon is back, since a change
/// made while it could not be heard would otherwise be missed. Pause while
/// the app records keys, and take them again once it is done, or once the
/// daemon cannot be heard. Runs for the life of the process, unless the user
/// refuses the listener.
async fn follow(socket_path: &Path, listener: &Arc<Listener>) {
    let config = WidgetSubscriptionConfig::new(APP_ID, APP_NAME, HOTKEY_SCOPES, HOTKEY_TOPICS);
    let mut updates = Box::pin(run_widget_subscription(socket_path.to_path_buf(), config));
    while let Some(update) = updates.next().await {
        let (read_again, paused): (&[ShortcutId], Option<bool>) = match update {
            WidgetSubscriptionUpdate::Connected => {
                (&ShortcutId::ALL, Some(read_paused(socket_path).await))
            }
            WidgetSubscriptionUpdate::Event(event) => {
                let changed: &[ShortcutId] = match binding::changed_in(&event.name, &event.payload)
                {
                    Some(ShortcutId::Dictate) => &[ShortcutId::Dictate],
                    Some(ShortcutId::ReadAloud) => &[ShortcutId::ReadAloud],
                    None => &[],
                };
                (changed, binding::paused_in(&event.name, &event.payload))
            }
            WidgetSubscriptionUpdate::Blocked { reason } => {
                log::warn!(
                    "the daemon refused the shortcut listener ({reason}); \
                     its keys no longer follow the app's setting"
                );
                (&[], Some(false))
            }
            // Nothing could say when a pause ends.
            WidgetSubscriptionUpdate::Disconnected { .. }
            | WidgetSubscriptionUpdate::NeedsReauth { .. } => (&[], Some(false)),
        };
        for shortcut in read_again {
            follow_binding(socket_path, listener, *shortcut).await;
        }
        if let Some(paused) = paused {
            follow_pause(listener, paused).await;
        }
    }
}

/// The keys to listen for at start: the daemon's, or `fallback` while it
/// does not answer.
fn first_binding(
    runtime: &tokio::runtime::Runtime,
    socket_path: &Path,
    shortcut: ShortcutId,
    fallback: HotKey,
) -> HotKey {
    // The timeout is made inside the runtime: its timer needs one to exist.
    match runtime.block_on(async {
        tokio::time::timeout(FIRST_READ, read_binding(socket_path, shortcut)).await
    }) {
        Ok(Ok(text)) => parse_binding(&text)
            .inspect_err(|e| log::warn!("the daemon's {shortcut} shortcut cannot be used: {e:#}"))
            .unwrap_or(fallback),
        Ok(Err(e)) => {
            log::info!(
                "the daemon has not answered yet ({e:#}); listening for {fallback} to {} \
                 until it does",
                does(shortcut)
            );
            fallback
        }
        Err(_) => {
            log::info!(
                "the daemon has not answered yet; listening for {fallback} to {} until it does",
                does(shortcut)
            );
            fallback
        }
    }
}

/// Do what a press of `shortcut` does: what `voice record --write` or
/// `voice speak --read` would.
fn serve_press(
    handle: &tokio::runtime::Handle,
    socket_path: &Path,
    shortcut: ShortcutId,
) -> Result<()> {
    let socket_path = socket_path.to_path_buf();
    match shortcut {
        ShortcutId::Dictate => handle.block_on(crate::run_with_token_as(
            APP_ID,
            APP_NAME,
            HOTKEY_SCOPES,
            socket_path.clone(),
            // A shortcut's take brings no context of its own.
            |token| crate::cmd_record(socket_path.clone(), token, true, false, None, None),
        )),
        // Speaks the selection, or stops the speech playing, as the Linux
        // shortcut's `voice speak --read` does.
        ShortcutId::ReadAloud => handle.block_on(crate::run_with_token_as(
            APP_ID,
            APP_NAME,
            HOTKEY_SCOPES,
            socket_path.clone(),
            |token| crate::cmd_speak_read(socket_path.clone(), token),
        )),
    }
}

/// Listen for the daemon's keys for each shortcut, or until it answers
/// `fallback` for Dictate and the default for Read aloud, and serve presses
/// until the process is stopped.
///
/// Must be called on the main thread before any tokio runtime exists: the
/// crate's macOS backend needs an event loop running on the main thread, and
/// that loop — `NSApplication::run` — never returns. The runtime that talks to
/// the daemon lives on worker threads instead.
pub fn run(socket_path: PathBuf, fallback: &str) -> Result<()> {
    let on_main = MainThreadMarker::new()
        .ok_or_else(|| anyhow!("`voice hotkey` must run on the process's main thread"))?;
    let fallback = parse_binding(fallback)?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("could not start the async runtime")?;
    let handle = runtime.handle().clone();

    let listener = Arc::new(Listener {
        manager: GlobalHotKeyManager::new().context("could not start the hotkey manager")?,
        held: Mutex::new(Held {
            keys: Vec::new(),
            paused: false,
        }),
    });
    for shortcut in ShortcutId::ALL {
        let fallback = match shortcut {
            ShortcutId::Dictate => fallback,
            ShortcutId::ReadAloud => parse_binding(binding::DEFAULT_READ_ALOUD_BINDING)?,
        };
        let first = first_binding(&runtime, &socket_path, shortcut, fallback);
        listener.swap_on_main(on_main, shortcut, first);
    }
    let (socket, follower) = (socket_path.clone(), Arc::clone(&listener));
    runtime.spawn(async move { follow(&socket, &follower).await });

    // Presses are handled one at a time, in order, on this thread. The
    // start-or-stop decisions in `cmd_record` and `cmd_speak_read` come from
    // the daemon's `busy` flags, so two presses in flight together would both
    // read "not busy" and both try to start; serialized, the second press
    // sees what the first one began and stops it.
    let dispatcher = Arc::clone(&listener);
    std::thread::Builder::new()
        .name("hotkey-dispatch".into())
        .spawn(move || {
            while let Ok(event) = GlobalHotKeyEvent::receiver().recv() {
                if event.state != HotKeyState::Pressed {
                    continue;
                }
                let Some((shortcut, pressed)) = dispatcher.pressed(event.id) else {
                    continue;
                };
                log::debug!("{pressed} pressed, to {}", does(shortcut));
                if let Err(e) = serve_press(&handle, &socket_path, shortcut) {
                    // Logged, not fatal: the daemon being down or restarting is
                    // no reason to stop listening for the next press.
                    log::warn!("{pressed}: {e:#}");
                }
            }
        })
        .context("could not start the hotkey dispatch thread")?;

    let app = NSApplication::sharedApplication(on_main);
    // No Dock icon, no menu bar, never frontmost. This process has no UI; the
    // application object exists only to run the event loop the shortcut is
    // delivered on, and the main queue the swaps are sent to.
    app.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);

    app.run();

    // `run` returns only if something sends NSApp `stop:`, which nothing here
    // does. Named so the order they are released in is not left to chance.
    drop(listener);
    drop(runtime);
    Ok(())
}
