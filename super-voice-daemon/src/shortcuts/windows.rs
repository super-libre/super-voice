// SPDX-License-Identifier: GPL-3.0-only
//! Windows: the daemon registers the shortcuts' keys itself.
//!
//! Windows has no setting that runs a command on a key, so nothing else
//! could. The keys are registered with `RegisterHotKey`, by way of the
//! `global-hotkey` crate the macOS listener uses too, on a thread of the
//! daemon's own whose message loop gets the presses. A press runs what the
//! shortcut runs on every other desktop ([`super::run`]).
//!
//! Every key is registered with `MOD_NOREPEAT` (`global-hotkey` sets it), so a
//! shortcut held down is one press: Windows would otherwise repeat
//! `WM_HOTKEY` while it is held, and each repeat would start or stop
//! dictation again. A space the daemon types meanwhile would too, so its keys
//! wait until the user lets go (`output::keyboard`'s `held_keys`).
//!
//! Only one program holds a key combination. One another program registered
//! is refused, with `ERROR_HOTKEY_ALREADY_REGISTERED`: the shortcut is
//! [`Refusal::Taken`] then, and adding it works once that program lets go.
//! The shell holds its own the same way: Win+Space and Win+Shift+Space, which
//! switch the input language, Win+H, Windows' own voice typing, and others.

use std::collections::HashMap;
use std::str::FromStr as _;
use std::sync::{Arc, Mutex, PoisonError};

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use log::{info, warn};
use super_voice_shared::models::shortcuts::ShortcutId;

use super::held::Held;
use super::windows_keys as keys;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, PostThreadMessageW, TranslateMessage, WM_APP,
};

/// Why a shortcut's keys were not registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Another program holds them.
    Taken,
    /// Windows refused them for another reason, or the thread that registers
    /// them is gone: why.
    Failed(String),
}

/// What the keys' thread is asked to do. Each answers on its channel.
enum Command {
    Register(
        ShortcutId,
        tokio::sync::oneshot::Sender<Result<(), Refusal>>,
    ),
    Unregister(ShortcutId, tokio::sync::oneshot::Sender<()>),
    /// Whether the keys are free: registered and let go of at once.
    Free(ShortcutId, tokio::sync::oneshot::Sender<bool>),
}

/// The daemon's hold on the shortcuts' keys: the thread that registers them
/// and gets their presses.
pub struct Keys {
    commands: Mutex<std::sync::mpsc::Sender<Command>>,
    /// The thread's id, to wake its message loop for a command.
    thread: u32,
    /// The shortcuts whose keys are registered now.
    registered: Arc<Mutex<Vec<ShortcutId>>>,
}

impl Keys {
    /// Start the thread that registers the keys, its presses run on
    /// `runtime`, and `held` told when their keys go down and come up.
    ///
    /// # Errors
    ///
    /// Why the thread or its window could not be made.
    pub fn start(runtime: tokio::runtime::Handle, held: Arc<Held>) -> Result<Self, String> {
        let (commands, inbox) = std::sync::mpsc::channel();
        let (ready, started) = std::sync::mpsc::channel();
        let registered = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::clone(&registered);
        std::thread::Builder::new()
            .name("shortcut keys".into())
            .spawn(move || serve(&inbox, &ready, &shared, &runtime, &held))
            .map_err(|e| format!("could not start the shortcut keys' thread: {e}"))?;
        let thread = started
            .recv()
            .map_err(|_| "the shortcut keys' thread stopped at its start".to_string())??;
        Ok(Self {
            commands: Mutex::new(commands),
            thread,
            registered,
        })
    }

    /// Whether shortcut `id`'s keys are registered now.
    #[must_use]
    pub fn is_registered(&self, id: ShortcutId) -> bool {
        self.registered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&id)
    }

    /// Register shortcut `id`'s keys. One registered already is fine.
    ///
    /// # Errors
    ///
    /// [`Refusal::Taken`] when another program holds them.
    pub async fn register(&self, id: ShortcutId) -> Result<(), Refusal> {
        let (answer, answered) = tokio::sync::oneshot::channel();
        self.ask(Command::Register(id, answer))?;
        answered
            .await
            .unwrap_or_else(|_| Err(Refusal::Failed("no answer".into())))
    }

    /// Let go of shortcut `id`'s keys. Ones not registered are fine.
    pub async fn unregister(&self, id: ShortcutId) {
        let (answer, answered) = tokio::sync::oneshot::channel();
        if self.ask(Command::Unregister(id, answer)).is_ok() {
            let _ = answered.await;
        }
    }

    /// Whether shortcut `id`'s keys are free for it: registered by it, or by
    /// no other program.
    pub async fn free(&self, id: ShortcutId) -> bool {
        if self.is_registered(id) {
            return true;
        }
        let (answer, answered) = tokio::sync::oneshot::channel();
        if self.ask(Command::Free(id, answer)).is_err() {
            return true;
        }
        answered.await.unwrap_or(true)
    }

    /// Hand the thread `command`, and wake its message loop for it.
    fn ask(&self, command: Command) -> Result<(), Refusal> {
        let gone = || Refusal::Failed("the shortcut keys' thread is gone".into());
        self.commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(command)
            .map_err(|_| gone())?;
        // SAFETY: posting a message with no pointers in it to a thread by id.
        if unsafe { PostThreadMessageW(self.thread, WM_APP, 0, 0) } == 0 {
            return Err(gone());
        }
        Ok(())
    }
}

/// The keys' thread: make the window `global-hotkey` registers keys with, say
/// the thread's id on `ready`, then run its message loop, which serves the
/// commands from `inbox` and gets the presses.
fn serve(
    inbox: &std::sync::mpsc::Receiver<Command>,
    ready: &std::sync::mpsc::Sender<Result<u32, String>>,
    registered: &Arc<Mutex<Vec<ShortcutId>>>,
    runtime: &tokio::runtime::Handle,
    held: &Arc<Held>,
) {
    let manager = match GlobalHotKeyManager::new() {
        Ok(manager) => manager,
        Err(e) => {
            let _ = ready.send(Err(format!(
                "could not make the shortcut keys' window: {e}"
            )));
            return;
        }
    };
    // Each registered key, by the id Windows gives its presses.
    let by_id: Arc<Mutex<HashMap<u32, ShortcutId>>> = Arc::default();
    let pressed = Arc::clone(&by_id);
    let runtime = runtime.clone();
    let held = Arc::clone(held);
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        // Only the press: the crate also says when the keys come back up.
        if event.state != HotKeyState::Pressed {
            return;
        }
        let shortcut = pressed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&event.id)
            .copied();
        if let Some(shortcut) = shortcut {
            let _in_runtime = runtime.enter();
            // Pressed again, so the last press came up.
            held.released(shortcut);
            held.pressed(shortcut);
            super::run(shortcut);
            tokio::spawn(tell_release(Arc::clone(&held), shortcut));
        }
    }));
    // SAFETY: no arguments; the calling thread's own id.
    let _ = ready.send(Ok(unsafe { GetCurrentThreadId() }));
    loop {
        // SAFETY: an all-zero MSG is a valid value for GetMessageW to fill.
        let mut message: MSG = unsafe { std::mem::zeroed() };
        // SAFETY: `message` is valid for writes; any window of this thread.
        let got = unsafe { GetMessageW(&raw mut message, std::ptr::null_mut(), 0, 0) };
        if got <= 0 {
            warn!("The shortcut keys' message loop ended");
            return;
        }
        if message.hwnd.is_null() && message.message == WM_APP {
            while let Ok(command) = inbox.try_recv() {
                run_command(&manager, command, &by_id, registered);
            }
            continue;
        }
        // SAFETY: `message` is the one GetMessageW just filled.
        unsafe {
            TranslateMessage(&raw const message);
            DispatchMessageW(&raw const message);
        }
    }
}

/// Tell `held` once every key of `shortcut` is up. The crate tells it as Space
/// comes up, with Win and Alt often still down.
async fn tell_release(held: Arc<Held>, shortcut: ShortcutId) {
    while crate::output::keyboard::user_holds_keys() {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    held.released(shortcut);
}

/// Run `command` with `manager`, keeping `by_id` and `registered` in step.
fn run_command(
    manager: &GlobalHotKeyManager,
    command: Command,
    by_id: &Mutex<HashMap<u32, ShortcutId>>,
    registered: &Mutex<Vec<ShortcutId>>,
) {
    match command {
        Command::Register(id, answer) => {
            let result = register(manager, id, by_id, registered);
            let _ = answer.send(result);
        }
        Command::Unregister(id, answer) => {
            unregister(manager, id, by_id, registered);
            let _ = answer.send(());
        }
        Command::Free(id, answer) => {
            let free = match hotkey(id).map(|key| (key, manager.register(key))) {
                Ok((key, Ok(()))) => {
                    let _ = manager.unregister(key);
                    true
                }
                Ok((_, Err(global_hotkey::Error::AlreadyRegistered(_)))) => false,
                // Not taken: whatever else is wrong, adding it says.
                Ok((_, Err(_))) | Err(_) => true,
            };
            let _ = answer.send(free);
        }
    }
}

/// Register shortcut `id`'s keys with `manager`.
fn register(
    manager: &GlobalHotKeyManager,
    id: ShortcutId,
    by_id: &Mutex<HashMap<u32, ShortcutId>>,
    registered: &Mutex<Vec<ShortcutId>>,
) -> Result<(), Refusal> {
    let mut registered = registered.lock().unwrap_or_else(PoisonError::into_inner);
    if registered.contains(&id) {
        return Ok(());
    }
    let key = hotkey(id)?;
    match manager.register(key) {
        Ok(()) => {
            by_id
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(key.id(), id);
            registered.push(id);
            info!("Shortcut {id} registered on {}", keys(id).1);
            Ok(())
        }
        Err(global_hotkey::Error::AlreadyRegistered(_)) => {
            log::debug!(
                "Shortcut {id}: another program holds {}, not registered",
                keys(id).1
            );
            Err(Refusal::Taken)
        }
        Err(e) => {
            warn!("Shortcut {id}: could not register {}: {e}", keys(id).1);
            Err(Refusal::Failed(e.to_string()))
        }
    }
}

/// Let go of shortcut `id`'s keys, registered with `manager`.
fn unregister(
    manager: &GlobalHotKeyManager,
    id: ShortcutId,
    by_id: &Mutex<HashMap<u32, ShortcutId>>,
    registered: &Mutex<Vec<ShortcutId>>,
) {
    let mut registered = registered.lock().unwrap_or_else(PoisonError::into_inner);
    if !registered.contains(&id) {
        return;
    }
    if let Ok(key) = hotkey(id) {
        if let Err(e) = manager.unregister(key) {
            warn!("Shortcut {id}: could not let go of {}: {e}", keys(id).1);
        }
        by_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&key.id());
    }
    registered.retain(|held| *held != id);
    info!("Shortcut {id} let go of {}", keys(id).1);
}

/// Shortcut `id`'s keys, as `global-hotkey` registers them.
fn hotkey(id: ShortcutId) -> Result<HotKey, Refusal> {
    HotKey::from_str(keys(id).0).map_err(|e| Refusal::Failed(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_shortcut_has_keys_global_hotkey_reads() {
        for id in ShortcutId::ALL {
            assert!(hotkey(id).is_ok(), "{id}");
        }
        assert_ne!(
            hotkey(ShortcutId::Dictate).map(|k| k.id()),
            hotkey(ShortcutId::ReadAloud).map(|k| k.id())
        );
    }
}
